import assert from 'node:assert/strict'
import test from 'node:test'

import { archStatus, resolveProjectDir, toUserError } from '../lib/index.js'

const ok = (stdout) => ({ code: 0, stdout, stderr: '' })
const fail = (stderr) => ({ code: 2, stdout: '', stderr })

test('arch_status 返回引擎原文', async () => {
  const calls = []
  const run = async (args) => {
    calls.push(args)
    return ok('项目状态：进行中\n节点 3 个\n')
  }

  const result = await archStatus(run)

  assert.deepEqual(calls, [['status']])
  assert.equal(result.content, '项目状态：进行中\n节点 3 个')
})

test('引擎失败时把原文交给用户，而不是吞掉', async () => {
  const run = async () => fail('spec 最多 80 字（当前 96 字）')

  await assert.rejects(
    () => archStatus(run),
    /spec 最多 80 字/,
  )
})

test('没有输出时也不返回空错误', () => {
  assert.equal(toUserError({ code: 3, stdout: '', stderr: '' }), 'arch_cli 退出码 3')
})

test('项目目录按 显式配置 > ARCH_ROOT > cwd 解析', () => {
  assert.equal(resolveProjectDir('/configured', { ARCH_ROOT: '/env' }, '/cwd'), '/configured')
  assert.equal(resolveProjectDir(undefined, { ARCH_ROOT: '/env' }, '/cwd'), '/env')
  assert.equal(resolveProjectDir(undefined, {}, '/cwd'), '/cwd')
  assert.equal(resolveProjectDir('  ', { ARCH_ROOT: '/env' }, '/cwd'), '/env')
})
