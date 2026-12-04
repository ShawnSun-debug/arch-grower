import assert from 'node:assert/strict'
import { execFileSync, spawnSync } from 'node:child_process'
import { cpSync, mkdtempSync, mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { fileURLToPath } from 'node:url'
import test from 'node:test'

import { bundledEngineBinary, bundledEnginePath, bundledEngineProblem, createCaller, engineBinary } from '../lib/engine.js'

const pluginRoot = fileURLToPath(new URL('../', import.meta.url))

function tempDir(prefix) {
  return mkdtempSync(join(tmpdir(), prefix))
}

test('自带二进制存在且 SHA-256 清单有效', () => {
  const binary = bundledEngineBinary(pluginRoot)
  assert.ok(binary, bundledEngineProblem(pluginRoot))
  const manifest = JSON.parse(readFileSync(join(pluginRoot, 'bin', process.platform + '-' + process.arch, 'manifest.json'), 'utf8'))
  assert.equal(manifest.target, process.platform + '-' + process.arch)
  assert.match(manifest.sha256, /^[a-f0-9]{64}$/)
  assert.equal(manifest.file, process.platform === 'win32' ? 'arch-grower.exe' : 'arch-grower')
})

test('显式配置优先于自带二进制，损坏清单会被拒绝', () => {
  const dir = tempDir('arch-plugin-resolve-')
  try {
    const explicit = join(dir, 'custom-engine')
    writeFileSync(explicit, 'fake')
    assert.equal(engineBinary(join(dir, '.arch'), explicit, pluginRoot), explicit)

    const fakeRoot = join(dir, 'plugin')
    const targetDir = join(fakeRoot, 'bin', process.platform + '-' + process.arch)
    mkdirSync(targetDir, { recursive: true })
    const fakeBinary = bundledEnginePath(fakeRoot)
    writeFileSync(fakeBinary, 'engine-bytes')
    writeFileSync(
      join(targetDir, 'manifest.json'),
      JSON.stringify({ platform: process.platform, arch: process.arch, target: process.platform + '-' + process.arch, file: fakeBinary.split(/[\\/]/).pop(), version: 'x', sha256: '0'.repeat(64) }),
    )
    assert.equal(bundledEngineBinary(fakeRoot), null)
    assert.match(bundledEngineProblem(fakeRoot), new RegExp(process.platform + '-' + process.arch))
  } finally {
    rmSync(dir, { recursive: true, force: true, maxRetries: 20, retryDelay: 100 })
  }
})

test('真实 MCP 调用在 PATH 无 Python 时使用包内引擎', async () => {
  const dir = tempDir('arch-plugin-no-python-')
  const oldPath = process.env.PATH
  const oldShadow = process.env.ARCH_SHADOW
  try {
    const binary = bundledEngineBinary(pluginRoot)
    assert.ok(binary)
    const stateDir = join(dir, '.arch')
    execFileSync(binary, ['init', '--seed', '插件无 Python 冒烟', '--state-dir', stateDir], {
      cwd: dir,
      env: { ...process.env, ARCH_SHADOW: 'off' },
      encoding: 'utf8',
    })

    process.env.PATH = process.platform === 'win32' ? 'C:\\Windows\\System32;C:\\Windows' : '/usr/bin:/bin'
    delete process.env.ARCH_GROWER_BIN
    delete process.env.ARCH_STATE_DIR
    assert.equal(spawnSync('python', ['--version']).status, null, '测试环境必须不含 Python')
    const caller = createCaller(dir, 'definitely-no-python', null, pluginRoot)
    try {
      const result = await caller.call('arch_status', {})
      assert.match(result.content, /=== 项目状态/)
    } finally {
      caller.close?.()
    }
  } finally {
    process.env.PATH = oldPath
    if (oldShadow === undefined) delete process.env.ARCH_SHADOW
    else process.env.ARCH_SHADOW = oldShadow
    rmSync(dir, { recursive: true, force: true, maxRetries: 20, retryDelay: 100 })
  }
})
