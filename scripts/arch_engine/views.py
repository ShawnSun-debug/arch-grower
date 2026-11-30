"""Read-only views: the focus slice, export-task cards, facts and status."""

import json
import os
import shutil
from collections import Counter
from copy import deepcopy
from typing import Any, Dict, List, Optional

from .common import (
    ARCH_DIR,
    DEFAULT_EXPORT_TASK_CHAR_LIMIT,
    DEFAULT_FOCUS_CHAR_LIMIT,
    ENGINE_VERSION,
    FOCUS_FOG_LIMIT,
    FOCUS_NEIGHBOR_LIMIT,
    GRAVEYARD_FILE,
    GROUND_TRUTH_FILE,
    SEED_FILE,
    ArchEngineError,
    _load_config,
    _load_config_if_any,
    _load_graph,
    _save_graph,
    _shadow_enabled,
)
from .graph import (
    IMPL_LEVELS,
    IMPL_TEXT,
    SOLID_STATUSES,
    VERIFY_LEVELS,
    VERIFY_TEXT,
    _check_node_drift,
    _container_edges,
    _container_nodes,
    _container_topology,
    _container_warnings,
    _edge_kind,
    _find_any_node,
    _find_walking_skeleton,
    _get_node,
    _is_super_ready,
    _iter_all_nodes,
    _max_subtree_depth,
    _next_focus_hole,
    _node_state,
    _node_view,
    _parent_container_of,
    _public_edge,
    _resolve_container,
    _skeleton_banner,
    _state_text,
)
from .records import (
    NOT_MIGRATED_HINT,
    _active_facts,
    _budget_warning,
    _context_keys,
    _fact_line,
    _fit_global_facts,
    _global_fact_budget,
    _grave_line,
    _is_global,
    _load_records,
    _matches,
    _open_line,
    _pending_md_edits,
    _read_records,
    _records_enabled,
    _save_records,
    _scope_text,
    _superseded_ids,
    legacy_hint,
)
from .refs import _resolve_ref

# `arch doctor` maps each invariant to the command that actually repairs it.
_FIX_HINTS = {
    "I1": "节点 ID 必须全局唯一：用 arch patch 重命名重复的那个",
    "I2": "边的两端必须同属一个容器：跨层连线用 connect 重建，或先 fold/unfold 调整层级",
    "I3": "不允许自环：用 arch disconnect 去掉 from == to 的边",
    "I4": "同一对节点之间只允许一条边：disconnect 去掉重复的，或用 set-edge-contract 改契约",
    "I5": "枚举值非法：status / role / kind / topology 只接受常量表内的值，用对应命令重设",
    "I6": "super_node 形态非法：折叠与展开必须走 fold / unfold，不要手工增删 children",
    "I7": "entry_children / exit_children 必须指向本 super_node 的直接子节点且非空：重新 fold",
    "I8": "parent_ports 里有失效 ID：在该子系统内重做一次 fold/unfold 会重建端口；旧图可忽略",
    "I9": "边的 members 溯源对不上（通常来自一次折叠）：unfold 后重新 fold",
    "I11": "嵌套深度超过 preset 上限：用 arch config 放宽 max_depth，或减少一层折叠",
}


def _looks_like_test(path_text: str) -> bool:
    """判断一个路径是不是测试文件（多语言命名习惯，宁可漏判不误判）。"""
    name = os.path.basename(path_text)
    if name.startswith("test_") or name.endswith(("_test.py", "_test.go", "Test.java", "Tests.cs", "Test.cs")):
        return True
    if any(marker in name for marker in ("_test.", ".test.", ".spec.", "_spec.")):
        return True
    parts = path_text.replace("\\", "/").split("/")
    return any(part in ("tests", "test", "__tests__", "spec") for part in parts[:-1])


def _repair_graph(graph: Dict[str, Any]) -> List[str]:
    """就地修复无争议的图损坏：自环边、完全重复的边。返回做了什么。"""
    actions: List[str] = []

    def walk(container: Dict[str, Any]) -> None:
        edges = _container_edges(container)
        key = "inner_edges" if "inner_edges" in container else "edges"
        seen: Dict[Any, Dict[str, Any]] = {}
        keep: List[Dict[str, Any]] = []
        for edge in edges:
            a, b = edge.get("from"), edge.get("to")
            if a and a == b:
                actions.append(f"删除自环边 {a} → {b}")
                continue
            first = seen.get((a, b))
            if first is not None:
                if (first.get("kind"), first.get("contract")) == (edge.get("kind"), edge.get("contract")):
                    actions.append(f"删除重复边 {a} → {b}")
                    continue
                actions.append(f"重复边 {a} → {b} 契约不同，需人工")
                keep.append(edge)
                continue
            seen[(a, b)] = edge
            keep.append(edge)
        if len(keep) != len(edges):
            container[key] = keep
        children = container["children"] if "children" in container else container.get("nodes") or []
        for node in children:
            if node.get("children") is not None:
                walk(node)

    walk(graph)
    return actions


