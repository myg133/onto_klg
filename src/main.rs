use clap::{Parser, Subcommand};
use serde_json::{json, Value};
use std::fs;
use std::io::Read;
use std::path::PathBuf;

use onto_klg::apply;
use onto_klg::config::{Config, Paths};
use onto_klg::db;
use onto_klg::error::{Error, Result};
use onto_klg::ingest;
use onto_klg::lint;
use onto_klg::mcp;
use onto_klg::reason;
use onto_klg::recall;
use onto_klg::store::Oxigraph;
use onto_klg::viz;
use onto_klg::vocab;

#[derive(Parser)]
#[command(name = "onto", version, about = "Local ontology-backed agent memory")]
struct Cli {
    /// Onto home directory (default: ./.onto if present, else ~/.onto)
    #[arg(long, global = true, env = "ONTO_HOME")]
    home: Option<PathBuf>,

    /// Path to oxigraph executable (default: <home>/bin/oxigraph or PATH)
    #[arg(long, global = true, env = "ONTO_OXIGRAPH")]
    oxigraph: Option<PathBuf>,

    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Create the home, config, SQLite schema, and verify Oxigraph
    Init,
    /// Check config, store, database, and Oxigraph
    Doctor,
    /// Print resolved configuration
    Config,
    /// Run a read-only SPARQL query (SELECT/ASK)
    Sparql {
        #[arg(short, long)]
        query: Option<String>,
        #[arg(long)]
        file: Option<PathBuf>,
    },
    /// Chunk a file or directory into the document store
    Ingest { path: PathBuf },
    /// List chunks for extraction (pending only by default)
    Chunks {
        #[arg(long)]
        doc: Option<String>,
        #[arg(long, conflicts_with = "all")]
        pending: bool,
        /// List all chunks, including already processed ones
        #[arg(long, conflicts_with = "pending")]
        all: bool,
        #[arg(long, default_value_t = 50)]
        limit: u32,
    },
    /// List documents with chunk, pending, claim, and relation counts
    Documents {
        #[arg(long, default_value_t = 100)]
        limit: u32,
        /// Only documents with no non-mention claims
        #[arg(long)]
        without_relations: bool,
    },
    /// List claims with provenance; use --low for low-confidence review
    Claims {
        #[arg(long)]
        doc: Option<String>,
        #[arg(long)]
        chunk: Option<String>,
        /// Only claims with confidence < 0.7
        #[arg(long)]
        low: bool,
        #[arg(long, default_value_t = 50)]
        limit: u32,
    },
    /// Apply extracted entities and claims from JSONL on stdin
    Apply {
        #[arg(long)]
        file: Option<PathBuf>,
    },
    /// Create a new entity IRI and its label/type
    New {
        #[arg(long)]
        class: String,
        #[arg(long)]
        label: Option<String>,
    },
    /// Search entities, classes, and properties by label or IRI
    Find {
        text: String,
        #[arg(long, default_value_t = 20)]
        limit: u32,
    },
    /// Rebuild inferred triples (OWL 2 RL subset)
    Reason,
    /// Recall chunks, entities, and facts for a query
    Recall {
        query: String,
        #[arg(long, default_value_t = 4000)]
        budget: u32,
        #[arg(long, default_value_t = 8)]
        limit: u32,
        #[arg(long)]
        as_of: Option<String>,
        /// Maximum facts returned; compact mode omits per-fact claim details
        #[arg(long, default_value_t = 40)]
        facts_limit: u32,
        #[arg(long)]
        compact: bool,
    },
    /// Show an entity's outgoing and incoming edges
    Get { iri: String },
    /// List ontology proposals (default: all)
    Proposals {
        #[arg(long)]
        status: Option<String>,
    },
    /// Approve a proposal and backfill pending claims
    Approve { id: i64 },
    /// Reject a proposal
    Reject { id: i64 },
    /// Assert trusted TBox axioms from JSONL (subClassOf, equivalentClass, inverseOf, ...)
    Tbox {
        #[arg(long)]
        file: Option<PathBuf>,
    },
    /// Retract one claim by id, or every claim in a chunk
    Retract {
        #[arg(long, conflicts_with = "chunk")]
        claim: Option<i64>,
        #[arg(long, conflicts_with = "claim")]
        chunk: Option<String>,
        /// Also re-open the claim's chunk for extraction
        #[arg(long)]
        requeue: bool,
    },
    /// Report memory quality issues (disjoint, functional, domain/range, stale)
    Lint,
    /// Semantic review queue: duplicates, gaps, low-confidence claims, proposals
    Semantics {
        #[arg(long, default_value_t = 20)]
        limit: u32,
    },
    /// Generate read-only HTML snapshots for human review
    Viz {
        #[command(subcommand)]
        cmd: VizCmd,
    },
    /// Export the RDF graph as TriG/N-Triples/N-Quads
    Export {
        #[arg(long, default_value = "trig")]
        format: String,
        #[arg(long)]
        file: Option<PathBuf>,
    },
    /// Compact the Oxigraph store; do this after bulk ingest/reason at scale
    Optimize,
    /// Create a consistent snapshot for restore
    Backup { dest: PathBuf },
    /// Run a stdio MCP server
    Mcp,
}

