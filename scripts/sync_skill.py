"""Sync this repo into the installed skill directories.

Two skills ship from this repo:

  arch-grower          —— 推演本身（主循环、记录、看板）
  setup-arch-grower    —— 只负责配置：选状态存放位置、初始化、内嵌引擎、写 .gitignore

The skill used to rot: docs were copied by hand, the engine stayed months
behind (MAX_ACTIVE_HOLES=3 long after the repo moved on). This script is the
single source of truth for "what a skill install contains":

  python scripts/sync_skill.py [target_dir]

Default targets are ~/.dsh/skills/arch-grower and ~/.dsh/skills/setup-arch-grower
(when target_dir is given, the setup skill goes to its sibling directory).
`plugin/scripts/sync-skills.mjs` reuses this script at packaging time to generate
`plugin/skills/`, so installing the npm plugin also brings both skills.
Only known files are overwritten; skill-only files are never deleted — except
the stale scripts/dashboard_template.html (moved into arch_engine/) and
__pycache__ litter. A .sync-manifest.json records the repo commit, date and
engine version so staleness is checkable.
"""

import datetime
import json
import shutil
import subprocess
import sys
from pathlib import Path

REPO = Path(__file__).resolve().parent.parent

# 两个技能共用的载荷。
#
# 注意：Python 引擎已于 0.5.2 移除，技能包不再携带 scripts/arch_engine/。
# 引擎实现统一由 plugin 内的 Rust 二进制提供；技能文档仍保留在包内，
# 供 agent 读取工作流约定。
SHARED_FILES = [
    "LICENSE",
    "README.md",
    "MANIFESTO.md",
]

SHARED_GLOBS = [
    "references/*.md",
    "docs/examples/*",
    "docs/images/*",
]

# 每个技能自己的入口文档。
SKILLS = [
    ("arch-grower", "SKILL.md"),
    ("setup-arch-grower", "setup/SKILL.md"),
]

# Moved into the package by T5; the old location shadows nothing but confuses.
STALE_FILES = [
    "scripts/dashboard_template.html",
]


def _repo_commit() -> str:
    try:
        out = subprocess.run(
            ["git", "-C", str(REPO), "rev-parse", "--short", "HEAD"],
            capture_output=True,
            text=True,
            timeout=30,
            check=False,
        )
        return out.stdout.strip() if out.returncode == 0 else "unknown"
    except (OSError, subprocess.SubprocessError):
        return "unknown"


def _engine_version() -> str:
    """引擎版本现在来自 Rust 侧；Python 引擎已移除。"""
    try:
        cargo = (REPO / "rust" / "Cargo.toml").read_text(encoding="utf-8")
    except OSError:
        return "unknown"
    for line in cargo.splitlines():
        stripped = line.strip()
        if stripped.startswith("version"):
            return stripped.split("=", 1)[1].strip().strip('"')
    return "unknown"


def _install_one(target: Path, skill_md: Path, version: str, commit: str) -> int:
    copied: list = []
    dst = target / "SKILL.md"
    dst.parent.mkdir(parents=True, exist_ok=True)
    shutil.copy2(skill_md, dst)
    copied.append("SKILL.md")
    for name in SHARED_FILES:
        src = REPO / name
        if not src.exists():
            continue
        out = target / name
        out.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(src, out)
        copied.append(name)
    for pattern in SHARED_GLOBS:
        for src in sorted(REPO.glob(pattern)):
            if not src.is_file():
                continue
            rel = src.relative_to(REPO)
            out = target / rel
            out.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(src, out)
            copied.append(str(rel).replace("\\", "/"))

    for name in STALE_FILES:
        stale = target / name
        if stale.exists():
            stale.unlink()
            print(f"删除过期文件: {name}")
    # 引擎已改为随插件分发的 Rust 二进制，技能包里不再有可清理的 Python 缓存；
    # 这里只清理历史遗留，保证老安装升级后不残留。
    for cache in target.rglob("__pycache__"):
        shutil.rmtree(cache, ignore_errors=True)

    manifest = {
        "repo_commit": commit,
        "synced_at": datetime.datetime.now().astimezone().isoformat(timespec="seconds"),
        "engine_version": version,
        "files": copied,
    }
    (target / ".sync-manifest.json").write_text(
        json.dumps(manifest, indent=2, ensure_ascii=False) + "\n",
        encoding="utf-8",
    )

    # 自校验：技能包必须自带 SKILL.md，且清单里的每个文件都真的落地了
    # （catches half-copies）。引擎版本来自 Rust 的 Cargo.toml。
    missing = [name for name in copied if not (target / name).exists()]
    if not (target / "SKILL.md").exists():
        missing.append("SKILL.md")
    if missing:
        raise SystemExit(f"{target.name} 校验失败，缺少 {len(missing)} 个文件：{missing[:5]}")
    return len(copied)


def main() -> None:
    skills_root = Path.home() / ".dsh" / "skills"
    if len(sys.argv) > 1:
        explicit = Path(sys.argv[1]).resolve()
        if not explicit.is_dir():
            raise SystemExit(f"技能目录不存在：{explicit}\n用法: python scripts/sync_skill.py [target_dir]")
        targets = {"arch-grower": explicit, "setup-arch-grower": explicit.parent / "setup-arch-grower"}
    else:
        targets = {name: skills_root / name for name, _ in SKILLS}

    for name, target in targets.items():
        resolved = target.resolve()
        if resolved == REPO.resolve() or resolved in REPO.resolve().parents:
            raise SystemExit("拒绝：目标目录不能是仓库本身或其上级目录，会自覆盖。")
        target.mkdir(parents=True, exist_ok=True)

    version = _engine_version()
    commit = _repo_commit()
    total = 0
    for name, skill_md in SKILLS:
        count = _install_one(targets[name], REPO / skill_md, version, commit)
        total += count
        print(f"已安装 {name}: {count} 个文件 -> {targets[name]}")
    print(f"同步完成：共 {total} 个文件，引擎 {version}，提交 {commit}")


if __name__ == "__main__":
    main()
