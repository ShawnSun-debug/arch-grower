// 验证已发布产物：从安装目录 import，真实跑一次只读工具。
import { archStatus, makeRunner } from 'dsh-arch-grower'

const project = process.argv[2]
const result = await archStatus(makeRunner(project, process.env.PYTHON || 'python'))
const first = result.content.split('\n').find((line) => line.trim()) || ''
console.log('import_ok:', first)
