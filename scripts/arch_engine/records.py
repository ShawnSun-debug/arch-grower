"""Typed records in .arch/records.json: storage, scopes, formatting and the
md files rendered from it."""

import hashlib
import json
import re
import textwrap
from pathlib import Path
from typing import Any, Dict, Iterable, List, Optional, Tuple, Union

from .common import (
    DEFAULT_GLOBAL_FACT_LIMIT,
    GRAVEYARD_FILE,
    GROUND_TRUTH_FILE,
    OPEN_ITEMS_FILE,
    RECORDS_FILE,
    SCHEMA_VERSION,
    ArchEngineError,
    _atomic_write,
    _check_schema,
)
from .graph import _find_any_node, _iter_all_nodes

# records.json is the source of truth once a project is migrated; the md files
# are rendered from it for people and Git diffs. A project without records.json
# keeps the original behaviour (md files appended to and concatenated whole).

GENERATED_MARKER = (
    "<!-- arch-grower：本文件由 .arch/records.json 生成，请勿手改；"
    "用 arch verify / open / rescope / legacy 等命令维护 -->"
)
GT_TITLE = "# 已验证现实事实与硬约束 (Ground Truth)"
GY_TITLE = "# 废弃分支与踩坑记录 (Graveyard)"
OPEN_TITLE = "# 待办项 (Open Items)"
DEFAULT_TITLES = {GT_TITLE, GY_TITLE, OPEN_TITLE, "# 踩坑记录"}
RECORD_LISTS = ("facts", "graveyard", "open_items", "legacy")

OPEN_KINDS = ("device_test", "research", "decision")
OPEN_OWNERS = ("user", "agent")
KIND_TEXT = {"device_test": "真机实测", "research": "调研", "decision": "待决策"}
OWNER_TEXT = {"user": "用户处理", "agent": "代理处理"}

NOT_MIGRATED_HINT = (
    "[RECORDS_NOT_MIGRATED] 本项目的 ground_truth.md / graveyard.md 还是旧格式，focus 与 export-task "
    "会全文拼接。征得用户同意后运行 arch migrate-records：原文会切块存为待处理记录，"
    "再按 SKILL.md「迁移旧项目」逐条分类，之后 focus 只带与当前节点相关的内容。"
)

# Shown after migrate-records and by `legacy list`; SKILL.md "迁移旧项目" says the same.
LEGACY_GUIDE = """\
迁移旧项目：逐条处理待处理记录（LG-xx），一次处理一条。
1. arch legacy show 显示下一条原文、来源文件和所在标题（或 --id LG-xx 指定）。
2. 判断内容类型并记录，一条原文可以拆成多条：
   - 决策与硬约束 → arch verify --fact --constraint --scope <节点ID或阶段名> [--source 证据路径]
     只有对所有节点都成立才省略 --scope（即 global）；与已有事实矛盾或更新它时加 --supersedes GT-xx。
     改写用户确认过的约束时保持原意，不要加减条件。
   - 废弃方案 → arch graveyard add --node <节点ID> --scheme <方案> --reason <原因>
   - 待实测 / 待调研 / 待决策 → arch open add --question --scope <节点> [--blocking]
      kind 选 device_test | research | decision，owner 选 user | agent
   - 实现进度、验证程度、文档引用、实现文件 → arch set-node-state --node <节点ID> --impl/--verify/--add-ref/--file-path
   - 流程规则（怎么提交、怎么评审等）→ 移到项目的 AGENTS.md，不进 arch 记录
   - 调查过程 → 只把结论记为事实，用 --source 指向证据，不抄过程
   - 过时、重复或无用 → 不记录
3. arch legacy resolve --id LG-xx --note "拆为 GT-12、OI-03"（不记录的写明原因，如“过时：已被 GT-08 取代”）。
4. arch legacy list 为空才算迁移完成。原文始终保留在 records.json，可用 legacy list --all / legacy show --id 对照。"""


def legacy_hint(count: int) -> str:
    """One line for focus / status while migrated text is still unprocessed."""
    return (
        f"[LEGACY_RECORDS] 还有 {count} 条迁移原文待处理：arch legacy show 读下一条，按类型用 "
        "verify --scope / graveyard add / open add / set-node-state 记录（流程规则移到项目 AGENTS.md），"
        '再 legacy resolve --id LG-xx --note "拆为 ..."；legacy list 为空才算迁移完成。'
    )


