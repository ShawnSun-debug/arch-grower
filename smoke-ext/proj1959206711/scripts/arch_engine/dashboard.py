"""export-ui: the self-contained multi-topology HTML dashboard."""

import html
import json
import re
from datetime import datetime
from pathlib import Path
from typing import Any, Dict, List

from .common import (
    ARCH_DIR,
    DASHBOARD_TEMPLATE,
    GRAVEYARD_FILE,
    GROUND_TRUTH_FILE,
    SEED_FILE,
    _load_config,
    _load_graph,
)
from .graph import (
    _container_skeleton,
    _container_topology,
    _container_warnings,
    _find_walking_skeleton,
    _is_super_ready,
    _iter_all_nodes,
    _next_focus_hole,
    _node_state,
    _topological_order,
)
from .records import (
    _active_facts,
    _fact_line,
    _grave_line,
    _is_global,
    _read_records,
    _records_enabled,
)


def _md_bullets(path: Path) -> List[str]:
    if not path.exists():
        return []
    return [ln[2:].strip() for ln in path.read_text(encoding="utf-8").splitlines() if ln.startswith("- ")]


def _payload_data(payload: Dict[str, Any]) -> str:
    """JSON 内联进 <script>：转义 <, >, &，避免节点文字提前闭合标签。"""
    return (
        json.dumps(payload, ensure_ascii=False).replace("<", "\\u003c").replace(">", "\\u003e").replace("&", "\\u0026")
    )


def build_payload() -> Dict[str, Any]:
    """收集当前图、配置与记录，供静态导出与 `serve` 的 /api/data 共用。"""
    graph = _load_graph()
    cfg = _load_config()

    seed_raw = SEED_FILE.read_text(encoding="utf-8") if SEED_FILE.exists() else ""
    seed = (
        "\n".join(ln for ln in seed_raw.splitlines() if ln.strip() and not ln.lstrip().startswith("#")).strip()
        or "架构图"
    )

    subsystems: Dict[str, Any] = {}
    for n in _iter_all_nodes(graph["nodes"]):
        if n.get("status") == "super_node":
            subsystems[n["id"]] = {
                "topology": _container_topology(n),
                "topo_order": _topological_order(n),
                "skeleton": _container_skeleton(n),
                "next_focus": _next_focus_hole(n),
                "ready": _is_super_ready(n),
                "warnings": _container_warnings(n, cfg),
            }

    payload = {
        "seed": seed,
        "step": graph.get("step", 1),
        "generated_at": datetime.now().strftime("%Y-%m-%d %H:%M"),
        "topology": _container_topology(graph),
        "config": cfg,
        "graph": graph,
        "topo_order": _topological_order(graph),
        "skeleton": _find_walking_skeleton(graph),
        "next_focus": _next_focus_hole(graph),
        "warnings": _container_warnings(graph, cfg),
        "subsystems": subsystems,
        "limits": {
            "holes": cfg["max_active_holes"],
            "solids": cfg["max_unfolded_solid"],
            "max_depth": cfg["max_depth"],
            "max_chain_len": cfg["max_chain_len"],
            "max_hub_degree": cfg["max_hub_degree"],
            "max_cycle_len": cfg["max_cycle_len"],
        },
        "node_state": {n["id"]: _node_state(n) for n in _iter_all_nodes(graph["nodes"]) if n["status"] != "super_node"},
        "records": {"enabled": False},
    }
    if _records_enabled():
        rec = _read_records()
        active = _active_facts(rec)
        payload["ground_truth"] = [_fact_line(f, show_scope=False) for f in active if _is_global(f)]
        payload["graveyard"] = [_grave_line(g) for g in rec["graveyard"]]
        payload["records"] = {
            "enabled": True,
            "facts": [
                {"id": f["id"], "scope": f.get("scope") or ["global"], "line": _fact_line(f, show_scope=False)}
                for f in active
            ],
            "graveyard": [{"id": g["id"], "node": g["node"], "line": _grave_line(g)} for g in rec["graveyard"]],
            "open_items": [o for o in rec["open_items"] if o.get("status") != "resolved"],
            "legacy_open": sum(1 for lg in rec["legacy"] if lg.get("status") != "resolved"),
        }
    else:
        payload["ground_truth"] = _md_bullets(GROUND_TRUTH_FILE)
        payload["graveyard"] = _md_bullets(GRAVEYARD_FILE)
    return payload


def render_html(payload: Dict[str, Any], *, live: bool = False, rev: int = 0) -> str:
    """把 payload 注入模板；live 模式额外注入轮询所需的全局状态。"""
    template = DASHBOARD_TEMPLATE.read_text(encoding="utf-8")
    live_script = ""
    if live:
        live_script = f"<script>window.__ARCH_LIVE__ = true; window.__ARCH_REV__ = {int(rev)};</script>\n"
    tokens = {
        "__ARCH_TITLE__": html.escape(str(payload.get("seed") or "")[:40]),
        "__ARCH_DATA__": _payload_data(payload),
        "__ARCH_LIVE_INJECT__": live_script,
    }
    return re.sub(r"__ARCH_(?:TITLE|DATA|LIVE_INJECT)__", lambda m: tokens[m.group(0)], template)


def op_export_ui(out_path: str = "") -> str:
    """Render the multi-topology dashboard as one self-contained HTML file."""
    payload = build_payload()
    target = Path(out_path).resolve() if out_path else (ARCH_DIR / "dashboard.html")
    target.parent.mkdir(parents=True, exist_ok=True)
    target.write_text(render_html(payload), encoding="utf-8")
    return f"已成功导出多拓扑交互式架构看板 HTML 至：{target}"
