# MCP 工具（优先）

如果会话暴露了 `onto_*` MCP tools，优先用它们；CLI 只是没有 MCP 时的兜底。工具名可能带 server 前缀，认 `onto_*` 后缀即可。

返回值：
- `content[0].text` 是 JSON 字符串；
- `structuredContent` 是同一份结构化结果；
- 失败时 `isError: true`，内容仍是 `{ok:false,code,error,hint?}`。

## 只读

| tool | 参数 | 作用 |
|---|---|---|
| `onto_doctor` | 无 | 库状态、表计数、三元组数、stale |
| `onto_config` | 无 | 解析后的配置 |
| `onto_documents` | `limit?`, `without_relations?` | 文档、块、claim/关系数；筛零关系文档 |
| `onto_chunks` | `doc?`, `pending?`, `all?`, `limit?` | 列块；`all` 用于 ABox 重抽 |
| `onto_claims` | `doc?`, `chunk?`, `low?`, `limit?` | claim 与溯源 |
| `onto_proposals` | `status?` | 待批/已决提案 |
| `onto_find` | `text`, `limit?` | 实体/类/属性检索 |
| `onto_recall` | `query`, `budget?`, `limit?`, `as_of?`, `facts_limit?`, `compact?` | 混合召回 + 本体观察；默认 facts 40、compact=true |
| `onto_get` | `iri` | 实体出入边 |
| `onto_sparql` | `query` | 只读 SPARQL |
| `onto_lint` | 无 | 质量与关系覆盖 |
| `onto_semantics` | `limit?` | 语义审查队列：重复、零关系、低置信、提案、覆盖 |

## 写入

| tool | 参数 | 作用 |
|---|---|---|
| `onto_init` | `oxigraph?` | 初始化库 |
| `onto_ingest` | `path` | 摄入文件/目录（不需要 bash） |
| `onto_new` | `class`, `label?` | 新建不透明实体 |
| `onto_apply` | `jsonl` 或 `file` | 应用实体/claim；优先直接传 `jsonl`，不要落临时脚本 |
| `onto_tbox` | `jsonl` 或 `file` | 受信 TBox |
| `onto_approve` / `onto_reject` | `id` | 处理提案 |
| `onto_retract` | `claim?` / `chunk?`, `requeue?` | 撤回 |
| `onto_reason` | 无 | 重建推理 |
| `onto_optimize` | 无 | 压缩 store |
| `onto_backup` | `dest` | 备份 |
| `onto_export` | `format?`, `file?` | 导出 RDF |
| `onto_viz_build` | `doc?`, `out?`, `limit?` | 写 build 快照 |
| `onto_viz_consume` | `query`, `budget?`, `limit?`, `as_of?`, `out?` | 写 recall 快照 |

## 不要用 MCP 做的事

- 不要把 MCP 结果再交给 bash/python 二次处理；直接用 `structuredContent`。
- 大结果用 `facts_limit` 和 `compact`，不要拉全量 facts。
- 不要用 `onto_apply` 传未经校验的抽取结果；先按 `references/build.md` 的契约校验。
- 不要在用户没确认时调用 `onto_tbox`/`onto_approve`/`onto_retract`。
