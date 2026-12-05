# dsh-arch-grower

在 DeepSeek Harness 里驱动 arch-grower 的插件：注册全部 `arch_*` 工具，让 agent 在对话里直接推进架构推演，并在右侧栏查看实时架构看板。

**插件自带 Rust 引擎，不需要 Python。** 安装完成后即可在任意项目里用 `arch_init` 建图；引擎二进制随包分发，并按 SHA-256 校验。

## 支持平台

| 平台 | 架构 | 状态 |
| :--- | :--- | :--- |
| Windows | x64 | 随包提供 |
| macOS | arm64 / x64 | CI 构建 |
| Linux | x64 / arm64 | CI 构建 |

每个平台的二进制在 `bin/<platform>-<arch>/` 下，带 `manifest.json`（版本与 SHA-256）。插件只会加载当前平台对应的二进制；缺失时会给出明确错误，而不是静默回退到 Python。

## 安装

```bash
npm install -g dsh-arch-grower
```

安装后重启 DSH，插件才会被加载。首次使用不需要运行任何 Python 命令：在对话里让 agent 调用 `arch_init`，或在项目根目录执行：

```bash
arch-grower init --seed "一句话意图"
```

## 项目定位

插件按顺序决定操作哪个项目：

1. 插件配置里的 `projectDir`
2. 环境变量 `ARCH_ROOT`
3. 会话当前工作目录

都拿不到时，工具会返回可操作的提示，而不是空结果。

## 工具

插件注册 Rust MCP 清单中的全部 34 个工具，涵盖：

- 读：`arch_status`、`arch_focus`、`arch_facts`、`arch_doctor`
- 图编辑：`arch_collapse`、`arch_add_node`、`arch_connect`、`arch_disconnect`、`arch_patch`
- 子系统：`arch_fold`、`arch_promote`、`arch_unfold`
- 记录与导出：`arch_verify`、`arch_open`、`arch_export_task`、`arch_export_ui`
- 历史：`arch_fork`

写操作的结构校验（spec 上限、活跃空洞熔断、循环/深度限制、不变式）全部由引擎执行，插件只做必填参数前置检查，错误原文透传。

## 右侧栏面板

启用后右侧栏出现「架构」标签，内嵌当前项目的看板页面：

- 面板复用 `arch serve` 的同一份看板，因此总图/子系统切换、节点详情、空洞折叠写回都和看板一致。
- 插件在 `arch_init` 成功后自动启动 `arch-grower serve`；已有健康服务会被复用，插件只回收自己启动的进程。
- 服务未就绪时面板不白屏，会显示错误并每 2.5 秒自动重连。
- 服务默认监听 `http://127.0.0.1:8765/`，只允许本机地址。

## 配置示例

```yaml
- insert:
    - id: arch-grower
      name: dsh-arch-grower
      config:
        projectDir: D:/github-downloader
```

可选配置：

- `projectDir`：固定项目根目录；不填则按上面顺序解析。
- `python`：仅用于老项目的兼容回退；新项目不需要设置，插件会优先使用包内 Rust 引擎。

## 卸载与数据

卸载插件不会删除项目里的 `.arch/` 状态、Shadow Git 历史或已导出的看板。需要彻底清理时，在项目根目录删除 `.arch/` 即可；全局状态目录（若使用）按配置路径单独删除。

## 从源码开发

开发插件本身需要 Node.js 20+ 与 Rust 工具链：

```bash
cd plugin
npm install
npm test
npm run smoke:package
```

`npm run build` 会生成技能与工具清单；`npm run assemble-engine` 会把当前平台的 Rust 二进制放进 `bin/` 并写 SHA 清单。发布包冒烟会在 PATH 中没有 Python 的环境下从 tarball 重装并跑完整流程。

## 已知限制

- 依赖 `@deepseek-ai/cordis ~4.1.0`、`@deepseek-ai/dsh-* 0.2.2-rc.5`；与本机 DSH 版本不一致时可能加载失败。
- 面板的写回依赖 `arch serve` 在跑；只读工具不依赖它。
- `arch_fork` 依赖 Shadow Git；`ARCH_SHADOW=off` 时会明确拒绝，而不是假装回退。

## 许可

MIT
