# 10: fork 从历史快照安全回滚

**What to build:** 用户可从 Shadow Git tag 分叉图状态，事实、墓志、待办、记录与配置保留，源码绑定文件回写被明确报告。

**Blocked by:** 01

**Status:** ready-for-agent

- [ ] 合法 tag fork/checkout、快照标签与 HEAD 行为匹配 Python
- [ ] 不存在 tag、影子 Git 缺失时的错误文案一致
- [ ] 事实/墓志/待办/records/config 在 fork 后保留
- [ ] 绑定的源码文件变化被逐项报告，未绑定文件不受影响
- [ ] fork 后 status/focus 与快照状态一致
