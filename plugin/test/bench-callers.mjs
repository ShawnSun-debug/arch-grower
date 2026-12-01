// 量插件两种调用器的单次工具耗时：常驻 MCP vs 每次起 CLI。
import { execFileSync } from 'node:child_process'
import { mkdtempSync, rmSync, unlinkSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { dirname, join, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'

import { createMcpCaller } from '../lib/index.js'
import { createCliCaller, makeRunner } from '../lib/index.js'

const here = dirname(fileURLToPath(import.meta.url))
const repoRoot = resolve(here, '..', '..')
const cli = join(repoRoot, 'scripts', 'arch_cli.py')
const python = process.env.PYTHON || 'python'

const dir = mkdtempSync(join(tmpdir(), 'archbench-'))
execFileSync(python, [cli, 'init', '--seed', 'bench', '--embed'], {
  cwd: dir,
  env: { ...process.env, ARCH_SHADOW: 'off' },
  stdio: 'ignore',
})

async function timeIt(label, caller, rounds = 15) {
  await caller.call('arch_status', {})
  const samples = []
  for (let i = 0; i < rounds; i += 1) {
    const started = process.hrtime.bigint()
    await caller.call(i % 2 === 0 ? 'arch_status' : 'arch_focus', {})
    samples.push(Number(process.hrtime.bigint() - started) / 1e6)
  }
  samples.sort((a, b) => a - b)
  console.log(`${label}: 最快 ${samples[0].toFixed(1)}ms  中位 ${samples[Math.floor(samples.length / 2)].toFixed(1)}ms`)
}

const mcp = createMcpCaller(dir, python)
const cliCaller = createCliCaller(makeRunner(dir, python))

try {
  await timeIt('常驻 MCP', mcp)
  await timeIt('每次新起 CLI', cliCaller, 8)
} finally {
  mcp.close?.()
  // 让被杀的子进程先释放目录，Windows 才能删。
  await new Promise((r) => setTimeout(r, 300))
  rmSync(dir, { recursive: true, force: true, maxRetries: 10, retryDelay: 100 })
}
void unlinkSync
