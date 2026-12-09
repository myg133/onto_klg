# 构建：抽取协议

## 1. 摄入与块

```bash
onto ingest ./docs            # 目录递归，跳过 .git/target/node_modules
onto ingest ./notes/a.md      # 单文件
```

返回：

```json
{
  "documents": [{
    "id": "urn:onto:doc:...",
    "path": "D:/.../a.md",
    "chunks": [{"id":"urn:onto:chunk:...","ord":0,"page":1,"language":"markdown","changed":true}]
  }],
  "changed_chunks": 1,
  "kept_chunks": 3,
  "removed_chunks": 0
}
```

- 块 ID 由文档 ID + 内容哈希生成；内容不变则 ID 不变，已有 claim 保留。
- 变化块会换新 ID；旧块的 claim 在摄入事务中撤回。
- 只处理 `changed=true` 或 `chunks --pending` 返回的块。

```bash
onto chunks --pending --limit 50
onto chunks --doc urn:onto:doc:...
```

## 2. 实体

先查，再建：

```bash
onto find "Alice"
onto new --class urn:onto:Person --label "Alice"
```

- 返回 `{"ok":true,"iri":"urn:onto:e:01..."}`。
- 不要用 `urn:onto:Person/Alice` 这种可读 IRI；名字会变，身份不能变。
- 复用时直接用已有 IRI；不要因为标签大小写不同就新建。

## 3. 抽取 JSONL

每个块至少包含：

- 块里出现的每个实体一条 `mentions`；
- 明确的实体关系；
- 必要的字面量（若属性是 data property）。

示例：

```jsonl
{"op":"entity","iri":"urn:onto:e:01H...","label":"Alice","class":["urn:onto:Person"]}
{"op":"entity","iri":"urn:onto:e:01J...","label":"Beta","class":["urn:onto:Organization"]}
{"op":"claim","s":"urn:onto:e:01H...","p":"urn:onto:worksFor","o":"urn:onto:e:01J...","o_kind":"iri","chunk":"urn:onto:chunk:9f...","confidence":0.9,"evidence":"Alice works at Beta","valid_from":"2024-01-01"}
{"op":"claim","s":"urn:onto:chunk:9f...","p":"urn:onto:mentions","o":"urn:onto:e:01H...","o_kind":"iri","chunk":"urn:onto:chunk:9f...","confidence":0.95}
{"op":"claim","s":"urn:onto:chunk:9f...","p":"urn:onto:mentions","o":"urn:onto:e:01J...","o_kind":"iri","chunk":"urn:onto:chunk:9f...","confidence":0.95}
```

应用：

```bash
onto apply --file /tmp/claims.jsonl
```

返回 `applied`、`pending`、`warnings`。`pending` 不是失败，是待审批。

## 4. 置信度

- 0.9–1.0：原文明确陈述。
- 0.7–0.9：需要少量推断/指代消解。
- 0.5–0.7：弱证据或跨段推断。
- 低于 0.5：不要写成 claim；写进待办或建议。

置信度只用于召回排序，不用于裁决真假。

## 5. 提案

未知类/属性会进入 `proposal`，相关事实进入 `pending_claim`，证据不丢。

```bash
onto proposals --status pending
onto approve 3
onto reject 4
```

- 审批属性后会回填对应 pending claims，并标记块已处理。
- 审批类只加 TBox；实体类型需要在之后用 `apply` 或 `entity` 补写。
- 一次只批准一个概念；不要批量批准没看过的术语。

## 6. TBox 公理

受信写入，只在用户确认后使用：

```bash
onto tbox --file tbox.jsonl
```

```jsonl
{"s":"onto:Employee","p":"rdfs:subClassOf","o":"onto:Person","o_kind":"iri"}
{"s":"onto:Employee","p":"rdf:type","o":"owl:Class","o_kind":"iri"}
{"s":"onto:employedBy","p":"rdf:type","o":"owl:ObjectProperty","o_kind":"iri"}
{"s":"onto:employedBy","p":"owl:inverseOf","o":"onto:worksFor","o_kind":"iri"}
{"s":"onto:partOf","p":"rdf:type","o":"owl:TransitiveProperty","o_kind":"iri"}
```

支持：`rdfs:subClassOf`、`subPropertyOf`、`domain`、`range`、`owl:equivalentClass`、`equivalentProperty`、`inverseOf`、`sameAs`、`disjointWith`、`rdf:type`、`rdfs:label`、`skos:prefLabel/altLabel`。

不支持写入：复杂类表达式、限定基数、`complementOf`、属性链。不要伪造。

## 7. 低置信与撤回

`onto claims --low --limit 50` 返回低置信 claim 的 `编号`、置信度、路径和证据；`onto viz build` 只是给人看的同内容快照。

用户否决某个事实时：

```bash
onto retract --claim 42              # 只撤这一条 claim
onto retract --claim 42 --requeue    # 撤这条，并把所在块重新打开
onto retract --chunk urn:onto:chunk:...  # 撤整块全部 claim
```

- `--claim` 撤回单条 claim；只有该三元组已无任何 claim 引用时才从图里删。
- `--requeue` 把该块 `done=0`，进入下一次 `chunks --pending`；不加时若块里已无 claim，也会自动打开。
- `--chunk` 撤回该块所有 claim（含 `mentions`），块自动 `done=0`。
- 两者互斥；输出 `triple_removed` / `triples_removed`、`chunk_requeued`。
- 撤回后推理结果过期：必须 `onto reason`，再重建 build/consume 快照。
- 不要直接 DELETE SQLite 行或 SPARQL Update；`retract` 会同步 outbox 和图。

## 8. 重摄入

- 改一个块只重抽该块；未变块保留 claim。
- 删除的块会被撤回；零引用的三元组从图里删除。
- 不要手动删 claim；通过重新摄入让溯源驱动撤回。
- 需要“这个块不再有事实”时：`{"op":"chunk.done","chunk":"..."}`。

## 9. 常见错误

- 用过期 chunk ID：重新 `chunks --doc`。
- 属性是 object 但 `o_kind=literal`：进 pending，不会写图。
- 类和属性没定义：进 proposal；审批前查不到新事实。
- 忘记写 `mentions`：recall 只能做文本匹配，实体卡和事实会缺。
