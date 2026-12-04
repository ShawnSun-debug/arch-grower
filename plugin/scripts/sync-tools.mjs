// 从 Rust MCP 的单一工具清单生成插件运行时数据，避免手写第二份 schema。
import { readFileSync, writeFileSync } from "node:fs"
import { join } from "node:path"
import { fileURLToPath } from "node:url"

const pluginRoot = fileURLToPath(new URL("..", import.meta.url))
const repoRoot = join(pluginRoot, "..")
const source = join(repoRoot, "rust", "assets", "mcp_tools.json")
const target = join(pluginRoot, "src", "generated-tools.ts")
const tools = JSON.parse(readFileSync(source, "utf8"))
if (!Array.isArray(tools) || tools.length === 0) throw new Error("mcp_tools.json 必须是非空数组")
const names = new Set()
for (const tool of tools) {
  if (!tool.name || !tool.inputSchema || names.has(tool.name)) throw new Error(`非法或重复工具：${tool.name}`)
  names.add(tool.name)
}
const output = [
  "// 由 scripts/sync-tools.mjs 从 rust/assets/mcp_tools.json 生成，请勿手改。",
  "export interface McpToolSchema {",
  "  name: string",
  "  description: string",
  "  inputSchema: Record<string, unknown>",
  "}",
  "",
  `export const MCP_TOOLS: McpToolSchema[] = ${JSON.stringify(tools, null, 2)}`,
  "",
].join("\n")
writeFileSync(target, output)
console.log(`synced ${tools.length} MCP tools -> ${target}`)
