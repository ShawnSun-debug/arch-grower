---
name: setup-arch-grower
description: Configure where arch-grower keeps its state and initialize it in this workspace. Use on /setup-arch-grower, the first time arch-grower is used in a project, or when the state location must change — it asks for one of three storage locations (workspace .arch, global D:\arch-grower\<project>, custom path), embeds the engine, and writes .gitignore when the repo has one.
---

# 配置 arch-grower（`setup-arch-grower`）

你负责把 arch-grower 在**这个工作区**配好，之后用户才能用 `arch-grower` 技能推进架构。只做配置，不做推演。

## 1. 先看现状，别急着 init

- 工作区里已有 `.arch/`：说明已经配好（状态在工作区）。看 `graph.json` 是否有节点，向用户报告，不要再初始化。
- 没有 `.arch/` 时查全局索引：`D:\arch-grower\index.json`（可用 `ARCH_STORE_HOME` 覆盖；没有 D 盘时是 `~/.arch-grower`）。里面有当前工作区路径 → 说明状态在外部目录，报告路径即可。
- 两种都没有 → 走下面的问答。

已有状态却要「换位置」时，先读文末「换位置」，不要直接重跑 init 覆盖。

## 2. 一轮问完（用一次 `ask_user_question`）

**问题 1：状态放在哪？**

- ① 工作区 `.arch/`（推荐）——随项目走，别人接手能看到图与决策记录；代价是项目里多一个目录，提交时要选好忽略项。
- ② 全局仓库 `~/.arch-grower/<项目名>`——项目目录保持干净，状态集中放用户目录；代价是索引只在本机，换机器要重新指路。想把状态放别的盘（比如 `D:\arch-grower-store`）就设环境变量 `ARCH_STORE_HOME` 指向它。**不要用 `D:\arch-grower`**：Windows 路径不区分大小写，那通常就是 arch-grower 仓库自己的目录。
- ③ 自定义绝对路径——放到同步盘或另一块盘时用；路径由用户填。

**问题 2：只在选了 ① 且工作区有 `.git` 时问**——`.gitignore` 加什么？

- a 只忽略 `.arch/frames/` 与 `.arch/shadow.git/`（推荐）：图与记录入库，导出快照与内部快照仓库不入库。
- b 整个 `.arch/`：状态纯本地，仓库里看不到任何推演记录。

还缺初始化用的种子（一句「要做成什么」）。用户没给就问一句，别替他编。

被跳过的回答不算数：本轮结束时在正文里把没答的重提。

## 3. 执行

技能目录里的 CLI 路径记作 `<技能目录>/scripts/arch_cli.py`（本技能的 base directory）。

**① 工作区**

```bash
python "<技能目录>/scripts/arch_cli.py" init --seed "<一句话意图>" --embed
```

**② / ③ 外部目录**——`--state-dir` 必须写在子命令**之前**（引擎在导入前预扫描它，位置放错会被当普通参数丢掉）：

```bash
python "<技能目录>/scripts/arch_cli.py" --state-dir "~/.arch-grower/<项目名>" init --seed "<一句话意图>" --embed
```

`~` 在 bash 里能展开；在 PowerShell 里写成 `$HOME\.arch-grower\<项目名>`，或用一个真实绝对路径。

项目名取工作区目录名。若该目录已被另一个同名项目占用（打开它的 `state.json` 看 `project_root`），不要覆盖，改用 ③ 让用户指定路径。

**写 `.gitignore`（问题 2）**：用编辑工具追加，先读现有内容去重，不要用 `>` 重定向（本机 `>` 产出 UTF-16）。选 a 时两行都要在：`.arch/frames/`、`.arch/shadow.git/`；选 b 时加 `.arch/`。选 ②③ 不写 `.gitignore`——状态本来就不在仓库里。

## 4. 校验，不许跳过

- ① `python .arch/scripts/arch_cli.py status`
- ②③ 从工作区根目录跑 `python <状态目录>/scripts/arch_cli.py status`

期望看到「项目状态」和 3 个待定节点。再确认 ②③ 没有在工作区留下痕迹：`Test-Path .arch` 应为 `False`。

校验失败就贴出真实报错并停下，不要谎报配置成功。

## 5. 收尾

告诉用户三件事：状态在哪、每次命令怎么写、看板怎么看（`python <状态目录>/scripts/arch_cli.py serve`）。

提醒一句：**本机的全局索引不随项目走**。在别的机器上打开这个项目，图在 ②③ 模式下找不到，需要在新机器上重新 setup 并把路径指到同一个状态目录。

## 换位置 / 迁移

当前**没有**自动迁移。

- 图还空着（只有 3 个待定节点）：删掉旧状态目录，按上面的流程重新 init 即可。
- 图已经推进过：先停下来问用户——手工把旧目录的 `graph.json`、`records.json`、`config.json` 拷到新目录，再跑 `status` 确认节点数对得上。不要用 `init` 覆盖已有目录，它会重写图。

## 不该做的事

- 不替用户选存储位置；三个选项都说明代价再让他定。
- 不在没有 `.git` 的目录写 `.gitignore`。
- 不创建 `requirements.txt` 或安装第三方包：引擎零依赖是硬约束。
