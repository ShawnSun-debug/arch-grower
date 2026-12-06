import { createHash } from 'node:crypto'
import { existsSync, readFileSync } from 'node:fs'
import { homedir } from 'node:os'
import { join } from 'node:path'
import { fileURLToPath } from 'node:url'

import { McpSession } from './mcp.js'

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

export function resolveProjectDir(explicit?: string, env: string | undefined = process.env.ARCH_ROOT, cwd: string = process.cwd()): string {
  return explicit?.trim() || env?.trim() || cwd
}

export const PLUGIN_ROOT = fileURLToPath(new URL('../', import.meta.url))

export interface BundledEngineManifest {
  platform: string
  arch: string
  target: string
  file: string
  version: string
  sha256: string
}

export function bundledEnginePath(
  root: string = PLUGIN_ROOT,
  platform: string = process.platform,
  arch: string = process.arch,
): string {
  const exe = platform === 'win32' ? 'arch-grower.exe' : 'arch-grower'
  return join(root, 'bin', `${platform}-${arch}`, exe)
}

/** 读取插件自带的二进制清单；文件或校验不完整时返回 null。 */
export function bundledEngineBinary(
  root: string = PLUGIN_ROOT,
  platform: string = process.platform,
  arch: string = process.arch,
): string | null {
  const binary = bundledEnginePath(root, platform, arch)
  const manifestPath = join(root, 'bin', `${platform}-${arch}`, 'manifest.json')
  if (!existsSync(binary) || !existsSync(manifestPath)) return null
  try {
    const manifest = JSON.parse(readFileSync(manifestPath, 'utf8')) as BundledEngineManifest
    if (manifest.file && manifest.file !== binary.split(/[\\/]/).pop()) return null
    const digest = createHash('sha256').update(readFileSync(binary)).digest('hex')
    return digest === manifest.sha256 ? binary : null
  } catch {
    return null
  }
}

/** 自带二进制不可用时的可操作诊断，供 spawn 前错误和测试使用。 */
export function bundledEngineProblem(
  root: string = PLUGIN_ROOT,
  platform: string = process.platform,
  arch: string = process.arch,
): string {
  const binary = bundledEnginePath(root, platform, arch)
  const manifestPath = join(root, 'bin', `${platform}-${arch}`, 'manifest.json')
  return `插件没有可用的 ${platform}-${arch} Rust 引擎。期望二进制：${binary}；期望清单：${manifestPath}。请安装包含该平台产物的 dsh-arch-grower 版本，或通过 engineBinary / ARCH_GROWER_BIN 指向调试构建。`
}

/** 定位 Rust 引擎二进制：显式配置 → ARCH_GROWER_BIN → 插件自带 → 旧项目状态目录。 */
export function engineBinary(
  stateDir: string,
  explicit: string | null = null,
  pluginRoot: string = PLUGIN_ROOT,
): string | null {
  const candidates = [
    explicit,
    process.env.ARCH_GROWER_BIN?.trim(),
    bundledEngineBinary(pluginRoot),
    // 状态目录未知时不能 join：候选是急切求值的，undefined 会让整个查找抛异常，
    // 而不是继续回落到后面的候选（外部调用方可能只传 pluginRoot）。
    stateDir
      ? join(stateDir, 'scripts', process.platform === 'win32' ? 'arch-grower.exe' : 'arch-grower')
      : null,
  ]
  for (const candidate of candidates) {
    if (candidate && existsSync(candidate)) return candidate
  }
  return null
}

