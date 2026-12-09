# 内部操作手册（Agent 用）

本文件是实现细节，不展示给用户。对外只返回业务结果。

> MCP 优先：如果会话有 `onto_*` MCP tools，按 `references/mcp.md` 调用。用户要求 MCP/禁用 bash 时，没有 `onto_*` tools 就停止并报告“MCP 未加载”，不要回退 CLI 或 bash。只有用户允许 CLI 兜底时才用下文命令。

## 0. 调用与自检

### 作用域确认（首次）

先确认“项目知识库（短期，只当前目录）”还是“共享知识库（长期，跨项目）”：

1. 用户给了 `--home` 或设置了 `ONTO_HOME`：视为已指定，不再问。
2. 当前目录已有 `.onto/`：项目知识库，直接用。
3. 当前目录已有 `.onto-global`：共享知识库，用全局库（`~/.onto`）。
4. 两者都没有：
   - 任务是构建/记住：问用户一次：“这个知识库是项目知识库（短期，只当前目录），还是共享知识库（长期，跨项目）？”
     - 项目：`onto --home .onto init --oxigraph <exe>`；之后用当前目录 `.onto`。
     - 共享：确保全局库已初始化；在本目录创建空标记 `.onto-global`，之后用全局库。
   - 只是查询：用全局库，并说明“当前目录还没有项目知识库”。
5. 两个标记同时存在：项目库优先；提示用户共享标记已失效。
6. 切换作用域必须用户明确要求；不要自动迁移数据。

### 二进制与库

- 二进制：`onto` → `%USERPROFILE%\.onto\bin\onto.exe`（Unix `~/.onto/bin/onto`）。
- 项目库：当前目录 `.onto/`；首次创建后，二进制会自动命中，后续同目录命令可省略 `--home`。
- 共享库：全局 `~/.onto`；当前目录没有 `.onto` 时默认就是它。
- 显式覆盖：`--home` > `ONTO_HOME` > 作用域选择 > 二进制默认。
- 同一轮构建/提问固定一个库。
- 初始化：
  - 项目：`onto --home .onto init --oxigraph <exe>`
  - 共享：`onto --home ~/.onto init --oxigraph <exe>`
- 下文示例默认项目库；共享库把 `--home .onto` 换成 `--home ~/.onto`。
- Oxigraph：`ONTO_OXIGRAPH` → `--oxigraph` → `<home>/bin/oxigraph` → PATH。
- 输出是 JSON；失败看 stderr 的 `code`/`hint`。

### 首次检查

先按上面的作用域确认库，再：

```bash
onto --home .onto doctor
```

项目库首次之后，同目录可直接 `onto doctor`；二进制自动命中 `.onto`。共享库用 `onto --home ~/.onto doctor`（或当前目录无 `.onto` 时直接 `onto doctor`）。

- `E_NOT_INITIALIZED`：找 `oxigraph.exe`（`~/.onto/bin`、项目 `.onto/bin`、PATH、常见安装目录），按作用域执行 init；找不到才告诉用户“需要安装 Oxigraph 运行时”。
- `E_OXIGRAPH`：检查 exe 路径/版本，不要继续写。
- 正常：继续。

### 只读自检

用户说“试用/看看库/现在什么状态”时，先完成作用域确认；下面以项目库为例：

```bash
onto --home .onto doctor
onto --home .onto documents --limit 20
onto --home .onto claims --low --limit 50
onto --home .onto proposals --status pending
onto --home .onto chunks --pending --limit 20
```

汇总为业务语言：记住多少文档、多少待整理、哪些低置信事实需要确认、哪些术语待批、库是否正常。不要贴命令或 ID 列表作为主答案。

## 1. 路由

| 用户意图 | 流程 |
|---|---|
| 记住/入库 | §2 |
| 回忆/来源 | §3 |
| 审阅/确认 | §4 |
| 撤回/纠错 | §4 |
| 重抽实体/关系（文档不变） | §6 |
| 体检/备份 | §5 |

## 2. 构建

1. **转换**：PDF/Office/HTML 先转 Markdown，保留 `<!-- page: N -->`；二进制只吃 Markdown/文本/Rust/Python。
2. **摄入**：

```bash
onto --home .onto ingest <file-or-dir>
```

返回文档和块 ID；未变块不重抽。目录递归跳过 `.git/target/node_modules`。

3. **盘点与取块**：

