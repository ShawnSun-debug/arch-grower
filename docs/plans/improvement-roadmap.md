# arch-grower 改进路线图

> 基线：`ShawnSun-debug/arch-grower` main（上游 `Tobi1chi/arch-grower`）
> 实测环境：Windows，Python 3.13.17，git 2.56.0，未安装 uv
> 日期：2026-11-29

## 0. 这份文档怎么来的

四路只读审查 + 本机实测，证据分三级：

| 标记 | 含义 |
| :--- | :--- |
| **实测** | 本次在本机跑过，能给出退出码/输出/耗时 |
| **查证** | 读到具体代码位置（`file:line`），逻辑链完整 |
| **推断** | 由前两者推导，未直接验证 |

工作副本在 `D:\Arch-Grower`。因为 `git clone` 到 github.com 间歇性失败（`curl 28`），代码是用 Node fetch 从 `codeload` 拉 tarball 再 `git init` 得到的——**当前 Git 历史只有一个合成提交，不是真实上游历史**。网络恢复后需要重新 `git fetch` 才能对齐。

---

## 1. 基线实测数据

### 1.1 单条命令延迟（**实测**）

| 命令 | 耗时 | 说明 |
| :--- | ---: | :--- |
| `init` | 1856 ms | 含创建 shadow git 仓库 |
| `focus`（只读） | 161 ms | 不写盘，仍然 161ms |
| `export-ui`（只读） | 166 ms | 产出 109 KB HTML |
| 写命令 | 400 ms+ | 160ms 基线 + 每次 1~4 个 git 子进程 |

根因拆分（**实测**）：

- `arch_engine` 整包导入：**116 ms**（`python -X importtime`，`fold_ops` 38ms + `graph_ops` 13ms + `kernel` 33ms）
- 单次 `git` 调用：**80 ms**（Windows，含进程启动）
- 单次 Python 解释器启动：**40 ms**

也就是说：**只读命令完全不需要的模块（`fold_ops`/`patch_ops`）占了近 1/3 的启动时间；而每次写盘都要 fork 一个 git。**

### 1.2 测试套件耗时（**实测**）

| 模块 | 用例数 | 耗时 | 单例 |
| :--- | ---: | ---: | ---: |
| `test_invariants.py` | 23 | 4.1 s | 0.18 s |
| `test_kernel.py` | 16 | **116.2 s** | **7.3 s** |
| `test_patch.py` | 10 | 36.0 s | 3.6 s |
| `test_arch_cli.py` | 128 | **>25 min 未完成**（已终止） | — |

`test_arch_cli` 的进程 CPU 只用了 32 秒却挂了半小时：它不是算得慢，是**阻塞在子进程等待**。这与 1.1 的「每个写操作 fork 一个 git」完全吻合。

> 结论：**177 个测试在 Windows 上无法作为日常反馈回路使用**。这不是测试写得不好，是架构副作用。

**已修复（2026-11-29）**：新增 `ARCH_SHADOW=off`，每次写盘不再 spawn 6 个 git 进程。全量 177 例现在 **43.2 秒全绿**——这个数字可以当日常反馈回路用了。默认行为不变（`ARCH_SHADOW` 缺省为 on，快照照常生成）。

### 1.3 已确认的健康面（不要重复改）

- `docs/plans/graph-kernel-refactor.md` 的图内核重构（`GraphTx` + `Container` + 不变式 + `patch`）已完成，176 测试 + 300 seeds 模糊测试在 Linux 侧全绿。
- 看板 JSON 注入**是安全的**：`dashboard.py:99-105` 对 `<>=&` 做了 `\uXXXX` 转义，模板用 `textContent` + `JSON.parse`，全文 `innerHTML` 出现 0 次。
- 错误文案整体质量高，例如空洞熔断会给出「必须先 collapse 收敛现有空洞，或设为 status='fog'」这种可操作指令。

---

## 2. P0 · 数据安全与一致性（会丢东西 / 会骗人）

