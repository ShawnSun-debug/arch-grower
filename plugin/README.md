# dsh-arch-grower

在 DeepSeek Harness 里驱动 [arch-grower](../) 的插件：注册 `arch_*` 工具，让 agent 直接在对话里推进架构推演，不必切终端。Python 引擎零依赖，插件通过子进程调用项目内嵌的 CLI。

## 安装

```bash
npm install -g dsh-arch-grower
```

随后在 DSH 里启用本插件（插件默认不自动启用）。

## 前置条件

- 本机有 `python`（Windows 上通常是 `python`，可用插件配置 `python` 覆盖）
- 目标项目已经内嵌引擎：项目根目录存在 `.arch/scripts/arch_cli.py`。没有就先在项目里跑 `python -m arch_grower bootstrap`

## 项目定位

插件按以下顺序决定操作哪个项目：

1. 插件配置里的 `projectDir`
2. 环境变量 `ARCH_ROOT`
3. 会话当前工作目录

都没有且当前目录不是 arch-grower 项目时，工具会返回可操作的提示，而不是空结果。

## 工具

| 工具 | 作用 | 写盘 |
| :--- | :--- | :--- |
| `arch_status` | 阶段、节点数、焦点、下一步建议 | 否 |

后续版本陆续加入 `arch_focus`、`arch_facts`、`arch_collapse`、`arch_add_node`，见仓库 `.scratch/dsh-plugin/issues/` 下的工单。

## 配置示例

```yaml
- insert:
    - id: arch-grower
      name: dsh-arch-grower
      config:
        projectDir: D:/github-downloader
        python: python
```

## 已知限制

- 目前只有服务端工具，右侧栏看板面板尚未加入。
- 依赖 `@deepseek-ai/cordis ~4.1.0` 与 `@deepseek-ai/dsh-tools 0.2.2-rc.5`；与本机 DSH 版本不一致时插件可能加载失败。

## 许可

MIT