```bash
onto --home .onto documents --limit 20
onto --home .onto documents --without-relations --limit 20
onto --home .onto chunks --pending --limit 50
onto --home .onto chunks --doc <doc-id> [--limit 50]
```

只处理 `done=false` 的块。

4. **实体消解**：

```bash
onto --home .onto find "<label>"
onto --home .onto new --class <class-iri> --label "<label>"
```

先复用已有 IRI；名字只是 label，不拼 IRI。

5. **抽取 JSONL**：按 `references/build.md`。每个块：
   - 每个实体一条 `mentions`；
   - 明确关系；
   - 必要字面量。
   写临时文件，不写用户目录。

6. **应用**：

```bash
onto --home .onto apply --file <claims.jsonl>
```

看 `applied`/`pending`/`warnings`。`pending` 是未知术语，不是失败。

7. **处理未知术语**：

```bash
onto --home .onto proposals --status pending
onto --home .onto approve <id>
onto --home .onto reject <id>
```

用业务语言问用户；一次只批一个。审批后自动回填 pending claims。

8. **推理与压缩**：

```bash
onto --home .onto reason
onto --home .onto optimize
```

写入后 `stale_inferred=true`，消费前必须推理；大库批量写入后压缩再查询。

9. **体检与闭环自检**：

```bash
onto --home .onto lint
onto --home .onto recall "<文档中的已知实体>" --budget 800
```

- `errors>0` 时按 `code` 处理；不要忽略。
- 读 `counts.relations`、`documents_with_relations`、`relation_coverage`；再用 `documents --without-relations` 找缺口。不要按目录名或文档类型特判；覆盖不足时补抽或明确说明。
- 召回必须能命中刚摄入的实体，并带 `path`；空结果先查 `chunks`/`claims`，不要直接回答“没有记录”。
- `stale_inferred=true` 时补 `reason` 再自检。

## 3. 消费

```bash
onto --home .onto recall "<query>" --budget 4000 [--limit 8] [--as-of YYYY-MM-DD]
```

- `stale_inferred=true`：先 `onto reason`，或告诉用户结果可能不完整。
- `chunks`：原文证据；引用 `path` + `page`。
- `facts`：图上关系；不要从文本猜。
- `facts[].inferred=true`：推理产物；通常没有直接 claim。
- `facts[].claims[]`：置信度、时间、chunk、path；这是来源。
- 冲突：有效期重叠的矛盾事实同时返回，不裁决。
- 时间问题：先看 `documents` 返回的 path/title 是否包含日期 token；把该 token 作为查询词，或按文档路径筛选。没有日期元数据时，明确说明时间范围无法结构化检索；不要硬编码某个库的日期格式。
- 回答必须带“本体观察”：实体/类型、关系三元组、断言/推断、来源；`facts=[]` 时明确说本体未抽到关系。
- 回答分三层：图事实、原文证据、通用推断（`[INFERENCE]`）；不要合并成“全部断言事实”。
- 大结果用 `facts_limit`/`compact`；MCP 默认已压缩。

精确查询：

```bash
onto --home .onto get <iri>
onto --home .onto sparql -q 'SELECT ... LIMIT 50'
```

`get` 的边含 `inferred`/`claims`；`sparql` 只读，必须加 `LIMIT`。

回答时：
- 先说结论，再给文件名/页码/原句。
- 必须给一个简短的“本体观察”，让用户看到本体的可观测内容：
  - 实体与类型（如 Alice: Person）；
  - 关系三元组（如 Alice --任职于--> Beta）；
  - 断言还是推断（`inferred=false/true`）；
  - 来源（路径/页码/claim 路径）。
- 若 `facts` 为空，明确说“本体未抽到关系”，不要用原文事实冒充图事实。
- 不默认展示 IRI/claim ID/confidence；用户问“为什么/从哪来”时给证据链。

## 4. 审阅与撤回

```bash
onto --home .onto claims --low --limit 50
onto --home .onto claims --doc <doc-id>
onto --home .onto claims --chunk <chunk-id>
```

低置信是 `< 0.7`。把事实、置信度、证据、路径翻译成业务语言给用户，等用户否决。

撤回：

```bash
onto --home .onto retract --claim <id> [--requeue]
onto --home .onto retract --chunk <chunk-id>
onto --home .onto reason
```

- 单条撤回；`--requeue` 让所在块重新待抽取。
- 整块撤回会连同 `mentions` 一起删，块自动重新待抽取。
- 只在用户明确否决后执行；不要直接改 SQLite/图。
- 撤回后推理过期，必须 `reason`；旧快照作废。

