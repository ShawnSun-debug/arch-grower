import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { dirname, join, resolve } from 'node:path'
import test from 'node:test'
import { fileURLToPath } from 'node:url'

import { MCP_TOOLS } from '../lib/generated-tools.js'
import { apply } from '../lib/index.js'
import { createEngineTools, mcpParametersToDsh } from '../lib/tools.js'

const here = dirname(fileURLToPath(import.meta.url))
const repoRoot = resolve(here, '..', '..')
const engineTools = JSON.parse(readFileSync(join(repoRoot, 'rust', 'assets', 'mcp_tools.json'), 'utf8'))

test('插件工具清单与 Rust MCP 逐字段一致', () => {
  assert.equal(MCP_TOOLS.length, 35)
  assert.deepEqual(MCP_TOOLS, engineTools)
  assert.equal(new Set(MCP_TOOLS.map((tool) => tool.name)).size, MCP_TOOLS.length)
})

test('35 个工具全部通过通用 caller 转发原始参数与结果', async () => {
  const calls = []
  const caller = {
    call: async (name, args) => {
      calls.push([name, args])
      return { content: `result:${name}` }
    },
  }
  const tools = createEngineTools(caller)
  assert.equal(tools.length, 35)
  for (const tool of tools) {
    const args = { marker: tool.name }
    const result = await tool.execute(args)
    assert.equal(result.content, `result:${tool.name}`)
  }
  assert.deepEqual(calls, MCP_TOOLS.map((tool) => [tool.name, { marker: tool.name }]))
})

test('注册描述直接复用 MCP schema，不维护手写副本', () => {
  const tools = createEngineTools({ call: async () => ({ content: '' }) })
  for (let index = 0; index < tools.length; index += 1) {
    assert.equal(tools[index].description, engineTools[index].description)
    assert.deepEqual(tools[index].parameters, engineTools[index].inputSchema)
  }
})

test('DSH apply 注册完整 35 工具面', () => {
  const registered = []
  const effects = []
  const ctx = {
    tools: { register: (tool) => { registered.push(tool); return () => {} } },
    skills: { registerProvider: () => () => {} },
    effect: (factory) => { effects.push(factory()) },
  }
  apply(ctx, { projectDir: process.cwd() })
  assert.equal(registered.length, 35)
  assert.deepEqual(registered.map((tool) => tool.name), MCP_TOOLS.map((tool) => tool.name))
  assert.equal(effects.length, 37, '35 个工具 + 技能 provider + 进程回收')
})

test('MCP inputSchema 递归转换成 DSH 参数 DSL', () => {
  const fold = MCP_TOOLS.find((tool) => tool.name === 'arch_fold')
  const params = mcpParametersToDsh(fold.inputSchema)
  assert.equal(params.node_ids.required, true)
  assert.equal(params.node_ids.type, 'array')
  assert.deepEqual(params.node_ids.items, { type: 'string' })
  assert.equal(params.super_id.required, true)
  assert.equal(params.scope.required, undefined)

  const receipt = MCP_TOOLS.find((tool) => tool.name === 'arch_apply_receipt')
  const receiptParams = mcpParametersToDsh(receipt.inputSchema)
  assert.equal(receiptParams.receipt.type, 'object')
  assert.equal(receiptParams.receipt.additionalProperties, true)
  assert.equal(receiptParams.receipt.required, true)

  const unfold = MCP_TOOLS.find((tool) => tool.name === 'arch_unfold')
  const unfoldParams = mcpParametersToDsh(unfold.inputSchema)
  assert.equal(unfoldParams.attach.type, 'object')
  assert.equal(unfoldParams.attach.additionalProperties, true)
})
