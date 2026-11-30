# 03: 写工具组：collapse 与 add-node，带视图版本校验

**What to build:** agent 能在 DSH 里折叠空洞、加节点，而不必让用户切终端。写操作沿用引擎的不变式校验，并把 80 字 spec 上限与「视图已过期」冲突原文透传给用户。

**Blocked by:** 02

**Status:** ready-for-agent

- [ ] `arch_collapse`、`arch_add_node` 已注册，成功时返回引擎原文（含节点名与步号）
- [ ] spec 超过 80 字时被拒绝，错误文本说明细节该写到哪里
- [ ] 带 `rev` 调用 `/api/collapse` 时，版本不符返回「视图已过期」且不落盘
- [ ] 熔断（活跃空洞超限）等引擎拒绝原样透传
- [ ] 单测覆盖：成功、超长 spec、rev 冲突、熔断四类（假 runner / 假 HTTP）
