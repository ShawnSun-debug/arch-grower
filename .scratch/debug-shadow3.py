"""复刻 _run_shadow_git 的环境，逐条执行 add/commit 并打印退出码与 stderr。"""
import os
import subprocess
import sys

ws, store = sys.argv[1], sys.argv[2]
os.chdir(ws)
env = {k: v for k, v in os.environ.items() if not k.startswith("GIT_")}
env["GIT_DIR"] = os.path.join(store, "shadow.git")
env["GIT_WORK_TREE"] = store

for args in (
    ["add", "-f", "--", "graph.json", "records.json"],
    ["-c", "user.name=arch-grower", "-c", "user.email=arch@local", "commit", "-m", "repro"],
):
    proc = subprocess.run(["git", *args], capture_output=True, text=True, env=env)
    print("$ git", " ".join(args))
    print("  exit =", proc.returncode)
    print("  out  =", proc.stdout.strip()[:200])
    print("  err  =", proc.stderr.strip()[:200])
