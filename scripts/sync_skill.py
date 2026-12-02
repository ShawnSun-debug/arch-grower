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

# 两个技能共用的载荷：引擎、测试、文档都随包走，避免「技能里没有脚本」。
SHARED_FILES = [
    "LICENSE",
    "README.md",
    "MANIFESTO.md",
    "pyproject.toml",
    "scripts/arch_cli.py",
    "scripts/arch_mcp.py",
]

SHARED_GLOBS = [
    "references/*.md",
    "scripts/arch_engine/*.py",
    "scripts/arch_engine/dashboard_template.html",
    "tests/*.py",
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
        )
        return out.stdout.strip() if out.returncode == 0 else "unknown"
    except Exception:
        return "unknown"


def _engine_version() -> str:
    sys.path.insert(0, str(REPO / "scripts"))
    try:
        import arch_engine.common as common

        return getattr(common, "ENGINE_VERSION", "unknown")
    finally:
        sys.path.remove(str(REPO / "scripts"))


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
    for cache in list((target / "scripts").rglob("__pycache__")) + list((target / "tests").rglob("__pycache__")):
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

    # Verify with a clean interpreter: the installed copy must import and
    # report the same engine version (catches half-copies).
    probe = (
        "import sys; sys.path.insert(0, r'" + str(target / "scripts") + "');"
        "import arch_engine.common as c;"
        "import pathlib;"
        "t = pathlib.Path(c.__file__).resolve().parent / 'dashboard_template.html';"
        "print(getattr(c, 'ENGINE_VERSION', 'MISSING') + '|' + str(t.exists()))"
    )
    proc = subprocess.run([sys.executable, "-c", probe], capture_output=True, text=True, timeout=60)
    got = (proc.stdout or "").strip()
    if proc.returncode != 0 or not got.startswith(version + "|True"):
        raise SystemExit(f"{target.name} 校验失败（期望 {version}|True，实际 {got!r}）：{proc.stderr[:500]}")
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
