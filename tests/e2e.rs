use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::Value;

fn test_exe() -> Option<PathBuf> {
    std::env::var_os("ONTO_TEST_OXIGRAPH")
        .map(PathBuf::from)
        .filter(|p| p.is_file())
}

fn temp_home() -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    std::env::temp_dir().join(format!("onto-e2e-{}-{}", std::process::id(), nanos))
}

fn run(home: &Path, args: &[&str]) -> Value {
    let out = Command::new(env!("CARGO_BIN_EXE_onto"))
        .arg("--home")
        .arg(home)
        .args(args)
        .output()
        .expect("spawn onto");
    assert!(
        out.status.success(),
        "onto {:?} failed\nstdout: {}\nstderr: {}",
        args,
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).expect("json output")
}

fn count(value: &Value) -> i64 {
    value
        .pointer("/results/bindings/0/n/value")
        .and_then(|v| v.as_str())
        .and_then(|v| v.parse().ok())
        .expect("count binding")
}

#[test]
fn end_to_end_memory_loop() {
    let Some(exe) = test_exe() else {
        eprintln!("skip: ONTO_TEST_OXIGRAPH not set");
        return;
    };
    let home = temp_home();
    let docs = home.join("docs");
    fs::create_dir_all(&docs).expect("docs");

    let init = run(&home, &["--oxigraph", exe.to_str().unwrap(), "init"]);
    assert!(init["ok"].as_bool().unwrap());

    // 1. Ingest a Markdown document with page markers.
    let md = docs.join("alice.md");
    fs::write(
        &md,
        "<!-- page: 1 -->\n# Team\n\nAlice works at Beta.\n\n<!-- page: 2 -->\nRust is used.\n",
    )
    .expect("write md");
    let ingested = run(&home, &["ingest", md.to_str().unwrap()]);
    assert_eq!(ingested["changed_chunks"], 3);
    let doc_id = ingested["documents"][0]["id"].as_str().unwrap().to_string();

    let chunks = run(&home, &["chunks", "--doc", &doc_id]);
    let chunk_list = chunks["chunks"].as_array().unwrap();
    assert_eq!(chunk_list.len(), 3);
    let all_chunks = run(&home, &["chunks", "--all", "--limit", "10"]);
    assert_eq!(all_chunks["chunks"].as_array().unwrap().len(), 3);
    let alice_chunk = chunk_list
        .iter()
        .find(|c| c["content"].as_str().unwrap().contains("Alice works"))
        .expect("alice chunk")["id"]
        .as_str()
        .unwrap()
        .to_string();

    // 2. Create entities with opaque IRIs.
    let alice = run(
        &home,
        &["new", "--class", "urn:onto:Person", "--label", "Alice"],
    )["iri"]
        .as_str()
        .unwrap()
        .to_string();
    let beta = run(
        &home,
        &["new", "--class", "urn:onto:Organization", "--label", "Beta"],
    )["iri"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(alice.starts_with("urn:onto:e:"));

    // 3. Apply extracted claims with provenance and chunk mentions.
    let claims = home.join("claims.jsonl");
    fs::write(
        &claims,
        format!(
            "{}\n{}\n{}\n",
            serde_json::json!({"op":"claim","s":alice,"p":"urn:onto:worksFor","o":beta,"o_kind":"iri","chunk":alice_chunk,"confidence":0.9,"evidence":"Alice works at Beta"}),
            serde_json::json!({"op":"claim","s":alice_chunk,"p":"urn:onto:mentions","o":alice,"o_kind":"iri","chunk":alice_chunk}),
            serde_json::json!({"op":"claim","s":alice_chunk,"p":"urn:onto:mentions","o":beta,"o_kind":"iri","chunk":alice_chunk})
        ),
    )
    .expect("write claims");
    let applied = run(&home, &["apply", "--file", claims.to_str().unwrap()]);
    assert_eq!(applied["applied"], 3);
    assert_eq!(applied["pending"], 0);

    // Recall is stale until reasoning runs.
    let recall_before = run(&home, &["recall", "Alice", "--budget", "1000"]);
    assert_eq!(recall_before["stale_inferred"], true);
    assert!(!recall_before["chunks"].as_array().unwrap().is_empty());

    // 4. Reason and consume.
    let reasoned = run(&home, &["reason"]);
    assert!(reasoned["inferred"].as_i64().unwrap() > 0);
    assert_eq!(run(&home, &["optimize"])["ok"], true);
    let types = run(
        &home,
        &[
            "sparql",
            "-q",
            &format!("SELECT ?c WHERE {{ <{alice}> a ?c }}"),
        ],
    );
    let type_values: Vec<String> = types["results"]["bindings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|b| b["c"]["value"].as_str().unwrap().to_string())
        .collect();
    assert!(type_values.contains(&"urn:onto:Person".to_string()));

    let recall = run(&home, &["recall", "Alice", "--budget", "1000"]);
    assert_eq!(recall["stale_inferred"], false);
    assert!(!recall["chunks"].as_array().unwrap().is_empty());
    assert!(recall["entities"]
        .as_array()
        .unwrap()
        .iter()
        .any(|e| e["label"] == "Alice"));
    assert!(recall["facts"]
        .as_array()
        .unwrap()
        .iter()
        .any(|f| f["p"] == "urn:onto:worksFor"));
    let fact = recall["facts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["p"] == "urn:onto:worksFor")
        .expect("worksFor fact");
    assert_eq!(fact["inferred"], false);
    assert_eq!(fact["claims"][0]["chunk_id"], alice_chunk);
    assert!(fact["claims"][0]["path"]
        .as_str()
        .unwrap()
        .ends_with("alice.md"));

    let got = run(&home, &["get", &alice]);
    let edge = got["out"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["p"] == "urn:onto:worksFor")
        .expect("worksFor edge");
    assert_eq!(edge["inferred"], false);
    assert_eq!(edge["claims"][0]["chunk_id"], alice_chunk);

    // 5. Chunk-level incremental ingest and precise retraction.
    fs::write(
        &md,
        "<!-- page: 1 -->\n# Team\n\nAlice works at Gamma.\n\n<!-- page: 2 -->\nRust is used.\n",
    )
    .expect("rewrite md");
    let reingested = run(&home, &["ingest", md.to_str().unwrap()]);
    assert_eq!(reingested["changed_chunks"], 1);
    assert!(reingested["kept_chunks"].as_i64().unwrap() >= 1);
    assert_eq!(reingested["removed_chunks"], 1);
    let works_for = run(
        &home,
        &[
            "sparql",
            "-q",
            "SELECT (COUNT(*) AS ?n) WHERE { ?s <urn:onto:worksFor> ?o }",
        ],
    );
    assert_eq!(count(&works_for), 0, "old claim must be retracted");

    let new_chunk = reingested["documents"][0]["chunks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["changed"] == true)
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();

    // 6. Unknown predicate goes to proposal, approval backfills the claim.
    let unknown = home.join("unknown.jsonl");
    fs::write(
        &unknown,
        format!(
            "{}\n",
            serde_json::json!({"op":"claim","s":alice,"p":"urn:onto:likes","o":beta,"o_kind":"iri","chunk":new_chunk})
        ),
    )
    .expect("write unknown");
    let pending = run(&home, &["apply", "--file", unknown.to_str().unwrap()]);
    assert_eq!(pending["pending"], 1);
    let proposals = run(&home, &["proposals", "--status", "pending"]);
    let proposal = &proposals["proposals"].as_array().unwrap()[0];
    assert_eq!(proposal["iri"], "urn:onto:likes");
    let id = proposal["id"].as_i64().unwrap();
    let approved = run(&home, &["approve", &id.to_string()]);
    assert_eq!(approved["backfilled"], 1);
    let likes = run(
        &home,
        &[
            "sparql",
            "-q",
            "SELECT (COUNT(*) AS ?n) WHERE { ?s <urn:onto:likes> ?o }",
        ],
    );
    assert_eq!(count(&likes), 1);

    // 7. Find and snapshot.
    let found = run(&home, &["find", "Alice"]);
    assert!(found["results"]
        .as_array()
        .unwrap()
        .iter()
        .any(|r| r["iri"] == alice));

    let dest = home.join("snapshot");
    let backup = run(&home, &["backup", dest.to_str().unwrap()]);
    assert_eq!(backup["ok"], true);
    assert!(dest.join("manifest.json").is_file());
    assert!(dest.join("kb.sqlite").is_file());
    assert!(dest.join("store").is_dir());
    let backup_db = rusqlite::Connection::open(dest.join("kb.sqlite")).expect("backup db");
    let docs: i64 = backup_db
        .query_row("SELECT COUNT(*) FROM document", [], |r| r.get(0))
        .expect("backup count");
    assert!(docs >= 1);

    let export = home.join("export.trig");
    let exported = run(
        &home,
        &[
            "export",
            "--format",
            "trig",
            "--file",
            export.to_str().unwrap(),
        ],
    );
    assert_eq!(exported["ok"], true);
    let export_text = fs::read_to_string(&export).expect("export read");
    assert!(export_text.contains("urn:onto:Person"));

    // A functional property with two overlapping values must be reported.
    let tbox = home.join("functional.jsonl");
    fs::write(
        &tbox,
        "{\"s\":\"onto:worksFor\",\"p\":\"rdf:type\",\"o\":\"owl:FunctionalProperty\",\"o_kind\":\"iri\"}\n",
    )
    .expect("tbox functional");
    run(&home, &["tbox", "--file", tbox.to_str().unwrap()]);
    let gamma = run(
        &home,
        &[
            "new",
            "--class",
            "urn:onto:Organization",
            "--label",
            "Gamma",
        ],
    )["iri"]
        .as_str()
        .unwrap()
        .to_string();
    let conflicting = home.join("conflicting.jsonl");
    fs::write(
        &conflicting,
        format!(
            "{}\n{}\n",
            serde_json::json!({"op":"claim","s":alice,"p":"urn:onto:worksFor","o":beta,"o_kind":"iri","chunk":new_chunk}),
            serde_json::json!({"op":"claim","s":alice,"p":"urn:onto:worksFor","o":gamma,"o_kind":"iri","chunk":new_chunk})
        ),
    )
    .expect("conflicts");
    run(&home, &["apply", "--file", conflicting.to_str().unwrap()]);
    let lint = run(&home, &["lint"]);
    assert_eq!(lint["ok"], true);
    assert_eq!(lint["healthy"], false);
    assert!(lint["errors"].as_i64().unwrap() >= 1);
    let semantics = run(&home, &["semantics", "--limit", "5"]);
    assert_eq!(semantics["ok"], true);
    assert!(semantics["coverage"].is_object());
    assert!(semantics["duplicate_labels"].is_array());

    let _ = fs::remove_dir_all(&home);
}

#[test]
fn ingest_skips_skill_metadata() {
    let Some(exe) = test_exe() else {
        eprintln!("skip: ONTO_TEST_OXIGRAPH not set");
        return;
    };
    let home = temp_home();
    let docs = home.join("docs");
    let skill = home.join(".agents/skills/onto-kb");
    let mcp_skill = home.join(".omp/plugins/cache/onto-kb/skills/onto-kb");
    fs::create_dir_all(&docs).expect("docs");
    fs::create_dir_all(&skill).expect("skill");
    fs::create_dir_all(&mcp_skill).expect("mcp skill");
    run(&home, &["--oxigraph", exe.to_str().unwrap(), "init"]);

    fs::write(docs.join("note.md"), "Alice works at Beta.\n").expect("doc");
    fs::write(
        skill.join("SKILL.md"),
        "---\nname: onto-kb\n---\nThis is skill metadata.\n",
    )
    .expect("skill");
    fs::write(
        mcp_skill.join("SKILL.md"),
        "---\nname: onto-kb\n---\nThis is installed plugin metadata.\n",
    )
    .expect("mcp skill");

    let ingested = run(&home, &["ingest", home.to_str().unwrap()]);
    let documents = ingested["documents"].as_array().unwrap();
    assert_eq!(documents.len(), 1);
    assert!(documents[0]["path"]
        .as_str()
        .unwrap()
        .ends_with("note.md"));

    let _ = fs::remove_dir_all(&home);
}

#[test]
fn mcp_stdio_tools() {
    let Some(exe) = test_exe() else {
        eprintln!("skip: ONTO_TEST_OXIGRAPH not set");
        return;
    };
    let home = temp_home();
    run(&home, &["--oxigraph", exe.to_str().unwrap(), "init"]);

    let mut child = Command::new(env!("CARGO_BIN_EXE_onto"))
        .args(["--home", home.to_str().unwrap(), "mcp"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn mcp");
    let input = [
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}"#,
        r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}"#,
        r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"onto_doctor","arguments":{}}}"#,
    ]
    .join("\n")
        + "\n";
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .expect("write mcp");
    let out = child.wait_with_output().expect("wait mcp");
    assert!(
        out.status.success(),
        "mcp failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let messages: Vec<Value> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(|line| serde_json::from_str(line).expect("json line"))
        .collect();
    assert!(messages.iter().any(|m| m["id"] == 2));
    let tools = messages
        .iter()
        .find(|m| m["id"] == 2)
        .and_then(|m| m["result"]["tools"].as_array())
        .expect("tools");
    assert!(tools.iter().any(|t| t["name"] == "onto_recall"));
    let doctor = messages
        .iter()
        .find(|m| m["id"] == 3)
        .and_then(|m| m["result"]["structuredContent"].as_object())
        .expect("doctor result");
    assert_eq!(doctor["ok"], true);

    let _ = fs::remove_dir_all(&home);
}

#[test]
fn local_dot_onto_is_autodetected() {
    let Some(exe) = test_exe() else {
        eprintln!("skip: ONTO_TEST_OXIGRAPH not set");
        return;
    };
    let root = temp_home();
    fs::create_dir_all(&root).expect("root");

    let init = Command::new(env!("CARGO_BIN_EXE_onto"))
        .current_dir(&root)
        .env_remove("ONTO_HOME")
        .args(["--home", ".onto", "--oxigraph", exe.to_str().unwrap(), "init"])
        .output()
        .expect("spawn init");
    assert!(
        init.status.success(),
        "init failed: {}",
        String::from_utf8_lossy(&init.stderr)
    );

    let doctor = Command::new(env!("CARGO_BIN_EXE_onto"))
        .current_dir(&root)
        .env_remove("ONTO_HOME")
        .arg("doctor")
        .output()
        .expect("spawn doctor");
    assert!(
        doctor.status.success(),
        "doctor failed: {}",
        String::from_utf8_lossy(&doctor.stderr)
    );
    let value: Value = serde_json::from_slice(&doctor.stdout).expect("doctor json");
    assert!(value["home"]
        .as_str()
        .unwrap()
        .replace('\\', "/")
        .ends_with("/.onto"));

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn code_and_chinese_chunks() {
    let Some(exe) = test_exe() else {
        eprintln!("skip: ONTO_TEST_OXIGRAPH not set");
        return;
    };
    let home = temp_home();
    let docs = home.join("docs");
    fs::create_dir_all(&docs).expect("docs");
    run(&home, &["--oxigraph", exe.to_str().unwrap(), "init"]);

    fs::write(
        docs.join("lib.rs"),
        "use std::fmt;\n\npub struct Foo { x: i32 }\n\nimpl Foo {\n    pub fn new(x: i32) -> Self { Self { x } }\n    pub fn double(&self) -> i32 { self.x * 2 }\n}\n\nfn helper() -> i32 { 42 }\n",
    )
    .expect("rs");
    fs::write(
        docs.join("cn.md"),
        "<!-- page: 7 -->\n# 项目阿尔法\n爱丽丝在贝塔公司工作，参与阿尔法项目。\n",
    )
    .expect("cn");

    let ingested = run(&home, &["ingest", docs.to_str().unwrap()]);
    let rust_doc = ingested["documents"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["title"] == "lib")
        .unwrap();
    let rust_doc_id = rust_doc["id"].as_str().unwrap();
    let rust_chunks = run(&home, &["chunks", "--doc", rust_doc_id]);
    let rust_items = rust_chunks["chunks"].as_array().unwrap();
    assert!(rust_items.iter().all(|c| c["language"] == "rust"));
    assert!(rust_items
        .iter()
        .any(|c| c["content"].as_str().unwrap().contains("fn helper")));
    assert!(rust_items
        .iter()
        .any(|c| c["content"].as_str().unwrap().contains("fn double")));

    let cn = run(&home, &["recall", "阿尔法", "--budget", "500"]);
    assert!(cn["chunks"]
        .as_array()
        .unwrap()
        .iter()
        .any(|c| c["content"].as_str().unwrap().contains("阿尔法")));
    let cn2 = run(&home, &["recall", "贝塔", "--budget", "500"]);
    assert!(cn2["chunks"]
        .as_array()
        .unwrap()
        .iter()
        .any(|c| c["content"].as_str().unwrap().contains("贝塔")));

    let _ = fs::remove_dir_all(&home);
}

#[test]
fn tbox_transitive_and_as_of() {
    let Some(exe) = test_exe() else {
        eprintln!("skip: ONTO_TEST_OXIGRAPH not set");
        return;
    };
    let home = temp_home();
    let docs = home.join("docs");
    fs::create_dir_all(&docs).expect("docs");
    run(&home, &["--oxigraph", exe.to_str().unwrap(), "init"]);

    let md = docs.join("time.md");
    fs::write(&md, "Alice works at Beta.\n").expect("write md");
    let ingested = run(&home, &["ingest", md.to_str().unwrap()]);
    let doc_id = ingested["documents"][0]["id"].as_str().unwrap().to_string();
    let chunks = run(&home, &["chunks", "--doc", &doc_id]);
    let chunk = chunks["chunks"].as_array().unwrap()[0]["id"]
        .as_str()
        .unwrap()
        .to_string();

    // Trusted TBox axiom with prefixed names.
    let tbox = home.join("tbox.jsonl");
    fs::write(
        &tbox,
        "{\"s\":\"onto:partOf\",\"p\":\"rdf:type\",\"o\":\"owl:TransitiveProperty\",\"o_kind\":\"iri\"}\n",
    )
    .expect("tbox");
    assert_eq!(
        run(&home, &["tbox", "--file", tbox.to_str().unwrap()])["applied"],
        1
    );

    let a = run(
        &home,
        &["new", "--class", "urn:onto:Project", "--label", "A"],
    )["iri"]
        .as_str()
        .unwrap()
        .to_string();
    let b = run(
        &home,
        &["new", "--class", "urn:onto:Project", "--label", "B"],
    )["iri"]
        .as_str()
        .unwrap()
        .to_string();
    let c = run(
        &home,
        &["new", "--class", "urn:onto:Project", "--label", "C"],
    )["iri"]
        .as_str()
        .unwrap()
        .to_string();

    let alice = run(
        &home,
        &["new", "--class", "urn:onto:Person", "--label", "Alice"],
    )["iri"]
        .as_str()
        .unwrap()
        .to_string();
    let beta = run(
        &home,
        &["new", "--class", "urn:onto:Organization", "--label", "Beta"],
    )["iri"]
        .as_str()
        .unwrap()
        .to_string();

    let claims = home.join("claims.jsonl");
    fs::write(
        &claims,
        format!(
            "{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n",
            serde_json::json!({"op":"claim","s":a,"p":"urn:onto:partOf","o":b,"o_kind":"iri","chunk":chunk}),
            serde_json::json!({"op":"claim","s":b,"p":"urn:onto:partOf","o":c,"o_kind":"iri","chunk":chunk}),
            serde_json::json!({"op":"claim","s":alice,"p":"urn:onto:worksFor","o":beta,"o_kind":"iri","chunk":chunk,"valid_from":"2020-01-01","valid_to":"2020-12-31"}),
            serde_json::json!({"op":"claim","s":chunk,"p":"urn:onto:mentions","o":alice,"o_kind":"iri","chunk":chunk}),
            serde_json::json!({"op":"claim","s":chunk,"p":"urn:onto:mentions","o":beta,"o_kind":"iri","chunk":chunk}),
            serde_json::json!({"op":"claim","s":chunk,"p":"urn:onto:mentions","o":a,"o_kind":"iri","chunk":chunk}),
            serde_json::json!({"op":"claim","s":chunk,"p":"urn:onto:mentions","o":b,"o_kind":"iri","chunk":chunk}),
            serde_json::json!({"op":"claim","s":chunk,"p":"urn:onto:mentions","o":c,"o_kind":"iri","chunk":chunk})
        ),
    )
    .expect("claims");
    assert_eq!(
        run(&home, &["apply", "--file", claims.to_str().unwrap()])["applied"],
        8
    );

    run(&home, &["reason"]);
    let transitive = run(
        &home,
        &[
            "sparql",
            "-q",
            &format!("SELECT (COUNT(*) AS ?n) WHERE {{ <{a}> <urn:onto:partOf> ?o }}"),
        ],
    );
    assert_eq!(count(&transitive), 2, "partOf must be transitive");

    let recalled = run(&home, &["recall", "Alice", "--budget", "800"]);
    let asserted = recalled["facts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["s"] == a.as_str() && f["o"] == b.as_str())
        .expect("asserted A partOf B");
    assert_eq!(asserted["inferred"], false);
    let inferred = recalled["facts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["s"] == a.as_str() && f["o"] == c.as_str())
        .expect("inferred A partOf C");
    assert_eq!(inferred["inferred"], true);

    let got = run(&home, &["get", &a]);
    let inferred_edge = got["out"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["p"] == "urn:onto:partOf" && e["o"] == c.as_str())
        .expect("inferred get edge");
    assert_eq!(inferred_edge["inferred"], true);
    let asserted_edge = got["out"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["p"] == "urn:onto:partOf" && e["o"] == b.as_str())
        .expect("asserted get edge");
    assert_eq!(asserted_edge["inferred"], false);
    assert_eq!(asserted_edge["claims"][0]["chunk_id"], chunk);

    let before = run(
        &home,
        &[
            "recall",
            "Alice",
            "--budget",
            "800",
            "--as-of",
            "2021-01-01",
        ],
    );
    assert!(
        !before["facts"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["p"] == "urn:onto:worksFor"),
        "expired fact must be filtered by --as-of"
    );

    let during = run(
        &home,
        &[
            "recall",
            "Alice",
            "--budget",
            "800",
            "--as-of",
            "2020-06-01",
        ],
    );
    assert!(
        during["facts"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["p"] == "urn:onto:worksFor"),
        "valid fact must survive --as-of"
    );

    let _ = fs::remove_dir_all(&home);
}

#[test]
fn recall_multi_term_title_and_entity_fallback() {
    let Some(exe) = test_exe() else {
        eprintln!("skip: ONTO_TEST_OXIGRAPH not set");
        return;
    };
    let home = temp_home();
    let docs = home.join("docs");
    fs::create_dir_all(&docs).expect("docs");
    run(&home, &["--oxigraph", exe.to_str().unwrap(), "init"]);

    let md = docs.join("dify-迁移.md");
    fs::write(&md, "# 迁移\n\n先备份数据库，再迁移工作空间。\n").expect("md");
    let ingested = run(&home, &["ingest", md.to_str().unwrap()]);
    let doc_id = ingested["documents"][0]["id"].as_str().unwrap().to_string();
    let chunk = run(&home, &["chunks", "--doc", &doc_id])["chunks"]
        .as_array()
        .unwrap()[0]["id"]
        .as_str()
        .unwrap()
        .to_string();

    let amazon = run(
        &home,
        &["new", "--class", "urn:onto:Topic", "--label", "Amazon EKS"],
    )["iri"]
        .as_str()
        .unwrap()
        .to_string();
    let k8s = run(
        &home,
        &["new", "--class", "urn:onto:Topic", "--label", "Kubernetes"],
    )["iri"]
        .as_str()
        .unwrap()
        .to_string();
    let claims = home.join("claims.jsonl");
    fs::write(
        &claims,
        format!(
            "{}\n",
            serde_json::json!({"op":"claim","s":amazon,"p":"urn:onto:partOf","o":k8s,"o_kind":"iri","chunk":chunk,"confidence":0.9,"evidence":"Amazon EKS runs on Kubernetes"})
        ),
    )
    .expect("claims");
    run(&home, &["apply", "--file", claims.to_str().unwrap()]);
    run(&home, &["reason"]);

    let multi = run(&home, &["recall", "dify 迁移", "--limit", "4"]);
    assert!(multi["chunks"]
        .as_array()
        .unwrap()
        .iter()
        .any(|c| c["path"].as_str().unwrap().ends_with("dify-迁移.md")));

    let entity = run(&home, &["recall", "Amazon EKS", "--limit", "4"]);
    let fact = entity["facts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["s"] == amazon.as_str())
        .expect("direct entity fact");
    assert_eq!(fact["p_label"], "属于");
    assert_eq!(fact["o"], k8s.as_str());

    let compact = run(
        &home,
        &["recall", "Amazon EKS", "--compact", "--facts-limit", "1"],
    );
    assert_eq!(compact["facts"].as_array().unwrap().len(), 1);
    assert!(compact["facts"][0].get("claims").is_none());
    assert!(compact["facts"][0].get("path").is_some());

    let _ = fs::remove_dir_all(&home);
}

#[test]
fn retract_by_claim_and_chunk() {
    let Some(exe) = test_exe() else {
        eprintln!("skip: ONTO_TEST_OXIGRAPH not set");
        return;
    };
    let home = temp_home();
    let docs = home.join("docs");
    fs::create_dir_all(&docs).expect("docs");
    run(&home, &["--oxigraph", exe.to_str().unwrap(), "init"]);

    let md = docs.join("retract.md");
    fs::write(&md, "Alice works at Beta. Alice works at Gamma.\n").expect("md");
    let ingested = run(&home, &["ingest", md.to_str().unwrap()]);
    let doc_id = ingested["documents"][0]["id"].as_str().unwrap().to_string();
    let chunk = run(&home, &["chunks", "--doc", &doc_id])["chunks"]
        .as_array()
        .unwrap()[0]["id"]
        .as_str()
        .unwrap()
        .to_string();

    let alice = run(
        &home,
        &["new", "--class", "urn:onto:Person", "--label", "Alice"],
    )["iri"]
        .as_str()
        .unwrap()
        .to_string();
    let beta = run(
        &home,
        &["new", "--class", "urn:onto:Organization", "--label", "Beta"],
    )["iri"]
        .as_str()
        .unwrap()
        .to_string();
    let gamma = run(
        &home,
        &["new", "--class", "urn:onto:Organization", "--label", "Gamma"],
    )["iri"]
        .as_str()
        .unwrap()
        .to_string();

    let claims = home.join("claims.jsonl");
    fs::write(
        &claims,
        format!(
            "{}\n{}\n{}\n{}\n{}\n",
            serde_json::json!({"op":"claim","s":alice,"p":"urn:onto:worksFor","o":beta,"o_kind":"iri","chunk":chunk,"confidence":0.4}),
            serde_json::json!({"op":"claim","s":alice,"p":"urn:onto:worksFor","o":gamma,"o_kind":"iri","chunk":chunk,"confidence":0.4}),
            serde_json::json!({"op":"claim","s":chunk,"p":"urn:onto:mentions","o":alice,"o_kind":"iri","chunk":chunk}),
            serde_json::json!({"op":"claim","s":chunk,"p":"urn:onto:mentions","o":beta,"o_kind":"iri","chunk":chunk}),
            serde_json::json!({"op":"claim","s":chunk,"p":"urn:onto:mentions","o":gamma,"o_kind":"iri","chunk":chunk})
        ),
    )
    .expect("claims");
    assert_eq!(
        run(&home, &["apply", "--file", claims.to_str().unwrap()])["applied"],
        5
    );

    let db = rusqlite::Connection::open(home.join("kb.sqlite")).expect("db");
    let beta_claim: i64 = db
        .query_row(
            "SELECT id FROM claim WHERE p = 'urn:onto:worksFor' AND o = ?1",
            [&beta],
            |r| r.get(0),
        )
        .expect("beta claim");
    drop(db);

    let documents = run(&home, &["documents"]);
    let doc_row = documents["documents"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["id"] == doc_id.as_str())
        .expect("document row");
    assert_eq!(doc_row["chunks"], 1);
    assert_eq!(doc_row["pending_chunks"], 0);
    assert_eq!(doc_row["claims"], 5);
    assert_eq!(doc_row["relations"], 2);
    let gaps = run(&home, &["documents", "--without-relations"]);
    assert!(gaps["documents"].as_array().unwrap().is_empty());

    let low = run(&home, &["claims", "--low"]);
    assert_eq!(low["claims"].as_array().unwrap().len(), 2);
    assert!(low["claims"]
        .as_array()
        .unwrap()
        .iter()
        .all(|c| c["confidence"].as_f64().unwrap() < 0.7));
    let chunk_claims = run(&home, &["claims", "--chunk", &chunk]);
    assert_eq!(chunk_claims["claims"].as_array().unwrap().len(), 5);

    let build = home.join("build.html");
    run(&home, &["viz", "build", "--out", build.to_str().unwrap()]);
    let html = fs::read_to_string(&build).expect("build");
    assert!(html.contains("低置信事实"));
    assert!(html.contains(&beta_claim.to_string()));

    let retracted = run(&home, &["retract", "--claim", &beta_claim.to_string()]);
    assert_eq!(retracted["triple_removed"], true);
    assert_eq!(retracted["chunk_requeued"], false);
    let works_for = run(
        &home,
        &[
            "sparql",
            "-q",
            "SELECT (COUNT(*) AS ?n) WHERE { ?s <urn:onto:worksFor> ?o }",
        ],
    );
    assert_eq!(count(&works_for), 1);
    let low = run(&home, &["claims", "--low"]);
    assert_eq!(low["claims"].as_array().unwrap().len(), 1);
    let chunk_claims = run(&home, &["claims", "--chunk", &chunk]);
    assert_eq!(chunk_claims["claims"].as_array().unwrap().len(), 4);
    let pending = run(&home, &["chunks", "--doc", &doc_id, "--pending"]);
    assert!(pending["chunks"].as_array().unwrap().is_empty());
    let stale = run(&home, &["recall", "Alice", "--budget", "500"]);
    assert_eq!(stale["stale_inferred"], true);

    let retracted = run(&home, &["retract", "--chunk", &chunk]);
    assert_eq!(retracted["triples_removed"], 4);
    let works_for = run(
        &home,
        &[
            "sparql",
            "-q",
            "SELECT (COUNT(*) AS ?n) WHERE { ?s <urn:onto:worksFor> ?o }",
        ],
    );
    assert_eq!(count(&works_for), 0);
    let chunk_claims = run(&home, &["claims", "--chunk", &chunk]);
    assert!(chunk_claims["claims"].as_array().unwrap().is_empty());
    let chunks = run(&home, &["chunks", "--doc", &doc_id]);
    let chunk_row = chunks["chunks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["id"] == chunk.as_str())
        .expect("chunk");
    assert_eq!(chunk_row["done"], false);
    let gaps = run(&home, &["documents", "--without-relations"]);
    assert!(gaps["documents"]
        .as_array()
        .unwrap()
        .iter()
        .any(|d| d["id"] == doc_id.as_str()));

    let build = home.join("build2.html");
    run(&home, &["viz", "build", "--out", build.to_str().unwrap()]);
    let html = fs::read_to_string(&build).expect("build2");
    assert!(!html.contains("0.40"));

    let _ = fs::remove_dir_all(&home);
}

#[test]
fn viz_snapshots_are_read_only_html() {
    let Some(exe) = test_exe() else {
        eprintln!("skip: ONTO_TEST_OXIGRAPH not set");
        return;
    };
    let home = temp_home();
    let docs = home.join("docs");
    fs::create_dir_all(&docs).expect("docs");
    run(&home, &["--oxigraph", exe.to_str().unwrap(), "init"]);

    let md = docs.join("viz.md");
    fs::write(
        &md,
        "<!-- page: 1 -->\n# Team\n\nAlice works at Beta.\n\nMarker <b>Bold</b> <script>alert(1)</script>.\n",
    )
    .expect("md");
    let ingested = run(&home, &["ingest", md.to_str().unwrap()]);
    let doc_id = ingested["documents"][0]["id"].as_str().unwrap().to_string();
    let chunks = run(&home, &["chunks", "--doc", &doc_id]);
    let chunk_list = chunks["chunks"].as_array().unwrap();
    let alice_chunk = chunk_list
        .iter()
        .find(|c| c["content"].as_str().unwrap().contains("Alice works"))
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    let marker_chunk = chunk_list
        .iter()
        .find(|c| c["content"].as_str().unwrap().contains("Marker"))
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();

    let alice = run(
        &home,
        &["new", "--class", "urn:onto:Person", "--label", "Alice"],
    )["iri"]
        .as_str()
        .unwrap()
        .to_string();
    let beta = run(
        &home,
        &["new", "--class", "urn:onto:Organization", "--label", "Beta"],
    )["iri"]
        .as_str()
        .unwrap()
        .to_string();
    let claims = home.join("claims.jsonl");
    fs::write(
        &claims,
        format!(
            "{}\n{}\n{}\n{}\n",
            serde_json::json!({"op":"claim","s":alice,"p":"urn:onto:worksFor","o":beta,"o_kind":"iri","chunk":alice_chunk}),
            serde_json::json!({"op":"claim","s":alice_chunk,"p":"urn:onto:mentions","o":alice,"o_kind":"iri","chunk":alice_chunk}),
            serde_json::json!({"op":"claim","s":alice_chunk,"p":"urn:onto:mentions","o":beta,"o_kind":"iri","chunk":alice_chunk}),
            serde_json::json!({"op":"claim","s":alice,"p":"urn:onto:likes","o":beta,"o_kind":"iri","chunk":marker_chunk})
        ),
    )
    .expect("claims");
    run(&home, &["apply", "--file", claims.to_str().unwrap()]);

    let build_html = home.join("build.html");
    let build = run(
        &home,
        &["viz", "build", "--out", build_html.to_str().unwrap()],
    );
    assert_eq!(build["ok"], true);
    let html = fs::read_to_string(&build_html).expect("build html");
    assert!(html.contains("构建快照"));
    assert!(html.contains("urn:onto:likes"));
    assert!(html.contains("&lt;b&gt;Bold"));
    assert!(html.contains("&lt;script&gt;alert(1)&lt;/script&gt;"));
    assert!(!html.contains("<script>"));

    run(&home, &["reason"]);
    let consume_html = home.join("consume.html");
    let consume = run(
        &home,
        &[
            "viz",
            "consume",
            "Alice",
            "--budget",
            "1000",
            "--out",
            consume_html.to_str().unwrap(),
        ],
    );
    assert_eq!(consume["ok"], true);
    let html = fs::read_to_string(&consume_html).expect("consume html");
    assert!(html.contains("召回快照"));
    assert!(html.contains("任职于"));
    assert!(html.contains("title=\"urn:onto:worksFor\""));
    assert!(html.contains("Alice"));
    assert!(html.contains("Beta"));
    assert!(html.contains("未声明"));
    assert!(html.contains("实体关系图"));
    assert!(html.contains("<svg"));
    assert!(html.contains("class=\"node\""));
    let facts_at = html.find("<h2>事实</h2>").expect("facts heading");
    let entities_at = html.find("<h2>实体</h2>").expect("entities heading");
    assert!(facts_at < entities_at, "facts must come before entities");
    assert!(
        !html.contains("<th>claims</th>"),
        "single claims must stay collapsed"
    );

    let _ = fs::remove_dir_all(&home);
}
