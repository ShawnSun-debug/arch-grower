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
  // 一次 pack 同时拿到 tarball 名与文件清单（--json 两者都给），避免重复打包。
  const packJson = run(['pack', '--json', '--pack-destination', work], pluginRoot)
  const packInfo = JSON.parse(packJson)[0]
  const packed = packInfo.filename
  if (!packed) throw new Error('npm pack 没有返回 tarball 路径')
  const tgz = join(work, packed)

  // 发布包要带引擎二进制，且清单 SHA 与文件一致。
  // 平台数量按构建方式而定：单平台构建（本地默认）只有一个，
  // 发布多平台时（ARCH_GROWER_KEEP_ALL=1）应同时包含 win32/darwin/linux。
  //
  // 不用外部 tar 列目录：Windows 上 PATH 里的 tar 可能是 MSYS 版，处理 C:\ 路径会失败。
  // 这里是同一次 npm pack 的 --json 清单，来源一致且无平台依赖。
  const tarList = packInfo.files.map((f) => `package/${f.path}`)
  const binEntries = tarList.filter((entry) => entry.includes("/bin/"))
  const platformDirs = new Set(binEntries.map((entry) => entry.split("/")[2]).filter(Boolean))
  if (platformDirs.size === 0) throw new Error("发布包缺少 bin/ 目录")
  // 每个平台目录都必须自带二进制与清单，不能只有目录没有内容。
  for (const platform of platformDirs) {
    if (!binEntries.some((entry) => entry === `package/bin/${platform}/manifest.json`)) {
      throw new Error(`发布包 ${platform} 缺少 manifest.json`)
    }
    if (!binEntries.some((entry) => new RegExp(`^package/bin/${platform}/arch-grower(\\.exe)?$`).test(entry))) {
      throw new Error(`发布包 ${platform} 缺少引擎二进制`)
    }
  }
  const currentPlatform = `${process.platform}-${process.arch}`
  if (!platformDirs.has(currentPlatform)) {
    throw new Error(`发布包缺少当前平台 ${currentPlatform}，实际：${[...platformDirs].join(", ")}`)
  }
  const app = join(work, 'app')
  mkdirSync(app)
  writeFileSync(join(app, 'package.json'), JSON.stringify({ type: 'module', private: true }, null, 2) + '\n')
  run(['install', '--omit=dev', '--ignore-scripts', tgz], app)

  const project = join(work, 'project')
  mkdirSync(project)
  const smokePath = join(app, 'smoke.mjs')
  writeFileSync(smokePath, [
    "import assert from 'node:assert/strict'",
    "import { spawnSync } from 'node:child_process'",
    "import { existsSync } from 'node:fs'",
    "import { join } from 'node:path'",
    "import { bundledEngineBinary, bundledEngineProblem, createCaller } from 'dsh-arch-grower/engine'",
    "import { createEngineTools } from 'dsh-arch-grower/tools'",
    "const project = process.argv[2]",
    "const binary = bundledEngineBinary()",
    "assert.ok(binary, bundledEngineProblem())",

    "assert.equal(spawnSync('python', ['--version']).status, null)",
    "const caller = createCaller(project, 'definitely-no-python')",
    "try {",
    "  const tools = createEngineTools(caller)",
    "  assert.equal(tools.length, 35)",
    "  const byName = Object.fromEntries(tools.map((tool) => [tool.name, tool]))",
    "  const init = await byName.arch_init.execute({ seed: '安装包无 Python' })",
    "  assert.match(init.content, /北极星|焦点|当前/)",
    "  const status = await byName.arch_status.execute({})",
    "  assert.match(status.content, /=== 项目状态/)",
    "  const fact = await byName.arch_verify.execute({ fact: '安装包冒烟事实', constraint: '插件必须自带引擎', scope: ['entry_input'] })",
    "  assert.match(fact.content, /已永久沉淀/)",
    "  const open = await byName.arch_open.execute({ action: 'add', question: '冒烟待办是否可关闭？', kind: 'decision', owner: 'user', scope: 'entry_input' })",
    "  assert.match(open.content, /已登记待办项/)",
    "  const collapsed = await byName.arch_collapse.execute({ node_id: 'entry_input', label: '入口', spec: '接收外部输入并验证格式' })",
    "  assert.match(collapsed.content, /已确定|已折叠|节点/)",
    "  const task = await byName.arch_export_task.execute({ node_id: 'entry_input', force: true })",
    "  assert.match(task.content, /worker_instruction/)",
    "  const deactivated = await byName.arch_deactivate.execute({ node_id: 'entry_input', reason: '冒烟回收' })",
    "  assert.match(deactivated.content, /迷雾|fog|已/)",
    "  await byName.arch_collapse.execute({ node_id: 'core_transform', label: '核心', spec: '核心业务变换' })",
    "  await byName.arch_collapse.execute({ node_id: 'final_output', label: '输出', spec: '交付最终结果' })",
    "  const folded = await byName.arch_fold.execute({ node_ids: ['core_transform', 'final_output'], super_id: 'proc', label: '处理', spec: '打包冒烟子系统' })",
    "  assert.match(folded.content, /折叠为超级节点|topology/)",
    "  const unfolded = await byName.arch_unfold.execute({ node_id: 'proc' })",
    "  assert.match(unfolded.content, /已展开超级节点/)",
    "  const task2 = await byName.arch_export_task.execute({ node_id: 'core_transform', force: true })",
    "  assert.match(task2.content, /worker_instruction/)",
    "  const dashboard = join(project, 'dashboard.html')",
    "  const dash = await byName.arch_export_ui.execute({ out_path: dashboard })",
    "  assert.match(dash.content, /已导出/)",
    "  assert.ok(existsSync(dashboard), 'export-ui 应写出 dashboard.html')",
    "  console.log('package_smoke_ok')",
    "} finally { caller.close?.() }",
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
