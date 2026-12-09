use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::PathBuf;

use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};

use crate::db;
use crate::error::{Error, Result};
use crate::store::Oxigraph;
use crate::vocab;

const OUTBOX_BATCH: usize = 50_000;

pub struct Schema {
    pub classes: HashSet<String>,
    pub props: HashMap<String, String>,
}

pub fn load_schema(store: &Oxigraph) -> Result<Schema> {
    let mut classes = HashSet::new();
    let class_rows = store.query_json(&format!(
        "SELECT ?c WHERE {{ ?c a <{}> }}",
        vocab::OWL_CLASS
    ))?;
    for b in bindings(&class_rows)? {
        if let Some(c) = binding_value(b, "c") {
            classes.insert(c.to_string());
        }
    }

    let mut props = HashMap::new();
    let prop_rows = store.query_json(&format!(
        "SELECT ?p ?k WHERE {{ ?p a ?k . FILTER(?k = <{}> || ?k = <{}>) }}",
        vocab::OWL_OBJECT_PROPERTY,
        vocab::OWL_DATATYPE_PROPERTY
    ))?;
    for b in bindings(&prop_rows)? {
        let (Some(p), Some(k)) = (binding_value(b, "p"), binding_value(b, "k")) else {
            continue;
        };
        let kind = if k == vocab::OWL_DATATYPE_PROPERTY {
            "data"
        } else {
            "object"
        };
        props.insert(p.to_string(), kind.to_string());
    }

    let (builtin_classes, builtin_props) = vocab::schema_builtins();
    for c in builtin_classes {
        classes.insert(c.to_string());
    }
    for (p, k) in builtin_props {
        props.insert(p.to_string(), k.to_string());
    }

    Ok(Schema { classes, props })
}

fn bindings(value: &Value) -> Result<&Vec<Value>> {
    value
        .pointer("/results/bindings")
        .and_then(|v| v.as_array())
        .ok_or_else(|| Error::new("E_SPARQL_RESULT", "missing results.bindings"))
}

fn binding_value<'a>(binding: &'a Value, key: &str) -> Option<&'a str> {
    binding
        .get(key)
        .and_then(|v| v.get("value"))
        .and_then(|v| v.as_str())
}

pub fn enqueue(
    conn: &Connection,
    op: &str,
    s: &str,
    p: &str,
    o: &str,
    o_kind: &str,
    o_datatype: &str,
    o_lang: &str,
) -> Result<()> {
    conn.execute(
        "INSERT OR IGNORE INTO outbox(op, s, p, o, o_kind, o_datatype, o_lang, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![op, s, p, o, o_kind, o_datatype, o_lang, db::now()],
    )?;
    Ok(())
}

pub fn flush_outbox(conn: &Connection, store: &Oxigraph) -> Result<usize> {
    let mut total = 0;
    loop {
        let mut stmt = conn.prepare(&format!(
            "SELECT id, op, s, p, o, o_kind, o_datatype, o_lang
             FROM outbox ORDER BY id LIMIT {OUTBOX_BATCH}"
        ))?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, String>(5)?,
                    r.get::<_, String>(6)?,
                    r.get::<_, String>(7)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        drop(stmt);
        if rows.is_empty() {
            break;
        }

        let max_id = rows.iter().map(|r| r.0).max().unwrap_or(0);
        let count = rows.len();
        let has_delete = rows.iter().any(|r| r.1 == "del");

        if !has_delete && count >= 1000 {
            // Bulk inserts go through `oxigraph load`, not one SPARQL update
            // per batch: the latter replays a growing WAL for every batch.
            let path = outbox_nt_path(store);
            let file = std::fs::File::create(&path)?;
            let mut writer = std::io::BufWriter::new(file);
            for (_, _, s, p, o, o_kind, datatype, lang) in &rows {
                let s_term = vocab::iri(s)?;
                let p_term = vocab::iri(p)?;
                let o_term = vocab::object_term(o, o_kind, datatype, lang)?;
                writeln!(writer, "{s_term} {p_term} {o_term} .")?;
            }
            writer.flush()?;
            drop(writer);
            let result = store.load_file(&path, "nt");
            let _ = std::fs::remove_file(&path);
            result?;
        } else {
            let mut deletes = Vec::new();
            let mut inserts = Vec::new();
            for (_, op, s, p, o, o_kind, datatype, lang) in &rows {
                let s_term = vocab::iri(s)?;
                let p_term = vocab::iri(p)?;
                let o_term = vocab::object_term(o, o_kind, datatype, lang)?;
                let triple = format!("{s_term} {p_term} {o_term} .");
                match op.as_str() {
                    "del" => deletes.push(triple),
                    "ins" => inserts.push(triple),
                    other => {
                        return Err(Error::new(
                            "E_INTERNAL",
                            format!("unknown outbox op {other}"),
                        ))
                    }
                }
            }
            let mut ops = Vec::new();
            if !deletes.is_empty() {
                ops.push(format!("DELETE DATA {{ {} }}", deletes.join(" ")));
            }
            if !inserts.is_empty() {
                ops.push(format!("INSERT DATA {{ {} }}", inserts.join(" ")));
            }
            if !ops.is_empty() {
                store.update(&ops.join(";\n"))?;
            }
        }

        conn.execute("DELETE FROM outbox WHERE id <= ?1", [max_id])?;
        total += count;
    }
    Ok(total)
}

