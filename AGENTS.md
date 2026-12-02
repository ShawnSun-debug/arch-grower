# AGENTS.md

面向在本仓库工作的 agent。只放导航指针和「不读代码就猜不到」的约定；行为规范见 `SKILL.md`。

## 导航

- **改引擎逻辑**（图、记录、命令）：`scripts/arch_engine/`。依赖单向：`common → graph, records → *_ops → arch_cli`。
- **改入口**：`scripts/arch_cli.py`（参数解析与分发）、`scripts/arch_mcp.py`（手写 JSON-RPC stdio 服务端，两者命令面必须保持一致）。
- **理解已有设计取舍**：`docs/plans/graph-kernel-refactor.md`（图内核 `GraphTx`、不变式 I1–I11、事务与快照）。
- **接手待办**：`docs/plans/improvement-roadmap.md`（按严重度排序，每条带 `file:line` 证据与工作量）。
- **agent 行为契约**：`SKILL.md`；进阶流程（拓扑、热替换、现实约束）在 `references/`。
- **看板**：`scripts/arch_engine/dashboard_template.html` 是单文件模板（放在包内以便随 wheel 一起分发），导出逻辑在 `scripts/arch_engine/dashboard.py`。

## 约定

- **从仓库根跑 `init --state-dir` 会污染全局索引**：引擎会把「仓库根 → 临时目录」写进 `~/.arch-grower/index.json`，之后在仓库根导入引擎的测试会全部失败（`.arch` 建不出来）。对拍后跑 `python scripts/clean_state_index.py` 清掉残留；或把 `--state-dir` 命令放到临时目录执行。

- **零第三方依赖是硬约束**：只用标准库。不要引入 `requirements.txt`、pytest 或打包依赖。
- **`ARCH_*` 环境变量是测试接缝**：已有 `ARCH_INVARIANTS=off|warn|strict`、`ARCH_SHADOW=off|on`。新增同类开关照此模式，并在 `common.py` 里读。
- **测试**：`python -m unittest discover -s tests`（约 1 分钟，244 例）。写图的用例默认 `ARCH_SHADOW=off`；真需要断言快照的用基类属性 `shadow = "on"`、`shadow_tests = {...}` 或 `@with_shadow`。
- **提交信息**：中文正文 + conventional 前缀（`fix(stdio): …`）。文档与注释同样用中文。提交前有钩子（`.githooks/`，经 `core.hooksPath` 挂载）跑全量测试，挂了先修测试再提交。
- **改行为必须带回归测试**：本仓库的既有惯例是每个修复配一个点名场景的用例。
- **改引擎或技能文档后同步技能包**：跑 `python scripts/sync_skill.py`（默认装到 `~/.dsh/skills/arch-grower`），它按清单覆盖、清缓存、写版本 manifest 并自校验。
- **npm 包里的两个技能是构建产物**：`plugin` 的 `build`/`prepublishOnly` 会调 `scripts/sync_skill.py` 把 `arch-grower`、`setup-arch-grower` 生成到 `plugin/skills/`（已 gitignore），插件加载时经 `ctx.skills` 注册。不要手改这个目录，也不要把技能清单复制一份到 JS 里。
- **插件测试**：`cd plugin && npm test`（Node 内置 test runner，`test/*.test.mjs`）。
