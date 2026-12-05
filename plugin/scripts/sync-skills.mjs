// 打包前把仓库里的两个技能生成到 plugin/skills/（随 npm 包分发）。
// 清单与自校验都在 scripts/sync_skill.py，这里只负责挑一个能用的 python 解释器。
import { spawnSync } from "node:child_process"
import { mkdirSync, readdirSync, rmSync } from "node:fs"
import { join } from "node:path"
import { fileURLToPath } from "node:url"

const repo = fileURLToPath(new URL("../../", import.meta.url))
const script = fileURLToPath(new URL("../../scripts/sync_skill.py", import.meta.url))
const target = fileURLToPath(new URL("../skills/arch-grower/", import.meta.url))
const skillsRoot = fileURLToPath(new URL("../skills/", import.meta.url))

// sync_skill.py 要求目标目录已存在；生成目录是构建产物，先建好再让它填。
//
// 每次同步前清空整个生成目录：清单是「该有哪些文件」的完整声明，
// 只删清单里点名的旧文件会在清单收缩时留下孤儿——例如 Python 引擎
// 移除后，skills/*/scripts/ 里的旧副本仍会被打进 npm 包。
if (process.env.ARCH_KEEP_SKILLS !== "1") {
  rmSync(skillsRoot, { recursive: true, force: true })
}
mkdirSync(target, { recursive: true })

function cleanGenerated(dir) {
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const path = join(dir, entry.name)
    if (entry.isDirectory() && entry.name === "__pycache__") {
      rmSync(path, { recursive: true, force: true })
    } else if (entry.isDirectory()) {
      cleanGenerated(path)
    } else if (entry.name.endsWith(".pyc")) {
      rmSync(path, { force: true })
    }
  }
}

const interpreters = process.platform === "win32" ? ["python", "py", "python3"] : ["python3", "python"]
for (const bin of interpreters) {
  const probe = spawnSync(bin, ["--version"], { encoding: "utf8" })
  if (probe.status !== 0) continue
  const run = spawnSync(bin, [script, target], { cwd: repo, stdio: "inherit" })
  if (run.status !== 0) process.exit(run.status ?? 1)
  // 技能目录是 npm 包内容：不要带入 Python 解释器缓存。
  cleanGenerated(skillsRoot)
  process.exit(0)
}
console.error("找不到可用的 python 解释器：打包需要它生成 plugin/skills/（装 python3 后重试）。")
process.exit(1)
