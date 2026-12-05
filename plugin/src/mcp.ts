import { spawn, type ChildProcessWithoutNullStreams } from 'node:child_process'

export interface CallResult {
  content: string
}

interface Pending {
  resolve: (value: unknown) => void
  reject: (error: Error) => void
  timer: ReturnType<typeof setTimeout>
}

const PROTOCOL_VERSION = '2024-11-05'
const DEFAULT_TIMEOUT_MS = 30_000

/**
 * 常驻 MCP 会话：进程只起一次，之后每次工具调用只是一次 JSON-RPC 往返。
 *
 * 每调用一次就新起 CLI 进程要付完整解释器启动成本（本机实测 ~150ms），
 * 常驻后单次请求约 1–2ms。进程崩了就标记为失效，下次调用重新拉起，不影响后续。
 */
export class McpSession {
  private child: ChildProcessWithoutNullStreams | null = null
  private buffer = ''
  private nextId = 1
  private readonly pending = new Map<number, Pending>()
  private ready: Promise<void> | null = null
  private disposed = false

  constructor(
    private readonly projectDir: string,
    private readonly python: string,
    private readonly scriptPath: string,
    private readonly timeoutMs: number = DEFAULT_TIMEOUT_MS,
    /** 优先走 Rust 二进制时的启动方式。 */
    private readonly launch: { command: string; args: string[]; env?: Record<string, string> } | null = null,
  ) {}

  /** 当前服务端进程号；为 null 表示尚未启动或已退出（测试用来验证进程复用）。 */
  get pid(): number | null {
    return this.child?.pid ?? null
  }

  async call(tool: string, args: Record<string, unknown>): Promise<CallResult> {
    await this.ensureReady()
    const response = await this.request('tools/call', { name: tool, arguments: args })
    const payload = response as { isError?: boolean; content?: Array<{ text?: string }> }
    const text = payload.content?.map((item) => item.text ?? '').join('') ?? ''
    if (payload.isError) {
      throw new Error(text.trim() || `${tool} 执行失败（服务端未给出原因）。`)
    }
    return { content: text }
  }

  close(): void {
    this.disposed = true
    this.failAll(new Error('MCP 会话已关闭。'))
    const child = this.child
    this.child = null
    this.ready = null
    if (!child) return
    // 顺序很关键：先关流再 kill。子进程的 stdio 是管道，只要管道还开着
    // Node 的事件循环就不会退出——在 Windows 上表现为「测试全过但进程挂住」。
    try {
      child.stdout?.destroy()
      child.stderr?.destroy()
      child.stdin?.end()
    } catch {
      // 流可能已经关闭，忽略
    }
    try {
      child.kill()
    } catch {
      // 进程可能已经退出
    }
  }

  private async ensureReady(): Promise<void> {
    if (this.disposed) {
      throw new Error('MCP 会话已关闭。')
    }
    if (this.child && !this.child.killed) {
      if (this.ready) {
        return this.ready
      }
    }
    this.ready = this.start()
    return this.ready
  }

  private async start(): Promise<void> {
    this.buffer = ''
    this.child = spawn(this.launch?.command ?? this.python, this.launch?.args ?? [this.scriptPath], {
      cwd: this.projectDir,
      env: { ...process.env, ARCH_ROOT: this.projectDir, ...(this.launch?.env ?? {}) },
      stdio: ['pipe', 'pipe', 'pipe'],
    })

    const child = this.child
    child.stdout.setEncoding('utf8')
    child.stdout.on('data', (chunk: string) => this.onData(chunk))
    child.stderr.on('data', () => {
      // 服务端诊断信息不进入工具结果，避免污染用户看到的正文。
    })
    child.on('error', (error) => this.failAll(new Error(`无法启动架构服务端：${error.message}`)))
    child.on('exit', () => {
      this.child = null
      this.ready = null
      this.failAll(new Error('架构服务端意外退出，下次调用会重新拉起。'))
    })

    await this.request('initialize', {
      protocolVersion: PROTOCOL_VERSION,
      capabilities: {},
      clientInfo: { name: 'dsh-arch-grower', version: '0.4.0' },
    })
  }

  private request(method: string, params: Record<string, unknown>): Promise<unknown> {
    const child = this.child
    if (!child || child.killed) {
      return Promise.reject(new Error('架构服务端未在运行。'))
    }
    const id = this.nextId
    this.nextId += 1
    const line = `${JSON.stringify({ jsonrpc: '2.0', id, method, params })}\n`
    return new Promise<unknown>((resolve, reject) => {
      const timer = setTimeout(() => {
        this.pending.delete(id)
        reject(new Error(`架构服务端 ${method} 超时（${this.timeoutMs}ms）。`))
      }, this.timeoutMs)
      this.pending.set(id, { resolve, reject, timer })
      child.stdin.write(line)
    })
  }

  private onData(chunk: string): void {
    this.buffer += chunk
    let index = this.buffer.indexOf('\n')
    while (index >= 0) {
      const line = this.buffer.slice(0, index).trim()
      this.buffer = this.buffer.slice(index + 1)
      if (line) {
        this.handleLine(line)
      }
      index = this.buffer.indexOf('\n')
    }
  }

  private handleLine(line: string): void {
    let message: Record<string, unknown>
    try {
      message = JSON.parse(line) as Record<string, unknown>
    } catch {
      return
    }
    const id = typeof message.id === 'number' ? message.id : null
    if (id === null) {
      return
    }
    const entry = this.pending.get(id)
    if (!entry) {
      return
    }
    this.pending.delete(id)
    clearTimeout(entry.timer)
    const error = message.error as { message?: string } | undefined
    if (error) {
      entry.reject(new Error(error.message || '服务端返回错误。'))
      return
    }
    entry.resolve(message.result ?? {})
  }

  private failAll(error: Error): void {
    for (const [id, entry] of this.pending) {
      clearTimeout(entry.timer)
      entry.reject(error)
      this.pending.delete(id)
    }
  }
}
