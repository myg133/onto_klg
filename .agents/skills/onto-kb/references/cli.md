# onto CLI 参考

## 调用约定

```bash
onto [--home <dir>] [--oxigraph <exe>] <command> [options]
```

- 二进制：优先 `onto`；否则 `%USERPROFILE%\.onto\bin\onto.exe`（Unix `~/.onto/bin/onto`）。
- 库：`--home` > `ONTO_HOME` > 当前目录已有 `.onto`（二进制自动）> `~/.onto`。
- Skill 首次会确认作用域：项目/短期用 `./.onto`；共享/长期用 `~/.onto`。全局参数必须放在子命令前。
- Oxigraph：`ONTO_OXIGRAPH` > `--oxigraph` > `<home>/bin/oxigraph` > PATH。
- stdout：单个 JSON；`ok` 为 `true` 或 `false`。
- 失败：非零退出，stderr 为 `{ok:false,code,error,hint?}`。
- 只读命令：`doctor`、`config`、`documents`、`chunks`、`claims`、`proposals`、`find`、`recall`、`get`、`sparql`、`lint`、`export`（无 `--file` 时）。
- 写命令：`init`、`ingest`、`apply`、`new`、`tbox`、`approve`、`reject`、`retract`、`reason`、`optimize`、`backup`、`viz`（只写 HTML）、`export --file`。

## MCP

`onto mcp` 在同一二进制上启动 stdio MCP server；工具见 `references/mcp.md`。不要新建 `onto-mcp` 二进制。

## 只读检查

### doctor

```bash
onto doctor
```

返回 `home/store/db/config/oxigraph/version/triples/tables/ok`。先运行它判断未初始化、exe 缺失、表异常。

### config

```bash
onto config
```

返回解析后的配置：`base_iri`、`oxigraph`、超时、默认 recall 预算、文件是否存在。

### documents

```bash
onto documents [--limit 100] [--without-relations]
```

返回：

```json
{"ok":true,"documents":[{
  "id":"urn:onto:doc:...","path":"D:/docs/a.md","title":"a",
  "chunks":12,"pending_chunks":3,"claims":8,"relations":2
}]}
```

`--without-relations` 只列出没有非 `mentions` claim 的文档，用于通用补抽；不依赖目录名或文件类型。之后用 `chunks --doc <id>` 取块。

### chunks

```bash
onto chunks --pending --limit 50
onto chunks --all --limit 50
onto chunks --doc urn:onto:doc:... [--limit 50]
```

返回 `chunks[]`：`id/document_id/path/ord/page/language/start_line/end_line/content/done`。

- 默认必须给 `--doc` 或 `--pending`，否则 `E_INVALID`。
- 只抽取 `done=false` 的块；`--pending` 就是过滤它。

### claims

```bash
onto claims [--doc <doc-id>] [--chunk <chunk-id>] [--low] [--limit 50]
```

返回 `claims[]`：

```json
{"id":20,"s":"urn:onto:e:...","p":"urn:onto:hasTopic","o":"urn:onto:e:...",
 "o_kind":"iri","o_datatype":"","o_lang":"","confidence":0.55,
 "observed_at":"...","valid_from":null,"valid_to":null,
 "chunk_id":"urn:onto:chunk:...","document_id":"urn:onto:doc:...",
 "path":"D:/docs/a.md","evidence":"原文证据"}
```

- `--low`：`confidence < 0.7`，审阅/撤回入口。
- `--doc`/`--chunk`：按来源过滤。
- `--limit` 默认 50，按 `id` 倒序。
- Agent 审阅用这个命令，不读 `build.html`。

### proposals

```bash
onto proposals [--status pending|approved|rejected]
```

返回 `proposals[]`：`id/kind/iri/label/parent/domain/range/definition/status/created_at/decided_at`。

### find

```bash
onto find "<text>" [--limit 20]
```

返回 `results[]`：`iri/kind/label`，`kind` 为 `entity|class|property`。实体消解先查它。

### recall

```bash
onto recall "<query>" [--budget 4000] [--limit 8] [--as-of YYYY-MM-DD] [--facts-limit 40] [--compact]
```

返回：

```json
{"ok":true,"query":"...","stale_inferred":false,
 "chunks":[...],
 "entities":[{"iri":"...","label":"...","types":["..."]}],
 "facts":[{"s":"...","p":"...","o":"...","s_label":"...","o_label":"...",
           "confidence":0.9,"observed_at":"...","valid_from":null,"valid_to":null,
           "sources":1,"inferred":false,
           "claims":[{"confidence":0.9,"observed_at":"...","valid_from":null,"valid_to":null,
                      "chunk_id":"...","document_id":"...","path":"..."}]}],
 "budget":{"tokens_limit":4000,"tokens_estimate":850}}
```

- `stale_inferred=true`：推理结果过期；消费前 `reason`，或明确说明不完整。
- `inferred=true`：推理产物；通常 `claims=[]`、`sources=0`。
- `claims[].chunk_id/path` 是证据回查入口。
- `--facts-limit` 限制 facts 数量；`--compact` 省略 per-fact claim 明细，只保留关系、来源数、路径。

### get

```bash
onto get urn:onto:e:...
```

返回 `iri/label/out[]/in[]`。每条边：

```json
{"p":"urn:onto:worksFor","o":"urn:onto:e:...","inferred":false,
 "sources":1,"claims":[{"chunk_id":"...","path":"..."}]}
```

入边用 `s/p` 代替 `p/o`。出边包含 `rdf:type` 和 label。

### sparql

```bash
onto sparql -q 'SELECT ?s ?p ?o WHERE { ?s ?p ?o } LIMIT 10'
onto sparql --file query.rq
```

