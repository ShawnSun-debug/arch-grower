import { defineTool } from '@deepseek-ai/dsh-tools'
import type { Context } from '@deepseek-ai/cordis'

import { DashboardServer } from './dashboard.js'
import {
  createCaller,
  engineBinary,
  resolveProjectDir,
  resolveStateDir,
  toCliArgs,
  type ArchCaller,
} from './engine.js'
import { registerSkills } from './skills.js'
import { createEngineTools, mcpParametersToDsh } from './tools.js'

export * from './engine.js'
export { McpSession } from './mcp.js'
export { createSkillProvider, splitFrontmatter } from './skills.js'
export type { LoadedSkill, SkillCandidate, SkillProvider } from './skills.js'

export const name = 'arch-grower'

export const inject = ['tools', 'skills']

export interface Config {
  /** 目标项目根目录；留空时按 ARCH_ROOT → 会话工作目录 的顺序推断。 */
  projectDir?: string
  /** 兼容旧项目的 Python 解释器；自带 Rust 二进制可用时不会使用。 */
  python?: string
  /** 显式覆盖 Rust 引擎路径，优先于插件自带二进制。 */
  engineBinary?: string
  /** 自动看板端口，默认 8765；面板地址可手动覆盖。 */
  dashboardPort?: number
}

interface ToolSpec {
  name: string
  description: string
  parameters: Record<string, unknown>
  output: Record<string, unknown>
  execute: (args: Record<string, unknown>) => Promise<{ content: string }>
}

const textOutput = {
  schema: { type: 'string' as const },
  render: (value: unknown) => (typeof value === 'string' ? value : String(value)),
}

function str(value: unknown): string {
  return typeof value === 'string' ? value.trim() : ''
}

/** 把引擎报错收敛成用户看得懂的一句话，保留原文关键部分。 */
export function toUserError(error: unknown): Error {
  const message = error instanceof Error ? error.message : String(error)
  const detail = message.replace(/\s+/g, ' ').trim()
  return new Error(detail || '架构引擎执行失败，且没有给出原因。')
}

function required(args: Record<string, unknown>, key: string, toolName: string): string {
  const value = str(args[key])
  if (!value) {
    throw new Error(`${toolName} 缺少必填参数 ${key}。`)
  }
  return value
}

/** 把外部参数规范成 MCP 的入参命名，CLI 回退也从这一份映射。 */
function normalizeFocus(args: Record<string, unknown>): Record<string, unknown> {
  const normalized: Record<string, unknown> = {}
  if (str(args.node)) normalized.node_id = str(args.node)
  if (str(args.scope)) normalized.scope = str(args.scope)
  return normalized
}

function normalizeFacts(args: Record<string, unknown>): Record<string, unknown> {
  const normalized: Record<string, unknown> = {}
  if (str(args.node)) normalized.node_id = str(args.node)
  if (args.all) normalized.all = true
  if (args.with_superseded) normalized.with_superseded = true
  return normalized
}

function normalizeCollapse(args: Record<string, unknown>): Record<string, unknown> {
  const normalized: Record<string, unknown> = {
    node_id: required(args, 'node', 'arch_collapse'),
    label: required(args, 'label', 'arch_collapse'),
    spec: required(args, 'spec', 'arch_collapse'),
  }
  if (str(args.stage)) normalized.stage = str(args.stage)
  if (str(args.role)) normalized.role = str(args.role)
  if (str(args.scope)) normalized.scope = str(args.scope)
  return normalized
}

function normalizeAddNode(args: Record<string, unknown>): Record<string, unknown> {
  const normalized: Record<string, unknown> = {
    node_id: required(args, 'node', 'arch_add_node'),
    label: required(args, 'label', 'arch_add_node'),
    spec: required(args, 'spec', 'arch_add_node'),
  }
  if (str(args.status)) normalized.status = str(args.status)
  if (str(args.after)) normalized.after_node = str(args.after)
  if (str(args.before)) normalized.before_node = str(args.before)
  if (str(args.scope)) normalized.scope = str(args.scope)
  return normalized
}

export function createReadTools(caller: ArchCaller): ToolSpec[] {
  return [
    {
      name: 'arch_status',
      description: '看当前推演进度：阶段、节点数、焦点、下一步建议。只读，不写盘。',
      parameters: { type: 'object', additionalProperties: false, properties: {} },
      output: textOutput,
      execute: () => caller.call('arch_status', {}),
    },
    {
      name: 'arch_focus',
      description:
        '取当前推演焦点的 1-Hop 切片：这个节点该做什么、能做到什么程度、为什么卡住。可聚焦到某个节点或子系统。只读。',
      parameters: {
        type: 'object',
        additionalProperties: false,
        properties: {
          node: { type: 'string', description: '节点 id，可选' },
          scope: { type: 'string', description: '子系统超级节点 id，可选' },
        },
      },
      output: textOutput,
      execute: (args) => caller.call('arch_focus', normalizeFocus(args)),
    },
    {
      name: 'arch_facts',
      description: '取已核实的外部事实（硬约束）。可按节点过滤，也可包含已被取代的旧记录。只读。',
      parameters: {
        type: 'object',
        additionalProperties: false,
        properties: {
          node: { type: 'string', description: '节点 id，可选' },
          all: { type: 'boolean', description: '展开全部事实，而不只是当前切片里的' },
          with_superseded: { type: 'boolean', description: '连同已被取代的旧记录一起返回' },
        },
      },
      output: textOutput,
      execute: (args) => caller.call('arch_facts', normalizeFacts(args)),
    },
  ]
}

