# 用 Rust 全量重写底层后端（去掉 Python 运行时依赖）

> 状态：P0 进行中。本文是设计稿与验收契约，不是宣传材料。
> 动机：每台新电脑都要先装 Python 3.10+；插件/面板启动还要 spawn 解释器。
> 目标产物：单文件静态二进制 `arch-grower`（Windows/macOS/Linux），同时承担 CLI、MCP stdio 服务端、本地看板服务与 `export-ui`。

## 判定标准（这次做不做、做完了没有）

**开工判定（已满足）**

- 本机 `cargo` 可用、crates.io 可达、能链接出可执行文件：已实测 `cargo build --release` 通过。
- 现有引擎无第三方 Python 依赖（stdlib only），语义边界可枚举：已核，8,614 行。

**逐阶段完成判定（全部可观测）**

| 阶段 | 判定 |
| :--- | :--- |
| P0 状态层 | 真实 Python 写出的 `graph.json` / `records.json`，Rust 读入再写出后**字节完全相同**（含键顺序、缩进、结尾换行、非 ASCII 原样） |
| P1 只读视图 | `status` / `focus` / `export-ui` 在 20 份 fixtures 上与 Python 输出**结构相等**（canonical JSON），差异为 0；看板截图同一状态逐像素一致 |
| P2 写路径 | 500 步随机操作 × 50 种子，终态 canonical 相等且 `rev` 序列一致；不变式 I1–I11 每条都有对应用例 |
| P3 接口层 | 现有 20 个插件测试指向 Rust 二进制全过；MCP `tools/list` 的 schema 与 Python 版逐字段相等 |
| P4 分发 | 零 Python 环境（PATH 里删掉 python）下：面板能起、能折叠、能导出；二进制 < 8MB，冷启动 < 50ms |
| P5 切换 | 默认走 Rust 一个发布周期无回归，再删 Python 实现 |

**放弃判定**：若 P1 的结构相等率 < 95% 且 2 周内无法收敛，回退到「PyInstaller 打包」方案（用户仍不见 Python，但保留 Python 语义）。

## 进度

- **P0（完成）**：`state` 保序 JSON、原子写、状态目录解析；真实状态文件读写逐字节一致；`roundtrip` 自检。
- **P1（进行中）**：
  - 完成 `status`：4 份 fixture（流水线/富状态/环形/星形）与 Python 输出 0 差异。
  - 完成 `focus`：4 份 fixture + `--node` 变体逐行一致（含双向边上/下游展开、候选按距离与 id 排序、未决词标记）。
  - 完成 `export-ui`：4 份 fixture 的 payload 与整页 HTML 逐字节一致（时间戳归一化）；`<script id="arch-data">` 的 Python 兼容序列化已复刻。
  - 完成 `serve` 只读路由：`GET /`、`/api/data`、`/api/rev`；POST 返回 501 并说明写接口待 P2。
  - 待办：超级节点的骨架/子系统 payload；`generated_at` 目前用 UTC（Python 用本地时间），对拍时归一化，进 P2 前改成真实本地时间。
