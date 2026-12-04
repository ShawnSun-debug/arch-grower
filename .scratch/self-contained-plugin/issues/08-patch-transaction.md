# 08: patch 原子批量结构编辑

**What to build:** 用户可用一个 JSON 操作列表批量增删改节点/边；全部成功才 bump/validate/commit，任何失败不写盘。

**Blocked by:** 02

**Status:** ready-for-agent

- [ ] add_node/update_node/remove_node/add_edge/update_edge/remove_edge 全部与 Python golden 一致
- [ ] 操作解析、字段校验、未知 op、重复/悬空引用错误文案一致
- [ ] 成功后只产生一次 rev/step 增加和一个影子标签
- [ ] 中途失败保持 graph、rev、step 和快照完全不变
- [ ] 禁止通过 patch 改子系统结构的限制一致