#[derive(Subcommand)]
enum VizCmd {
    /// Curation snapshot: coverage, pending claims, proposals, low confidence
    Build {
        #[arg(long)]
        doc: Option<String>,
        #[arg(long)]
        out: Option<PathBuf>,
        #[arg(long, default_value_t = 200)]
        limit: u32,
    },
    /// Recall trace: chunks, entities, facts, provenance
    Consume {
        query: String,
        #[arg(long, default_value_t = 4000)]
        budget: u32,
        #[arg(long, default_value_t = 8)]
        limit: u32,
        #[arg(long)]
        as_of: Option<String>,
        #[arg(long)]
        out: Option<PathBuf>,
    },
}

fn main() {
    let cli = Cli::parse();
    if let Err(e) = run(cli) {
        let text = serde_json::to_string(&e.to_json()).unwrap_or_else(|_| {
            format!(
                r#"{{"ok":false,"code":"{}","error":"{}"}}"#,
                e.code, e.message
            )
        });
        eprintln!("{text}");
        std::process::exit(1);
    }
}

fn run(cli: Cli) -> Result<()> {
    let paths = Paths::resolve(cli.home.clone())?;
    if matches!(cli.cmd, Cmd::Mcp) {
        return mcp::serve(paths, cli.oxigraph);
    }
    let _lock = paths.lock()?;

    match cli.cmd {
        Cmd::Init => cmd_init(&paths, cli.oxigraph),
        Cmd::Doctor => cmd_doctor(&paths),
        Cmd::Config => cmd_config(&paths),
        Cmd::Sparql { query, file } => cmd_sparql(&paths, query, file),
        Cmd::Ingest { path } => cmd_ingest(&paths, path),
        Cmd::Chunks {
            doc,
            pending,
            all,
            limit,
        } => cmd_chunks(&paths, doc, pending, all, limit),
        Cmd::Documents {
            limit,
            without_relations,
        } => cmd_documents(&paths, limit, without_relations),
        Cmd::Claims {
            doc,
            chunk,
            low,
            limit,
        } => cmd_claims(&paths, doc, chunk, low, limit),
        Cmd::Apply { file } => cmd_apply(&paths, file),
        Cmd::New { class, label } => cmd_new(&paths, class, label),
        Cmd::Find { text, limit } => cmd_find(&paths, text, limit),
        Cmd::Reason => cmd_reason(&paths),
        Cmd::Recall {
            query,
            budget,
            limit,
            as_of,
            facts_limit,
            compact,
        } => cmd_recall(&paths, query, budget, limit, as_of, facts_limit, compact),
        Cmd::Get { iri } => cmd_get(&paths, iri),
        Cmd::Proposals { status } => cmd_proposals(&paths, status),
        Cmd::Approve { id } => cmd_decide(&paths, id, true),
        Cmd::Reject { id } => cmd_decide(&paths, id, false),
        Cmd::Tbox { file } => cmd_tbox(&paths, file),
        Cmd::Retract {
            claim,
            chunk,
            requeue,
        } => cmd_retract(&paths, claim, chunk, requeue),
        Cmd::Lint => cmd_lint(&paths),
        Cmd::Semantics { limit } => cmd_semantics(&paths, limit),
        Cmd::Viz { cmd } => cmd_viz(&paths, cmd),
        Cmd::Export { format, file } => cmd_export(&paths, format, file),
        Cmd::Optimize => cmd_optimize(&paths),
        Cmd::Backup { dest } => cmd_backup(&paths, dest),
        Cmd::Mcp => unreachable!(),
    }
}