fn outbox_nt_path(store: &Oxigraph) -> PathBuf {
    let base = store
        .store_path()
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map(|p| p.to_path_buf())
        .unwrap_or_else(std::env::temp_dir);
    base.join(format!("onto-outbox-{}.nt", ulid::Ulid::generate()))
}

pub fn retract_chunks(conn: &Connection, chunk_ids: &[String]) -> Result<usize> {
    let mut removed = 0;
    for chunk_id in chunk_ids {
        let mut stmt = conn.prepare(
            "SELECT DISTINCT s, p, o, o_kind, o_datatype, o_lang
             FROM claim WHERE chunk_id = ?1",
        )?;
        let triples = stmt
            .query_map([chunk_id], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, String>(5)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        drop(stmt);

        conn.execute("DELETE FROM claim WHERE chunk_id = ?1", [chunk_id])?;
        for (s, p, o, o_kind, datatype, lang) in triples {
            let refs: i64 = conn.query_row(
                "SELECT COUNT(*) FROM claim
                 WHERE s = ?1 AND p = ?2 AND o = ?3 AND o_kind = ?4
                   AND o_datatype = ?5 AND o_lang = ?6",
                params![s, p, o, o_kind, datatype, lang],
                |r| r.get(0),
            )?;
            if refs == 0 {
                enqueue(conn, "del", &s, &p, &o, &o_kind, &datatype, &lang)?;
                removed += 1;
            }
        }
    }
    Ok(removed)
}

pub fn apply_jsonl(conn: &Connection, store: &Oxigraph, input: &str) -> Result<Value> {
    flush_outbox(conn, store)?;
    let schema = load_schema(store)?;
    let batch = ulid::Ulid::generate().to_string();
    let mut applied = 0usize;
    let mut pending = 0usize;
    let mut warnings = Vec::new();

    db::tx(conn, || {
        conn.execute(
            "INSERT INTO batch(id, kind, status, created_at) VALUES (?1, 'apply', 'running', ?2)",
            params![batch, db::now()],
        )?;

        for (idx, line) in input.lines().enumerate() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let value: Value = serde_json::from_str(line)
                .map_err(|e| Error::new("E_JSON", format!("line {}: {e}", idx + 1)))?;
            let op = value
                .get("op")
                .and_then(|v| v.as_str())
                .ok_or_else(|| Error::new("E_OP", format!("line {}: missing op", idx + 1)))?;
            match op {
                "entity" => {
                    apply_entity(conn, &schema, &value, &mut warnings)?;
                    applied += 1;
                }
                "claim" => {
                    apply_claim(
                        conn,
                        &schema,
                        &value,
                        &batch,
                        &mut applied,
                        &mut pending,
                        &mut warnings,
                    )?;
                }
                "chunk.done" => {
                    let chunk = req_str(&value, "chunk")?;
                    let changed =
                        conn.execute("UPDATE chunk SET done = 1 WHERE id = ?1", [chunk.as_str()])?;
                    if changed == 0 {
                        return Err(Error::new(
                            "E_CHUNK_NOT_FOUND",
                            format!("unknown chunk {chunk}"),
                        ));
                    }
                    applied += 1;
                }
                other => {
                    return Err(Error::new(
                        "E_OP",
                        format!("line {}: unknown op {other}", idx + 1),
                    ))
                }
            }
        }

        conn.execute(
            "UPDATE batch SET status = 'done', finished_at = ?1 WHERE id = ?2",
            params![db::now(), batch],
        )?;
        Ok(())
    })?;

    let flushed = match flush_outbox(conn, store) {
        Ok(n) => n,
        Err(e) => {
            let _ = conn.execute(
                "UPDATE batch SET status = 'outbox_pending' WHERE id = ?1",
                [&batch],
            );
            return Err(e.hint("outbox retained; rerun `onto apply` to flush"));
        }
    };
    db::meta_set(conn, "reasoned", "0")?;

    Ok(json!({
        "ok": true,
        "batch": batch,
        "applied": applied,
        "pending": pending,
        "warnings": warnings,
        "flushed": flushed,
    }))
}

