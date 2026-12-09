use std::fs;
use std::io::{self, BufRead, Write};
use std::path::PathBuf;

use serde_json::{json, Value};

use crate::apply;
use crate::config::{Config, Paths};
use crate::db;
use crate::error::{Error, Result};
use crate::ingest;
use crate::lint;
use crate::reason;
use crate::recall;
use crate::store::Oxigraph;
use crate::viz;
use crate::vocab;

const PROTOCOL_VERSION: &str = "2024-11-05";

pub fn serve(paths: Paths, oxigraph: Option<PathBuf>) -> Result<()> {
    let server = Server { paths, oxigraph };
    let stdin = io::stdin();
    let mut reader = stdin.lock();
    let mut stdout = io::stdout();
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).map_err(Error::from)? == 0 {
            break;
        }
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let msg: Value = match serde_json::from_str(line) {
            Ok(v) => v,
            Err(e) => {
                write_msg(
                    &mut stdout,
                    &json!({"jsonrpc":"2.0","id":Value::Null,"error":{"code":-32700,"message":e.to_string()}}),
                )?;
                continue;
            }
        };
        let id = msg.get("id").cloned();
        let method = msg.get("method").and_then(|v| v.as_str()).unwrap_or("");
        let params = msg.get("params").cloned().unwrap_or_else(|| json!({}));
        let response = match method {
            "initialize" => Some(json!({
                "jsonrpc":"2.0",
                "id": id.clone().unwrap_or(Value::Null),
                "result": {
                    "protocolVersion": params.get("protocolVersion").and_then(|v| v.as_str()).unwrap_or(PROTOCOL_VERSION),
                    "capabilities": {"tools": {}},
                    "serverInfo": {"name":"onto-kb","version":env!("CARGO_PKG_VERSION")},
                    "instructions": "Local ontology knowledge base. Prefer onto_* tools; do not expose internal IDs to users unless asked."
                }
            })),
            "notifications/initialized" | "notifications/cancelled" => None,
            "tools/list" => Some(json!({
                "jsonrpc":"2.0",
                "id": id.clone().unwrap_or(Value::Null),
                "result": {"tools": tool_defs()}
            })),
            "tools/call" => {
                let name = params.get("name").and_then(|v| v.as_str()).unwrap_or("");
                let args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
                let result = match server.call_tool(name, &args) {
                    Ok(v) => json!({
                        "content": [{"type":"text","text": serde_json::to_string(&v).unwrap_or_default()}],
                        "structuredContent": v,
                        "isError": false
                    }),
                    Err(e) => {
                        let v = e.to_json();
                        json!({
                            "content": [{"type":"text","text": serde_json::to_string(&v).unwrap_or_default()}],
                            "isError": true
                        })
                    }
                };
                Some(json!({"jsonrpc":"2.0","id": id.clone().unwrap_or(Value::Null),"result": result}))
            }
            "ping" => Some(json!({"jsonrpc":"2.0","id": id.clone().unwrap_or(Value::Null),"result": {}})),
            "resources/list" => Some(json!({"jsonrpc":"2.0","id": id.clone().unwrap_or(Value::Null),"result": {"resources":[]}})),
            "prompts/list" => Some(json!({"jsonrpc":"2.0","id": id.clone().unwrap_or(Value::Null),"result": {"prompts":[]}})),
            "shutdown" => Some(json!({"jsonrpc":"2.0","id": id.clone().unwrap_or(Value::Null),"result": Value::Null})),
            "exit" => break,
            _ => id.as_ref().map(|id| json!({
                "jsonrpc":"2.0","id": id,
                "error":{"code":-32601,"message":format!("unknown method {method}")}
            })),
        };
        if let Some(response) = response {
            write_msg(&mut stdout, &response)?;
        }
    }
    Ok(())
}

fn write_msg(out: &mut impl Write, value: &Value) -> Result<()> {
    writeln!(out, "{}", serde_json::to_string(value)?)?;
    out.flush()?;
    Ok(())
}

struct Server {
    paths: Paths,
    oxigraph: Option<PathBuf>,
}

impl Server {
    fn ctx(&self) -> Result<(Config, rusqlite::Connection, Oxigraph)> {
        let mut cfg = Config::load(&self.paths)?;
        if let Some(exe) = &self.oxigraph {
            cfg.oxigraph = exe.to_string_lossy().to_string();
        }
        let conn = db::open(&self.paths.db)?;
        let store = Oxigraph::new(&cfg, &self.paths);
        Ok((cfg, conn, store))
    }

