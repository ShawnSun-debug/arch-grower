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

const output = {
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

/** 只读：当前项目状态。 */
export async function archStatus(run: Runner): Promise<{ content: string }> {
  const result = await run(['status'])
  if (result.code !== 0) {
    throw new Error(toUserError(result))
  }
  return { content: result.stdout.trim() }
}

export function apply(ctx: Context, config: Config = {}): void {
  const projectDir = resolveProjectDir(config.projectDir)
  const python = config.python?.trim() || 'python'
  const run = makeRunner(projectDir, python)

  ctx.effect(() =>
    ctx.tools.register(
      defineTool({
        name: 'arch_status',
        description:
          '读取 arch-grower 项目的架构状态：阶段、节点数、当前焦点与下一步建议。只读。',
        parameters: {},
        output,
        async execute() {
          return archStatus(run)
        },
      }),
    ),
  )
}
