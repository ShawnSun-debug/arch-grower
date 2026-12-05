# 10: fork 从历史快照安全回滚

**What to build:** 用户可从 Shadow Git tag 分叉图状态，事实、墓志、待办、记录与配置保留，源码绑定文件回写被明确报告。

**Blocked by:** 01

**Status:** resolved

- [x] 合法 tag fork/checkout、快照标签与 HEAD 行为匹配 Python
- [x] 不存在 tag、影子 Git 缺失时的错误文案一致
- [x] 事实/墓志/待办/records/config 在 fork 后保留
- [x] 绑定的源码文件变化被逐项报告，未绑定文件不受影响
- [x] fork 后 status/focus 与快照状态一致

## Result

- 新增 `fork`：校验 Shadow 开启且 tag 存在，`checkout -b fork-<tag>-<HHMMSS> <tag>` 回退图状态。
- 回退前备份并在回退后恢复 `records.json`、`config.json`、graveyard/ground_truth/open_items 三份 md；知识记录与项目预设跨分支保留。
- Shadow 快照现在会跟踪节点绑定的源码文件；fork 会逐项报告被一并回滚的源码，提醒先复制当前实现。
- 真实 Shadow Git 测试覆盖记录保留、源码回滚报告与 `ARCH_SHADOW=off` 守卫；全量 Rust 96/96、插件 48/48。
