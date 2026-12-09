# onto_klg

本地、单用户、本体支撑的 Agent 记忆库。文档/代码被切成块，Agent 抽取出实体和事实；每条事实保留来源、置信度和有效期；推理按 OWL 2 RL 子集物化；消费走混合召回。

## 架构

```text
onto (Rust CLI)
  ├─ SQLite: documents / chunks / FTS5 / claims / pending / proposals / outbox
  └─ oxigraph.exe (0.5.13, 子进程): RDF 图 + SPARQL + 推理结果
```

- 每次操作调用一次 `oxigraph.exe`，无守护进程、无端口、无 RocksDB 本地编译。
- 写入先落 SQLite outbox，再刷到图；失败可重放。
- 推理结果同时写入默认图和 `urn:onto:inferred` 日志图；重建前按日志精确撤回。

## 快速开始

1. 安装 Oxigraph 0.5.13 Windows exe：

```text
mkdir %USERPROFILE%\.onto\bin
copy oxigraph.exe %USERPROFILE%\.onto\bin\oxigraph.exe
```

版本固定为 `oxigraph 0.5.13`。当前使用的二进制 SHA256：

```text
ca5c37e7e3c320becb2b25292c51975d6c07d4f04ea18e47bd4f316e6972684c
```

2. 构建并初始化：

```bash
cargo build --release
target/release/onto.exe init
target/release/onto.exe doctor
```

当前目录存在 `.onto/` 时自动使用它；否则默认 `%USERPROFILE%\.onto`。可用 `--home` 或 `ONTO_HOME` 覆盖。可用 `--oxigraph` 或 `ONTO_OXIGRAPH` 指定 exe。

把 `%USERPROFILE%\.onto\bin` 加入 PATH 后可直接用 `onto`；否则用 `~/.onto/bin/onto.exe`。

3. 摄入与抽取：

```bash
onto ingest ./docs
onto chunks --pending --limit 50
onto find "Alice"
onto new --class urn:onto:Person --label "Alice"
onto apply --file claims.jsonl
onto reason
onto recall "Alice" --budget 4000
onto viz build --out build.html      # 低置信表带 claim 编号
onto retract --claim 42              # 用户否决后
onto reason
```

## 命令

| 命令 | 作用 |
|---|---|
| `init` | 创建 home/config/SQLite，种入核心 TBox，验证 Oxigraph |
| `doctor` | 检查 exe、store、SQLite 表计数 |
| `config` | 打印解析后的配置 |
| `ingest <path>` | 递归摄入 Markdown/文本/Rust/Python，按内容哈希增量 |
| `chunks --pending` / `--all` / `--doc` | 取待抽取块、全部块或某文档的块 |
| `documents --limit` / `--without-relations` | 列出文档、块数、待抽取块数、claim/关系数；筛零关系文档 |
| `claims --low` / `--doc` / `--chunk` | 列出 claim 及编号、置信度、证据、路径 |
| `apply --file` | 批量应用 JSONL 实体/claim，事务 + outbox |
| `new --class --label` | 生成不透明实体 IRI |
| `find <text>` | 按 label/IRI 搜实体、类、属性 |
| `proposals` / `approve` / `reject` | 管理未知术语提案 |
| `tbox --file` | 受信写入 TBox 公理（子类、等价、逆、传递等） |
| `retract --claim <id>` / `--chunk <id>` | 撤回单条 claim 或整块 claim；块可回到待抽取 |
| `lint` | 体检：disjoint、functional、domain/range、stale、孤儿 claim |
| `semantics --limit` | 语义审查队列：重复实体、零关系文档、低置信 claim、提案、覆盖率 |
| `viz build` / `viz consume` | 只读 HTML 快照：curation / recall trace |
| `export --format trig\|nt\|nq` | 导出 RDF，供审阅/迁移 |
| `optimize` | 压缩 store；批量写入/推理后避免查询重放 WAL |
| `reason` | 全量重建 OWL 2 RL 推理结果 |
| `recall <query>` | FTS5 + 实体链接 + 1 跳图扩展，预算截断 |
| `get <iri>` | 实体出入边 |
| `sparql` | 只读 SPARQL（SELECT/ASK） |
| `backup <dir>` | `optimize` + Oxigraph backup + SQLite `VACUUM INTO` |

## 本体与图

- 核心类：`Source, Document, Chunk, Person, Organization, Project, Concept, Event, CodeSymbol, Topic`。
- 核心属性：`mentions, about, partOf, derivedFrom, worksFor, memberOf, locatedIn, authoredBy, hasTopic`。
- IRI：`urn:onto:` 基址；实体 ULID；文档/块内容哈希。
- 事实是普通三元组；来源/置信度/有效期在 SQLite `claim` 表。
- 推理规则：子类/子属性传递、`equivalentClass/Property`、`inverseOf`、`sameAs`、`Symmetric`、`Transitive`、`domain/range`。
- 不做 DL 完备、自动合并、向量索引、增量推理。

