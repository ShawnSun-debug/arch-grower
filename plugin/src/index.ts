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

export function apply(ctx: Context, config: Config = {}): void {
  const projectDir = resolveProjectDir(config.projectDir)
  const python = config.python?.trim() || 'python'
  const run = makeRunner(projectDir, python)

  for (const tool of createReadTools(run)) {
    ctx.effect(() => ctx.tools.register(defineTool(tool as never)))
  }
}
