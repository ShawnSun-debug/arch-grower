import assert from 'node:assert/strict'
import { execFileSync, spawn } from 'node:child_process'
import { mkdtempSync, rmSync } from 'node:fs'
import { createServer } from 'node:net'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import test from 'node:test'
import { fileURLToPath } from 'node:url'

import { apply } from '../lib/index.js'
import { DashboardServer, probeDashboard } from '../lib/dashboard.js'
import { bundledEngineBinary, bundledEngineProblem } from '../lib/engine.js'

const pluginRoot = fileURLToPath(new URL('../', import.meta.url))

function freePort() {
  return new Promise((resolve, reject) => {
    const server = createServer()
    server.once('error', reject)
    server.listen(0, '127.0.0.1', () => {
      const address = server.address()
      const port = typeof address === 'object' && address ? address.port : 0
      server.close(() => resolve(port))
    })
  })
}

function setupProject(prefix) {
  const dir = mkdtempSync(join(tmpdir(), prefix))
  const binary = bundledEngineBinary(pluginRoot)
  assert.ok(binary, bundledEngineProblem(pluginRoot))
  execFileSync(binary, ['init', '--seed', '看板生命周期测试', '--state-dir', join(dir, '.arch')], {
    cwd: dir,
    env: { ...process.env, ARCH_SHADOW: 'off' },
  })
  return { dir, binary }
}

const cleanup = (dir) => rmSync(dir, { recursive: true, force: true, maxRetries: 20, retryDelay: 100 })

test('Rust serve 自动启动、健康检查并回收自有进程', async () => {
  const { dir, binary } = setupProject('arch-dashboard-own-')
  const port = await freePort()
  const server = new DashboardServer({ projectDir: dir, stateDir: join(dir, '.arch'), binary, port })
  try {
    const first = await server.ensureStarted()
    assert.equal(first.ready, true, first.error)
    assert.equal(first.reused, false)
    assert.equal(await probeDashboard(first.baseUrl, 300), true)
    const html = await (await fetch(first.baseUrl)).text()
    assert.match(html, /arch-grower|<!doctype html>|<!DOCTYPE html>/i, '面板应加载真实看板页面')
    const second = await server.ensureStarted()
    assert.equal(second.ready, true)
    assert.equal(second.reused, false, '自己启动的进程继续健康时应报告自有')
  } finally {
    await server.stop()
    assert.equal(await probeDashboard(server.baseUrl, 250), false)
    cleanup(dir)
  }
})

test('已有健康服务会被复用，停止第二个实例不会误杀外部进程', async () => {
  const { dir, binary } = setupProject('arch-dashboard-reuse-')
  const port = await freePort()
  const owner = new DashboardServer({ projectDir: dir, stateDir: join(dir, '.arch'), binary, port })
  const reuser = new DashboardServer({ projectDir: dir, stateDir: join(dir, '.arch'), binary, port })
  try {
    assert.equal((await owner.ensureStarted()).ready, true)
    const reused = await reuser.ensureStarted()
    assert.equal(reused.ready, true)
    assert.equal(reused.reused, true)
    await reuser.stop()
    assert.equal(await probeDashboard(owner.baseUrl, 300), true, '复用方停止不能杀外部服务')
  } finally {
    await owner.stop()
    cleanup(dir)
  }
})

test('未初始化项目返回明确错误且不启动进程', async () => {
  const dir = mkdtempSync(join(tmpdir(), 'arch-dashboard-empty-'))
  const port = await freePort()
  const server = new DashboardServer({ projectDir: dir, stateDir: join(dir, '.arch'), binary: bundledEngineBinary(pluginRoot), port })
  try {
    const result = await server.ensureStarted()
    assert.equal(result.ready, false)
    assert.match(result.error, /尚未初始化|graph\.json/)
    assert.equal(server.owned, false)
  } finally {
    await server.stop()
    cleanup(dir)
  }
})

test('apply 中调用 arch_init 后自动启动看板，卸载时回收', async () => {
  const dir = mkdtempSync(join(tmpdir(), 'arch-dashboard-apply-'))
  const port = await freePort()
  const registered = []
  const disposers = []
  const ctx = {
    tools: { register: (tool) => { registered.push(tool); return () => {} } },
    skills: { registerProvider: () => () => {} },
    effect: (factory) => { const dispose = factory(); if (typeof dispose === 'function') disposers.push(dispose) },
  }
  try {
    apply(ctx, { projectDir: dir, dashboardPort: port })
    assert.equal(registered.length, 34)
    const init = registered.find((tool) => tool.name === 'arch_init')
    assert.ok(init)
    const result = await init.execute({ seed: '自动看板测试' })
    assert.match(result.content, /北极星|焦点/)
    assert.equal(await probeDashboard(`http://127.0.0.1:${port}/`, 1000), true)
  } finally {
    for (const dispose of disposers.reverse()) dispose()
    await new Promise((resolve) => setTimeout(resolve, 600))
    assert.equal(await probeDashboard(`http://127.0.0.1:${port}/`, 250), false)
    cleanup(dir)
  }
})

test('端口被非 arch 服务占用时返回真实启动错误', async () => {
  const { dir, binary } = setupProject('arch-dashboard-conflict-')
  const port = await freePort()
  const blockerSource = [
    "const http = require('node:http')",
    'const port = Number(process.argv[1])',
    "const server = http.createServer((req, res) => { res.writeHead(200, { 'content-type': 'application/json' }); res.end('{}') })",
    "server.listen(port, '127.0.0.1', () => process.stdout.write('ready\\n'))",
  ].join(';')
  const blocker = spawn(process.execPath, ['-e', blockerSource, String(port)], {
    stdio: ['ignore', 'pipe', 'pipe'],
  })
  try {
    await new Promise((resolve, reject) => {
      const timer = setTimeout(() => reject(new Error('阻塞服务未及时监听')), 5000)
      blocker.stdout.once('data', (chunk) => {
        if (String(chunk).includes('ready')) { clearTimeout(timer); resolve(undefined) }
      })
      blocker.once('exit', (code) => reject(new Error(`阻塞服务提前退出：${code}`)))
    })
    const server = new DashboardServer({ projectDir: dir, stateDir: join(dir, '.arch'), binary, port, startupTimeoutMs: 2500 })
    try {
      const result = await server.ensureStarted()
      assert.equal(result.ready, false)
      assert.match(result.error, /绑定|退出|EADDRINUSE/)
    } finally {
      await server.stop()
    }
  } finally {
    blocker.kill()
    await new Promise((resolve) => blocker.once('exit', resolve))
    cleanup(dir)
  }
})