def _repair_records(rec: Dict[str, Any], known: Any) -> List[str]:
    """就地清理指向已删除节点的记录作用域；全部失效的不动，留给人工。"""
    actions: List[str] = []
    for bucket in ("facts", "open_items"):
        for item in rec.get(bucket) or []:
            scopes = item.get("scope") or []
            stale = [s for s in scopes if s and s != "global" and s not in known]
            if not stale:
                continue
            kept = [s for s in scopes if s not in stale]
            if not kept:
                actions.append(f"{item.get('id')} 作用域全部失效（{'、'.join(stale)}），需人工 rescope")
                continue
            item["scope"] = kept
            actions.append(f"{item.get('id')} 移除失效作用域 {'、'.join(stale)}")
    return actions


def _invocation_hint() -> str:
    """PATH 上的 `arch` 若是别人的程序，提示真实调用方式。

    本工具装出来的入口是 `arch-grower` / `arch-grower-mcp`；裸 `arch` 在
    Linux 上属于 coreutils，Windows 上随 Git for Windows 一起进 PATH。两者
    都只打印机器架构并以 0 退出，因此照着文档简写敲的人（或 agent）会看到
    一条「成功」的命令，而项目状态毫无变化。
    """
    found = shutil.which("arch")
    if not found:
        return ""
    stem = os.path.splitext(os.path.basename(found))[0].lower()
    if stem.startswith("arch-grower"):
        return ""
    return (
        f"- 命令入口：PATH 上的 `arch` 是别的程序（{found}），不是本工具；"
        "照着简写敲会打印机器架构并以 0 退出、看起来像成功。"
        "请用 `arch-grower` 或 `python .arch/scripts/arch_cli.py`。"
    )


def op_doctor(fix: bool = False, dry_run: bool = True) -> str:
    """Read-only health report: graph invariants, record scopes, runtime."""
    from .invariants import invariants_mode, validate_graph  # lazy: keeps the import graph flat

    graph = _load_graph()
    try:
        cfg = _load_config_if_any()
        cfg_error = ""
    except ArchEngineError as exc:  # doctor 的职责就是报告损坏，而不是跟着倒下
        cfg, cfg_error = None, str(exc)
    violations = validate_graph(graph, cfg)
    errors = [v for v in violations if v.severity == "error"]
    softs = [v for v in violations if v.severity != "error"]
    mode = invariants_mode()

    out: List[str] = ["# arch doctor", "", f"## 图结构 (ARCH_INVARIANTS={mode})"]
    if not violations:
        out.append("OK：没有发现违规。")
    else:
        out.append(f"{len(errors)} 个硬错误 / {len(softs)} 个软告警")
        for v in errors + softs:
            out.append(f"- {v} [{v.severity}]")
            hint = _FIX_HINTS.get(v.code)
            if hint:
                out.append(f"  → {hint}")
        if mode != "strict":
            out.append("")
            out.append(
                "注意：warn 模式下这些违规仍会被写盘并打快照。修完后可用 ARCH_INVARIANTS=strict 让引擎直接拦截。"
            )

    known = set()
    for node in _iter_all_nodes(graph.get("nodes") or []):
        if node.get("id"):
            known.add(node["id"])
        if node.get("stage"):
            known.add(node["stage"])

    orphans: List[str] = []
    rec = _load_records(False) if _records_enabled() else None
    if rec:
        for bucket in ("facts", "open_items"):
            for item in rec.get(bucket) or []:
                for scope in item.get("scope") or []:
                    if scope and scope != "global" and scope not in known:
                        orphans.append(f"{item.get('id')} → {scope}")

    out.append("")
    evidence: List[str] = []
    for node in _iter_all_nodes(graph.get("nodes") or []):
        if node.get("status") == "super_node":
            continue
        state = _node_state(node)
        nid = node.get("id") or "?"
        files = state.get("files") or []
        if state.get("impl") == "built" and not files:
            evidence.append(
                f"[D1 提示] {nid} 标为 built 但没绑定实现文件 → set-node-state --node {nid} --file-path <路径>"
            )
        for path_text in files:
            if not os.path.exists(path_text):
                evidence.append(f"[D2 漂移] {nid} 绑定的实现文件不存在：{path_text}")
        for ref in state.get("refs") or []:
            doc, _, anchor = ref.partition("#")
            if not doc or not os.path.exists(doc):
                evidence.append(f"[D3 漂移] {nid} 的参考文档不存在：{doc or ref}")
                continue
            if not anchor:
                continue
            try:
                with open(doc, encoding="utf-8") as handle:
                    body = handle.read()
            except OSError:
                continue
            if anchor not in body:
                evidence.append(f"[D3 漂移] {nid} 的参考锚点不存在：{ref}")
        verify_level = (state.get("verify") or {}).get("level") or "none"
        # 实现与测试分目录是最常见的布局，回执里的 tests 会以 "test:path::name" 记进 refs；
        # 只有既没有 test: 引用、绑定文件里也看不出测试时，才提示证据不足。
        has_test_ref = any(str(item).startswith("test:") for item in (state.get("refs") or []))
        if (
            verify_level in ("unit", "api")
            and files
            and not has_test_ref
            and not any(_looks_like_test(f) for f in files)
        ):
            evidence.append(
                f"[D4 提示] {nid} 标为 verify={verify_level}，但没有测试证据"
                f"（既无 test: 引用，绑定文件里也没有测试文件）→ "
                f"apply-receipt 时带上 tests，或 set-node-state --node {nid} --add-ref test:<测试文件>::<测试名>"
            )
    out.append("")
    out.append("## 实现证据")
    if evidence:
        out.extend(f"- {item}" for item in evidence)
    else:
        out.append("OK：已绑定的实现文件与文档引用都真实存在。")
    out.append("## 记录作用域")
    if orphans:
        out.append(f"{len(orphans)} 条作用域指向已不存在的节点/阶段：")
        out.extend(f"- {o}" for o in orphans)
        out.append("  → 用 arch rescope --id <记录ID> --scope <新作用域> 修正")
    else:
        out.append("OK：没有失效作用域。")

    out.append("")
    out.append("## 运行环境")
    out.append(f"- git：{'可用' if shutil.which('git') else '缺失（快照与 fork 不可用）'}")
    out.append(f"- 影子快照：{'开启' if _shadow_enabled() else '关闭（ARCH_SHADOW=off）'}")
    invocation = _invocation_hint()
    if invocation:
        out.append(invocation)
    if cfg_error:
        out.append(f"- 配置：损坏 —— {cfg_error.splitlines()[0]}")
        out.append(
            "  → 删除 .arch/config.json 会回落到默认配置（standard preset），再用 arch config --preset <名字> 重设。"
        )
    version_file = ARCH_DIR / "scripts" / "VERSION"
    if version_file.exists():
        embedded = version_file.read_text(encoding="utf-8").strip()
        if embedded == ENGINE_VERSION:
            out.append(f"- 内嵌引擎：{embedded}（与本机一致）")
        else:
            out.append(f"- 内嵌引擎：{embedded}，本机 {ENGINE_VERSION} → 重跑 arch bootstrap")
    planned_graph = _repair_graph(deepcopy(graph))
    planned_rec = _repair_records(deepcopy(rec), known) if rec else []
    touchable = [a for a in planned_graph + planned_rec if "需人工" not in a]
    manual = [a for a in planned_graph + planned_rec if "需人工" in a]
    if touchable or manual:
        out.append("")
        out.append("## 可自动修复")
        out.extend(f"- {a}" for a in touchable)
        out.extend(f"- {a}" for a in manual)
        if not fix:
            out.append("  → 加 --fix 看 dry-run 结果，加 --fix --yes 落盘。")
    if fix and touchable:
        if dry_run:
            out.append(f"  （dry-run：以上 {len(touchable)} 项未落盘，加 --yes 执行。）")
        else:
            _repair_graph(graph)
            _save_graph(graph)
            if rec:
                _repair_records(rec, known)
                _save_records(rec)
            out.append(f"  ✅ 已修复 {len(touchable)} 项（写盘前已打快照）。")
    return "\n".join(out)


