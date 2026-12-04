import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import { existsSync, mkdtempSync, rmSync, unlinkSync } from 'node:fs'

/** 子进程刚被杀时 Windows 可能仍占用目录，删除要带重试。 */
function cleanup(dir) {
  rmSync(dir, { recursive: true, force: true, maxRetries: 10, retryDelay: 100 })
}
import { tmpdir } from 'node:os'
import { dirname, join, resolve } from 'node:path'
import test from 'node:test'
import { fileURLToPath } from 'node:url'

import { createCaller, createMcpCaller, McpSession } from '../lib/index.js'

const here = dirname(fileURLToPath(import.meta.url))
const repoRoot = resolve(here, '..', '..')
const cliPath = join(repoRoot, 'scripts', 'arch_cli.py')
const python = process.env.PYTHON || 'python'

/** 建一个真正内嵌引擎的临时项目，供集成测试使用。 */
function makeProject() {
  const dir = mkdtempSync(join(tmpdir(), 'archmcp-'))
  execFileSync(python, [cliPath, 'init', '--seed', '集成测试', '--embed'], {
    cwd: dir,
    env: { ...process.env, ARCH_SHADOW: 'off' },
    stdio: 'ignore',
  })
  return dir
}

test('常驻会话能取到项目状态', async () => {
  const dir = makeProject()
  const caller = createMcpCaller(dir, python)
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
  const session = new McpSession(dir, python, join(dir, '.arch', 'scripts', 'arch_mcp.py'))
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
  const caller = createMcpCaller(dir, python)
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

test('缺 arch_mcp.py 的老项目仍使用包内 Rust 引擎', async () => {
  const dir = makeProject()
  unlinkSync(join(dir, '.arch', 'scripts', 'arch_mcp.py'))
  const caller = createCaller(dir, python)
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
  execFileSync(python, [cliPath, '--state-dir', stateDir, 'init', '--seed', '外部存储', '--embed'], {
    cwd: workspace,
    env: { ...process.env, ARCH_SHADOW: 'off', ARCH_STORE_HOME: storeHome },
    stdio: 'ignore',
  })
  const previous = process.env.ARCH_STORE_HOME
  process.env.ARCH_STORE_HOME = storeHome
  try {
    assert.equal(existsSync(join(workspace, '.arch')), false, '外部模式不该在工作区留下 .arch')
    const caller = createCaller(workspace, python)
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
  const caller = createCaller(dir, python)
  try {
    assert.equal(existsSync(join(dir, '.arch')), false)
    await assert.rejects(() => caller.call('arch_status', {}), /不存在|先运行 init|未初始化/)
  } finally {
    caller.close?.()
    cleanup(dir)
  }
})
