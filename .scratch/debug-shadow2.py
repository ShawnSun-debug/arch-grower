"""从工作区（不设 ARCH_STATE_DIR，靠全局索引解析）打印 shadow 相关状态。"""
import os
import sys
import traceback

ws = sys.argv[1]
store = sys.argv[2]
os.chdir(ws)
sys.path.insert(0, os.path.join(store, "scripts"))

from arch_engine import common  # noqa: E402

print("cwd             =", os.getcwd())
print("ARCH_DIR        =", common.ARCH_DIR)
print("is_external     =", common._arch_dir_is_external())
print("SHADOW_GIT_DIR  =", common.SHADOW_GIT_DIR, "exists:", common.SHADOW_GIT_DIR.exists())
print("shadow_enabled  =", common._shadow_enabled())
print("work_tree       =", common._shadow_work_tree())
print("targets         =", common._shadow_state_targets())
try:
    common._shadow_commit("arch-step-debug2", "debug2")
    print("commit ok, head:", common._shadow_head_sha())
except Exception:
    traceback.print_exc()
