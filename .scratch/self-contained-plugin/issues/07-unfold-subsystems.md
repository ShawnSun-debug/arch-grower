# 07: unfold 可逆展开子系统

**What to build:** 用户可展开 super_node，原样恢复子节点和内部连线，并把折叠期间新增的外部边接回正确子节点；无法自动判断时给出候选。

**Blocked by:** 05, 06

**Status:** ready-for-agent

- [ ] 普通 unfold 输出、graph.json、边界边与 Python golden 一致
- [ ] 折叠期间新增边经 attach 映射回唯一子节点
- [ ] 无法自动归位时报错并列出候选，不写盘
- [ ] 嵌套子系统展开后 focus/status/export-ui 仍正确
- [ ] 不变式 I6/I7/I8/I9 在成功与失败路径均符合 Python