MD_HEADING = re.compile(r"^(#{1,6})\s+(.*?)\s*#*\s*$")


def _records_enabled() -> bool:
    return RECORDS_FILE.exists()


def _new_records() -> Dict[str, Any]:
    return {
        "version": 1,
        "settings": {"global_fact_char_limit": DEFAULT_GLOBAL_FACT_LIMIT},
        "rendered": {},
        "facts": [],
        "graveyard": [],
        "open_items": [],
        "legacy": [],
    }


def _md_digest(text: str) -> str:
    """Content hash of a rendered md file, stored in records.json["rendered"].

    The digest is the credential that tells "stale from a crash" apart from
    "edited by hand": without it a crash mid-write is indistinguishable from a
    manual edit, and the guard can only refuse everything.
    """
    return "sha256:" + hashlib.sha256(text.encode("utf-8")).hexdigest()


def _read_records() -> Dict[str, Any]:
    data = json.loads(RECORDS_FILE.read_text(encoding="utf-8-sig"))
    _check_schema(data, ".arch/records.json")
    base = _new_records()
    data.setdefault("version", base["version"])
    settings = data.setdefault("settings", {})
    for key, value in base["settings"].items():
        settings.setdefault(key, value)
    for key in RECORD_LISTS:
        data.setdefault(key, [])
    data.setdefault("rendered", {})
    return _reconcile_rendered(data)


def _load_records(for_write: bool = False) -> Dict[str, Any]:
    if not _records_enabled():
        raise ArchEngineError(
            "本项目还没有结构化记录 (.arch/records.json)。\n"
            "JIT 指令：先运行 arch migrate-records（MCP: arch_migrate_records）把现有 md 记录导入，再重试本命令。"
        )
    rec = _read_records()
    if for_write:
        _guard_rendered_md(rec)
    return rec


def _reconcile_rendered(rec: Dict[str, Any]) -> Dict[str, Any]:
    """Self-heal the md files after an interrupted write; never refuse here.

    Three cases, told apart by the digests recorded at the last successful
    write (`rec["rendered"]`):
    - disk matches the fresh render but the digest is missing/stale: the crash
      happened after the md files but before the commit mark. Adopt the digest.
    - disk matches the recorded digest but not the fresh render: the crash
      happened mid-md-write. Re-render the stale file.
    - anything else (hand edit, or a legacy project without digests): leave the
      disk alone; `_guard_rendered_md` decides whether to refuse.
    Every repair is idempotent, so read-only paths (`focus`, `status`,
    `export-ui`) heal the project just by loading it.
    """
    recorded = rec.get("rendered") or {}
    try:
        expected = _rendered_files(rec)
    except (KeyError, TypeError, AttributeError):
        # Malformed records (e.g. a hand-written fact missing keys): repair is
        # impossible without guessing, so leave the disk alone and let the
        # normal paths (doctor, guard) report it. A read must never crash
        # because healing tried to be clever.
        return rec
    changed = False
    for path, text in expected.items():
        fresh = _md_digest(text)
        if path.exists():
            disk = path.read_text(encoding="utf-8")
            if disk == text:
                if recorded.get(path.name) != fresh:
                    recorded[path.name] = fresh
                    changed = True
                continue
            if recorded.get(path.name) == _md_digest(disk):
                _atomic_write(path, text)
                recorded[path.name] = fresh
                changed = True
            continue
        _atomic_write(path, text)
        recorded[path.name] = fresh
        changed = True
    if changed:
        rec["rendered"] = recorded
        _atomic_write(RECORDS_FILE, json.dumps(rec, indent=2, ensure_ascii=False) + "\n")
    return rec


def _save_records(rec: Dict[str, Any]) -> None:
    # Two-phase commit. Phase 1 makes the new content the source of truth
    # (records.json, still carrying the OLD digests); phase 2 updates the md
    # files; phase 3 rewrites records.json with the NEW digests as the commit
    # mark. A crash between the phases is repaired by `_reconcile_rendered` on
    # the next load: disk-vs-digest tells stale apart from hand-edited.
    # Each file is still written atomically, so a torn file is impossible.
    rec.setdefault("version", SCHEMA_VERSION)
    rendered = _rendered_files(rec)
    _atomic_write(RECORDS_FILE, json.dumps(rec, indent=2, ensure_ascii=False) + "\n")
    for path, text in rendered.items():
        _atomic_write(path, text)
    rec["rendered"] = {path.name: _md_digest(text) for path, text in rendered.items()}
    _atomic_write(RECORDS_FILE, json.dumps(rec, indent=2, ensure_ascii=False) + "\n")


