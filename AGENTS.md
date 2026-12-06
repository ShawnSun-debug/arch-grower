# AGENTS.md

面向在本仓库工作的 agent。只放导航指针和「不读代码就猜不到」的约定；行为规范见 `SKILL.md`。

## 导航

- **改引擎逻辑**（图、记录、命令）：`rust/src/`。依赖单向：`model → state/shadow → *_ops → cli`。
- **改 CLI 入口**：`rust/src/main.rs`（参数解析与分发）。**改 MCP 面**：`rust/src/mcp.rs` 与 `rust/assets/mcp_tools.json`——两处命令面必须保持一致。
- **操作层**：`rust/src/ops.rs` 只是门面（re-export），实现在 `rust/src/ops/` 的 `node` / `edge` / `init` / `records` / `common` 五个子模块。
- **agent 行为契约**：`SKILL.md`；进阶流程（拓扑、热替换、现实约束）在 `references/`。
- **看板模板**：`rust/assets/dashboard_template.html`（单文件，`include_str!` 打进二进制），导出逻辑在 `rust/src/dashboard.rs`。
- **发布**：`plugin/` 是 npm 包 `dsh-arch-grower`，二进制经 `plugin/scripts/assemble-binary.mjs` 塞进 `plugin/bin/<平台>/`。

## 约定

- **引擎只有 Rust 实现（0.6.0 起）**。Python 引擎已移除，归档在 `archive/python-engine` 分支；不要在 `scripts/` 下找引擎代码。
- **零第三方依赖是硬约束**：`rust/Cargo.toml` 除 `serde_json` 这类必需的之外不要随意加依赖，插件侧也不要。
- **`ARCH_*` 环境变量是测试接缝**：已有 `ARCH_INVARIANTS=off|warn|strict`、`ARCH_SHADOW=off|on`、`ARCH_STATE_DIR`。新增同类开关照此模式。
- **测试**：`cd rust && cargo test --all-targets`（106 例，约 20 秒）。**可并行**——`tests/common/mod.rs` 的 `EnvGuard` 用进程内互斥锁保护了 `set_var`（它改的是进程级全局状态，早期并行会互相覆盖）。改环境变量或当前目录的用例必须用它。
- **clippy 零警告是硬门槛**：`cargo clippy --all-targets -- -D warnings`。钩子与 CI 都跑，别提交带警告的代码。
- **提交信息**：中文正文 + conventional 前缀（`fix(stdio): …`）。文档与注释同样用中文。提交前有钩子（`.githooks/`，经 `core.hooksPath` 挂载）跑 clippy + 全量测试。
- **改行为必须带回归测试**：本仓库的既有惯例是每个修复配一个点名场景的用例。
- **改引擎或技能文档后同步技能包**：跑 `python scripts/sync_skill.py`（默认装到 `~/.dsh/skills/arch-grower`），它按清单覆盖、清缓存、写版本 manifest 并自校验。
- **npm 包里的两个技能是构建产物**：`plugin` 的 `build`/`prepublishOnly` 会调 `scripts/sync_skill.py` 把 `arch-grower`、`setup-arch-grower` 生成到 `plugin/skills/`（已 gitignore），插件加载时经 `ctx.skills` 注册。不要手改这个目录。`sync-skills.mjs` 每次会清空重建，所以技能包里不会残留旧文件。
- **插件测试**：`cd plugin && node --test test/`（Node 内置 test runner，49 例）。
- **Windows 构建**：`cargo build --release` 需要 mingw 在 PATH 上，否则链接阶段会以空输出失败：
  `$env:PATH = "C:\AndroidDev\msys64\mingw64\bin;" + $env:PATH`。
