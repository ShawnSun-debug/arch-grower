"""量不同导入集合的耗时，判断按需导入还能省多少。"""
from __future__ import annotations

import os
import subprocess
import sys
import time

REPO = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))

CASES = [
    ("stdlib only", "pass"),
    ("json+re", "import json, re"),
    ("common", "import sys; sys.path.insert(0,'scripts'); import arch_engine.common"),
    ("common+records", "import sys; sys.path.insert(0,'scripts'); import arch_engine.common, arch_engine.records"),
    ("+graph", "import sys; sys.path.insert(0,'scripts'); import arch_engine.common, arch_engine.records, arch_engine.graph"),
    ("+kernel/invariants/fold_ops", "import sys; sys.path.insert(0,'scripts'); import arch_engine.common, arch_engine.records, arch_engine.graph, arch_engine.kernel, arch_engine.invariants, arch_engine.fold_ops"),
    ("full arch_engine", "import sys; sys.path.insert(0,'scripts'); import arch_engine"),
]


def run(code: str, repeat: int = 5) -> float:
    best = None
    for _ in range(repeat):
        started = time.perf_counter()
        proc = subprocess.run([sys.executable, "-c", code], cwd=REPO, capture_output=True, text=True)
        elapsed = time.perf_counter() - started
        if proc.returncode != 0:
            return float("nan")
        best = elapsed if best is None else min(best, elapsed)
    return best


base = run("pass")
for name, code in CASES:
    best = run(code)
    print(f"{name:32s} {best*1000:7.1f}ms   net {((best-base)*1000):7.1f}ms")