def _boundary_edges(graph: Dict[str, Any], scope: str) -> Dict[str, List[Dict[str, Any]]]:
    """External incoming/outgoing edges attached to a super_node from its parent container."""
    if not scope:
        return {"in": [], "out": []}
    parent = _parent_container_of(graph, scope)
    if parent is None:
        return {"in": [], "out": []}
    p_edges = _container_edges(parent)
    b_in = [
        _public_edge(e)
        for e in p_edges
        if e["to"] == scope or (_edge_kind(e) == "bidirectional" and e["from"] == scope)
    ]
    b_out = [
        _public_edge(e)
        for e in p_edges
        if e["from"] == scope or (_edge_kind(e) == "bidirectional" and e["to"] == scope)
    ]
    return {"in": b_in, "out": b_out}


def _compact_node(node: Dict[str, Any]) -> Dict[str, Any]:
    """Drop empty fields from a node view used in a 1-Hop slice.

    A fresh project renders `file_path: ""`, `last_tag: ""`, `refs: []` and
    `verify: {"level": "none", "date": ""}` for every listed node — measured at
    a quarter of the slice's lines while carrying no information. Only the slice
    is compacted: `export-task` keeps the full shape because workers parse it.
    """
    out = {k: v for k, v in node.items() if v not in ("", [], {}, None)}
    verify = out.get("verify")
    if isinstance(verify, dict) and not verify.get("date") and verify.get("level") in (None, "", "none"):
        out.pop("verify", None)
    return out


