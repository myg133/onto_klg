# 建模：核心词表与治理

## 核心类

| IRI | 用途 |
|---|---|
| `urn:onto:Source` | 任何来源 |
| `urn:onto:Document` | 文档；`subClassOf Source` |
| `urn:onto:Chunk` | 文档块，召回单位 |
| `urn:onto:Person` | 人 |
| `urn:onto:Organization` | 组织 |
| `urn:onto:Project` | 项目 |
| `urn:onto:Concept` | 概念 |
| `urn:onto:Event` | 事件 |
| `urn:onto:CodeSymbol` | 代码符号 |
| `urn:onto:Topic` | 主题 |

## 核心属性

| IRI | domain → range |
|---|---|
| `urn:onto:mentions` | Chunk → Thing |
| `urn:onto:about` | Document → Topic |
| `urn:onto:partOf` | Thing → Thing |
| `urn:onto:derivedFrom` | Source → Source |
| `urn:onto:worksFor` | Person → Organization |
| `urn:onto:memberOf` | Person → Organization |
| `urn:onto:locatedIn` | Thing → Thing |
| `urn:onto:authoredBy` | Document → Person |
| `urn:onto:hasTopic` | Thing → Topic |

内置：`rdf:type`、`rdfs:label`、`skos:prefLabel`、`skos:altLabel`。

## IRI

- 基址 `urn:onto:`。
- 实体：`urn:onto:e:<ULID>`（`onto new` 生成）。
- 文档：`urn:onto:doc:<路径哈希>`。
- 块：`urn:onto:chunk:<内容哈希>`。
- 类/属性：`urn:onto:<PascalCase>` / `urn:onto:<camelCase>`。
- 名字只放 `rdfs:label`/`skos:altLabel`；不要用名字拼 IRI。

## TBox 治理

- 核心词表在 `onto init` 时种入；之后只增不改。
- 新类/属性走提案：`proposals` → `approve`/`reject`。
- TBox 公理（等价、逆、传递、子类）只在用户确认后 `onto tbox`。
- 一次只批准一个概念；查看 IRI、label、domain/range 后再批。
- 不要在文档抽取阶段自动建类；同义异名会让图分裂。

## 同一性

- `sameAs` 永不自动写；错误合并会污染所有引用。
- 合并前用 `find` 看候选；必要时问用户。
- `sameAs` 用 `onto tbox` 写，并记录理由（用户确认）。
- 宁可保留两个实体，也不要错误合并。

## 时间

- `observed_at` 自动记录抽取时间。
- `valid_from`/`valid_to` 只在原文明确时填写。
- 不确定就留空；空表示“未声明”，不是“永久有效”。
- `recall --as-of` 过滤有效期内的 claim；不推断状态变化。
- 状态变化优先建模成事件/角色（Event/Position），不要硬塞进同一个 functional 属性。

## 代码

- Rust/Python 用 tree-sitter 按函数/类切块。
- 符号、导入、调用由确定性抽取；LLM 只做语义摘要和跨文件解释。
- 代码块失败时回退到文本窗口；不要因此编造调用关系。

## 不做的建模

- 完整 OWL DL（并、交、补、限定基数、属性链）。
- 复杂类表达式的等价判定。
- 自动实体合并。
- 时态推理和冲突裁决。
- 多写并发。
