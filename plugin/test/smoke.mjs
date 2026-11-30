import { archStatus, makeRunner, resolveProjectDir } from '../lib/index.js'

const project = process.argv[2]
const run = makeRunner(project, process.env.PYTHON || 'python')
const started = Date.now()
const result = await archStatus(run)
console.log('project:', resolveProjectDir(project))
console.log('elapsed_ms:', Date.now() - started)
console.log('--- 前 6 行 ---')
console.log(
  result.content
    .split('\n')
    .slice(0, 6)
    .join('\n'),
)