def _next_round_hint(container: Dict[str, Any], target_id: str, rec: Dict[str, Any]) -> List[str]:
    """下一轮建议：只摆事实（距离、spec 空缺、未决词、卡开发待办），不替模型做判断。"""
    nodes = _container_nodes(container)
    edges = _container_edges(container)
    holes = [n for n in nodes if n.get("status") == "hole"]
    if not holes:
        return [
            "",
            "=== 下一轮建议 ===",
            "当前作用域无待定节点：可 export-task 落地已定节点，或 add-node --status fog 发散新方向。",
        ]
    adj: Dict[str, set] = {n["id"]: set() for n in nodes}
    for edge in edges:
        a, b = edge.get("from"), edge.get("to")
        if a in adj and b in adj:
            adj[a].add(b)
            adj[b].add(a)
    dist: Dict[str, int] = {target_id: 0}
    queue = [target_id] if target_id in adj else []
    while queue:
        cur = queue.pop(0)
        for nxt in adj.get(cur, ()):
            if nxt not in dist:
                dist[nxt] = dist[cur] + 1
                queue.append(nxt)

    marks_of_interest = ("待定", "待确认", "待定义", "暂不", "或者", "TBD", "?", "？")
    records = rec or {}
    open_items = [o for o in records.get("open_items") or [] if o.get("status") != "resolved"]
    ranked = sorted(holes, key=lambda n: (dist.get(n["id"], 999), n["id"]))
    recommended = _next_focus_hole(container)
    if recommended:
        ranked.sort(key=lambda n: 0 if n["id"] == recommended else 1)
    lines = ["", "=== 下一轮建议 ===", "按 references/grilling.md 先对齐边界、再给 A/B；候选按距当前焦点的步数排序："]

    def _scopes_of(item: Dict[str, Any]) -> List[str]:
        raw = item.get("scope")
        if isinstance(raw, str):
            return [raw]
        return list(raw) if isinstance(raw, list) else []

    for idx, node in enumerate(ranked[:3], 1):
        spec = (node.get("spec") or "").strip()
        bits: List[str] = []
        if node["id"] not in dist:
            bits.append("与焦点不连通")
        if not spec:
            bits.append("spec 为空")
        else:
            hits = [m for m in marks_of_interest if m in spec]
            if hits:
                bits.append("未决词：" + "、".join(hits))
        blocking = [o for o in open_items if node["id"] in _scopes_of(o) and o.get("blocking")]
        if blocking:
            bits.append(f"{len(blocking)} 条卡开发的待办未结")
        suffix = f"（{'；'.join(bits)}）" if bits else ""
        lines.append(f"  {idx}. {node['id']}「{node.get('label', '')}」{suffix}")
    top = ranked[0]
    lines.append(
        f"建议先讨论 '{top['id']}'：问清后 collapse 固化；需要用户决定但暂时定不下来的，"
        f"open add --kind decision --blocking 挂起。"
    )
    return lines


def _apply_focus_budget(out: List[str], full: bool, budget: int) -> str:
    """Cut the slice at a line boundary once it passes the character budget.

    Structural trimming (neighbours, fog backlog, global facts) runs first; this
    is the backstop for a genuinely huge graph, so it says what it hid.
    """
    text = "\n".join(out)
    if full:
        return text
    cap = budget or DEFAULT_FOCUS_CHAR_LIMIT
    if len(text) <= cap:
        return text
    kept: List[str] = []
    used = 0
    for line in out:
        if used + len(line) + 1 > cap:
            break
        kept.append(line)
        used += len(line) + 1
    kept.append(
        f"…（已按 {cap} 字符预算截断，剩余 {len(text) - used} 字符未显示："
        "arch focus --full 看全部，--budget N 调整，或先用 --node / --in 收窄范围；"
        "整图请用 arch export-ui）"
    )
    return "\n".join(kept)


def _violation_note() -> str:
    """One line when the graph has violations, so warn mode is visible off the CLI.

    In `warn` mode violations only reached stderr, which an MCP client never
    shows: the agent saw a clean success on a graph that was written with
    violations. Reading the views is the moment to say so.
    """
    from .invariants import invariants_mode, validate_graph  # lazy: keeps the import graph flat

    mode = invariants_mode()
    if mode == "off":
        return ""
    violations = validate_graph(_load_graph(), _load_config_if_any())
    if not violations:
        return ""
    errors = sum(1 for v in violations if v.severity == "error")
    tail = "strict 模式下这些写入会被拒绝" if mode != "strict" else "当前 strict：这些写入会被拒绝"
    return (
        f"⚠ 图结构有 {len(violations)} 条违例（{errors} 硬错误 / {len(violations) - errors} 软告警，"
        f"ARCH_INVARIANTS={mode}）。arch doctor 查看详情与修复命令；{tail}。"
    )


def op_focus(node_id: Optional[str] = None, scope: str = "", full: bool = False, budget: int = 0) -> str:
    """Current focus slice, prefixed with a violation summary when the graph has one."""
    note = _violation_note()
    text = _focus_text(node_id, scope=scope, full=full, budget=budget)
    return f"{note}\n\n{text}" if note else text


