// 真实 tarball 冒烟：安装包只依赖自带 Rust 引擎，在 PATH 无 Python 下 init + status。
import { execFileSync } from 'node:child_process'
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'

const pluginRoot = fileURLToPath(new URL('..', import.meta.url))
const node = process.execPath
const npmCli = process.env.npm_execpath
if (!npmCli) throw new Error('请通过 npm run smoke:package 执行，以取得 npm-cli 路径。')
const run = (args, cwd, env = process.env) => execFileSync(node, [npmCli, ...args], { cwd, env, encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'] })

const work = mkdtempSync(join(tmpdir(), 'arch-plugin-pack-'))
try {
  const packed = run(['pack', '--silent', '--pack-destination', work], pluginRoot).trim().split(/\r?\n/).filter(Boolean).at(-1)
  if (!packed) throw new Error('npm pack 没有返回 tarball 路径')
  const tgz = join(work, packed)
  const app = join(work, 'app')
  mkdirSync(app)
  writeFileSync(join(app, 'package.json'), JSON.stringify({ type: 'module', private: true }, null, 2) + '\n')
  run(['install', '--omit=dev', '--ignore-scripts', tgz], app)

  const project = join(work, 'project')
  mkdirSync(project)
  const smokePath = join(app, 'smoke.mjs')
  writeFileSync(smokePath, [
    "import assert from 'node:assert/strict'",
    "import { execFileSync, spawnSync } from 'node:child_process'",
    "import { join } from 'node:path'",
    "import { bundledEngineBinary, bundledEngineProblem, createCaller } from 'dsh-arch-grower/engine'",
    "const project = process.argv[2]",
    "const binary = bundledEngineBinary()",
    "assert.ok(binary, bundledEngineProblem())",
    "execFileSync(binary, ['init', '--seed', '安装包无 Python', '--state-dir', join(project, '.arch')], { cwd: project, env: { ...process.env, ARCH_SHADOW: 'off' } })",
    "assert.equal(spawnSync('python', ['--version']).status, null)",
    "const caller = createCaller(project, 'definitely-no-python')",
    "try { const result = await caller.call('arch_status', {}); assert.match(result.content, /=== 项目状态/); console.log('package_smoke_ok') } finally { caller.close?.() }",
  ].join('\n'))

  const noPythonPath = process.platform === 'win32' ? 'C:\\Windows\\System32;C:\\Windows;C:\\Program Files\\Git\\cmd' : '/usr/local/bin:/usr/bin:/bin'
  const out = execFileSync(node, [smokePath, project], {
    cwd: app,
    encoding: 'utf8',
    env: { ...process.env, PATH: noPythonPath, ARCH_SHADOW: 'off' },
  })
  if (!out.includes('package_smoke_ok')) throw new Error('包冒烟没有输出成功标记')
  console.log('package smoke: ok')
} finally {
  rmSync(work, { recursive: true, force: true, maxRetries: 20, retryDelay: 100 })
}