| 编号 | 问题 | 证据 | 建议 | 量 |
| :--- | :--- | :--- | :--- | :-- |
| **R1** | **`fork` 静默回滚用户源码**。**实测**：`src/impl.py` 从 `v2` 被改回 `v1`，`rc=0`，输出只说「已成功安全回滚…（已保留所有避坑记录与项目预设）」，**从未提及源码被改** | `graph_ops.py:513`、`common.py:293-308` | **已完成**：回滚前后逐字节比对已绑定源码，输出列出真正被改写的文件；新增回归测试 `test_fork_reports_rewritten_source_files` | 已完成 |
| **R2** | **写盘非原子**。单次 `write_text`，`records.json` 与 3 个 md 分 4 次写；中断即留下截断 JSON，之后所有命令 `JSONDecodeError` 裸栈 | `common.py:358-363`、`records.py:111-114` | **已完成**：`_atomic_write`（临时文件 + `os.replace`），graph/config/records 与生成的 md 全部走它；新增 `AtomicWriteTest` | 已完成 |
| **R3** | **warn 模式把坏图写盘并打快照**。**实测**注入 I3 自环：stderr 打印 `[GraphInvariant:I3]…(error)` 但 `rc=0`，`step=2`，自环持久化，还生成了快照 | `invariants.py:207-226`、`kernel.py:578-586` | **已完成**：默认值翻成 `strict`（未知取值也回落到 strict，失败方向关）。报错信息改为指向 `arch doctor` 并说明 `ARCH_INVARIANTS=warn` 是显式逃生阀。`references/advanced.md`、`graph-kernel-refactor.md` 里「默认 warn」的说法同步更正 | 已完成 |
| **R4** | **没有 `arch doctor`**。它是「warn → strict」和「I8/I11 升级为硬错误」的唯一前置，计划文档风险表里提过但没实现 | `docs/plans/graph-kernel-refactor.md:224` | **已完成**：`arch doctor`（只读）输出三段——图不变式违规 + 每条对应的修复命令、指向已不存在节点/阶段的记录作用域、运行环境（git / 影子快照 / 内嵌引擎版本漂移）。basic 模式可用，CLI 与 MCP `arch_doctor` 同面；顺带补齐 CLI 对 `ARCH_ROOT` 的支持（此前只有 MCP 认）。`--fix` 见 §10（已完成） | 已完成 |
| **R5** | **`commit-node` 不校验文件存在**。**实测** `--file-path src/does_not_exist.py` 返回 `rc=0`，节点记 `built`，快照里没有该文件 | `graph.py:801-803`、`common.py:326-329` | **已完成**：不存在或指向目录一律拒写，回显解析后的绝对路径；校验在 `tx.bump()` 之前，拒绝时图、快照、`impl` 全都不动。真实文件照常锚定 | 已完成 |
| **R6** | **图与 records 无引用完整性**。**实测** `patch remove_node b` 后 `fact.scope` 仍是 `["b"]`；`facts --node b` 报"节点不存在"，`status` 不提示 | `invariants.py:74-199`、`patch_ops.py:98-106` | **已完成**：`patch remove_node` 后立即点名列出作用域仍指向该节点的记录，并给出 `arch rescope` / `--supersedes` 两条出路；`doctor` 的孤儿作用域检查覆盖事后排查。**没有做成拒绝删除**：仓库里没有删除事实的命令，拒绝会让调用方无路可走 | 已完成 |
| **R7** | **`fork`/`commit` 的一致性窗口**：`commit` 顺序是「校验 → 附属文件 → 写图 → 快照」，快照失败发生在写图**之后**，无 tag 对应新状态；`before_write` 无补偿 | `kernel.py:commit` | **已完成**：顺序改为「校验 → 写图 → 附属文件 → 快照」，写图前先抓住旧字节，之后任一步失败都把图退回原样。**实测** PATH 清空使 git 不可用：`rc=1`、graph.json 哈希未变、节点仍是 hole，且报错给出重试与 `ARCH_SHADOW=off` 两条出路。**残留窗口**：记录是多文件逐个原子写，那半个窗口只是收窄、未关闭（已在 docstring 里写明） | 已完成 |

---

## 3. P1 · 平台可用性（在你的机器上就会崩）