    fn call_tool(&self, name: &str, args: &Value) -> Result<Value> {
        let _lock = self.paths.lock()?;
        match name {
            "onto_init" => self.init(args),
            "onto_config" => {
                let (cfg, _, _) = self.ctx()?;
                Ok(json!({
                    "ok": true, "home": self.paths.home, "db": self.paths.db,
                    "store": self.paths.store, "base_iri": cfg.base_iri,
                    "oxigraph": cfg.oxigraph, "query_timeout_s": cfg.query_timeout_s,
                    "update_timeout_s": cfg.update_timeout_s
                }))
            }
            "onto_doctor" => {
                let (cfg, conn, store) = self.ctx()?;
                let mut tables = serde_json::Map::new();
                for table in ["document", "chunk", "claim", "pending_claim", "proposal", "outbox", "entity"] {
                    tables.insert(table.to_string(), json!(db::table_count(&conn, table)?));
                }
                Ok(json!({
                    "ok": true, "home": self.paths.home, "db": self.paths.db,
                    "store": self.paths.store, "oxigraph": store.exe(),
                    "triples": store.count()?, "tables": tables,
                    "stale_inferred": db::meta_get(&conn, "reasoned")?.as_deref() != Some("1"),
                    "base_iri": cfg.base_iri
                }))
            }
            "onto_documents" => {
                let (_, conn, _) = self.ctx()?;
                ingest::list_documents(&conn, num(args, "limit", 100), boolean(args, "without_relations"))
            }
            "onto_chunks" => {
                let (_, conn, _) = self.ctx()?;
                let doc = opt_string(args, "doc");
                let pending = boolean(args, "pending");
                let all = boolean(args, "all");
                if doc.is_none() && !pending && !all {
                    return Err(Error::new("E_INVALID", "pass doc, pending, or all"));
                }
                ingest::list_chunks(&conn, doc.as_deref(), pending, num(args, "limit", 50))
            }
            "onto_claims" => {
                let (_, conn, _) = self.ctx()?;
                apply::list_claims(
                    &conn,
                    opt_string(args, "doc").as_deref(),
                    opt_string(args, "chunk").as_deref(),
                    boolean(args, "low"),
                    num(args, "limit", 50),
                )
            }
            "onto_proposals" => {
                let (_, conn, _) = self.ctx()?;
                apply::list_proposals(&conn, opt_string(args, "status").as_deref())
            }
            "onto_find" => {
                let (_, conn, _) = self.ctx()?;
                Ok(json!({"ok": true, "results": apply::find(&conn, &req_string(args, "text")?, num(args, "limit", 20))?}))
            }
            "onto_recall" => {
                let (_, conn, store) = self.ctx()?;
                recall::recall(
                    &conn,
                    &store,
                    &req_string(args, "query")?,
                    recall::RecallOptions {
                        budget: num(args, "budget", 4000),
                        limit: num(args, "limit", 8),
                        as_of: opt_string(args, "as_of").as_deref(),
                        facts_limit: num(args, "facts_limit", 40),
                        compact: args.get("compact").and_then(|v| v.as_bool()).unwrap_or(true),
                    },
                )
            }
            "onto_get" => {
                let (_, conn, store) = self.ctx()?;
                recall::get(&conn, &store, &req_string(args, "iri")?)
            }
            "onto_sparql" => {
                let (_, _, store) = self.ctx()?;
                store.query_json(&req_string(args, "query")?)
            }
            "onto_lint" => {
                let (_, conn, store) = self.ctx()?;
                lint::lint(&conn, &store)
            }
            "onto_semantics" => {
                let (_, conn, store) = self.ctx()?;
                lint::semantics(&conn, &store, num(args, "limit", 20))
            }
            "onto_ingest" => {
                let (_, conn, store) = self.ctx()?;
                ingest::ingest(&conn, &store, &PathBuf::from(req_string(args, "path")?))
            }
            "onto_new" => {
                let (_, conn, store) = self.ctx()?;
                apply::new_entity(
                    &conn, &store, &req_string(args, "class")?, opt_string(args, "label").as_deref(),
                )
            }
            "onto_apply" => {
                let (_, conn, store) = self.ctx()?;
                apply::apply_jsonl(&conn, &store, &arg_text(args, "jsonl", "file")?)
            }
            "onto_tbox" => {
                let (_, conn, store) = self.ctx()?;
                apply::add_tbox(&conn, &store, &arg_text(args, "jsonl", "file")?)
            }
            "onto_approve" | "onto_reject" => {
                let (_, conn, store) = self.ctx()?;
                apply::decide_proposal(&conn, &store, int(args, "id")?, name == "onto_approve")
            }
            "onto_retract" => {
                let (_, conn, store) = self.ctx()?;
                match (args.get("claim").and_then(|v| v.as_i64()), opt_string(args, "chunk")) {
                    (Some(id), None) => apply::retract_claim(&conn, &store, id, boolean(args, "requeue")),
                    (None, Some(chunk)) => apply::retract_chunk(&conn, &store, &chunk),
                    _ => Err(Error::new("E_INVALID", "pass exactly one of claim or chunk")),
                }
            }
            "onto_reason" => {
                let (_, conn, store) = self.ctx()?;
                reason::reason(&conn, &store)
            }
            "onto_optimize" => {
                let (_, _, store) = self.ctx()?;
                store.optimize()?;
                Ok(json!({"ok": true}))
            }
            "onto_viz_build" => {
                let (_, conn, store) = self.ctx()?;
                let snap = viz::build(&conn, &store, opt_string(args, "doc").as_deref(), num(args, "limit", 200))?;
                let out = opt_string(args, "out").unwrap_or_else(|| "build.html".to_string());
                fs::write(&out, &snap.html)?;
                Ok(json!({"ok": true, "file": out, "bytes": snap.html.len(), "summary": snap.summary}))
            }
            "onto_viz_consume" => {
                let (_, conn, store) = self.ctx()?;
                let snap = viz::consume(
                    &conn, &store, &req_string(args, "query")?, num(args, "budget", 4000),
                    num(args, "limit", 8), opt_string(args, "as_of").as_deref(),
                )?;
                let out = opt_string(args, "out").unwrap_or_else(|| "consume.html".to_string());
                fs::write(&out, &snap.html)?;
                Ok(json!({"ok": true, "file": out, "bytes": snap.html.len(), "summary": snap.summary}))
            }
            "onto_export" => {
                let (_, _, store) = self.ctx()?;
                let format = opt_string(args, "format").unwrap_or_else(|| "trig".to_string());
                if let Some(file) = opt_string(args, "file") {
                    store.dump_to_file(&PathBuf::from(&file), &format)?;
                    Ok(json!({"ok": true, "format": format, "file": file}))
                } else {
                    Ok(json!({"ok": true, "format": format, "text": store.dump_text(&format)?}))
                }
            }
            "onto_backup" => {
                let (_, conn, store) = self.ctx()?;
                let dest = PathBuf::from(req_string(args, "dest")?);
                if dest.exists() {
                    return Err(Error::new("E_EXISTS", format!("backup destination already exists: {}", dest.display())));
                }
                fs::create_dir_all(&dest)?;
                store.backup(&dest.join("store"))?;
                db::vacuum_into(&conn, &dest.join("kb.sqlite"))?;
                Ok(json!({"ok": true, "dest": dest}))
            }
            other => Err(Error::new("E_UNKNOWN_TOOL", format!("unknown tool {other}"))),
        }
    }