fn apply_entity(
    conn: &Connection,
    schema: &Schema,
    value: &Value,
    warnings: &mut Vec<Value>,
) -> Result<()> {
    let iri = vocab::expand(&req_str(value, "iri")?);
    if !vocab::is_iri(&iri) {
        return Err(Error::new(
            "E_INVALID_IRI",
            format!("not an absolute IRI: {iri}"),
        ));
    }
    let label = value.get("label").and_then(|v| v.as_str()).unwrap_or("");
    let classes = value
        .get("class")
        .map(|v| match v {
            Value::String(s) => Ok(vec![vocab::expand(s)]),
            Value::Array(a) => a
                .iter()
                .map(|x| {
                    x.as_str()
                        .map(|s| vocab::expand(s))
                        .ok_or_else(|| Error::new("E_INVALID", "class entries must be strings"))
                })
                .collect(),
            _ => Err(Error::new("E_INVALID", "class must be a string or array")),
        })
        .transpose()?
        .unwrap_or_default();

    for class in &classes {
        if schema.classes.contains(class) {
            enqueue(conn, "ins", &iri, vocab::RDF_TYPE, class, "iri", "", "")?;
        } else {
            propose(conn, "class", class, None, None, None, None)?;
            warnings.push(json!({
                "code": "UNKNOWN_CLASS",
                "iri": class,
                "hint": "class queued in proposal; type assertion skipped",
            }));
        }
    }

    if !label.is_empty() {
        enqueue(
            conn,
            "ins",
            &iri,
            vocab::RDFS_LABEL,
            label,
            "literal",
            "",
            "",
        )?;
    }

    conn.execute(
        "INSERT INTO entity(iri, kind, label, updated_at)
         VALUES (?1, 'entity', ?2, ?3)
         ON CONFLICT(iri) DO UPDATE SET
           label = CASE WHEN excluded.label = '' THEN entity.label ELSE excluded.label END,
           updated_at = excluded.updated_at",
        params![iri, label, db::now()],
    )?;
    Ok(())
}