| 编号 | 问题 | 证据 | 建议 | 量 |
| :--- | :--- | :--- | :--- | :-- |
| **G1** | **stdout 被管道接管时中文/emoji 崩溃**。**实测** `graveyard add` 抛 `UnicodeEncodeError: 'gbk' codec can't encode '\u274c'`；项目一旦有墓志，`focus --node` 同样崩。而 agent 调 CLI 恰恰总是走管道 | `arch_cli.py:378`、`:300`、`records.py:233` | **已完成**：CLI 在非 TTY 时切 UTF-8（交互控制台不受影响），新增 2 个子进程管道回归测试 `StdioEncodingTest` | 已完成 |
| **G2** | **MCP 中文 `seed` 失败**。**实测** `arch_init {"seed":"中文种子测试"}` 返回 `Internal Error: 'utf-8' codec can't encode character '\udcad'… surrogates not allowed`，且不落盘 | `arch_mcp.py:808`、`:791` | **已完成**：`serve_stdio` 入口三个流统一 UTF-8，中文 seed 实测正确落盘 | 已完成 |
| **G3** | **git 是硬依赖但无预检**。PATH 去掉 git 后 `init` 抛裸 `FileNotFoundError: [WinError 2]` traceback，不是 `ArchEngineError` 的 JIT 文案 | `common.py:258-264` | **部分完成**：`arch doctor` 已报告 git 是否可用；`init` 本身仍会抛裸 traceback | 待续 |
| **G4** | **CLI 不认 `ARCH_ROOT`**，只认 cwd（`ARCH_DIR = Path(".arch")` 相对 cwd）；只有 MCP 读了 `ARCH_ROOT` 且是 `os.chdir`，无存在性校验 | `common.py:13`、`arch_mcp.py:26-28` | **部分完成**：CLI 已支持 `ARCH_ROOT`（与 MCP 同语义）；目录存在性校验与文档说明仍未做 | 待续 |
| **G5** | 文档命令在 Windows 常用 `python3`（多数官方安装只有 `python` / `py -3`） | `README.md:268`、`:281`、`:297`、`:302`、`SKILL.md:50`、`:55` | **部分完成**：`SKILL.md`（仓库版 + 已安装版）已全部改为 `python`；`README.md` 四处仍是 `python3` | 待续 |
| **G6** | **空洞熔断默认值 = 初始骨架空洞数**。`init` 生成 3 个空洞，`max_active_holes` 默认也是 3，于是新项目**第一条 `add-node` 必被拒**（**实测**） | `graph_ops.py:412-416`、`graph.py:709` | **已完成**：上限统一为「骨架 3 + 1」——standard/lean/agent 4、platform 5，`MAX_ACTIVE_HOLES` 成为唯一常量（四处硬编码的 `3` 兜底也已收敛）。熔断文案改为「当前 N / 上限 M（preset X）」并给出 collapse / fog / `config --max-active-holes` 三条出路。**实测**新项目首条 `add-node` 通过，第二条正确熔断 | 已完成 |

---

## 4. P2 · MCP 协议健壮性（29KB→41KB 手写 JSON-RPC）