## 5. 维护

```bash
onto --home .onto lint
onto --home .onto optimize
onto --home .onto backup <dest-dir>
onto --home .onto export --format trig --file <out.trig>
```

- `backup` 是全量快照；目标必须不存在。
- `export` 只导 RDF 图，不含 claim 元数据。
- 大库查询变慢先 `optimize`。

## 6. ABox 重抽

用户说“重抽本体/重抽实体和关系/重建知识库关系”，且明确文档不变时：

1. **不动 TBox，不 ingest**：保留文档、chunk、mentions、旧 claim 和来源。
2. **定范围**：
   - 全量：`chunks --all --limit 50` 分批。
   - 缺口：`documents --without-relations --limit 50`，再 `chunks --doc <id>`。
   - 不按 `pages/journals` 或日期格式特判。
3. **抽取契约**：
   - 实体：label + class（Topic/Concept/Project/Organization/Person/Event/CodeSymbol）。
   - 关系：s/p/o label、predicate、confidence、evidence；facts 优先，不再只做 mentions。
   - 只写显式或直接蕴含关系；无关系的 chunk 明确返回空。
4. **校验后再写**：chunk id 对齐、谓词合法、evidence 是原文子串、重复项跳过；未知实体类别不要硬猜，先报告。
5. **分批 apply**：extractor 标记 `abox-reextract`；旧 claim 不删，先做差量报告。
6. **收尾**：`reason` → `lint` → `documents --without-relations` → 一组基于文档主题的召回自检；报告 relations、documents_with_relations、relation_coverage、实体类别分布和未解决项。
7. 全量重抽可能很慢；按批 checkpoint，不要清空 `.onto`。

## 7. 语义补充

构建/ABox 重抽后必须跑一次语义审查，流程见 `references/semantics.md`。

1. 生成队列：MCP `onto_semantics {limit:20}` 或 `onto semantics --limit 20`。
2. 只挑最多 5 个高影响项：同名身份、类型、关系谓词、冲突、敏感/范围。
3. 用业务语言给建议、依据、影响、选项；不展示 IRI/JSON/命令。
4. 用户确认后执行：`tbox`（sameAs/新类/新谓词）、`apply`（类型/标签）、`retract`（冲突/敏感）、`approve`（提案）。
5. 再跑 `reason`、`lint`、`semantics`，报告 duplicates/coverage 变化和未决项。
6. 不自动合并、不自动新增 TBox、不自动删除；一次只执行明确批准的决定。

## 8. 可视化

```bash
onto --home .onto viz build [--doc <id>] [--out build.html]
onto --home .onto viz consume "<query>" [--budget 4000] [--out recall.html]
```

只读 HTML，给人看。Agent 审阅用 `documents`/`claims`/`proposals`/`chunks`/`recall` 的 JSON，不解析 HTML。

## 9. 错误翻译

| code | 对用户说 | 下一步 |
|---|---|---|
| `E_NOT_INITIALIZED` | 记忆库还没初始化 | 自动 `init`；缺运行时才请用户安装 |
| `E_OXIGRAPH` | 图存储不可用 | 检查路径/版本，不继续写 |
| `E_TIMEOUT` | 查询太大/太慢 | 缩小范围或提高超时 |
| `E_CHUNK_NOT_FOUND` | 文档块已变化 | 重新盘点后重抽 |
| `E_UNKNOWN_CLASS` | 这个术语还没批准 | 走待批提案 |
| `E_INVALID_IRI` | 实体标识无效 | 重新创建/查询实体 |
| `E_TBOX_PREDICATE` | 词表写入类型不对 | 事实走 apply，词表走 tbox |
| `E_UNSUPPORTED_FORMAT` | 文件格式暂不支持 | 先转 Markdown |
| `E_NOT_FOUND` | 没找到这条记录 | 重新检索 |

## 10. 不得做

- 不要求用户提供命令、参数、IRI、chunk/claim ID。
- 不把 CLI/JSON 错误原样丢给用户。
- 不自动批准术语、不自动撤回、不自动合并实体。
- 不写 SPARQL Update；所有写入走 MCP `onto_ingest`/`onto_apply`/`onto_tbox`/`onto_retract`，无 MCP 时才用 CLI。
- 不在有 MCP 时写 Python 脚本处理 JSON、抽取、召回或写入。
- 不把 HTML 快照喂回 Agent。
- 不删除用户原始文件。
