# 05: fold 连通子图为子系统

**What to build:** 用户可通过工具把连通节点折叠成一个 super_node，内部节点/边、边界端口和成员溯源保留；状态、focus 和看板都能显示或进入该子系统。

**Blocked by:** 02

**Status:** ready-for-agent

- [ ] fold 成功输出、graph.json 和影子标签与 Python golden 一致
- [ ] 非连通、少于两个节点、重复 ID、非法拓扑、未知作用域等错误文案一致
- [ ] 折叠后 focus/status/export-ui 正确显示超级节点和子系统入口
- [ ] `focus --in` 与看板的子系统 payload/边界边可用
- [ ] 回归测试覆盖折叠后 connect/disconnect/deactivate 的外部边语义
