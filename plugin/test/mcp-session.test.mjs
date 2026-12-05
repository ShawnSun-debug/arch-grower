import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import { existsSync, mkdtempSync, rmSync, unlinkSync } from 'node:fs'

/** 子进程刚被杀时 Windows 可能仍占用目录，删除要带重试。 */
function cleanup(dir) {
  try {
    rmSync(dir, { recursive: true, force: true, maxRetries: 10, retryDelay: 100 })
  } catch (error) {
    // Windows 上进程句柄释放有延迟，清理失败不该让测试挂掉——
    // 临时目录留给系统回收即可，这比让整个测试进程挂着强。
    if (error?.code !== 'EPERM' && error?.code !== 'EBUSY') throw error
  }
}
import { tmpdir } from 'node:os'
import { dirname, join, resolve } from 'node:path'
import test from 'node:test'
import { fileURLToPath } from 'node:url'

import { createCaller, createMcpCaller, McpSession } from '../lib/index.js'

const here = dirname(fileURLToPath(import.meta.url))
const repoRoot = resolve(here, '..', '..')

// 引擎现在是 Rust 二进制，变量名沿用 python 以免大面积改动调用点
const python = engineBinary()

/**
 * 引擎现在是 Rust 二进制（Python 引擎已于 0.5.2 移除）。
 * 优先用包内组装好的产物，找不到就回落到本地 cargo 构建。
 */
function engineBinary() {
  const candidates = [
    join(repoRoot, 'plugin', 'bin', `${process.platform}-${process.arch}`, binName()),
    join(repoRoot, 'plugin', 'bin', `${process.platform}-${process.arch}`, exeName()),
    join(repoRoot, 'rust', 'target', 'release', exeName()),
    join(repoRoot, 'rust', 'target', 'debug', exeName()),
  ]
  for (const path of candidates) {
    if (existsSync(path)) return path
  }
  return null
}

function binName() {
  return 'arch-grower'
}

function exeName() {
  return process.platform === 'win32' ? 'arch-grower.exe' : 'arch-grower'
}

/** 建一个临时项目，供集成测试使用。 */
function makeProject() {
  const binary = engineBinary()
  if (!binary) return null
  const dir = mkdtempSync(join(tmpdir(), 'archmcp-'))
  execFileSync(binary, ['init', '--seed', '集成测试'], {
    cwd: dir,
    env: { ...process.env, ARCH_SHADOW: 'off' },
    stdio: 'ignore',
  })
  return dir
}

test('常驻会话能取到项目状态', async () => {
  const dir = makeProject()
  const caller = createMcpCaller(dir, 'python', undefined, python)
  try {
    const result = await caller.call('arch_status', {})
    assert.match(result.content, /项目状态|stage|节点/)
  } finally {
    caller.close()
    cleanup(dir)
  }
})

test('多次调用复用同一个服务端进程', async () => {
  const dir = makeProject()
  // Python 引擎已移除：McpSession 现在只走 Rust 二进制。
  const session = new McpSession(dir, 'python', join(dir, '.arch', 'scripts', 'arch_mcp.py'), undefined, { command: python, args: ['mcp'], env: { ARCH_STATE_DIR: join(dir, '.arch') } })
  try {
    await session.call('arch_status', {})
    const first = session.pid
    assert.ok(first, '首次调用后应当有进程')
    await session.call('arch_focus', {})
    await session.call('arch_facts', {})
    assert.equal(session.pid, first, '后续调用不应重新拉起进程')
  } finally {
    session.close()
    cleanup(dir)
  }
})

test('引擎校验失败经 MCP 原样报错（spec 超长）', async () => {
  const dir = makeProject()
  const caller = createMcpCaller(dir, 'python', undefined, python)
  try {
    await assert.rejects(
      () =>
        caller.call('arch_collapse', {
          node_id: 'core_transform',
          label: '算账',
          spec: '超'.repeat(120),
        }),
      /80/,
    )
  } finally {
    caller.close()
    cleanup(dir)
  }
})

test('老项目残留的 .arch/scripts 不影响引擎选择', async () => {
  const dir = makeProject()
  // 0.5.2 起不再使用内嵌脚本；老项目残留的副本存在与否都不该改变行为。
  const caller = createCaller(dir, 'python', python)
  try {
    const result = await caller.call('arch_status', {})
    assert.match(result.content, /项目状态|stage|节点/)
    assert.equal(typeof caller.close, 'function', '包内引擎应使用常驻 MCP')
  } finally {
    caller.close?.()
    cleanup(dir)
  }
})

test('外部状态目录：按全局索引找到服务端并可用', async () => {
  const workspace = mkdtempSync(join(tmpdir(), 'archws-'))
  const storeHome = mkdtempSync(join(tmpdir(), 'archstore-'))
  const stateDir = join(storeHome, 'proj')
  execFileSync(python, ['init', '--seed', '外部存储', '--state-dir', stateDir], {
    cwd: workspace,
    env: { ...process.env, ARCH_SHADOW: 'off', ARCH_STORE_HOME: storeHome },
    stdio: 'ignore',
  })
  const previous = process.env.ARCH_STORE_HOME
  process.env.ARCH_STORE_HOME = storeHome
  try {
    assert.equal(existsSync(join(workspace, '.arch')), false, '外部模式不该在工作区留下 .arch')
    const caller = createCaller(workspace, 'python', python)
    const result = await caller.call('arch_status', {})
    assert.match(result.content, /项目状态|stage|节点/)
    caller.close()
  } finally {
    if (previous === undefined) {
      delete process.env.ARCH_STORE_HOME
    } else {
      process.env.ARCH_STORE_HOME = previous
    }
    cleanup(workspace)
    cleanup(storeHome)
  }
})

test('没初始化 .arch 的项目给出可操作的报错', async () => {
  const dir = mkdtempSync(join(tmpdir(), 'archmcp-'))
  const caller = createCaller(dir, 'python', python)
  try {
    assert.equal(existsSync(join(dir, '.arch')), false)
    await assert.rejects(() => caller.call('arch_status', {}), /不存在|先运行 init|未初始化/)
  } finally {
    caller.close?.()
    cleanup(dir)
  }
})
