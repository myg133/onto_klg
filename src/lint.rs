use std::collections::HashMap;

use rusqlite::Connection;
use serde_json::{json, Value};

use crate::apply;
use crate::db;
use crate::error::{Error, Result};
use crate::ingest;
use crate::store::Oxigraph;

pub fn lint(conn: &Connection, store: &Oxigraph) -> Result<Value> {
    let mut issues: Vec<Value> = Vec::new();
    let mut errors = 0usize;

    let reasoned = db::meta_get(conn, "reasoned")?.as_deref() == Some("1");
    if !reasoned {
        issues.push(issue(
            "warn",
            "INFERRED_STALE",
            "inferred triples are stale; run `onto reason`",
            json!({}),
        ));
    }

    let pending_claims = db::table_count(conn, "pending_claim")?;
    if pending_claims > 0 {
        issues.push(issue(
            "warn",
            "PENDING_CLAIMS",
            format!("{pending_claims} claims await proposal approval"),
            json!({ "count": pending_claims }),
        ));
    }
    let outbox = db::table_count(conn, "outbox")?;
    if outbox > 0 {
        issues.push(issue(
            "warn",
            "OUTBOX_PENDING",
            format!("{outbox} graph writes are pending; rerun the last write"),
            json!({ "count": outbox }),
        ));
    }

    let orphan_claims: i64 = conn.query_row(
        "SELECT COUNT(*) FROM claim c
         LEFT JOIN chunk k ON k.id = c.chunk_id
         WHERE k.id IS NULL",
        [],
        |r| r.get(0),
    )?;
    if orphan_claims > 0 {
        errors += 1;
        issues.push(issue(
            "error",
            "ORPHAN_CLAIMS",
            format!("{orphan_claims} claims reference a missing chunk"),
            json!({ "count": orphan_claims }),
        ));
    }

    // Disjoint classes: an entity with two effective types from declared disjoints.
    let disjoint = store.query_json(
        "SELECT DISTINCT ?e ?a ?b WHERE {
           ?e a ?ta . ?ta <http://www.w3.org/2000/01/rdf-schema#subClassOf>* ?a .
           ?e a ?tb . ?tb <http://www.w3.org/2000/01/rdf-schema#subClassOf>* ?b .
           ?a <http://www.w3.org/2002/07/owl#disjointWith> ?b .
         } LIMIT 100",
    )?;
    for row in rows(&disjoint)? {
        errors += 1;
        issues.push(issue(
            "error",
            "DISJOINT_TYPES",
            "entity is typed with two disjoint classes",
            json!({
                "entity": row.get("e"),
                "classes": [row.get("a"), row.get("b")],
            }),
        ));
    }

    // Functional properties with overlapping validity.
    let functional = store.query_json(
        "SELECT ?p WHERE { ?p a <http://www.w3.org/2002/07/owl#FunctionalProperty> }",
    )?;
    let mut checked = 0usize;
    for row in rows(&functional)? {
        let Some(property) = row.get("p") else {
            continue;
        };
        let mut stmt = conn.prepare(
            "SELECT s, o, o_kind, valid_from, valid_to
             FROM claim WHERE p = ?1 ORDER BY s, o",
        )?;
        let claims = stmt
            .query_map([property], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, Option<String>>(3)?,
                    r.get::<_, Option<String>>(4)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut by_subject: HashMap<String, Vec<(String, String, Option<String>, Option<String>)>> =
            HashMap::new();
        for (s, o, kind, from, to) in claims {
            by_subject.entry(s).or_default().push((o, kind, from, to));
        }
        for (subject, values) in by_subject {
            'pairs: for i in 0..values.len() {
                for j in (i + 1)..values.len() {
                    if values[i].0 == values[j].0 && values[i].1 == values[j].1 {
                        continue;
                    }
                    if overlap(
                        values[i].2.as_deref(),
                        values[i].3.as_deref(),
                        values[j].2.as_deref(),
                        values[j].3.as_deref(),
                    ) {
                        errors += 1;
                        checked += 1;
                        issues.push(issue(
                            "error",
                            "FUNCTIONAL_VIOLATION",
                            "functional property has multiple values with overlapping validity",
                            json!({
                                "subject": subject,
                                "property": property,
                                "values": [values[i].0, values[j].0],
                                "valid_from": [values[i].2, values[j].2],
                                "valid_to": [values[i].3, values[j].3],
                            }),
                        ));
                        break 'pairs;
                    }
                }
            }
            if checked >= 100 {
                break;
            }
        }
        if checked >= 100 {
            break;
        }
    }

    // Closed-world data-quality checks; OWL would infer these instead of rejecting.
    let domain = store.query_json(
        "SELECT ?s ?p ?d WHERE {
           ?s ?p ?o . ?p <http://www.w3.org/2000/01/rdf-schema#domain> ?d .
           FILTER(?d != <http://www.w3.org/2002/07/owl#Thing>)
           FILTER NOT EXISTS { ?s a ?c . ?c <http://www.w3.org/2000/01/rdf-schema#subClassOf>* ?d }
         } LIMIT 50",
    )?;
    for row in rows(&domain)? {
        issues.push(issue(
            "warn",
            "DOMAIN_MISMATCH",
            "subject has no type compatible with the property domain",
            json!({
                "subject": row.get("s"),
                "property": row.get("p"),
                "domain": row.get("d"),
            }),
        ));
    }

    let range = store.query_json(
        "SELECT ?s ?p ?o ?r WHERE {
           ?s ?p ?o . ?p <http://www.w3.org/2000/01/rdf-schema#range> ?r .
           ?p a <http://www.w3.org/2002/07/owl#ObjectProperty> .
           FILTER(?r != <http://www.w3.org/2002/07/owl#Thing>)
           FILTER NOT EXISTS { ?o a ?c . ?c <http://www.w3.org/2000/01/rdf-schema#subClassOf>* ?r }
         } LIMIT 50",
    )?;
    for row in rows(&range)? {
        issues.push(issue(
            "warn",
            "RANGE_MISMATCH",
            "object has no type compatible with the property range",
            json!({
                "subject": row.get("s"),
                "property": row.get("p"),
                "object": row.get("o"),
                "range": row.get("r"),
            }),
        ));
    }

    let claims = db::table_count(conn, "claim")?;
    let mentions: i64 = conn.query_row(
        "SELECT COUNT(*) FROM claim WHERE p = 'urn:onto:mentions'",
        [],
        |r| r.get(0),
    )?;
    let relations = claims.saturating_sub(mentions);
    let documents_with_relations: i64 = conn.query_row(
        "SELECT COUNT(DISTINCT document_id) FROM claim
         WHERE p != 'urn:onto:mentions'",
        [],
        |r| r.get(0),
    )?;
    let documents = db::table_count(conn, "document")?;
    let documents_without_relations = documents.saturating_sub(documents_with_relations);
    let relation_coverage = if documents == 0 {
        0.0
    } else {
        documents_with_relations as f64 / documents as f64
    };
    Ok(json!({
        "ok": true,
        "healthy": errors == 0,
        "errors": errors,
        "warnings": issues.iter().filter(|i| i["severity"] == "warn").count(),
        "issues": issues,
        "counts": {
            "documents": documents,
            "chunks": db::table_count(conn, "chunk")?,
            "claims": claims,
            "mentions": mentions,
            "relations": relations,
            "documents_with_relations": documents_with_relations,
            "documents_without_relations": documents_without_relations,
            "relation_coverage": relation_coverage,
            "pending_claims": pending_claims,
            "proposals": db::table_count(conn, "proposal")?,
            "outbox": outbox,
        },
    }))
}

pub fn semantics(conn: &Connection, store: &Oxigraph, limit: u32) -> Result<Value> {
    let limit = limit.min(100);
    let mut duplicate_labels = Vec::new();
    let mut groups = conn.prepare(
        "SELECT lower(label), COUNT(*) FROM entity
         WHERE kind = 'entity' AND COALESCE(label, '') <> ''
         GROUP BY lower(label) HAVING COUNT(*) > 1
         ORDER BY COUNT(*) DESC, lower(label) LIMIT ?1",
    )?;
    let keys = groups
        .query_map([limit], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for (key, count) in keys {
        let mut members = conn.prepare(
            "SELECT e.iri, e.kind, e.label,
                    (SELECT COUNT(*) FROM claim c WHERE c.s = e.iri OR c.o = e.iri)
             FROM entity e WHERE lower(e.label) = ?1 ORDER BY e.iri",
        )?;
        let entities = members
            .query_map([&key], |r| {
                Ok(json!({
                    "iri": r.get::<_, String>(0)?,
                    "kind": r.get::<_, String>(1)?,
                    "label": r.get::<_, String>(2)?,
                    "claims": r.get::<_, i64>(3)?,
                }))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        duplicate_labels.push(json!({"label": key, "count": count, "entities": entities}));
    }

    let documents = ingest::list_documents(conn, limit, true)?;
    let low_claims = apply::list_claims(conn, None, None, true, limit)?;
    let proposals = apply::list_proposals(conn, Some("pending"))?;
    let quality = lint(conn, store)?;

    Ok(json!({
        "ok": true,
        "limit": limit,
        "duplicate_labels": duplicate_labels,
        "zero_relation_documents": documents["documents"],
        "low_confidence_claims": low_claims["claims"],
        "pending_proposals": proposals["proposals"],
        "coverage": quality["counts"],
        "issues": quality["issues"],
    }))
}

fn issue(severity: &str, code: &str, message: impl Into<String>, extra: Value) -> Value {
    let mut value = json!({
        "severity": severity,
        "code": code,
        "message": message.into(),
    });
    if let (Some(target), Some(extra)) = (value.as_object_mut(), extra.as_object()) {
        for (k, v) in extra {
            target.insert(k.clone(), v.clone());
        }
    }
    value
}

fn overlap(
    a_from: Option<&str>,
    a_to: Option<&str>,
    b_from: Option<&str>,
    b_to: Option<&str>,
) -> bool {
    let a_from = a_from.unwrap_or("0000-01-01");
    let a_to = a_to.unwrap_or("9999-12-31");
    let b_from = b_from.unwrap_or("0000-01-01");
    let b_to = b_to.unwrap_or("9999-12-31");
    a_from <= b_to && b_from <= a_to
}

fn rows(value: &Value) -> Result<Vec<HashMap<String, String>>> {
    let bindings = value
        .pointer("/results/bindings")
        .and_then(|v| v.as_array())
        .ok_or_else(|| Error::new("E_SPARQL_RESULT", "missing results.bindings"))?;
    let mut out = Vec::new();
    for binding in bindings {
        let mut row = HashMap::new();
        if let Some(obj) = binding.as_object() {
            for (key, term) in obj {
                if let Some(v) = term.get("value").and_then(|v| v.as_str()) {
                    row.insert(key.clone(), v.to_string());
                }
            }
        }
        out.push(row);
    }
    Ok(out)
}
