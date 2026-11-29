# 实现证据：执行闭环与漂移检测

> 状态：**M1 + M2 已实现**（D1–D3 只读检查、`apply-receipt` 回执核验 + CLI/MCP 接线 + 9 例回归测试）；M3（D4/D5、`--force` 记 graveyard）未开工。
> 两者是一体两面：**执行闭环负责产生证据，漂移检测负责持续核验证据**。分开做会得到两个半成品。

## 1. 问题

节点状态里有两类字段，今天都只是**声明**：

| 字段 | 命令 | 现状 |
| :--- | :--- | :--- |
| `impl` = planned/building/built | `set-node-state --impl` | 人写的，没人验证代码真存在 |
| `verify` = none/unit/api/device | `set-node-state --verify` | 人写的，没人验证测试真跑过 |
| `file_paths` | `--file-path` | 存了路径，**从不检查路径是否存在** |
| `refs` | `--add-ref docs/x.md#章节` | 存了引用，从不检查锚点是否存在 |

`doctor` 的 I1–I11 只保证图内部自洽，管不到「图与代码是否一致」。于是 `built` 可以一直挂着，即使实现文件早被删掉或被子代理写到了别处。

## 2. 证据模型（不新增字段）

刻意**不引入新的 `evidence` 字段**，直接校验现有四个字段的组合，避免 schema 变更与迁移：

- **文件证据** = `file_paths` 里每一项在项目根下真实存在。
- **测试证据** = `file_paths` 中被识别为测试文件（`test_*.py`、`*_test.py`、`*_test.*`）的项存在。
- **文档证据** = `refs` 里每个 `path#anchor` 的路径存在；带 `#anchor` 时该锚点在文件中出现（标题文本或 `id=`）。
- **强度** = `verify=none` 为无证据，`unit/api` 需至少一个测试文件，`device` 需该文件存在（真机结果无法机械核验，只核对记录里的 `source`）。

## 3. 漂移检测（M1，纯只读）

`doctor` 新增一节「实现证据」，检查项用 `D` 前缀与不变式 `I` 区分：

| 检查 | 条件 | 级别 |
| :--- | :--- | :--- |
| D1 | `impl=built` 但 `file_paths` 为空 | warn（无法核验，提示补绑定） |
| D2 | `file_paths` 中路径不存在 | **error**（漂移） |
| D3 | `refs` 的路径或锚点不存在 | **error**（文档漂移） |
| D4 | `verify∈{unit,api}` 但无测试文件 | warn（证据不足） |
| D5 | 项目有 `built` 节点但全仓零测试文件 | warn（项目级） |

**明确不做**：`doctor --fix` 不碰 D 系列。文件消失可能只是搬走/改名，自动删除绑定只会掩盖问题——必须人看一眼。这一条与现有 `--fix` 的边界一致。

**输出形态**：沿用现有分段，附修复建议：

```
## 实现证据
- [D2] core_transform 绑定的实现文件不存在：src/ocr.py
  → 实现搬走了就 set-node-state --node core_transform --file-path <新路径>；确实没了就 --impl building
```

退出码保持现状（`doctor` 只打印，不 exit 非 0），避免破坏既有脚本。

## 4. 执行闭环（M2）

### 4.1 回执

`export-task` 生成的任务卡末尾追加一个机器可读的回执模板：

```json
{
  "node": "core_transform",
  "impl": "built",
  "verify": "unit",
  "files": ["src/ocr.py"],
  "tests": ["tests/test_ocr.py::test_cloud_fallback"],
  "notes": "本地 Tesseract 保留为降级路径"
}
```

子代理干完活，把这个 JSON 填好交回（文件或在回复里贴出）。

### 4.2 `arch apply-receipt <path>`

1. 解析 JSON，校验 `node` 存在、状态取值合法（复用 `op_set_node_state` 的校验）。
2. **立刻核验证据**：`files` 全部存在？`tests` 里 `path::name` 的 path 存在且该测试函数名在其中出现？
3. **任一不符即整体拒收**（事务性，不写半截状态），输出「缺什么」。
4. 全部通过才写状态、更新 `file_paths`/`refs`，写盘前打 shadow 快照。

这条命令是执行闭环的核心：**它把「子代理自称跑过了」变成「证据对不上就进不来」**。

### 4.3 反例不能靠自觉

子代理最常见的三种谎报，都被机械挡住：
- 说写了 `src/ocr.py`，文件其实没落盘 → `files` 核验失败。
- 说加了测试，但测试函数名对不上 / 测试文件不存在 → `tests` 核验失败。
- `verify=device` 却没有 `source` 记录真机日志 → 拒收（要求 `notes` 里给可追溯路径）。

## 5. 与热替换的关系

`references/execution_and_hotswap.md` 描述的折叠/热替换今天**纯属文档**（`scripts/` 里 `hotswap` 零命中）。回执机制是它的最小可行基础：**替换前必须先有证据**。

真正的 hotswap（保留旧实现为回滚点、契约兼容性检查、原子切换）**不在本文范围**，等 M1/M2 跑通后再单独设计。

## 6. 失败模式

| 场景 | 行为 |
| :--- | :--- |
| 回执路径越界（`../../etc/passwd`） | 拒绝绝对路径与 `..`；解析后 `realpath` 必须在项目根内 |
| 符号链接指向项目外 | 同上，按 `realpath` 判定 |
| 测试名是字符串匹配，可能误判 | 找到即通过；找不到报 error，允许 `--force` 跳过并把理由写进 `graveyard` |
| 回执重复应用 | 幂等：同内容二次应用不改变状态、不打新快照 |
| 老项目没有 `file_paths` | D1 只 warn，不阻断 |

## 7. 分期与验收

| 期 | 内容 | 验收 |
| :--- | :--- | :--- |
| M1 | `doctor` 的 D1–D3 | 删掉一个 `built` 节点绑定的文件，`doctor` 输出含 `[D2]` 与缺失路径 |
| M2 | `apply-receipt` + `export-task` 注入回执模板 | 伪造回执（files 不存在）被拒收且状态不变；真回执应用后 `doctor` 无 D 系列 |
| M3 | D4/D5、`--force` 与 graveyard 记录 | 无测试却标 `verify=unit` 时报警；`--force` 后能在 graveyard 查到理由 |

M1 是纯增量、零风险，可以先单独发；M2 才是「执行闭环」的实质。

## 8. 开放问题

1. **回执由谁校验测试真的通过？** 只核验「测试函数存在」，不跑测试——跑测试要定语言/框架，超出零依赖边界。真实通过与否仍靠人看 CI。
2. **`file_paths` 能否多个文件？** 现在支持列表，回执也按列表；但一个节点对应多个文件时，D2 报错会较多，需评估噪声。
3. **要不要顺便检查「代码改了但图没改」？** 那是反向漂移（代码先动），需要文件哈希记录，成本高，先不做。
