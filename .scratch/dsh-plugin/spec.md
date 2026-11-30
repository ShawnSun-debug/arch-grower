# Spec：把 arch-grower 做成 DSH 插件并发布到 npm

状态：待发布到 issue tracker（用户配置 tracker 后推送）。本地暂存于 `.scratch/dsh-plugin/`。

## Problem Statement

用户要在 DeepSeek Harness 里驱动架构推演，但目前只能切到终端敲 `python .arch/scripts/arch_cli.py <命令>`，或者起一个独立的 `arch serve` 再切浏览器看板。在 DSH 里对话时，agent 与用户都没有直接可用的工具入口，看图还要离开对话窗口。

结果是：arch-grower 的能力已经齐全，却卡在「不在用户工作的地方」。用户希望：在 DSH 里就能让 agent 推进架构、直接看到图、并且能在面板里做最基本的写回。

## Solution

发布一个 DSH 插件 npm 包（cordis 插件形态），装到本机 DSH 后：

- 在 DSH 里注册一组 `arch_*` 工具，agent 可以直接推进架构，无需用户切终端；
- 在右侧栏注册「架构」面板，直接展示当前项目的架构图（复用现有看板渲染），支持总图/子系统切换；
- 面板里可以对空洞做折叠写回，沿用现有的版本号冲突保护；
- Python 引擎一行不改，插件通过子进程调用既有 CLI，零第三方 Python 依赖的约束继续成立。

## User Stories

1. 作为 DSH 用户，我想在对话里直接让 agent 初始化架构，这样我不用切终端敲命令
2. 作为 DSH 用户，我想让 agent 查询当前焦点，这样我能随时知道下一步该做什么
3. 作为 DSH 用户，我想让 agent 把某个空洞折叠成实现节点，这样推演不必中断去开终端
4. 作为 DSH 用户，我想在右侧栏直接看到架构图，这样我不用另开浏览器标签
5. 作为 DSH 用户，我想在看板里切换总图与子系统，这样大图也能按层看
6. 作为 DSH 用户，我想在看板里折叠空洞，这样看到问题能就地修
7. 作为 DSH 用户，我想在视图过期时得到明确提示，这样多标签页下不会静默覆盖别人的改动
8. 作为 DSH 用户，我想在插件未配置项目路径时得到可操作的报错，这样我知道该设置哪个环境变量
9. 作为 DSH 用户，我想在没跑 `arch serve` 时面板给出启动提示，而不是白屏
10. 作为 DSH 用户，我想工具失败时看到引擎原文，这样我能按提示修正参数
11. 作为 DSH 用户，我想 spec 超过 80 字时被明确拒绝，这样图上的描述保持可读
12. 作为 DSH 用户，我想插件面板跟随 DSH 的深浅色主题，这样视觉不割裂
13. 作为 DSH 用户，我想插件提供中英文界面文案，这样跟 DSH 的语言设置一致
14. 作为插件维护者，我想一次 `npm publish` 就能发布，这样版本节奏可控
15. 作为插件维护者，我想 peerDependencies 与本机 DSH 版本对齐，这样装不上时能立刻看出来
16. 作为插件维护者，我想工具层与 CLI 通过一个可替换的 runner 交互，这样能用假 runner 做单测
17. 作为插件维护者，我想面板的写回复用 `/api/collapse` 已有的 rev 校验，这样不必在插件里重造并发控制
18. 作为插件维护者，我想发布前用 `npm pack` 校验产物内容，这样不会把源码或测试打进包里
19. 作为 DSH 用户，我想在没有看板服务时也能看到静态图，这样至少能先看图再决定是否启动服务
20. 作为插件维护者，我想插件默认关闭、显式启用后才注册工具，这样不会影响不使用它的用户

## Implementation Decisions

