# 可视化快照：Build / Consume

## 边界

1. **只服务人**：Agent 继续用 `recall`/`get`/`sparql` 的 JSON；HTML 不进入模型上下文。
2. **只读**：快照不写库；所有写入仍走 `apply`/`approve`/`tbox`。
3. **构建看暂存，消费看已提交**：
   - Build 可以展示 pending claims、提案、未处理块。
   - Consume 只展示已提交事实；`stale_inferred=true` 必须显式警告。
4. **快照不是全图**：按文档/批次/查询切片，行数有上限。

## Build

```bash
onto viz build [--doc urn:onto:doc:...] [--limit 200] [--out build.html]
```

展示：

- 汇总：documents、chunks、pending chunks、claims、pending claims、pending proposals、low confidence、duplicate labels。
- 待批提案：id、kind、IRI、label、时间、建议命令 `onto approve <id>`。
- Pending claims：s/p/o、原因、来源路径、置信度、证据。
- 低置信 claims：`confidence < 0.7`，每行带 claim `编号`。
- Agent 用 `onto claims --low --limit 50` 取 JSON；HTML 仅给人看。
- 用编号执行 `onto retract --claim <编号>` 或 `onto retract --chunk <chunk-id>`；撤回后 `onto reason`，再重建快照。
- 文档覆盖：chunks / done / pending / claims。
- 待处理块预览：块 ID、路径、页码、内容片段。
- 重复 label：同一小写 label 的实体数量。

用途：摄入后确认“抽到了什么、缺什么、要不要批”。不在这里直接写入。

## Consume

```bash
onto viz consume "<query>" [--budget 4000] [--limit 8] [--as-of YYYY-MM-DD] [--out recall.html]
```

展示：

- 查询、生成时间、`stale_inferred` 警告。
- 汇总：chunks、entities、facts、token 估算。
- 命中块：ID、路径、页码、FTS 分数、原文。
- 实体：label、IRI、类型。
- 事实：subject/predicate/object、置信度、observed_at、有效期、来源数、claim 明细。

用途：回答被质疑时，核对“为什么召回这些、事实从哪来、是不是推断”。

## 显示名

- 类/属性的显示名来自本体：`rdfs:label` 或 `skos:prefLabel`，优先 `@zh`，其次无语言标签，最后 `@en`。
- 没有 label 时回退 IRI 本地名。
- 领域词表用 `onto tbox` 写 label，不修改代码：
  `{"s":"onto:dependsOn","p":"rdfs:label","o":"依赖","o_kind":"literal","lang":"zh"}`
- 核心词表在 `onto init` 时已种入中文 label 和英文 altLabel。

## 不做什么

- 不画全库；不实时刷新。
- 不提供图编辑、拖拽合并、删除。
- 不把 HTML 路径当作 Agent 的输入。
- 不引入端口/守护进程；需要实时探索时再单独评估只读 server。
