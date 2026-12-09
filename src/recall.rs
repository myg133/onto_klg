use std::collections::{HashMap, HashSet};

use rusqlite::{params, params_from_iter, types::Value as SqlValue, Connection};
use serde_json::{json, Value};

use crate::db;
use crate::error::{Error, Result};
use crate::store::Oxigraph;
use crate::vocab;

const INFERRED_GRAPH: &str = "urn:onto:inferred";

struct ChunkHit {
    id: String,
    path: String,
    page: Option<i64>,
    content: String,
    score: f64,
}

pub struct RecallOptions<'a> {
    pub budget: u32,
    pub limit: u32,
    pub as_of: Option<&'a str>,
    pub facts_limit: u32,
    pub compact: bool,
}

pub fn recall(
    conn: &Connection,
    store: &Oxigraph,
    query: &str,
    options: RecallOptions<'_>,
) -> Result<Value> {
    let hits = search_chunks(conn, query, options.limit)?;
    let mut mentions = mentioned_entities(conn, store, &hits)?;
    for (iri, label) in query_entities(conn, query, 8)? {
        mentions.entry(iri).or_insert(label);
    }
    let entity_iris: Vec<String> = mentions.keys().cloned().collect();
    let types = entity_types(store, &entity_iris)?;
    let facts = entity_facts(conn, store, &entity_iris, options.as_of)?;
    let facts_total = facts.len();
    let facts: Vec<Value> = if options.compact {
        facts.into_iter().map(compact_fact).collect()
    } else {
        facts
    };

    let mut used_chars = 0usize;
    let mut chunks = Vec::new();
    for hit in hits {
        let chars = hit.content.chars().count();
        let remaining = options.budget as usize * 4;
        if used_chars >= remaining {
            break;
        }
        let text = if used_chars + chars > remaining {
            truncate_chars(&hit.content, remaining.saturating_sub(used_chars))
        } else {
            hit.content.clone()
        };
        used_chars += text.chars().count();
        chunks.push(json!({
            "id": hit.id,
            "path": hit.path,
            "page": hit.page,
            "content": text,
            "score": hit.score,
        }));
    }

    let mut entities = Vec::new();
    for (iri, label) in &mentions {
        entities.push(json!({
            "iri": iri,
            "label": label,
            "types": types.get(iri).cloned().unwrap_or_default(),
        }));
        used_chars += label.chars().count() + iri.chars().count();
    }

    let mut used_facts = Vec::new();
    for fact in facts.into_iter().take(options.facts_limit as usize) {
        used_chars += fact
            .get("s_label")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .chars()
            .count();
        used_facts.push(fact);
    }

    let stale = db::meta_get(conn, "reasoned")?.as_deref() != Some("1");
    let inferred_facts = used_facts
        .iter()
        .filter(|f| f.get("inferred").and_then(|v| v.as_bool()) == Some(true))
        .count();
    Ok(json!({
        "ok": true,
        "query": query,
        "stale_inferred": stale,
        "chunks": chunks,
        "entities": entities,
        "facts": used_facts,
        "ontology": {
            "entities": entity_iris.len(),
            "facts": used_facts.len(),
            "facts_total": facts_total,
            "inferred_facts": inferred_facts,
        },
        "budget": {
            "tokens_limit": options.budget,
            "tokens_estimate": used_chars / 4,
        },
    }))
}

