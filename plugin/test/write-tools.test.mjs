import assert from 'node:assert/strict'
import test from 'node:test'

import { createCliCaller, createWriteTools } from '../lib/index.js'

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

test('注册两个写工具，名字稳定', () => {
  const { run } = recorder()
  assert.deepEqual(
    createWriteTools(createCliCaller(run)).map((tool) => tool.name),
    ['arch_collapse', 'arch_add_node'],
  )
})

test('collapse 把必填参数与可选旗标映射成 CLI 参数', async () => {
  const { calls, run } = recorder(ok('已折叠'))

  await toolNamed(createWriteTools(createCliCaller(run)), 'arch_collapse').execute({
    node: 'core_transform',
    label: '算账',
    spec: '按月生成报表',
    stage: '实现',
    role: 'hub',
    scope: 'sub_a',
  })

  assert.deepEqual(calls, [
    [
      'collapse',
      '--node',
      'core_transform',
      '--label',
      '算账',
      '--spec',
      '按月生成报表',
      '--stage',
      '实现',
      '--role',
      'hub',
      '--in',
      'sub_a',
    ],
  ])
})

test('add-node 省略可选参数时不带多余旗标', async () => {
  const { calls, run } = recorder(ok('已新增'))

  await toolNamed(createWriteTools(createCliCaller(run)), 'arch_add_node').execute({
    node: 'ocr',
    label: '识别',
    spec: '把小票识别成文本',
  })

  assert.deepEqual(calls, [['add-node', '--node', 'ocr', '--label', '识别', '--spec', '把小票识别成文本']])
})

test('缺必填参数时本地就报错，不去调引擎', async () => {
  const { calls, run } = recorder()

  await assert.rejects(
    () => toolNamed(createWriteTools(createCliCaller(run)), 'arch_collapse').execute({ node: 'x', label: 'y' }),
    /缺少必填参数 spec/,
  )
  assert.deepEqual(calls, [], '参数不全时不应发起调用')
})

test('spec 超长的引擎报错原样透传', async () => {
  const caller = createCliCaller(async () => fail('spec 最多 80 字（当前 120 字）。看板右侧只放一句话职责：…'))

  await assert.rejects(
    () =>
      toolNamed(createWriteTools(caller), 'arch_collapse').execute({
        node: 'x',
        label: 'y',
        spec: '很长的说明'.repeat(10),
      }),
    /spec 最多 80 字/,
  )
})

test('熔断拒绝也原样透传', async () => {
  const caller = createCliCaller(async () => fail('活跃空洞已达上限（4）：先折叠或回收一个再继续。'))

  await assert.rejects(
    () =>
      toolNamed(createWriteTools(caller), 'arch_add_node').execute({
        node: 'x',
        label: 'y',
        spec: '一句话',
      }),
    /活跃空洞已达上限/,
  )
})
