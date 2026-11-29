"""Sync this repo into an installed arch-grower skill directory.

The skill used to rot: docs were copied by hand, the engine stayed months
behind (MAX_ACTIVE_HOLES=3 long after the repo moved on). This script is the
single source of truth for "what a skill install contains":

  python scripts/sync_skill.py [target_dir]

Default target is ~/.dsh/skills/arch-grower. Only known files are
overwritten; skill-only files are never deleted — except the stale
scripts/dashboard_template.html (moved into arch_engine/ by T5) and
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

SKILL_FILES = [
    "SKILL.md",
    "LICENSE",
    "README.md",
    "MANIFESTO.md",
    "pyproject.toml",
    "scripts/arch_cli.py",
    "scripts/arch_mcp.py",
]

SKILL_GLOBS = [
    "references/*.md",
    "scripts/arch_engine/*.py",
    "scripts/arch_engine/dashboard_template.html",
    "tests/*.py",
    "docs/examples/*",
    "docs/images/*",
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


def main() -> None:
    default = Path.home() / ".dsh" / "skills" / "arch-grower"
    target = Path(sys.argv[1]).resolve() if len(sys.argv) > 1 else default
    if not target.is_dir():
        raise SystemExit(f"技能目录不存在：{target}\n用法: python scripts/sync_skill.py [target_dir]")
    if (target.resolve() == REPO.resolve()) or REPO in target.resolve().parents:
        raise SystemExit("拒绝：目标目录就是仓库本身或其子目录，会自覆盖。")

    copied: list = []
    for name in SKILL_FILES:
        src = REPO / name
        if src.exists():
            dst = target / name
            dst.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(src, dst)
            copied.append(name)
    for pattern in SKILL_GLOBS:
        for src in sorted(REPO.glob(pattern)):
            if not src.is_file():
                continue
            rel = src.relative_to(REPO)
            dst = target / rel
            dst.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(src, dst)
            copied.append(str(rel).replace("\\", "/"))

    for name in STALE_FILES:
        stale = target / name
        if stale.exists():
            stale.unlink()
            print(f"删除过期文件: {name}")
    purged = 0
    for cache in list((target / "scripts").rglob("__pycache__")) + list((target / "tests").rglob("__pycache__")):
        shutil.rmtree(cache, ignore_errors=True)
        purged += 1
    if purged:
        print(f"清理 __pycache__: {purged} 个")

    version = _engine_version()
    manifest = {
        "repo_commit": _repo_commit(),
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
        raise SystemExit(f"校验失败（期望 {version}|True，实际 {got!r}）：{proc.stderr[:500]}")
    print(f"同步完成：{len(copied)} 个文件，引擎 {version}，提交 {manifest['repo_commit']}")


if __name__ == "__main__":
    main()
