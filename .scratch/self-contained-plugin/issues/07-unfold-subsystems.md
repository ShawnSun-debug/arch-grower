# 07: unfold 可逆展开子系统

**What to build:** 用户可展开 super_node，原样恢复子节点和内部连线，并把折叠期间新增的外部边接回正确子节点；无法自动判断时给出候选。

**Blocked by:** 05, 06

**Status:** resolved

- [x] 普通 unfold 输出、graph.json、边界边与 Python golden 一致
- [x] 折叠期间新增边经 attach 映射回唯一子节点
- [x] 无法自动归位时报错并列出候选，不写盘
- [x] 嵌套子系统展开后 focus/status/export-ui 仍正确
- [x] 不变式 I6/I7/I8/I9 在成功与失败路径均符合 Python

## Result

- `subsystem::unfold`：原位恢复子节点、inner_edges 与边界 members；新边经唯一入口/出口或 `attach` 归位，无法判断时列候选并**不写盘**。
- 支持嵌套展开、scoped fold/unfold 的 `parent_ports` 记录与端口 remap；`collapse --in` 同步支持子系统作用域。
- MCP `arch_unfold` 的 node/attach/scope 参数顺序与 CLI 对齐；新增字节对拍、attach 失败原子性、嵌套与端口 remap 测试。
- 全量 Rust 81/81、插件 48/48。
