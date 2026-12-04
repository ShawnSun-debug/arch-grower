# 05: fold 连通子图为子系统

**What to build:** 用户可通过工具把连通节点折叠成一个 super_node，内部节点/边、边界端口和成员溯源保留；状态、focus 和看板都能显示或进入该子系统。

**Blocked by:** 02

**Status:** resolved

- [x] fold 成功输出、graph.json 和影子标签与 Python golden 一致
- [x] 非连通、少于两个节点、重复 ID、非法拓扑、未知作用域等错误文案一致
- [x] 折叠后 focus/status/export-ui 正确显示超级节点和子系统入口
- [x] `focus --in` 与看板的子系统 payload/边界边可用
- [x] 回归测试覆盖折叠后 connect/disconnect/deactivate 的外部边语义

## Result

- 新增 `subsystem::fold`：弱连通、SCC-aware 环检查、深度上限、拓扑推断、入口/出口端口、边界 members 溯源与双向边合并。
- super_node 序列化键序与 Python 逐字节一致；`super_node` 现在会拒绝直接 collapse，并提示 `--in` / `unfold`。
- focus 增加超级节点压缩视图（`folded_children`/`impl_progress`/`sub_ready`），增加 walking-skeleton banner，并支持 `focus --in` 的 scope/scope_path/boundary_in/boundary_out。
- 5 个子系统测试覆盖 fold graph 字节、错误路径、环检测、直接操作守卫与 `focus --in` golden；全量 Rust 72/72 通过。