| 编号 | 问题 | 证据 | 建议 | 量 |
| :--- | :--- | :--- | :--- | :-- |
| **M1** | **坏 JSON 帧静默丢弃**。**实测** 8 个请求只回 7 个，坏帧没有 `-32700` 响应 → 客户端永久等待 | `arch_mcp.py:812-815` | **已完成**：坏帧回 -32700（id 为 null），不再静默丢弃；新增 `McpProtocolTest` | 已完成 |
| **M2** | **没有 `ping`**。**实测** 返回 `-32601 Method not found: ping`，而 MCP 要求 ping 返回空结果 → 客户端健康检查可能判死 | `arch_mcp.py:867-868` | **已完成**：`ping` 返回空 result，不再落到 -32601 | 已完成 |
| **M3** | **缺参报错不可用**。**实测** 缺 `label` 时返回 `Internal Error: 'label'`（KeyError 的 repr），没有工具名、没有必填项 | `arch_mcp.py:859-866`、`:606-618` | **已完成**：`inputSchema.required` 本来就在，只是派发时没用。现在派发前预校验，报「工具 X 缺少必填参数：a, b」并列出全部必填项。实测 `arch_collapse` 只给 `node_id` → 明确点出 `label, spec` | 已完成 |
| **M4** | **`inputSchema` 必填项不全**：`arch_open` 只 required `action`（add 还需 question/kind/owner）；`commit_node` 只 required `node_id`（实际需要 file_path） | `arch_mcp.py:353-370`、`:494-508` | **已完成（复核结论与原判断相反）**：两条指控实测都不成立——`op_open_add` 已校验 kind/owner 与空问题，`arch_commit_node` 缺文件时明确报「至少需要一个 --file-path」，不会静默写脏数据。真正的不一致是**反方向**：`arch_open`/`arch_legacy` 把有默认值的 `action` 声明成必填，客户端被迫传无用参数，已改为 `required: []`。条件式必填不做 `oneOf`——引擎运行期已有明确错误，加 `oneOf` 只会让不支持它的客户端更难用。新增常驻 AST 双向一致性测试（覆盖全部 33 个工具）：读了没声明会让报错退化成 `Internal Error`，声明了却有默认值是自相矛盾 | 已完成 |
| **M5** | **错误文本泄漏 CLI 语法**：MCP 调用者被告知用 `--file-path`、`arch config --mode advanced`，这些在 MCP 里跑不通 | `graph_ops.py:446`、`:402`、`arch_mcp.py:851-858` | **已完成**：没有逐条改 30 处提示（手改必漂移），而是在 MCP 边界翻译——错误文本同时含 `arch …` 与 `--` 时自动附一行「把 `arch <命令>` 换成 `arch_<命令>`、`--flag value` 换成下划线字段」。实测 `allow_feedback=false` 下的反馈边报错已带上该说明；纯中文错误不加料 | 已完成 |
| **M6** | **配置文件损坏 → 整个 MCP 进程死**。**实测** `config.json=[]` 时第一帧 `tools/list` 无响应、进程 `rc=1`。根因比"没包 try"更窄：`_project_mode` 只捕 `ValueError`（解析失败），而 `[]` 是**合法 JSON**，`raw.get` 抛 `AttributeError` 后直接冲出 `serve_stdio` 的 `for` | `arch_mcp.py:883`、`:888`、`common.py:204-213` | **已完成**：`_read_config_raw` 永不抛且保证返回 dict（供 `tools/list` 用）；`_load_config` 改抛可操作错误（点明是顶层类型问题 + 删除即可回落默认）；`_load_config_if_any` 不再吞掉损坏（写入按项目配置校验，不再静默按默认值）；`tools/list`/`mode_before`/非对象帧各自兜底。`arch doctor` 新增「配置：损坏」体检。实测损坏后连发两帧仍全部应答 | 已完成 |
| **M7** | **warn 告警在 MCP 下不可见**（只进 stderr，不进 tool result）→ 「先观察一个版本」实际观察不到 | `invariants.py:232`、`views.py:op_focus/op_status` | **已完成**：`focus` 与 `status` 现在都带一行违例摘要（硬错误/软告警分计 + `arch doctor` 指引 + 当前模式的含义），`ARCH_INVARIANTS=off` 时静默。**实测** warn 模式下带自环的图，MCP 调 `arch_focus` 返回的**第一行**就是「⚠ 图结构有 1 条违例…」，而 stderr 为空——正是原先拿不到的那条信息。`focus` 用薄包装实现，避免为加一行提示去改它的三条返回路径 | 已完成 |
| **M8** | **输出无截断/分页**：单个 text blob，`tools/list` 无 cursor | `arch_mcp.py:_tools_for_mode` | **已实测，判定不成立，不做**：`tools/list` 33 个工具共 16579 字符（单工具最大 1024）；40 条记录时 `facts --all` 2369、`open list` 2200、`status` 409 字符。为 2KB 级输出实现 cursor 分页是纯开销。真正的体积风险（`focus` 切片、`export-task` 引用内联）早已由字符预算与 C7 的空字段省略覆盖 | 已核销 |
| **M9** | **无帧长上限**：超长行走整行读入；stdin 非法 UTF-8 → `UnicodeDecodeError`；stdout `BrokenPipe` 未捕获 | `arch_mcp.py:_serve_frames`、`:serve_stdio` | **已完成**：① `MAX_FRAME_CHARS = 4M`，超长帧回 `-32600` 并丢弃到行尾重同步（**实测** 5MB 帧从"照单全收"变为明确拒绝）；② 断连静默退出——**实测** 客户端关管道原来是 `rc=120` + 13 行 traceback，现在 `rc=0`、stderr 为空。注意 Windows 抛的是 `OSError(EINVAL)` 而非 `BrokenPipeError`，两者都要接。③ **非法 UTF-8 早已不成立**：`_configure_stdio` 的 `errors="replace"` 让它变成 `-32700`，实测 `rc=0`。为此还发现 `_project_mode` 之外没有别的地方会因输入崩掉 | 已完成 |

---

## 5. P3 · 反馈回路与工程化

