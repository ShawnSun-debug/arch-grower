"""性能基线：CLI 冷启动、MCP 握手、写路径、导出。

用法：python .scratch/bench.py <项目目录>
"""
from __future__ import annotations

import json
import os
import shutil
import subprocess
import sys
import tempfile
import time

REPO = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
CLI = os.path.join(REPO, "scripts", "arch_cli.py")
MCP = os.path.join(REPO, "scripts", "arch_mcp.py")


def timed(cmd, cwd, env=None, repeat=3):
    """跑 repeat 次，返回 (最快, 中位, 全部)。"""
    samples = []
    full_env = dict(os.environ)
    full_env.update(env or {})
    for _ in range(repeat):
        started = time.perf_counter()
        proc = subprocess.run(cmd, cwd=cwd, capture_output=True, text=True, encoding="utf-8", env=full_env)
        samples.append(time.perf_counter() - started)
        if proc.returncode != 0:
            return None, None, [proc.stderr[-300:]]
    samples.sort()
    return samples[0], samples[len(samples) // 2], samples


def mcp_handshake(project: str, repeat: int = 3) -> float:
    """起 stdio 服务端 → initialize → 关闭，取最快一次。"""
    best = None
    for _ in range(repeat):
        started = time.perf_counter()
        proc = subprocess.Popen(
            [sys.executable, MCP],
            cwd=project,
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
            encoding="utf-8",
            env={**os.environ, "ARCH_ROOT": project},
        )
        request = {
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2024-11-05",
                "capabilities": {},
                "clientInfo": {"name": "bench", "version": "0"},
            },
        }
        proc.stdin.write(json.dumps(request) + "\n")
        proc.stdin.flush()
        proc.stdout.readline()
        elapsed = time.perf_counter() - started
        proc.stdin.close()
        proc.terminate()
        proc.wait(timeout=10)
        if best is None or elapsed < best:
            best = elapsed
    return best


def main() -> int:
    project = sys.argv[1] if len(sys.argv) > 1 else None
    print(f"python = {sys.executable}")

    fastest, median, _ = timed([sys.executable, "-c", "pass"], REPO, repeat=5)
    print(f"bare python            {fastest*1000:7.1f}ms (median {median*1000:.1f})")

    fastest, median, _ = timed([sys.executable, "-c", "import sys; sys.path.insert(0, 'scripts'); import arch_engine"], REPO, repeat=5)
    print(f"import arch_engine     {fastest*1000:7.1f}ms (median {median*1000:.1f})")

    if not project:
        return 0

    for name, args in [
        ("status", ["status"]),
        ("focus", ["focus"]),
        ("facts --all", ["facts", "--all"]),
        ("doctor", ["doctor"]),
        ("export-ui", ["export-ui", "--out", os.path.join(project, ".bench-export.html")]),
    ]:
        fastest, median, err = timed([sys.executable, CLI] + args, project)
        if fastest is None:
            print(f"{name:22s} FAILED {err}")
        else:
            print(f"{name:22s} {fastest*1000:7.1f}ms (median {median*1000:.1f})")

    mcp_best = mcp_handshake(project)
    print(f"{'mcp initialize':22s} {mcp_best*1000:7.1f}ms")

    # 写路径：临时项目，分别测 shadow 开与关。
    for shadow in ("on", "off"):
        tmp = tempfile.mkdtemp(prefix="archbench-")
        try:
            subprocess.run(
                [sys.executable, CLI, "init", "--seed", "bench", "--embed"],
                cwd=tmp, capture_output=True, env={**os.environ, "ARCH_SHADOW": shadow}, check=True,
            )
            cli = os.path.join(tmp, ".arch", "scripts", "arch_cli.py")
            fastest, median, _ = timed(
                [sys.executable, cli, "collapse", "--node", "core_transform", "--label", "算账", "--spec", "按月出报表"],
                tmp, env={"ARCH_SHADOW": shadow}, repeat=3,
            )
            print(f"collapse shadow={shadow:3s}  {fastest*1000:7.1f}ms (median {median*1000:.1f})")
            fastest, median, _ = timed(
                [sys.executable, cli, "add-node", "--node", f"n{time.time_ns()}", "--label", "节点", "--spec", "一句话"],
                tmp, env={"ARCH_SHADOW": shadow}, repeat=3,
            )
            print(f"add-node shadow={shadow:3s} {fastest*1000:7.1f}ms (median {median*1000:.1f})")
        finally:
            shutil.rmtree(tmp, ignore_errors=True)

    exported = os.path.join(project, ".bench-export.html")
    if os.path.exists(exported):
        os.remove(exported)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