def _focus_text(node_id: Optional[str] = None, scope: str = "", full: bool = False, budget: int = 0) -> str:
    graph = _load_graph()
    cfg = _load_config()
    container, c_nodes, c_edges, depth, path = _resolve_container(graph, scope)
    nodes = {n["id"]: n for n in c_nodes}

    holes = [n for n in c_nodes if n["status"] == "hole"]
    settled = [n for n in c_nodes if n["status"] in SOLID_STATUSES]

    target = None
    if node_id:
        target = _get_node(container, node_id)
    elif holes:
        target = nodes[_next_focus_hole(container)]
    elif settled:
        target = settled[-1]

    seed_txt = SEED_FILE.read_text(encoding="utf-8").strip() if SEED_FILE.exists() else ""
    rec = _read_records() if _records_enabled() else None

    if rec is None:
        gt_txt = GROUND_TRUTH_FILE.read_text(encoding="utf-8").strip() if GROUND_TRUTH_FILE.exists() else ""
        gy_txt = GRAVEYARD_FILE.read_text(encoding="utf-8").strip() if GRAVEYARD_FILE.exists() else ""
        out: List[str] = [
            "=== 北极星锚点与硬约束 ===",
            seed_txt,
            gt_txt,
            gy_txt,
            "========================",
            NOT_MIGRATED_HINT,
        ]
    else:
        kept_globals, hidden_globals = _fit_global_facts(rec)
        out = ["=== 北极星锚点与硬约束 ===", seed_txt, "--- 全局事实 (global) ---"]
        out += [_fact_line(f, show_scope=False) for f in kept_globals] or ["（无）"]
        if hidden_globals:
            out.append(
                f"…（另有 {hidden_globals} 条 global 事实超出预算未显示：arch facts --all 查看；"
                "只与部分节点相关的用 arch rescope --id GT-xx --scope <节点或阶段> 收窄作用域）"
            )
        out.append("========================")
        warning = _budget_warning(rec)
        if warning:
            out.append(warning)
        if _pending_md_edits(rec):
            out.append(
                "[RECORDS_MD_EDITED] 生成的 md 里有 records.json 之外的内容，"
                "运行 arch migrate-records 导入，否则下次写入记录时会被拒绝。"
            )

    topo = _container_topology(container)
    if scope or topo != "pipeline":
        crumb = " › ".join(["root", *path])
        out.append(
            f"=== 当前作用域: {crumb} [topology: {topo} · depth {depth}/{cfg['max_depth']} · "
            f"preset: {cfg['preset']}] ==="
        )

    out.extend(_container_warnings(container, cfg))

    skeleton = _find_walking_skeleton(graph, scope=scope)
    if skeleton:
        out.append(_skeleton_banner(container, skeleton))

    if not target:
        out.append("当前图为空。")
        return "\n".join(out)

    tid = target["id"]
    in_edges = [e for e in c_edges if e["to"] == tid or (_edge_kind(e) == "bidirectional" and e["from"] == tid)]
    out_edges = [e for e in c_edges if e["from"] == tid or (_edge_kind(e) == "bidirectional" and e["to"] == tid)]
    neighbor_ids = (
        {e["from"] for e in in_edges}
        | {e["to"] for e in in_edges}
        | {e["from"] for e in out_edges}
        | {e["to"] for e in out_edges}
    ) - {tid}
    shown_neighbors = sorted(neighbor_ids)
    hidden_neighbors = 0
    if not full and len(shown_neighbors) > FOCUS_NEIGHBOR_LIMIT:
        hidden_neighbors = len(shown_neighbors) - FOCUS_NEIGHBOR_LIMIT
        shown_neighbors = shown_neighbors[:FOCUS_NEIGHBOR_LIMIT]
    fog_nodes = [n for n in c_nodes if n["status"] == "fog"]
    shown_fog = fog_nodes if full else fog_nodes[:FOCUS_FOG_LIMIT]
    hidden_fog = len(fog_nodes) - len(shown_fog)
    shown_in = in_edges if full else in_edges[:FOCUS_NEIGHBOR_LIMIT]
    shown_out = out_edges if full else out_edges[:FOCUS_NEIGHBOR_LIMIT]
    hidden_edges = (len(in_edges) - len(shown_in)) + (len(out_edges) - len(shown_out))

    slice_payload: Dict[str, Any] = {
        "current_step": graph["step"],
        "focus_node": _compact_node(_node_view(target)),
        "upstream_edges": [_public_edge(e) for e in shown_in],
        "downstream_edges": [_public_edge(e) for e in shown_out],
        "neighbors": [_compact_node(_node_view(nodes[nid])) for nid in shown_neighbors if nid in nodes],
        "fog_backlog": [{"id": f["id"], "label": f["label"]} for f in shown_fog],
    }
    if scope:
        boundary = _boundary_edges(graph, scope)
        slice_payload["scope"] = scope
        slice_payload["scope_path"] = path
        slice_payload["boundary_in"] = boundary["in"]
        slice_payload["boundary_out"] = boundary["out"]

    out.append("=== 当前焦点 1-Hop 切片 ===")
    out.append(json.dumps(slice_payload, indent=2, ensure_ascii=False))
    if hidden_neighbors or hidden_fog or hidden_edges:
        bits = []
        if hidden_neighbors:
            bits.append(f"{hidden_neighbors} 个相邻节点")
        if hidden_edges:
            bits.append(f"{hidden_edges} 条连线")
        if hidden_fog:
            bits.append(f"{hidden_fog} 个储备节点")
        out.append("…（另有 " + "、".join(bits) + "未列入切片：arch focus --full 展开，或 arch export-ui 看全图）")
    if rec is not None:
        keys = _context_keys(graph, tid, neighbor_ids)
        if scope:
            keys.add(scope)
        key_list = sorted(keys)
        shown_keys = key_list if full or len(key_list) <= 8 else key_list[:8]
        more = "" if len(shown_keys) == len(key_list) else f" 等 {len(key_list)} 个作用域"
        out.append(f"=== 相关记录（作用域：{', '.join(shown_keys)}{more}）===")
        out += _related_records(rec, keys)
    out.extend(_next_round_hint(container, tid, rec))
    return _apply_focus_budget(out, full, budget)


