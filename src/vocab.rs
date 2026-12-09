use std::collections::HashMap;

use crate::error::{Error, Result};

pub const RDF: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#";
pub const RDFS: &str = "http://www.w3.org/2000/01/rdf-schema#";
pub const OWL: &str = "http://www.w3.org/2002/07/owl#";
pub const XSD: &str = "http://www.w3.org/2001/XMLSchema#";
pub const SKOS: &str = "http://www.w3.org/2004/02/skos/core#";

pub const RDF_TYPE: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#type";
pub const RDFS_LABEL: &str = "http://www.w3.org/2000/01/rdf-schema#label";
pub const SKOS_PREF_LABEL: &str = "http://www.w3.org/2004/02/skos/core#prefLabel";
pub const SKOS_ALT_LABEL: &str = "http://www.w3.org/2004/02/skos/core#altLabel";
pub const OWL_OBJECT_PROPERTY: &str = "http://www.w3.org/2002/07/owl#ObjectProperty";
pub const OWL_DATATYPE_PROPERTY: &str = "http://www.w3.org/2002/07/owl#DatatypeProperty";
pub const OWL_CLASS: &str = "http://www.w3.org/2002/07/owl#Class";
pub const OWL_THING: &str = "http://www.w3.org/2002/07/owl#Thing";

pub const CLASSES: &[(&str, &str)] = &[
    ("urn:onto:Source", "Source"),
    ("urn:onto:Document", "Document"),
    ("urn:onto:Chunk", "Chunk"),
    ("urn:onto:Person", "Person"),
    ("urn:onto:Organization", "Organization"),
    ("urn:onto:Project", "Project"),
    ("urn:onto:Concept", "Concept"),
    ("urn:onto:Event", "Event"),
    ("urn:onto:CodeSymbol", "CodeSymbol"),
    ("urn:onto:Topic", "Topic"),
];

pub const OBJECT_PROPERTIES: &[(&str, &str, &str, &str)] = &[
    ("urn:onto:mentions", "mentions", "urn:onto:Chunk", OWL_THING),
    (
        "urn:onto:about",
        "about",
        "urn:onto:Document",
        "urn:onto:Topic",
    ),
    ("urn:onto:partOf", "partOf", OWL_THING, OWL_THING),
    (
        "urn:onto:derivedFrom",
        "derivedFrom",
        "urn:onto:Source",
        "urn:onto:Source",
    ),
    (
        "urn:onto:worksFor",
        "worksFor",
        "urn:onto:Person",
        "urn:onto:Organization",
    ),
    (
        "urn:onto:memberOf",
        "memberOf",
        "urn:onto:Person",
        "urn:onto:Organization",
    ),
    ("urn:onto:locatedIn", "locatedIn", OWL_THING, OWL_THING),
    (
        "urn:onto:authoredBy",
        "authoredBy",
        "urn:onto:Document",
        "urn:onto:Person",
    ),
    ("urn:onto:hasTopic", "hasTopic", OWL_THING, "urn:onto:Topic"),
];

pub fn seed_update() -> String {
    let mut triples = String::new();
    for (iri, label) in CLASSES {
        let zh = core_label_zh(iri);
        triples.push_str(&format!(
            "<{iri}> a <{OWL_CLASS}> ; <{RDFS_LABEL}> \"{zh}\"@zh ; <{SKOS_ALT_LABEL}> \"{label}\"@en .\n"
        ));
    }
    triples.push_str(&format!(
        "<urn:onto:Document> <{RDFS_SUBCLASS}> <urn:onto:Source> .\n"
    ));
    for (iri, label, domain, range) in OBJECT_PROPERTIES {
        let zh = core_label_zh(iri);
        triples.push_str(&format!(
            "<{iri}> a <{OWL_OBJECT_PROPERTY}> ; <{RDFS_LABEL}> \"{zh}\"@zh ; <{SKOS_ALT_LABEL}> \"{label}\"@en ; <{RDFS_DOMAIN}> <{domain}> ; <{RDFS_RANGE}> <{range}> .\n"
        ));
    }
    format!(
        "PREFIX rdf: <{RDF}>\nPREFIX rdfs: <{RDFS}>\nPREFIX owl: <{OWL}>\nPREFIX skos: <{SKOS}>\nINSERT DATA {{\n{triples}}}"
    )
}

pub fn core_label_zh(iri: &str) -> &'static str {
    match iri {
        "urn:onto:Source" => "来源",
        "urn:onto:Document" => "文档",
        "urn:onto:Chunk" => "块",
        "urn:onto:Person" => "人",
        "urn:onto:Organization" => "组织",
        "urn:onto:Project" => "项目",
        "urn:onto:Concept" => "概念",
        "urn:onto:Event" => "事件",
        "urn:onto:CodeSymbol" => "代码符号",
        "urn:onto:Topic" => "主题",
        "urn:onto:mentions" => "提及",
        "urn:onto:about" => "关于",
        "urn:onto:partOf" => "属于",
        "urn:onto:derivedFrom" => "来源于",
        "urn:onto:worksFor" => "任职于",
        "urn:onto:memberOf" => "成员",
        "urn:onto:locatedIn" => "位于",
        "urn:onto:authoredBy" => "作者",
        "urn:onto:hasTopic" => "主题",
        _ => "未命名",
    }
}