| 编号 | 问题 | 证据 | 建议 | 量 |
| :--- | :--- | :--- | :--- | :-- |
| **T1** | **测试套件不可用**（见 1.2）。根因是每个写操作 spawn git | `common.py:253-264`、`:311-347` | **已实现**（2026-11-29）：`ARCH_SHADOW=off` 让快照变成空操作；测试默认 off，需要真相照的用例用 `shadow_tests` / `@with_shadow` 精确打开。**实测 25min+ → 43.2s，177 例全绿** | 已完成 |
| **T2** | **无 CI**。177 个测试零自动化，Windows 专属缺陷（G1/G2/G3）不可能被发现 | 无 `.github/` | **已完成**：`.github/workflows/tests.yml`，三平台 × 3.10/3.13（ubuntu 另加 3.11/3.12），跑完整 unittest。**刻意不设 `PYTHONIOENCODING`**，让 Windows 作业真正验证管道编码修复。零依赖所以无需 pip 步骤。**未在本地验证过**：工作流只能在 GitHub 上首次运行时确认 | 已完成 |
| **T3** | **无 `--version`**。`ENGINE_VERSION="0.2.0"` 存在但 `arch --version` 退出 2 | `common.py:11`、`arch_cli.py:62-67` | **已完成**：`arch --version` → `arch-grower 0.2.0`，argparse `action="version"`，不读项目文件 | 已完成 |
| **T4** | **版本只写不读**。bootstrap 写 `.arch/scripts/VERSION`，之后无人比对，升级只能重跑 bootstrap | `graph_ops.py:174` | **部分完成**：`arch doctor` 已比对内嵌版本并提示重跑 bootstrap；`status` 输出尚未纳入 | 待续 |
| **T5** | **无 pyproject**（无 console_scripts、无 lint 配置、无 package-data） | 仓库根 | **已完成**：`pyproject.toml` 以 `arch_engine.common.ENGINE_VERSION` 为版本唯一来源，提供 `arch-grower` / `arch-grower-mcp` 两个入口、ruff 配置与 package-data；`dependencies = []` 保持零依赖。看板模板从 `scripts/` 搬进 `arch_engine/`，否则它在 wheel 里落不到包内路径。**实测**：构建出 `arch_grower-0.2.0-py3-none-any.whl`（146 KB），装到临时目录后 CLI 能 init/collapse、`export-ui` 能找到模板、MCP 返回 25 个工具，控制台脚本 `.exe` 亦已生成 | 已完成 |
| **T6** | **bootstrap 不内嵌 MCP 服务端**，自包含性缺口 | `graph_ops.py:160` | **已完成**：`arch_mcp.py` 现在一并拷入 `.arch/scripts/`，成功提示也点明内嵌的服务端入口。**实测**内嵌的那份可直接应答 `ping`（有测试常驻），不再出现「CLI 能用、MCP 起不来」的半自包含 | 已完成 |
| **T7** | `fuzz_ops.py` 无 `__main__` guard，导入即跑并 `os.chdir` | `tests/fuzz_ops.py:main()` | **已完成**：执行体整体包进 `main()`，导入变惰性、缺参给用法提示。修的过程中又撞出两个**只影响 Windows 的真缺陷**：① `os.chdir(tmp)` 后从不切回，`TemporaryDirectory` 清理时报 `WinError 32`；② 两处 `read_text()` 未指定编码，默认 GBK 解码中文标签直接崩。实测 2 seeds × 5 steps 现可跑完（`rc=0`），并有测试锁住「导入零输出」与「缺参不抛 IndexError」 | 已完成 |
| **T8** | **文档即接口但无校验**。README 结构树只列 1 个测试文件（实际 4 个 + fuzz） | `README.md:209-213` | **已完成**：新增 doc-command parity 测试，以 `arch_cli.py --help` 的真实命令面为唯一来源，逐条校验 `SKILL.md`/`README.md` 里的 `arch <cmd>` 都存在；当前 14 条提及全部通过，命令面从此不会再悄悄漂移。README 结构树的计数一并修正 | 已完成 |

---

## 6. P4 · 上下文预算（产品核心卖点，目前只是"宣称"）

`focus` 正文六段（`views.py:38-142`），**零条目/字符上限**。全仓只有 3 个相关常量：`DEFAULT_GLOBAL_FACT_LIMIT=3000`、`REF_WHOLE_FILE_LIMIT=4000`、`REF_SECTION_LIMIT=20000`（`common.py:44-46`），前两个只产生告警、第三个只用于 export-task。

