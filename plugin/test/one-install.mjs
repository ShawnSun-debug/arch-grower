// 一键使用验收：干净目录安装真实 tarball，PATH 无 Python，从空项目走完整工作流。
import { execFileSync } from "node:child_process"
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { fileURLToPath } from "node:url"

const pluginRoot = fileURLToPath(new URL("..", import.meta.url))
const node = process.execPath
const npmCli = process.env.npm_execpath
if (!npmCli) throw new Error("请通过 npm run smoke:one-install 执行")
const run = (args, cwd, env = process.env) => execFileSync(node, [npmCli, ...args], { cwd, env, encoding: "utf8", stdio: ["ignore", "pipe", "pipe"] })

const work = mkdtempSync(join(tmpdir(), "arch-one-install-"))
try {
  const packed = run(["pack", "--silent", "--pack-destination", work], pluginRoot).trim().split(/\r?\n/).filter(Boolean).at(-1)
  if (!packed) throw new Error("npm pack 没有返回 tarball")
  const tgz = join(work, packed)
  const app = join(work, "app")
  mkdirSync(app)
  writeFileSync(join(app, "package.json"), JSON.stringify({ type: "module", private: true }, null, 2) + "\n")
  run(["install", "--omit=dev", "--ignore-scripts", tgz], app)
  const project = join(work, "project")
  mkdirSync(project)
  const script = join(app, "accept.mjs")
  writeFileSync(script, [
    "import assert from 'node:assert/strict'",
    "import { existsSync, writeFileSync } from 'node:fs'",
    "import { join } from 'node:path'",
    "import { spawnSync } from 'node:child_process'",
    "import { createCaller, bundledEngineBinary, bundledEngineProblem } from 'dsh-arch-grower/engine'",
    "import { createEngineTools } from 'dsh-arch-grower/tools'",
    "const project = process.argv[2]",
    "assert.ok(bundledEngineBinary(), bundledEngineProblem())",
    "assert.equal(spawnSync('python', ['--version']).status, null)",
    "assert.equal(spawnSync('python3', ['--version']).status, null)",
    "writeFileSync(join(project, 'README.md'), '# acceptance' + String.fromCharCode(10))",
    "writeFileSync(join(project, 'acceptance-code.txt'), 'placeholder implementation' + String.fromCharCode(10))",
    "const caller = createCaller(project, 'definitely-no-python')",
    "const tools = Object.fromEntries(createEngineTools(caller).map((t) => [t.name, t]))",
    "assert.equal(Object.keys(tools).length, 34)",
    "const called = new Set()",
    "const call = async (name, args = {}) => { called.add(name); const r = await tools[name].execute(args); assert.ok(!r.isError, `${name}: ${r.content}`); assert.ok(!/\\[NOT_(PORTED|PIPED)\\]/.test(r.content), `${name}: ${r.content}`); return r.content }",
    "await call('arch_init', { seed: '一键验收：从空项目做完一次架构推演', mode: 'advanced' })",
    "await call('arch_status')",
    "await call('arch_focus')",
    "await call('arch_collapse', { node_id: 'entry_input', label: '入口', spec: '接收外部请求并校验' })",
    "await call('arch_verify', { fact: '验收事实', constraint: '必须无 Python', scope: ['entry_input'] })",
    "await call('arch_open', { action: 'add', question: '验收待办', kind: 'decision', owner: 'user', scope: 'entry_input' })",
    "await call('arch_facts', { node_id: 'entry_input' })",
    "await call('arch_add_node', { node_id: 'worker', label: '处理', spec: '处理业务逻辑', status: 'solid', after_node: 'entry_input' })",
    "await call('arch_connect', { from_node: 'worker', to_node: 'core_transform', contract: 'Task' })",
    "await call('arch_set_edge_contract', { from_node: 'entry_input', to_node: 'worker', contract: 'Request' })",
    "await call('arch_collapse', { node_id: 'core_transform', label: '核心', spec: '核心处理' })",
    "await call('arch_collapse', { node_id: 'final_output', label: '输出', spec: '输出结果' })",
    "await call('arch_export_task', { node_id: 'worker', force: true })",
    "await call('arch_fold', { node_ids: ['core_transform', 'final_output'], super_id: 'proc', label: '处理子系统', spec: '组合核心与输出' })",
    "await call('arch_promote', { node_id: 'worker', topology: 'pipeline' })",
    "await call('arch_focus', { scope: 'proc' })",
    "await call('arch_unfold', { node_id: 'proc' })",
    "await call('arch_patch', { ops: [{ op: 'update_node', id: 'entry_input', set: { stage: 'v1' } }] })",
    "await call('arch_doctor')",
    "await call('arch_config', { mode: 'advanced' })",
    "await call('arch_open', { action: 'add', question: '孤儿作用域测试待办', kind: 'research', owner: 'agent', scope: 'worker' })",
    "await call('arch_add_fog', { node_id: 'idea', label: '想法', spec: '以后再做' })",
    "await call('arch_activate', { node_id: 'idea', after_node: 'worker' })",
    "await call('arch_deactivate', { node_id: 'idea', reason: '验收回收' })",
    "await call('arch_graveyard_add', { node_id: 'idea', scheme: '旧方案', reason: '验收原因' })",
    "const task = await call('arch_export_task', { node_id: 'entry_input', force: true })",
    "assert.match(task, /worker_instruction/)",
    "const dash = join(project, 'dashboard.html')",
    "await call('arch_export_ui', { out_path: dash })",
    "assert.ok(existsSync(dash))",
    "const tagsDir = join(project, '.arch', 'shadow.git', 'refs', 'tags')",
    "assert.ok(existsSync(tagsDir), 'Shadow Git 应已创建')",
    "const forkTag = (await import('node:fs')).readdirSync(tagsDir)[0]",
    "await call('arch_fork', { tag: forkTag })",
    "await call('arch_bootstrap', {})",
    "await call('arch_disconnect', { from_node: 'worker', to_node: 'core_transform' })",
    "await call('arch_rescope', { id: 'GT-01', scope: ['entry_input'] })",
    "await call('arch_legacy', { action: 'list' })",
    "await call('arch_ground', { type: 'doc_ref', source: 'README.md' })",
    "await call('arch_migrate_records')",
    "await call('arch_set_node_state', { node_id: 'entry_input', impl: 'building' })",
    "await call('arch_commit_node', { node_id: 'entry_input', file_paths: ['acceptance-code.txt'] })",
    "await call('arch_sync_manual', { node_id: 'entry_input', summary: '验收手工同步' })",
    "await call('arch_reset_node', { node_id: 'entry_input', reason: '验收重置' })",
    "await call('arch_apply_receipt', { receipt: { node: 'entry_input', files: ['acceptance-code.txt'], notes: '验收回执' } })",
    "const status = await call('arch_status')",
    "assert.match(status, /=== 项目状态/)",
    "for (const [name, tool] of Object.entries(tools)) assert.ok(tool && typeof tool.execute === 'function')",
    "assert.ok(called.size >= 20, `应实际调用大量工具，实际 ${called.size}`)",
    "writeFileSync(join(project, 'acceptance-tools.txt'), [...called].sort().join(String.fromCharCode(10)) + String.fromCharCode(10))",
    "const allText = [...called].join(',')",
    "assert.ok(!/\\[NOT_(PORTED|PIPED)\\]/.test(allText))",
    "await caller.close?.()",
    "console.log('one_install_acceptance_ok')",
  ].join("\n"))
  const noPython = process.platform === "win32" ? "C:\\Windows\\System32;C:\\Windows;C:\\Program Files\\Git\\cmd" : "/usr/local/bin:/usr/bin:/bin"
  const out = execFileSync(node, [script, project], { cwd: app, encoding: "utf8", env: { ...process.env, PATH: noPython, ARCH_SHADOW: "on" } })
  if (!out.includes("one_install_acceptance_ok")) throw new Error("验收没有成功标记")
  const calledTools = readFileSync(join(project, "acceptance-tools.txt"), "utf8").split(/\r?\n/).filter(Boolean)
  console.log(`called ${calledTools.length} tools: ${calledTools.join(", ")}`)
  console.log("one-install smoke: ok")
} finally {
  rmSync(work, { recursive: true, force: true, maxRetries: 20, retryDelay: 100 })
}
