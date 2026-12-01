"""对比 shadow 开/关的写路径耗时，并给出 cProfile 前若干项。"""
from __future__ import annotations

import cProfile
import io
import os
import pstats
import shutil
import subprocess
import sys
import tempfile
import time

REPO = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
CLI = os.path.join(REPO, "scripts", "arch_cli.py")


def make_project(shadow: str) -> str:
    tmp = tempfile.mkdtemp(prefix="archcmp-")
    subprocess.run(
        [sys.executable, CLI, "init", "--seed", "bench", "--embed"],
        cwd=tmp, capture_output=True, env={**os.environ, "ARCH_SHADOW": shadow}, check=True,
    )
    return tmp


def timed_run(tmp: str, shadow: str, repeat: int = 4) -> float:
    cli = os.path.join(tmp, ".arch", "scripts", "arch_cli.py")
    samples = []
    for _ in range(repeat):
        started = time.perf_counter()
        proc = subprocess.run(
            [sys.executable, cli, "collapse", "--node", "core_transform", "--label", "算账", "--spec", "按月出报表"],
            cwd=tmp, capture_output=True, env={**os.environ, "ARCH_SHADOW": shadow},
        )
        samples.append(time.perf_counter() - started)
        if proc.returncode != 0:
            print("失败：", proc.stderr[-300:].decode("utf-8", "replace"))
            break
    return min(samples) if samples else float("nan")


def main() -> int:
    for shadow in ("on", "off"):
        tmp = make_project(shadow)
        try:
            print(f"collapse shadow={shadow:3s} {timed_run(tmp, shadow)*1000:7.1f}ms")
        finally:
            shutil.rmtree(tmp, ignore_errors=True)

    tmp = make_project("on")
    try:
        cli = os.path.join(tmp, ".arch", "scripts", "arch_cli.py")
        sys.path.insert(0, os.path.join(tmp, ".arch", "scripts"))
        os.chdir(tmp)
        os.environ["ARCH_SHADOW"] = "on"
        import arch_engine  # noqa: F401
        from arch_engine import arch_cli as cli_mod  # type: ignore

        profile = cProfile.Profile()
        buffer = io.StringIO()
        profile.enable()
        try:
            cli_mod.main(["collapse", "--node", "entry_input", "--label", "入口", "--spec", "接收用户请求"])
        except SystemExit:
            pass
        profile.disable()
        pstats.Stats(profile, stream=buffer).sort_stats("cumulative").print_stats(14)
        print(buffer.getvalue()[:2600])
    finally:
        shutil.rmtree(tmp, ignore_errors=True)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