## 可视化

只读、静态、给人看；Agent 仍然只用 JSON。

```bash
onto viz build [--doc urn:onto:doc:...] [--out build.html]
onto viz consume "Alice" [--budget 4000] [--as-of 2024-06-01] [--out consume.html]
```

- `build`：块覆盖、pending claims、待批提案、低置信 claim（带 claim 编号）、重复 label。看的是“还没进记忆的东西”。
- `consume`：一次 recall 的命中块、实体、事实（含 `inferred` 标记和 claim 溯源）、来源/置信度/有效期。看的是“已经进记忆的东西为什么被召回”。
- 显示名来自本体的 `rdfs:label` / `skos:prefLabel`，优先 `@zh`；没有则回退 IRI 本地名。领域类/属性用 `onto tbox` 写中文 label。
- UI 不写库；所有写入仍走 `apply`/`approve`/`tbox`。
- 快照不喂给 Agent；节点/行有上限，不画全图。

## MCP 与插件

`onto` 同时是 CLI 和 stdio MCP server，不是两个二进制：

```bash
onto mcp
```

MCP 工具使用参数传递能力（`onto_recall`、`onto_apply`、`onto_ingest` 等），不依赖 bash。portable plugin 在 `plugin/onto-kb/`：

```text
plugin/onto-kb/
  plugin.json
  mcp.json
  skills/onto-kb/SKILL.md
```

portable plugin 的 `mcp.json` 使用 `${PLUGIN_ROOT}/bin/onto-mcp.cmd` 启动同一个 `onto mcp`，没有第二个二进制。安装/链接方式见 `plugin/onto-kb/README.md`。

## 验证

E2E 使用真实 Oxigraph，不需要 mock：

```bash
# bash
ONTO_TEST_OXIGRAPH=/path/to/oxigraph.exe cargo test

# PowerShell
$env:ONTO_TEST_OXIGRAPH="D:\path\to\oxigraph.exe"; cargo test
```

覆盖：init、TBox、摄入增量、代码/中文分块、claim 与溯源、精确撤回、提案审批、推理、recall、as-of、get、find、lint、export、backup、optimize。

## 规模实测（本机）

全链路：20k chunks、10k 实体、1,000,010 claims。

| 阶段 | 耗时 / 结果 |
|---|---|
| init | 0.34s |
| ingest（20k chunks） | 1.59s |
| apply（10k entities） | 0.61s |
| apply（1,000,010 claims） | 39.87s |
| optimize（reason 前） | 31.05s；store 1.1G → 119M |
| reason | 112.53s；asserted 1,020,067，inferred 20,000 |
| optimize（reason 后） | 0.41s |
| recall | 0.31s；8 chunks / 94 entities |
| get | 0.16s；12 out / 100 in |
| lint | 13.06s；healthy |
| export（TriG） | 3.00s；30MB |
| backup | 2.54s；856MB |
| 磁盘 | store 119M，SQLite 1.1G，总计 2.2G |

关键结论：

- **bulk apply 后必须先 `optimize` 再 `reason`**。未 compact 的 store 是 1.1G，直接 reason 会退化到小时级；compact 后 119M，reason 112s。
- 未 optimize 的 store 每次查询会重放 WAL：1M 时点查约 10.6s；optimize 后 65ms（冷启动 310ms）。
- 1M 规模下 SQLite 是最大占用（1.1G）；10M 需要预留约 11G 和更长的 reason 时间。
- `recall`/`get` 在 optimize 后是亚秒级；`lint` 是秒级全扫描。

## 开发

- `sccache` / `cargo-sweep` 可选；target 在 D:，缓存和产物不要放 C:。
- `cargo build` 不编译 RocksDB；Oxigraph 走预编译 exe。
- 测试未设置 `ONTO_TEST_OXIGRAPH` 时跳过真实存储测试。

## Skill

`.agents/skills/onto-kb/`：面向用户的 `SKILL.md` + Agent 内部的 `references/`（operations / cli / build / consume / viz / modeling）。

首次在新位置使用时，skill 会先确认作用域：项目知识库（短期，`./.onto`）或共享知识库（长期，`~/.onto`）。已有项目 `.onto` 或共享标记时直接复用，不重复询问。

## 已知限制

- 单写者；所有命令通过 `<home>/.lock` 串行。
- Oxigraph 查询无内置超时；`onto` 在超时后杀子进程。
- 代码只支持 Rust/Python 的 tree-sitter 分块。
- 复杂类表达式、限定基数、属性链、时态推理未实现。
- `backup` 依赖 Oxigraph `optimize` 刷盘；命令已封装。
- 1M claims 时 SQLite 约 1.1G、reason 112s；10M 需要预留约 11G 并接受更长的全量推理。
- bulk apply 后 store 可能膨胀到 1.1G；必须 `onto optimize` 后再 `reason`。