def _related_records(rec: Dict[str, Any], keys: set, global_open: str = "blocking") -> List[str]:
    """Facts, graveyard entries and open items scoped to `keys`, plus a hidden-count line.

    Global facts are shown separately by the callers. Global open items are
    included when `global_open` is "blocking" (only those that block work).
    """
    active = _active_facts(rec)
    facts = [f for f in active if not _is_global(f) and _matches(f, keys)]
    graves = [g for g in rec["graveyard"] if g["node"] in keys]
    open_all = [o for o in rec["open_items"] if o.get("status") != "resolved"]
    opens = [
        o for o in open_all if _matches(o, keys) or (global_open == "blocking" and _is_global(o) and o.get("blocking"))
    ]

    out: List[str] = []
    if facts:
        out.append("事实：")
        out += [_fact_line(f) for f in facts]
    if graves:
        out.append("墓志（已废弃方案）：")
        out += [_grave_line(g) for g in graves]
    if opens:
        out.append("待办项：")
        out += [_open_line(o) for o in sorted(opens, key=lambda o: not o.get("blocking"))]
    if not out:
        out.append("（没有与当前节点相关的事实、墓志或待办项）")

    hidden = [
        (sum(1 for f in active if not _is_global(f)) - len(facts), "条节点/阶段事实", "arch facts --all"),
        (len(rec["graveyard"]) - len(graves), "条墓志", "arch facts --all"),
        (len(open_all) - len(opens), "条待办项", "arch open list"),
        (len(_superseded_ids(rec)), "条已被取代的事实", "arch facts --with-superseded"),
    ]
    hidden = [h for h in hidden if h[0] > 0]
    if hidden:
        out.append(
            "另有 "
            + "、".join(f"{n} {what}" for n, what, _ in hidden)
            + " 未展开（"
            + " / ".join(dict.fromkeys(cmd for _, _, cmd in hidden))
            + " 查看）。"
        )
    legacy_open = sum(1 for lg in rec["legacy"] if lg.get("status") != "resolved")
    if legacy_open:
        out.append(legacy_hint(legacy_open))
    return out


def op_export_task(node_id: str, scope: str = "", full: bool = False, force: bool = False) -> str:
    graph = _load_graph()
    container, c_nodes, c_edges, _, _ = _resolve_container(graph, scope)
    nodes = {n["id"]: n for n in c_nodes}
    _get_node(container, node_id, allow_super=False)

    node = nodes[node_id]
    if node["status"] == "hole":
        raise ArchEngineError(f"节点 '{node_id}' 仍处于 '?' 待定状态，请先通过 collapse 确定节点规范后再导出编码任务。")

    _check_node_drift(node)

    # A requirement nobody settled yet must not turn into a delegated task.
    # Only node/stage-scoped items block here: a global blocker (hardware not
    # available yet, say) would otherwise freeze every task in the project.
    rec = _read_records() if _records_enabled() else None
    blocking: List[Dict[str, Any]] = []
    if rec is not None:
        keys = _context_keys(graph, node_id)
        if scope:
            keys.add(scope)
        blocking = [
            o
            for o in rec["open_items"]
            if o.get("status") != "resolved" and o.get("blocking") and not _is_global(o) and _matches(o, keys)
        ]
    if blocking and not force:
        raise ArchEngineError(
            f"节点 '{node_id}' 还有未决的阻塞问题，先对齐需求再派活：\n  - "
            + "\n  - ".join(f"{o['id']}：{o.get('question', '')}" for o in blocking)
            + "\nJIT 指令：用 arch open resolve --id <ID> --resolution <结论> 结案"
            "（结论会同时沉淀为同作用域的事实）。确认这些阻塞与本次任务无关时，"
            "加 --force 强行导出。"
        )

    in_edges = [e for e in c_edges if e["to"] == node_id or (_edge_kind(e) == "bidirectional" and e["from"] == node_id)]
    out_edges = [
        e for e in c_edges if e["from"] == node_id or (_edge_kind(e) == "bidirectional" and e["to"] == node_id)
    ]

    task: Dict[str, Any] = {
        "worker_instruction": (
            "你是独立的实现子代理。严格仅实现以下单节点契约："
            "1) 采用 Port/Adapter 分离易变外部接口；"
            "2) 按主代理给定的变更范围和项目规则验证上下游契约；"
            "3) 若 type=='reality_gate'，按项目要求验证真实环境约束；"
            "4) 按主代理给定的快照安排处理 commit-node，并返回 <=3 行结果摘要。"
        ),
        "target_node": _node_view(node),
        "input_contracts": [_public_edge(e) for e in in_edges],
        "output_contracts": [_public_edge(e) for e in out_edges],
    }
    if scope:
        task["subsystem_scope"] = scope
        task["subsystem_topology"] = _container_topology(container)
        boundary = _boundary_edges(graph, scope)
        if node_id in (container.get("entry_children") or []) and boundary["in"]:
            task["boundary_in_contracts"] = boundary["in"]
        if node_id in (container.get("exit_children") or []) and boundary["out"]:
            task["boundary_out_contracts"] = boundary["out"]

    if _records_enabled():
        rec = _read_records()
        keys = _context_keys(graph, node_id)
        if scope:
            keys.add(scope)
        active = _active_facts(rec)
        kept_globals, hidden_globals = _fit_global_facts(rec)
        task["global_facts"] = [_fact_line(f, show_scope=False) for f in kept_globals]
        if hidden_globals:
            task["global_facts_omitted"] = (
                f"{hidden_globals} 条 global 事实超出预算未内联；arch facts --all 查看，或用 arch rescope 收窄作用域"
            )
        task["node_facts"] = [_fact_line(f) for f in active if not _is_global(f) and _matches(f, keys)]
        task["graveyard"] = [_grave_line(g) for g in rec["graveyard"] if g["node"] == node_id]
        task["open_items"] = [
            _open_line(o)
            for o in rec["open_items"]
            if o.get("status") != "resolved" and (_matches(o, keys) or (_is_global(o) and o.get("blocking")))
        ]
        global_blockers = [
            _open_line(o)
            for o in rec["open_items"]
            if o.get("status") != "resolved" and o.get("blocking") and _is_global(o)
        ]
        if global_blockers:
            # 不拦截（否则一个全局阻塞会冻结所有任务），但必须让 worker 看见。
            task["blocking_globals"] = global_blockers
    else:
        task["global_ground_truth"] = (
            GROUND_TRUTH_FILE.read_text(encoding="utf-8").strip() if GROUND_TRUTH_FILE.exists() else ""
        )
        task["global_graveyard"] = GRAVEYARD_FILE.read_text(encoding="utf-8").strip() if GRAVEYARD_FILE.exists() else ""
        task["records_hint"] = NOT_MIGRATED_HINT
    refs = _node_state(node)["refs"]
    if refs:
        cap = 0 if full else DEFAULT_EXPORT_TASK_CHAR_LIMIT
        items = []
        inlined = 0
        for ref in refs:
            item = _resolve_ref(ref)
            size = len(item.get("content") or "")
            if cap and size and inlined + size > cap:
                item = {
                    "ref": ref,
                    "note": (
                        f"未内联：本卡引用内容已达聚合上限 {cap} 字符（此前已内联 {inlined} 字符）。"
                        "请按路径自行读取该章节；确需全部内联用 arch export-task --full"
                    ),
                }
            else:
                inlined += size
            items.append(item)
        task["ref_sections"] = items
        task["ref_budget"] = {"inlined_chars": inlined, "limit": cap or "unlimited"}
    task["receipt"] = {
        "说明": "实现完成后把本模板填好另存为一份 JSON，运行 arch apply-receipt <该文件>；证据不符会被整体拒收",
        "node": node_id,
        "impl": "built",
        "verify": "unit",
        "files": ["<实现文件的相对路径>"],
        "tests": ["<测试文件>::<测试函数名>"],
        "notes": "",
    }
    return json.dumps(task, indent=2, ensure_ascii=False)


