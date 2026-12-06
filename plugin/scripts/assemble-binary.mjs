// 把 Rust 引擎产物装进插件 bin/，并写 SHA-256 清单。
// 本地：先 `cargo build --release`，再运行本脚本。
// CI：对每个目标设置 ARCH_GROWER_BIN_SOURCE。
import { chmodSync, copyFileSync, existsSync, mkdirSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs"
import { createHash } from "node:crypto"
import { join, resolve } from "node:path"
import { fileURLToPath } from "node:url"

const pluginRoot = fileURLToPath(new URL("..", import.meta.url))
const repoRoot = resolve(pluginRoot, "..")
const platform = process.env.ARCH_GROWER_TARGET_PLATFORM || process.platform
const arch = process.env.ARCH_GROWER_TARGET_ARCH || process.arch
const exeName = platform === "win32" ? "arch-grower.exe" : "arch-grower"
const source = resolve(
  process.env.ARCH_GROWER_BIN_SOURCE ||
    join(repoRoot, "rust", "target", "release", exeName),
)
if (!existsSync(source)) {
  console.error(`找不到 Rust 引擎：${source}`)
  console.error("先运行 rust/cargo build --release，或设置 ARCH_GROWER_BIN_SOURCE。")
  process.exit(1)
}
const cargo = readFileSync(join(repoRoot, "rust", "Cargo.toml"), "utf8")
const version = cargo.match(/^version\s*=\s*"([^"]+)"/m)?.[1] || "unknown"
const bytes = readFileSync(source)
const sha256 = createHash("sha256").update(bytes).digest("hex")
const target = `${platform}-${arch}`
// 默认只保留当前目标平台，避免把构建机上残留的其它平台二进制混进 tarball。
// 但发布多平台时需要累积：设置 ARCH_GROWER_KEEP_ALL=1，逐个目标跑一遍即可。
const binRoot = join(pluginRoot, "bin")
const keepAll = process.env.ARCH_GROWER_KEEP_ALL === "1"
if (existsSync(binRoot) && !keepAll) {
  for (const entry of readdirSync(binRoot)) {
    if (entry !== target) rmSync(join(binRoot, entry), { recursive: true, force: true })
  }
}
const outDir = join(pluginRoot, "bin", target)
mkdirSync(outDir, { recursive: true })
const outFile = join(outDir, exeName)
const manifestPath = join(outDir, "manifest.json")
let unchanged = false
try {
  unchanged =
    existsSync(outFile) &&
    createHash("sha256").update(readFileSync(outFile)).digest("hex") === sha256 &&
    JSON.parse(readFileSync(manifestPath, "utf8")).sha256 === sha256
} catch {
  unchanged = false
}
if (!unchanged) {
  let lastError
  for (let attempt = 0; attempt < 20; attempt += 1) {
    try {
      copyFileSync(source, outFile)
      lastError = undefined
      break
    } catch (error) {
      lastError = error
      if (error?.code !== "EBUSY" && error?.code !== "EPERM" && error?.code !== "EACCES") break
      await new Promise((resolveDelay) => setTimeout(resolveDelay, 100))
    }
  }
  if (lastError) throw lastError
  if (platform !== "win32") chmodSync(outFile, 0o755)
}
writeFileSync(
  manifestPath,
  JSON.stringify({ platform, arch, target, file: exeName, version, sha256 }, null, 2) + "\n",
)
console.log(`bundled ${target}: ${outFile} (${version}, sha256:${sha256.slice(0, 12)}…)`)
