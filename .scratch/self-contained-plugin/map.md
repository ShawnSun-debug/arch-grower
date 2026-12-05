# Map: 自包含 DSH 插件

Status: active

## Goal

安装一个 DSH 插件即可在无 Python 的机器上初始化、完整操作 arch-grower，并自动使用 Rust 看板。

## Decisions so far

- 2026-12-04：采用 local-markdown issue tracker；规格在 `spec.md`，票据在 `issues/`。
- 2026-12-04：插件通过单一 Rust 进程接缝运行；不在 JS 侧复制业务规则。
- 2026-12-04：引擎解析顺序为显式配置 → `ARCH_GROWER_BIN` → 插件自带 → 旧项目内嵌二进制。
- 2026-12-04：包内二进制必须有 SHA-256 清单；损坏或平台不匹配必须给出可操作诊断。
- 2026-12-04：ticket 01 完成；真实 tarball 在 PATH 无 Python 时已跑通 init/status，插件测试 25/25。

## Frontier

- [12 一键无 Python 验收](issues/12-one-install-acceptance.md)

## Fog

- 三平台二进制构建与发布凭据尚待 ticket 11。
- 子系统、patch、doctor、fork 的真实兼容细节在对应票据实现时确认。

## Sources

- [Spec](spec.md)
- [Issue 01](issues/01-bundle-engine-status.md)
