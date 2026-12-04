# 01: 打包自带引擎并跑通无 Python 状态查询

**What to build:** 安装后的插件在 PATH 不含 Python 的环境里，使用包内 Rust 二进制对已初始化项目调用 `arch_status` 并返回真实状态。

**Blocked by:** None（可立即开始）

**Status:** resolved

- [x] npm pack 产物包含当前平台二进制和校验元数据，不含 node_modules/源码/测试临时文件
- [x] 插件引擎解析优先命中包内二进制，显式配置与环境变量仍可覆盖
- [x] 在临时安装目录、PATH 移除 Python 的情况下，插件工具返回项目真实 status
- [x] 不支持的平台或缺失二进制返回包含平台与期望路径的可操作错误
- [x] 插件单元测试与真实 tarball 冒烟测试均覆盖二进制解析

## Result

- 插件新增 `bin/<platform>-<arch>/` 分发形态与 SHA-256 清单；装配脚本可在 Windows 文件锁下重试，并跳过同摘要覆盖。
- 引擎运行时代码拆为可独立导入的 `dsh-arch-grower/engine`，解析顺序为显式配置 → 环境变量 → 包内二进制 → 旧项目内嵌二进制。
- 真实 npm tarball 安装测试在 PATH 无 Python 时完成 `init` 与 `arch_status`。
- 插件测试：25/25 通过；package smoke：通过；Python pre-commit 基线：297/297 通过。
