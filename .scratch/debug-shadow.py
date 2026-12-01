"""在外部状态模式下检查 shadow 提交路径是否真的执行。"""
import os
import sys
import traceback

store = sys.argv[1]
os.environ["ARCH_STATE_DIR"] = store
sys.path.insert(0, os.path.join(store, "scripts"))

from arch_engine import common  # noqa: E402

print("ARCH_DIR        =", common.ARCH_DIR)
print("is_external     =", common._arch_dir_is_external())
print("shadow_enabled  =", common._shadow_enabled())
print("work_tree       =", common._shadow_work_tree())
print("targets         =", common._shadow_state_targets())
try:
    common._shadow_commit("arch-step-debug", "debug snapshot")
    print("commit ok")
except Exception:
    traceback.print_exc()

head = common._shadow_head_sha()
print("head_sha        =", head)
print("tags_dir        =", list((common.SHADOW_GIT_DIR / "refs" / "tags").glob("*")))
