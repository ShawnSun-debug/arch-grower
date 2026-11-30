# 01: 插件骨架：DSH 能加载，并跑通一个只读工具

**What to build:** 一个可被本机 DSH 真实加载的 cordis 插件 npm 包。启用后 DSH 里出现 `arch_status` 工具，调用它能在指定项目上返回真实状态文本，证明「npm 依赖装得上 → 插件被加载 → 子进程调得到 Python CLI」这条链路是通的。

**Blocked by:** None（可立即开始）

**Status:** ready-for-agent

- [ ] `plugin/` 下有独立 npm 包，含 `cordis.patch.yml`、服务端入口导出 `name`/`inject`/`apply`
- [ ] peerDependencies 对齐本机 DSH `0.2.2-rc.5`，`npm install` 能成功（若失败，把 npm 环境问题作为阻塞上报）
- [ ] 插件默认不自动启用，显式开启后才注册工具
- [ ] `arch_status` 通过可注入 runner 真实调用 `<project>/.arch/scripts/arch_cli.py status`
- [ ] 项目目录按「显式配置 > `ARCH_ROOT` > 会话 cwd」解析，全缺失时返回指明设置项的错误
- [ ] 在 DSH 里启用后能看到并成功调用该工具（集成冒烟）
- [ ] 用假 runner 的单测覆盖：目录解析三种来源、缺失时的错误文案