def _next_id(items: List[Dict[str, Any]], prefix: str) -> str:
    pattern = re.compile(rf"^{prefix}-(\d+)$")
    nums = [int(m.group(1)) for m in (pattern.match(str(i.get("id", ""))) for i in items) if m]
    return f"{prefix}-{(max(nums) if nums else 0) + 1:02d}"


def _superseded_ids(rec: Dict[str, Any]) -> Dict[str, str]:
    """Superseded fact id -> id of the fact that replaced it."""
    out: Dict[str, str] = {}
    for f in rec["facts"]:
        for old in f.get("supersedes") or []:
            out.setdefault(old, f["id"])
    return out


def _active_facts(rec: Dict[str, Any]) -> List[Dict[str, Any]]:
    gone = _superseded_ids(rec)
    return [f for f in rec["facts"] if f["id"] not in gone]


def _is_global(record: Dict[str, Any]) -> bool:
    return "global" in (record.get("scope") or ["global"])


def _fact_chars(f: Dict[str, Any]) -> int:
    """Rendered length of the line `focus` / `export-task` actually print.

    Counting only text/constraint/detail under-reported the real budget by ~9%:
    the id, scope and source prefix every rendered fact carries were invisible.
    """
    return len(_fact_line(f, show_scope=False))


def _fit_global_facts(rec: Dict[str, Any]) -> Tuple[List[Dict[str, Any]], int]:
    """Global facts that fit the budget, and how many were left out.

    The first fact is always kept even when it alone exceeds the budget: showing
    one oversized constraint beats showing none.
    """
    kept: List[Dict[str, Any]] = []
    used = 0
    total = 0
    _, limit = _global_fact_budget(rec)
    for f in _active_facts(rec):
        if not _is_global(f):
            continue
        total += 1
        size = _fact_chars(f)
        if kept and used + size > limit:
            continue
        kept.append(f)
        used += size
    return kept, total - len(kept)


def _global_fact_budget(rec: Dict[str, Any]) -> Tuple[int, int]:
    used = sum(_fact_chars(f) for f in _active_facts(rec) if _is_global(f))
    return used, int(rec["settings"].get("global_fact_char_limit") or DEFAULT_GLOBAL_FACT_LIMIT)


def _budget_warning(rec: Dict[str, Any]) -> str:
    used, limit = _global_fact_budget(rec)
    if used <= limit:
        return ""
    return (
        f"[GLOBAL_FACTS_OVER_BUDGET] global 事实共 {used} 字符，超过上限 {limit}（每次 focus 都会带上）。"
        "把只与部分节点或阶段相关的事实改成对应作用域：arch rescope --id GT-xx --scope <节点或阶段>；"
        "已过时的用 arch verify --supersedes 取代。上限可用 arch config --global-fact-limit 调整。"
    )


def _scope_text(scopes: List[str]) -> str:
    return ", ".join(scopes or ["global"])


def _normalize_scopes(raw: Union[None, str, Iterable[str]], graph: Optional[Dict[str, Any]]) -> List[str]:
    if isinstance(raw, str):
        raw = [raw]
    scopes = list(dict.fromkeys(s.strip() for s in (raw or []) if s and s.strip())) or ["global"]
    if "global" in scopes and len(scopes) > 1:
        raise ArchEngineError("作用域 global 不能和节点 / 阶段作用域混用。")
    if graph is not None:
        all_nodes = list(_iter_all_nodes(graph["nodes"]))
        ids = {n["id"] for n in all_nodes}
        stages = {n.get("stage") for n in all_nodes if n.get("stage")}
        bad = [s for s in scopes if s != "global" and s not in ids and s not in stages]
        if bad:
            raise ArchEngineError(
                f"未知作用域：{', '.join(bad)}。作用域只能是 global、节点 ID（含折叠在模块内的子节点）"
                f"或阶段名（节点的 stage）。现有阶段：{', '.join(sorted(stages)) or '无'}。"
            )
    return scopes


