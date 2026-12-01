"""统计一次写操作里起了几个 git 进程，以及各自耗时。"""
from __future__ import annotations

import os
import shutil
import subprocess
import sys
import tempfile
import time

REPO = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
CLI = os.path.join(REPO, "scripts", "arch_cli.py")
WRAP_DIR = os.path.join(REPO, ".scratch", "gitwrap")


def main() -> int:
    tmp = tempfile.mkdtemp(prefix="archgit-")
    log = os.path.join(tmp, "git.log")
    env = {
        **os.environ,
        "ARCH_SHADOW": "on",
        "ARCH_GIT_LOG": log,
        "PATH": WRAP_DIR + os.pathsep + os.environ["PATH"],
    }
    try:
        subprocess.run(
            [sys.executable, CLI, "init", "--seed", "trace", "--embed"],
            cwd=tmp, capture_output=True, env=env, check=True,
        )
        open(log, "w").close()
        cli = os.path.join(tmp, ".arch", "scripts", "arch_cli.py")
        started = time.perf_counter()
        proc = subprocess.run(
            [sys.executable, cli, "collapse", "--node", "core_transform", "--label", "算账", "--spec", "按月出报表"],
            cwd=tmp, capture_output=True, env=env, text=True, encoding="utf-8",
        )
        elapsed = time.perf_counter() - started
        print(f"collapse 总耗时 {elapsed*1000:.0f}ms  exit={proc.returncode}")
        if proc.returncode != 0:
            print(proc.stderr[-400:])
        calls = [line for line in open(log, encoding="utf-8", errors="replace").read().splitlines() if line.strip()]
        print(f"git 进程数 = {len(calls)}")
        for i, call in enumerate(calls, 1):
            print(f"  {i}. git {call[:120]}")
    finally:
        shutil.rmtree(tmp, ignore_errors=True)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
