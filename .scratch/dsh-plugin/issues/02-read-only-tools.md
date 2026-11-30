# 02: 只读工具组：focus 与 facts，错误原文透传

**What to build:** 在已有 `arch_status` 之外补齐 `arch_focus`、`arch_facts`。agent 在 DSH 里就能推进推演节奏，而不只是查看状态。引擎拒绝时（未初始化、参数非法）把引擎原文交给用户，不吞不改写。

**Blocked by:** 01

**Status:** ready-for-agent

- [ ] `arch_focus`、`arch_facts` 已注册，参数映射与 CLI 一致
- [ ] 引擎报错时工具结果是可操作的错误文本（含 CLI 原文），不是堆栈
- [ ] 未初始化项目调用时，返回引导用户先初始化的明确提示
- [ ] 单测覆盖：成功路径、引擎报错路径、未初始化路径（假 runner）
- [ ] 至少一次真实 CLI 冒烟（不是全部走假 runner）