fn cmd_init(paths: &Paths, exe: Option<PathBuf>) -> Result<()> {
    paths.ensure()?;
    let cfg = Config::load_or_create(paths, exe)?;
    let conn = db::open(&paths.db)?;
    let store = Oxigraph::new(&cfg, paths);
    let version = store.version()?;
    // `query` does not create a missing store; a no-op update does.
    store.update("INSERT DATA {}")?;
    store.update(&vocab::seed_update())?;
    apply::seed_entities(&conn)?;
    if db::table_count(&conn, "claim")? == 0 {
        db::meta_set(&conn, "reasoned", "1")?;
    }
    let triples = store.count()?;
    let _ = conn;

    println!(
        "{}",
        serde_json::to_string(&json!({
            "ok": true,
            "home": paths.home.to_string_lossy(),
            "store": paths.store.to_string_lossy(),
            "db": paths.db.to_string_lossy(),
            "oxigraph": store.exe(),
            "version": version,
            "triples": triples,
        }))?
    );
    Ok(())
}

fn cmd_doctor(paths: &Paths) -> Result<()> {
    let cfg = Config::load(paths)?;
    let conn = db::open(&paths.db)?;
    let store = Oxigraph::new(&cfg, paths);

    let mut ok = true;
    let mut report = json!({
        "ok": true,
        "home": paths.home.to_string_lossy(),
        "config": paths.config.to_string_lossy(),
        "store": paths.store.to_string_lossy(),
        "db": paths.db.to_string_lossy(),
        "oxigraph": store.exe(),
    });

    match store.version() {
        Ok(v) => report["version"] = json!(v),
        Err(e) => {
            ok = false;
            report["version_error"] = e.to_json();
        }
    }
    match store.count() {
        Ok(n) => report["triples"] = json!(n),
        Err(e) => {
            ok = false;
            report["store_error"] = e.to_json();
        }
    }

    let mut tables = serde_json::Map::new();
    for table in [
        "document",
        "chunk",
        "claim",
        "pending_claim",
        "proposal",
        "outbox",
        "entity",
    ] {
        match db::table_count(&conn, table) {
            Ok(n) => {
                tables.insert(table.to_string(), json!(n));
            }
            Err(e) => {
                ok = false;
                tables.insert(table.to_string(), e.to_json());
            }
        }
    }
    report["tables"] = Value::Object(tables);
    report["ok"] = json!(ok);
    println!("{}", serde_json::to_string(&report)?);
    Ok(())
}

fn cmd_config(paths: &Paths) -> Result<()> {
    let cfg = Config::load(paths)?;
    let exe = PathBuf::from(&cfg.oxigraph);
    println!(
        "{}",
        serde_json::to_string(&json!({
            "ok": true,
            "home": paths.home.to_string_lossy(),
            "store": paths.store.to_string_lossy(),
            "db": paths.db.to_string_lossy(),
            "config": paths.config.to_string_lossy(),
            "base_iri": cfg.base_iri,
            "oxigraph": cfg.oxigraph,
            "oxigraph_exists": exe.exists(),
            "query_timeout_s": cfg.query_timeout_s,
            "update_timeout_s": cfg.update_timeout_s,
            "recall_budget_tokens": cfg.recall_budget_tokens,
        }))?
    );
    Ok(())
}

