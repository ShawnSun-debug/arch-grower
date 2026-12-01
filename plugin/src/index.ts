import { spawn } from 'node:child_process'
import { existsSync } from 'node:fs'
import { join } from 'node:path'
import type { Context } from '@deepseek-ai/cordis'
import { defineTool } from '@deepseek-ai/dsh-tools'

export const name = 'arch-grower'
export const inject = ['tools']

export interface Config {
  /** 项目根目录；缺省时依次看 ARCH_ROOT 与会话 cwd。 */
  projectDir?: string
  /** Python 可执行文件，缺省 python。 */
  python?: string
}

export interface RunResult {
  code: number
  stdout: string
  stderr: string
}

/** 唯一对外接缝：给定命令行参数，返回退出码与输出。测试用它注入假实现。 */
export type Runner = (args: string[]) => Promise<RunResult>

const textOutput = {
  schema: {
    type: 'object',
    additionalProperties: false,
    properties: { content: { type: 'string', required: true } },
  } as const,
  render: (_args: unknown, value: { content: string }) => [{ type: 'text' as const, text: value.content }],
}

/** 项目目录解析顺序：显式配置 > ARCH_ROOT > 当前工作目录。 */
export function resolveProjectDir(
  explicit?: string,
  env: Record<string, string | undefined> = process.env,
  cwd: string = process.cwd(),
): string {
  const configured = explicit?.trim()
  if (configured) {
    return configured
  }
  const fromEnv = env.ARCH_ROOT?.trim()
  if (fromEnv) {
    return fromEnv
  }
  return cwd
}

/** 把引擎的失败变成可操作的一句话，原文照给，不改写。 */
export function toUserError(result: RunResult): string {
  const detail = (result.stderr || result.stdout).trim()
  return detail || `arch_cli 退出码 ${result.code}`
}

/** 子进程 runner：在项目目录下调用内嵌 CLI。 */
export function makeRunner(projectDir: string, python: string): Runner {
  const cli = join(projectDir, '.arch', 'scripts', 'arch_cli.py')
  return (args) => {
    if (!existsSync(cli)) {
      return Promise.resolve({
        code: -1,
        stdout: '',
        stderr:
          `没找到 ${cli}。这个项目还没有内嵌引擎：先在项目根目录运行 ` +
          '`python -m arch_grower bootstrap`，或把本插件的 projectDir 指向已有 .arch 的项目。',
      })
    }
    return new Promise<RunResult>((resolve, reject) => {
      const child = spawn(python, [cli, ...args], { cwd: projectDir, windowsHide: true })
      let stdout = ''
      let stderr = ''
      child.stdout.on('data', (chunk: Buffer | string) => {
        stdout += String(chunk)
      })
      child.stderr.on('data', (chunk: Buffer | string) => {
        stderr += String(chunk)
      })
      child.on('error', reject)
      child.on('close', (code: number | null) => {
        resolve({ code: code ?? -1, stdout, stderr })
      })
    })
  }
}

/** 跑一条 CLI 命令；失败时抛引擎原文。 */
export async function runCli(run: Runner, args: string[]): Promise<{ content: string }> {
  const result = await run(args)
  if (result.code !== 0) {
    throw new Error(toUserError(result))
  }
  return { content: result.stdout.trim() }
}

function str(value: unknown): string {
  return typeof value === 'string' ? value.trim() : ''
}

export interface ToolSpec {
  name: string
  description: string
  parameters: Record<string, unknown>
  output: typeof textOutput
  execute: (args: Record<string, unknown>) => Promise<{ content: string }>
}

