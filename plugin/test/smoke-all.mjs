// 对真实项目跑全部只读工具，确认参数映射在真 CLI 上也成立。
import { createReadTools, makeRunner } from '../lib/index.js'

const project = process.argv[2]
const run = makeRunner(project, process.env.PYTHON || 'python')
const tools = createReadTools(run)

for (const tool of tools) {
  const started = Date.now()
  try {
    const args = tool.name === 'arch_focus' ? {} : {}
    const result = await tool.execute(args)
    const head = result.content.split('\n').find((line) => line.trim()) || ''
    console.log(`${tool.name}: ok ${Date.now() - started}ms | ${head}`)
  } catch (error) {
    console.log(`${tool.name}: FAILED | ${error.message}`)
  }
}