    fn init(&self, args: &Value) -> Result<Value> {
        self.paths.ensure()?;
        let exe = args
            .get("oxigraph")
            .and_then(|v| v.as_str())
            .map(PathBuf::from)
            .or_else(|| self.oxigraph.clone());
        let cfg = Config::load_or_create(&self.paths, exe)?;
        let conn = db::open(&self.paths.db)?;
        let store = Oxigraph::new(&cfg, &self.paths);
        let version = store.version()?;
        store.update("INSERT DATA {}")?;
        store.update(&vocab::seed_update())?;
        apply::seed_entities(&conn)?;
        if db::table_count(&conn, "claim")? == 0 {
            db::meta_set(&conn, "reasoned", "1")?;
        }
        Ok(json!({
            "ok": true, "home": self.paths.home, "db": self.paths.db,
            "store": self.paths.store, "oxigraph": cfg.oxigraph,
            "version": version, "triples": store.count()?
        }))
    }
}

fn req_string(args: &Value, key: &str) -> Result<String> {
    args.get(key)
        .and_then(|v| v.as_str())
        .map(str::to_string)
        .ok_or_else(|| Error::new("E_INVALID", format!("missing string argument {key}")))
}

fn opt_string(args: &Value, key: &str) -> Option<String> {
    args.get(key).and_then(|v| v.as_str()).map(str::to_string)
}

