# 02: 在 DSH 工具面完成首次初始化

**What to build:** 新项目无需终端和 Python，通过插件的 `arch_init` 创建 `.arch` 状态并紧接一次 `arch_status` 成功。

**Blocked by:** 01

**Status:** resolved

- [x] `arch_init` 在完整工具面注册，schema 与引擎 MCP 一致
- [x] 初始化参数 seed/topology/preset/mode 正确传到 Rust 引擎
- [x] 初始化后状态目录、graph/config/records 与影子仓库符合 Python 基线
- [x] 重复初始化、缺 seed、非法 preset、无写权限返回可操作原文
- [x] 自动化测试在无 Python PATH 的临时项目中完成 init → status

## Result

- Rust MCP 已把 `arch_init` 映射到 `init`；插件新增显式 `arch_init` 工具，CLI 回退映射一致。
- 真实 tarball 冒烟改为完全通过常驻 MCP 调用 `arch_init`，随后 `arch_status`，PATH 不含 Python。
- 覆盖缺 seed、非法 preset、重复初始化；非法 preset 在写盘前被拒绝。
- Rust 61/61、插件 29/29 通过。
