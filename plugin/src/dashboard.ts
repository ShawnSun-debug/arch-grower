//! 插件拥有的 Rust 看板服务生命周期；不依赖 DSH 或 React。
import { spawn, type ChildProcessWithoutNullStreams } from 'node:child_process'
import { existsSync } from 'node:fs'
import { get as httpGet } from 'node:http'
import { join } from 'node:path'

export interface DashboardResult {
  ready: boolean
  reused: boolean
  baseUrl: string
  error?: string
}

export interface DashboardOptions {
  projectDir: string
  stateDir: string
  binary: string | null
  port?: number
  startupTimeoutMs?: number
}

const DEFAULT_PORT = 8765

function sleep(ms: number): Promise<void> {
  return new Promise((resolve) => setTimeout(resolve, ms))
}

/** 只接受真正的 arch-grower `/api/rev` 响应，避免把任意同端口 HTTP 服务当成看板。 */
export function probeDashboard(baseUrl: string, timeoutMs = 1200): Promise<boolean> {
  return new Promise((resolve) => {
    let settled = false
    const finish = (value: boolean): void => {
      if (!settled) {
        settled = true
        resolve(value)
      }
    }
    const request = httpGet(
      new URL('api/rev', baseUrl),
      { agent: false, headers: { Connection: 'close' } },
      (response) => {
        if (response.statusCode !== 200) {
          response.resume()
          finish(false)
          return
        }
        response.setEncoding('utf8')
        let body = ''
        response.on('data', (chunk: string) => { if (body.length < 4096) body += chunk })
        response.on('end', () => {
          try {
            const payload = JSON.parse(body) as { rev?: unknown }
            finish(typeof payload.rev === 'number')
          } catch {
            finish(false)
          }
        })
      },
    )
    request.setTimeout(timeoutMs, () => {
      request.destroy()
      finish(false)
    })
    request.on('error', () => finish(false))
  })
}

/** 一个插件实例只管理一个项目看板；外部已启动的健康服务会被复用且不会误杀。 */
export class DashboardServer {
  readonly projectDir: string
  readonly stateDir: string
  readonly binary: string | null
  readonly port: number
  readonly baseUrl: string
  private readonly startupTimeoutMs: number
  private child: ChildProcessWithoutNullStreams | null = null
  private starting: Promise<DashboardResult> | null = null
  private lastError = ''
  private output = ''

  constructor(options: DashboardOptions) {
    this.projectDir = options.projectDir
    this.stateDir = options.stateDir
    this.binary = options.binary
    this.port = options.port ?? DEFAULT_PORT
    this.startupTimeoutMs = options.startupTimeoutMs ?? 6000
    this.baseUrl = `http://127.0.0.1:${this.port}/`
  }

  get error(): string {
    return this.lastError
  }

  get owned(): boolean {
    return this.child !== null
  }

  async ensureStarted(): Promise<DashboardResult> {
    if (this.starting) return this.starting
    this.starting = this.startInternal().finally(() => {
      this.starting = null
    })
    return this.starting
  }

  private async startInternal(): Promise<DashboardResult> {
    if (this.child && !this.child.killed) {
      if (await probeDashboard(this.baseUrl)) {
        this.lastError = ''
        return { ready: true, reused: false, baseUrl: this.baseUrl }
      }
      return this.waitUntilReady()
    }
    if (await probeDashboard(this.baseUrl)) {
      this.lastError = ''
      return { ready: true, reused: true, baseUrl: this.baseUrl }
    }
    if (!existsSync(join(this.stateDir, 'graph.json'))) {
      this.lastError = `项目尚未初始化：缺少 ${join(this.stateDir, 'graph.json')}`
      return { ready: false, reused: false, baseUrl: this.baseUrl, error: this.lastError }
    }
    if (!this.binary) {
      this.lastError = '没有可用的 Rust 引擎二进制，无法自动启动看板。'
      return { ready: false, reused: false, baseUrl: this.baseUrl, error: this.lastError }
    }

    this.output = ''
    this.lastError = ''
    const child = spawn(
      this.binary,
      ['serve', '--port', String(this.port), '--state-dir', this.stateDir],
      {
        cwd: this.projectDir,
        env: { ...process.env, ARCH_ROOT: this.projectDir, ARCH_STATE_DIR: this.stateDir },
        stdio: ['pipe', 'pipe', 'pipe'],
      },
    )
    this.child = child
    child.stdout.setEncoding('utf8')
    child.stderr.setEncoding('utf8')
    child.stdout.on('data', (chunk: string) => { this.output = (this.output + chunk).slice(-8000) })
    child.stderr.on('data', (chunk: string) => { this.output = (this.output + chunk).slice(-8000) })
    child.on('error', (error) => {
      this.lastError = `看板进程启动失败：${error.message}`
      this.child = null
    })
    child.on('exit', (code, signal) => {
      if (this.child === child) this.child = null
      if (!this.lastError && code !== 0) {
        this.lastError = `看板进程退出（code=${code ?? 'null'}, signal=${signal ?? 'null'}）：${this.output.trim()}`
      }
    })
    return this.waitUntilReady()
  }

  private async waitUntilReady(): Promise<DashboardResult> {
    const deadline = Date.now() + this.startupTimeoutMs
    while (Date.now() < deadline) {
      if (await probeDashboard(this.baseUrl)) {
        return { ready: true, reused: false, baseUrl: this.baseUrl }
      }
      if (!this.child && this.lastError) break
      await sleep(100)
    }
    const error = this.lastError || `看板在 ${this.startupTimeoutMs}ms 内未就绪：${this.output.trim() || '没有输出'}`
    this.lastError = error
    await this.stop()
    return { ready: false, reused: false, baseUrl: this.baseUrl, error }
  }

  /** 只终止本实例启动的进程；复用的外部示例保持运行。 */
  async stop(): Promise<void> {
    const child = this.child
    if (!child) return
    this.child = null
    try {
      child.stdin.end()
      child.kill()
    } catch {
      // 已经退出时无需处理。
    }
    await Promise.race([
      new Promise<void>((resolve) => child.once('exit', () => resolve())),
      sleep(1500),
    ])
  }
}