fn apply_claim(
    conn: &Connection,
    schema: &Schema,
    value: &Value,
    batch: &str,
    applied: &mut usize,
    pending: &mut usize,
    warnings: &mut Vec<Value>,
) -> Result<()> {
    let s = vocab::expand(&req_str(value, "s")?);
    let p = vocab::expand(&req_str(value, "p")?);
    let o_raw = req_str(value, "o")?;
    let chunk = req_str(value, "chunk")?;
    let o_kind = value
        .get("o_kind")
        .and_then(|v| v.as_str())
        .unwrap_or("iri");
    let o = if o_kind == "iri" {
        vocab::expand(&o_raw)
    } else {
        o_raw
    };
    if !vocab::is_iri(&s) || !vocab::is_iri(&p) {
        return Err(Error::new("E_INVALID_IRI", "s and p must be absolute IRIs"));
    }
    let o_kind = value
        .get("o_kind")
        .and_then(|v| v.as_str())
        .unwrap_or("iri");
    if o_kind != "iri" && o_kind != "literal" {
        return Err(Error::new("E_INVALID", "o_kind must be iri or literal"));
    }
    if o_kind == "iri" && !vocab::is_iri(&o) {
        return Err(Error::new(
            "E_INVALID_IRI",
            format!("object is not an absolute IRI: {o}"),
        ));
    }
    let datatype = value.get("datatype").and_then(|v| v.as_str()).unwrap_or("");
    let datatype = if datatype.is_empty() {
        datatype.to_string()
    } else {
        vocab::expand(datatype)
    };
    let lang = value.get("lang").and_then(|v| v.as_str()).unwrap_or("");
    if !datatype.is_empty() && !vocab::is_iri(&datatype) {
        return Err(Error::new(
            "E_INVALID_IRI",
            "datatype must be an absolute IRI",
        ));
    }
    let confidence = value.get("confidence").and_then(|v| v.as_f64());
    if let Some(c) = confidence {
        if !(0.0..=1.0).contains(&c) {
            return Err(Error::new(
                "E_INVALID",
                "confidence must be between 0 and 1",
            ));
        }
    }
    let evidence = value.get("evidence").and_then(|v| v.as_str());
    let extractor = value
        .get("extractor")
        .and_then(|v| v.as_str())
        .unwrap_or("agent");
    let observed_at = value
        .get("observed_at")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .unwrap_or_else(db::now);
    let valid_from = value.get("valid_from").and_then(|v| v.as_str());
    let valid_to = value.get("valid_to").and_then(|v| v.as_str());

    let document_id: String = conn
        .query_row(
            "SELECT document_id FROM chunk WHERE id = ?1",
            [&chunk],
            |r| r.get(0),
        )
        .optional()?
        .ok_or_else(|| {
            Error::new("E_CHUNK_NOT_FOUND", format!("unknown chunk {chunk}"))
                .hint("run `onto chunks --doc <document>` to get valid chunk ids")
        })?;

    match schema.props.get(&p) {
        None => {
            insert_pending(
                conn,
                &s,
                &p,
                &o,
                o_kind,
                &datatype,
                lang,
                &document_id,
                &chunk,
                batch,
                extractor,
                confidence,
                &observed_at,
                valid_from,
                valid_to,
                evidence,
                "unknown_property",
            )?;
            let kind = if o_kind == "iri" {
                "object_property"
            } else {
                "data_property"
            };
            propose(conn, kind, &p, None, None, None, None)?;
            *pending += 1;
            warnings.push(json!({
                "code": "UNKNOWN_PROPERTY",
                "iri": p,
                "hint": "claim queued in pending_claim; property queued in proposal",
            }));
            return Ok(());
        }
        Some(kind) if kind == "object" && o_kind == "literal" => {
            insert_pending(
                conn,
                &s,
                &p,
                &o,
                o_kind,
                &datatype,
                lang,
                &document_id,
                &chunk,
                batch,
                extractor,
                confidence,
                &observed_at,
                valid_from,
                valid_to,
                evidence,
                "literal_for_object_property",
            )?;
            *pending += 1;
            warnings.push(json!({
                "code": "KIND_MISMATCH",
                "iri": p,
                "hint": "object property expects an IRI object",
            }));
            return Ok(());
        }
        Some(kind) if kind == "data" && o_kind == "iri" => {
            insert_pending(
                conn,
                &s,
                &p,
                &o,
                o_kind,
                &datatype,
                lang,
                &document_id,
                &chunk,
                batch,
                extractor,
                confidence,
                &observed_at,
                valid_from,
                valid_to,
                evidence,
                "iri_for_data_property",
            )?;
            *pending += 1;
            warnings.push(json!({
                "code": "KIND_MISMATCH",
                "iri": p,
                "hint": "data property expects a literal object",
            }));
            return Ok(());
        }
        Some(_) => {}
    }

    conn.execute(
        "INSERT OR IGNORE INTO claim(
           s, p, o, o_kind, o_datatype, o_lang, document_id, chunk_id, batch_id,
           extractor, confidence, observed_at, valid_from, valid_to, evidence
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
        params![
            s,
            p,
            o,
            o_kind,
            datatype,
            lang,
            document_id,
            chunk,
            batch,
            extractor,
            confidence,
            observed_at,
            valid_from,
            valid_to,
            evidence
        ],
    )?;
    enqueue(conn, "ins", &s, &p, &o, o_kind, &datatype, lang)?;
    conn.execute("UPDATE chunk SET done = 1 WHERE id = ?1", [&chunk])?;
    *applied += 1;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn insert_pending(
    conn: &Connection,
    s: &str,
    p: &str,
    o: &str,
    o_kind: &str,
    datatype: &str,
    lang: &str,
    document_id: &str,
    chunk: &str,
    batch: &str,
    extractor: &str,
    confidence: Option<f64>,
    observed_at: &str,
    valid_from: Option<&str>,
    valid_to: Option<&str>,
    evidence: Option<&str>,
    reason: &str,
) -> Result<()> {
    conn.execute(
        "INSERT INTO pending_claim(
           s, p, o, o_kind, o_datatype, o_lang, document_id, chunk_id, batch_id,
           extractor, confidence, observed_at, valid_from, valid_to, evidence, reason
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)",
        params![
            s,
            p,
            o,
            o_kind,
            datatype,
            lang,
            document_id,
            chunk,
            batch,
            extractor,
            confidence,
            observed_at,
            valid_from,
            valid_to,
            evidence,
            reason
        ],
    )?;
    Ok(())
}

fn propose(
    conn: &Connection,
    kind: &str,
    iri: &str,
    label: Option<&str>,
    parent: Option<&str>,
    domain: Option<&str>,
    range: Option<&str>,
) -> Result<()> {
    conn.execute(
        "INSERT OR IGNORE INTO proposal(kind, iri, label, parent, domain, range, status, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'pending', ?7)",
        params![kind, iri, label, parent, domain, range, db::now()],
    )?;
    Ok(())
}