pub const RDFS_SUBCLASS: &str = "http://www.w3.org/2000/01/rdf-schema#subClassOf";
pub const RDFS_SUBPROPERTY: &str = "http://www.w3.org/2000/01/rdf-schema#subPropertyOf";
pub const RDFS_DOMAIN: &str = "http://www.w3.org/2000/01/rdf-schema#domain";
pub const RDFS_RANGE: &str = "http://www.w3.org/2000/01/rdf-schema#range";
pub const OWL_EQUIVALENT_CLASS: &str = "http://www.w3.org/2002/07/owl#equivalentClass";
pub const OWL_EQUIVALENT_PROPERTY: &str = "http://www.w3.org/2002/07/owl#equivalentProperty";
pub const OWL_INVERSE_OF: &str = "http://www.w3.org/2002/07/owl#inverseOf";
pub const OWL_SAME_AS: &str = "http://www.w3.org/2002/07/owl#sameAs";
pub const OWL_DISJOINT_WITH: &str = "http://www.w3.org/2002/07/owl#disjointWith";
pub const OWL_SYMMETRIC: &str = "http://www.w3.org/2002/07/owl#SymmetricProperty";
pub const OWL_TRANSITIVE: &str = "http://www.w3.org/2002/07/owl#TransitiveProperty";
pub const OWL_FUNCTIONAL: &str = "http://www.w3.org/2002/07/owl#FunctionalProperty";

pub fn core_terms() -> Vec<(&'static str, &'static str, &'static str)> {
    let mut out = Vec::new();
    for (iri, _) in CLASSES {
        out.push((*iri, "class", core_label_zh(iri)));
    }
    for (iri, _, _, _) in OBJECT_PROPERTIES {
        out.push((*iri, "property", core_label_zh(iri)));
    }
    out
}

pub fn expand(value: &str) -> String {
    const PREFIXES: &[(&str, &str)] = &[
        ("rdf:", RDF),
        ("rdfs:", RDFS),
        ("owl:", OWL),
        ("skos:", SKOS),
        ("xsd:", XSD),
        ("onto:", "urn:onto:"),
    ];
    for (prefix, base) in PREFIXES {
        if let Some(rest) = value.strip_prefix(prefix) {
            return format!("{base}{rest}");
        }
    }
    value.to_string()
}

pub fn is_iri(value: &str) -> bool {
    let Some(colon) = value.find(':') else {
        return false;
    };
    if colon == 0 {
        return false;
    }
    let scheme = &value[..colon];
    if !scheme
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
    {
        return false;
    }
    !value.chars().any(|c| {
        c.is_control()
            || c.is_whitespace()
            || matches!(c, '<' | '>' | '"' | '{' | '}' | '|' | '^' | '`' | '\\')
    })
}

pub fn iri(value: &str) -> Result<String> {
    if !is_iri(value) {
        return Err(Error::new(
            "E_INVALID_IRI",
            format!("not an absolute IRI: {value}"),
        ));
    }
    Ok(format!("<{value}>"))
}

pub fn escape_literal(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    for c in value.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            _ => out.push(c),
        }
    }
    out
}

pub fn literal(value: &str, datatype: &str, lang: &str) -> Result<String> {
    let escaped = escape_literal(value);
    if !lang.is_empty() {
        if !lang.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
            return Err(Error::new(
                "E_INVALID_LANG",
                format!("invalid language tag: {lang}"),
            ));
        }
        return Ok(format!("\"{escaped}\"@{lang}"));
    }
    if !datatype.is_empty() {
        return Ok(format!("\"{escaped}\"^^{}", iri(datatype)?));
    }
    Ok(format!("\"{escaped}\""))
}

pub fn object_term(value: &str, kind: &str, datatype: &str, lang: &str) -> Result<String> {
    match kind {
        "iri" => iri(value),
        "literal" => literal(value, datatype, lang),
        other => Err(Error::new(
            "E_INVALID_TERM",
            format!("o_kind must be iri or literal, got {other}"),
        )),
    }
}

pub fn schema_builtins() -> (Vec<&'static str>, HashMap<&'static str, &'static str>) {
    let classes = vec![OWL_THING, OWL_CLASS];
    let mut props = HashMap::new();
    props.insert(RDF_TYPE, "object");
    props.insert(RDFS_LABEL, "data");
    props.insert(SKOS_PREF_LABEL, "data");
    props.insert(SKOS_ALT_LABEL, "data");
    props.insert(RDFS_SUBCLASS, "object");
    props.insert(RDFS_SUBPROPERTY, "object");
    props.insert(RDFS_DOMAIN, "object");
    props.insert(RDFS_RANGE, "object");
    props.insert(OWL_EQUIVALENT_CLASS, "object");
    props.insert(OWL_EQUIVALENT_PROPERTY, "object");
    props.insert(OWL_INVERSE_OF, "object");
    props.insert(OWL_SAME_AS, "object");
    props.insert(OWL_DISJOINT_WITH, "object");
    (classes, props)
}
