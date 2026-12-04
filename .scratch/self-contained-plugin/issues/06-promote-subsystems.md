# 06: promote 单节点为带骨架的子系统

**What to build:** 用户可把已知节点升级为 pipeline/ring/star 子系统，自动生成入口/出口骨架并保留外部边界，随后可在该作用域继续工作。

**Blocked by:** 05

**Status:** ready-for-agent

- [ ] 三种 topology 的 promote 输出与状态文件匹配 Python golden
- [ ] 入口/出口端口、边界连线和 super_node 形态通过全部不变式
- [ ] focus/status/export-task `--in` 能读取新子系统
- [ ] 非法 topology、带子节点的节点、重复提升等错误路径一致
- [ ] promote 后 unfold 能恢复可预期的原始边界
