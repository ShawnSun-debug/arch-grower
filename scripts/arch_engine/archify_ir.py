"""export-ir: 把当前架构图映射成 Archify 的 architecture JSON IR。

只读当前图，不改任何状态，也不引入第三方依赖。产物是一个符合
`archify/schemas/architecture.schema.json`（schema_version=1）的字典，
交给 Archify 的 renderer 才能变成图；本模块只负责"翻译"，不负责渲染。

设计取舍：
- 我们的状态语义（hole / solid / fog / super_node、contract、feedback 边）
  Archify 没有对应概念，因此通过 `change` / `variant` / `sublabel` / `tag`
  这些既有字段降级表达，而不是丢弃——渲染出来仍能看出"这是待定还是已定"。
- 布局交给 Archify（`layout.mode=auto`），我们只保证拓扑关系正确。
"""

from typing import Any, Dict, List

from .common import _load_config, _load_graph
from .graph import IMPL_TEXT, _node_state, _topological_order

# 注意：Archify 的 `change` 是「审阅期的前后对照状态」（added/modified/removed/
# unchanged），语义上不属于普通架构图，普通图应省略。我们的进度信息因此改走
# `tag`（文字徽标）+ `emphasis`（未定节点减轻视觉权重）。
#
# 我们的 status → 是否加重描边。已定的节点读在前面，待定的让位。
_STATUS_TO_EMPHASIS = {
    "hole": False,
    "fog": False,
    "solid": True,
    "super_node": True,
}

# 我们的边 kind → Archify variant（Archify 只区分虚实）
_EDGE_KIND_TO_VARIANT = {
    "feedback": "dashed",
    "bidirectional": "default",
    "unidirectional": "default",
    "": "default",
}

DEFAULT_COMPONENT_TYPE = "backend"


def _slug(node_id: str) -> str:
    """把任意节点 id 归一到 Archify 要求的 `^[a-zA-Z][a-zA-Z0-9_-]*$`。

    注意不能用 `str.isalnum()`：它对中文返回 True，会把「订单服务」原样放行，
    而 Archify 的 id 正则是纯 ASCII，中文 id 会让整个 IR 被官方校验器拒绝。
    非 ASCII 字符统一折成下划线，并去掉首尾分隔符。
    """
    cleaned = "".join(
        ch if (ch.isascii() and ch.isalnum()) or ch in "-_" else "_"
        for ch in str(node_id)
    )
    cleaned = cleaned.strip("_-") or "node"
    if not cleaned[0].isalpha():
        cleaned = f"n_{cleaned}"
    return cleaned


def _component_type(node: Dict[str, Any]) -> str:
    """节点 type 若已在 Archify 枚举内则直接沿用，否则回落到 backend。"""
    allowed = {"frontend", "backend", "database", "cloud", "security", "messagebus", "external"}
    raw = str(node.get("type") or "").strip().lower()
    if raw in allowed:
        return raw
    if raw in {"ui", "ui_", "client", "page", "web", "view"}:
        return "frontend"
    if raw in {"db", "store", "storage", "cache", "persist"}:
        return "database"
    if raw in {"mq", "queue", "bus", "event", "stream"}:
        return "messagebus"
    if raw in {"auth", "guard", "acl", "sec"}:
        return "security"
    if raw in {"external", "third_party", "saas", "vendor"}:
        return "external"
    return DEFAULT_COMPONENT_TYPE


def _label(node: Dict[str, Any], fallback_id: str) -> str:
    """Archify 要求 label 至少 1 字符；我们的空洞标签自带 '?' 前缀，保留以体现未定。"""
    text = str(node.get("label") or "").strip()
    if not text:
        text = fallback_id
    return text[:120]


