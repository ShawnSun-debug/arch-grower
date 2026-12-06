# 现实验证与动态 Grounding 规范

当推演某个 `🟡 ?` 节点时，若满足以下全部条件，必须暂停架构假设并向用户求证：

1. 涉及代码不可见的现实条件（硬件休眠/延迟、操作系统后台策略、黑盒软件行为、物理红线）。  
2. 若按理想情况猜错，后续代码返工代价高昂。  
3. `arch-grower facts --node "$NODE_ID"`、全局事实和 `arch-grower open list --node "$NODE_ID"` 中尚无相关记录。

## 1\. 标准现实验证卡片模板

向用户输出以下精简卡片，引导其在现实中做 10 秒验证：

> 🔍 **【现实 Ground Truth 验证卡片】** 为了确定 `[节点名称]` 的实现路径，需要你确认一个现实条件，避免后续白做：  
> 

> * **我的当前假设**：\<明确写出默认假设\>  
> * **请你实测/确认**：\<给出极简验证动作或问题\>  
>   * **回复 A（情况一）**：\<对应的轻量架构路径\>  
>   * **回复 B（情况二）**：\<对应的防御性/替代路径\>

## 2\. 事实沉淀与设置器挂载

以下 `arch` 命令按 [CLI 入口](../SKILL.md#cli-入口) 执行。

* **用户暂时无法验证时**：登记为待办项，不要把“待实测”写进节点 `spec`。用 `arch-grower open add --question "$QUESTION" --kind device_test --owner user --scope "$NODE_ID"`，卡住开发时加 `--blocking`。代理自己能调研的问题写 `--kind research --owner agent`，并直接去调研。
* **记录用户验证结果**：调用 MCP 工具 `arch_verify` 或执行 `arch-grower verify --fact "$FACT" --constraint "$CONSTRAINT" --scope "$NODE_ID" --source "$EVIDENCE_PATH"`。约束对所有节点都成立时省略 `--scope`（即 `global`）。新结论推翻旧事实时加 `--supersedes GT-xx`。来自待办项的结论用 `arch-grower open resolve --id OI-xx --resolution "$FACT" --constraint "$CONSTRAINT"`，会同时关闭待办项并沉淀事实。结果写入 `.arch/records.json`，`ground_truth.md` 随之重新生成。
* **挂载外部资料或探针**：调用 `arch_ground`，或用 `arch-grower ground --type doc_ref --source "$DOC_PATH"` 将协议文档登记进 `.arch/grounding.json`。其他类型为 `probe_cmd`、`human_verify` 和 `code_ref`。需要交给实现方的文档章节用 `arch-grower set-node-state --node "$NODE_ID" --add-ref "docs/x.md#6"` 挂到节点上，`export-task` 会内联该章节原文。