def _context_keys(graph: Dict[str, Any], target_id: str, neighbor_ids: Iterable[str] = ()) -> set:
    """Scopes that count as related to a focus target.

    The target, its neighbours, every node folded inside any of them, and the
    target's stage.
    """
    keys = {target_id}
    target = _find_any_node(graph, target_id)
    if target and target.get("stage"):
        keys.add(target["stage"])
    for nid in [target_id, *neighbor_ids]:
        keys.add(nid)
        node = _find_any_node(graph, nid)
        if node:
            keys.update(c["id"] for c in _iter_all_nodes(node.get("children", [])))
    return keys


def _matches(record: Dict[str, Any], keys: set) -> bool:
    return any(s in keys for s in (record.get("scope") or ["global"]))


# ---------------------------------------------------------------- formatting


def _fact_head(f: Dict[str, Any]) -> str:
    """`- [GT-xx] text -> 架构约束：constraint`, without the arrow when there is no constraint."""
    head = f"- [{f['id']}] {f['text']}"
    return head + (f" -> 架构约束：{f['constraint']}" if f.get("constraint") else "")


def _fact_line(f: Dict[str, Any], show_scope: bool = True, superseded_by: str = "") -> str:
    line = _fact_head(f)
    meta = []
    if show_scope and not _is_global(f):
        meta.append(f"作用域 {_scope_text(f['scope'])}")
    if f.get("source"):
        meta.append(f"来源 {f['source']}")
    if f.get("supersedes"):
        meta.append(f"取代 {', '.join(f['supersedes'])}")
    if superseded_by:
        meta.append(f"已被 {superseded_by} 取代")
    if meta:
        line += "（" + "；".join(meta) + "）"
    if f.get("detail"):
        line += "\n" + textwrap.indent(f["detail"], "  ")
    return line


def _grave_line(g: Dict[str, Any]) -> str:
    line = f"- ❌ [节点 {g['node']} / {g['scheme']}] 废弃原因：{g['reason']}"
    if g.get("detail"):
        line += "\n" + textwrap.indent(g["detail"], "  ")
    return line


def _open_line(o: Dict[str, Any]) -> str:
    meta = [_scope_text(o["scope"]), KIND_TEXT.get(o["kind"], o["kind"]), OWNER_TEXT.get(o["owner"], o["owner"])]
    if o.get("blocking"):
        meta.append("卡开发")
    line = f"- [{o['id']}] {o['question']}（{' · '.join(meta)}）"
    if o.get("status") == "resolved":
        line += f"\n  → 已解决 {o.get('resolved_at', '')}：{o.get('resolution', '')}".rstrip("：")
    return line


# ----------------------------------------------------------------- rendering


def _render_legacy(rec: Dict[str, Any], source: str) -> List[str]:
    items = [lg for lg in rec["legacy"] if lg.get("source") == source and lg.get("status") != "resolved"]
    if not items:
        return []
    out = ["## 未分类遗留记录（待人工处理：arch legacy list / legacy show / legacy resolve）", ""]
    for lg in items:
        out += [f"### {lg['id']}", "", lg["text"], ""]
    return out


def _render_ground_truth(rec: Dict[str, Any]) -> str:
    lines = [GENERATED_MARKER, GT_TITLE, ""]
    gone = _superseded_ids(rec)
    active = [f for f in rec["facts"] if f["id"] not in gone]
    groups: Dict[str, List[Dict[str, Any]]] = {}
    for f in sorted(active, key=lambda f: not _is_global(f)):
        groups.setdefault(_scope_text(f.get("scope") or ["global"]), []).append(f)
    if not active:
        lines += ["暂无记录。", ""]
    for scope, facts in groups.items():
        lines += [f"## 作用域 · {scope}", ""]
        for f in facts:
            lines.append(_fact_head(f))
            meta = [
                x
                for x in (
                    f"来源：{f['source']}" if f.get("source") else "",
                    f"日期：{f['date']}" if f.get("date") else "",
                    f"取代：{', '.join(f['supersedes'])}" if f.get("supersedes") else "",
                )
                if x
            ]
            if meta:
                lines.append("  - " + " · ".join(meta))
            if f.get("detail"):
                lines.append(textwrap.indent(f["detail"], "  "))
        lines.append("")
    old = [f for f in rec["facts"] if f["id"] in gone]
    if old:
        lines += ["## 已被取代（focus / export-task 默认不展示）", ""]
        for f in old:
            lines.append(_fact_head(f))
            lines.append(f"  - 作用域：{_scope_text(f.get('scope'))} · 由 {gone[f['id']]} 取代")
            if f.get("detail"):
                lines.append(textwrap.indent(f["detail"], "  "))
        lines.append("")
    lines += _render_legacy(rec, GROUND_TRUTH_FILE.name)
    return "\n".join(lines).rstrip() + "\n"