def _sublabel(node: Dict[str, Any]) -> str:
    """用 sublabel 承载我们的进度信息（实现状态 / 阶段 / 角色 / spec 摘要）。

    impl 不是原始字段而是 `_node_state` 依 `last_tag` 推导的结果，且有三档
    （planned / building / built），必须走 `_node_state` + `IMPL_TEXT` 才能读对。
    """
    parts: List[str] = []
    state = _node_state(node)
    impl_text = IMPL_TEXT.get(state.get("impl"), "")
    if impl_text:
        parts.append(impl_text)
    stage = str(node.get("stage") or "").strip()
    if stage:
        parts.append(f"阶段 {stage}")
    role = str(node.get("role") or "").strip()
    if role:
        parts.append(role)
    spec = str(node.get("spec") or "").strip()
    if spec:
        head = spec.replace("\n", " ").strip()
        parts.append(head[:60] + ("…" if len(head) > 60 else ""))
    return " · ".join(parts)[:160]


def _tag(node: Dict[str, Any]) -> str:
    """tag 承载状态徽标：空洞/迷雾/超级节点一眼可辨。"""
    status = str(node.get("status") or "").strip()
    if status == "super_node":
        return "子系统"
    if status == "hole":
        return "待定"
    if status == "fog":
        return "迷雾"
    if status == "solid":
        return "已定"
    return ""


def _flatten_nodes(nodes: List[Dict[str, Any]]) -> List[Dict[str, Any]]:
    """递归展开嵌套结构（超级节点带 children/skeleton），得到扁平节点表。"""
    out: List[Dict[str, Any]] = []

    def walk(items: List[Dict[str, Any]]) -> None:
        for n in items or []:
            if not isinstance(n, dict) or "id" not in n:
                continue
            out.append(n)
            for key in ("children", "nodes"):
                nested = n.get(key)
                if isinstance(nested, list) and nested:
                    walk(nested)

    walk(nodes)
    return out


def _build_architecture_ir() -> Dict[str, Any]:
    """把当前图编译成 Archify architecture IR（schema_version=1）。"""
    graph = _load_graph()
    _load_config()  # 保留调用：与其它导出一致地校验配置可读

    flat = _flatten_nodes(graph.get("nodes") or [])

    seen_id: Dict[str, int] = {}
    components: List[Dict[str, Any]] = []
    id_map: Dict[str, str] = {}

    for node in flat:
        original = str(node["id"])
        base = _slug(original)
        # 扁平化后可能撞名（超级节点与其子节点同 id 的情况），加后缀去重
        if base in seen_id:
            seen_id[base] += 1
            unique = f"{base}_{seen_id[base]}"
        else:
            seen_id[base] = 0
            unique = base
        id_map[original] = unique

        comp: Dict[str, Any] = {
            "id": unique,
            "type": _component_type(node),
            "label": _label(node, original),
        }
        sub = _sublabel(node)
        if sub:
            comp["sublabel"] = sub
        tag = _tag(node)
        if tag:
            comp["tag"] = tag
        status = str(node.get("status") or "")
        if status in _STATUS_TO_EMPHASIS:
            comp["emphasis"] = _STATUS_TO_EMPHASIS[status]
        components.append(comp)

    # 连线：Archify 要求 from/to 指向存在的 component id
    connections: List[Dict[str, Any]] = []
    edge_seen: Dict[str, int] = {}
    for scope_owner in [graph] + _collect_containers(graph.get("nodes") or []):
        for edge in scope_owner.get("edges") or []:
            src = str(edge.get("from") or "")
            dst = str(edge.get("to") or "")
            if src not in id_map or dst not in id_map:
                continue
            a, b = id_map[src], id_map[dst]
            if a == b:
                continue
            kind = str(edge.get("kind") or "")
            key = f"{a}->{b}"
            if key in edge_seen:
                edge_seen[key] += 1
                conn_id = f"e{len(connections)}_{edge_seen[key]}"
            else:
                edge_seen[key] = 0
                conn_id = f"e{len(connections)}"
            conn: Dict[str, Any] = {"id": conn_id, "from": a, "to": b}
            contract = str(edge.get("contract") or "").strip()
            if contract and contract != "TBD":
                conn["label"] = contract[:80]
            variant = _EDGE_KIND_TO_VARIANT.get(kind, "default")
            if variant != "default":
                conn["variant"] = variant
            if kind == "bidirectional":
                # 双向边用两端同侧走线近似，Archify 没有对应的语义枚举
                conn["route"] = "straight"
            connections.append(conn)

    title = _title_from_graph(graph)
    return {
        "schema_version": 1,
        "diagram_type": "architecture",
        # output 是 Archify 的必填字段，必须是相对路径且以 .html 结尾；
        # 它只是建议的产物名，不写盘，由调用方决定真正的输出位置。
        "meta": {"title": title, "locale": "zh-CN", "output": "architecture.html"},
        "layout": {"mode": "auto"},
        "components": components,
        "connections": connections,
    }


