"""统计一次写操作中所有子进程调用（含 git）及耗时。"""
from __future__ import annotations

import os
import shutil
import subprocess
import sys
import tempfile

REPO = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
CLI = os.path.join(REPO, "scripts", "arch_cli.py")
AUDIT = os.path.join(REPO, ".scratch", "audit")


def main() -> int:
    tmp = tempfile.mkdtemp(prefix="archspawn-")
    log = os.path.join(tmp, "spawn.log")
    env = {
        **os.environ,
        "ARCH_SHADOW": "on",
        "ARCH_SPAWN_LOG": log,
        "PYTHONPATH": AUDIT + os.pathsep + os.environ.get("PYTHONPATH", ""),
    }
    try:
        subprocess.run([sys.executable, CLI, "init", "--seed", "trace", "--embed"], cwd=tmp, capture_output=True, env=env, check=True)
        open(log, "w").close()
        cli = os.path.join(tmp, ".arch", "scripts", "arch_cli.py")
        proc = subprocess.run(
            [sys.executable, cli, "collapse", "--node", "core_transform", "--label", "算账", "--spec", "按月出报表"],
            cwd=tmp, capture_output=True, env=env, text=True, encoding="utf-8",
        )
        print(f"exit={proc.returncode}")
        if proc.returncode != 0:
            print(proc.stderr[-400:])
        lines = [l for l in open(log, encoding="utf-8").read().splitlines() if l.strip()]
        total = sum(float(l.split("ms")[0]) for l in lines)
        print(f"子进程数 = {len(lines)}  合计 {total:.0f}ms")
        for line in lines:
            print("  " + line[:110])
    finally:
        shutil.rmtree(tmp, ignore_errors=True)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
