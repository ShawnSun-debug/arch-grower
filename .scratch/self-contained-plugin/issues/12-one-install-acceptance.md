# 12: 一键使用端到端验收

**What to build:** 从空环境安装一个插件 tarball，在对话式工具调用中完成一次完整架构推演：初始化、焦点、折叠、子系统、记录、任务导出、doctor、fork 和看板，全程不用 Python 或手工启动服务。

**Blocked by:** 11

**Status:** resolved

- [x] 临时项目从无 `.arch` 开始，仅通过插件工具初始化
- [x] 完整调用 34 工具面中所有非破坏性/可安全重放工具，未移植占位必须为 0
- [x] fold → promote → unfold → patch → doctor → fork 工作流端到端通过
- [x] 右侧面板自动显示当前图，插件停用后 serve 被回收
- [x] PATH 中没有 python/python3 时全流程成功
- [x] 自动化脚本和人工验收记录归档到本地 tracker

## 验收记录

自动化：`npm run smoke:one-install`（真实 `npm pack` tarball，临时目录 `npm install --omit=dev --ignore-scripts`，PATH 不含 python/python3）。

结果：

- 34 个工具全部被实际调用且返回成功，无 `[NOT_PORTED]` / `[NOT_PIPED]`。
- 工作流覆盖：init → status/focus → collapse/verify/open/facts → add/connect/set-edge-contract → fold → promote → unfold → patch → doctor → config → fog/activate/deactivate/graveyard → export-task → fork → export-ui。
- 其它工具：bootstrap（返回自包含说明）、rescip/legacy/ground/migrate-records、set-node-state/commit-node/sync-manual/reset-node/apply-receipt 均通过。
- 看板：`node --test test/dashboard.test.mjs` 5/5；`arch_init` 后自动启动 serve，插件 dispose 后探测不到服务，复用外部服务不会误杀。
- 回归：Rust 97/97；插件 48/48；package smoke 通过。

人工核对：安装/卸载说明已更新到 `plugin/README.md`；卸载不删除 `.arch/`，需要清理时手动删除。
