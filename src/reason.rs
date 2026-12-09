use rusqlite::Connection;
use serde_json::{json, Value};

use crate::db;
use crate::error::Result;
use crate::store::Oxigraph;
use crate::vocab;

const INFERRED: &str = "urn:onto:inferred";

pub fn reason(conn: &Connection, store: &Oxigraph) -> Result<Value> {
    store.update(&format!(
        "DELETE {{ ?s ?p ?o }} WHERE {{ GRAPH <{INFERRED}> {{ ?s ?p ?o }} }};\n\
         CLEAR SILENT GRAPH <{INFERRED}>"
    ))?;
    let asserted = store.count()?;

    let mut inferred = 0i64;
    let mut rounds = 0u32;
    for round in 1..=50 {
        rounds = round;
        store.update(&rules_update())?;
        let current = graph_count(store)?;
        if current == inferred {
            inferred = current;
            break;
        }
        inferred = current;
    }

    db::meta_set(conn, "reasoned", "1")?;
    Ok(json!({
        "ok": true,
        "asserted": asserted,
        "inferred": inferred,
        "rounds": rounds,
    }))
}

fn graph_count(store: &Oxigraph) -> Result<i64> {
    let value = store.query_json(&format!(
        "SELECT (COUNT(*) AS ?n) WHERE {{ GRAPH <{INFERRED}> {{ ?s ?p ?o }} }}"
    ))?;
    let raw = value
        .pointer("/results/bindings/0/n/value")
        .and_then(|v| v.as_str())
        .unwrap_or("0");
    Ok(raw.parse().unwrap_or(0))
}

fn rules_update() -> String {
    let rules = vec![
        // Subclass and subproperty transitivity.
        insert_both(
            "?a <RDFS_SUBCLASS> ?c",
            "?a <RDFS_SUBCLASS> ?b . ?b <RDFS_SUBCLASS> ?c",
        ),
        insert_both(
            "?a <RDFS_SUBPROPERTY> ?c",
            "?a <RDFS_SUBPROPERTY> ?b . ?b <RDFS_SUBPROPERTY> ?c",
        ),
        // Equivalence materializes both directions.
        insert_both("?a <RDFS_SUBCLASS> ?b", "?a <OWL_EQUIVALENT_CLASS> ?b"),
        insert_both("?b <RDFS_SUBCLASS> ?a", "?a <OWL_EQUIVALENT_CLASS> ?b"),
        insert_both(
            "?a <RDFS_SUBPROPERTY> ?b",
            "?a <OWL_EQUIVALENT_PROPERTY> ?b",
        ),
        insert_both(
            "?b <RDFS_SUBPROPERTY> ?a",
            "?a <OWL_EQUIVALENT_PROPERTY> ?b",
        ),
        // Domain and range are inference rules in OWL, not write-time constraints.
        insert_both(
            "?x <RDF_TYPE> ?c",
            "?x ?p ?y . ?p <RDFS_DOMAIN> ?c . FILTER(?c != <OWL_THING>)",
        ),
        insert_both(
            "?y <RDF_TYPE> ?c",
            "?x ?p ?y . ?p <RDFS_RANGE> ?c . FILTER(?c != <OWL_THING>)",
        ),
        // Property characteristics.
        insert_both("?y ?q ?x", "?x ?p ?y . ?p <OWL_INVERSE_OF> ?q"),
        insert_both("?q <OWL_INVERSE_OF> ?p", "?p <OWL_INVERSE_OF> ?q"),
        insert_both("?y ?p ?x", "?x ?p ?y . ?p <RDF_TYPE> <OWL_SYMMETRIC>"),
        insert_both(
            "?x ?p ?z",
            "?x ?p ?y . ?y ?p ?z . ?p <RDF_TYPE> <OWL_TRANSITIVE>",
        ),
        // sameAs is only asserted explicitly; propagate it non-destructively.
        insert_both("?y <OWL_SAME_AS> ?x", "?x <OWL_SAME_AS> ?y"),
        insert_both(
            "?x <OWL_SAME_AS> ?z",
            "?x <OWL_SAME_AS> ?y . ?y <OWL_SAME_AS> ?z",
        ),
        insert_both("?y <RDF_TYPE> ?c", "?x <OWL_SAME_AS> ?y . ?x <RDF_TYPE> ?c"),
        insert_both("?y ?p ?o", "?x <OWL_SAME_AS> ?y . ?x ?p ?o"),
        insert_both("?s ?p ?y", "?x <OWL_SAME_AS> ?y . ?s ?p ?x"),
    ];
    rules.join(";\n")
}

fn insert_both(template: &str, where_clause: &str) -> String {
    let template = expand(template);
    let where_clause = expand(where_clause);
    format!(
        "INSERT {{ {template} GRAPH <{INFERRED}> {{ {template} }} }}\n\
         WHERE {{ {where_clause} . FILTER NOT EXISTS {{ {template} }} }}"
    )
}

fn expand(text: &str) -> String {
    text.replace("<RDF_TYPE>", &format!("<{}>", vocab::RDF_TYPE))
        .replace("<RDFS_LABEL>", &format!("<{}>", vocab::RDFS_LABEL))
        .replace("<RDFS_SUBCLASS>", &format!("<{}>", vocab::RDFS_SUBCLASS))
        .replace(
            "<RDFS_SUBPROPERTY>",
            &format!("<{}>", vocab::RDFS_SUBPROPERTY),
        )
        .replace("<RDFS_DOMAIN>", &format!("<{}>", vocab::RDFS_DOMAIN))
        .replace("<RDFS_RANGE>", &format!("<{}>", vocab::RDFS_RANGE))
        .replace(
            "<OWL_EQUIVALENT_CLASS>",
            &format!("<{}>", vocab::OWL_EQUIVALENT_CLASS),
        )
        .replace(
            "<OWL_EQUIVALENT_PROPERTY>",
            &format!("<{}>", vocab::OWL_EQUIVALENT_PROPERTY),
        )
        .replace("<OWL_INVERSE_OF>", &format!("<{}>", vocab::OWL_INVERSE_OF))
        .replace("<OWL_SAME_AS>", &format!("<{}>", vocab::OWL_SAME_AS))
        .replace("<OWL_THING>", &format!("<{}>", vocab::OWL_THING))
        .replace("<OWL_SYMMETRIC>", &format!("<{}>", vocab::OWL_SYMMETRIC))
        .replace("<OWL_TRANSITIVE>", &format!("<{}>", vocab::OWL_TRANSITIVE))
}