def _collect_containers(nodes: List[Dict[str, Any]]) -> List[Dict[str, Any]]:
    """收集所有带 edges 的容器（含超级节点内部的 skeleton）。"""
    out: List[Dict[str, Any]] = []

    def walk(items: List[Dict[str, Any]]) -> None:
        for n in items or []:
            if not isinstance(n, dict):
                continue
            if n.get("edges"):
                out.append(n)
            for key in ("children", "nodes"):
                nested = n.get(key)
                if isinstance(nested, list) and nested:
                    walk(nested)

    walk(nodes)
    return out


def _title_from_graph(graph: Dict[str, Any]) -> str:
    """标题优先级：图上的 label > 项目目录名 > 默认名。

    图里通常没有 label 字段（顶层只有 nodes/edges/rev/step/topology/version），
    所以退一步用 state.json 的 project_root 目录名——这比一个固定的"架构图"
    更能让人看出这是哪个项目的图。Archify 要求 title 非空。
    """
    label = str(graph.get("label") or "").strip()
    if label:
        return label[:80]

    import json
    from pathlib import Path

    from .common import ARCH_DIR

    try:
        state_file = Path(ARCH_DIR) / "state.json"
        if state_file.exists():
            root = str(json.loads(state_file.read_text(encoding="utf-8")).get("project_root") or "")
            name = Path(root).name.strip()
            if name:
                return name[:80]
    except (OSError, ValueError):
        pass
    return "架构图"


def _sequence_participants(
    nodes: List[Dict[str, Any]], order: List[str]
) -> tuple[List[Dict[str, Any]], Dict[str, str]]:
    """参与者 = 我们的节点，横轴顺序取拓扑序（左→右即数据流方向）。

    返回 (参与者列表, 原 id → 唯一 slug 映射)。中文 id 会被折成 `node`，
    多个中文节点会撞成同一 slug——Archify 要求参与者 id 唯一，且去重后
    若连线两端 slug 相同会被判成"自消息"而整份拒绝，所以必须在这里去重。
    """
    by_id = {str(n["id"]): n for n in nodes if isinstance(n, dict) and "id" in n}
    # 拓扑序里没有的节点（孤立点）补在后面，否则会被静默丢掉
    ordered = [nid for nid in order if nid in by_id]
    ordered += [nid for nid in by_id if nid not in order]

    participants: List[Dict[str, Any]] = []
    id_map: Dict[str, str] = {}
    seen: Dict[str, int] = {}
    for nid in ordered:
        node = by_id[nid]
        base = _slug(nid)
        if base in seen:
            seen[base] += 1
            pid = f"{base}_{seen[base]}"
        else:
            seen[base] = 0
            pid = base
        id_map[nid] = pid

        part: Dict[str, Any] = {
            "id": pid,
            "type": _component_type(node),
            "label": _label(node, nid),
        }
        tag = _tag(node)
        if tag:
            part["sublabel"] = tag
        participants.append(part)
    return participants, id_map


