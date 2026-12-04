//! 不依赖 DSH 框架的工具描述层：schema 来自生成的 MCP 清单。
import type { ArchCaller } from './engine.js'
import { MCP_TOOLS } from './generated-tools.js'

export interface EngineToolSpec {
  name: string
  description: string
  parameters: Record<string, unknown>
  execute: (args: Record<string, unknown>) => Promise<{ content: string }>
}

/** 工具注册与转发的唯一入口；插件入口只负责把它包成 DSH defineTool。 */
export function createEngineTools(caller: ArchCaller): EngineToolSpec[] {
  return MCP_TOOLS.map((tool) => ({
    name: tool.name,
    description: tool.description,
    parameters: tool.inputSchema,
    execute: (args) => caller.call(tool.name, args),
  }))
}
function convertValueSchema(schema: Record<string, unknown>, required = false): Record<string, unknown> {
  const out: Record<string, unknown> = {}
  for (const key of ['description', 'title', 'default', 'examples', 'enum', 'const']) {
    if (key in schema) out[key] = schema[key]
  }
  const type = schema.type
  if (type !== undefined) out.type = type
  if (schema.oneOf) {
    out.oneOf = (schema.oneOf as Record<string, unknown>[]).map((branch) => convertValueSchema(branch))
  } else if (type === 'object') {
    const properties = schema.properties as Record<string, Record<string, unknown>> | undefined
    if (properties && Object.keys(properties).length > 0) {
      const requiredNames = new Set(Array.isArray(schema.required) ? (schema.required as string[]) : [])
      out.properties = Object.fromEntries(
        Object.entries(properties).map(([name, child]) => [name, convertValueSchema(child, requiredNames.has(name))]),
      )
      out.additionalProperties = schema.additionalProperties === true
    } else {
      // MCP 的开放式映射（receipt / attach）在 DSH DSL 中用 boolean 表示。
      out.additionalProperties = true
    }
  } else if (type === 'array' && schema.items) {
    out.items = convertValueSchema(schema.items as Record<string, unknown>)
  }
  if (required) out.required = true
  return out
}

/** MCP inputSchema（object + properties + required[]）→ DSH 参数属性映射。 */
export function mcpParametersToDsh(inputSchema: Record<string, unknown>): Record<string, unknown> {
  const properties = (inputSchema.properties ?? {}) as Record<string, Record<string, unknown>>
  const required = new Set(Array.isArray(inputSchema.required) ? (inputSchema.required as string[]) : [])
  return Object.fromEntries(
    Object.entries(properties).map(([name, schema]) => [name, convertValueSchema(schema, required.has(name))]),
  )
}

