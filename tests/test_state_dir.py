"""状态目录可选：工作区 .arch、外部全局仓库、显式路径。

这些用例都通过真实子进程跑，确保「导入前预扫描 --state-dir」这条路径被覆盖。
"""
from __future__ import annotations

import json
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

REPO = Path(__file__).resolve().parent.parent
CLI = REPO / "scripts" / "arch_cli.py"


class StateDirTest(unittest.TestCase):
    def setUp(self) -> None:
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)
        self.workspace = self.root / "workspace"
        self.workspace.mkdir()
        self.store_home = self.root / "store"
        self.store_home.mkdir()

    def tearDown(self) -> None:
        self.tmp.cleanup()

    def _env(self) -> dict:
        env = dict(os.environ)
        env["ARCH_STORE_HOME"] = str(self.store_home)
        env.pop("ARCH_STATE_DIR", None)
        env["ARCH_SHADOW"] = "on"
        env["PYTHONIOENCODING"] = "utf-8"
        return env

    def _run(self, args, cwd=None):
        return subprocess.run(
            [sys.executable, str(CLI), *args],
            cwd=str(cwd or self.workspace),
            capture_output=True,
            text=True,
            encoding="utf-8",
            env=self._env(),
        )

    def test_external_state_dir_leaves_workspace_clean(self):
        state_dir = self.store_home / "proj"
        init = self._run(["--state-dir", str(state_dir), "init", "--seed", "外部存储", "--embed"])
        self.assertEqual(init.returncode, 0, init.stderr[-500:])
        self.assertTrue((state_dir / "graph.json").exists())
        self.assertFalse((self.workspace / ".arch").exists(), "外部模式不该在工作区建 .arch")

        index = json.loads((self.store_home / "index.json").read_text(encoding="utf-8"))
        key = str(self.workspace.resolve()).replace("\\", "/").lower()
        self.assertEqual(index["projects"][key], str(state_dir.resolve()))

    def test_later_commands_resolve_state_through_index(self):
        state_dir = self.store_home / "proj"
        self.assertEqual(
            self._run(["--state-dir", str(state_dir), "init", "--seed", "外部存储", "--embed"]).returncode,
            0,
        )
        embedded = str(state_dir / "scripts" / "arch_cli.py")
        status = subprocess.run(
            [sys.executable, embedded, "status"],
            cwd=str(self.workspace),
            capture_output=True,
            text=True,
            encoding="utf-8",
            env=self._env(),
        )
        self.assertEqual(status.returncode, 0, status.stderr[-500:])
        self.assertIn("项目状态", status.stdout)

    def test_external_mode_still_commits_snapshots(self):
        state_dir = self.store_home / "proj"
        self.assertEqual(
            self._run(["--state-dir", str(state_dir), "init", "--seed", "外部存储", "--embed"]).returncode,
            0,
        )
        embedded = str(state_dir / "scripts" / "arch_cli.py")
        collapse = subprocess.run(
            [
                sys.executable,
                embedded,
                "collapse",
                "--node",
                "core_transform",
                "--label",
                "算账",
                "--spec",
                "按月出报表",
            ],
            cwd=str(self.workspace),
            capture_output=True,
            text=True,
            encoding="utf-8",
            env=self._env(),
        )
        self.assertEqual(collapse.returncode, 0, collapse.stderr[-500:])
        shadow = state_dir / "shadow.git"
        tags = subprocess.run(
            ["git", f"--git-dir={shadow}", "tag"], capture_output=True, text=True, encoding="utf-8"
        )
        self.assertIn("arch-step-02", tags.stdout, f"外部模式仍应产出快照标签：{tags.stderr[-300:]}")
        log = subprocess.run(
            ["git", f"--git-dir={shadow}", "log", "--oneline", "-1"], capture_output=True, text=True, encoding="utf-8"
        )
        self.assertIn("core_transform", log.stdout)

    def test_env_var_wins_over_workspace_arch(self):
        state_dir = self.store_home / "explicit"
        self.assertEqual(
            self._run(["--state-dir", str(state_dir), "init", "--seed", "外部存储", "--embed"]).returncode,
            0,
        )
        env = self._env()
        env["ARCH_STATE_DIR"] = str(state_dir)
        status = subprocess.run(
            [sys.executable, str(CLI), "status"],
            cwd=str(self.workspace),
            capture_output=True,
            text=True,
            encoding="utf-8",
            env=env,
        )
        self.assertEqual(status.returncode, 0, status.stderr[-500:])
        self.assertIn("项目状态", status.stdout)


if __name__ == "__main__":
    unittest.main()