def _sequence_messages(
    containers: List[Dict[str, Any]],
    id_map: Dict[str, str],
    label_map: Dict[str, str],
) -> List[Dict[str, Any]]:
    """消息 = 我们的边，纵轴按出现顺序推进（y 步长 60，schema 要求 >=160）。

    回流边（feedback / 逆向）标成 `return`，语义上是"响应/回调"而不是新请求。
    没写契约的边用「发送方标签 → 接收方标签」兜底——绝不能露出内部 id，
    那是实现细节，对读图的人没有意义。
    """
    messages: List[Dict[str, Any]] = []
    y = 160  # schema: messages[].y minimum 160
    seen: set = set()
    for container in containers:
        for edge in container.get("edges") or []:
            src = str(edge.get("from") or "")
            dst = str(edge.get("to") or "")
            if src not in id_map or dst not in id_map:
                continue
            # Archify 的 sequence 渲染器不支持自消息（发送方=接收方），
            # 去重或同源 id 都可能产生，直接跳过而不是让整份 IR 被拒。
            if id_map[src] == id_map[dst]:
                continue
            key = f"{src}->{dst}"
            if key in seen:
                continue
            seen.add(key)

            label = str(edge.get("contract") or "").strip()
            if not label or label == "TBD":
                label = f"{label_map.get(src, src)} → {label_map.get(dst, dst)}"
            msg: Dict[str, Any] = {
                "from": id_map[src],
                "to": id_map[dst],
                "y": y,
                "label": label[:80],
            }
            kind = str(edge.get("kind") or "")
            if kind in ("feedback", "bidirectional"):
                msg["variant"] = "return"
            messages.append(msg)
            y += 60
    return messages


def build_sequence_ir() -> Dict[str, Any]:
    """把当前图编译成 Archify 的时序图 IR（schema_version=1）。

    时序图表达的是「谁在什么顺序上调用谁」，而我们的图是组件拓扑。
    映射依据：拓扑序 = 数据流方向，因此参与者按拓扑序从横轴左到右排列，
    消息按边的出现顺序自上而下推进。这是最接近我们语义的投影，不是凭空编造。
    """
    graph = _load_graph()
    _load_config()

    nodes = _flatten_nodes(graph.get("nodes") or [])
    containers = [graph] + _collect_containers(graph.get("nodes") or [])
    order = _topological_order(graph)

    participants, id_map = _sequence_participants(nodes, order)
    # Archify 要求至少 2 个参与者；不足时无法构成时序图
    if len(participants) < 2:
        raise ValueError("时序图至少需要 2 个节点作为参与者")

    label_map = {str(n["id"]): _label(n, str(n["id"])) for n in nodes}
    messages = _sequence_messages(containers, id_map, label_map)
    if not messages:
        raise ValueError("时序图至少需要 1 条连线作为消息")

    title = _title_from_graph(graph)
    return {
        "schema_version": 1,
        "diagram_type": "sequence",
        "meta": {
            "title": f"{title}（时序）",
            "locale": "zh-CN",
            "output": "sequence.html",
        },
        "participants": participants,
        "messages": messages,
    }


def build_ir(diagram_type: str = "architecture") -> Dict[str, Any]:
    """按图型构造 IR。当前支持 architecture 与 sequence。"""
    kind = (diagram_type or "architecture").strip().lower()
    if kind == "sequence":
        return build_sequence_ir()
    if kind != "architecture":
        raise ValueError(f"暂不支持的图型：{diagram_type}（可选：architecture / sequence）")
    return _build_architecture_ir()


def op_export_ir(out_path: str = "", fmt: str = "archify", diagram_type: str = "architecture") -> str:
    """把当前图导出为 Archify IR 的 JSON 文件。"""
    import json
    from pathlib import Path

    from .common import ARCH_DIR

    if fmt != "archify":
        return f"不支持的 IR 格式：{fmt}（当前仅支持 archify）"

    try:
        ir = build_ir(diagram_type)
    except ValueError as error:
        return f"导出失败：{error}"

    target = Path(out_path).resolve() if out_path else (ARCH_DIR / f"archify-{ir['diagram_type']}.json")
    target.parent.mkdir(parents=True, exist_ok=True)
    target.write_text(json.dumps(ir, ensure_ascii=False, indent=2), encoding="utf-8")
    if ir["diagram_type"] == "sequence":
        detail = f"{len(ir['participants'])} 个参与者，{len(ir['messages'])} 条消息"
    else:
        detail = f"{len(ir['components'])} 个组件，{len(ir['connections'])} 条连线"
    return f"已成功导出 Archify IR 至：{target}\n（{detail}）"
