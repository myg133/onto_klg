use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use rusqlite::{params, Connection};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use walkdir::WalkDir;

use crate::apply;
use crate::db;
use crate::error::{Error, Result};
use crate::store::Oxigraph;

const MAX_TEXT_CHARS: usize = 1200;
const MAX_CODE_CHARS: usize = 6000;

struct RawChunk {
    content: String,
    page: Option<i64>,
    start_line: i64,
    end_line: i64,
    language: String,
}

struct NewChunk {
    id: String,
    ord: usize,
    content: String,
    sha256: String,
    page: Option<i64>,
    language: String,
    start_line: i64,
    end_line: i64,
}

struct FileIngest {
    document: Value,
    changed: usize,
    kept: usize,
    removed: usize,
}

pub fn ingest(conn: &Connection, store: &Oxigraph, path: &Path) -> Result<Value> {
    apply::flush_outbox(conn, store)?;
    let explicit = path.is_file();
    let files = collect_files(path, explicit)?;
    let mut documents = Vec::new();
    let mut changed = 0;
    let mut kept = 0;
    let mut removed = 0;

    for file in files {
        let result = ingest_file(conn, store, &file)?;
        changed += result.changed;
        kept += result.kept;
        removed += result.removed;
        documents.push(result.document);
    }
    db::meta_set(conn, "reasoned", "0")?;

    Ok(json!({
        "ok": true,
        "documents": documents,
        "changed_chunks": changed,
        "kept_chunks": kept,
        "removed_chunks": removed,
    }))
}

