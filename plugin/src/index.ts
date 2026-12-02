import { existsSync, readFileSync } from 'node:fs'
import { homedir } from 'node:os'
import { join } from 'node:path'

import { defineTool } from '@deepseek-ai/dsh-tools'
import type { Context } from '@deepseek-ai/cordis'

import { McpSession } from './mcp.js'
import { registerSkills } from './skills.js'

export { McpSession } from './mcp.js'
export { createSkillProvider, splitFrontmatter } from './skills.js'
export type { LoadedSkill, SkillCandidate, SkillProvider } from './skills.js'

export const name = 'arch-grower'

export const inject = ['tools', 'skills']

export interface Config {
  /** 目标项目根目录；留空时按 ARCH_ROOT → 会话工作目录 的顺序推断。 */
  projectDir?: string
  /** Python 解释器，默认 `python`。 */
  python?: string
  /** Rust 引擎二进制路径；留空时依次找 ARCH_GROWER_BIN、<stateDir>/scripts/arch-grower[.exe]。 */
  engineBinary?: string
}

export interface RunResult {
  code: number
  stdout: string
  stderr: string
}

export type Runner = (args: string[]) => Promise<RunResult>

/** 工具调用器：常驻 MCP 与 CLI 回退都实现这一接口。 */
export interface ArchCaller {
  call(tool: string, args: Record<string, unknown>): Promise<{ content: string }>
  close?(): void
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

export function resolveProjectDir(explicit?: string, env: string | undefined = process.env.ARCH_ROOT, cwd: string = process.cwd()): string {
  const candidate = explicit?.trim() || env?.trim() || cwd
  return candidate
}

/** 定位 Rust 引擎二进制：显式配置 → ARCH_GROWER_BIN → 状态目录内。 */
export function engineBinary(stateDir: string, explicit: string | null = null): string | null {
  const candidates = [
    explicit,
    process.env.ARCH_GROWER_BIN?.trim(),
    join(stateDir, 'scripts', process.platform === 'win32' ? 'arch-grower.exe' : 'arch-grower'),
  ]
  for (const candidate of candidates) {
    if (candidate && existsSync(candidate)) {
      return candidate
    }
  }
  return null
}

/** CLI 回退执行器：老项目没有 arch_mcp.py 时仍然可用。 */
export function makeRunner(
  projectDir: string,
  python: string,
  stateDir: string = join(projectDir, '.arch'),
  binary: string | null = null,
): Runner {
  const script = join(stateDir, 'scripts', 'arch_cli.py')
  const engine = binary || engineBinary(stateDir)
  return async (args: string[]) => {
    if (!engine && !existsSync(script)) {
      throw new Error(
        `${projectDir} 里没有可用的 arch-grower 状态目录（找过 ${stateDir}）。` +
          '先跑 /setup-arch-grower 初始化，或把插件配置的 projectDir 指到已配置的项目。',
      )
    }
    const { spawn } = await import('node:child_process')
    const command = engine ?? python
    const commandArgs = engine ? args : [script, ...args]
    const env = engine ? { ...process.env, ARCH_STATE_DIR: stateDir } : process.env
    return new Promise<RunResult>((resolve, reject) => {
      const child = spawn(command, commandArgs, { cwd: projectDir, env })
      let stdout = ''
      let stderr = ''
      child.stdout?.setEncoding('utf8')
      child.stderr?.setEncoding('utf8')
      child.stdout?.on('data', (chunk: string) => {
        stdout += chunk
      })
      child.stderr?.on('data', (chunk: string) => {
        stderr += chunk
      })
      child.on('error', (error) => reject(new Error(`无法运行 ${command}：${error.message}`)))
      child.on('close', (code) => resolve({ code: code ?? 1, stdout, stderr }))
    })
  }
}

export async function runCli(run: Runner, args: string[]): Promise<{ content: string }> {
  const result = await run(args)
  if (result.code !== 0) {
    const detail = (result.stderr || result.stdout).trim()
    throw new Error(detail || `arch ${args[0]} 执行失败（退出码 ${result.code}）。`)
  }
  return { content: result.stdout.trim() }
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

/** 把规范化后的参数翻成 CLI 旗标（仅回退路径使用）。 */
function toCliArgs(tool: string, args: Record<string, unknown>): string[] {
  const flag = (argv: string[], key: string, name: string): void => {
    const value = args[key]
    if (typeof value === 'string' && value) argv.push(name, value)
  }
  switch (tool) {
    case 'arch_status':
      return ['status']
    case 'arch_focus': {
      const argv = ['focus']
      flag(argv, 'node_id', '--node')
      flag(argv, 'scope', '--in')
      return argv
    }
    case 'arch_facts': {
      const argv = ['facts']
      flag(argv, 'node_id', '--node')
      if (args.all) argv.push('--all')
      if (args.with_superseded) argv.push('--with-superseded')
      return argv
    }
    case 'arch_collapse': {
      const argv = ['collapse', '--node', String(args.node_id), '--label', String(args.label), '--spec', String(args.spec)]
      flag(argv, 'stage', '--stage')
      flag(argv, 'role', '--role')
      flag(argv, 'scope', '--in')
      return argv
    }
    case 'arch_add_node': {
      const argv = ['add-node', '--node', String(args.node_id), '--label', String(args.label), '--spec', String(args.spec)]
      flag(argv, 'status', '--status')
      flag(argv, 'after_node', '--after')
      flag(argv, 'before_node', '--before')
      flag(argv, 'scope', '--in')
      return argv
    }
    default:
      throw new Error(`未知工具 ${tool}。`)
  }
}

/** CLI 回退调用器：每次调用起一个进程（老项目没有 MCP 服务端时使用）。 */
export function createCliCaller(run: Runner): ArchCaller {
  return {
    call: (tool, args) => runCli(run, toCliArgs(tool, args)),
  }
}

/** 常驻 MCP 调用器：进程复用，单次调用约 1–2ms。 */
export function createMcpCaller(
  projectDir: string,
  python: string,
  stateDir: string = join(projectDir, '.arch'),
  binary: string | null = null,
): ArchCaller {
  const launch = binary
    ? { command: binary, args: ['mcp'], env: { ARCH_STATE_DIR: stateDir } }
    : null
  const session = new McpSession(projectDir, python, join(stateDir, 'scripts', 'arch_mcp.py'), undefined, launch)
  return {
    call: (tool, args) => session.call(tool, args),
    close: () => session.close(),
  }
}

/** 外部状态仓库根：与服务端同款规则（ARCH_STORE_HOME → ~/.arch-grower）。 */
function storeHome(): string {
  const explicit = process.env.ARCH_STORE_HOME?.trim()
  if (explicit) {
    return explicit
  }
  return join(homedir(), '.arch-grower')
}

/** 状态目录可能在工作区之外：环境变量 → 工作区 .arch → 全局索引 → 工作区 .arch。 */
export function resolveStateDir(projectDir: string): string {
  const explicit = process.env.ARCH_STATE_DIR?.trim()
  if (explicit) {
    return explicit
  }
  const local = join(projectDir, '.arch')
  if (existsSync(local)) {
    return local
  }
  const indexFile = join(storeHome(), 'index.json')
  try {
    if (existsSync(indexFile)) {
      const data = JSON.parse(readFileSync(indexFile, 'utf8')) as { projects?: Record<string, string> }
      const key = projectDir.replace(/\\/g, '/').toLowerCase()
      const hit = data.projects?.[key]
      if (hit && existsSync(hit)) {
        return hit
      }
    }
  } catch {
    // 索引损坏时当作没有，退回工作区路径，让下面的报错提示初始化。
  }
  return local
}

/** 优先常驻 MCP；缺服务端脚本时回退到 CLI，保证老项目可用。 */
export function createCaller(projectDir: string, python: string, binary: string | null = null): ArchCaller {
  const stateDir = resolveStateDir(projectDir)
  const bin = binary || engineBinary(stateDir)
  if (bin) {
    return createMcpCaller(projectDir, python, stateDir, bin)
  }
  if (existsSync(join(stateDir, 'scripts', 'arch_mcp.py'))) {
    return createMcpCaller(projectDir, python, stateDir)
  }
  return createCliCaller(makeRunner(projectDir, python, stateDir, bin))
}

/** 为兼容既有调用保留：只跑 status。 */
export async function archStatus(run: Runner): Promise<{ content: string }> {
  return runCli(run, ['status'])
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
  const caller = createCaller(projectDir, python, config.engineBinary?.trim() || null)

  for (const tool of [...createReadTools(caller), ...createWriteTools(caller)]) {
    ctx.effect(() => ctx.tools.register(defineTool(tool as never)))
  }
  // 随包分发的两个技能在插件加载时注册，装完插件技能列表里就有，不必再手工同步。
  ctx.effect(() => registerSkills(ctx))
  // 常驻进程随插件生命周期回收；CLI 回退没有 close，可选。
  ctx.effect(() => () => caller.close?.())
}