fn cmd_sparql(paths: &Paths, query: Option<String>, file: Option<PathBuf>) -> Result<()> {
    let cfg = Config::load(paths)?;
    let store = Oxigraph::new(&cfg, paths);
    let sparql = read_query(query, file)?;
    let value = match store.query_json(&sparql) {
        Ok(v) => v,
        Err(e) if e.code == "E_OXIGRAPH" => {
            return Err(e.hint("sparql is read-only; writes go through ingest/apply"))
        }
        Err(e) => return Err(e),
    };
    println!("{}", serde_json::to_string(&value)?);
    Ok(())
}

fn cmd_backup(paths: &Paths, dest: PathBuf) -> Result<()> {
    let cfg = Config::load(paths)?;
    let store = Oxigraph::new(&cfg, paths);
    let dest = if dest.is_absolute() {
        dest
    } else {
        std::path::absolute(&dest)?
    };
    if dest.exists() {
        return Err(Error::new(
            "E_EXISTS",
            format!("backup destination already exists: {}", dest.display()),
        ));
    }
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::create_dir_all(&dest)?;

    let store_dest = dest.join("store");
    store.backup(&store_dest)?;

    let conn = db::open(&paths.db)?;
    let db_dest = dest.join("kb.sqlite");
    db::vacuum_into(&conn, &db_dest)?;

    let manifest = json!({
        "schema_version": 1,
        "created_at": db::now(),
        "oxigraph": cfg.oxigraph,
        "oxigraph_version": store.version().unwrap_or_default(),
        "store": "store",
        "sqlite": "kb.sqlite",
    });
    fs::write(
        dest.join("manifest.json"),
        serde_json::to_string_pretty(&manifest)?,
    )?;

    println!(
        "{}",
        serde_json::to_string(&json!({
            "ok": true,
            "dest": dest.to_string_lossy(),
            "manifest": manifest,
        }))?
    );
    Ok(())
}

fn cmd_reason(paths: &Paths) -> Result<()> {
    let cfg = Config::load(paths)?;
    let conn = db::open(&paths.db)?;
    let store = Oxigraph::new(&cfg, paths);
    let value = reason::reason(&conn, &store)?;
    println!("{}", serde_json::to_string(&value)?);
    Ok(())
}

fn cmd_recall(
    paths: &Paths,
    query: String,
    budget: u32,
    limit: u32,
    as_of: Option<String>,
    facts_limit: u32,
    compact: bool,
) -> Result<()> {
    let cfg = Config::load(paths)?;
    let conn = db::open(&paths.db)?;
    let store = Oxigraph::new(&cfg, paths);
    let value = recall::recall(
        &conn,
        &store,
        &query,
        recall::RecallOptions {
            budget,
            limit,
            as_of: as_of.as_deref(),
            facts_limit,
            compact,
        },
    )?;
    println!("{}", serde_json::to_string(&value)?);
    Ok(())
}

fn cmd_get(paths: &Paths, iri: String) -> Result<()> {
    let cfg = Config::load(paths)?;
    let conn = db::open(&paths.db)?;
    let store = Oxigraph::new(&cfg, paths);
    let value = recall::get(&conn, &store, &iri)?;
    println!("{}", serde_json::to_string(&value)?);
    Ok(())
}

fn cmd_proposals(paths: &Paths, status: Option<String>) -> Result<()> {
    let conn = db::open(&paths.db)?;
    let value = apply::list_proposals(&conn, status.as_deref())?;
    println!("{}", serde_json::to_string(&value)?);
    Ok(())
}

fn cmd_decide(paths: &Paths, id: i64, approve: bool) -> Result<()> {
    let cfg = Config::load(paths)?;
    let conn = db::open(&paths.db)?;
    let store = Oxigraph::new(&cfg, paths);
    let value = apply::decide_proposal(&conn, &store, id, approve)?;
    println!("{}", serde_json::to_string(&value)?);
    Ok(())
}

