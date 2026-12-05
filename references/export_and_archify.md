# 导出与 Archify 的分工

Arch-Grower 的画图链路有两条，职责不重叠。选错会做无用功。

## 先选对链路

| 你想干什么 | 走哪条 | 命令 |
|---|---|---|
| 边推演边看全局、随手折叠空洞、点节点改状态 | **内置看板** | `serve` 或 `export-ui` |
| 出汇报图放进文档 / PR / 幻灯片，要 SVG 或 PNG | **Archify** | `export-ir` 再交给 Archify |
| 画时序图、ERD、类图、时间线、瀑布、生命周期、树 | **Archify** | 同上（当前仅架构图有构造器） |
| 需要视频走查、PR 变更图解、依赖星图 | **Archify** | 同上 |

判断口径：**要「看状态、做决策」用内置看板；要「给外人看结果」用 Archify。**

内置看板承载的是过程状态——待定空洞、迷雾、超级节点、就绪度、契约、事实与墓园。这些语义 Archify 的 IR 里没有对应概念，所以它画不出来。反过来，Archify 的时序图、ERD 这类图型我们本来就没有渲染器。

## `export-ir` 做什么

```
python scripts/arch_cli.py export-ir [--out 路径] [--format archify]
```

- **只读**：不改图、不改 `.arch/`，可以随时重复跑，输出稳定。
- 默认写到 `.arch/archify-ir.json`；`--out` 可指定路径。
- 产物是符合 Archify `architecture.schema.json`（`schema_version=1`）的 JSON。

映射规则（导出时状态如何落进 IR）：

| 我们的字段 | IR 字段 | 说明 |
|---|---|---|
| `status=hole` | `tag=待定`、`emphasis=false` | 未定节点减轻视觉权重 |
| `status=fog` | `tag=迷雾`、`emphasis=false` | |
| `status=solid` | `tag=已定`、`emphasis=true` | 已定的读在前面 |
| `status=super_node` | `tag=子系统`、`emphasis=true` | |
| `node.type` | `componentType` | 七类枚举；`page`→`frontend`，未知→`backend` |
| `impl`（planned/building/built） | `sublabel` | 经 `_node_state` 由 `last_tag` 推导 |
| `stage` / `role` / `spec` | `sublabel` 其余分段 | 超长截断 |
| `edge.contract` | `connection.label` | `TBD` 不导出成文字 |
| `edge.kind=feedback` | `variant=dashed` | 回流边可见 |

## Archify 是可选的

核心引擎对 Archify **零依赖**：全部 stdlib，不引用、不打包、不 import 它。连不连得上都不影响 `export-ui`、`serve` 和其余所有命令。

渲染接缝在 plugin 层 `plugin/src/archify-render.ts`，靠两个环境变量启用：

```
ARCH_RENDERER=archify
ARCH_ARCHIFY_BIN=<archify 安装路径>/bin/archify.mjs
```

行为约定：

- 两个变量任一缺失、指向的文件不存在、或 Node < 18 → 返回 `{skipped: true}`，调用方回落内置看板。**不抛错、不阻塞。**
- 渲染失败也只回报 `ok: false`，绝不 reject。
- Archify 不随插件打包，必须单独装。它自带上百个文件和约 23MB 资源，塞进 wheel 会破坏"零第三方依赖"这条硬约束。
- 真实调用点是 `plugin/src/tools.ts`：`arch_export_ir` 执行成功后自动尝试渲染，结果追加一行路径说明；未启用就静默跳过。

## 两个后端都已实现 export-ir

插件**优先走 Rust 二进制**（`plugin/src/engine.ts`），找不到才回落 Python CLI。因此两条路径都必须实现，否则大部分用户调用不到：

| 后端 | 实现 | 状态 |
|---|---|---|
| Python | `scripts/arch_engine/archify_ir.py` | ✅ architecture + sequence，均过官方校验器（含中文 id） |
| Rust | `rust/src/archify_ir.rs` | ✅ architecture + sequence，均过官方校验器 |

