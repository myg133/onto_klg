# 消费：召回与查询

## recall

```bash
onto recall "Alice 在哪个公司" --budget 4000 --limit 8 --facts-limit 40
onto recall "项目阿尔法" --budget 2000 --as-of 2024-06-01 --compact
```

返回：

```json
{
  "ok": true,
  "query": "...",
  "stale_inferred": false,
  "chunks": [{"id":"urn:onto:chunk:...","path":"...","page":1,"content":"...","score":-1.2}],
  "entities": [{"iri":"urn:onto:e:...","label":"Alice","types":["urn:onto:Person"]}],
  "facts": [{
    "s":"urn:onto:e:...","p":"urn:onto:worksFor","o":"urn:onto:e:...",
    "s_label":"Alice","p_label":"任职于","o_label":"Beta",
    "confidence":0.9,"observed_at":"2026-...","valid_from":"2024-01-01","valid_to":null,
    "sources":1,
    "inferred":false,
    "claims":[{"confidence":0.9,"observed_at":"...","valid_from":"2024-01-01","valid_to":null,
               "chunk_id":"urn:onto:chunk:...","document_id":"urn:onto:doc:...","path":"D:/.../a.md"}]
  }],
  "ontology": {"entities":2,"facts":1,"facts_total":1,"inferred_facts":0},
  "budget": {"tokens_limit":4000,"tokens_estimate":850}
}
```

使用规则：

- `stale_inferred=true`：先 `onto reason`，或在回答里说明结果可能不完整。
- `chunks` 是证据；引用时给 `path` 和 `page`。
- `facts` 是图上的事实；`p_label`/`s_label`/`o_label` 是可读的本体标签；`claims` 是来源明细，冲突时全部列出，不替用户裁决。
- `ontology` 是本次召回的本体摘要：实体数、返回事实数、总事实数、推断事实数。回答时应把实体类型和关系作为可观测内容展示，而不是只给自然语言结论。
- `--facts-limit` 控制 facts 数量；`--compact` 省略每条 fact 的 claim 明细，只保留 `s/p/p_label/o/o_label/inferred/sources/path`。MCP `onto_recall` 默认 `facts_limit=40`、`compact=true`。
- 回答必须分三层：**图事实**（facts/inferred）、**原文证据**（chunks/claims evidence）、**通用推断**（标 `[INFERENCE]`，不属于 KB）。不要把三者统称为“断言事实”。
- `inferred=true`：该三元组来自 `onto reason`，断言图中没有；通常 `claims=[]`、`sources=0`。不要把它当成原文直接陈述。
- `claims[].chunk_id`/`path` 可回到证据块；`document_id` 用于定位整篇文档。
- `--as-of` 只保留有效期覆盖该时间的事实；有效期缺失视为不限制。
- `--budget` 控制 chunk 总量；facts 仍会返回（最多 200 条）。
- 查询明显变慢时先运行 `onto optimize`；大库批量写入后 WAL 重放会让每次查询慢到秒级。

## get

```bash
onto get urn:onto:e:01...
```

返回实体 label、出边 `out`、入边 `in`。每条边含 `p`/`o`（或 `s`/`p`）、`p_label`、`o_label`/`s_label`、`inferred`、`sources`、`claims`；出边还包含 `rdf:type` 和 label。

- 断言边 `inferred=false`，`claims` 给出 chunk 与路径。
- 推断边 `inferred=true`；没有直接 claim 时 `claims=[]`，沿规则回查断言。

## find

```bash
onto find "Alice" --limit 20
```

返回 `entity`/`class`/`property` 的 IRI 和 label。用它做实体消解，不要凭记忆拼 IRI。

## sparql

```bash
onto sparql -q 'SELECT ?p ?o WHERE { <urn:onto:e:...> ?p ?o } LIMIT 50'
onto sparql -q 'SELECT ?x WHERE { ?x a <urn:onto:Person> } LIMIT 50'
onto sparql -q 'ASK { <urn:onto:e:...> <urn:onto:worksFor> <urn:onto:e:...> }'
```

- 只读：`query` 通道，Update 会被拒绝。
- 没有查询超时中断以外的保护；加 `LIMIT`，不要全图扫描。
- 默认图已经包含断言和推理结果；不需要 `FROM`。
- 前缀需写完整 IRI 或自己加 `PREFIX`；结果直接是 SPARQL JSON。

常用模板：

```sparql
# 某实体的所有关系
SELECT ?p ?o WHERE { <IRI> ?p ?o } LIMIT 100

# 某类的实例
SELECT ?x ?label WHERE {
  ?x a <urn:onto:Person> .
  OPTIONAL { ?x <http://www.w3.org/2000/01/rdf-schema#label> ?label }
} LIMIT 50

# 两实体间路径（属性路径）
SELECT ?mid WHERE { <A> (<urn:onto:partOf>|<^urn:onto:partOf>)+ <B> } LIMIT 10
```

## 引用与冲突

- 回答时引用 `path` + `page` 或 `chunk.id`。
- 同一事实多条来源时 `sources>1`；`claims` 列出置信度、时间、块和路径。
- 有效期重叠的矛盾事实同时返回；不要自动选一个。
- 推断事实 `inferred=true` 且通常没有 claim 明细（`sources=0`）；如需来源，沿推断规则回查断言。
- 需要系统性检查时运行 `onto lint`：disjoint、functional、domain/range、stale、孤儿 claim。

## 不要把

- 把 `chunks` 里的文本当成已验证事实。
- 用 `sparql` 写数据。
- 在 `stale_inferred=true` 时声称推理完整。
- 把召回结果当成全库；它只返回命中的块和一跳关系。
