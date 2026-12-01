import assert from 'node:assert/strict'
import test from 'node:test'

import { createCliCaller, createReadTools, runCli } from '../lib/index.js'

const ok = (stdout) => ({ code: 0, stdout, stderr: '' })
const fail = (stderr) => ({ code: 2, stdout: '', stderr })

function recorder(reply = ok('ok')) {
  const calls = []
  const run = async (args) => {
    calls.push(args)
    return reply
  }
  return { calls, run }
}

function toolNamed(tools, name) {
  return tools.find((item) => item.name === name)
}

test('注册三个只读工具，名字稳定', () => {
  const { run } = recorder()
  const caller = createCliCaller(run)
  assert.deepEqual(
    createReadTools(caller).map((tool) => tool.name),
    ['arch_status', 'arch_focus', 'arch_facts'],
  )
})

test('arch_status 走 CLI 回退时只传 status', async () => {
  const { calls, run } = recorder(ok('=== 项目状态 ==='))
  const tool = toolNamed(createReadTools(createCliCaller(run)), 'arch_status')
  const result = await tool.execute({})
  assert.equal(result.content, '=== 项目状态 ===')
  assert.deepEqual(calls, [['status']])
})

test('arch_focus 的 node/scope 映射成 --node/--in', async () => {
  const { calls, run } = recorder()
  await toolNamed(createReadTools(createCliCaller(run)), 'arch_focus').execute({
    node: 'entry_input',
    scope: 'sub_a',
  })
  assert.deepEqual(calls, [['focus', '--node', 'entry_input', '--in', 'sub_a']])
})

test('arch_focus 无参数时不带多余旗标', async () => {
  const { calls, run } = recorder()
  await toolNamed(createReadTools(createCliCaller(run)), 'arch_focus').execute({})
  assert.deepEqual(calls, [['focus']])
})

test('arch_facts 的布尔旗标只在为真时出现', async () => {
  const { calls, run } = recorder()
  const tool = toolNamed(createReadTools(createCliCaller(run)), 'arch_facts')
  await tool.execute({ node: 'core', all: true, with_superseded: false })
  assert.deepEqual(calls, [['facts', '--node', 'core', '--all']])
})

test('引擎报错原样透传给调用方', async () => {
  const caller = createCliCaller(async () => fail('节点 entry_input 不存在。'))
  await assert.rejects(() => toolNamed(createReadTools(caller), 'arch_focus').execute({ node: 'x' }), /不存在/)
})

test('空 stderr 时给出带退出码的兜底信息', async () => {
  const caller = createCliCaller(async () => ({ code: 3, stdout: '', stderr: '' }))
  await assert.rejects(() => caller.call('arch_status', {}), /退出码 3/)
})

test('runCli 去掉首尾空白', async () => {
  const result = await runCli(async () => ok('  hello  \n'), ['status'])
  assert.equal(result.content, 'hello')
})
