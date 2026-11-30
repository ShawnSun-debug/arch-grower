import assert from 'node:assert/strict'
import test from 'node:test'

import { archStatus, createReadTools, resolveProjectDir, runCli, toUserError } from '../lib/index.js'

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

test('arch_status 返回引擎原文', async () => {
  const { calls, run } = recorder(ok('项目状态：进行中\n节点 3 个\n'))

  const result = await archStatus(run)

  assert.deepEqual(calls, [['status']])
  assert.equal(result.content, '项目状态：进行中\n节点 3 个')
})

test('注册三个只读工具，名字稳定', () => {
  const { run } = recorder()
  const names = createReadTools(run).map((tool) => tool.name)
  assert.deepEqual(names, ['arch_status', 'arch_focus', 'arch_facts'])
})

test('arch_focus 无参数时只带子命令', async () => {
  const { calls, run } = recorder(ok('焦点'))
  await toolNamed(createReadTools(run), 'arch_focus').execute({})
  assert.deepEqual(calls, [['focus']])
})

test('arch_focus 把 node 与 scope 映射成 --node / --in', async () => {
  const { calls, run } = recorder(ok('焦点'))
  await toolNamed(createReadTools(run), 'arch_focus').execute({ node: ' core ', scope: 'sub_a' })
  assert.deepEqual(calls, [['focus', '--node', 'core', '--in', 'sub_a']])
})

test('arch_facts 把布尔开关映射成 CLI 旗标', async () => {
  const { calls, run } = recorder(ok('事实'))
  await toolNamed(createReadTools(run), 'arch_facts').execute({
    node: 'core',
    all: true,
    withSuperseded: true,
  })
  assert.deepEqual(calls, [['facts', '--node', 'core', '--all', '--with-superseded']])
})

test('arch_facts 关闭的开关不落成旗标', async () => {
  const { calls, run } = recorder(ok('事实'))
  await toolNamed(createReadTools(run), 'arch_facts').execute({ all: false, withSuperseded: false })
  assert.deepEqual(calls, [['facts']])
})

test('引擎失败时把原文交给用户，而不是吞掉', async () => {
  const run = async () => fail('spec 最多 80 字（当前 96 字）')

  await assert.rejects(() => archStatus(run), /spec 最多 80 字/)
})

test('未初始化项目的报错原样透传', async () => {
  const run = async () =>
    fail('未初始化：先运行 arch init --seed "..."（或 bootstrap 复用旧 .arch）')

  await assert.rejects(
    () => toolNamed(createReadTools(run), 'arch_focus').execute({}),
    /先运行 arch init/,
  )
})

test('没有输出时也不返回空错误', () => {
  assert.equal(toUserError({ code: 3, stdout: '', stderr: '' }), 'arch_cli 退出码 3')
})

test('runCli 成功时裁剪首尾空白', async () => {
  const run = async () => ok('  内容  \n')
  assert.deepEqual(await runCli(run, ['status']), { content: '内容' })
})

test('项目目录按 显式配置 > ARCH_ROOT > cwd 解析', () => {
  assert.equal(resolveProjectDir('/configured', { ARCH_ROOT: '/env' }, '/cwd'), '/configured')
  assert.equal(resolveProjectDir(undefined, { ARCH_ROOT: '/env' }, '/cwd'), '/env')
  assert.equal(resolveProjectDir(undefined, {}, '/cwd'), '/cwd')
  assert.equal(resolveProjectDir('  ', { ARCH_ROOT: '/env' }, '/cwd'), '/env')
})