fn int(args: &Value, key: &str) -> Result<i64> {
    args.get(key)
        .and_then(|v| v.as_i64())
        .ok_or_else(|| Error::new("E_INVALID", format!("missing integer argument {key}")))
}

fn num(args: &Value, key: &str, default: u32) -> u32 {
    args.get(key)
        .and_then(|v| v.as_u64())
        .map(|v| v as u32)
        .unwrap_or(default)
}

fn boolean(args: &Value, key: &str) -> bool {
    args.get(key).and_then(|v| v.as_bool()).unwrap_or(false)
}

fn arg_text(args: &Value, inline: &str, file: &str) -> Result<String> {
    match (args.get(inline).and_then(|v| v.as_str()), args.get(file).and_then(|v| v.as_str())) {
        (Some(text), None) => Ok(text.to_string()),
        (None, Some(path)) => Ok(fs::read_to_string(path)?),
        (Some(_), Some(_)) => Err(Error::new("E_INVALID", format!("pass {inline} or {file}, not both"))),
        (None, None) => Err(Error::new("E_INVALID", format!("missing {inline} or {file}"))),
    }
}

fn tool(name: &str, description: &str, properties: Value, required: &[&str]) -> Value {
    json!({
        "name": name,
        "description": description,
        "inputSchema": {"type":"object","properties":properties,"required":required}
    })
}

fn tool_defs() -> Value {
    let s = json!({"type":"string"});
    let n = json!({"type":"integer","minimum":1});
    let b = json!({"type":"boolean"});
    json!([
        tool("onto_init", "Initialize the local knowledge base", json!({"oxigraph":s}), &[]),
        tool("onto_config", "Show resolved configuration", json!({}), &[]),
        tool("onto_doctor", "Check store, database, and counts", json!({}), &[]),
        tool("onto_documents", "List documents with chunk/claim/relation counts", json!({"limit":n,"without_relations":b}), &[]),
        tool("onto_chunks", "List chunks for extraction", json!({"doc":s,"pending":b,"all":b,"limit":n}), &[]),
        tool("onto_claims", "List claims with provenance", json!({"doc":s,"chunk":s,"low":b,"limit":n}), &[]),
        tool("onto_proposals", "List ontology proposals", json!({"status":s}), &[]),
        tool("onto_find", "Find entities, classes, and properties", json!({"text":s,"limit":n}), &["text"]),
        tool("onto_recall", "Recall chunks, entities, facts, and provenance", json!({"query":s,"budget":n,"limit":n,"as_of":s,"facts_limit":n,"compact":b}), &["query"]),
        tool("onto_get", "Get an entity's outgoing and incoming edges", json!({"iri":s}), &["iri"]),
        tool("onto_sparql", "Run a read-only SPARQL query", json!({"query":s}), &["query"]),
        tool("onto_lint", "Report memory quality and coverage", json!({}), &[]),
        tool("onto_semantics", "Semantic review queue: duplicates, gaps, low-confidence claims, proposals", json!({"limit":n}), &[]),
        tool("onto_ingest", "Chunk a file or directory", json!({"path":s}), &["path"]),
        tool("onto_new", "Create an opaque entity IRI", json!({"class":s,"label":s}), &["class"]),
        tool("onto_apply", "Apply entities/claims JSONL", json!({"jsonl":s,"file":s}), &[]),
        tool("onto_tbox", "Assert trusted TBox JSONL", json!({"jsonl":s,"file":s}), &[]),
        tool("onto_approve", "Approve a proposal and backfill pending claims", json!({"id":n}), &["id"]),
        tool("onto_reject", "Reject a proposal", json!({"id":n}), &["id"]),
        tool("onto_retract", "Retract a claim or a chunk's claims", json!({"claim":n,"chunk":s,"requeue":b}), &[]),
        tool("onto_reason", "Rebuild inferred triples", json!({}), &[]),
        tool("onto_optimize", "Compact the graph store", json!({}), &[]),
        tool("onto_viz_build", "Write a read-only build snapshot", json!({"doc":s,"out":s,"limit":n}), &[]),
        tool("onto_viz_consume", "Write a read-only recall snapshot", json!({"query":s,"budget":n,"limit":n,"as_of":s,"out":s}), &["query"]),
        tool("onto_export", "Export RDF", json!({"format":s,"file":s}), &[]),
        tool("onto_backup", "Create a consistent backup", json!({"dest":s}), &["dest"])
    ])
}
