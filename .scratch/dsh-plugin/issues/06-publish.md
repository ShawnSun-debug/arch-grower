# 06: 发布准备与首次 npm publish

**What to build:** 把插件准备到可发布状态并完成首次发布：包内容干净、版本与 peer 依赖自洽、README 说清安装与启用方式、`npm publish` 执行成功且装回可用。

**Blocked by:** 05

**Status:** ready-for-agent

- [ ] `package.json` 有 `files` 白名单，`npm pack` 产物只含 `lib/`、`cordis.patch.yml`、README、LICENSE
- [ ] `npm publish --dry-run` 通过，包名与 scope 已由用户确认
- [ ] README 写明：安装命令、如何在 DSH 里启用、需要设置的项目路径、已知限制
- [ ] LICENSE 存在且与仓库一致
- [ ] 实际 `npm publish` 成功，`npm view <pkg> versions` 能看到新版本
- [ ] 用发布产物重装一次，插件仍能被 DSH 加载并调用工具
