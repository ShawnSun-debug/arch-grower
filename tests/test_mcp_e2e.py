"""真实 stdio 管道上的 MCP 会话：两个进程，不用 mock。

`test_arch_cli.py` 里的 `McpProtocolTest` 在进程内把 `sys.stdin`/`sys.stdout`
换成 StringIO，因此从未跨过真实客户端跨的那道边界：管道上的 UTF-8 编码、
行缓冲、`_configure_stdio` 里的 `dup2`，以及 `initialize` →
`notifications/initialized` → `tools/list` 的握手顺序。这几处此前完全没有覆盖。

这里每个用例都把 `scripts/arch_mcp.py` 作为子进程拉起来，用换行分隔的
JSON-RPC 跟它对话——和真实 MCP 客户端走的是同一条路。
"""

import json
import os
import queue
import shutil
import subprocess
import sys
import tempfile
import threading
import unittest
from pathlib import Path

SERVER = Path(__file__).resolve().parent.parent / "scripts" / "arch_mcp.py"

#: A hung server must fail the test, not the suite.
RECEIVE_TIMEOUT = 20.0


class McpClient:
    """A minimal stdio JSON-RPC client with a watchdog on every read."""

    def __init__(self, cwd: str) -> None:
        env = dict(os.environ)
        # The child inherits the environment; a user's ARCH_ROOT would move the
        # project out from under the temp dir these tests assert on.
        env.pop("ARCH_ROOT", None)
        env["ARCH_SHADOW"] = "off"
        env["ARCH_INVARIANTS"] = "strict"
        env["PYTHONIOENCODING"] = "utf-8"
        self.proc = subprocess.Popen(
            [sys.executable, str(SERVER)],
            cwd=cwd,
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
            encoding="utf-8",
            bufsize=1,
        )
        self._frames: "queue.Queue[str]" = queue.Queue()
        self._stderr = None
        self._reader = threading.Thread(target=self._pump, daemon=True)
        self._reader.start()
        self._next_id = 0

    def _pump(self) -> None:
        for line in self.proc.stdout:
            self._frames.put(line)
        self._frames.put("")  # EOF sentinel

    def send(self, method: str, params=None, *, notify: bool = False) -> int:
        message = {"jsonrpc": "2.0", "method": method}
        if params is not None:
            message["params"] = params
        if not notify:
            self._next_id += 1
            message["id"] = self._next_id
        self.proc.stdin.write(json.dumps(message, ensure_ascii=False) + "\n")
        self.proc.stdin.flush()
        return message.get("id", 0)

    def receive(self) -> dict:
        try:
            line = self._frames.get(timeout=RECEIVE_TIMEOUT)
        except queue.Empty:
            self.kill()
            raise AssertionError(
                f"服务端 {RECEIVE_TIMEOUT:.0f}s 内无应答（挂死），已终止；"
                f"stderr={self.stderr()!r}"
            ) from None
        if line == "":
            raise AssertionError(f"服务端在应答前退出；stderr={self.stderr()!r}")
        return json.loads(line)

    def request(self, method: str, params=None) -> dict:
        msg_id = self.send(method, params)
        frame = self.receive()
        assert frame.get("id") == msg_id, f"应答 id 不匹配: {frame}"
        return frame

    def call(self, name: str, arguments=None) -> dict:
        frame = self.request("tools/call", {"name": name, "arguments": arguments or {}})
        return frame["result"]

    def assert_no_further_frames(self, timeout: float = 0.5) -> None:
        """A notification must not produce a reply."""
        try:
            extra = self._frames.get(timeout=timeout)
        except queue.Empty:
            return
        raise AssertionError(f"通知不该有应答，却收到：{extra!r}")

    def stderr(self) -> str:
        if self._stderr is not None:
            return self._stderr
        if self.proc.poll() is None:
            return "<进程仍在运行>"
        return (self.proc.stderr.read() or "").strip()

    def _close_streams(self) -> None:
        if self._stderr is None and self.proc.poll() is not None:
            try:
                self._stderr = (self.proc.stderr.read() or "").strip()
            except (OSError, ValueError):
                self._stderr = ""
        for stream in (self.proc.stdin, self.proc.stdout, self.proc.stderr):
            try:
                stream.close()
            except (OSError, ValueError):
                pass

    def kill(self) -> None:
        if self.proc.poll() is None:
            self.proc.kill()
            self.proc.wait()
        self._close_streams()

    def close(self) -> int:
        if self.proc.poll() is None:
            try:
                self.proc.stdin.close()
            except OSError:
                pass
            try:
                code = self.proc.wait(timeout=RECEIVE_TIMEOUT)
            except subprocess.TimeoutExpired:
                self.proc.kill()
                self.proc.wait()
                self._close_streams()
                raise AssertionError("关闭 stdin 后服务端没有退出") from None
            self._close_streams()
            return code
        self._close_streams()
        return self.proc.returncode


