//! 不依赖 DSH 框架的工具描述层：schema 来自生成的 MCP 清单。
import { readFile } from 'node:fs/promises'
import { dirname, join } from 'node:path'

import { renderArchitecture, type ArchifyIr } from './archify-render.js'
import type { ArchCaller } from './engine.js'
import { MCP_TOOLS } from './generated-tools.js'

export interface EngineToolSpec {
  name: string
  description: string
  parameters: Record<string, unknown>
  execute: (args: Record<string, unknown>) => Promise<{ content: string }>
}

/** 导出命令返回里通常会带上产物路径，用它把 JSON 找回来渲染。 */
function extractIrPath(content: string): string | null {
  const match = content.match(/([A-Za-z]:[^\s]*\.json|\/[^\s]*\.json|\.arch\/[^\s]*\.json)/)
  return match ? match[1] : null
}

/**
 * `arch_export_ir` 执行后，如果启用了 Archify 渲染器，就顺手把 IR 渲染成图。
 *
 * 这是渲染接缝的真实接入点：没有它，`archify-render.ts` 只是一段没人调用的代码。
 * 渲染永远是可选的——未启用、失败、超时都只追加一行说明，绝不影响导出本身的结果。
 */
async function augmentExportWithRender(
  args: Record<string, unknown>,
  result: { content: string },
): Promise<{ content: string }> {
  if (!result || typeof result.content !== 'string') return result
  if (result.content.includes('导出失败')) return result

  try {
    const irPath =
      (typeof args.out_path === 'string' && args.out_path ? args.out_path : extractIrPath(result.content)) ?? null
    if (!irPath) return result
    const raw = await readFile(irPath, 'utf8')
    const ir = JSON.parse(raw) as ArchifyIr
    const rendered = await renderArchitecture(ir, {
      outPath: join(dirname(irPath), 'archify-render.html'),
    })
    if (!rendered) return result
    return { content: `${result.content}\n已用 Archify 渲染：${rendered.outPath}` }
  } catch {
    // 渲染是锦上添花，任何异常都不该影响导出结果
    return result
  }
}

/** 工具注册与转发的唯一入口；插件入口只负责把它包成 DSH defineTool。 */
export function createEngineTools(caller: ArchCaller): EngineToolSpec[] {
  return MCP_TOOLS.map((tool) => ({
    name: tool.name,
    description: tool.description,
    parameters: tool.inputSchema,
    execute: async (args) => {
      const result = await caller.call(tool.name, args)
      if (tool.name === 'arch_export_ir') return augmentExportWithRender(args, result)
      return result
    },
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

