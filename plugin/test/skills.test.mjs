// 回归：npm 包自带的两个技能能被注册成技能 provider（装插件即有技能）。
import assert from 'node:assert/strict'
import { existsSync } from 'node:fs'
import { join } from 'node:path'
import test from 'node:test'
import { fileURLToPath } from 'node:url'

import { createSkillProvider, splitFrontmatter } from '../lib/index.js'

const skillsRoot = fileURLToPath(new URL('../skills/', import.meta.url))
const generated = existsSync(join(skillsRoot, 'arch-grower', 'SKILL.md'))

test('frontmatter 解析：取 name/description 并剥掉正文头部', () => {
  const { fields, body } = splitFrontmatter('---\nname: demo\ndescription: "示例技能: 有冒号"\n---\n正文\n')
  assert.equal(fields.get('name'), 'demo')
  assert.equal(fields.get('description'), '示例技能: 有冒号')
  assert.equal(body, '正文\n')
})

test('技能 provider 列出两个随包技能', { skip: generated ? false : '未生成 skills/，先跑 npm run sync-skills' }, async () => {
  const provider = createSkillProvider()
  assert.equal(provider.name, 'arch-grower')

  const candidates = await provider.list()
  assert.deepEqual(
    candidates.map((candidate) => candidate.name).sort(),
    ['arch-grower', 'setup-arch-grower'],
  )
  for (const candidate of candidates) {
    assert.equal(candidate.provider, 'arch-grower')
    assert.equal(candidate.source, 'bundled')
    assert.equal(candidate.rank, 600)
    assert.equal(candidate.resourceBase.kind, 'directory')
    assert.ok(candidate.description.length > 0)
    assert.ok(existsSync(join(candidate.resourceBase.path, 'SKILL.md')))
  }

  for (const candidate of candidates) {
    const loaded = await provider.get(candidate)
    assert.ok(loaded !== undefined)
    assert.ok(loaded.content.length > 200)
    assert.ok(!loaded.content.startsWith('---'), '正文不应包含 frontmatter')
    // 技能里的命令都按「技能目录/scripts/arch_cli.py」写，目录里必须真有引擎。
    assert.ok(existsSync(join(loaded.resourceBase.path, 'scripts', 'arch_cli.py')))
  }
})
