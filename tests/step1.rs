use std::path::PathBuf;
use std::process::Command;

use onto_klg::apply;
use onto_klg::config::{Config, Paths};
use onto_klg::db;
use onto_klg::store::Oxigraph;

fn test_exe() -> Option<PathBuf> {
    std::env::var_os("ONTO_TEST_OXIGRAPH")
        .map(PathBuf::from)
        .filter(|p| p.is_file())
}

fn temp_home(name: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    std::env::temp_dir().join(format!(
        "onto-test-{}-{}-{}",
        name,
        std::process::id(),
        nanos
    ))
}

fn config_for(exe: &PathBuf) -> Config {
    Config {
        schema_version: 1,
        base_iri: "urn:onto:".to_string(),
        oxigraph: exe.to_string_lossy().to_string(),
        query_timeout_s: 20,
        update_timeout_s: 60,
        recall_budget_tokens: 4000,
    }
}

#[test]
fn store_roundtrip_and_backup() {
    let Some(exe) = test_exe() else {
        eprintln!("skip: ONTO_TEST_OXIGRAPH not set");
        return;
    };
    let home = temp_home("store");
    let paths = Paths::resolve(Some(home.clone())).expect("paths");
    paths.ensure().expect("ensure");
    let cfg = config_for(&exe);
    let store = Oxigraph::new(&cfg, &paths);

    store
        .update(
            "INSERT DATA {
                <urn:a> <urn:p> <urn:b> .
                <urn:b> <urn:p> <urn:c> .
                <urn:a> <urn:label> \"alpha\" .
            }",
        )
        .expect("update");
    assert_eq!(store.count().expect("count"), 3);

    let value = store
        .query_json("SELECT ?o WHERE { <urn:a> <urn:p>+ ?o } ORDER BY ?o")
        .expect("query");
    let bindings = value
        .pointer("/results/bindings")
        .and_then(|v| v.as_array())
        .expect("bindings");
    assert_eq!(bindings.len(), 2);

    let reopened = Oxigraph::new(&cfg, &paths);
    assert_eq!(reopened.count().expect("reopen count"), 3);

    let backup = home.join("snapshot");
    store.backup(&backup).expect("backup");
    let mut backup_paths = paths.clone();
    backup_paths.store = backup;
    let backed_up = Oxigraph::new(&cfg, &backup_paths);
    assert_eq!(backed_up.count().expect("backup count"), 3);

    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn bulk_outbox_load() {
    let Some(exe) = test_exe() else {
        eprintln!("skip: ONTO_TEST_OXIGRAPH not set");
        return;
    };
    let home = temp_home("bulk");
    let paths = Paths::resolve(Some(home.clone())).expect("paths");
    paths.ensure().expect("ensure");
    let cfg = config_for(&exe);
    let store = Oxigraph::new(&cfg, &paths);
    let conn = db::open(&paths.db).expect("db");

    for i in 0..1500 {
        apply::enqueue(
            &conn,
            "ins",
            &format!("urn:s:{i}"),
            "urn:p",
            &format!("urn:o:{i}"),
            "iri",
            "",
            "",
        )
        .expect("enqueue");
    }
    let flushed = apply::flush_outbox(&conn, &store).expect("flush");
    assert_eq!(flushed, 1500);
    assert_eq!(store.count().expect("count"), 1500);
    assert_eq!(db::table_count(&conn, "outbox").expect("outbox"), 0);

    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn cli_init_sparql_backup() {
    let Some(exe) = test_exe() else {
        eprintln!("skip: ONTO_TEST_OXIGRAPH not set");
        return;
    };
    let home = temp_home("cli");
    let home_s = home.to_string_lossy().to_string();
    let exe_s = exe.to_string_lossy().to_string();
    let bin = env!("CARGO_BIN_EXE_onto");

    let init = Command::new(bin)
        .args(["--home", &home_s, "--oxigraph", &exe_s, "init"])
        .output()
        .expect("init");
    assert!(
        init.status.success(),
        "init stderr: {}",
        String::from_utf8_lossy(&init.stderr)
    );

    let query = Command::new(bin)
        .args([
            "--home",
            &home_s,
            "sparql",
            "-q",
            "SELECT (COUNT(*) AS ?n) WHERE { ?s ?p ?o }",
        ])
        .output()
        .expect("sparql");
    assert!(
        query.status.success(),
        "sparql stderr: {}",
        String::from_utf8_lossy(&query.stderr)
    );
    let json: serde_json::Value = serde_json::from_slice(&query.stdout).expect("json");
    let count = json
        .pointer("/results/bindings/0/n/value")
        .and_then(|v| v.as_str())
        .and_then(|v| v.parse::<i64>().ok())
        .expect("count");
    assert!(count >= 50, "expected seeded TBox triples, got {count}");

    let write = Command::new(bin)
        .args([
            "--home",
            &home_s,
            "sparql",
            "-q",
            "INSERT DATA { <urn:x> <urn:p> <urn:y> }",
        ])
        .output()
        .expect("sparql update");
    assert!(!write.status.success());
    let err: serde_json::Value = serde_json::from_slice(&write.stderr).expect("error json");
    assert_eq!(err["ok"], serde_json::json!(false));

    let backup = home.join("bk");
    let backup_s = backup.to_string_lossy().to_string();
    let out = Command::new(bin)
        .args(["--home", &home_s, "backup", &backup_s])
        .output()
        .expect("backup");
    assert!(
        out.status.success(),
        "backup stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(backup.join("manifest.json").is_file());
    assert!(backup.join("kb.sqlite").is_file());
    assert!(backup.join("store").is_dir());

    let _ = std::fs::remove_dir_all(&home);
}