两侧对同一份状态产出**逐字节相同**的 IR（标题、参与者、消息、字段顺序全一致），
由 `rust/tests/archify_ir.rs` 的 fixture 对拍与手工对拍共同守护。默认输出路径一致：
`<state_dir>/archify-<diagram_type>.json`。

迁移经验（别重犯）：

- `slug` 必须只认 ASCII。Python 早期用 `str.isalnum()` 会把中文原样放行，
  Rust 用 `is_ascii_alphanumeric()` 是对的——两边的差异曾导致 IR 被整份拒绝。
- 中文 id 折成同一 slug 后必须去重，否则组件/参与者撞名。
- sequence 不支持自消息（from == to），必须过滤。
- 标题要读 `state.json` 的 `project_root` 取目录名，**不能**用状态目录的父目录
  （那会拿到 `.../<tmp>/` 这种临时目录名）。

## 实测状态与已知边界

以下均在 archify 3.3.4 上实测（2026-12，本机）：

- ✅ **IR 通过官方校验器**：`archify validate architecture ir.json` 返回 `ok: true`
- ✅ **真能出图**：`archify render architecture ir.json out.html` 产出约 930KB 自包含 HTML，节点、副标题、连线均正确呈现
- ✅ CLI 与 MCP（`arch_export_ir`）双入口可用；`ArchifyIrExportTest`（16 例）与 `ArchifyOfficialValidatorTest` 覆盖
- ✅ 官方校验器测试在找不到 archify 时自动 skip，不会阻塞 CI

调用契约（踩过的坑，务必照此）：

- 命令是 `archify render <diagram_type> <input.json> [output.html]`，**全部位置参数**，没有 `--in` / `--out`
- `meta.output` 是必填项：必须是**相对路径**且以 `.html` 结尾，不能是盘符路径
- `emphasis` 是**布尔值**（`true`/`false`），不是字符串
- `change` 是「审阅期前后对照」（`added/modified/removed/unchanged`），**普通图必须省略**。早期把它当进度色用会被校验器直接拒绝

已知边界：

- ⚠️ 目前已实现**架构图**与**时序图**两种。ERD、类图、瀑布图等仍只在 `ARCHIFY_DIAGRAM_TYPES` 里登记，没有构造器
- ⚠️ 不跟随 archify 版本。它迭代快（周更），升级后请重跑一次 `export-ir` + `validate`
- ⚠️ 我们图里的过程语义（就绪度、契约细节、事实/墓园）在 IR 里只有 `tag` / `sublabel` 的降级表达，完整信息仍回到内置看板看

## 时序图（--type sequence）

```
python scripts/arch_cli.py export-ir --type sequence [--out 路径]
```

时序图回答的是「谁在什么顺序上调用谁」，我们的图是组件拓扑。投影依据：

| 我们的 | 时序图字段 | 依据 |
|---|---|---|
| 节点 | `participants` | 横轴顺序取**拓扑序**，即数据流方向左→右 |
| `status` | `participants[].sublabel` | 空洞/迷雾/已定直接标在参与者下面 |
| 边 | `messages` | 纵轴按边的出现顺序推进，`y` 从 160 起每步 +60 |
| `edge.contract` | `messages[].label` | 没写契约时用「节点标签 → 节点标签」兜底，**不暴露内部 id** |
| `edge.kind=feedback/bidirectional` | `variant=return` | 语义是响应/回调，不是新请求 |

约束与边界：

- 少于 2 个节点、或一条边都没有时会**明确报错**，不产出非法 IR
- 同一条边只出现一次（重复连接会被去重）
- ⚠️ 这是一次**投影**，不是还原：我们的图没有真实调用时序信息，纵轴顺序只反映边的声明顺序。要表达精确的调用序列，得先在图上把边按需要的顺序连好

## 什么时候不该用它

- 想用它替换内置看板——会丢掉全部过程状态语义
- 想让它回写图——它只读
- 图还没稳定就想出成品图——空洞和迷雾的阶段，内置看板才是对的工具
