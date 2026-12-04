# 03: 从引擎清单注册完整工具面

**What to build:** 插件注册引擎实际提供的全部工具，参数 schema 自动生成/校验，不再硬编码 5 个工具；已移植命令都可通过插件调用。

**Blocked by:** 01, 02

**Status:** resolved

- [x] 构建脚本从引擎 `tools/list` 生成插件工具清单并可重复运行
- [x] 插件注册名称、描述、inputSchema 与引擎逐字段一致
- [x] 通用 MCP 转发保持参数名、数组、布尔值与错误语义
- [x] 至少用真实 tarball 调用只读、记录写入、导出和生命周期各一个工具
- [x] 新增/删除引擎工具时，缺同步会导致测试失败

## Result

- 构建脚本从 `rust/assets/mcp_tools.json` 生成插件工具清单；34 个工具的名称、描述、inputSchema 逐字段一致。
- 插件按生成的 MCP 清单动态注册工具，并递归把 raw JSON Schema 适配成 DSH `defineTool` 的参数 DSL；`apply()` 级测试通过。
- Rust MCP 补齐通用参数映射：scope→--in、fold node_ids→--nodes、unfold attach 对象、patch ops JSON、doctor apply→--yes、export-ui out_path→--out、apply-receipt 对象临时落盘。
- 真实 tarball 冒烟覆盖初始化、只读、记录写入、collapse/deactivate、export-task、export-ui。
- 插件 34/34、Rust MCP 单测 6/6、tarball smoke 通过。