| 编号 | 问题 | 证据 | 建议 | 量 |
| :--- | :--- | :--- | :--- | :-- |
| **C1** | **`focus` 无任何预算控制**。`neighbors`、`fog_backlog`、相关记录全部无切片 | `views.py:122`、`:123`、`:161-167` | **已完成**：邻居 / 连线 / 储备节点分别在上限处截断并给出 `arch focus --full` 与 `export-ui` 的展开方式；整套输出再有一道字符预算兜底（默认 8000，`--budget N` 可调）。实测裁剪前 20 邻居 + 20 储备的切片从 5.6KB 降到 1.9KB | 已完成 |
| **C2** | **`export-task` refs 无聚合上限**。**实测** 11 条 ref → **205,119 字符**（内联 200,190），20 条约 400KB，直接撑爆 worker 上下文 | `refs.py:88-90`、`:107-108`、`views.py:236` | **已完成**：内联总量上限 30000 字符，超出后该条改为「未内联 + 按路径自取 + `--full` 提示」；卡片新增 `ref_budget` 字段报告实际内联量。单条 ref 的 `REF_SECTION_LIMIT` 仍独立生效 | 已完成 |
| **C3** | **被取代（superseded）的事实完全静默**。`records.py:132-134` 直接过滤，`views.py:171-175` 不计入隐藏数 → 旧结论无痕迹 | `records.py:132-134` | **已完成**：`focus` 的隐藏计数改为包含被取代条数，并指向 `arch facts --with-superseded`。`op_facts` 原有的类似提示保留 | 已完成 |
| **C4** | **global 预算只警告不截断**。**实测** 上限压到 100，告警出现但 5 条事实一条不少；且 `export-task` 完全不检查预算（**实测** 2,930 字符 globals 无告警进入 worker 卡片） | `records.py:141-158`、`views.py:236` | **已完成**：`_fit_global_facts` 真截断并报剩余条数，`focus` 与 `export-task` 共用同一预算；`export-task` 增加 `global_facts_omitted` 字段。首个事实即使超限也保留——只给一条约束好过一条都不给 | 已完成 |
| **C5** | **预算口径偏低 9%**。`_fact_chars` 只算 `text+constraint+detail`，不含 id/作用域/来源前缀；**实测** 5 条事实少计 283 字符，线性放大 | `records.py:141-158` | **已完成**：`_fact_chars` 改为量 `_fact_line(...)` 的真实渲染长度。**实测** 单条 85 → 114 字符（短正文事实偏差更大，长正文收敛到 9% 附近） | 已完成 |
| **C6** | **重复输出**：topology 表头（`views.py:260`）与 JSON（`views.py:309`）100% 重叠；每条 ref 路径出现 2 次 | `views.py:_focus_text`、`graph.py:_node_view` | **已完成（一半复核不成立）**：topology 属实——两者的出现条件完全相同，切片里那份永远是重复，已删除，表头成为唯一来源。ref 路径出现两次**未能复现**：`focus` 里每条 ref 只出现一次；`export-task` 里 refs 列表与内联内容是「指针 + 负载」两种职责，不是重复，保持原样 | 已完成 |
| **C7** | **`focus` 里 27% 的行是空值**。**实测**全新项目的 1-Hop 切片 55 行中 15 行是 `"file_path": ""`、`"last_tag": ""`、`"refs": []`、`"verify": {"level": "none", "date": ""}` | `graph.py:_node_view`、`views.py` 的 slice_payload | **已完成**：切片里的节点视图省略空字段与空容器，`verify` 仅在确有内容时出现。**实测**全新项目 focus 从 55 行降到 41 行（−25%），单节点视图 12 行 → 6 行。`export-task` 刻意保持完整形状（worker 要解析它），并有测试锁住这个非对称 | 已完成 |

---

## 7. P5 · SKILL.md 精简（你的原始诉求）

现状：`SKILL.md` 非空白字符 **5282**、汉字 **2171**、共 **103 行**。判断依据是「模型先验已覆盖的删掉、不遵守会出错的必须留」。

### 7.1 必须"加"的一条（唯一）

**`SKILL.md` 全文完全没有「禁止用 Edit/Write 直接覆写 `graph.json`」这条硬约束。** 全文只有一处提到状态文件（`SKILL.md:89`），讲的是 `records.json` 和生成的 md。而 `graph.json` 没有任何不变式之外的写入保护——agent 完全可以直接改它绕过 `GraphTx`。

这条写在 `MANIFESTO.md:74` 和 `README.md:390`，但 **agent 运行时只加载 SKILL.md，所以等于不存在**。

### 7.2 可以删的（按水分排序）

| 位置 | 内容 | 字符 | 判断 |
| :--- | :--- | ---: | :--- |
| `L10-36` | 开箱引导卡片（「方式1/2/3」话术模板） | 726（13.7%） | **删**，与 README 重复；技能不该教用户怎么跟自己说话 |
| 各节动机段 | 「为什么需要 X」「这样做的价值是」 | ~600 | **压**，模型不需要被说服 |
| 命令清单重复 | SKILL 与 `arch --help` 重复的完整参数表 | ~700 | **压**成"用 `arch <cmd> --help`" |
| 重复示例 | 同一手法给 2–3 个例子 | ~500 | **留 1 个** |
| 迁移旧项目 | 已压成一行指针（好范例，继续套用） | — | 保持 |

目标：**≈2600 字符（−51%）**，结构建议 6 节：硬约束 / 图模型与 `.arch` 布局 / 命令面（指向 `--help`）/ 记录分型 / 一轮推演的操作顺序 / 指针到 `references/`。