/** CLI 回退执行器：老项目没有 Rust 二进制时仍可显式走内嵌 Python。 */
export function makeRunner(
  projectDir: string,
  python: string,
  stateDir: string = resolveStateDir(projectDir),
  binary: string | null = null,
  pluginRoot: string = PLUGIN_ROOT,
): Runner {
  const script = join(stateDir, 'scripts', 'arch_cli.py')
  const engine = binary || engineBinary(stateDir, null, pluginRoot)
  return async (args: string[]) => {
    if (!engine && !existsSync(script)) {
      throw new Error(
        `${projectDir} 里没有可用的 arch-grower 引擎。` +
          `\n${bundledEngineProblem(pluginRoot)}` +
          `\n旧项目的内嵌脚本也不存在：${script}` +
          '\n下一步：安装包含当前平台引擎的插件版本，或设置 engineBinary / ARCH_GROWER_BIN。',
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
      child.stdout?.on('data', (chunk: string) => { stdout += chunk })
      child.stderr?.on('data', (chunk: string) => { stderr += chunk })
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

/** 常驻 MCP 调用器：进程复用，单次调用约 1–2ms。 */
export function createMcpCaller(
  projectDir: string,
  python: string,
  stateDir: string = resolveStateDir(projectDir),
  binary: string | null = null,
): ArchCaller {
  const launch = binary ? { command: binary, args: ['mcp'], env: { ARCH_STATE_DIR: stateDir } } : null
  const session = new McpSession(projectDir, python, join(stateDir, 'scripts', 'arch_mcp.py'), undefined, launch)
  return {
    call: (tool, args) => session.call(tool, args),
    close: () => session.close(),
  }
}

function storeHome(): string {
  const explicit = process.env.ARCH_STORE_HOME?.trim()
  if (explicit) return explicit
  return join(homedir(), '.arch-grower')
}

/** 状态目录可能在工作区之外：环境变量 → 工作区 .arch → 全局索引 → 工作区 .arch。 */
export function resolveStateDir(projectDir: string): string {
  const explicit = process.env.ARCH_STATE_DIR?.trim()
  if (explicit) return explicit
  const local = join(projectDir, '.arch')
  if (existsSync(local)) return local
  const indexFile = join(storeHome(), 'index.json')
  try {
    if (existsSync(indexFile)) {
      const data = JSON.parse(readFileSync(indexFile, 'utf8')) as {
        projects?: Record<string, { state_dir?: string } | string>
      }
      const key = projectDir.replace(/\\/g, '/').toLowerCase()
      const hit = data.projects?.[key]
      // 索引值为 { state_dir, project_root }；兼容早期直接存字符串的写法。
      const stateDir = typeof hit === 'string' ? hit : hit?.state_dir
      if (stateDir && existsSync(stateDir)) return stateDir
    }
  } catch {
    // 索引损坏时当作没有，退回工作区路径，让调用方给出初始化提示。
  }
  return local
}

/** 优先常驻 MCP；缺服务端脚本时回退到 CLI，保证老项目可用。 */
/** 默认 CLI 参数映射；MCP 不可用或调试时复用这一份。 */
export function toCliArgs(tool: string, args: Record<string, unknown>): string[] {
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
    case 'arch_init': {
      const argv = ['init', '--seed', String(args.seed)]
      flag(argv, 'topology', '--topology')
      flag(argv, 'preset', '--preset')
      flag(argv, 'mode', '--mode')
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

export type CliArgTranslator = (tool: string, args: Record<string, unknown>) => string[]

/** CLI 回退调用器：每次调用起一个进程，参数映射由插件入口注入。 */
export function createCliCaller(run: Runner, translate: CliArgTranslator = toCliArgs): ArchCaller {
  return {
    call: (tool, args) => runCli(run, translate(tool, args)),
  }
}

/** 优先常驻 MCP；缺服务端脚本时回退到 CLI，保证老项目可用。 */
export function createCaller(
  projectDir: string,
  python: string,
  binary: string | null = null,
  pluginRoot: string = PLUGIN_ROOT,
  translate?: CliArgTranslator,
): ArchCaller {
  const stateDir = resolveStateDir(projectDir)
  const bin = binary || engineBinary(stateDir, null, pluginRoot)
  if (bin) return createMcpCaller(projectDir, python, stateDir, bin)
  if (existsSync(join(stateDir, 'scripts', 'arch_mcp.py'))) return createMcpCaller(projectDir, python, stateDir)
  const run = makeRunner(projectDir, python, stateDir, bin, pluginRoot)
  if (!translate) {
    return {
      call: async (tool) => {
        throw new Error(`没有可用的 MCP 服务端，且工具 ${tool} 没有 CLI 参数映射。请设置 engineBinary / ARCH_GROWER_BIN。`)
      },
    }
  }
  return createCliCaller(run, translate)
}

export async function archStatus(run: Runner): Promise<{ content: string }> {
  return runCli(run, ['status'])
}