- 只读 `query` 通道；SPARQL Update 会失败（`E_OXIGRAPH`）。
- 返回标准 SPARQL JSON。
- 默认图含断言和推理结果；加 `LIMIT`，不要全图扫描。

### lint

```bash
onto lint
```

返回 `ok/healthy/errors/warnings/stale/disjoint/functional/domain_range/orphan_claims` 等。`healthy=false` 时先看 `errors`。

### semantics

```bash
onto semantics [--limit 20]
```

返回语义审查队列：`duplicate_labels`、`zero_relation_documents`、`low_confidence_claims`、`pending_proposals`、`coverage`、`issues`。用于固定语义补充闭环，不写库。

## 写入与维护

### init

```bash
onto init [--oxigraph <path-to-oxigraph.exe>]
```

创建 home/config/SQLite，种入核心 TBox，验证 Oxigraph。已有库上重复运行会补种标签，不清数据。

### ingest

```bash
onto ingest <file-or-dir>
```

支持 Markdown/文本/Rust/Python。返回：

```json
{"ok":true,"documents":[{"id":"urn:onto:doc:...","path":"...","chunks":[
  {"id":"urn:onto:chunk:...","ord":0,"page":1,"language":"markdown","changed":true}
]}],"changed_chunks":1,"kept_chunks":3,"removed_chunks":0}
```

未变块不重抽；变化/删除块的 claim 在事务内撤回。

### new

```bash
onto new --class urn:onto:Person --label "Alice"
```

返回 `{"ok":true,"iri":"urn:onto:e:..."}`。IRI 不透明，不要用名字拼。

### apply

```bash
onto apply --file claims.jsonl
# 或 stdin
cat claims.jsonl | onto apply
```

每行一个 op：

```jsonl
{"op":"entity","iri":"urn:onto:e:...","label":"Alice","class":["urn:onto:Person"]}
{"op":"claim","s":"urn:onto:e:...","p":"urn:onto:worksFor","o":"urn:onto:e:...","o_kind":"iri","chunk":"urn:onto:chunk:...","confidence":0.9,"evidence":"Alice works at Beta"}
{"op":"claim","s":"urn:onto:chunk:...","p":"urn:onto:mentions","o":"urn:onto:e:...","o_kind":"iri","chunk":"urn:onto:chunk:..."}
{"op":"chunk.done","chunk":"urn:onto:chunk:..."}
```

返回 `applied/pending/warnings/batch`。`pending>0` 是未知术语进了待批队列，不是失败。

### tbox

```bash
onto tbox --file tbox.jsonl
```

只接受受信 TBox 谓词：`rdfs:subClassOf`、`subPropertyOf`、`domain`、`range`、`label`、`skos:prefLabel/altLabel`、`owl:equivalentClass/Property`、`inverseOf`、`sameAs`、`disjointWith`、`rdf:type`。

### approve / reject

```bash
onto proposals --status pending
onto approve <id>     # 回填该术语的 pending claims
onto reject <id>
```

### retract

```bash
onto retract --claim <id> [--requeue]
onto retract --chunk <chunk-id>
```

- `--claim`：删该 claim；三元组无其他 claim 引用时从图删除。
- `--requeue`：把 claim 所在块 `done=0`。
- `--chunk`：删该块全部 claim（含 `mentions`），块自动 `done=0`。
- 两者互斥；输出 `triple_removed` 或 `triples_removed`、`chunk_requeued`。
- 撤回后 `reason`；推理标记会变成 stale。

### reason

```bash
onto reason
```

全量重建 OWL 2 RL 子集推理；输出 `reasoned/inferred/asserted` 等。大库可能分钟级。

### optimize

```bash
onto optimize
```

压缩 Oxigraph store；批量写入/推理后执行，避免查询重放 WAL。

### backup

```bash
onto backup <dest-dir>
```

`optimize` + Oxigraph backup + SQLite `VACUUM INTO`；目标必须不存在。

### export

```bash
onto export --format trig --file out.trig
onto export --format nt
onto export --format nq
```

`--file` 写文件；否则 stdout。仅导出 RDF 图，不含 claim 元数据。

### viz

```bash
onto viz build [--doc <id>] [--limit 200] [--out build.html]
onto viz consume "<query>" [--budget 4000] [--limit 8] [--as-of YYYY-MM-DD] [--out recall.html]
```

只读 HTML 快照，写 `--out`（默认当前目录）。stdout 返回 `ok/file/bytes/summary`。

- Agent 不读 HTML；审阅用 `claims --low`、`proposals`、`chunks`、`recall` 的 JSON。
- HTML 只把路径交给用户打开。

## 错误码

| code | 含义 | 处理 |
|---|---|---|
| `E_NOT_INITIALIZED` | 未初始化 | `onto init --oxigraph <exe>` |
| `E_OXIGRAPH` | exe 缺失/版本/查询失败 | 检查 exe、`doctor` |
| `E_TIMEOUT` | 查询/更新超时 | 缩小操作或调大配置 |
| `E_CHUNK_NOT_FOUND` | chunk ID 过期 | `onto chunks --doc <doc>` 重新取 |
| `E_UNKNOWN_CLASS` | 类未定义 | 走 proposal 审批 |
| `E_INVALID_IRI` | IRI 不合法 | `onto new` 或完整 IRI |
| `E_TBOX_PREDICATE` | 非 TBox 谓词 | 事实走 `apply` |
| `E_UNSUPPORTED_FORMAT` | 非 Markdown/文本/代码 | 先转 Markdown |
| `E_INVALID` | 参数组合/空输入 | 看 `hint`，修正参数 |
| `E_NOT_FOUND` | 对象不存在 | 重新查询 id/IRI |
