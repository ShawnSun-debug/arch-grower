# 06: promote 单节点为带骨架的子系统

**What to build:** 用户可把已知节点升级为 pipeline/ring/star 子系统，自动生成入口/出口骨架并保留外部边界，随后可在该作用域继续工作。

**Blocked by:** 05

**Status:** resolved

- [x] 三种 topology 的 promote 输出与状态文件匹配 Python golden
- [x] 入口/出口端口、边界连线和 super_node 形态通过全部不变式
- [x] focus/status/export-task `--in` 能读取新子系统
- [x] 非法 topology、带子节点的节点、重复提升等错误路径一致
- [x] promote 后 unfold 能恢复可预期的原始边界

## Result

- 新增 `subsystem::promote`：pipeline / star / ring 三套骨架、入口/出口端口、深度上限、fog/已实现/已折叠守卫。
- `promoted` 字段与 children/inner_edges 顺序按 Python 字节对拍；已绑定文件会迁移到 core/hub/decide 子节点。
- 新增 promote golden 字节 + stdout 测试，以及三拓扑、错误路径、文件迁移测试；全量 Rust 76/76。
