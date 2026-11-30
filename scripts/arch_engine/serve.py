"""本地活看板：浏览器常开，架构图一变就自动刷新。

只用标准库 `http.server`，与静态导出版共用同一份 payload 与模板。

写操作**刻意只开放**节点的实现状态与验证等级，外加一条收窄的结构编辑：
`POST /api/collapse` 可以把空洞折成实现节点。它必须带上页面加载时的 `rev`，
与当前版本不符就返回 409 而不落盘；写盘仍走 `op_collapse`，不变式校验、作用域
检查与回执核验照旧生效。连边、加节点、unfold 等其余结构编辑仍需走 CLI 与 MCP，
看板是观察窗口 + 一个受限入口，不是第二套写入面。
"""
from __future__ import annotations

import json
import webbrowser
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from typing import Any, Dict
from urllib.parse import urlparse

from .common import SPEC_MAX_CHARS, ArchEngineError, _load_graph
from .dashboard import build_payload, render_html
from .graph_ops import op_collapse, op_set_node_state

# 看板能直接改图，所以只允许绑定在本机回环地址上。
_LOCAL_HOSTS = {"127.0.0.1", "localhost", "::1"}


def _current_rev() -> int:
    """图版本号；读不到时降级为 0（看板仍能显示，只是不触发自动刷新）。"""
    try:
        return int(_load_graph().get("rev", 0))
    except (ArchEngineError, TypeError, ValueError):
        return 0


def make_handler(host: str, port: int) -> type:
    class Handler(BaseHTTPRequestHandler):
        server_version = "arch-grower-dashboard"

        def log_message(self, fmt: str, *args: Any) -> None:
            """静默访问日志：轮询会刷屏，真正的错误走 JSON 响应体。"""
            return

        def _send(self, status: int, payload: bytes, ctype: str) -> None:
            self.send_response(status)
            self.send_header("Content-Type", ctype)
            self.send_header("Content-Length", str(len(payload)))
            self.send_header("Cache-Control", "no-store")
            self.end_headers()
            self.wfile.write(payload)

        def _json(self, status: int, obj: Dict[str, Any]) -> None:
            body = json.dumps(obj, ensure_ascii=False).encode("utf-8")
            self._send(status, body, "application/json; charset=utf-8")

        def do_GET(self) -> None:  # noqa: N802 - http.server 约定
            path = urlparse(self.path).path
            if path in ("/", "/index.html"):
                try:
                    page = render_html(build_payload(), live=True, rev=_current_rev())
                except ArchEngineError as exc:
                    self._send(500, str(exc).encode("utf-8"), "text/plain; charset=utf-8")
                    return
                self._send(200, page.encode("utf-8"), "text/html; charset=utf-8")
                return
            if path == "/api/data":
                try:
                    self._json(200, {"rev": _current_rev(), "payload": build_payload()})
                except ArchEngineError as exc:
                    self._json(500, {"error": str(exc)})
                return
            self._json(404, {"error": "not found"})

        def _read_json(self) -> Dict[str, Any] | None:
            """读 JSON 请求体；不合法时已回 400 并返回 None。"""
            try:
                length = int(self.headers.get("Content-Length") or 0)
            except (TypeError, ValueError):
                length = 0
            try:
                body = json.loads(self.rfile.read(length) or b"{}")
            except (ValueError, TypeError):
                self._json(400, {"error": "请求体不是合法 JSON"})
                return None
            if not isinstance(body, dict):
                self._json(400, {"error": "请求体必须是 JSON 对象"})
                return None
            return body

        def _collapse(self, body: Dict[str, Any]) -> None:
            """看板里把空洞折成实现节点。

            与 CLI 的差别：页面可能开了多个标签，用户看到的是旧视图。因此要求
            带上页面加载时的 rev，与当前 rev 不符就拒绝，而不是静默覆盖别人的
            修改——写盘本身仍走 op_collapse，不变式与回执校验照旧生效。
            """
            node_id = str(body.get("node") or "").strip()
            label = str(body.get("label") or "").strip()
            spec = str(body.get("spec") or "").strip()
            if not node_id:
                self._json(400, {"error": "缺少 node"})
                return
            if not label:
                self._json(400, {"error": "缺少 label"})
                return
            if not spec:
                self._json(400, {"error": "缺少 spec"})
                return
            if len(spec) > SPEC_MAX_CHARS:
                self._json(
                    400,
                    {"error": f"spec 最多 {SPEC_MAX_CHARS} 字（当前 {len(spec)} 字）：这里只放一句话职责"},
                )
                return
            try:
                expected = int(body.get("rev"))
            except (TypeError, ValueError):
                self._json(400, {"error": "缺少 rev：请带上页面加载时的版本号，避免覆盖他人的修改"})
                return
            current = _current_rev()
            if expected != current:
                self._json(
                    409,
                    {"error": f"视图已过期（页面 rev={expected}，当前 rev={current}），请刷新后再折叠"},
                )
                return
            try:
                message = op_collapse(node_id, label=label, spec=spec)
            except ArchEngineError as exc:
                self._json(409, {"error": str(exc)})
                return
            self._json(200, {"rev": _current_rev(), "message": message})

        def do_POST(self) -> None:  # noqa: N802 - http.server 约定
            path = urlparse(self.path).path
            if path not in ("/api/node-state", "/api/collapse"):
                self._json(404, {"error": "not found"})
                return
            body = self._read_json()
            if body is None:
                return
            if path == "/api/collapse":
                self._collapse(body)
                return
            node_id = str(body.get("node") or "").strip()
            impl = str(body.get("impl") or "").strip()
            verify = str(body.get("verify") or "").strip()
            if not node_id:
                self._json(400, {"error": "缺少 node"})
                return
            if not impl and not verify:
                self._json(400, {"error": "impl 与 verify 至少要给一个"})
                return
            try:
                message = op_set_node_state(node_id, impl=impl, verify=verify)
            except ArchEngineError as exc:
                # 409：图被其他进程改过或参数非法，让前端把原因显示出来。
                self._json(409, {"error": str(exc)})
                return
            self._json(200, {"rev": _current_rev(), "message": message})

    return Handler


def serve(host: str = "127.0.0.1", port: int = 8765, open_browser: bool = True) -> None:
    """阻塞运行本地看板服务，Ctrl+C 停止。"""
    if host not in _LOCAL_HOSTS:
        raise ArchEngineError(
            f"看板服务只允许绑定本机地址（收到 {host}）：它能直接改图，不应暴露到网络。"
        )
    httpd = ThreadingHTTPServer((host, port), make_handler(host, port))
    url = f"http://{host}:{port}/"
    print(f"活看板已启动：{url}（Ctrl+C 退出）")
    if open_browser:
        try:
            webbrowser.open(url)
        except Exception:
            pass
    try:
        httpd.serve_forever()
    except KeyboardInterrupt:
        print("\n已停止。")
    finally:
        httpd.server_close()