/** 首次使用：显式初始化项目状态；绝不静默写盘。 */
export function createInitTools(caller: ArchCaller): ToolSpec[] {
  return [
    {
      name: 'arch_init',
      description: '初始化当前项目的 arch-grower 状态。需要 seed；可选择拓扑、preset 与 basic/advanced 模式。会写盘。',
      parameters: {
        type: 'object',
        additionalProperties: false,
        properties: {
          seed: { type: 'string', description: '用户最初模糊想法的一句话总结（北极星锚点）' },
          topology: { type: 'string', enum: ['pipeline', 'star', 'ring'], description: '可选：顶层拓扑' },
          preset: { type: 'string', enum: ['standard', 'lean', 'agent', 'platform'], description: '可选：项目护栏预设' },
          mode: { type: 'string', enum: ['basic', 'advanced'], description: '可选：项目模式' },
          embed: { type: 'boolean', description: '兼容旧 schema；Rust 引擎不需要内嵌 Python 脚本' },
        },
        required: ['seed'],
      },
      output: textOutput,
      execute: async (args) => {
        const payload: Record<string, unknown> = { seed: required(args, 'seed', 'arch_init') }
        if (str(args.topology)) payload.topology = str(args.topology)
        if (str(args.preset)) payload.preset = str(args.preset)
        if (str(args.mode)) payload.mode = str(args.mode)
        if (args.embed === true) payload.embed = true
        return caller.call('arch_init', payload)
      },
    },
  ]
}

export function createWriteTools(caller: ArchCaller): ToolSpec[] {
  return [
    {
      name: 'arch_collapse',
      description:
        '把一个空洞折叠成实现节点。spec 只能是一句话职责（最多 80 字），实现细节与验收标准另有去处。会写盘。',
      parameters: {
        type: 'object',
        additionalProperties: false,
        properties: {
          node: { type: 'string', description: '要折叠的节点 id' },
          label: { type: 'string', description: '节点名，简短可读' },
          spec: { type: 'string', description: '一句话职责，最多 80 字' },
          stage: { type: 'string', description: '所属阶段，可选' },
          role: { type: 'string', description: '角色：entry / exit / hub / spoke，可选' },
          scope: { type: 'string', description: '子系统超级节点 id，可选' },
        },
        required: ['node', 'label', 'spec'],
      },
      output: textOutput,
      execute: async (args) => caller.call('arch_collapse', normalizeCollapse(args)),
    },
    {
      name: 'arch_add_node',
      description: '在流水线上新增一个节点（默认空洞）。spec 只能是一句话职责（最多 80 字）。会写盘。',
      parameters: {
        type: 'object',
        additionalProperties: false,
        properties: {
          node: { type: 'string', description: '新节点 id' },
          label: { type: 'string', description: '节点名，简短可读' },
          spec: { type: 'string', description: '一句话职责，最多 80 字' },
          status: { type: 'string', description: 'hole / solid / fog，默认 hole' },
          after: { type: 'string', description: '插在哪个节点之后，可选' },
          before: { type: 'string', description: '插在哪个节点之前，可选' },
          scope: { type: 'string', description: '子系统超级节点 id，可选' },
        },
        required: ['node', 'label', 'spec'],
      },
      output: textOutput,
      execute: async (args) => caller.call('arch_add_node', normalizeAddNode(args)),
    },
  ]
}

export function apply(ctx: Context, config: Config = {}): void {
  const projectDir = resolveProjectDir(config.projectDir)
  const python = config.python?.trim() || 'python'
  const stateDir = resolveStateDir(projectDir)
  const binary = config.engineBinary?.trim() || engineBinary(stateDir)
  const dashboard = new DashboardServer({
    projectDir,
    stateDir,
    binary,
    port: config.dashboardPort,
  })
  const baseCaller = createCaller(projectDir, python, binary, undefined, toCliArgs)
  // 初始化成功后启动看板；失败不把已成功的初始化伪装成失败，而是把真实错误交给 agent。
  const caller: ArchCaller = {
    call: async (tool, args) => {
      const result = await baseCaller.call(tool, args)
      if (tool === 'arch_init') {
        const dashboardResult = await dashboard.ensureStarted()
        if (!dashboardResult.ready) {
          return { content: `${result.content}\n\n[DASHBOARD] ${dashboardResult.error ?? '看板未能启动。'}` }
        }
      }
      return result
    },
    close: () => baseCaller.close?.(),
  }
  // 已初始化项目在插件加载时就启动看板；未初始化时这里只返回内部状态，不写盘。
  void dashboard.ensureStarted()

  for (const tool of createEngineTools(caller)) {
    ctx.effect(() =>
      ctx.tools.register(
        defineTool({
          ...tool,
          parameters: mcpParametersToDsh(tool.parameters),
          output: textOutput,
        } as never),
      ),
    )
  }
  // 随包分发的两个技能在插件加载时注册，装完插件技能列表里就有，不必再手工同步。
  ctx.effect(() => registerSkills(ctx))
  // 常驻进程随插件生命周期回收；CLI 回退没有 close，可选。
  ctx.effect(() => () => {
    caller.close?.()
    void dashboard.stop()
  })
}