/** 只读工具集合。新增工具只加数据，不重复样板。 */
export function createReadTools(run: Runner): ToolSpec[] {
  return [
    {
      name: 'arch_status',
      description: '读取 arch-grower 项目的架构状态：阶段、节点数、当前焦点与下一步建议。只读。',
      parameters: { type: 'object', additionalProperties: false, properties: {} },
      output: textOutput,
      execute: () => runCli(run, ['status']),
    },
    {
      name: 'arch_focus',
      description:
        '取当前推演焦点：该做什么、能做多少、为什么被卡住。可聚焦到某个节点或某个子系统。只读。',
      parameters: {
        type: 'object',
        additionalProperties: false,
        properties: {
          node: { type: 'string', description: '聚焦到某个节点 id，留空则用全局焦点' },
          scope: { type: 'string', description: '子系统超级节点 id，留空表示顶层' },
        },
      },
      output: textOutput,
      execute: (args) => {
        const argv = ['focus']
        const node = str(args.node)
        const scope = str(args.scope)
        if (node) {
          argv.push('--node', node)
        }
        if (scope) {
          argv.push('--in', scope)
        }
        return runCli(run, argv)
      },
    },
    {
      name: 'arch_facts',
      description: '读取已核实的 constrains/facts 记录，用来确认实现时不能违反的外部约束。只读。',
      parameters: {
        type: 'object',
        additionalProperties: false,
        properties: {
          node: { type: 'string', description: '只看某个节点的记录' },
          all: { type: 'boolean', description: '包含全部节点，而不只是当前焦点' },
          withSuperseded: { type: 'boolean', description: '同时列出已被取代的旧记录' },
        },
      },
      output: textOutput,
      execute: (args) => {
        const argv = ['facts']
        const node = str(args.node)
        if (node) {
          argv.push('--node', node)
        }
        if (args.all === true) {
          argv.push('--all')
        }
        if (args.withSuperseded === true) {
          argv.push('--with-superseded')
        }
        return runCli(run, argv)
      },
    },
  ]
}

/** 为兼容既有调用保留：只跑 status。 */
export async function archStatus(run: Runner): Promise<{ content: string }> {
  return runCli(run, ['status'])
}

function required(args: Record<string, unknown>, key: string, toolName: string): string {
  const value = str(args[key])
  if (!value) {
    throw new Error(`${toolName} 缺少必填参数 ${key}。`)
  }
  return value
}

function optionalFlag(argv: string[], args: Record<string, unknown>, key: string, flag: string): void {
  const value = str(args[key])
  if (value) {
    argv.push(flag, value)
  }
}

/** 写工具集合。写盘前的校验（80 字上限、熔断、不变式）由引擎负责，这里只做必填前置。 */
export function createWriteTools(run: Runner): ToolSpec[] {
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
      execute: async (args) => {
        const argv = [
          'collapse',
          '--node',
          required(args, 'node', 'arch_collapse'),
          '--label',
          required(args, 'label', 'arch_collapse'),
          '--spec',
          required(args, 'spec', 'arch_collapse'),
        ]
        optionalFlag(argv, args, 'stage', '--stage')
        optionalFlag(argv, args, 'role', '--role')
        optionalFlag(argv, args, 'scope', '--in')
        return runCli(run, argv)
      },
    },
    {
      name: 'arch_add_node',
      description:
        '在流水线上新增一个节点（默认空洞）。spec 只能是一句话职责（最多 80 字）。会写盘。',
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
      execute: async (args) => {
        const argv = [
          'add-node',
          '--node',
          required(args, 'node', 'arch_add_node'),
          '--label',
          required(args, 'label', 'arch_add_node'),
          '--spec',
          required(args, 'spec', 'arch_add_node'),
        ]
        optionalFlag(argv, args, 'status', '--status')
        optionalFlag(argv, args, 'after', '--after')
        optionalFlag(argv, args, 'before', '--before')
        optionalFlag(argv, args, 'scope', '--in')
        return runCli(run, argv)
      },
    },
  ]
}

export function apply(ctx: Context, config: Config = {}): void {
  const projectDir = resolveProjectDir(config.projectDir)
  const python = config.python?.trim() || 'python'
  const run = makeRunner(projectDir, python)

  for (const tool of [...createReadTools(run), ...createWriteTools(run)]) {
    ctx.effect(() => ctx.tools.register(defineTool(tool as never)))
  }
}