pub fn get(conn: &Connection, store: &Oxigraph, iri: &str) -> Result<Value> {
    if !vocab::is_iri(iri) {
        return Err(Error::new(
            "E_INVALID_IRI",
            format!("not an absolute IRI: {iri}"),
        ));
    }
    let subject = vocab::iri(iri)?;
    let out_rows = select_rows(
        store,
        &format!(
            "SELECT ?p ?o (EXISTS {{ GRAPH <{INFERRED_GRAPH}> {{ {subject} ?p ?o }} }} AS ?inferred) \
             WHERE {{ {subject} ?p ?o }} ORDER BY ?p ?o LIMIT 200"
        ),
    )?;
    let in_rows = select_rows(
        store,
        &format!(
            "SELECT ?s ?p (EXISTS {{ GRAPH <{INFERRED_GRAPH}> {{ ?s ?p {subject} }} }} AS ?inferred) \
             WHERE {{ ?s ?p {subject} }} ORDER BY ?p ?s LIMIT 200"
        ),
    )?;

    if out_rows.is_empty() && in_rows.is_empty() {
        let found: i64 =
            conn.query_row("SELECT COUNT(*) FROM entity WHERE iri = ?1", [iri], |r| {
                r.get(0)
            })?;
        if found == 0 {
            return Err(Error::new("E_NOT_FOUND", format!("unknown entity {iri}")));
        }
    }

    let mut provenance_set = HashSet::new();
    provenance_set.insert(iri.to_string());
    let provenance = provenance_map(conn, &provenance_set)?;

    let mut label_set = HashSet::new();
    label_set.insert(iri.to_string());
    for row in out_rows.iter().chain(in_rows.iter()) {
        for key in ["p", "o", "s"] {
            if let Some(value) = row.get(key) {
                if vocab::is_iri(value) {
                    label_set.insert(value.clone());
                }
            }
        }
    }
    let edge_labels = labels_for(store, &label_set)?;

    let mut out = Vec::new();
    for row in &out_rows {
        let p = row.get("p").cloned().unwrap_or_default();
        let o = row.get("o").cloned().unwrap_or_default();
        let key = format!("{iri}\u{1}{p}\u{1}{o}");
        let claims: Vec<Value> = provenance
            .get(&key)
            .map(|metas| metas.iter().map(claim_json).collect())
            .unwrap_or_default();
        let sources = claims.len();
        out.push(json!({
            "p": p,
            "p_label": edge_labels.get(&p).cloned().unwrap_or_else(|| p.clone()),
            "o": o,
            "o_label": edge_labels.get(&o).cloned().unwrap_or_else(|| o.clone()),
            "inferred": row.get("inferred").map(|v| v == "true").unwrap_or(false),
            "sources": sources,
            "claims": claims,
        }));
    }
    let mut incoming = Vec::new();
    for row in &in_rows {
        let s = row.get("s").cloned().unwrap_or_default();
        let p = row.get("p").cloned().unwrap_or_default();
        let key = format!("{s}\u{1}{p}\u{1}{iri}");
        let claims: Vec<Value> = provenance
            .get(&key)
            .map(|metas| metas.iter().map(claim_json).collect())
            .unwrap_or_default();
        let sources = claims.len();
        incoming.push(json!({
            "s": s,
            "s_label": edge_labels.get(&s).cloned().unwrap_or_else(|| s.clone()),
            "p": p,
            "p_label": edge_labels.get(&p).cloned().unwrap_or_else(|| p.clone()),
            "inferred": row.get("inferred").map(|v| v == "true").unwrap_or(false),
            "sources": sources,
            "claims": claims,
        }));
    }

    let label: Option<String> = conn
        .query_row(
            "SELECT label FROM entity WHERE iri = ?1 AND COALESCE(label, '') <> ''",
            [iri],
            |r| r.get(0),
        )
        .ok();

    Ok(json!({
        "ok": true,
        "iri": iri,
        "label": label,
        "out": out,
        "in": incoming,
    }))
}

fn query_terms(query: &str) -> Vec<String> {
    query
        .split_whitespace()
        .map(str::trim)
        .filter(|term| !term.is_empty())
        .map(str::to_string)
        .collect()
}

