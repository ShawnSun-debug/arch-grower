# 08: patch 原子批量结构编辑

**What to build:** 用户可用一个 JSON 操作列表批量增删改节点/边；全部成功才 bump/validate/commit，任何失败不写盘。

**Blocked by:** 02

**Status:** resolved

- [x] add_node/update_node/remove_node/add_edge/update_edge/remove_edge 全部与 Python golden 一致
- [x] 操作解析、字段校验、未知 op、重复/悬空引用错误文案一致
- [x] 成功后只产生一次 rev/step 增加和一个影子标签
- [x] 中途失败保持 graph、rev、step 和快照完全不变
- [x] 禁止通过 patch 改子系统结构的限制一致

## Result

- `subsystem::patch`：支持 add/update/remove node 与 add/update/remove edge，支持 `--in` 子系统作用域。
- 全程内存事务：任何 op 失败都不写盘；成功后只 bump 一次 step/rev、只提交一个 `patch-sNN` 快照，并始终 strict 校验。
- 禁止 patch 改 super_node 结构、禁止手动 `type=super_node`、字段/状态/角色/边类型白名单与 Python 一致，删除节点时输出孤儿记录提示。
- 与 Python patch golden 的 stdout/graph 字节一致；17 个子系统测试中含原子回滚、孤儿提示与 MCP 参数映射；全量 Rust 87/87。
