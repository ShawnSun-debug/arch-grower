import { existsSync } from 'node:fs'
import { readFile } from 'node:fs/promises'
import { join } from 'node:path'
import { fileURLToPath } from 'node:url'

import type { Context } from '@deepseek-ai/cordis'

/**
 * 随 npm 包分发的两个技能（由 `scripts/sync_skill.py` 在打包前生成到 `skills/`）：
 *
 * - `arch-grower`：推演主循环（SKILL.md 在仓库根目录）
 * - `setup-arch-grower`：只负责配置状态目录与内嵌引擎（SKILL.md 在 `setup/`）
 *
 * 插件加载时把它们注册成技能 provider，于是 `dsh plugin add` 之后技能列表里
 * 立刻就有这两个技能，不用再手工跑 `sync_skill.py`。
 */
const PROVIDER_NAME = 'arch-grower'

/** 技能目录在包内的位置：`lib/skills.js` → `../skills/`。 */
const SKILLS_ROOT = fileURLToPath(new URL('../skills/', import.meta.url))

/** 目录名即技能名，顺序与 sync_skill.py 的 SKILLS 清单一致。 */
const SKILL_DIRS = ['arch-grower', 'setup-arch-grower'] as const

/** 与官方内置技能同级（`@deepseek-ai/dsh-skill` 的 BUNDLED_SKILL_RANK，包未导出类型时按值同步）。 */
const BUNDLED_SKILL_RANK = 600

/** 技能调用策略：模型可以直接调用，用户也能用斜杠显式触发。 */
export interface SkillInvocation {
  modelInvocable: boolean
  userInvocable: boolean
}

/** 技能摘要：`skill` 工具列目录时看到的内容。 */
export interface SkillCandidate {
  name: string
  description: string
  invocation: SkillInvocation
  provider: string
  source: string
  resourceBase: { kind: 'directory'; path: string }
  rank: number
  locator: { directory: string; path: string }
}

/** 加载后的完整技能。 */
export interface LoadedSkill {
  name: string
  description: string
  invocation: SkillInvocation
  provider: string
  source: string
  resourceBase: { kind: 'directory'; path: string }
  path: string
  content: string
}

/** `ctx.skills` 在本插件里用到的最小接口（类型由 @deepseek-ai/dsh-skill 提供，这里不引依赖）。 */
export interface SkillProvider {
  name: string
  list(options?: { cwd?: string; signal?: AbortSignal }): Promise<SkillCandidate[]>
  get(candidate: SkillCandidate, options?: { signal?: AbortSignal }): Promise<LoadedSkill | undefined>
}

interface SkillHost {
  skills: { registerProvider(create: () => SkillProvider): () => void }
}

interface Frontmatter {
  fields: Map<string, string>
  body: string
}

/** 去掉 `---` frontmatter，并返回键值对；正文保持原样。 */
export function splitFrontmatter(source: string): Frontmatter {
  const text = source.replace(/^\uFEFF/, '')
  if (!text.startsWith('---')) return { fields: new Map(), body: text }
  const end = text.indexOf('\n---', 3)
  if (end === -1) return { fields: new Map(), body: text }
  const header = text.slice(3, end)
  const body = text.slice(end + 4).replace(/^\r?\n/, '')
  const fields = new Map<string, string>()
  for (const line of header.split(/\r?\n/)) {
    const match = /^([A-Za-z0-9_-]+):\s*(.*)$/.exec(line)
    if (match === null) continue
    const value = match[2].trim().replace(/^(['"])(.*)\1$/, '$2')
    if (value.length > 0) fields.set(match[1], value)
  }
  return { fields, body }
}

/** 读一个技能目录里的 SKILL.md 并拼出候选摘要；目录不存在时返回 undefined。 */
async function readCandidate(directory: string): Promise<SkillCandidate | undefined> {
  const file = join(SKILLS_ROOT, directory, 'SKILL.md')
  if (!existsSync(file)) return undefined
  const { fields } = splitFrontmatter(await readFile(file, 'utf8'))
  const name = fields.get('name')?.trim() || directory
  const description = fields.get('description')?.trim()
  if (description === undefined) return undefined
  return {
    name,
    description,
    invocation: { modelInvocable: true, userInvocable: true },
    provider: PROVIDER_NAME,
    source: 'bundled',
    resourceBase: { kind: 'directory', path: join(SKILLS_ROOT, directory) },
    rank: BUNDLED_SKILL_RANK,
    locator: { directory: join(SKILLS_ROOT, directory), path: file },
  }
}

/** 构造只读的技能 provider：目录缺失时跳过该技能，保证开发态没生成 skills/ 也能加载插件。 */
export function createSkillProvider(): SkillProvider {
  return {
    name: PROVIDER_NAME,
    async list() {
      const candidates: SkillCandidate[] = []
      for (const directory of SKILL_DIRS) {
        const candidate = await readCandidate(directory)
        if (candidate !== undefined) candidates.push(candidate)
      }
      return candidates
    },
    async get(candidate) {
      const file = candidate.locator?.path ?? join(SKILLS_ROOT, candidate.name, 'SKILL.md')
      if (!existsSync(file)) return undefined
      const { fields, body } = splitFrontmatter(await readFile(file, 'utf8'))
      return {
        name: candidate.name,
        description: fields.get('description')?.trim() || candidate.description,
        invocation: candidate.invocation,
        provider: PROVIDER_NAME,
        source: 'bundled',
        resourceBase: { kind: 'directory', path: candidate.locator?.directory ?? join(SKILLS_ROOT, candidate.name) },
        path: file,
        content: body,
      }
    },
  }
}

/** 把技能 provider 挂到宿主上，返回注销函数（交给 `ctx.effect` 回收）。 */
export function registerSkills(ctx: Context): () => void {
  const host = ctx as unknown as Partial<SkillHost>
  if (host.skills === undefined) return () => {}
  return host.skills.registerProvider(() => createSkillProvider())
}