def op_facts(node_id: str = "", all_scopes: bool = False, with_superseded: bool = False) -> str:
    """Facts for one node (its scope, stage and folded children), all facts, or global ones."""
    rec = _load_records()
    gone = _superseded_ids(rec)
    facts = rec["facts"] if with_superseded else _active_facts(rec)

    def line(f, **kw):
        return _fact_line(f, superseded_by=gone.get(f["id"], ""), **kw)

    if node_id:
        graph = _load_graph()
        if _find_any_node(graph, node_id) is None:
            raise ArchEngineError(f"节点 '{node_id}' 不存在。")
        keys = _context_keys(graph, node_id)
        picked = [f for f in facts if not _is_global(f) and _matches(f, keys)]
        graves = [g for g in rec["graveyard"] if g["node"] in keys]
        out = [f"节点 {node_id} 的事实（作用域：{', '.join(sorted(keys))}）："]
        out += [line(f) for f in picked] or ["（无）"]
        if graves:
            out.append("墓志：")
            out += [_grave_line(g) for g in graves]
        n_global = sum(1 for f in facts if _is_global(f))
        out.append(f"另有 {n_global} 条 global 事实对所有节点生效（arch facts 查看）。")
        return "\n".join(out)

    if all_scopes:
        groups: Dict[str, List[Dict[str, Any]]] = {}
        for f in sorted(facts, key=lambda f: not _is_global(f)):
            groups.setdefault(_scope_text(f.get("scope")), []).append(f)
        out = []
        for scope, items in groups.items():
            out.append(f"--- 作用域 {scope}（{len(items)} 条）---")
            out += [line(f, show_scope=False) for f in items]
        if rec["graveyard"]:
            out.append(f"--- 墓志（{len(rec['graveyard'])} 条）---")
            out += [_grave_line(g) for g in rec["graveyard"]]
        if not out:
            return "暂无事实记录。"
        if not with_superseded and gone:
            out.append(f"另有 {len(gone)} 条已被取代的事实未展示（加 --with-superseded 查看）。")
        return "\n".join(out)

    picked = [f for f in facts if _is_global(f)]
    used, limit = _global_fact_budget(rec)
    out = [f"global 事实 {len(picked)} 条，共 {used} 字符（上限 {limit}）："]
    out += [line(f, show_scope=False) for f in picked] or ["（无）"]
    warning = _budget_warning(rec)
    if warning:
        out.append(warning)
    return "\n".join(out)