**已完成（2026-11-29）**：5349 → **2607** 非空白字符（−51.3%），103 → 49 行。补齐「禁止直接覆写 `graph.json`/`records.json`」硬约束；开箱卡片 726 字符压成一行三选一；`python3` 改为 `python`；参数表交给 `--help`。已同步到 `~/.dsh/skills/arch-grower/SKILL.md`。

### 7.3 判断标准（给后续维护用）

- **删**：模型的先验已覆盖的通用工程常识（"不要贴长日志""先设计后编码"）。
- **留**：不加就会犯错的硬约束。例如「禁止直接覆写 `graph.json`/`records.json`」「先 `focus` 再操作」。
- **移**：长流程细节移到 `references/`，SKILL.md 只留一行指针。

`references/` 判断：`stage_patterns` 与 `topology_patterns` 一横一纵，**不合并**；`onboarding_tutorial` 该压不必删。

---

## 8. P6 · 性能（量化目标）

| 编号 | 问题 | 建议 | 目标 |
| :--- | :--- | :--- | :--- |
| **P1** | 导入 116ms，只读命令也加载 `fold_ops`/`patch_ops` | 惰性导入：`arch_cli.py` 按子命令延迟 import | `focus` 161ms → **<80ms** |
| **P2** | 每次写盘 1–4 次 git 调用（80ms/次） | `add`+`commit`+`tag` 合并；已有 tag 时用 plumbing `update-ref` 直写 | 写命令 400ms+ → **<250ms** |
| **P3** | `init` 1856ms（建 shadow 仓库） | 可接受，但可并行/延后到首次写入 | `init` → **<800ms** |

---

## 9. P7 · 看板可维护性（103KB / 2090 行单文件）

安全性**没问题**（见 1.3），问题在单点内聚：

| 编号 | 问题 | 证据 |
| :--- | :--- | :--- |
| **D1** | `renderScope` 单函数 **417 行**，内含 `makeNode`/`routeEdge`/`addEdge`，且自己调 `applyView`+`renderPanel` | `dashboard_template.html:1116-1532` |
| **D2** | 选中态改动要同步 5 处（`select`/`applyView`/`renderChips`/`renderPanel`/`setHash`），`select` 有 19 个调用点 | `:1650`、`:1613`、`:1598`、`:1725`、`:1644` |
| **D3** | 导出载荷重复 **23.7%**：global 事实被装两遍 | `dashboard.py:86`、`:90` |
| **D4** | 中心点公式重复 5 处 | `:996` `ctr` 与 `:1032` `boxCenter` 完全相同 |

建议：先把 `renderScope` 按「节点层 / 连线层 / 面板」拆成 3 个纯函数，再消除 5 处中心点重复，最后砍掉 D3 的重复载荷。**不要引入构建步骤**——零依赖无构建是这个项目的卖点。

---

## 10. P8 · 方向性（未实测，供取舍）

- **AI 智能度 / 权衡自动探测**（上游 roadmap 项）：**已完成**。`focus` 末尾输出「下一轮建议」——按 `graph._next_focus_hole` 的拓扑策略把推荐洞置顶（star 取 hub、ring 从 entry 起），其余按距焦点的步数排序；每个候选标注 spec 为空 / 命中的未决词（待定、待确认、TBD、？…）/ 卡开发的待办数。引擎只摆事实、不下判断，选择权仍在模型。
- **多 Agent 原生适配器**（上游 roadmap 项）：现状是 SKILL.md + MCP + CLI 三形态，兼容性靠手工配置。属于生态扩张，收益取决于是否真要跨宿主分发。
- **`arch doctor --fix`**：**已完成**（默认 dry-run，`--yes` 才落盘，写盘前打快照）。覆盖自环边、完全重复的边（契约不同则留人工）、失效记录作用域（全部失效则留人工 rescope）。深度超限与配置损坏**刻意不自动修**——那属于用户决策，自动改配置只会掩盖问题。

---

## 11. 建议的推进顺序

**第一批（已完成）**：G1 + G2 编码加固、R1 fork 保护源码、R2 原子写、M1 + M2 MCP 坏帧与 ping、T1 测试提速、SKILL.md 精简。全部落地并配了回归测试。

**第二批（已完成）**：R4 `doctor` → R3 warn 转 strict（按要求的顺序）；C1/C2/C4/C5 上下文预算；T2 CI matrix；T3 `--version`。此外顺带完成 R5、R6、C3，G4 与 T4 做到一半（见各条备注）。

