// 真实写盘冒烟：用插件工具折叠空洞、新增节点，并核对落盘结果。
import { readFileSync } from 'node:fs'
import { join } from 'node:path'

import { createWriteTools, makeRunner } from '../lib/index.js'

const project = process.argv[2]
const run = makeRunner(project, process.env.PYTHON || 'python')
const tools = createWriteTools(run)
const byName = (name) => tools.find((tool) => tool.name === name)

const collapsed = await byName('arch_collapse').execute({
  node: 'core_transform',
  label: '算账',
  spec: '按月生成报表',
})
console.log('collapse:', collapsed.content.split('\n').find((line) => line.trim()) || '')

const added = await byName('arch_add_node').execute({
  node: 'ocr_parse',
  label: '小票识别',
  spec: '把照片识别成文本',
})
console.log('add-node:', added.content.split('\n').find((line) => line.trim()) || '')

const graph = JSON.parse(readFileSync(join(project, '.arch', 'graph.json'), 'utf8'))
const byId = (id) => graph.nodes.find((node) => node.id === id)
console.log('core_transform:', byId('core_transform')?.status, byId('core_transform')?.label)
console.log('ocr_parse:', byId('ocr_parse')?.status, byId('ocr_parse')?.spec)

try {
  await byName('arch_collapse').execute({ node: 'entry_input', label: 'x', spec: '超'.repeat(81) })
  console.log('overlong: NOT rejected (bad)')
} catch (error) {
  console.log('overlong:', error.message.slice(0, 30))
}