def op_status() -> str:
    """Whole-project progress: preset/topology, node states, open items, record counts, migration state."""
    graph = _load_graph()
    cfg = _load_config()
    all_nodes = list(_iter_all_nodes(graph["nodes"]))
    leaves = [n for n in all_nodes if n["status"] != "super_node"]
    count = Counter(n["status"] for n in all_nodes)
    solid = [n for n in leaves if n["status"] == "solid"]
    impl = Counter(_node_state(n)["impl"] for n in solid)
    verify = Counter(_node_state(n)["verify"]["level"] for n in solid)
    depth = _max_subtree_depth(graph["nodes"])

    out = [f"=== 项目状态 · step {graph.get('step', 0)} ==="]
    note = _violation_note()
    if note:
        out.append(note)
    out.append(
        f"模式、拓扑与预设：mode={cfg['mode']} · topology={_container_topology(graph)} · preset={cfg['preset']} · "
        f"嵌套深度 {depth}/{cfg['max_depth']} · 链长上限 {cfg['max_chain_len']}"
    )
    out.append(
        f"节点：已确定 {count['solid']} · 待定 {count['hole']} · 储备 {count['fog']} · 折叠模块 {count['super_node']}"
    )
    out.append(
        "实现进度（已确定节点，含折叠子节点）："
        + " · ".join(f"{IMPL_TEXT[k]} {impl[k]}" for k in reversed(IMPL_LEVELS))
    )
    out.append("验证程度：" + " · ".join(f"{VERIFY_TEXT[k]} {verify[k]}" for k in reversed(VERIFY_LEVELS)))

    out.extend(_container_warnings(graph, cfg))

    out.append("--- 节点明细 ---")

    def describe(n: Dict[str, Any], lv: int) -> None:
        pad = "  " * lv + ("└ " if lv else "")
        if n["status"] == "super_node":
            inner = [c for c in _iter_all_nodes(n["children"]) if c["status"] != "super_node"]
            built = sum(1 for c in inner if _node_state(c)["impl"] == "built")
            topo = _container_topology(n)
            ready_txt = "就绪" if _is_super_ready(n) else "未贯通"
            out.append(f"{pad}{n['id']} [模块·{topo}·{ready_txt}] {built}/{len(inner)} 已实现")
            for c in n["children"]:
                describe(c, lv + 1)
            return
        st = _node_state(n)
        extra = []
        if n.get("role"):
            extra.append(f"role:{n['role']}")
        if st["files"]:
            extra.append(f"文件 {len(st['files'])}")
        if st["refs"]:
            extra.append(f"引用 {len(st['refs'])}")
        state = (
            _state_text(n) if n["status"] == "solid" else {"hole": "待定", "fog": "储备"}.get(n["status"], n["status"])
        )
        out.append(f"{pad}{n['id']} [{n['status']}] {state}" + (f" · {' · '.join(extra)}" if extra else ""))

    for n in graph["nodes"]:
        describe(n, 0)

    out.append("--- 记录 ---")
    if not _records_enabled():
        out.append(NOT_MIGRATED_HINT)
        return "\n".join(out)
    rec = _read_records()
    active = _active_facts(rec)
    used, limit = _global_fact_budget(rec)
    n_global = sum(1 for f in active if _is_global(f))
    out.append(
        f"事实：生效 {len(active)} 条（global {n_global} 条 / {used} 字符，上限 {limit}；"
        f"节点/阶段 {len(active) - n_global} 条），已被取代 {len(rec['facts']) - len(active)} 条"
    )
    out.append(f"墓志：{len(rec['graveyard'])} 条")
    opens = [o for o in rec["open_items"] if o.get("status") != "resolved"]
    blocking = [o for o in opens if o.get("blocking")]
    owners = Counter(o.get("owner") for o in opens)
    out.append(
        f"待办项：未关闭 {len(opens)} 条（卡开发 {len(blocking)}；用户 {owners['user']} / 代理 {owners['agent']}），"
        f"已解决 {len(rec['open_items']) - len(opens)} 条"
    )
    out += [_open_line(o) for o in blocking]
    legacy = [lg for lg in rec["legacy"] if lg.get("status") != "resolved"]
    if legacy:
        ids_text = ", ".join(lg["id"] for lg in legacy[:10]) + ("…" if len(legacy) > 10 else "")
        out.append(legacy_hint(len(legacy)) + f"（{ids_text}）")
    warning = _budget_warning(rec)
    if warning:
        out.append(warning)
    ids = {n["id"] for n in all_nodes}
    stages = {n.get("stage") for n in all_nodes if n.get("stage")}
    orphans = [
        f"{r['id']}→{s}"
        for r in active + opens
        for s in (r.get("scope") or [])
        if s != "global" and s not in ids and s not in stages
    ] + [f"{g['id']}→{g['node']}" for g in rec["graveyard"] if g["node"] not in ids]
    if orphans:
        out.append(f"[ORPHAN_SCOPES] 以下记录指向图中已不存在的节点或阶段：{', '.join(orphans)}（可用 rescope 改正）")
    if _pending_md_edits(rec):
        out.append("[RECORDS_MD_EDITED] 生成的 md 被手改过，运行 arch migrate-records 导入。")
    return "\n".join(out)