**第三批（已完成）**：G6 空洞熔断默认值（`MAX_ACTIVE_HOLES=3`，新项目首条 `add-node` 被拒并给 JIT 指令，`ARCH_INVARIANTS=off` 可关）、R7 快照与写图的一致性窗口、M3/M5/M6/M9 的 MCP 健壮性、T8 文档与命令面的一致性校验（`DocsCommandSurfaceTest` 扫描 `SKILL.md` / `README.md` / `references/*.md`）。此外完成 T5–T8（`pyproject.toml`、`ENGINE_VERSION`/`SCHEMA_VERSION`、`sync_skill.py`）与 §13 的 S1 / S2 / S3。全部配了回归测试。

---

## 12. 未验证与存疑

- 全量 **245 例测试**本机 **约 1 分钟全绿**（T1 之前 `test_arch_cli` 单文件超 25 分钟，故本条的原始结论已过期）。`ruff check` / `ruff format --check` 全绿（E501 已收进 select，全仓 format 统一过一次）。CI 工作流含 `lint` 与三平台矩阵，但 **GitHub 侧的实际执行结果仍未验证**，Windows 作业能否通过没有实测证据。
- **状态文件没有 schema 版本**，所以「老项目升级后是否兼容」这件事目前无法验证——只有等真发生结构变更才会暴露（见 §13 S1）。
- R1 已复现，但**未验证**其他命令（`sync-manual`、`reset-node`）是否同样会改源码。
- P6 的延迟目标是在本机（Windows + Defender 实时扫描）测的，Linux 上 git 调用约 5–10ms，收益比例会小很多。
- 看板的 2090 行 / 83% JS 是 `wc -l` 口径，未做圈复杂度分析。
- ~~`T5 pyproject` 会改动目录布局~~ **已完成**：`pyproject.toml` 落地，`arch_engine` 成为可导入包、模板移进包内，`python -m arch_cli` / 内嵌 `.arch/scripts` 两条路径都有测试守着。

---

## 13. 复盘新增（2026-11-29，融合 grilling 后重新审视，S1–S3 已完成）

| # | 问题 | 证据 | 建议 | 工作量 |
| :--- | :--- | :--- | :--- | :--- |
| **S1** | **状态文件的结构版本无人校验**。`records.json` 一直写着 `version: 1`（`_new_records`），但没有任何代码读它；`graph.json` 则连字段都没有。于是旧引擎打开新版文件会静默丢掉不认识的字段、再写回时把它们抹掉 | `common.py:_load_graph`、`records.py:_new_records` | **已完成**：`SCHEMA_VERSION = 1` 成为唯一来源，两个文件统一用 `version` 字段；缺失视为最早格式，**高于本引擎则直接拒绝并提示升级**（这是真正有保护作用的部分）。`graph.json` 首次写入自动补 version，`records.json` 写盘前同样兜底 | 已完成 |
| **S2** | **blocking 的未决 decision 不阻止派活**。`references/grilling.md` 要求「未决 blocking 项存在时不要 export-task」，但引擎不检查，靠 agent 自觉 | `views.py:op_export_task`、`references/grilling.md` | **已完成**：`op_export_task` 拒绝导出并列出这些 ID 与结案命令，`--force` 可绕过。**只拦节点/阶段作用域的项**——全局阻塞若也拦，会让一个「硬件没到位」冻结全项目，那正是 G6 那类墙；改为写进卡片的 `blocking_globals` 字段让 worker 看见 | 已完成 |
| **S3** | **md 双写是结构债**（设计稿见 `docs/plans/records-dual-write.md`） | `records.py:_save_records`、`migration.py`、`record_ops.py:op_legacy` | **已完成**：`records.json` 增加 `rendered` 摘要字段，两阶段写入（json旧摘要 → md → json新摘要）；加载时三分类对账（过期重渲染/超前补摘要/手改保持拒绝），老项目无摘要保持原行为；对账 best-effort，畸形记录跳过修复。崩溃点矩阵 5 个中断点逐个验证 + 手改仍拒 + 老项目行为不变，244 例全绿 | 已完成 |

**与既有条目的关系**：§10 三条已全部落地——`focus` 末尾给出「下一轮建议」（按拓扑推荐置顶，附 spec 未决词与卡开发待办），`doctor --fix` 可自动修自环边 / 完全重复的边 / 失效记录作用域（默认 dry-run），看板仍是单文件模板（P7 未动）。

> 注：`focus` 的建议行复用 `graph._next_focus_hole` 的拓扑策略（star 取 hub、ring 从 entry 起），不另起一套选洞算法。