pub fn list_chunks(
    conn: &Connection,
    document: Option<&str>,
    pending_only: bool,
    limit: u32,
) -> Result<Value> {
    let mut stmt = conn.prepare(
        "SELECT c.id, c.document_id, d.path, c.ord, c.page, c.language,
                c.start_line, c.end_line, c.content, c.done
         FROM chunk c JOIN document d ON d.id = c.document_id
         WHERE (?1 IS NULL OR c.document_id = ?1)
           AND (?2 = 0 OR c.done = 0)
         ORDER BY c.document_id, c.ord
         LIMIT ?3",
    )?;
    let rows = stmt
        .query_map(params![document, pending_only as i64, limit], |r| {
            Ok(json!({
                "id": r.get::<_, String>(0)?,
                "document_id": r.get::<_, String>(1)?,
                "path": r.get::<_, String>(2)?,
                "ord": r.get::<_, i64>(3)?,
                "page": r.get::<_, Option<i64>>(4)?,
                "language": r.get::<_, Option<String>>(5)?,
                "start_line": r.get::<_, Option<i64>>(6)?,
                "end_line": r.get::<_, Option<i64>>(7)?,
                "content": r.get::<_, String>(8)?,
                "done": r.get::<_, i64>(9)? != 0,
            }))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(json!({ "ok": true, "chunks": rows }))
}

pub fn list_documents(
    conn: &Connection,
    limit: u32,
    without_relations: bool,
) -> Result<Value> {
    let mut stmt = conn.prepare(
        "SELECT d.id, d.path, COALESCE(d.title, ''),
                (SELECT COUNT(*) FROM chunk c WHERE c.document_id = d.id),
                (SELECT COUNT(*) FROM chunk c WHERE c.document_id = d.id AND c.done = 0),
                (SELECT COUNT(*) FROM claim cl WHERE cl.document_id = d.id),
                (SELECT COUNT(*) FROM claim cl
                 WHERE cl.document_id = d.id AND cl.p != 'urn:onto:mentions')
         FROM document d
         WHERE (?2 = 0 OR NOT EXISTS (
             SELECT 1 FROM claim cl
             WHERE cl.document_id = d.id AND cl.p != 'urn:onto:mentions'
         ))
         ORDER BY d.path
         LIMIT ?1",
    )?;
    let rows = stmt
        .query_map(params![limit, without_relations as i64], |r| {
            Ok(json!({
                "id": r.get::<_, String>(0)?,
                "path": r.get::<_, String>(1)?,
                "title": r.get::<_, String>(2)?,
                "chunks": r.get::<_, i64>(3)?,
                "pending_chunks": r.get::<_, i64>(4)?,
                "claims": r.get::<_, i64>(5)?,
                "relations": r.get::<_, i64>(6)?,
            }))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(json!({ "ok": true, "documents": rows }))
}

fn collect_files(path: &Path, explicit: bool) -> Result<Vec<PathBuf>> {
    if explicit {
        if language_for(path).is_none() {
            return Err(Error::new(
                "E_UNSUPPORTED_FORMAT",
                format!("unsupported file format: {}", path.display()),
            )
            .hint("convert PDF/Office/HTML to Markdown first"));
        }
        return Ok(vec![path.to_path_buf()]);
    }
    if !path.exists() {
        return Err(Error::new(
            "E_NOT_FOUND",
            format!("path does not exist: {}", path.display()),
        ));
    }

    let mut files = Vec::new();
    for entry in WalkDir::new(path)
        .into_iter()
        .filter_entry(|e| !ignored(e.path()))
    {
        let entry = entry.map_err(|e| Error::new("E_IO", e.to_string()))?;
        if entry.file_type().is_file() && language_for(entry.path()).is_some() {
            files.push(entry.into_path());
        }
    }
    files.sort();
    Ok(files)
}

fn ignored(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    matches!(
        name,
        "target" | ".git" | ".onto" | ".agents" | ".omp" | "node_modules" | ".venv" | "dist" | "build"
    )
}

fn language_for(path: &Path) -> Option<&'static str> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    match ext.as_str() {
        "rs" => Some("rust"),
        "py" => Some("python"),
        "md" | "markdown" => Some("markdown"),
        "txt" => Some("text"),
        _ => None,
    }
}

fn ingest_file(conn: &Connection, store: &Oxigraph, file: &Path) -> Result<FileIngest> {
    let language = language_for(file).ok_or_else(|| {
        Error::new(
            "E_UNSUPPORTED_FORMAT",
            format!("unsupported: {}", file.display()),
        )
    })?;
    let content = fs::read_to_string(file).map_err(|e| {
        Error::new(
            "E_READ",
            format!("cannot read {} as UTF-8: {e}", file.display()),
        )
    })?;
    let canonical = fs::canonicalize(file)?;
    let path_text = canonical.to_string_lossy().to_string();
    let doc_id = format!("urn:onto:doc:{}", &hash_text(&path_text)[..32]);
    let doc_sha = hash_text(&content);
    let title = file
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("document");

    let mut raw_chunks = match language {
        "rust" | "python" => chunk_code(&content, language),
        _ => chunk_text(&content),
    };
    for chunk in &mut raw_chunks {
        chunk.language = language.to_string();
    }
    if raw_chunks.is_empty() {
        return Err(Error::new(
            "E_EMPTY",
            format!("no chunks produced for {}", file.display()),
        ));
    }

    let mut seen: HashMap<String, usize> = HashMap::new();
    let mut new_chunks = Vec::new();
    for (ord, raw) in raw_chunks.into_iter().enumerate() {
        let content_sha = hash_text(&raw.content);
        let occurrence = seen.entry(content_sha.clone()).or_insert(0);
        let id = format!(
            "urn:onto:chunk:{}",
            &hash_text(&format!("{doc_id}\0{content_sha}\0{occurrence}"))[..32]
        );
        *occurrence += 1;
        new_chunks.push(NewChunk {
            id,
            ord,
            content: raw.content,
            sha256: content_sha,
            page: raw.page,
            language: raw.language,
            start_line: raw.start_line,
            end_line: raw.end_line,
        });
    }

    let mut stmt = conn.prepare("SELECT id, done FROM chunk WHERE document_id = ?1")?;
    let old: HashMap<String, i64> = stmt
        .query_map([&doc_id], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
        })?
        .collect::<rusqlite::Result<HashMap<_, _>>>()?;
    drop(stmt);

    let new_ids: HashSet<&str> = new_chunks.iter().map(|c| c.id.as_str()).collect();
    let removed_ids: Vec<String> = old
        .keys()
        .filter(|id| !new_ids.contains(id.as_str()))
        .cloned()
        .collect();
    let changed = new_chunks
        .iter()
        .filter(|c| !old.contains_key(&c.id))
        .count();
    let kept = new_chunks.len() - changed;

    let mut removed_triples = 0usize;
    db::tx(conn, || {
        removed_triples += apply::retract_chunks(conn, &removed_ids)?;

        let rowids: Vec<i64> = {
            let mut stmt = conn.prepare("SELECT rowid FROM chunk WHERE document_id = ?1")?;
            let ids = stmt
                .query_map([&doc_id], |r| r.get::<_, i64>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            ids
        };
        for rowid in rowids {
            conn.execute("DELETE FROM chunk_fts WHERE rowid = ?1", [rowid])?;
        }
        conn.execute("DELETE FROM chunk WHERE document_id = ?1", [&doc_id])?;

        conn.execute(
            "INSERT INTO document(id, path, sha256, title, language, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(path) DO UPDATE SET
               sha256 = excluded.sha256,
               title = excluded.title,
               language = excluded.language,
               updated_at = excluded.updated_at",
            params![doc_id, path_text, doc_sha, title, language, db::now()],
        )?;

        for chunk in &new_chunks {
            let done = old.get(&chunk.id).copied().unwrap_or(0);
            conn.execute(
                "INSERT INTO chunk(
                   id, document_id, ord, content, sha256, page, language,
                   start_line, end_line, created_at, done
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
                params![
                    chunk.id,
                    doc_id,
                    chunk.ord as i64,
                    chunk.content,
                    chunk.sha256,
                    chunk.page,
                    chunk.language,
                    chunk.start_line,
                    chunk.end_line,
                    db::now(),
                    done
                ],
            )?;
            let rowid = conn.last_insert_rowid();
            conn.execute(
                "INSERT INTO chunk_fts(rowid, content) VALUES (?1, ?2)",
                params![rowid, chunk.content],
            )?;
        }
        Ok(())
    })?;

    apply::flush_outbox(conn, store)?;

    let chunk_list: Vec<Value> = new_chunks
        .iter()
        .map(|c| {
            json!({
                "id": c.id,
                "ord": c.ord,
                "page": c.page,
                "language": c.language,
                "chars": c.content.chars().count(),
                "changed": !old.contains_key(&c.id),
            })
        })
        .collect();

    Ok(FileIngest {
        document: json!({
            "id": doc_id,
            "path": path_text,
            "sha256": doc_sha,
            "title": title,
            "chunks": chunk_list,
        }),
        changed,
        kept,
        removed: removed_ids.len(),
    })
    .map(|mut result| {
        if removed_triples > 0 {
            result.document["removed_triples"] = json!(removed_triples);
        }
        result
    })
}

fn chunk_text(source: &str) -> Vec<RawChunk> {
    let mut out = Vec::new();
    let mut page = None;
    let mut buf = String::new();
    let mut start_line = 1i64;
    let mut end_line = 1i64;

    for (idx, line) in source.lines().enumerate() {
        let line_no = idx as i64 + 1;
        if let Some(p) = page_marker(line) {
            flush_text(&mut out, &mut buf, page, start_line, end_line);
            page = Some(p);
            start_line = line_no + 1;
            continue;
        }
        if line.trim().is_empty() {
            flush_text(&mut out, &mut buf, page, start_line, end_line);
            start_line = line_no + 1;
            continue;
        }
        if buf.is_empty() {
            start_line = line_no;
        }
        buf.push_str(line);
        buf.push('\n');
        end_line = line_no;
        if buf.chars().count() >= MAX_TEXT_CHARS {
            flush_text(&mut out, &mut buf, page, start_line, end_line);
            start_line = line_no + 1;
        }
    }
    flush_text(&mut out, &mut buf, page, start_line, end_line);
    out
}

fn flush_text(
    out: &mut Vec<RawChunk>,
    buf: &mut String,
    page: Option<i64>,
    start_line: i64,
    end_line: i64,
) {
    let text = buf.trim();
    if text.is_empty() {
        buf.clear();
        return;
    }
    for piece in split_chars(text, MAX_TEXT_CHARS) {
        out.push(RawChunk {
            content: piece,
            page,
            start_line,
            end_line,
            language: "text".to_string(),
        });
    }
    buf.clear();
}

fn page_marker(line: &str) -> Option<i64> {
    let trimmed = line.trim();
    if !trimmed.starts_with("<!--") || !trimmed.ends_with("-->") {
        return None;
    }
    let inner = trimmed
        .trim_start_matches("<!--")
        .trim_end_matches("-->")
        .trim();
    let lower = inner.to_ascii_lowercase();
    let rest = lower.strip_prefix("page:")?.trim();
    rest.parse().ok()
}

fn chunk_code(source: &str, language: &str) -> Vec<RawChunk> {
    let ranges = tree_ranges(source, language);
    if ranges.is_empty() {
        let mut fallback = chunk_text(source);
        for chunk in &mut fallback {
            chunk.language = language.to_string();
        }
        return fallback;
    }
    let mut out = Vec::new();
    let first_start = ranges[0].0;
    if first_start > 0 {
        let prefix = &source[..first_start];
        if prefix.trim().chars().count() > 20 {
            push_code(&mut out, prefix, language, 1, line_of(source, first_start));
        }
    }
    for (start, end) in ranges {
        push_code(
            &mut out,
            &source[start..end],
            language,
            line_of(source, start),
            line_of(source, end),
        );
    }
    out
}

fn push_code(out: &mut Vec<RawChunk>, text: &str, language: &str, start_line: i64, end_line: i64) {
    for piece in split_chars(text, MAX_CODE_CHARS) {
        out.push(RawChunk {
            content: piece,
            page: None,
            start_line,
            end_line,
            language: language.to_string(),
        });
    }
}

fn tree_ranges(source: &str, language: &str) -> Vec<(usize, usize)> {
    let grammar: tree_sitter::Language = match language {
        "rust" => tree_sitter_rust::LANGUAGE.into(),
        "python" => tree_sitter_python::LANGUAGE.into(),
        _ => return Vec::new(),
    };
    let mut parser = tree_sitter::Parser::new();
    if parser.set_language(&grammar).is_err() {
        return Vec::new();
    }
    let Some(tree) = parser.parse(source, None) else {
        return Vec::new();
    };
    let mut ranges = Vec::new();
    collect_ranges(tree.root_node(), language, &mut ranges);
    ranges.sort_by_key(|r| r.0);
    ranges.dedup();
    ranges
}

fn collect_ranges(node: tree_sitter::Node, language: &str, out: &mut Vec<(usize, usize)>) {
    let kind = node.kind();
    let len = node.end_byte().saturating_sub(node.start_byte());
    let emit = match language {
        "rust" => matches!(
            kind,
            "function_item"
                | "struct_item"
                | "enum_item"
                | "trait_item"
                | "type_item"
                | "const_item"
                | "static_item"
        ),
        "python" => kind == "function_definition",
        _ => false,
    };
    if emit {
        out.push((node.start_byte(), node.end_byte()));
        return;
    }
    let python_class = language == "python" && kind == "class_definition";
    if python_class && len <= MAX_CODE_CHARS {
        out.push((node.start_byte(), node.end_byte()));
        return;
    }
    for i in 0..node.child_count() {
        if let Some(child) = node.child(i) {
            collect_ranges(child, language, out);
        }
    }
}

fn line_of(source: &str, byte: usize) -> i64 {
    source.as_bytes()[..byte.min(source.len())]
        .iter()
        .filter(|b| **b == b'\n')
        .count() as i64
        + 1
}

fn split_chars(text: &str, max: usize) -> Vec<String> {
    if text.chars().count() <= max {
        return vec![text.to_string()];
    }
    let mut out = Vec::new();
    let mut buf = String::new();
    let mut count = 0;
    for ch in text.chars() {
        if count >= max {
            out.push(std::mem::take(&mut buf));
            count = 0;
        }
        buf.push(ch);
        count += 1;
    }
    if !buf.is_empty() {
        out.push(buf);
    }
    out
}

fn hash_text(text: &str) -> String {
    let digest = Sha256::digest(text.as_bytes());
    hex(digest.as_slice())
}

fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(out, "{b:02x}");
    }
    out
}
