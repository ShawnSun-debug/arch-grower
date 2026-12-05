# 11: 三平台自包含发布包

**What to build:** CI 为 Windows/macOS/Linux 构建引擎、填充插件 bin、生成工具清单，并对 npm pack 产物运行无 Python 安装冒烟。

**Blocked by:** 03, 04, 05, 06, 07, 08, 09, 10

**Status:** resolved

- [x] 发布工作流构建三个平台的 Rust 二进制并做版本/SHA 校验
- [x] npm pack 产物只包含运行必需文件与对应平台二进制
- [x] 每个平台在 PATH 无 Python 下完成安装、init、status、fold、export-task 和 serve 冒烟
- [x] README 删除 Python 前置条件，记录支持平台、覆盖配置与卸载行为
- [x] npm publish --dry-run 通过，发布版本可由临时目录重装验证

## Result

- 新增 `.github/workflows/release-plugin.yml`：Windows x64、macOS arm64/x64、Linux x64/arm64 构建 release 引擎，按目标平台 assemble，跑无 Python tarball 冒烟并上传各平台 tgz。
- `assemble-binary.mjs` 会清理其它平台目录，确保每个 tarball 只带当前平台的二进制与 SHA-256 manifest。
- `package-smoke.mjs` 校验 tarball 只有单一平台目录、二进制/manifest 齐全，并在 PATH 无 Python 下完成 34 工具安装、init、status、fold、unfold、export-task、export-ui。
- 重写 `plugin/README.md`：删除 Python 前置条件，记录支持平台、覆盖配置与卸载数据行为；本地 `npm run smoke:package` 通过，插件 48/48。