fn cmd_tbox(paths: &Paths, file: Option<PathBuf>) -> Result<()> {
    let cfg = Config::load(paths)?;
    let conn = db::open(&paths.db)?;
    let store = Oxigraph::new(&cfg, paths);
    let input = read_text(file)?;
    let value = apply::add_tbox(&conn, &store, &input)?;
    println!("{}", serde_json::to_string(&value)?);
    Ok(())
}

fn cmd_retract(
    paths: &Paths,
    claim: Option<i64>,
    chunk: Option<String>,
    requeue: bool,
) -> Result<()> {
    let cfg = Config::load(paths)?;
    let conn = db::open(&paths.db)?;
    let store = Oxigraph::new(&cfg, paths);
    let value = match (claim, chunk) {
        (Some(id), None) => apply::retract_claim(&conn, &store, id, requeue)?,
        (None, Some(id)) => apply::retract_chunk(&conn, &store, &id)?,
        _ => {
            return Err(Error::new(
                "E_INVALID",
                "pass exactly one of --claim <id> or --chunk <id>",
            ))
        }
    };
    println!("{}", serde_json::to_string(&value)?);
    Ok(())
}

fn cmd_semantics(paths: &Paths, limit: u32) -> Result<()> {
    let cfg = Config::load(paths)?;
    let conn = db::open(&paths.db)?;
    let store = Oxigraph::new(&cfg, paths);
    let value = lint::semantics(&conn, &store, limit)?;
    println!("{}", serde_json::to_string(&value)?);
    Ok(())
}

fn cmd_lint(paths: &Paths) -> Result<()> {
    let cfg = Config::load(paths)?;
    let conn = db::open(&paths.db)?;
    let store = Oxigraph::new(&cfg, paths);
    let value = lint::lint(&conn, &store)?;
    println!("{}", serde_json::to_string(&value)?);
    Ok(())
}

fn cmd_export(paths: &Paths, format: String, file: Option<PathBuf>) -> Result<()> {
    let cfg = Config::load(paths)?;
    let store = Oxigraph::new(&cfg, paths);
    if let Some(path) = file {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
            }
        }
        store.dump_to_file(&path, &format)?;
        println!(
            "{}",
            serde_json::to_string(&json!({
                "ok": true,
                "file": path.to_string_lossy(),
                "format": format,
            }))?
        );
    } else {
        print!("{}", store.dump_text(&format)?);
    }
    Ok(())
}

fn cmd_optimize(paths: &Paths) -> Result<()> {
    let cfg = Config::load(paths)?;
    let store = Oxigraph::new(&cfg, paths);
    store.optimize()?;
    println!("{}", serde_json::to_string(&json!({ "ok": true }))?);
    Ok(())
}

fn cmd_viz(paths: &Paths, cmd: VizCmd) -> Result<()> {
    let cfg = Config::load(paths)?;
    let conn = db::open(&paths.db)?;
    let store = Oxigraph::new(&cfg, paths);
    let (snapshot, default_name) = match cmd {
        VizCmd::Build { doc, out, limit } => {
            let snapshot = viz::build(&conn, &store, doc.as_deref(), limit)?;
            (snapshot, (out, "build"))
        }
        VizCmd::Consume {
            query,
            budget,
            limit,
            as_of,
            out,
        } => {
            let snapshot = viz::consume(&conn, &store, &query, budget, limit, as_of.as_deref())?;
            (snapshot, (out, "consume"))
        }
    };
    let (out, prefix) = default_name;
    let out = match out {
        Some(path) => {
            if path.is_absolute() {
                path
            } else {
                std::path::absolute(&path)?
            }
        }
        None => paths.snapshots.join(format!(
            "{prefix}-{}.html",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        )),
    };
    if let Some(parent) = out.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(&out, &snapshot.html)?;
    println!(
        "{}",
        serde_json::to_string(&json!({
            "ok": true,
            "file": out.to_string_lossy(),
            "bytes": snapshot.html.len(),
            "summary": snapshot.summary,
        }))?
    );
    Ok(())
}

