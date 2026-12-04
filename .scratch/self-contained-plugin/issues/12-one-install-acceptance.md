# 12: 一键使用端到端验收

**What to build:** 从空环境安装一个插件 tarball，在对话式工具调用中完成一次完整架构推演：初始化、焦点、折叠、子系统、记录、任务导出、doctor、fork 和看板，全程不用 Python 或手工启动服务。

**Blocked by:** 11

**Status:** ready-for-agent

- [ ] 临时项目从无 `.arch` 开始，仅通过插件工具初始化
- [ ] 完整调用 34 工具面中所有非破坏性/可安全重放工具，未移植占位必须为 0
- [ ] fold → promote → unfold → patch → doctor → fork 工作流端到端通过
- [ ] 右侧面板自动显示当前图，插件停用后 serve 被回收
- [ ] PATH 中没有 python/python3 时全流程成功
- [ ] 自动化脚本和人工验收记录归档到本地 tracker
