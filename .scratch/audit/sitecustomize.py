"""通过 sitecustomize 给 subprocess 打点：记录每次子进程调用与耗时。"""
import os
import subprocess
import time

_LOG = os.environ.get("ARCH_SPAWN_LOG")
_orig_popen_init = subprocess.Popen.__init__


def _patched_init(self, args, *rest, **kwargs):
    started = time.perf_counter()
    try:
        _orig_popen_init(self, args, *rest, **kwargs)
    finally:
        if _LOG:
            elapsed = (time.perf_counter() - started) * 1000
            label = args if isinstance(args, str) else " ".join(str(a) for a in args)
            with open(_LOG, "a", encoding="utf-8") as handle:
                handle.write(f"{elapsed:.0f}ms\t{label}\n")


if _LOG:
    subprocess.Popen.__init__ = _patched_init
