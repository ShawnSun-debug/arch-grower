# 11: 三平台自包含发布包

**What to build:** CI 为 Windows/macOS/Linux 构建引擎、填充插件 bin、生成工具清单，并对 npm pack 产物运行无 Python 安装冒烟。

**Blocked by:** 03, 04, 05, 06, 07, 08, 09, 10

**Status:** ready-for-agent

- [ ] 发布工作流构建三个平台的 Rust 二进制并做版本/SHA 校验
- [ ] npm pack 产物只包含运行必需文件与对应平台二进制
- [ ] 每个平台在 PATH 无 Python 下完成安装、init、status、fold、export-task 和 serve 冒烟
- [ ] README 删除 Python 前置条件，记录支持平台、覆盖配置与卸载行为
- [ ] npm publish --dry-run 通过，发布版本可由临时目录重装验证