pub fn new_entity(
    conn: &Connection,
    store: &Oxigraph,
    class: &str,
    label: Option<&str>,
) -> Result<Value> {
    let class = vocab::expand(class);
    let schema = load_schema(store)?;
    if !schema.classes.contains(&class) {
        return Err(
            Error::new("E_UNKNOWN_CLASS", format!("unknown class {class}"))
                .hint("add it through a proposal first"),
        );
    }
    let iri = format!("urn:onto:e:{}", ulid::Ulid::generate());
    let label = label.unwrap_or("");
    db::tx(conn, || {
        enqueue(conn, "ins", &iri, vocab::RDF_TYPE, &class, "iri", "", "")?;
        if !label.is_empty() {
            enqueue(
                conn,
                "ins",
                &iri,
                vocab::RDFS_LABEL,
                label,
                "literal",
                "",
                "",
            )?;
        }
        conn.execute(
            "INSERT INTO entity(iri, kind, label, updated_at) VALUES (?1, 'entity', ?2, ?3)",
            params![iri, label, db::now()],
        )?;
        Ok(())
    })?;
    flush_outbox(conn, store)?;
    db::meta_set(conn, "reasoned", "0")?;
    Ok(json!({ "ok": true, "iri": iri }))
}

pub fn find(conn: &Connection, text: &str, limit: u32) -> Result<Value> {
    let mut stmt = conn.prepare(
        "SELECT iri, kind, COALESCE(label, '')
         FROM entity
         WHERE instr(lower(COALESCE(label, '')), lower(?1)) > 0
            OR instr(lower(iri), lower(?1)) > 0
         ORDER BY CASE kind WHEN 'class' THEN 0 WHEN 'property' THEN 1 ELSE 2 END, label
         LIMIT ?2",
    )?;
    let rows = stmt
        .query_map(params![text, limit], |r| {
            Ok(json!({
                "iri": r.get::<_, String>(0)?,
                "kind": r.get::<_, String>(1)?,
                "label": r.get::<_, String>(2)?,
            }))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(Value::Array(rows))
}

pub fn list_claims(
    conn: &Connection,
    document: Option<&str>,
    chunk: Option<&str>,
    low_only: bool,
    limit: u32,
) -> Result<Value> {
    let mut stmt = conn.prepare(
        "SELECT c.id, c.s, c.p, c.o, c.o_kind, c.o_datatype, c.o_lang,
                c.confidence, c.observed_at, c.valid_from, c.valid_to,
                c.chunk_id, c.document_id, COALESCE(d.path, ''),
                COALESCE(c.evidence, '')
         FROM claim c
         LEFT JOIN document d ON d.id = c.document_id
         WHERE (?1 IS NULL OR c.document_id = ?1)
           AND (?2 IS NULL OR c.chunk_id = ?2)
           AND (?3 = 0 OR (c.confidence IS NOT NULL AND c.confidence < 0.7))
         ORDER BY c.id DESC
         LIMIT ?4",
    )?;
    let rows = stmt
        .query_map(params![document, chunk, low_only as i64, limit], |r| {
            Ok(json!({
                "id": r.get::<_, i64>(0)?,
                "s": r.get::<_, String>(1)?,
                "p": r.get::<_, String>(2)?,
                "o": r.get::<_, String>(3)?,
                "o_kind": r.get::<_, String>(4)?,
                "o_datatype": r.get::<_, String>(5)?,
                "o_lang": r.get::<_, String>(6)?,
                "confidence": r.get::<_, Option<f64>>(7)?,
                "observed_at": r.get::<_, String>(8)?,
                "valid_from": r.get::<_, Option<String>>(9)?,
                "valid_to": r.get::<_, Option<String>>(10)?,
                "chunk_id": r.get::<_, String>(11)?,
                "document_id": r.get::<_, String>(12)?,
                "path": r.get::<_, String>(13)?,
                "evidence": r.get::<_, String>(14)?,
            }))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(json!({ "ok": true, "claims": rows }))
}

pub fn list_proposals(conn: &Connection, status: Option<&str>) -> Result<Value> {
    let mut stmt = conn.prepare(
        "SELECT id, kind, iri, COALESCE(label, ''), COALESCE(parent, ''),
                COALESCE(domain, ''), COALESCE(range, ''), COALESCE(definition, ''),
                status, created_at, COALESCE(decided_at, '')
         FROM proposal
         WHERE (?1 IS NULL OR status = ?1)
         ORDER BY id",
    )?;
    let rows = stmt
        .query_map(params![status], |r| {
            Ok(json!({
                "id": r.get::<_, i64>(0)?,
                "kind": r.get::<_, String>(1)?,
                "iri": r.get::<_, String>(2)?,
                "label": r.get::<_, String>(3)?,
                "parent": r.get::<_, String>(4)?,
                "domain": r.get::<_, String>(5)?,
                "range": r.get::<_, String>(6)?,
                "definition": r.get::<_, String>(7)?,
                "status": r.get::<_, String>(8)?,
                "created_at": r.get::<_, String>(9)?,
                "decided_at": r.get::<_, String>(10)?,
            }))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(json!({ "ok": true, "proposals": rows }))
}

pub fn decide_proposal(
    conn: &Connection,
    store: &Oxigraph,
    id: i64,
    approve: bool,
) -> Result<Value> {
    let row = conn
        .query_row(
            "SELECT kind, iri, label, parent, domain, range, status
             FROM proposal WHERE id = ?1",
            [id],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Option<String>>(2)?,
                    r.get::<_, Option<String>>(3)?,
                    r.get::<_, Option<String>>(4)?,
                    r.get::<_, Option<String>>(5)?,
                    r.get::<_, String>(6)?,
                ))
            },
        )
        .optional()?
        .ok_or_else(|| Error::new("E_NOT_FOUND", format!("unknown proposal {id}")))?;
    let (kind, iri, label, parent, domain, range, status) = row;
    if status != "pending" {
        return Err(Error::new(
            "E_CONFLICT",
            format!("proposal {id} is already {status}"),
        ));
    }

    if !approve {
        conn.execute(
            "UPDATE proposal SET status = 'rejected', decided_at = ?1 WHERE id = ?2",
            params![db::now(), id],
        )?;
        return Ok(json!({
            "ok": true,
            "id": id,
            "status": "rejected",
            "backfilled": 0,
        }));
    }

    let mut backfilled = 0usize;
    db::tx(conn, || {
        let type_iri = match kind.as_str() {
            "class" => vocab::OWL_CLASS,
            "object_property" => vocab::OWL_OBJECT_PROPERTY,
            "data_property" => vocab::OWL_DATATYPE_PROPERTY,
            other => {
                return Err(Error::new(
                    "E_INTERNAL",
                    format!("unknown proposal kind {other}"),
                ))
            }
        };
        enqueue(conn, "ins", &iri, vocab::RDF_TYPE, type_iri, "iri", "", "")?;
        if let Some(label) = label.as_deref().filter(|s| !s.is_empty()) {
            enqueue(
                conn,
                "ins",
                &iri,
                vocab::RDFS_LABEL,
                label,
                "literal",
                "",
                "",
            )?;
        }
        if kind == "class" {
            if let Some(parent) = parent.as_deref().filter(|s| !s.is_empty()) {
                let parent = vocab::expand(parent);
                enqueue(
                    conn,
                    "ins",
                    &iri,
                    vocab::RDFS_SUBCLASS,
                    &parent,
                    "iri",
                    "",
                    "",
                )?;
            }
        } else {
            if let Some(domain) = domain.as_deref().filter(|s| !s.is_empty()) {
                let domain = vocab::expand(domain);
                enqueue(
                    conn,
                    "ins",
                    &iri,
                    vocab::RDFS_DOMAIN,
                    &domain,
                    "iri",
                    "",
                    "",
                )?;
            }
            if let Some(range) = range.as_deref().filter(|s| !s.is_empty()) {
                let range = vocab::expand(range);
                enqueue(conn, "ins", &iri, vocab::RDFS_RANGE, &range, "iri", "", "")?;
            }
        }

        let entity_kind = if kind == "class" { "class" } else { "property" };
        let display = label.clone().unwrap_or_else(|| iri.clone());
        conn.execute(
            "INSERT INTO entity(iri, kind, label, updated_at)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(iri) DO UPDATE SET kind = excluded.kind, label = excluded.label",
            params![iri, entity_kind, display, db::now()],
        )?;

        if kind != "class" {
            backfilled = backfill_pending(conn, &iri, &kind)?;
        }

        conn.execute(
            "UPDATE proposal SET status = 'approved', decided_at = ?1 WHERE id = ?2",
            params![db::now(), id],
        )?;
        Ok(())
    })?;

    flush_outbox(conn, store)?;
    db::meta_set(conn, "reasoned", "0")?;
    Ok(json!({
        "ok": true,
        "id": id,
        "status": "approved",
        "backfilled": backfilled,
    }))
}

fn backfill_pending(conn: &Connection, prop: &str, kind: &str) -> Result<usize> {
    let expected = if kind == "object_property" {
        "iri"
    } else {
        "literal"
    };
    let mut stmt = conn.prepare(
        "SELECT id, s, o, o_kind, o_datatype, o_lang, document_id, chunk_id,
                batch_id, extractor, confidence, observed_at, valid_from, valid_to, evidence
         FROM pending_claim
         WHERE p = ?1 AND reason = 'unknown_property'",
    )?;
    let rows = stmt
        .query_map([prop], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, String>(5)?,
                r.get::<_, String>(6)?,
                r.get::<_, String>(7)?,
                r.get::<_, String>(8)?,
                r.get::<_, String>(9)?,
                r.get::<_, Option<f64>>(10)?,
                r.get::<_, String>(11)?,
                r.get::<_, Option<String>>(12)?,
                r.get::<_, Option<String>>(13)?,
                r.get::<_, Option<String>>(14)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    drop(stmt);

    let mut count = 0;
    for row in rows {
        let (
            id,
            s,
            o,
            o_kind,
            datatype,
            lang,
            document_id,
            chunk_id,
            batch_id,
            extractor,
            confidence,
            observed_at,
            valid_from,
            valid_to,
            evidence,
        ) = row;
        if o_kind != expected {
            conn.execute(
                "UPDATE pending_claim SET reason = 'kind_mismatch_after_approval' WHERE id = ?1",
                [id],
            )?;
            continue;
        }
        conn.execute(
            "INSERT OR IGNORE INTO claim(
               s, p, o, o_kind, o_datatype, o_lang, document_id, chunk_id, batch_id,
               extractor, confidence, observed_at, valid_from, valid_to, evidence
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
            params![
                s,
                prop,
                o,
                o_kind,
                datatype,
                lang,
                document_id,
                chunk_id,
                batch_id,
                extractor,
                confidence,
                observed_at,
                valid_from,
                valid_to,
                evidence
            ],
        )?;
        enqueue(conn, "ins", &s, prop, &o, &o_kind, &datatype, &lang)?;
        conn.execute("UPDATE chunk SET done = 1 WHERE id = ?1", [&chunk_id])?;
        conn.execute("DELETE FROM pending_claim WHERE id = ?1", [id])?;
        count += 1;
    }
    Ok(count)
}

pub fn retract_claim(
    conn: &Connection,
    store: &Oxigraph,
    claim_id: i64,
    requeue: bool,
) -> Result<Value> {
    let row = conn
        .query_row(
            "SELECT s, p, o, o_kind, o_datatype, o_lang, chunk_id
             FROM claim WHERE id = ?1",
            [claim_id],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, String>(5)?,
                    r.get::<_, String>(6)?,
                ))
            },
        )
        .optional()?
        .ok_or_else(|| Error::new("E_NOT_FOUND", format!("unknown claim {claim_id}")))?;
    let (s, p, o, o_kind, datatype, lang, chunk_id) = row;
    let mut triple_removed = false;
    let mut chunk_requeued = false;

    db::tx(conn, || {
        conn.execute("DELETE FROM claim WHERE id = ?1", [claim_id])?;
        let refs: i64 = conn.query_row(
            "SELECT COUNT(*) FROM claim
             WHERE s = ?1 AND p = ?2 AND o = ?3 AND o_kind = ?4
               AND o_datatype = ?5 AND o_lang = ?6",
            params![&s, &p, &o, &o_kind, &datatype, &lang],
            |r| r.get(0),
        )?;
        if refs == 0 {
            enqueue(conn, "del", &s, &p, &o, &o_kind, &datatype, &lang)?;
            triple_removed = true;
        }
        let remaining: i64 = conn.query_row(
            "SELECT COUNT(*) FROM claim WHERE chunk_id = ?1",
            [&chunk_id],
            |r| r.get(0),
        )?;
        if requeue || remaining == 0 {
            conn.execute("UPDATE chunk SET done = 0 WHERE id = ?1", [&chunk_id])?;
            chunk_requeued = true;
        }
        Ok(())
    })?;

    flush_outbox(conn, store)?;
    db::meta_set(conn, "reasoned", "0")?;
    Ok(json!({
        "ok": true,
        "claim_id": claim_id,
        "triple_removed": triple_removed,
        "chunk_requeued": chunk_requeued,
    }))
}

pub fn retract_chunk(
    conn: &Connection,
    store: &Oxigraph,
    chunk_id: &str,
) -> Result<Value> {
    let exists: i64 = conn.query_row(
        "SELECT COUNT(*) FROM chunk WHERE id = ?1",
        [chunk_id],
        |r| r.get(0),
    )?;
    if exists == 0 {
        return Err(Error::new(
            "E_NOT_FOUND",
            format!("unknown chunk {chunk_id}"),
        ));
    }
    let mut removed = 0usize;
    db::tx(conn, || {
        removed = retract_chunks(conn, &[chunk_id.to_string()])?;
        conn.execute("UPDATE chunk SET done = 0 WHERE id = ?1", [chunk_id])?;
        Ok(())
    })?;
    flush_outbox(conn, store)?;
    db::meta_set(conn, "reasoned", "0")?;
    Ok(json!({
        "ok": true,
        "chunk_id": chunk_id,
        "triples_removed": removed,
        "chunk_requeued": true,
    }))
}

pub fn add_tbox(conn: &Connection, store: &Oxigraph, input: &str) -> Result<Value> {
    let allowed: HashSet<&str> = [
        vocab::RDFS_SUBCLASS,
        vocab::RDFS_SUBPROPERTY,
        vocab::RDFS_DOMAIN,
        vocab::RDFS_RANGE,
        vocab::RDFS_LABEL,
        vocab::SKOS_PREF_LABEL,
        vocab::SKOS_ALT_LABEL,
        vocab::OWL_EQUIVALENT_CLASS,
        vocab::OWL_EQUIVALENT_PROPERTY,
        vocab::OWL_INVERSE_OF,
        vocab::OWL_SAME_AS,
        vocab::OWL_DISJOINT_WITH,
        vocab::RDF_TYPE,
    ]
    .into_iter()
    .collect();
    let mut applied = 0usize;

    db::tx(conn, || {
        for (idx, line) in input.lines().enumerate() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let value: Value = serde_json::from_str(line)
                .map_err(|e| Error::new("E_JSON", format!("line {}: {e}", idx + 1)))?;
            let s = vocab::expand(&req_str(&value, "s")?);
            let p = vocab::expand(&req_str(&value, "p")?);
            let o_raw = req_str(&value, "o")?;
            let o_kind = value
                .get("o_kind")
                .and_then(|v| v.as_str())
                .unwrap_or("iri");
            let o = if o_kind == "iri" {
                vocab::expand(&o_raw)
            } else {
                o_raw
            };
            if !vocab::is_iri(&s) || !vocab::is_iri(&p) {
                return Err(Error::new(
                    "E_INVALID_IRI",
                    format!("line {}: s and p must be IRIs", idx + 1),
                ));
            }
            if o_kind == "iri" && !vocab::is_iri(&o) {
                return Err(Error::new(
                    "E_INVALID_IRI",
                    format!("line {}: o is not an IRI", idx + 1),
                ));
            }
            if !allowed.contains(p.as_str()) {
                return Err(Error::new(
                    "E_TBOX_PREDICATE",
                    format!("line {}: {p} is not a TBox predicate", idx + 1),
                )
                .hint("use apply/claim for ABox facts"));
            }
            let datatype = value.get("datatype").and_then(|v| v.as_str()).unwrap_or("");
            let lang = value.get("lang").and_then(|v| v.as_str()).unwrap_or("");
            enqueue(conn, "ins", &s, &p, &o, o_kind, datatype, lang)?;
            if p == vocab::RDF_TYPE && o_kind == "iri" {
                let kind = match o.as_str() {
                    vocab::OWL_CLASS => Some("class"),
                    vocab::OWL_OBJECT_PROPERTY | vocab::OWL_DATATYPE_PROPERTY => Some("property"),
                    _ => None,
                };
                if let Some(kind) = kind {
                    let label = s.rsplit(':').next().unwrap_or(&s);
                    conn.execute(
                        "INSERT INTO entity(iri, kind, label, updated_at)
                         VALUES (?1, ?2, ?3, ?4)
                         ON CONFLICT(iri) DO UPDATE SET kind = excluded.kind",
                        params![s, kind, label, db::now()],
                    )?;
                }
            }
            applied += 1;
        }
        Ok(())
    })?;

    let flushed = flush_outbox(conn, store)?;
    db::meta_set(conn, "reasoned", "0")?;
    Ok(json!({ "ok": true, "applied": applied, "flushed": flushed }))
}

pub fn seed_entities(conn: &Connection) -> Result<()> {
    for (iri, kind, label) in vocab::core_terms() {
        conn.execute(
            "INSERT INTO entity(iri, kind, label, updated_at)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(iri) DO UPDATE SET kind = excluded.kind, label = excluded.label",
            params![iri, kind, label, db::now()],
        )?;
    }
    Ok(())
}

fn req_str(value: &Value, key: &str) -> Result<String> {
    value
        .get(key)
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .ok_or_else(|| Error::new("E_INVALID", format!("missing string field {key}")))
}
