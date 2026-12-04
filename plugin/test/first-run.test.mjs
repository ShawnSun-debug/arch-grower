import assert from 'node:assert/strict'
import { mkdtempSync, rmSync, existsSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import test from 'node:test'
import { fileURLToPath } from 'node:url'

import { createCliCaller, createInitTools } from '../lib/index.js'
import { createCaller } from '../lib/engine.js'

const pluginRoot = fileURLToPath(new URL('../', import.meta.url))

function recorder(reply = { code: 0, stdout: '已初始化', stderr: '' }) {
  const calls = []
  return {
    calls,
    run: async (args) => { calls.push(args); return reply },
  }
}

test('arch_init 工具把种子和可选护栏映射成 CLI 参数', async () => {
  const { calls, run } = recorder()
  const tool = createInitTools(createCliCaller(run)).find((item) => item.name === 'arch_init')
  await tool.execute({ seed: '做一个离线笔记应用', topology: 'ring', preset: 'agent', mode: 'advanced' })
  assert.deepEqual(calls, [['init', '--seed', '做一个离线笔记应用', '--topology', 'ring', '--preset', 'agent', '--mode', 'advanced']])
})

test('arch_init 缺 seed 时不启动引擎', async () => {
  const { calls, run } = recorder()
  const tool = createInitTools(createCliCaller(run))[0]
  await assert.rejects(() => tool.execute({}), /缺少必填参数 seed/)
  assert.deepEqual(calls, [])
})

test('真实新项目可通过 MCP arch_init 初始化并立即 status，PATH 无 Python', async () => {
  const dir = mkdtempSync(join(tmpdir(), 'arch-plugin-first-run-'))
  const oldPath = process.env.PATH
  const oldState = process.env.ARCH_STATE_DIR
  try {
    delete process.env.ARCH_STATE_DIR
    process.env.PATH = process.platform === 'win32'
      ? 'C:\\Windows\\System32;C:\\Windows;C:\\Program Files\\Git\\cmd'
      : '/usr/local/bin:/usr/bin:/bin'
    const caller = createCaller(dir, 'definitely-no-python', null, pluginRoot)
    try {
      const result = await caller.call('arch_init', { seed: '首次初始化冒烟', topology: 'pipeline', mode: 'basic' })
      assert.match(result.content, /北极星锚点|当前焦点/)
      assert.ok(existsSync(join(dir, '.arch', 'graph.json')))
      assert.ok(existsSync(join(dir, '.arch', 'records.json')))
      const status = await caller.call('arch_status', {})
      assert.match(status.content, /=== 项目状态/)
      await assert.rejects(() => caller.call('arch_init', { seed: '重复初始化' }), /已存在且非空/)
    } finally {
      caller.close?.()
    }
  } finally {
    process.env.PATH = oldPath
    if (oldState === undefined) delete process.env.ARCH_STATE_DIR
    else process.env.ARCH_STATE_DIR = oldState
    rmSync(dir, { recursive: true, force: true, maxRetries: 20, retryDelay: 100 })
  }
})

test('非法 preset 在写盘前被 Rust 引擎拒绝', async () => {
  const dir = mkdtempSync(join(tmpdir(), 'arch-plugin-bad-init-'))
  const oldPath = process.env.PATH
  const oldState = process.env.ARCH_STATE_DIR
  try {
    delete process.env.ARCH_STATE_DIR
    process.env.PATH = process.platform === 'win32'
      ? 'C:\\Windows\\System32;C:\\Windows;C:\\Program Files\\Git\\cmd'
      : '/usr/local/bin:/usr/bin:/bin'
    const caller = createCaller(dir, 'definitely-no-python', null, pluginRoot)
    try {
      await assert.rejects(() => caller.call('arch_init', { seed: '非法预设', preset: 'nope' }), /未知预设/)
      assert.equal(existsSync(join(dir, '.arch', 'graph.json')), false)
    } finally {
      caller.close?.()
    }
  } finally {
    process.env.PATH = oldPath
    if (oldState === undefined) delete process.env.ARCH_STATE_DIR
    else process.env.ARCH_STATE_DIR = oldState
    rmSync(dir, { recursive: true, force: true, maxRetries: 20, retryDelay: 100 })
  }
})
