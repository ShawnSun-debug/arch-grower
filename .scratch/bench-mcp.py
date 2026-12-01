"""量常驻 MCP 进程的单次请求延迟，对比每调用新起 CLI。"""
from __future__ import annotations

import json
import os
import subprocess
import sys
import time

REPO = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
MCP = os.path.join(REPO, "scripts", "arch_mcp.py")
CLI = os.path.join(REPO, "scripts", "arch_cli.py")


class Client:
    def __init__(self, project: str) -> None:
        self.proc = subprocess.Popen(
            [sys.executable, MCP],
            cwd=project,
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.DEVNULL,
            text=True,
            encoding="utf-8",
            env={**os.environ, "ARCH_ROOT": project},
        )
        self.next_id = 0
        self.request("initialize", {
            "protocolVersion": "2024-11-05",
            "capabilities": {},
            "clientInfo": {"name": "bench", "version": "0"},
        })

    def request(self, method: str, params: dict) -> dict:
        self.next_id += 1
        payload = {"jsonrpc": "2.0", "id": self.next_id, "method": method, "params": params}
        self.proc.stdin.write(json.dumps(payload) + "\n")
        self.proc.stdin.flush()
        line = self.proc.stdout.readline()
        return json.loads(line)

    def close(self) -> None:
        self.proc.stdin.close()
        self.proc.terminate()
        self.proc.wait(timeout=10)


def main() -> int:
    project = sys.argv[1]
    client = Client(project)
    try:
        client.request("tools/call", {"name": "arch_status", "arguments": {}})
        samples = []
        for _ in range(20):
            started = time.perf_counter()
            client.request("tools/call", {"name": "arch_focus", "arguments": {}})
            samples.append((time.perf_counter() - started) * 1000)
        samples.sort()
        print(f"mcp 常驻 单次 focus: 最快 {samples[0]:.1f}ms 中位 {samples[len(samples)//2]:.1f}ms")
    finally:
        client.close()

    samples = []
    for _ in range(5):
        started = time.perf_counter()
        subprocess.run([sys.executable, CLI, "focus"], cwd=project, capture_output=True)
        samples.append((time.perf_counter() - started) * 1000)
    samples.sort()
    print(f"每次新起 CLI 单次 focus: 最快 {samples[0]:.1f}ms")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