**插件包形态**
- 独立 npm 包，位于仓库 `plugin/` 目录，自带 `package.json`/`tsconfig`，与 Python 引擎解耦；Python 侧的「零第三方依赖」约束不受影响。
- 服务端入口导出 `name`、`inject`、`apply(ctx, config)`，`inject` 至少包含 `tools`；客户端入口导出 `inject`（`slots`、`locale`、`sidebarRightTabs`、`connection`）与 `apply(ctx)`。
- `dsh.bundle.patch` 指向 `cordis.patch.yml`，用 `insert` 按包名挂载；插件默认不自动启用，由用户显式开启。

**版本与依赖**
- peerDependencies 对齐本机 DSH 的 `0.2.2-rc.5`（该版本已在 registry 验证存在），而不是官方样例里的 `0.2.3-alpha.1`。
- 构建用与官方插件一致的 tsdown + TypeScript，产物落在 `lib/`。

**工具层**
- 工具集合首期：`arch_status`、`arch_focus`、`arch_facts`（只读）与 `arch_collapse`、`arch_add_node`（写）。
- 每个工具通过一个**可注入的 runner** 调用 `python <project>/.arch/scripts/arch_cli.py <cmd>`；runner 是唯一的对外接缝，测试用假 runner 替换。
- 项目目录解析顺序：显式配置 > `ARCH_ROOT` 环境变量 > 会话 cwd；都拿不到时返回可操作的错误（告诉用户设置哪个）。
- 引擎抛错时把原文透传给用户（含 80 字上限提示），不吞栈、不改写措辞。
- 写工具必须携带面板当前 `rev`，与服务端 `/api/collapse` 的乐观并发语义保持一致；冲突时把「视图已过期」原文回给用户。

**面板层**
- 右侧栏新增「架构」标签页，内容优先内嵌 `arch serve` 的页面（iframe）；未检测到服务时显示启动命令与「用静态图代替」按钮。
- 面板内折叠复用既有 `POST /api/collapse`，不新增写接口。
- 面板跟随 DSH 主题，文案走 locale 字典（中/英）。

**发布**
- `package.json` 设置 `files` 白名单（`lib/`、`cordis.patch.yml`、README、LICENSE），`npm pack` 产物需人工核对。
- 发布前跑 `npm publish --dry-run` 校验；实际发布由本会话执行。

## Testing Decisions

- 好的测试只断言对外行为：给定输入，工具返回的文本/错误是否可操作；不测内部函数如何拆分。
- **唯一接缝：CLI runner。** 纯函数（项目目录解析、参数映射、错误包装）在 runner 之上测试；不 mock 子进程细节。
- 面板层只测纯逻辑（payload→视图状态映射、主题/语言装配），不做浏览器快照；视觉验收由人工确认。
- 先例：Python 侧 `tests/test_mcp_e2e.py` 用真实子进程验证协议边界，插件侧对应的是「真实 CLI 跑一次只读工具」的冒烟测试。
- 服务端插件启用后能列出工具（DSH 侧集成冒烟），作为 ticket 1 的验收。

## Out of Scope

- 不改 Python 引擎、不改 MCP 服务端；插件不引入第二条 MCP 通道。
- 不做多用户、远程项目、云端托管。
- 不做看板其余结构编辑（连边/加节点/unfold 仍走 CLI）。
- 不提交到 DSH 官方插件市场，仅发布 npm 包。
- 不做 Windows 之外的平台验证（本机为 Windows）。

## Further Notes

- 已核实：`@deepseek-ai/dsh-tools@0.2.2-rc.5` 可从 registry 下载；官方插件源码随包发布（`exports["./src/*"]`），可直接当模板阅读。
- 未核实：本机 `npm view` 子命令行为异常（打印 usage），`npm install` 与 `npm publish` 是否可用要靠 ticket 1 首次安装验证；若不可用，需先修 npm 环境，这会给后续所有 ticket 设卡。
- 插件名与 scope 需用户确认（占位 `@deepseek-ai/dsh-arch-grower` 不可用，需自有 scope）。