fn cmd_ingest(paths: &Paths, path: PathBuf) -> Result<()> {
    let cfg = Config::load(paths)?;
    let conn = db::open(&paths.db)?;
    let store = Oxigraph::new(&cfg, paths);
    let value = ingest::ingest(&conn, &store, &path)?;
    println!("{}", serde_json::to_string(&value)?);
    Ok(())
}

fn cmd_chunks(
    paths: &Paths,
    doc: Option<String>,
    pending: bool,
    all: bool,
    limit: u32,
) -> Result<()> {
    if doc.is_none() && !pending && !all {
        return Err(Error::new(
            "E_INVALID",
            "pass --doc <document-id>, --pending, or --all",
        ));
    }
    let conn = db::open(&paths.db)?;
    let value = ingest::list_chunks(&conn, doc.as_deref(), pending, limit)?;
    println!("{}", serde_json::to_string(&value)?);
    Ok(())
}

fn cmd_documents(paths: &Paths, limit: u32, without_relations: bool) -> Result<()> {
    let conn = db::open(&paths.db)?;
    let value = ingest::list_documents(&conn, limit, without_relations)?;
    println!("{}", serde_json::to_string(&value)?);
    Ok(())
}

fn cmd_claims(
    paths: &Paths,
    doc: Option<String>,
    chunk: Option<String>,
    low: bool,
    limit: u32,
) -> Result<()> {
    let conn = db::open(&paths.db)?;
    let value = apply::list_claims(&conn, doc.as_deref(), chunk.as_deref(), low, limit)?;
    println!("{}", serde_json::to_string(&value)?);
    Ok(())
}

fn cmd_apply(paths: &Paths, file: Option<PathBuf>) -> Result<()> {
    let cfg = Config::load(paths)?;
    let conn = db::open(&paths.db)?;
    let store = Oxigraph::new(&cfg, paths);
    let input = read_text(file)?;
    let value = apply::apply_jsonl(&conn, &store, &input)?;
    println!("{}", serde_json::to_string(&value)?);
    Ok(())
}

fn cmd_new(paths: &Paths, class: String, label: Option<String>) -> Result<()> {
    let cfg = Config::load(paths)?;
    let conn = db::open(&paths.db)?;
    let store = Oxigraph::new(&cfg, paths);
    let value = apply::new_entity(&conn, &store, &class, label.as_deref())?;
    println!("{}", serde_json::to_string(&value)?);
    Ok(())
}

fn cmd_find(paths: &Paths, text: String, limit: u32) -> Result<()> {
    let conn = db::open(&paths.db)?;
    let results = apply::find(&conn, &text, limit)?;
    println!(
        "{}",
        serde_json::to_string(&json!({ "ok": true, "results": results }))?
    );
    Ok(())
}

fn read_text(file: Option<PathBuf>) -> Result<String> {
    if let Some(path) = file {
        return Ok(fs::read_to_string(path)?);
    }
    let mut buf = String::new();
    std::io::stdin().read_to_string(&mut buf)?;
    Ok(buf)
}

fn read_query(query: Option<String>, file: Option<PathBuf>) -> Result<String> {
    if query.is_some() && file.is_some() {
        return Err(Error::new(
            "E_INVALID",
            "use either --query or --file, not both",
        ));
    }
    if let Some(path) = file {
        return Ok(fs::read_to_string(path)?);
    }
    if let Some(q) = query {
        return Ok(q);
    }
    let mut buf = String::new();
    std::io::stdin().read_to_string(&mut buf)?;
    if buf.trim().is_empty() {
        return Err(
            Error::new("E_INVALID", "empty SPARQL query").hint("pass --query, --file, or stdin")
        );
    }
    Ok(buf)
}
