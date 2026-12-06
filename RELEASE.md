# 发版清单

面向维护者。npm 包 `dsh-arch-grower` 的发布流程。

CI 只负责**构建与验证**（`.github/workflows/build-plugin.yml` 产出各平台 tarball 作为 artifact）。发布这一步留在本地手工执行——这是有意的：npm token 不进仓库，发版时机由人决定。

该 workflow 有两个入口：推 `plugin-v*` tag 自动触发，或在 Actions 页面手工 `workflow_dispatch`。

## 前置条件

- 已安装 Node 20+（CI 用 20；本地 npm 11 的 `NPM_REENTRY_LIMIT` 会让嵌套调用 `npm` 的脚本失败，见「已知问题」）
- 有 npm 发布权限（账号需在 `dsh-arch-grower` 的 maintainers 里）
- Rust 工具链可构建本平台二进制：`cargo build --release` 能跑通

## 发版步骤

### 1. 确认待发布内容

```bash
git status                  # 工作区必须干净
git log --oneline -5        # 确认该发的提交都在
```

### 2. 更新版本号

```bash
cd plugin
npm version patch|minor|major --no-git-tag-version
```

版本号改动会带进下面的提交。**注意**：`rust/Cargo.toml` 的版本是引擎版本，与 npm 包版本是两个东西，各自独立。

### 3. 本地全量验证

```bash
# 引擎侧
cd rust && cargo test --all-targets && cargo clippy --all-targets -- -D warnings

# 插件侧
cd plugin && npm ci && node node_modules/typescript/bin/tsc -p tsconfig.json
node --test test/

# 文档漂移
node scripts/check-docs.mjs
```

### 4. 构建各平台二进制

逐个平台累积进 `plugin/bin/`：

```bash
cd plugin
ARCH_GROWER_KEEP_ALL=1 \
ARCH_GROWER_TARGET_PLATFORM=win32 \
ARCH_GROWER_TARGET_ARCH=x64 \
ARCH_GROWER_BIN_SOURCE=/path/to/arch-grower.exe \
node scripts/assemble-binary.mjs
```

对每个目标重复：`win32-x64`、`darwin-arm64`、`linux-x64`。

不做 `ARCH_GROWER_KEEP_ALL=1` 时脚本会删掉其它平台目录，只留当前目标。

### 5. 打包前一瞥

```bash
npm pack --dry-run --ignore-scripts
```

看 `Tarball Contents` 里 `bin/<平台>/` 是否三平台齐全、`skills/` 是否在、文件数是否合理（当前约 62 个）。

### 6. 发布

```bash
npm publish --ignore-scripts --access public --registry=https://registry.npmjs.org
```

`--ignore-scripts` 跳过 `prepublishOnly`，避免重新触发构建链。前提是第 3、4 步已经手动跑过。

### 7. 确认

```bash
npm view dsh-arch-grower version --registry=https://registry.npmjs.org
npm view dsh-arch-grower dist-tags --registry=https://registry.npmjs.org
```

**注意**：registry 的读结果有缓存延迟，刚发布后可能仍显示旧版本。以 `dist-tags.latest` 为准，必要时等 1 分钟再查。

### 8. 打 tag 与推送

```bash
git add -A && git commit -m "chore(release): 发布 <版本>"
git tag plugin-v<版本>
git push origin main --tags
```

推 tag 会触发 CI 的 `build plugin artifacts`，产出各平台 tarball 作为 artifact，可用来交叉核对本次发布内容。

## 已知问题

**`NPM_REENTRY_LIMIT`**：npm 11.x 会拦截「npm 脚本里再调 npm」的递归。本仓库的 `prepack` / `prepublishOnly` 会触发 `npm run build`，其中又调 `npm run`。在 npm 11 上本地执行 `npm publish` 需要用 `--ignore-scripts` 并手动跑构建步骤（如第 6 步）。CI 用 Node 20（npm 10），无此限制。

**不能重复发布同一版本**：`npm publish` 对已发布的版本号直接报错（`You cannot publish over the previously published versions`）。演练时若想验证发布链路，把版本号临时改成未占用的值（例如 `<下一版本>-rehearsal.0`）。

**预发布版本必须带 `--tag`**：形如 `1.2.3-beta.0` 的版本号不指定 dist-tag 会被拒绝（`You must specify a tag using --tag when publishing a prerelease version`）。正式版不需要，演练时用 `--tag rehearsal` 之类，别用 `latest` 以免污染稳定标签。

**`npm pack` 的 prepack 会重建 `skills/`**：`plugin/skills/` 是 gitignore 的构建产物。若在干净检出上直接 `npm pack`，prepack 会先生成它——这是正常的，不是状态污染。

## 未验证的部分

- **macOS / Linux 二进制只在 CI 上构建过，没有在真实设备上手工跑过**。CI 的构建与测试通过只证明代码正确，不证明产物在对应平台上可执行（例如动态链接、签名、权限位）。
- 首次真正发布多平台前，建议在一台真实的 macOS 与 Linux 上装上 tarball 跑一遍 `arch-grower init` + `export-ui`。
- 三平台包是在 Windows 上把同一个二进制复制成三份来验证打包机制的，不能作为「macOS/Linux 可执行」的证据。

## 演练记录

2026-06 于本机（Windows）执行：

| 项 | 实测结果 |
|---|---|
| `npm publish --dry-run`（临时版本 + `--tag rehearsal`） | 退出码 0，**2.3 秒** |
| 产物 | **62 个文件 / 4.1 MB** |
| 三平台二进制 | `bin/win32-x64`、`bin/darwin-arm64`、`bin/linux-x64` 各含二进制 + `manifest.json` |
| `npm pack` 产物 | 三平台齐全，SHA 校验通过 |
| CI（`3e177fa`） | docs / plugin / clippy / rust×3 **全绿** |
| 插件测试 | 49 / 49 |
| Rust 测试 | 106 通过 |

演练中发现并已补进本文档的两条规则：不能重复发布同一版本、预发布版本必须带 `--tag`。