fn query_entities(
    conn: &Connection,
    query: &str,
    limit: u32,
) -> Result<Vec<(String, String)>> {
    let q = query.trim();
    if q.is_empty() {
        return Ok(Vec::new());
    }
    let pattern = format!("%{}%", q.to_lowercase());
    let mut stmt = conn.prepare(
        "SELECT iri, label FROM entity
         WHERE kind = 'entity'
           AND length(COALESCE(label, '')) >= 2
           AND (lower(label) LIKE ?1 OR lower(iri) LIKE ?1)
         ORDER BY CASE WHEN lower(label) = lower(?2) THEN 0 ELSE 1 END,
                  length(label)
         LIMIT ?3",
    )?;
    let rows = stmt.query_map(params![pattern, q, limit], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
    })?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

fn fts_hits(conn: &Connection, fts_query: &str, limit: u32) -> Result<Vec<ChunkHit>> {
    let sql = "SELECT c.id, d.path, c.page, c.content, bm25(chunk_fts)
               FROM chunk_fts
               JOIN chunk c ON c.rowid = chunk_fts.rowid
               JOIN document d ON d.id = c.document_id
               WHERE chunk_fts MATCH ?1
               ORDER BY bm25(chunk_fts)
               LIMIT ?2";
    let mut stmt = conn.prepare(sql)?;
    let rows = stmt.query_map(params![fts_query, limit], |r| {
        Ok(ChunkHit {
            id: r.get(0)?,
            path: r.get(1)?,
            page: r.get(2)?,
            content: r.get(3)?,
            score: r.get(4)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

fn title_hits(conn: &Connection, query: &str, limit: u32) -> Result<Vec<ChunkHit>> {
    let terms = query_terms(query);
    if terms.is_empty() {
        return Ok(Vec::new());
    }
    let mut clauses = Vec::new();
    let mut args: Vec<SqlValue> = Vec::new();
    for term in terms {
        let a = args.len() + 1;
        let b = a + 1;
        clauses.push(format!(
            "(instr(lower(COALESCE(d.title, '')), lower(?{a})) > 0 \
             OR instr(lower(d.path), lower(?{b})) > 0)"
        ));
        args.push(SqlValue::Text(term.clone()));
        args.push(SqlValue::Text(term));
    }
    let n = args.len();
    let sql = format!(
        "SELECT c.id, d.path, c.page, c.content, 0.0
         FROM chunk c JOIN document d ON d.id = c.document_id
         WHERE {} ORDER BY d.path, c.ord LIMIT ?{}",
        clauses.join(" AND "),
        n + 1
    );
    args.push(SqlValue::Integer(limit as i64));
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(params_from_iter(args.iter()), |r| {
        Ok(ChunkHit {
            id: r.get(0)?,
            path: r.get(1)?,
            page: r.get(2)?,
            content: r.get(3)?,
            score: r.get(4)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

fn push_unique(hits: &mut Vec<ChunkHit>, more: Vec<ChunkHit>) {
    for hit in more {
        if !hits.iter().any(|existing| existing.id == hit.id) {
            hits.push(hit);
        }
    }
}

fn search_chunks(conn: &Connection, query: &str, limit: u32) -> Result<Vec<ChunkHit>> {
    let terms = query_terms(query);
    if terms.is_empty() {
        return Ok(Vec::new());
    }

    // Title/path matches first: `dify 迁移` should hit `dify-迁移.md`,
    // and `2026_07` should hit journal paths.
    let mut hits = title_hits(conn, query, limit)?;

    let quoted = terms
        .iter()
        .map(|term| format!("\"{}\"", term.replace('"', "\"\"")))
        .collect::<Vec<_>>();
    if let Ok(more) = fts_hits(conn, &quoted.join(" AND "), limit) {
        push_unique(&mut hits, more);
    }

    // Multi-term AND can be too strict for Chinese notes; fall back to OR.
    if hits.is_empty() && terms.len() > 1 {
        if let Ok(more) = fts_hits(conn, &quoted.join(" OR "), limit) {
            push_unique(&mut hits, more);
        }
    }

    if hits.is_empty() {
        let like_sql = "SELECT c.id, d.path, c.page, c.content, 0.0
                        FROM chunk c JOIN document d ON d.id = c.document_id
                        WHERE instr(lower(c.content), lower(?1)) > 0
                        LIMIT ?2";
        let mut stmt = conn.prepare(like_sql)?;
        let rows = stmt.query_map(params![query, limit], |r| {
            Ok(ChunkHit {
                id: r.get(0)?,
                path: r.get(1)?,
                page: r.get(2)?,
                content: r.get(3)?,
                score: r.get(4)?,
            })
        })?;
        push_unique(&mut hits, rows.collect::<rusqlite::Result<Vec<_>>>()?);
    }

    hits.truncate(limit as usize);
    Ok(hits)
}

fn mentioned_entities(
    conn: &Connection,
    store: &Oxigraph,
    hits: &[ChunkHit],
) -> Result<HashMap<String, String>> {
    let mut entities = HashMap::new();
    if hits.is_empty() {
        return Ok(entities);
    }
    let values = hits
        .iter()
        .map(|h| vocab::iri(&h.id))
        .collect::<Result<Vec<_>>>()?
        .join(" ");
    let query = format!(
        "SELECT ?e ?label WHERE {{ VALUES ?chunk {{ {values} }} \
         ?chunk <urn:onto:mentions> ?e . OPTIONAL {{ ?e <{}> ?label }} }}",
        vocab::RDFS_LABEL
    );
    let rows = select_rows(store, &query)?;
    for row in &rows {
        if let Some(e) = row.get("e") {
            let label = row.get("label").cloned().unwrap_or_else(|| e.clone());
            entities.insert(e.clone(), label);
        }
    }

    if entities.is_empty() {
        let mut stmt = conn.prepare(
            "SELECT iri, label FROM entity
             WHERE kind = 'entity' AND length(COALESCE(label, '')) >= 2
             LIMIT 5000",
        )?;
        let labels = stmt
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        'hits: for hit in hits {
            let content = hit.content.to_lowercase();
            for (iri, label) in &labels {
                if content.contains(&label.to_lowercase()) {
                    entities.insert(iri.clone(), label.clone());
                    if entities.len() >= 30 {
                        break 'hits;
                    }
                }
            }
        }
    }
    Ok(entities)
}

fn entity_types(store: &Oxigraph, iris: &[String]) -> Result<HashMap<String, Vec<String>>> {
    let mut types: HashMap<String, Vec<String>> = HashMap::new();
    if iris.is_empty() {
        return Ok(types);
    }
    let values = iris
        .iter()
        .map(|i| vocab::iri(i))
        .collect::<Result<Vec<_>>>()?
        .join(" ");
    let query = format!(
        "SELECT ?e ?c WHERE {{ VALUES ?e {{ {values} }} ?e a ?c \
         FILTER(?c != <{}>) }}",
        vocab::OWL_THING
    );
    for row in select_rows(store, &query)? {
        if let (Some(e), Some(c)) = (row.get("e"), row.get("c")) {
            types.entry(e.clone()).or_default().push(c.clone());
        }
    }
    Ok(types)
}

fn compact_fact(fact: Value) -> Value {
    let path = fact
        .get("claims")
        .and_then(|v| v.as_array())
        .and_then(|v| v.first())
        .and_then(|v| v.get("path"))
        .cloned()
        .unwrap_or(Value::Null);
    json!({
        "s": fact.get("s"),
        "p": fact.get("p"),
        "p_label": fact.get("p_label"),
        "o": fact.get("o"),
        "o_label": fact.get("o_label"),
        "inferred": fact.get("inferred"),
        "sources": fact.get("sources"),
        "path": path,
    })
}

fn entity_facts(
    conn: &Connection,
    store: &Oxigraph,
    iris: &[String],
    as_of: Option<&str>,
) -> Result<Vec<Value>> {
    if iris.is_empty() {
        return Ok(Vec::new());
    }
    let values = iris
        .iter()
        .map(|i| vocab::iri(i))
        .collect::<Result<Vec<_>>>()?
        .join(" ");
    let query = format!(
        "SELECT DISTINCT ?s ?p ?o \
         (EXISTS {{ GRAPH <{INFERRED_GRAPH}> {{ ?s ?p ?o }} }} AS ?inferred) \
         WHERE {{ \
           {{ VALUES ?s {{ {values} }} ?s ?p ?o }} \
           UNION \
           {{ VALUES ?o {{ {values} }} ?s ?p ?o }} \
           FILTER(?p NOT IN (<{mentions}>, <{rdf_type}>, <{rdfs_label}>, <{pref}>, <{alt}>)) \
         }} LIMIT 200",
        mentions = "urn:onto:mentions",
        rdf_type = vocab::RDF_TYPE,
        rdfs_label = vocab::RDFS_LABEL,
        pref = vocab::SKOS_PREF_LABEL,
        alt = vocab::SKOS_ALT_LABEL,
    );
    let rows = select_rows(store, &query)?;
    if rows.is_empty() {
        return Ok(Vec::new());
    }

    let mut entity_set = HashSet::new();
    for row in &rows {
        if let Some(s) = row.get("s") {
            entity_set.insert(s.clone());
        }
        if let Some(p) = row.get("p") {
            entity_set.insert(p.clone());
        }
        if let Some(o) = row.get("o") {
            if vocab::is_iri(o) {
                entity_set.insert(o.clone());
            }
        }
    }
    let labels = labels_for(store, &entity_set)?;
    let provenance = provenance_map(conn, &entity_set)?;

    let mut facts = Vec::new();
    for row in rows {
        let (Some(s), Some(p), Some(o)) = (row.get("s"), row.get("p"), row.get("o")) else {
            continue;
        };
        let key = format!("{s}\u{1}{p}\u{1}{o}");
        let metas: Vec<&ClaimMeta> = provenance
            .get(&key)
            .map(|v| v.iter().collect())
            .unwrap_or_default();
        let chosen: Vec<&ClaimMeta> = metas
            .iter()
            .copied()
            .filter(|m| as_of.map_or(true, |t| valid_at(m, t)))
            .collect();
        if as_of.is_some() && !metas.is_empty() && chosen.is_empty() {
            continue;
        }
        let chosen = if chosen.is_empty() {
            metas.clone()
        } else {
            chosen
        };
        let latest = chosen
            .iter()
            .copied()
            .max_by(|a, b| a.observed_at.cmp(&b.observed_at));
        let confidence = chosen
            .iter()
            .filter_map(|m| m.confidence)
            .fold(None, |acc: Option<f64>, c| {
                Some(acc.map_or(c, |a| a.max(c)))
            });
        let claims: Vec<Value> = chosen
            .iter()
            .take(5)
            .map(|m| claim_json(m))
            .collect();
        facts.push(json!({
            "s": s,
            "p": p,
            "o": o,
            "s_label": labels.get(s).cloned().unwrap_or_else(|| s.clone()),
            "p_label": labels.get(p).cloned().unwrap_or_else(|| p.clone()),
            "o_label": labels.get(o).cloned().unwrap_or_else(|| o.clone()),
            "confidence": confidence,
            "observed_at": latest.map(|m| m.observed_at.clone()),
            "valid_from": latest.and_then(|m| m.valid_from.clone()),
            "valid_to": latest.and_then(|m| m.valid_to.clone()),
            "sources": metas.len(),
            "claims": claims,
            "inferred": row.get("inferred").map(|v| v == "true").unwrap_or(false),
        }));
    }
    Ok(facts)
}

struct ClaimMeta {
    confidence: Option<f64>,
    observed_at: String,
    valid_from: Option<String>,
    valid_to: Option<String>,
    chunk_id: String,
    document_id: String,
    path: String,
}

fn claim_json(meta: &ClaimMeta) -> Value {
    json!({
        "confidence": meta.confidence,
        "observed_at": meta.observed_at,
        "valid_from": meta.valid_from,
        "valid_to": meta.valid_to,
        "chunk_id": meta.chunk_id,
        "document_id": meta.document_id,
        "path": meta.path,
    })
}

fn valid_at(meta: &ClaimMeta, instant: &str) -> bool {
    meta.valid_from
        .as_deref()
        .map_or(true, |from| from <= instant)
        && meta.valid_to.as_deref().map_or(true, |to| instant <= to)
}

fn provenance_map(
    conn: &Connection,
    iris: &HashSet<String>,
) -> Result<HashMap<String, Vec<ClaimMeta>>> {
    let mut out: HashMap<String, Vec<ClaimMeta>> = HashMap::new();
    if iris.is_empty() {
        return Ok(out);
    }
    let list = iris
        .iter()
        .map(|i| format!("'{}'", i.replace('\'', "''")))
        .collect::<Vec<_>>()
        .join(",");
    let sql = format!(
        "SELECT c.s, c.p, c.o, c.confidence, c.observed_at, c.valid_from, c.valid_to,
                c.chunk_id, c.document_id, COALESCE(d.path, '')
         FROM claim c LEFT JOIN document d ON d.id = c.document_id
         WHERE c.s IN ({list}) OR c.o IN ({list})"
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, Option<f64>>(3)?,
            r.get::<_, String>(4)?,
            r.get::<_, Option<String>>(5)?,
            r.get::<_, Option<String>>(6)?,
            r.get::<_, String>(7)?,
            r.get::<_, String>(8)?,
            r.get::<_, String>(9)?,
        ))
    })?;
    for row in rows {
        let (
            s,
            p,
            o,
            confidence,
            observed_at,
            valid_from,
            valid_to,
            chunk_id,
            document_id,
            path,
        ) = row?;
        out.entry(format!("{s}\u{1}{p}\u{1}{o}"))
            .or_default()
            .push(ClaimMeta {
                confidence,
                observed_at,
                valid_from,
                valid_to,
                chunk_id,
                document_id,
                path,
            });
    }
    Ok(out)
}

fn labels_for(store: &Oxigraph, iris: &HashSet<String>) -> Result<HashMap<String, String>> {
    let mut labels = HashMap::new();
    if iris.is_empty() {
        return Ok(labels);
    }
    let values = iris
        .iter()
        .map(|i| vocab::iri(i))
        .collect::<Result<Vec<_>>>()?
        .join(" ");
    let query = format!(
        "SELECT ?e ?label WHERE {{ VALUES ?e {{ {values} }} ?e <{}> ?label }}",
        vocab::RDFS_LABEL
    );
    for row in select_rows(store, &query)? {
        if let (Some(e), Some(l)) = (row.get("e"), row.get("label")) {
            labels.insert(e.clone(), l.clone());
        }
    }
    Ok(labels)
}

fn select_rows(store: &Oxigraph, query: &str) -> Result<Vec<HashMap<String, String>>> {
    let value = store.query_json(query)?;
    let bindings = value
        .pointer("/results/bindings")
        .and_then(|v| v.as_array())
        .ok_or_else(|| Error::new("E_SPARQL_RESULT", "missing results.bindings"))?;
    let mut rows = Vec::new();
    for binding in bindings {
        let mut row = HashMap::new();
        if let Some(obj) = binding.as_object() {
            for (key, term) in obj {
                if let Some(v) = term.get("value").and_then(|v| v.as_str()) {
                    row.insert(key.clone(), v.to_string());
                }
            }
        }
        rows.push(row);
    }
    Ok(rows)
}

fn truncate_chars(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    text.chars().take(max).collect()
}