def _render_graveyard(rec: Dict[str, Any]) -> str:
    lines = [GENERATED_MARKER, GY_TITLE, ""]
    if not rec["graveyard"]:
        lines += ["暂无记录。", ""]
    for g in rec["graveyard"]:
        lines.append(f"- ❌ [节点 {g['node']} / {g['scheme']}] 废弃原因：{g['reason']}")
        lines.append("  - " + " · ".join(x for x in (g["id"], g.get("date", "")) if x))
        if g.get("detail"):
            lines.append(textwrap.indent(g["detail"], "  "))
    if rec["graveyard"]:
        lines.append("")
    lines += _render_legacy(rec, GRAVEYARD_FILE.name)
    return "\n".join(lines).rstrip() + "\n"


def _render_open_items(rec: Dict[str, Any]) -> str:
    lines = [GENERATED_MARKER, OPEN_TITLE, ""]
    open_items = [o for o in rec["open_items"] if o.get("status") != "resolved"]
    done = [o for o in rec["open_items"] if o.get("status") == "resolved"]
    lines += ["## 未关闭", ""]
    if not open_items:
        lines += ["暂无。", ""]
    for o in sorted(open_items, key=lambda o: not o.get("blocking")):
        lines.append(f"- [{o['id']}] {o['question']}")
        meta = [
            f"作用域：{_scope_text(o['scope'])}",
            KIND_TEXT.get(o["kind"], o["kind"]),
            OWNER_TEXT.get(o["owner"], o["owner"]),
        ]
        if o.get("blocking"):
            meta.append("卡开发")
        if o.get("created"):
            meta.append(f"登记：{o['created']}")
        lines.append("  - " + " · ".join(meta))
    if open_items:
        lines.append("")
    if done:
        lines += ["## 已解决", ""]
        for o in done:
            lines.append(f"- [{o['id']}] {o['question']}")
            lines.append(f"  - 作用域：{_scope_text(o['scope'])} · 解决：{o.get('resolved_at', '')}")
            lines.append(f"  - 结论：{o.get('resolution', '')}")
        lines.append("")
    lines += _render_legacy(rec, OPEN_ITEMS_FILE.name)
    return "\n".join(lines).rstrip() + "\n"


def _rendered_files(rec: Dict[str, Any]) -> Dict[Path, str]:
    return {
        GROUND_TRUTH_FILE: _render_ground_truth(rec),
        GRAVEYARD_FILE: _render_graveyard(rec),
        OPEN_ITEMS_FILE: _render_open_items(rec),
    }


def _md_is_boilerplate(text: str) -> bool:
    return all(ln.strip() in DEFAULT_TITLES for ln in text.splitlines() if ln.strip())


def _pending_md_edits(rec: Dict[str, Any]) -> List[Path]:
    """Rendered md files a human actually edited (not crash leftovers).

    A disk file whose hash matches the recorded digest is merely stale from an
    interrupted write and is repaired on load, so it is not reported here.
    Projects without digests keep the old behaviour: anything non-boilerplate
    that differs is reported.
    """
    out = []
    recorded = rec.get("rendered") or {}
    for path, expected in _rendered_files(rec).items():
        if not path.exists():
            continue
        text = path.read_text(encoding="utf-8")
        if text == expected:
            continue
        if recorded and recorded.get(path.name) == _md_digest(text):
            continue
        if not recorded and _md_is_boilerplate(text):
            continue
        out.append(path)
    return out


def _guard_rendered_md(rec: Dict[str, Any]) -> None:
    pending = _pending_md_edits(rec)
    if pending:
        raise ArchEngineError(
            f"{'、'.join(p.name for p in pending)} 里有手改内容（与 records.json 的渲染结果不一致）。"
            "这些 md 由工具从 .arch/records.json 生成，继续写入会覆盖手改部分。\n"
            "JIT 指令：先运行 arch migrate-records 导入这些内容，再重试本命令；"
            "之后用 CLI / MCP 命令维护记录，不要手改 md。"
            "（写入中断导致的过期 md 会在加载时自动修复，不会触发本错误。）"
        )