class McpEndToEndTest(unittest.TestCase):
    def setUp(self) -> None:
        self.project = tempfile.mkdtemp(prefix="mcp-e2e-")
        self.client = McpClient(self.project)

    def tearDown(self) -> None:
        self.client.kill()
        shutil.rmtree(self.project, ignore_errors=True)

    def _handshake(self) -> dict:
        frame = self.client.request(
            "initialize",
            {
                "protocolVersion": "2024-11-05",
                "capabilities": {},
                "clientInfo": {"name": "arch-grower-tests", "version": "0"},
            },
        )
        self.client.send("notifications/initialized", notify=True)
        return frame["result"]

    def test_handshake_announces_protocol_and_identity(self) -> None:
        result = self._handshake()

        self.assertEqual(result["protocolVersion"], "2024-11-05")
        self.assertTrue(result["capabilities"]["tools"]["listChanged"])
        self.assertEqual(result["serverInfo"]["name"], "arch-grower-mcp")
        self.assertTrue(result["serverInfo"]["version"])
        # 客户端发的是通知，服务端不得应答（应答会让真实客户端一直等）。
        self.client.assert_no_further_frames()

    def test_tools_list_returns_callable_schemas(self) -> None:
        self._handshake()

        tools = self.client.request("tools/list")["result"]["tools"]

        names = {tool["name"] for tool in tools}
        self.assertTrue(
            {"arch_init", "arch_focus", "arch_status", "arch_doctor"} <= names,
            f"关键工具缺失，实际：{sorted(names)}",
        )
        for tool in tools:
            self.assertEqual(tool["inputSchema"]["type"], "object", tool["name"])
            self.assertIn("description", tool, tool["name"])

    def test_full_session_writes_into_the_projects_own_directory(self) -> None:
        self._handshake()

        seed = "拍照记账助手：拍下小票自动识别金额和商户，分类入账并按月出报表"
        init = self.client.call("arch_init", {"seed": seed})
        self.assertFalse(init["isError"], init["content"][0]["text"])
        self.assertTrue(init["content"][0]["text"].strip())

        focus = self.client.call("arch_focus", {})
        self.assertFalse(focus["isError"], focus["content"][0]["text"])
        self.assertTrue(focus["content"][0]["text"].strip())

        status = self.client.call("arch_status", {})
        self.assertFalse(status["isError"], status["content"][0]["text"])
        self.assertIn("项目状态", status["content"][0]["text"])

        doctor = self.client.call("arch_doctor", {"fix": False})
        self.assertFalse(doctor["isError"], doctor["content"][0]["text"])

        # 子进程的 cwd 必须决定落盘位置：证明 ARCH_ROOT 没被继承、cwd 没被改写。
        project = Path(self.project)
        self.assertTrue((project / ".arch" / "graph.json").exists())
        self.assertTrue((project / ".arch" / "records.json").exists())
        # 中文种子必须字节级落盘（G2 的进程边界回归）。
        seed_file = project / ".arch" / "SEED.md"
        self.assertTrue(seed_file.exists())
        self.assertIn("拍照记账助手", seed_file.read_text(encoding="utf-8"))

    def test_engine_error_crosses_the_wire_as_iserror_not_a_crash(self) -> None:
        self._handshake()
        self.client.call("arch_init", {"seed": "误差路径"})

        result = self.client.call("arch_collapse", {"node_id": "core_transform"})

        self.assertTrue(result["isError"], result)
        text = result["content"][0]["text"]
        self.assertIn("arch_collapse", text)
        self.assertIn("label", text)
        # 出错了服务端仍要活着：后续请求必须有正常应答。
        self.assertFalse(self.client.call("arch_status", {})["isError"])

    def test_mode_switch_emits_tools_list_changed(self) -> None:
        self._handshake()
        self.client.call("arch_init", {"seed": "模式切换"})

        self.client.call("arch_config", {"mode": "advanced"})

        notification = self.client.receive()
        self.assertEqual(notification.get("method"), "notifications/tools/list_changed")
        self.assertNotIn("id", notification)

        # 通知之后服务照常：advanced 模式多出 fold 系列工具。
        names = {tool["name"] for tool in self.client.request("tools/list")["result"]["tools"]}
        self.assertIn("arch_fold", names)

    def test_unknown_method_is_rejected_without_killing_the_server(self) -> None:
        self._handshake()
        self.client.call("arch_init", {"seed": "未知方法"})

        frame = self.client.request("resources/list", {})

        self.assertEqual(frame["error"]["code"], -32601)
        self.assertFalse(self.client.call("arch_status", {})["isError"], "报错后服务端必须仍可用")

    def test_client_disconnect_shuts_down_cleanly(self) -> None:
        self._handshake()
        self.client.call("arch_status", {})

        code = self.client.close()

        self.assertEqual(code, 0, f"退出码 {code}，stderr={self.client.stderr()!r}")
        self.assertEqual(self.client.stderr(), "", "正常断开不应留下 traceback")


if __name__ == "__main__":
    unittest.main()
