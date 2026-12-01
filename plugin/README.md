# dsh-arch-grower

在 DeepSeek Harness 里驱动 [arch-grower](../) 的插件：注册 `arch_*` 工具，让 agent 直接在对话里推进架构推演，并在右侧栏直接看架构图。Python 引擎零依赖，插件通过子进程调用项目内嵌的 CLI。

## 安装

```bash
npm install -g dsh-arch-grower
```

安装后需要重启 DSH，插件才会被加载；插件默认不自动启用。

## 前置条件

- 本机有 `python`（可用插件配置 `python` 覆盖）
- 目标项目已内嵌引擎：项目根目录存在 `.arch/scripts/arch_cli.py`。没有就先在项目里跑 `python -m arch_grower bootstrap`

## 项目定位

插件按顺序决定操作哪个项目：

1. 插件配置里的 `projectDir`
2. 环境变量 `ARCH_ROOT`
3. 会话当前工作目录

都拿不到时，工具会返回可操作的提示，而不是空结果。

## 工具

| 工具 | 作用 | 写盘 |
| :--- | :--- | :--- |
| `arch_status` | 阶段、节点数、焦点、下一步建议 | 否 |
| `arch_focus` | 当前推演焦点：该做什么、能做多少、为什么卡住；可聚焦到节点或子系统 | 否 |
| `arch_facts` | 已核实的外部约束；可按节点过滤、含已取代的旧记录 | 否 |
| `arch_collapse` | 把空洞折叠成实现节点；spec 最多 80 字 | 是 |
| `arch_add_node` | 在流水线上新增节点（默认空洞） | 是 |

写操作的校验（spec 80 字上限、活跃空洞熔断、全局不变式）全部由引擎执行，插件只做必填参数的前置检查，错误原文透传给用户。

## 右侧栏面板

启用后右侧栏出现「架构」标签，内嵌当前项目的看板页面：

- 面板复用 `arch serve` 渲染的同一份看板，因此**看板里的能力它都有**：总图/子系统切换、选中节点看详情、对空洞折叠写回（带版本号冲突校验）。没有第二套实现。
- 没起服务时面板不会白屏，会给出启动命令：

  ```bash
  python .arch/scripts/arch_cli.py serve
  ```

- 服务地址默认 `http://127.0.0.1:8765/`，面板顶部可改，改后记在浏览器本地。

## 性能

工具调用复用同一个常驻 MCP 进程，不再每次新起解释器：

| 调用方式 | 单次 `arch_focus` |
| :--- | :--- |
| 常驻 MCP（默认） | **约 1.5ms** |
| 每次新起 CLI（回退） | 约 148ms |

进程按需启动、崩溃后下次调用自动拉起，插件停用时回收。引擎侧同一轮优化：读命令启动从 146ms 降到 132ms，一次写盘从 423ms 降到 295ms（git 子进程 5 → 1）。

**向下兼容**：项目里没有 `.arch/scripts/arch_mcp.py`（老版本内嵌的引擎）时，插件自动回退到逐次调用 CLI，命令与参数完全一致；`.arch/` 不存在时仍给出原来那条「先在项目根目录初始化」的提示。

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

- 依赖 `@deepseek-ai/cordis ~4.1.0`、`@deepseek-ai/dsh-* 0.2.2-rc.5`；与本机 DSH 版本不一致时可能加载失败。
- 面板的写回依赖 `arch serve` 在跑；只读工具不依赖它。

## 许可

MIT