- **P2（进行中）**：
  - 完成 `collapse`：字段写入顺序、`step+1`、`rev+1`、原子写、影子快照（`git commit` + 直接写 tag ref）、回执文案 + 焦点，与 Python 逐字节/逐行一致。
  - 完成 `connect` / `disconnect`：边类型校验、回流边开关、重复/自环错误文案、双向边合并（`members` / `auto_contract` / 契约合并）、删除后重新合并，成功与错误路径均与 Python 对拍一致。
  - 焦点候选修正：推荐节点（`_next_focus_hole`，含 star/ring/pipeline 三套规则）稳定置顶，补「与焦点不连通 / spec 为空 / 阻塞待办」标注；看板 payload 的 `next_focus` 复用同一实现。
  - 完成 `add-node`：空洞上限（preset 4/5）、fog 不占额、重复 id / 节点不存在 / 自环 / 两端同一个节点错误文案、只挂单端与两端劈边（成员与契约继承、`members` 合并），成功与错误路径均与 Python 对拍一致。
  - CLI 参数面对齐 Python：`add-node --node`、作用域统一 `--in`；`collapse` 补齐 `--type / --in-contract / --out-contract`。
  - 完成不变式校验（I1–I11）：递归容器、`ARCH_INVARIANTS=off|warn|strict`、严格模式拒绝写入且报错文案与 Python 一致；合法 fixture 零违规，重复 id / 自环 / 悬空端点三类坏图对拍一致。
  - 完成记录写路径基础设施：纯 Rust SHA-256、三份 markdown 渲染（事实/墓志/待办）、两阶段保存（旧摘要 json → md → 新摘要 json）、md 写盘按 LF，摘要按字节算。
  - 完成 `open add` / `open resolve`：必填 kind/owner 校验、作用域归一（global / 节点 id）、编号递增、登记即写空 resolution/resolved_at、重复解决与不存在编号的文案，并与 Python 逐字节对拍（records.json + 三份 md + 输出 + 快照 tag）。
  - 完成 `verify` / `graveyard add`：事实沉淀（来源、多作用域、取代链）、被取代事实单列小节、墓志 advanced 模式校验与 `grave-*` 快照；输出与四份落盘文件均与 Python 逐字节一致。
  - 完成 `config`（视图 / mode / preset / max_active_holes / allow_feedback，规范键序重建 + records 上限联动 + `config` 标签）与只读查询 `facts`、`facts --all`、`open list`、`open list --all`。
  - 完成 `init`：pipeline/ring/star 三套骨架、standard/lean/agent/platform 四套预设、SEED/config/records/grounding/state/.gitignore 与影子首快照，五种组合与 Python 逐字节一致（stdout 即焦点视图）。
  - 完成 `deactivate` / `activate` / `commit-node` / `reset-node` / `apply-receipt` / `sync-manual`：旁路缝合、焦点重连、回执与墓志写路径；17 个用例、85 个状态文件字节一致（focus 段 5 处差异待修，见下）。
  - 完成 `config` / `facts` / `open list` 与 `set-edge-contract` / `set-node-state`；新增测试 36→53。
  - **MCP stdio 服务端**：`arch-grower mcp` 提供 34 个工具的 `tools/list`（schema 由 Python 版 `TOOLS` 直接导出内嵌，逐字段一致）与 `tools/call` 转发；未移植工具返回 `[NOT_PORTED]`。插件已改为优先调用二进制（配置 `engineBinary` → `ARCH_GROWER_BIN` → `<state>/scripts/arch-grower.exe`），找不到再回退 Python 脚本；插件 22 个测试全绿。
  - 完成 `focus` 对拍收尾：`fog_backlog` 改收整个作用域并只输出 `id`/`label`；相关记录补全「另有 N 条…未展开」四类汇总；`compact_node` 改为保留节点原键序（修正 role 在前/在后随来源变化的差异）。`tests/lifecycle.rs` 的 `FOCUS_PARITY` 已打开，17 个生命周期用例整段 stdout 与 Python 逐字节一致。
  - 完成测试日期接缝：`records::today()` 支持 `ARCH_TODAY`，records / verify / lifecycle 的固定日期 golden 不再随系统时钟漂移；全量 53 个 Rust 测试通过。
  - 完成记录类命令：`rescope` / `legacy list|show|resolve` / `ground` / `migrate-records`（含旧 md 切块、幂等导入与 legacy 渲染）/ `export-task`（含 `refs.py` 的 Markdown/JSON 引用解析、阻塞项与引用预算）。8 个新对拍用例覆盖 stdout、records.json、三份 md、grounding.json，以及 export-task 的阻塞、引用预算、global 预算和未迁移分支；MCP 对应工具已转正，advanced 命令的 CLI 拒绝文案与 Python 一致；全量 61 个 Rust 测试通过。
  - 待办：`patch` 依赖 GraphTx 批量原语，单独任务；`meta` / `fold` / `promote` / `unfold` / `doctor` / `fork` 尚未移植；export-task 的 `--in` 子系统作用域要等 subsystem 打通；其余未移植 MCP 工具仍是 `[NOT_PORTED]`。
- **P2 起**：`kernel`/`invariants`/`*_ops` 与写接口。

## 非目标

- 不改数据格式、不引入 Rust 独有字段；老项目必须原样可读。
- 不改看板前端（模板是纯 HTML/JS，原样复用）。
- 不重写技能文档的**内容**，只改其中「`python .arch/scripts/arch_cli.py`」这类调用写法。
- 首版不追求 gix（纯 Rust git）替换 `git` 子进程，先保持行为一致。

## 架构

单个 crate `arch-grower`，一个二进制，子命令分流：

