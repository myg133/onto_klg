use std::collections::{BTreeSet, HashMap};
use std::fmt::Write as _;

use rusqlite::{params, Connection};
use serde_json::{json, Value};

use crate::db;
use crate::error::Result;
use crate::recall;
use crate::store::Oxigraph;
use crate::vocab;

pub struct Snapshot {
    pub html: String,
    pub summary: Value,
}

pub fn build(
    conn: &Connection,
    store: &Oxigraph,
    doc: Option<&str>,
    limit: u32,
) -> Result<Snapshot> {
    let documents = db::table_count(conn, "document")?;
    let chunks = db::table_count(conn, "chunk")?;
    let claims = db::table_count(conn, "claim")?;
    let pending_claims = db::table_count(conn, "pending_claim")?;
    let pending_proposals: i64 = conn.query_row(
        "SELECT COUNT(*) FROM proposal WHERE status = 'pending'",
        [],
        |r| r.get(0),
    )?;
    let pending_chunks: i64 =
        conn.query_row("SELECT COUNT(*) FROM chunk WHERE done = 0", [], |r| {
            r.get(0)
        })?;
    let low_confidence: i64 = conn.query_row(
        "SELECT COUNT(*) FROM claim WHERE confidence IS NOT NULL AND confidence < 0.7",
        [],
        |r| r.get(0),
    )?;
    let duplicate_labels: i64 = conn.query_row(
        "SELECT COUNT(*) FROM (
           SELECT lower(label) FROM entity
           WHERE kind = 'entity' AND label <> ''
           GROUP BY lower(label) HAVING COUNT(*) > 1
         )",
        [],
        |r| r.get(0),
    )?;
    let labels = load_all_labels(store)?;

    let mut body = String::new();
    let preview_limit = limit.min(50);
    let scope = doc
        .map(|d| format!("文档过滤：<code>{}</code>", esc(d)))
        .unwrap_or_else(|| "全部文档".to_string());
    let _ = write!(
        body,
        "<div class=\"eyebrow\">ONTO / 构建</div><h1>构建快照</h1><p class=\"sub\">生成于 {} · {}</p>",
        esc(&db::now()),
        scope
    );
    body.push_str(&cards(&[
        ("文档", documents.to_string()),
        ("块", chunks.to_string()),
        ("待抽取块", pending_chunks.to_string()),
        ("事实", claims.to_string()),
        ("挂起事实", pending_claims.to_string()),
        ("待批提案", pending_proposals.to_string()),
        ("低置信", low_confidence.to_string()),
        ("重复标签", duplicate_labels.to_string()),
    ]));
    body.push_str("<p class=\"muted\">只读快照。写入仍走 CLI：<code>onto apply</code>、<code>onto approve</code>、<code>onto tbox</code>。</p>");

    // Pending proposals.
    body.push_str("<h2>待批提案</h2>");
    let mut stmt = conn.prepare(
        "SELECT id, kind, iri, COALESCE(label, ''), created_at
         FROM proposal WHERE status = 'pending' ORDER BY id LIMIT ?1",
    )?;
    let proposals = stmt
        .query_map([limit], |r| {
            let id = r.get::<_, i64>(0)?;
            let iri = r.get::<_, String>(2)?;
            let label = r.get::<_, String>(3)?;
            let label = if label.is_empty() {
                label_of(&labels, &iri)
            } else {
                label
            };
            let kind = kind_label(&r.get::<_, String>(1)?).to_string();
            Ok(vec![
                id.to_string(),
                kind,
                iri,
                label,
                r.get::<_, String>(4)?,
                format!("onto approve {id}"),
            ])
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    body.push_str(&table(
        &["编号", "类型", "IRI", "标签", "创建时间", "命令"],
        proposals,
    ));

    // Pending claims.
    body.push_str("<h2>挂起事实</h2>");
    let mut stmt = conn.prepare(
        "SELECT p.id, p.s, p.p, p.o, p.reason, COALESCE(d.path, ''),
                COALESCE(p.confidence, -1), COALESCE(p.evidence, '')
         FROM pending_claim p
         LEFT JOIN chunk c ON c.id = p.chunk_id
         LEFT JOIN document d ON d.id = c.document_id
         WHERE (?1 IS NULL OR p.document_id = ?1)
         ORDER BY p.id LIMIT ?2",
    )?;
    let pending = stmt
        .query_map(params![doc, limit], |r| {
            let confidence: f64 = r.get(6)?;
            let predicate = r.get::<_, String>(2)?;
            Ok(vec![
                r.get::<_, i64>(0)?.to_string(),
                r.get::<_, String>(1)?,
                label_of(&labels, &predicate),
                r.get::<_, String>(3)?,
                reason_label(&r.get::<_, String>(4)?).to_string(),
                display_path(&r.get::<_, String>(5)?),
                if confidence < 0.0 {
                    String::new()
                } else {
                    format!("{confidence:.2}")
                },
                truncate(&r.get::<_, String>(7)?, 300),
            ])
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    body.push_str(&table(
        &[
            "编号",
            "主体",
            "谓词",
            "客体",
            "原因",
            "来源",
            "置信度",
            "证据",
        ],
        pending,
    ));

    // Low confidence claims.
    body.push_str("<h2>低置信事实（&lt; 0.7）</h2>");
    let mut stmt = conn.prepare(
        "SELECT c.id, c.s, c.p, c.o, c.confidence, COALESCE(d.path, ''), COALESCE(c.evidence, '')
         FROM claim c
         LEFT JOIN document d ON d.id = c.document_id
         WHERE c.confidence IS NOT NULL AND c.confidence < 0.7
           AND (?1 IS NULL OR c.document_id = ?1)
         ORDER BY c.confidence LIMIT ?2",
    )?;
    let low = stmt
        .query_map(params![doc, limit], |r| {
            let predicate = r.get::<_, String>(2)?;
            Ok(vec![
                r.get::<_, i64>(0)?.to_string(),
                r.get::<_, String>(1)?,
                label_of(&labels, &predicate),
                r.get::<_, String>(3)?,
                format!("{:.2}", r.get::<_, f64>(4)?),
                display_path(&r.get::<_, String>(5)?),
                truncate(&r.get::<_, String>(6)?, 300),
            ])
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    body.push_str(&table(
        &["编号", "主体", "谓词", "客体", "置信度", "来源", "证据"],
        low,
    ));

    // Coverage.
    body.push_str("<h2>文档覆盖</h2>");
    let mut stmt = conn.prepare(
        "SELECT d.path,
                (SELECT COUNT(*) FROM chunk c WHERE c.document_id = d.id),
                (SELECT COUNT(*) FROM chunk c WHERE c.document_id = d.id AND c.done = 1),
                (SELECT COUNT(*) FROM claim cl WHERE cl.document_id = d.id)
         FROM document d
         WHERE (?1 IS NULL OR d.id = ?1)
         ORDER BY d.path LIMIT ?2",
    )?;
    let coverage = stmt
        .query_map(params![doc, limit], |r| {
            let total: i64 = r.get(1)?;
            let done: i64 = r.get(2)?;
            Ok(vec![
                display_path(&r.get::<_, String>(0)?),
                total.to_string(),
                done.to_string(),
                (total - done).to_string(),
                r.get::<_, i64>(3)?.to_string(),
            ])
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    if coverage.is_empty() {
        body.push_str("<p class=\"muted\">无。</p>");
    }
    for row in coverage {
        let path = &row[0];
        let total: i64 = row[1].parse().unwrap_or(0);
        let done: i64 = row[2].parse().unwrap_or(0);
        let pending: i64 = row[3].parse().unwrap_or(0);
        let claims: i64 = row[4].parse().unwrap_or(0);
        let pct = if total > 0 { done * 100 / total } else { 0 };
        let _ = write!(
            body,
            "<div class=\"doc\"><div class=\"doc-head\"><code>{}</code><span>已完成 {} / {} 块 · 待抽取 {} · 事实 {}</span></div><div class=\"meter\"><i style=\"width:{}%\"></i></div></div>",
            esc(path),
            done,
            total,
            pending,
            claims,
            pct
        );
    }

    // Pending chunk previews.
    body.push_str("<h2>待抽取块预览</h2>");
    let mut stmt = conn.prepare(
        "SELECT c.id, COALESCE(d.path, ''), c.page, c.content
         FROM chunk c LEFT JOIN document d ON d.id = c.document_id
         WHERE c.done = 0 AND (?1 IS NULL OR c.document_id = ?1)
         ORDER BY d.path, c.ord LIMIT ?2",
    )?;
    let previews = stmt
        .query_map(params![doc, preview_limit], |r| {
            Ok((
                r.get::<_, String>(0)?,
                display_path(&r.get::<_, String>(1)?),
                r.get::<_, Option<i64>>(2)?,
                r.get::<_, String>(3)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for (id, path, page, content) in previews {
        let _ = write!(
            body,
            "<details class=\"chunk\"><summary><code>{}</code> {} · 页码 {}</summary><pre>{}</pre></details>",
            esc(&id),
            esc(&path),
            page.map(|p| p.to_string())
                .unwrap_or_else(|| "未标注".to_string()),
            esc(&truncate(&content, 3000))
        );
    }

    // Duplicate labels.
    body.push_str("<h2>重复标签</h2>");
    let mut stmt = conn.prepare(
        "SELECT lower(label), COUNT(*) FROM entity
         WHERE kind = 'entity' AND label <> ''
         GROUP BY lower(label) HAVING COUNT(*) > 1
         ORDER BY COUNT(*) DESC LIMIT ?1",
    )?;
    let dups = stmt
        .query_map([limit], |r| {
            Ok(vec![
                r.get::<_, String>(0)?,
                r.get::<_, i64>(1)?.to_string(),
            ])
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    body.push_str(&table(&["标签", "实体数"], dups));

    Ok(Snapshot {
        html: page("构建快照", &body),
        summary: json!({
            "mode": "build",
            "documents": documents,
            "chunks": chunks,
            "pending_chunks": pending_chunks,
            "claims": claims,
            "pending_claims": pending_claims,
            "pending_proposals": pending_proposals,
            "low_confidence": low_confidence,
            "duplicate_labels": duplicate_labels,
        }),
    })
}

pub fn consume(
    conn: &Connection,
    store: &Oxigraph,
    query: &str,
    budget: u32,
    limit: u32,
    as_of: Option<&str>,
) -> Result<Snapshot> {
    let value = recall::recall(
        conn,
        store,
        query,
        recall::RecallOptions {
            budget,
            limit,
            as_of,
            facts_limit: 200,
            compact: false,
        },
    )?;
    let chunks = value["chunks"].as_array().cloned().unwrap_or_default();
    let entities = value["entities"].as_array().cloned().unwrap_or_default();
    let facts = value["facts"].as_array().cloned().unwrap_or_default();
    let stale = value["stale_inferred"].as_bool().unwrap_or(false);
    let tokens = value["budget"]["tokens_estimate"].as_u64().unwrap_or(0);
    let labels = load_all_labels(store)?;

    let mut body = String::new();
    let _ = write!(
        body,
        "<div class=\"eyebrow\">ONTO / 召回</div><h1>召回快照</h1><p class=\"sub\">生成于 {} · 查询 <code>{}</code>",
        esc(&db::now()),
        esc(query)
    );
    if let Some(as_of) = as_of {
        let _ = write!(body, " · 时点 <code>{}</code>", esc(as_of));
    }
    body.push_str("</p>");
    if stale {
        body.push_str(
            "<p class=\"warn\">推理结果已过期，请先运行 <code>onto reason</code> 再使用。</p>",
        );
    }
    body.push_str(&cards(&[
        ("召回块", chunks.len().to_string()),
        ("实体", entities.len().to_string()),
        ("事实", facts.len().to_string()),
        ("令牌", tokens.to_string()),
    ]));

    if let Some(graph) = graph_section(store, &entities, &facts, &labels)? {
        body.push_str("<h2>实体关系图</h2>");
        body.push_str(&graph);
    }

    body.push_str("<h2>事实</h2>");
    if facts.is_empty() {
        body.push_str("<p class=\"muted\">本次召回窗口内没有非提及事实。</p>");
    } else {
        for f in &facts {
            let s_label = vstr(f, "s_label");
            let predicate_full = vstr(f, "p");
            let predicate = label_of(&labels, &predicate_full);
            let o_label = vstr(f, "o_label");
            let confidence = f["confidence"].as_f64();
            let _ = write!(
                body,
                "<div class=\"fact\"><div class=\"fact-line\"><span class=\"pill\">{}</span><span class=\"pred\" title=\"{}\">{}</span><span class=\"pill\">{}</span>",
                esc(&s_label),
                esc(&predicate_full),
                esc(&predicate),
                esc(&o_label)
            );
            if let Some(c) = confidence {
                let _ = write!(
                    body,
                    "<span class=\"badge {}\">{:.2}</span>",
                    confidence_badge_class(c),
                    c
                );
            } else {
                body.push_str("<span class=\"badge\">-</span>");
            }
            body.push_str("</div>");
            if let Some(c) = confidence {
                let _ = write!(
                    body,
                    "<div class=\"meter {}\"><i style=\"width:{:.0}%\"></i></div>",
                    confidence_class(c),
                    c * 100.0
                );
            }
            let _ = write!(
                body,
                "<div class=\"fact-meta\"><span>观察于 {}</span><span>有效期 {}</span><span>来源 {}</span></div>",
                esc(f["observed_at"].as_str().unwrap_or("-")),
                esc(&valid_range(f)),
                f["sources"].as_u64().unwrap_or(0)
            );
            let claims = f["claims"].as_array().cloned().unwrap_or_default();
            if claims.len() > 1 {
                body.push_str("<details><summary class=\"badge\">多条来源</summary>");
                for c in &claims {
                    let _ = write!(
                        body,
                        "<div class=\"fact-meta\"><span>置信度 {}</span><span>观察于 {}</span><span>有效期 {}</span></div>",
                        c["confidence"]
                            .as_f64()
                            .map(|x| format!("{x:.2}"))
                            .unwrap_or_else(|| "-".into()),
                        esc(c["observed_at"].as_str().unwrap_or("-")),
                        esc(&valid_range(c))
                    );
                }
                body.push_str("</details>");
            }
            body.push_str("</div>");
        }
    }

    body.push_str("<h2>实体</h2>");
    if entities.is_empty() {
        body.push_str("<p class=\"muted\">无。</p>");
    }
    for e in &entities {
        let types = e["types"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|v| v.as_str())
                    .map(|v| label_of(&labels, v))
                    .collect::<Vec<_>>()
                    .join("、")
            })
            .unwrap_or_default();
        let _ = write!(
            body,
            "<div class=\"entity\"><span class=\"pill\">{}</span><code>{}</code><span class=\"badge\">{}</span></div>",
            esc(&vstr(e, "label")),
            esc(&vstr(e, "iri")),
            esc(&types)
        );
    }

    body.push_str("<h2>证据块</h2>");
    for chunk in &chunks {
        let id = vstr(chunk, "id");
        let path = display_path(&vstr(chunk, "path"));
        let page = chunk["page"]
            .as_i64()
            .map(|p| p.to_string())
            .unwrap_or_else(|| "-".into());
        let rank = chunk["score"]
            .as_f64()
            .map(|s| format!("相关度 {:.2}", -s))
            .unwrap_or_else(|| "相关度 -".into());
        let content = vstr(chunk, "content");
        let _ = write!(
            body,
            "<details class=\"chunk\"><summary><span class=\"rank\">{}</span><code>{}</code><span class=\"muted\">{}</span><span class=\"badge\">页码 {}</span></summary><pre>{}</pre></details>",
            esc(&rank),
            esc(&id),
            esc(&path),
            esc(&page),
            esc(&truncate(&content, 4000))
        );
    }

    Ok(Snapshot {
        html: page("召回快照", &body),
        summary: json!({
            "mode": "consume",
            "query": query,
            "chunks": chunks.len(),
            "entities": entities.len(),
            "facts": facts.len(),
            "tokens_estimate": tokens,
            "stale_inferred": stale,
        }),
    })
}

struct GraphNode {
    iri: String,
    label: String,
    class: String,
    x: f64,
    y: f64,
    degree: usize,
}

struct GraphEdge {
    source: usize,
    target: usize,
    predicate: String,
}

fn graph_section(
    store: &Oxigraph,
    entities: &[Value],
    facts: &[Value],
    labels: &HashMap<String, String>,
) -> Result<Option<String>> {
    const MAX_NODES: usize = 30;
    const MAX_EDGES: usize = 60;

    let mut nodes: Vec<GraphNode> = Vec::new();
    let mut index: HashMap<String, usize> = HashMap::new();
    let mut edges: Vec<GraphEdge> = Vec::new();

    for entity in entities {
        let iri = vstr(entity, "iri");
        if iri.is_empty() {
            continue;
        }
        let label = vstr(entity, "label");
        let class = entity["types"]
            .as_array()
            .and_then(|a| a.first())
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        add_graph_node(&mut nodes, &mut index, &iri, &label, &class, MAX_NODES);
    }

    for fact in facts {
        let s = vstr(fact, "s");
        let o = vstr(fact, "o");
        if !vocab::is_iri(&s) || !vocab::is_iri(&o) {
            continue;
        }
        let s_label = vstr(fact, "s_label");
        let o_label = vstr(fact, "o_label");
        let Some(source) = add_graph_node(&mut nodes, &mut index, &s, &s_label, "", MAX_NODES)
        else {
            continue;
        };
        let Some(target) = add_graph_node(&mut nodes, &mut index, &o, &o_label, "", MAX_NODES)
        else {
            continue;
        };
        if source == target {
            continue;
        }
        edges.push(GraphEdge {
            source,
            target,
            predicate: vstr(fact, "p"),
        });
        if edges.len() >= MAX_EDGES {
            break;
        }
    }

    if edges.is_empty() {
        return Ok(None);
    }
    for edge in &edges {
        nodes[edge.source].degree += 1;
        nodes[edge.target].degree += 1;
    }

    let missing: Vec<String> = nodes
        .iter()
        .filter(|n| n.class.is_empty())
        .map(|n| n.iri.clone())
        .collect();
    if !missing.is_empty() {
        let values = missing
            .iter()
            .map(|iri| vocab::iri(iri))
            .collect::<Result<Vec<_>>>()?
            .join(" ");
        let query = format!(
            "SELECT ?e ?c WHERE {{ VALUES ?e {{ {values} }} ?e a ?c FILTER(?c != <{}>) }}",
            vocab::OWL_THING
        );
        if let Ok(value) = store.query_json(&query) {
            if let Some(bindings) = value
                .pointer("/results/bindings")
                .and_then(|v| v.as_array())
            {
                for binding in bindings {
                    let (Some(entity), Some(class)) = (
                        binding["e"]["value"].as_str(),
                        binding["c"]["value"].as_str(),
                    ) else {
                        continue;
                    };
                    if let Some(idx) = index.get(entity) {
                        if nodes[*idx].class.is_empty() {
                            nodes[*idx].class = class.to_string();
                        }
                    }
                }
            }
        }
    }

    radial_layout(&mut nodes);
    force_layout(&mut nodes, &edges);
    Ok(Some(render_graph(&nodes, &edges, labels)))
}

fn add_graph_node(
    nodes: &mut Vec<GraphNode>,
    index: &mut HashMap<String, usize>,
    iri: &str,
    label: &str,
    class: &str,
    max: usize,
) -> Option<usize> {
    if let Some(idx) = index.get(iri) {
        return Some(*idx);
    }
    if nodes.len() >= max {
        return None;
    }
    let label = if label.is_empty() {
        short_iri(iri)
    } else {
        label.to_string()
    };
    let idx = nodes.len();
    nodes.push(GraphNode {
        iri: iri.to_string(),
        label,
        class: class.to_string(),
        x: 0.0,
        y: 0.0,
        degree: 0,
    });
    index.insert(iri.to_string(), idx);
    Some(idx)
}

fn radial_layout(nodes: &mut [GraphNode]) {
    let n = nodes.len();
    if n == 0 {
        return;
    }
    let cx = 480.0;
    let cy = 310.0;
    let mut order: Vec<usize> = (0..n).collect();
    order.sort_by(|&a, &b| nodes[b].degree.cmp(&nodes[a].degree).then(a.cmp(&b)));
    nodes[order[0]].x = cx;
    nodes[order[0]].y = cy;

    let rest = &order[1..];
    let inner = rest.len().min(12);
    for (k, &idx) in rest.iter().enumerate() {
        let (offset, count, radius) = if k < inner {
            (0, inner, 200.0)
        } else {
            (12, rest.len() - 12, 280.0)
        };
        if count == 0 {
            continue;
        }
        let slot = k - offset;
        let angle =
            std::f64::consts::TAU * slot as f64 / count as f64 - std::f64::consts::FRAC_PI_2;
        nodes[idx].x = cx + radius * angle.cos();
        nodes[idx].y = cy + radius * angle.sin();
    }
}

fn force_layout(nodes: &mut [GraphNode], edges: &[GraphEdge]) {
    let n = nodes.len();
    if n < 2 {
        return;
    }
    let w = 960.0;
    let h = 620.0;
    let cx = w / 2.0;
    let cy = h / 2.0;
    let k = (w * h / n as f64).sqrt() * 0.7;
    let mut temperature = w.min(h) / 8.0;
    let mut disp = vec![(0.0f64, 0.0f64); n];

    for _ in 0..260 {
        for d in disp.iter_mut() {
            *d = (0.0, 0.0);
        }

        // Repulsion keeps labels and circles apart.
        for i in 0..n {
            for j in (i + 1)..n {
                let dx = nodes[i].x - nodes[j].x;
                let dy = nodes[i].y - nodes[j].y;
                let dist = (dx * dx + dy * dy).sqrt().max(1.0);
                let force = k * k / dist;
                let fx = dx / dist * force;
                let fy = dy / dist * force;
                disp[i].0 += fx;
                disp[i].1 += fy;
                disp[j].0 -= fx;
                disp[j].1 -= fy;
            }
        }

        // Springs pull related entities together, but weaker than repulsion.
        for edge in edges {
            let dx = nodes[edge.target].x - nodes[edge.source].x;
            let dy = nodes[edge.target].y - nodes[edge.source].y;
            let dist = (dx * dx + dy * dy).sqrt().max(1.0);
            let force = dist * dist / k * 0.45;
            let fx = dx / dist * force;
            let fy = dy / dist * force;
            disp[edge.source].0 += fx;
            disp[edge.source].1 += fy;
            disp[edge.target].0 -= fx;
            disp[edge.target].1 -= fy;
        }

        // Gravity keeps the graph centered instead of drifting.
        for (i, node) in nodes.iter().enumerate() {
            disp[i].0 += (cx - node.x) * 0.07;
            disp[i].1 += (cy - node.y) * 0.07;
        }

        // Cool down so the layout settles instead of oscillating.
        for (i, node) in nodes.iter_mut().enumerate() {
            let (dx, dy) = disp[i];
            let len = (dx * dx + dy * dy).sqrt();
            if len > 0.0 {
                let step = len.min(temperature);
                node.x = (node.x + dx / len * step).clamp(70.0, w - 70.0);
                node.y = (node.y + dy / len * step).clamp(70.0, h - 80.0);
            }
        }
        temperature = (temperature * 0.985).max(0.6);
    }

    // Final collision relaxation: no overlapping circles before render.
    for _ in 0..40 {
        for i in 0..n {
            for j in (i + 1)..n {
                let dx = nodes[j].x - nodes[i].x;
                let dy = nodes[j].y - nodes[i].y;
                let dist = (dx * dx + dy * dy).sqrt().max(0.1);
                let min = graph_radius(nodes[i].degree) + graph_radius(nodes[j].degree) + 18.0;
                if dist < min {
                    let push = (min - dist) / 2.0;
                    let ux = dx / dist;
                    let uy = dy / dist;
                    nodes[i].x = (nodes[i].x - ux * push).clamp(70.0, w - 70.0);
                    nodes[i].y = (nodes[i].y - uy * push).clamp(70.0, h - 80.0);
                    nodes[j].x = (nodes[j].x + ux * push).clamp(70.0, w - 70.0);
                    nodes[j].y = (nodes[j].y + uy * push).clamp(70.0, h - 80.0);
                }
            }
        }
    }
}

fn render_graph(
    nodes: &[GraphNode],
    edges: &[GraphEdge],
    labels: &HashMap<String, String>,
) -> String {
    let mut svg = String::new();
    svg.push_str(
        "<div class=\"graph\"><svg viewBox=\"0 0 960 620\" role=\"img\" aria-label=\"Entity relationship graph\">",
    );
    svg.push_str("<defs><marker id=\"arrow\" viewBox=\"0 0 10 10\" refX=\"8\" refY=\"5\" markerWidth=\"6\" markerHeight=\"6\" orient=\"auto-start-reverse\"><path d=\"M 0 0 L 10 5 L 0 10 z\" fill=\"#8ea0bd\"/></marker></defs>");
    svg.push_str("<circle cx=\"480\" cy=\"310\" r=\"200\" class=\"ring\"/>");
    svg.push_str("<circle cx=\"480\" cy=\"310\" r=\"280\" class=\"ring\"/>");

    for edge in edges {
        let a = &nodes[edge.source];
        let b = &nodes[edge.target];
        let dx = b.x - a.x;
        let dy = b.y - a.y;
        let dist = (dx * dx + dy * dy).sqrt().max(1.0);
        let ux = dx / dist;
        let uy = dy / dist;
        let x1 = a.x + ux * graph_radius(a.degree);
        let y1 = a.y + uy * graph_radius(a.degree);
        let x2 = b.x - ux * graph_radius(b.degree);
        let y2 = b.y - uy * graph_radius(b.degree);
        let _ = write!(
            svg,
            "<line class=\"edge\" x1=\"{x1:.1}\" y1=\"{y1:.1}\" x2=\"{x2:.1}\" y2=\"{y2:.1}\" marker-end=\"url(#arrow)\"><title>{} → {}</title></line>",
            esc(&a.label),
            esc(&b.label)
        );
        if edges.len() <= 8 {
            let mx = (x1 + x2) / 2.0 - uy * 10.0;
            let my = (y1 + y2) / 2.0 + ux * 10.0;
            let _ = write!(
                svg,
                "<text class=\"edge-label\" x=\"{mx:.1}\" y=\"{my:.1}\">{}</text>",
                esc(&label_of(labels, &edge.predicate))
            );
        }
    }

    for node in nodes {
        let radius = graph_radius(node.degree);
        let color = class_color(&short_iri(&node.class));
        let title = if node.class.is_empty() {
            node.label.clone()
        } else {
            format!("{} · {}", node.label, label_of(labels, &node.class))
        };
        let _ = write!(
            svg,
            "<g class=\"node\"><title>{}</title><circle cx=\"{:.1}\" cy=\"{:.1}\" r=\"{radius:.1}\" fill=\"{color}\" fill-opacity=\"0.18\" stroke=\"{color}\" stroke-width=\"1.5\"/><text class=\"node-label\" x=\"{:.1}\" y=\"{:.1}\">{}</text></g>",
            esc(&title),
            node.x,
            node.y,
            node.x,
            node.y + radius + 16.0,
            esc(&truncate(&node.label, 14))
        );
    }
    svg.push_str("</svg>");

    let classes: BTreeSet<&str> = nodes
        .iter()
        .map(|n| n.class.as_str())
        .filter(|c| !c.is_empty())
        .collect();
    if !classes.is_empty() {
        svg.push_str("<div class=\"legend\">");
        for class in classes {
            let color = class_color(&short_iri(class));
            let _ = write!(
                svg,
                "<span><i style=\"background:{color}\"></i>{}</span>",
                esc(&label_of(labels, class))
            );
        }
        svg.push_str("</div>");
    }
    svg.push_str("</div>");
    svg
}

fn graph_radius(degree: usize) -> f64 {
    (17.0 + degree as f64 * 2.0).min(30.0)
}

fn class_color(class: &str) -> &'static str {
    match class {
        "Project" => "#67e8f9",
        "Topic" => "#a78bfa",
        "Person" => "#34d399",
        "Organization" => "#fbbf24",
        "Concept" => "#f472b6",
        "Event" => "#fb7185",
        _ => "#94a3b8",
    }
}

fn page(title: &str, body: &str) -> String {
    format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width, initial-scale=1\"><title>{}</title><style>{}</style></head><body><div class=\"wrap\">{}</div></body></html>",
        esc(title),
        CSS,
        body
    )
}

const CSS: &str = r#"
:root {
  color-scheme: dark;
  --bg: #070b16;
  --panel: #0f1830cc;
  --line: #8ab4ff1f;
  --text: #e7eefc;
  --muted: #8ea0bd;
  --accent: #67e8f9;
  --accent2: #a78bfa;
  --good: #34d399;
  --warn: #fbbf24;
  --bad: #fb7185;
  --radius: 16px;
}
* { box-sizing: border-box; }
html, body { margin: 0; min-height: 100%; }
body {
  font: 15px/1.55 ui-sans-serif, system-ui, -apple-system, "Segoe UI", sans-serif;
  color: var(--text);
  background:
    radial-gradient(1100px 620px at 8% -10%, #1d4ed855, transparent 62%),
    radial-gradient(900px 540px at 100% 0%, #7c3aed3d, transparent 60%),
    radial-gradient(700px 420px at 50% 110%, #0891b22e, transparent 60%),
    var(--bg);
  background-attachment: fixed;
}
.wrap { max-width: 1180px; margin: 0 auto; padding: 48px 24px 96px; }
.hero { margin-bottom: 30px; }
.eyebrow {
  font-size: .72rem; font-weight: 700; letter-spacing: .2em; text-transform: uppercase;
  color: var(--accent);
}
h1 {
  margin: .35rem 0 .45rem;
  font-size: clamp(2rem, 4vw, 3rem);
  line-height: 1.03; letter-spacing: -.035em;
  background: linear-gradient(100deg, #fff 10%, #a5f3fc 48%, #c4b5fd 92%);
  -webkit-background-clip: text; background-clip: text; color: transparent;
}
.sub { margin: 0; color: var(--muted); }
.cards { display: flex; flex-wrap: wrap; gap: 12px; margin: 26px 0 10px; }
.card {
  min-width: 112px; padding: 14px 18px;
  background: linear-gradient(160deg, #ffffff10, #ffffff04);
  border: 1px solid var(--line); border-radius: var(--radius);
  box-shadow: 0 14px 44px #0007; backdrop-filter: blur(12px);
}
.card b {
  display: block; font-size: 1.75rem; line-height: 1.05;
  background: linear-gradient(100deg, #e0f2fe, #a5f3fc 55%, #c4b5fd);
  -webkit-background-clip: text; background-clip: text; color: transparent;
}
.card span { display: block; margin-top: .25rem; font-size: .72rem; letter-spacing: .06em; text-transform: uppercase; color: var(--muted); }
h2 {
  display: flex; align-items: center; gap: .6rem;
  margin: 38px 0 14px; font-size: 1.05rem; letter-spacing: .015em;
}
h2::before {
  content: ""; width: 8px; height: 8px; border-radius: 999px;
  background: var(--accent); box-shadow: 0 0 18px var(--accent);
}
.panel {
  background: var(--panel); border: 1px solid var(--line); border-radius: var(--radius);
  padding: 4px 16px; overflow: hidden; backdrop-filter: blur(12px);
}
table { width: 100%; border-collapse: collapse; }
th {
  padding: .72rem .5rem; text-align: left; font-size: .7rem;
  letter-spacing: .09em; text-transform: uppercase; color: var(--muted);
  border-bottom: 1px solid var(--line); white-space: nowrap;
}
td { padding: .62rem .5rem; border-bottom: 1px solid #8ab4ff12; vertical-align: top; white-space: pre-line; word-break: break-word; }
tr:last-child td { border-bottom: 0; }
tr:hover td { background: #7dd3fc0a; }
code { font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace; font-size: .86em; color: #bfe9ff; }
.muted { color: var(--muted); }
.warn {
  border: 1px solid #fbbf2455; background: #fbbf2414; color: #fde68a;
  padding: .8rem 1rem; border-radius: 12px;
}
.pill {
  display: inline-block; padding: .14rem .55rem; border-radius: 999px;
  background: #7dd3fc14; border: 1px solid #7dd3fc33; color: #bae6fd;
  font-size: .78rem; font-weight: 600;
}
.pill.pred { background: #a78bfa16; border-color: #a78bfa38; color: #ddd6fe; font-family: ui-monospace, monospace; font-weight: 500; }
.badge {
  display: inline-block; padding: .1rem .5rem; border-radius: 999px;
  background: #ffffff0d; border: 1px solid var(--line); color: var(--muted);
  font-size: .72rem; letter-spacing: .02em;
}
.badge.good { color: #a7f3d0; border-color: #34d39944; background: #34d39912; }
.badge.warn { color: #fde68a; border-color: #fbbf2444; background: #fbbf2412; }
.badge.bad { color: #fecdd3; border-color: #fb718544; background: #fb718512; }
.meter { height: 6px; border-radius: 999px; background: #ffffff12; overflow: hidden; margin: 8px 0 2px; }
.meter i { display: block; height: 100%; border-radius: 999px; background: linear-gradient(90deg, var(--accent), var(--accent2)); }
.meter.low i { background: linear-gradient(90deg, var(--bad), var(--warn)); }
.meter.mid i { background: linear-gradient(90deg, var(--warn), var(--accent)); }
.fact {
  margin: 10px 0; padding: 14px 16px;
  background: linear-gradient(160deg, #ffffff0b, #ffffff03);
  border: 1px solid var(--line); border-radius: 14px;
}
.fact-line { display: flex; flex-wrap: wrap; align-items: center; gap: 8px; }
.fact-line .pred { color: #c4b5fd; font-family: ui-monospace, monospace; font-size: .9rem; }
.fact .meter { max-width: 240px; }
.fact-meta { display: flex; flex-wrap: wrap; gap: 12px; margin-top: 7px; color: var(--muted); font-size: .78rem; }
.entity {
  display: flex; flex-wrap: wrap; align-items: center; gap: 9px;
  padding: .55rem .75rem; margin: .45rem 0;
  background: #ffffff05; border: 1px solid var(--line); border-radius: 12px;
}
.entity code { color: var(--muted); font-size: .78rem; overflow-wrap: anywhere; word-break: break-all; }
.chunk {
  margin: .55rem 0; padding: .55rem .85rem;
  background: #ffffff05; border: 1px solid var(--line); border-radius: 12px;
}
.chunk summary { display: flex; flex-wrap: wrap; align-items: center; gap: 10px; cursor: pointer; }
.chunk summary::-webkit-details-marker { color: var(--accent); }
.chunk pre { margin: .7rem 0 .2rem; white-space: pre-wrap; background: #05091499; border: 1px solid var(--line); padding: .8rem; border-radius: 10px; }
.rank { color: var(--accent); font-weight: 700; font-family: ui-monospace, monospace; }
.doc { margin: 10px 0; padding: 12px 14px; background: #ffffff05; border: 1px solid var(--line); border-radius: 12px; }
.doc-head { display: flex; justify-content: space-between; gap: 1rem; flex-wrap: wrap; }
.doc-head span { color: var(--muted); font-size: .8rem; }
.doc .meter { margin-top: 9px; }
.graph { margin: 8px 0 12px; padding: 10px; background: linear-gradient(160deg, #ffffff08, #ffffff02); border: 1px solid var(--line); border-radius: var(--radius); }
.graph svg { width: 100%; height: auto; display: block; }
.ring { fill: none; stroke: #8ab4ff14; stroke-dasharray: 4 6; }
.edge { stroke: #8ea0bd5c; stroke-width: 1.4; }
.edge-label { fill: #9fb0cc; font: 11px ui-monospace, monospace; text-anchor: middle; paint-order: stroke; stroke: #070b16; stroke-width: 4px; stroke-linejoin: round; }
.node circle { filter: drop-shadow(0 0 9px #67e8f933); }
.node-label { fill: #e7eefc; font: 12px ui-sans-serif, system-ui, sans-serif; text-anchor: middle; }
.legend { display: flex; flex-wrap: wrap; gap: 12px; margin-top: 10px; color: var(--muted); font-size: .75rem; }
.legend span { display: inline-flex; align-items: center; gap: 6px; }
.legend i { width: 8px; height: 8px; border-radius: 999px; display: inline-block; }
@media (max-width: 600px) { .wrap { padding: 28px 14px 64px; } .card { min-width: 96px; } }
"#;

fn cards(items: &[(&str, String)]) -> String {
    let mut out = String::from("<div class=\"cards\">");
    for (label, value) in items {
        let _ = write!(
            out,
            "<div class=\"card\"><b>{}</b><span>{}</span></div>",
            esc(value),
            esc(label)
        );
    }
    out.push_str("</div>");
    out
}

fn table(headers: &[&str], rows: Vec<Vec<String>>) -> String {
    if rows.is_empty() {
        return "<p class=\"muted\">无。</p>".to_string();
    }
    let mut out = String::from("<div class=\"panel\"><table><thead><tr>");
    for h in headers {
        let _ = write!(out, "<th>{}</th>", esc(h));
    }
    out.push_str("</tr></thead><tbody>");
    for row in rows {
        out.push_str("<tr>");
        for cell in row {
            let _ = write!(out, "<td>{}</td>", esc(&cell));
        }
        out.push_str("</tr>");
    }
    out.push_str("</tbody></table></div>");
    out
}

fn vstr(value: &Value, key: &str) -> String {
    value
        .get(key)
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string()
}

fn display_path(path: &str) -> String {
    path.strip_prefix(r"\\?\").unwrap_or(path).to_string()
}

fn valid_range(value: &Value) -> String {
    match (value["valid_from"].as_str(), value["valid_to"].as_str()) {
        (None, None) => "未声明".to_string(),
        (Some(from), None) => format!("{from}.."),
        (None, Some(to)) => format!("..{to}"),
        (Some(from), Some(to)) => format!("{from}..{to}"),
    }
}

fn short_iri(iri: &str) -> String {
    iri.rsplit(|c| c == '/' || c == '#' || c == ':')
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or(iri)
        .to_string()
}

fn load_all_labels(store: &Oxigraph) -> Result<HashMap<String, String>> {
    let query = format!(
        "SELECT ?e ?label WHERE {{ \
           ?e a ?type . \
           FILTER(?type IN (<{}>, <{}>, <{}>)) \
           {{ ?e <{}> ?label }} UNION {{ ?e <{}> ?label }} \
         }}",
        vocab::OWL_CLASS,
        vocab::OWL_OBJECT_PROPERTY,
        vocab::OWL_DATATYPE_PROPERTY,
        vocab::RDFS_LABEL,
        vocab::SKOS_PREF_LABEL
    );
    let mut best: HashMap<String, (u8, String)> = HashMap::new();
    if let Ok(value) = store.query_json(&query) {
        if let Some(bindings) = value
            .pointer("/results/bindings")
            .and_then(|v| v.as_array())
        {
            for binding in bindings {
                let (Some(entity), Some(label)) = (
                    binding["e"]["value"].as_str(),
                    binding["label"]["value"].as_str(),
                ) else {
                    continue;
                };
                let lang = binding["label"]["xml:lang"].as_str().unwrap_or("");
                let score = if lang.starts_with("zh") {
                    3
                } else if lang.is_empty() {
                    2
                } else if lang.starts_with("en") {
                    1
                } else {
                    0
                };
                match best.get(entity) {
                    Some((current, _)) if *current >= score => {}
                    _ => {
                        best.insert(entity.to_string(), (score, label.to_string()));
                    }
                }
            }
        }
    }
    Ok(best
        .into_iter()
        .map(|(iri, (_, label))| (iri, label))
        .collect())
}

fn label_of(labels: &HashMap<String, String>, iri: &str) -> String {
    labels.get(iri).cloned().unwrap_or_else(|| short_iri(iri))
}

fn kind_label(kind: &str) -> &str {
    match kind {
        "object_property" => "对象属性",
        "data_property" => "数据属性",
        "class" => "类",
        _ => kind,
    }
}

fn reason_label(reason: &str) -> &str {
    match reason {
        "unknown_property" => "未知属性",
        "literal_for_object_property" => "对象属性用了字面量",
        "iri_for_data_property" => "数据属性用了 IRI",
        _ => reason,
    }
}

fn confidence_class(confidence: f64) -> &'static str {
    if confidence >= 0.8 {
        "high"
    } else if confidence >= 0.6 {
        "mid"
    } else {
        "low"
    }
}

fn confidence_badge_class(confidence: f64) -> &'static str {
    if confidence >= 0.8 {
        "good"
    } else if confidence >= 0.6 {
        "warn"
    } else {
        "bad"
    }
}

fn truncate(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max).collect();
    out.push_str("…");
    out
}

fn esc(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}