```
arch-grower <命令> ...        # 与现 CLI 命令面一致（status/focus/collapse/...）
arch-grower mcp [--root DIR]  # JSON-RPC over stdio，替换 arch_mcp.py
arch-grower serve [--port N]  # 本地看板 HTTP，替换 serve.py
```

模块划分（对应现有 Python 文件，便于逐块对拍）：

| Rust 模块 | 对应 Python | 说明 |
| :--- | :--- | :--- |
| `state` | `common.py` | 状态目录解析、保序 JSON 读写、原子写、锁 |
| `model` | `graph.py` 的视图函数 | 节点/边/记录的类型化访问器（底层仍是 `serde_json::Value`） |
| `kernel` | `kernel.py` | `GraphTx`：草稿 → 校验 → 提交，`rev` 递增 |
| `invariants` | `invariants.py` | I1–I11 |
| `ops::{graph,record,fold,patch}` | 同名 `*_ops.py` | 各命令实现 |
| `views` | `views.py` | `status`/`focus` 等只读输出 |
| `records_ops` | `record_ops.py` / `migration.py` / `views.py::op_export_task` | `rescope` / `legacy` / `ground` / `migrate-records` / `export-task` |
| `refs` | `refs.py` | Markdown 章节与 JSON 指针引用解析 |
| `shadow` | `common.py` 的影子 git 部分 | 首版仍 spawn `git`，接口留好以便换 gix |
| `cli` | `arch_cli.py` | 参数解析（手写，对齐 argparse 的宽松风格） |
| `mcp` | `arch_mcp.py` | 工具 schema 与现有 `tools/list` 逐字段一致 |
| `serve`/`dashboard` | `serve.py`/`dashboard.py` | 复用现有 HTML 模板 |

**关键决策：状态用保序 JSON，不用严格 struct。** 引擎本来就是 dict + 默认值；严格结构体会在读旧数据时丢未知字段，这正是最危险的一类不兼容。`serde_json` 开 `preserve_order`，写回时保留原键序，等价于 Python dict 的插入顺序语义。

## 对拍方法（这是这个项目的主线，不是附属工作）

1. **golden fixtures**：用 Python 引擎跑一组脚本化场景（初始化、折叠、连边、失效、迁移旧格式……），把状态目录与 CLI stdout/stderr 一起存成 fixtures。
2. **结构对拍**：两边输出做 canonical 化（递归排序键、统一数字表示）后比较，作为硬门。
3. **字节对拍**：仅在状态文件上启用，用来抓格式化漂移（缩进、尾换行、Unicode 转义）。
4. **随机序列**：固定种子生成操作序列，逐步比较 `rev` 与终态，覆盖顺序相关 bug。
5. **看板对拍**：同一 fixture 分别由两边 `export-ui`，用 headless 截图比对。

## 分阶段计划

- **P0 状态层**（本阶段）：目录解析、读写、原子写、字节保真测试。产物：`rust/` crate + `roundtrip` 自检命令。
- **P1 只读**：`model` + `views` 的 `status`/`focus`，再 `export-ui` 与 `serve`。此时可做到「看板零 Python」。
- **P2 写路径**：`kernel` + `invariants` + 四个 `*_ops`，对拍 + 随机序列。
- **P3 接口**：`cli` 全命令 + `mcp`，跑插件测试与技能文档里的命令面。
- **P4 分发**：插件优先找二进制、回退 Python；技能包改为分发二进制；三平台构建。
- **P5 切换**：默认 Rust，保留 Python 一版，再删。

## 风险与对策

| 风险 | 对策 |
| :--- | :--- |
| 错误文案被测试/文档引用 | 把文案收进常量表，与 Python 逐条对照 |
| 老数据迁移逻辑遗漏 | `migration.py` 逐分支移植 + 老版本 fixtures |
| Windows 路径/大小写差异 | `state` 层统一规范化，复用现有规则（小写 + 正斜杠） |
| 原生模块在 DSH 里不可加载 | 首版走 spawn 二进制，napi-rs 作为可选优化，不阻塞主线 |
| 双实现期两边漂移 | 切换前冻结 Python 端（只修 bug 不加功能） |

## 工作量

P0 约 2 天，P1 约 5 天，P2 约 8 天，P3 约 4 天，P4 约 3 天。合计约 3–4 周（集中投入）。
