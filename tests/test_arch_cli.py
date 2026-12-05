"""Regression tests for the arch_cli engine (standard library only).

Run from the repository root:
    python3 -m unittest discover -s tests
"""

import ast
import functools
import io
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import threading
import unittest
import urllib.error
import urllib.request
from collections import Counter
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parent.parent / "scripts"))

# Every regression test doubles as an invariant check: any op that writes a
# structurally broken graph fails here instead of only warning.
os.environ.setdefault("ARCH_INVARIANTS", "strict")
# A user's exported ARCH_ROOT would redirect every CLI subprocess these tests spawn.
os.environ.pop("ARCH_ROOT", None)
# Shadow Git snapshots spawn about six git processes per write (~0.5s on
# Windows) and dominate test runtime. Only fork / bootstrap / drift tests need
# real snapshots; everything else runs with ARCH_SHADOW=off.
os.environ.setdefault("ARCH_SHADOW", "off")

import arch_cli  # noqa: E402


def with_shadow(test):
    """Run one test with real Shadow Git snapshots (module default is off)."""

    @functools.wraps(test)
    def wrapper(self, *args, **kwargs):
        with mock.patch.dict(os.environ, {"ARCH_SHADOW": "on"}):
            return test(self, *args, **kwargs)

    return wrapper


class EngineTestCase(unittest.TestCase):
    #: Set to "on" in tests that assert Shadow Git snapshots, tags or `fork`.
    shadow = "off"
    #: Test methods that need snapshots already while `setUp` runs.
    shadow_tests: "set[str]" = set()

    def setUp(self) -> None:
        self._old_cwd = os.getcwd()
        self._prev_shadow = os.environ.get("ARCH_SHADOW")
        os.environ["ARCH_SHADOW"] = "on" if self._testMethodName in self.shadow_tests else self.shadow
        self._tmp = tempfile.TemporaryDirectory()
        os.chdir(self._tmp.name)
        arch_cli.op_init("test seed")

    def tearDown(self) -> None:
        os.chdir(self._old_cwd)
        self._tmp.cleanup()
        if self._prev_shadow is None:
            os.environ.pop("ARCH_SHADOW", None)
        else:
            os.environ["ARCH_SHADOW"] = self._prev_shadow

    def collapse(self, node_id: str) -> str:
        return arch_cli.op_collapse(node_id, f"{node_id} done", "spec")


class WalkingSkeletonTest(EngineTestCase):
    def test_spec_over_limit_is_rejected_with_actionable_error(self) -> None:
        """看板右侧只放一句话职责，防止 agent 把整段设计塞进 spec。"""
        long_spec = "把用户上传的小票图片先做透视校正，再切成条带送入 OCR，逐行识别金额、商户与时间，" * 2

        with self.assertRaises(arch_cli.ArchEngineError) as ctx:
            arch_cli.op_collapse("entry_input", label="小票识别", spec=long_spec)

        message = str(ctx.exception)
        self.assertIn("80", message)
        self.assertIn("一句话", message)
        # 拒绝要发生在写盘之前：图必须保持原样。
        graph = json.loads((Path(".arch") / "graph.json").read_text(encoding="utf-8"))
        node = next(item for item in graph["nodes"] if item["id"] == "entry_input")
        self.assertEqual(node["status"], "hole")

    def test_spec_at_limit_is_accepted(self) -> None:
        spec = "识" * 80

        out = arch_cli.op_collapse("entry_input", label="小票识别", spec=spec)

        self.assertIn("entry_input", out)

    def test_not_ready_while_final_output_is_hole(self) -> None:
        self.collapse("entry_input")
        out = self.collapse("core_transform")
        self.assertNotIn("WALKING_SKELETON_READY", out)

    def test_not_ready_while_entry_is_hole(self) -> None:
        self.collapse("core_transform")
        out = self.collapse("final_output")
        self.assertNotIn("WALKING_SKELETON_READY", out)

    def test_ready_when_whole_trunk_is_solid(self) -> None:
        self.collapse("entry_input")
        self.collapse("core_transform")
        out = self.collapse("final_output")
        self.assertIn(
            "[WALKING_SKELETON_READY] 检测到无空洞可运行主干: entry_input -> core_transform -> final_output",
            out,
        )

    def test_fog_branch_does_not_block_skeleton(self) -> None:
        arch_cli.op_add_node("fog_backup", "云端备份", "later", status="fog", after_node="final_output")
        for nid in ("entry_input", "core_transform", "final_output"):
            out = self.collapse(nid)
        self.assertIn("WALKING_SKELETON_READY", out)

    def test_parallel_hole_branch_does_not_block_solid_path(self) -> None:
        # A Fan-out sibling that is still a hole should not hide a finished trunk.
        self.collapse("entry_input")  # stay under MAX_ACTIVE_HOLES before adding
        arch_cli.op_add_node("wav_dump", "? 录音落盘", "tbd", after_node="core_transform")
        for nid in ("core_transform", "final_output"):
            out = self.collapse(nid)
        self.assertIn("entry_input -> core_transform -> final_output", out)


class FocusOrderTest(EngineTestCase):
    def test_focus_picks_most_upstream_hole(self) -> None:
        # Insert a hole between entry and core; it is appended last in the node
        # list but sits upstream of core_transform in the graph.
        self.collapse("entry_input")
        arch_cli.op_add_node("decoder", "? 解码", "tbd", after_node="entry_input", before_node="core_transform")
        out = arch_cli.op_focus()
        self.assertIn('"id": "decoder"', out.split('"focus_node"')[1].split("}")[0])


def _snapshot(graph):
    """Order-insensitive view of the top-level graph for round-trip checks."""
    nodes = sorted((json.dumps(n, sort_keys=True, ensure_ascii=False) for n in graph["nodes"]))
    edges = sorted((e["from"], e["to"], e.get("contract", "")) for e in graph["edges"])
    return nodes, edges


class FoldTest(EngineTestCase):
    """Trunk used below: entry_input -> decoder -> core_transform -> final_output (all solid)."""

    def setUp(self) -> None:
        super().setUp()
        for nid in ("entry_input", "core_transform", "final_output"):
            self.collapse(nid)
        arch_cli.op_add_node(
            "decoder",
            "解码",
            "spec",
            status="solid",
            after_node="entry_input",
            before_node="core_transform",
            contract="Frame",
        )

    def graph(self):
        return arch_cli._load_graph()

    def test_payload_exposes_subsystems_for_the_scope_selector(self) -> None:
        """看板「视图」选择器靠 payload 的 subsystems + children 生成选项。

        这两个字段任一丢了，下拉会静默变空——所以把它钉成数据形状契约。
        """
        from arch_engine.dashboard import build_payload

        arch_cli.op_collapse("core_transform", label="解析", spec="解析输入")
        arch_cli.op_collapse("final_output", label="渲染", spec="渲染结果")
        arch_cli.op_fold(
            ["core_transform", "final_output"], "sub_pipeline", "子系统", "一条子流水线"
        )

        payload = build_payload()

        self.assertIn("sub_pipeline", payload["subsystems"])
        super_node = next(
            item for item in payload["graph"]["nodes"] if item["id"] == "sub_pipeline"
        )
        self.assertTrue(super_node.get("children"), "子系统必须带 children")

    def test_fold_replaces_members_and_keeps_skeleton(self) -> None:
        out = arch_cli.op_fold(["decoder", "core_transform"], "proc", "处理模块", "解码并翻译")
        g = self.graph()
        ids = [n["id"] for n in g["nodes"]]
        self.assertNotIn("decoder", ids)
        self.assertIn("proc", ids)
        self.assertEqual(
            sorted((e["from"], e["to"]) for e in g["edges"]),
            [("entry_input", "proc"), ("proc", "final_output")],
        )
        self.assertIn("entry_input -> proc -> final_output", out)

    def test_unfold_round_trip_is_exact(self) -> None:
        before = _snapshot(self.graph())
        arch_cli.op_fold(["decoder", "core_transform"], "proc", "处理模块", "spec")
        arch_cli.op_unfold("proc")
        self.assertEqual(_snapshot(self.graph()), before)

    def test_nested_fold_round_trip(self) -> None:
        before = _snapshot(self.graph())
        arch_cli.op_fold(["decoder", "core_transform"], "proc", "处理模块", "spec")
        arch_cli.op_fold(["entry_input", "proc"], "front", "前端", "spec")
        with self.assertRaisesRegex(arch_cli.ArchEngineError, "front"):
            arch_cli.op_collapse("decoder", "x", "y")  # points at the outermost container
        arch_cli.op_unfold("front")
        arch_cli.op_unfold("proc")
        self.assertEqual(_snapshot(self.graph()), before)

    def test_rejects_unsettled_nodes(self) -> None:
        arch_cli.op_add_node("idea", "? 想法", "tbd", after_node="final_output")
        with self.assertRaisesRegex(arch_cli.ArchEngineError, "尚未确定"):
            arch_cli.op_fold(["final_output", "idea"], "s", "l", "s")

    def test_rejects_disconnected_members(self) -> None:
        with self.assertRaisesRegex(arch_cli.ArchEngineError, "不连通"):
            arch_cli.op_fold(["entry_input", "final_output"], "s", "l", "s")

    def test_rejects_fold_that_would_create_cycle(self) -> None:
        g = self.graph()
        g["edges"].append({"from": "entry_input", "to": "core_transform", "contract": "skip"})
        arch_cli._save_graph(g)
        # entry -> decoder -> core leaves the set and comes back in.
        with self.assertRaisesRegex(arch_cli.ArchEngineError, "形成环"):
            arch_cli.op_fold(["entry_input", "core_transform"], "s", "l", "s")

    def test_contract_changed_while_folded_is_restored(self) -> None:
        arch_cli.op_fold(["decoder", "core_transform"], "proc", "处理模块", "spec")
        arch_cli.op_collapse("final_output", "输出", "spec", in_contract="Subtitle[]")
        arch_cli.op_unfold("proc")
        edge = next(e for e in self.graph()["edges"] if e["to"] == "final_output")
        self.assertEqual((edge["from"], edge["contract"]), ("core_transform", "Subtitle[]"))

    def test_edge_added_while_folded_attaches_to_unique_exit(self) -> None:
        arch_cli.op_fold(["decoder", "core_transform"], "proc", "处理模块", "spec")
        arch_cli.op_add_node("logger", "日志", "spec", status="solid", after_node="proc")
        arch_cli.op_unfold("proc")
        edges = {(e["from"], e["to"]) for e in self.graph()["edges"]}
        self.assertIn(("core_transform", "logger"), edges)

    def test_ambiguous_new_edge_needs_attach(self) -> None:
        arch_cli.op_add_node("wav", "录音", "spec", status="solid", after_node="core_transform")
        arch_cli.op_fold(["core_transform", "final_output", "wav"], "back", "后端", "spec")
        arch_cli.op_add_node("archive", "归档", "spec", status="solid", after_node="back")
        with self.assertRaisesRegex(arch_cli.ArchEngineError, "attach"):
            arch_cli.op_unfold("back")
        arch_cli.op_unfold("back", {"archive": "wav"})
        edges = {(e["from"], e["to"]) for e in self.graph()["edges"]}
        self.assertIn(("wav", "archive"), edges)

    def test_super_node_blocks_node_level_operations(self) -> None:
        arch_cli.op_fold(["decoder", "core_transform"], "proc", "处理模块", "spec")
        for call in (
            lambda: arch_cli.op_collapse("proc", "x", "y"),
            lambda: arch_cli.op_export_task("proc"),
            lambda: arch_cli.op_reset_node("proc", "why"),
            lambda: arch_cli.op_deactivate_node("proc"),
        ):
            with self.assertRaisesRegex(arch_cli.ArchEngineError, "arch_unfold"):
                call()
        with self.assertRaisesRegex(arch_cli.ArchEngineError, "已折叠在超级节点 'proc'"):
            arch_cli.op_export_task("decoder")

    def test_focus_shows_super_node_compactly(self) -> None:
        arch_cli.op_fold(["decoder", "core_transform"], "proc", "处理模块", "spec")
        out = arch_cli.op_focus("proc")
        self.assertIn('"folded_children"', out)
        self.assertNotIn('"inner_edges"', out)

    def _adjacent_modules_graph(self):
        """entry -> decoder -> core -> final, plus a skip edge decoder -> final."""
        g = self.graph()
        for e in g["edges"]:
            if (e["from"], e["to"]) == ("decoder", "core_transform"):
                e["contract"] = "decoder->core"
        g["edges"].append({"from": "decoder", "to": "final_output", "contract": "decoder->final"})
        arch_cli._save_graph(g)
        return _snapshot(self.graph())

    def _assert_plain_edges(self) -> None:
        for e in self.graph()["edges"]:
            self.assertNotIn("members", e)
            self.assertNotIn("auto_contract", e)

    def test_adjacent_folds_round_trip_in_every_order(self) -> None:
        # Review finding: fold front, fold back, unfold front, unfold back lost
        # decoder -> final and merged its contract into decoder -> core.
        before = self._adjacent_modules_graph()
        orders = [
            (("front", "back"), ("front", "back")),
            (("front", "back"), ("back", "front")),
            (("back", "front"), ("front", "back")),
            (("back", "front"), ("back", "front")),
        ]
        groups = {"front": ["entry_input", "decoder"], "back": ["core_transform", "final_output"]}
        for fold_order, unfold_order in orders:
            with self.subTest(fold=fold_order, unfold=unfold_order):
                for sid in fold_order:
                    arch_cli.op_fold(groups[sid], sid, sid, "spec")
                for sid in unfold_order:
                    arch_cli.op_unfold(sid)
                self.assertEqual(_snapshot(self.graph()), before)
                self._assert_plain_edges()

    def test_contract_edited_between_two_modules_reaches_the_original_edges(self) -> None:
        self._adjacent_modules_graph()
        arch_cli.op_fold(["entry_input", "decoder"], "front", "前端", "spec")
        arch_cli.op_fold(["core_transform", "final_output"], "back", "后端", "spec")
        g = self.graph()
        edge = next(e for e in g["edges"] if (e["from"], e["to"]) == ("front", "back"))
        edge["contract"] = "Frame v2"  # edited while both sides are folded
        arch_cli._save_graph(g)
        arch_cli.op_unfold("front")
        arch_cli.op_unfold("back")
        edges = {(e["from"], e["to"]): e["contract"] for e in self.graph()["edges"]}
        self.assertEqual(edges[("decoder", "core_transform")], "Frame v2")
        self.assertEqual(edges[("decoder", "final_output")], "Frame v2")
        self._assert_plain_edges()

    def test_edge_attached_while_folded_survives_neighbour_folds(self) -> None:
        arch_cli.op_fold(["decoder", "core_transform"], "proc", "处理", "spec")
        arch_cli.op_add_node("logger", "日志", "spec", status="solid", after_node="proc")
        arch_cli.op_add_node("sink", "落盘", "spec", status="solid", after_node="logger")
        arch_cli.op_fold(["logger", "sink"], "obs", "观测", "spec")
        arch_cli.op_unfold("proc")  # logger edge is routed to proc's only exit child
        arch_cli.op_unfold("obs")
        edges = {(e["from"], e["to"]) for e in self.graph()["edges"]}
        self.assertIn(("core_transform", "logger"), edges)
        self.assertIn(("logger", "sink"), edges)
        self._assert_plain_edges()

    def test_focus_hides_edge_bookkeeping(self) -> None:
        arch_cli.op_fold(["decoder", "core_transform"], "proc", "处理模块", "spec")
        out = arch_cli.op_focus("proc")
        self.assertNotIn('"members"', out)
        self.assertNotIn('"auto_contract"', out)

    def test_folding_the_whole_trunk_keeps_the_skeleton(self) -> None:
        # Review finding: folding a finished trunk into one module dropped
        # WALKING_SKELETON_READY although nothing was undecided.
        out = arch_cli.op_fold(["entry_input", "decoder", "core_transform", "final_output"], "all", "全部", "spec")
        self.assertIn("[WALKING_SKELETON_READY] 检测到无空洞可运行主干: all", out)

    def test_whole_trunk_with_a_hole_inside_is_not_a_skeleton(self) -> None:
        g = self.graph()
        g["nodes"].append(
            {
                "id": "gap",
                "label": "? 缺口",
                "status": "hole",
                "type": "port",
                "spec": "",
                "file_path": "",
                "last_tag": "",
            }
        )
        g["edges"].append({"from": "final_output", "to": "gap", "contract": "TBD"})
        arch_cli._save_graph(g)
        arch_cli.op_fold(["entry_input", "decoder", "core_transform", "final_output"], "all", "全部", "spec")
        self.assertIsNone(arch_cli._find_walking_skeleton(self.graph()))

    def _custom_graph(self, solids, holes, edges) -> None:
        def mk(i, st):
            return {"id": i, "label": i, "status": st, "type": "port", "spec": "", "file_path": "", "last_tag": ""}

        g = self.graph()
        g["nodes"] = [mk(i, "solid") for i in solids] + [mk(i, "hole") for i in holes]
        g["edges"] = [{"from": u, "to": v, "contract": "c"} for u, v in edges]
        arch_cli._save_graph(g)

    def test_skeleton_must_get_through_the_module_interior(self) -> None:
        # Review finding: s -> c enters the module at c, but only a -> t leaves
        # it and there is no path c -> a inside, so nothing is runnable.
        self._custom_graph(
            ["s", "a", "c", "t"],
            ["h1", "h2"],
            [("s", "c"), ("h1", "a"), ("a", "c"), ("a", "t"), ("c", "h2")],
        )
        self.assertIsNone(arch_cli._find_walking_skeleton(self.graph()))
        out = arch_cli.op_fold(["a", "c"], "m", "模块", "spec")
        self.assertNotIn("WALKING_SKELETON_READY", out)
        self.assertIsNone(arch_cli._find_walking_skeleton(self.graph()))

    def test_skeleton_through_module_when_interior_connects(self) -> None:
        self._custom_graph(["s", "a", "c", "t"], [], [("s", "a"), ("a", "c"), ("c", "t")])
        arch_cli.op_fold(["a", "c"], "m", "模块", "spec")
        self.assertEqual(arch_cli._find_walking_skeleton(self.graph()), ["s", "m", "t"])
        arch_cli.op_fold(["s", "m"], "outer", "外层", "spec")  # nested fold
        self.assertEqual(arch_cli._find_walking_skeleton(self.graph()), ["outer", "t"])

    def test_ambiguous_attachment_never_reports_a_false_skeleton(self) -> None:
        # Review finding: h2 hangs off a module with two exits; dropping that
        # undecided edge made the module look like a finished trunk.
        self._custom_graph(["a", "b", "c"], ["h1"], [("a", "b"), ("a", "c"), ("c", "h1")])
        arch_cli.op_fold(["a", "b", "c"], "m", "模块", "spec")
        out = arch_cli.op_add_node("h2", "? 待定", "spec", after_node="m")
        self.assertNotIn("WALKING_SKELETON_READY", out)
        # While h2's attachment is undecided the engine stays conservative.
        self.assertIsNone(arch_cli._find_walking_skeleton(self.graph()))
        folded = self.graph()
        arch_cli.op_unfold("m", {"h2": "b"})  # both exits blocked: not ready
        self.assertIsNone(arch_cli._find_walking_skeleton(self.graph()))
        arch_cli._save_graph(folded)
        arch_cli.op_unfold("m", {"h2": "c"})  # a -> b is free: ready
        self.assertEqual(arch_cli._find_walking_skeleton(self.graph()), ["a", "b"])

    def test_bypass_around_deactivated_neighbour_keeps_the_real_child(self) -> None:
        # Review finding: a -> x -> t with x deactivated came back as b -> t.
        self._custom_graph(["a", "b", "x", "t"], ["h"], [("a", "b"), ("a", "x"), ("x", "t"), ("b", "h")])
        arch_cli.op_fold(["a", "b"], "m", "模块", "spec")
        arch_cli.op_deactivate_node("x")
        arch_cli.op_unfold("m")
        edges = {(e["from"], e["to"]) for e in self.graph()["edges"]}
        self.assertIn(("a", "t"), edges)
        self.assertNotIn(("b", "t"), edges)
        self._assert_plain_edges()

    def test_bypass_merges_into_an_existing_module_edge(self) -> None:
        # m already reaches t through b; the bypass through x adds a -> t.
        self._custom_graph(["a", "b", "x", "t"], [], [("a", "b"), ("a", "x"), ("x", "t"), ("b", "t")])
        arch_cli.op_fold(["a", "b"], "m", "模块", "spec")
        arch_cli.op_deactivate_node("x")
        self.assertEqual(sum(1 for e in self.graph()["edges"] if (e["from"], e["to"]) == ("m", "t")), 1)
        arch_cli.op_unfold("m")
        edges = {(e["from"], e["to"]) for e in self.graph()["edges"]}
        self.assertTrue({("a", "t"), ("b", "t")} <= edges)

    def test_super_type_cannot_be_set_by_hand(self) -> None:
        with self.assertRaisesRegex(arch_cli.ArchEngineError, "arch_fold"):
            arch_cli.op_add_node("fake", "假的", "spec", status="solid", node_type="super_node")


class EdgeContractTest(EngineTestCase):
    def edge(self, u: str, v: str) -> dict:
        graph = json.loads(Path(".arch/graph.json").read_text(encoding="utf-8"))
        return next(e for e in graph["edges"] if (e["from"], e["to"]) == (u, v))

    def test_updates_exactly_one_edge(self) -> None:
        arch_cli.op_set_edge_contract("entry_input", "core_transform", "PCM 16k chunk")
        self.assertEqual(self.edge("entry_input", "core_transform")["contract"], "PCM 16k chunk")
        self.assertEqual(self.edge("core_transform", "final_output")["contract"], "TBD")

    def test_same_contract_is_a_no_op(self) -> None:
        arch_cli.op_set_edge_contract("entry_input", "core_transform", "x")
        step = json.loads(Path(".arch/graph.json").read_text(encoding="utf-8"))["step"]
        self.assertIn("已使用该契约", arch_cli.op_set_edge_contract("entry_input", "core_transform", "x"))
        self.assertEqual(json.loads(Path(".arch/graph.json").read_text(encoding="utf-8"))["step"], step)

    def test_missing_edge_is_rejected(self) -> None:
        with self.assertRaisesRegex(arch_cli.ArchEngineError, "找到 0 条"):
            arch_cli.op_set_edge_contract("final_output", "entry_input", "x")


class ExportUiTest(EngineTestCase):
    def export(self) -> str:
        arch_cli.op_export_ui()
        return Path(".arch/dashboard.html").read_text(encoding="utf-8")

    def embedded(self, page: str) -> dict:
        start = page.index('<script id="arch-data" type="application/json">') + len(
            '<script id="arch-data" type="application/json">'
        )
        return json.loads(page[start : page.index("</script>", start)])

    def test_dashboard_is_self_contained(self) -> None:
        page = self.export()
        self.assertNotIn("__ARCH_TITLE__", page)
        self.assertNotIn("__ARCH_DATA__", page)
        self.assertNotIn("__ARCH_LIVE_INJECT__", page)
        self.assertNotRegex(page, r"(src|href)=\"https?://")

    def test_live_globals_survive_placeholder_substitution(self) -> None:
        """占位符替换不能吃掉 JS 里的 window.__ARCH_LIVE__：它曾把脚本变成 window. 。"""
        page = self.export()
        self.assertIn("window.__ARCH_LIVE__", page)
        self.assertIn("function archPoll(", page)

    def test_placeholders_never_collide_with_live_globals(self) -> None:
        """占位符与 window.__ARCH_* 同名时，replace 会把前端脚本一起改坏。"""
        template = (
            Path(__file__).resolve().parents[1] / "scripts" / "arch_engine" / "dashboard_template.html"
        ).read_text(encoding="utf-8")
        placeholders = set(re.findall(r"(?<!window\.)__ARCH_[A-Z_]+__", template))
        live_globals = set(re.findall(r"window\.(__ARCH_[A-Za-z_]+)", template))
        self.assertTrue(placeholders, "模板里应有占位符")
        self.assertFalse(
            placeholders & live_globals,
            f"占位符与 JS 全局变量重名：{sorted(placeholders & live_globals)}",
        )

    def test_node_text_cannot_break_out_of_the_data_script(self) -> None:
        arch_cli.op_collapse("entry_input", "</script><script>alert(1)</script>", "a < b && c")
        page = self.export()
        self.assertNotIn("</script><script>alert(1)", page)
        data = self.embedded(page)
        labels = [n["label"] for n in data["graph"]["nodes"]]
        self.assertIn("</script><script>alert(1)</script>", labels)

    def test_payload_carries_engine_decisions(self) -> None:
        self.collapse("entry_input")
        data = self.embedded(self.export())
        self.assertEqual(data["next_focus"], "core_transform")
        self.assertEqual(data["topo_order"], ["entry_input", "core_transform", "final_output"])
        self.assertIsNone(data["skeleton"])
        self.assertEqual(data["seed"], "test seed")

    def test_viewport_disables_text_selection(self) -> None:
        # Drag-to-pan used to sweep a selection across the stage labels; that
        # selection becomes an HTML5 drag source, so the next pan is taken over
        # by the browser's "search for text" drop action instead of panning.
        page = self.export()
        start = page.index("#viewport {")
        rule = page[start : page.index("}", start)]
        self.assertIn("user-select: none", rule)


# ---------------------------------------------------------------------------
# Typed records, node state and context slicing
# ---------------------------------------------------------------------------

import arch_mcp  # noqa: E402


def _records() -> dict:
    return json.loads(Path(".arch/records.json").read_text(encoding="utf-8"))


def _node(node_id: str) -> dict:
    return arch_cli._find_any_node(arch_cli._load_graph(), node_id)


class NodeStateTest(EngineTestCase):
    def test_old_nodes_get_default_state(self) -> None:
        g = arch_cli._load_graph()
        for n in g["nodes"]:
            for key in ("impl", "verify", "refs"):
                n.pop(key, None)
        g["nodes"][0]["last_tag"] = "node-entry_input-s02"  # committed by an older version
        arch_cli._save_graph(g)
        self.assertEqual(arch_cli._node_state(_node("entry_input"))["impl"], "built")
        state = arch_cli._node_state(_node("core_transform"))
        self.assertEqual(state, {"impl": "planned", "verify": {"level": "none", "date": ""}, "refs": [], "files": []})
        out = arch_cli.op_focus("core_transform")
        self.assertIn('"impl": "planned"', out)
        # 默认值（verify.level == "none"）是噪音，不再出现在切片里；内存状态上面已断言。
        self.assertNotIn('"level": "none"', out)

    def test_set_node_state_records_every_field(self) -> None:
        self.collapse("entry_input")
        out = arch_cli.op_set_node_state(
            "entry_input",
            impl="built",
            verify="device",
            verify_date="2026-11-01",
            refs=["docs/protocol.md#6"],
            add_refs=["analysis/x/case.json#key"],
            file_paths=["src/ble.py", "src/ble_queue.py"],
        )
        self.assertIn("已实现 · 真机实测 2026-11-01", out)
        node = _node("entry_input")
        self.assertEqual(node["impl"], "built")
        self.assertEqual(node["verify"], {"level": "device", "date": "2026-11-01"})
        self.assertEqual(node["refs"], ["docs/protocol.md#6", "analysis/x/case.json#key"])
        self.assertEqual(node["file_path"], ["src/ble.py", "src/ble_queue.py"])
        arch_cli.op_set_node_state("entry_input", drop_refs=["docs/protocol.md#6"], file_paths=["src/ble.py"])
        node = _node("entry_input")
        self.assertEqual(node["refs"], ["analysis/x/case.json#key"])
        self.assertEqual(node["file_path"], "src/ble.py")  # one file keeps the original string form

    def test_verify_defaults_to_today_and_none_clears_date(self) -> None:
        arch_cli.op_set_node_state("entry_input", verify="unit")
        self.assertEqual(_node("entry_input")["verify"]["date"], arch_cli._today())
        arch_cli.op_set_node_state("entry_input", verify="none")
        self.assertEqual(_node("entry_input")["verify"], {"level": "none", "date": ""})

    def test_rejects_bad_values(self) -> None:
        for kwargs, msg in (
            ({"impl": "done"}, "impl"),
            ({"verify": "manual"}, "verify"),
            ({"verify": "unit", "verify_date": "11/01"}, "YYYY-MM-DD"),
            ({"drop_refs": ["nope.md"]}, "不存在"),
        ):
            with self.subTest(kwargs=kwargs), self.assertRaisesRegex(arch_cli.ArchEngineError, msg):
                arch_cli.op_set_node_state("entry_input", **kwargs)

    def test_unchanged_state_does_not_take_a_step(self) -> None:
        arch_cli.op_set_node_state("entry_input", impl="building")
        step = arch_cli._load_graph()["step"]
        self.assertIn("没有变化", arch_cli.op_set_node_state("entry_input", impl="building"))
        self.assertEqual(arch_cli._load_graph()["step"], step)

    def test_folded_child_state_and_module_progress(self) -> None:
        for nid in ("entry_input", "core_transform", "final_output"):
            self.collapse(nid)
        arch_cli.op_fold(["entry_input", "core_transform"], "front", "前端", "spec")
        arch_cli.op_set_node_state("entry_input", impl="built")  # no unfold needed
        with self.assertRaisesRegex(arch_cli.ArchEngineError, "子节点"):
            arch_cli.op_set_node_state("front", impl="built")
        out = arch_cli.op_focus("front")
        self.assertIn('"impl_progress": "1/2 built"', out)
        self.assertIn("entry_input [solid] 已实现", arch_cli.op_status())

    @with_shadow
    def test_commit_node_binds_several_files_and_detects_drift_in_any(self) -> None:
        self.collapse("entry_input")
        Path("a.py").write_text("def a():\n    return 1\n", encoding="utf-8")
        Path("b.py").write_text("def b():\n    return 2\n", encoding="utf-8")
        out = arch_cli.op_commit_node("entry_input", ["a.py", "b.py"])
        self.assertIn("built", out)
        node = _node("entry_input")
        self.assertEqual((node["file_path"], node["impl"]), (["a.py", "b.py"], "built"))
        arch_cli.op_export_task("entry_input")  # clean baseline
        Path("b.py").write_text("def b():\n    return 3\n", encoding="utf-8")
        with self.assertRaisesRegex(arch_cli.ArchEngineError, "ManualDriftError"):
            arch_cli.op_export_task("entry_input")

    def test_reset_node_starts_progress_over(self) -> None:
        self.collapse("entry_input")
        arch_cli.op_set_node_state("entry_input", impl="built", verify="api", refs=["docs/a.md#1"])
        arch_cli.op_reset_node("entry_input", "接口不稳定")
        state = arch_cli._node_state(_node("entry_input"))
        self.assertEqual((state["impl"], state["verify"]["level"], state["refs"]), ("planned", "none", ["docs/a.md#1"]))

    def test_dashboard_shows_progress(self) -> None:
        self.collapse("entry_input")
        arch_cli.op_set_node_state("entry_input", impl="built", verify="device")
        arch_cli.op_open_add("丢包率？", "device_test", "user", scope="entry_input", blocking=True)
        arch_cli.op_export_ui()
        page = Path(".arch/dashboard.html").read_text(encoding="utf-8")
        data = ExportUiTest.embedded(None, page)
        self.assertEqual(data["node_state"]["entry_input"]["impl"], "built")
        self.assertEqual(data["node_state"]["entry_input"]["verify"]["level"], "device")
        self.assertTrue(data["records"]["enabled"])
        self.assertEqual([o["id"] for o in data["records"]["open_items"]], ["OI-01"])
        for snippet in ("impl-pill", "实现与验证", "实现进度"):
            self.assertIn(snippet, page)


class OpenItemsTest(EngineTestCase):
    def test_add_list_resolve(self) -> None:
        out = arch_cli.op_open_add("BLE 实际吞吐？", "device_test", "user", scope=["entry_input"], blocking=True)
        self.assertIn("[OI-01]", out)
        arch_cli.op_open_add("选哪个 ASR 服务", "research", "agent", scope="core_transform")
        item = _records()["open_items"][0]
        self.assertEqual(
            {k: item[k] for k in ("id", "scope", "kind", "owner", "blocking", "status")},
            {
                "id": "OI-01",
                "scope": ["entry_input"],
                "kind": "device_test",
                "owner": "user",
                "blocking": True,
                "status": "open",
            },
        )
        self.assertIn("OI-02", arch_cli.op_open_list(owner="agent"))
        self.assertNotIn("OI-02", arch_cli.op_open_list(blocking_only=True))
        self.assertNotIn("OI-01", arch_cli.op_open_list(node_id="core_transform"))

        out = arch_cli.op_open_resolve("OI-01", "实测 1.2 Mbps", constraint="单路 16k PCM 足够")
        self.assertIn("沉淀为事实", out)
        fact = _records()["facts"][-1]
        self.assertEqual(
            (fact["scope"], fact["source"], fact["text"]), (["entry_input"], "待办项 OI-01", "实测 1.2 Mbps")
        )
        self.assertNotIn("OI-01", arch_cli.op_open_list())
        self.assertIn("已解决", arch_cli.op_open_list(include_resolved=True))
        with self.assertRaisesRegex(arch_cli.ArchEngineError, "已在"):
            arch_cli.op_open_resolve("OI-01", "again")
        md = Path(".arch/open_items.md").read_text(encoding="utf-8")
        self.assertIn(arch_cli.GENERATED_MARKER, md)
        self.assertIn("## 已解决", md)

    def test_stage_scope_matches_nodes_of_that_stage(self) -> None:
        arch_cli.op_collapse("entry_input", "输入", "spec", stage="S1 采集")
        arch_cli.op_open_add("采样率？", "decision", "user", scope="S1 采集")
        self.assertIn("采样率", arch_cli.op_open_list(node_id="entry_input"))
        self.assertIn("采样率", arch_cli.op_focus("entry_input"))

    def test_rejects_bad_input(self) -> None:
        with self.assertRaisesRegex(arch_cli.ArchEngineError, "类型"):
            arch_cli.op_open_add("q", "guess", "user")
        with self.assertRaisesRegex(arch_cli.ArchEngineError, "处理方"):
            arch_cli.op_open_add("q", "research", "bot")
        with self.assertRaisesRegex(arch_cli.ArchEngineError, "未知作用域"):
            arch_cli.op_open_add("q", "research", "user", scope="no_such_node")
        with self.assertRaisesRegex(arch_cli.ArchEngineError, "混用"):
            arch_cli.op_open_add("q", "research", "user", scope=["global", "entry_input"])


class FactsTest(EngineTestCase):
    def test_scope_source_and_date_are_stored(self) -> None:
        arch_cli.op_verify("MTU 185", "分片 ≤ 180", scope="entry_input", source="analysis/mtu/case.json#mtu")
        fact = _records()["facts"][0]
        self.assertEqual(
            (fact["id"], fact["scope"], fact["source"], fact["date"]),
            ("GT-01", ["entry_input"], "analysis/mtu/case.json#mtu", arch_cli._today()),
        )
        md = Path(".arch/ground_truth.md").read_text(encoding="utf-8")
        self.assertTrue(md.startswith(arch_cli.GENERATED_MARKER))
        self.assertIn("## 作用域 · entry_input", md)

    def test_superseded_facts_are_hidden_by_default(self) -> None:
        arch_cli.op_verify("旧板子 2 路 UART", "日志走 RTT", scope="entry_input")
        arch_cli.op_verify("新板子 4 路 UART", "日志走 UART3", supersedes="GT-01")
        facts = _records()["facts"]
        self.assertEqual(facts[1]["scope"], ["entry_input"])  # inherited from GT-01
        self.assertEqual(facts[1]["supersedes"], ["GT-01"])
        focus = arch_cli.op_focus("entry_input")
        self.assertIn("GT-02", focus)
        self.assertNotIn("GT-01]", focus)
        self.assertNotIn("GT-01]", arch_cli.op_facts(node_id="entry_input"))
        self.assertIn("已被 GT-02 取代", arch_cli.op_facts(all_scopes=True, with_superseded=True))
        md = Path(".arch/ground_truth.md").read_text(encoding="utf-8")
        self.assertIn("## 已被取代", md)
        with self.assertRaisesRegex(arch_cli.ArchEngineError, "不存在"):
            arch_cli.op_verify("x", "y", supersedes="GT-99")

    def test_facts_queries(self) -> None:
        arch_cli.op_collapse("entry_input", "输入", "spec", stage="S1")
        arch_cli.op_verify("全局", "约束 G")
        arch_cli.op_verify("阶段事实", "约束 S", scope="S1")
        arch_cli.op_verify("别的节点", "约束 C", scope="core_transform")
        arch_cli.op_reset_node("entry_input", "方案不行")
        by_node = arch_cli.op_facts(node_id="entry_input")
        self.assertIn("阶段事实", by_node)
        self.assertIn("方案不行", by_node)
        self.assertNotIn("别的节点", by_node)
        self.assertNotIn("约束 G", by_node)
        self.assertIn("约束 G", arch_cli.op_facts())
        everything = arch_cli.op_facts(all_scopes=True)
        for text in ("约束 G", "约束 S", "约束 C", "方案不行"):
            self.assertIn(text, everything)

    def test_global_budget_warning(self) -> None:
        self.assertIn("= 40", arch_cli.op_config(global_fact_limit=40))
        out = arch_cli.op_verify("一条很长的全局事实" * 3, "一条很长的全局约束" * 3)
        self.assertIn("GLOBAL_FACTS_OVER_BUDGET", out)
        self.assertIn("GLOBAL_FACTS_OVER_BUDGET", arch_cli.op_focus())
        self.assertIn("GLOBAL_FACTS_OVER_BUDGET", arch_cli.op_status())
        arch_cli.op_rescope("GT-01", ["entry_input"])
        self.assertNotIn("GLOBAL_FACTS_OVER_BUDGET", arch_cli.op_focus())
        self.assertEqual(arch_cli._global_fact_budget(_records())[1], 40)

    def test_rescope_moves_a_fact_out_of_every_focus(self) -> None:
        arch_cli.op_verify("只和输入有关", "约束 X")
        self.assertIn("约束 X", arch_cli.op_focus("final_output"))
        arch_cli.op_rescope("GT-01", "entry_input")
        self.assertNotIn("约束 X", arch_cli.op_focus("final_output"))
        self.assertIn("约束 X", arch_cli.op_focus("entry_input"))
        with self.assertRaisesRegex(arch_cli.ArchEngineError, "只适用于"):
            arch_cli.op_rescope("GY-01", "entry_input")

    def test_hand_edited_md_is_never_overwritten(self) -> None:
        arch_cli.op_verify("a", "b")
        gt = Path(".arch/ground_truth.md")
        gt.write_text(gt.read_text(encoding="utf-8") + "- [GT-02] 手写事实 -> 架构约束：手写约束\n", encoding="utf-8")
        self.assertIn("RECORDS_MD_EDITED", arch_cli.op_focus())
        with self.assertRaisesRegex(arch_cli.ArchEngineError, "migrate-records"):
            arch_cli.op_verify("c", "d")
        self.assertIn("手写约束", gt.read_text(encoding="utf-8"))
        arch_cli.op_migrate_records()
        self.assertEqual([f["constraint"] for f in _records()["facts"]], ["b"])
        self.assertEqual(
            [lg["text"] for lg in _records()["legacy"]], ["- [GT-02] 手写事实 -> 架构约束：手写约束"]
        )  # kept verbatim for the agent
        arch_cli.op_verify("c", "d")  # unblocked
        self.assertIn("记录已是最新", arch_cli.op_migrate_records())


class FocusSliceTest(EngineTestCase):
    def setUp(self) -> None:
        super().setUp()
        for nid in ("entry_input", "core_transform", "final_output"):
            self.collapse(nid)
        arch_cli.op_add_node(
            "decoder", "解码", "spec", status="solid", after_node="entry_input", before_node="core_transform"
        )
        # entry_input -> decoder -> core_transform -> final_output
        arch_cli.op_verify("全局事实", "全局约束")
        arch_cli.op_verify("输入事实", "输入约束", scope="entry_input")
        arch_cli.op_verify("解码事实", "解码约束", scope="decoder")
        arch_cli.op_verify("输出事实", "输出约束", scope="final_output")
        arch_cli.op_open_add("全局卡点", "decision", "user", blocking=True)
        arch_cli.op_open_add("全局闲事", "research", "agent")
        arch_cli.op_open_add("输出问题", "research", "agent", scope="final_output")

    def test_focus_carries_only_related_records(self) -> None:
        out = arch_cli.op_focus("entry_input")
        for text in ("全局约束", "输入约束", "解码约束", "全局卡点"):  # self, neighbour, blocking global
            self.assertIn(text, out)
        for text in ("输出约束", "输出问题", "全局闲事"):
            self.assertNotIn(text, out)
        self.assertIn("另有 1 条节点/阶段事实、2 条待办项 未展开", out)

    def test_graveyard_follows_its_node(self) -> None:
        arch_cli.op_reset_node("final_output", "播放延迟太高")
        self.assertIn("播放延迟太高", arch_cli.op_focus("final_output"))
        self.assertNotIn("播放延迟太高", arch_cli.op_focus("entry_input"))
        self.assertIn("1 条墓志", arch_cli.op_focus("entry_input"))

    def test_focus_on_a_module_includes_its_children(self) -> None:
        arch_cli.op_fold(["decoder", "core_transform"], "proc", "处理", "spec")
        out = arch_cli.op_focus("proc")
        self.assertIn("解码约束", out)  # scoped to a folded child
        self.assertIn("输入约束", out)  # neighbour
        self.assertIn("输出约束", out)  # neighbour

    def test_export_task_carries_only_the_target(self) -> None:
        task = json.loads(arch_cli.op_export_task("entry_input"))
        self.assertEqual(task["global_facts"], ["- [GT-01] 全局事实 -> 架构约束：全局约束"])
        self.assertEqual(len(task["node_facts"]), 1)
        self.assertIn("输入约束", task["node_facts"][0])
        self.assertEqual(len(task["open_items"]), 1)
        self.assertIn("全局卡点", task["open_items"][0])
        self.assertNotIn("global_ground_truth", task)
        self.assertEqual(task["target_node"]["impl"], "planned")


PROTOCOL_MD = """# 协议

## 5 概述
概述正文

## 6. 帧格式
帧头 4 字节

```
## 不是标题
```

### 6.1 帧头
magic 0xA5

## 60 别的章节
不该出现

## 7 Error Codes
E1
"""


class RefSectionTest(EngineTestCase):
    def setUp(self) -> None:
        super().setUp()
        Path("docs").mkdir()
        Path("docs/protocol.md").write_text(PROTOCOL_MD, encoding="utf-8")
        Path("docs/small.md").write_text("# 小文件\n全文\n", encoding="utf-8")
        Path("analysis").mkdir()
        Path("src").mkdir()
        Path("src/main.c").write_text("int main(void) { return 0; }\n", encoding="utf-8")
        Path("analysis/case.json").write_text(json.dumps({"mtu": {"android": 185}}), encoding="utf-8")
        self.collapse("entry_input")

    def test_section_matching(self) -> None:
        section = arch_cli._extract_md_section(PROTOCOL_MD, "6")
        self.assertTrue(section.startswith("## 6. 帧格式"))
        self.assertIn("magic 0xA5", section)  # subsections belong to the section
        self.assertIn("## 不是标题", section)  # code fences are not headings
        self.assertNotIn("不该出现", section)  # 60 is not 6
        self.assertEqual(arch_cli._extract_md_section(PROTOCOL_MD, "6.1"), "### 6.1 帧头\nmagic 0xA5")
        self.assertTrue(arch_cli._extract_md_section(PROTOCOL_MD, "§7").startswith("## 7 Error Codes"))
        self.assertTrue(arch_cli._extract_md_section(PROTOCOL_MD, "7-error-codes").startswith("## 7"))
        self.assertTrue(arch_cli._extract_md_section(PROTOCOL_MD, "帧头").startswith("### 6.1"))
        self.assertIsNone(arch_cli._extract_md_section(PROTOCOL_MD, "9"))

    def test_export_task_inlines_referenced_sections(self) -> None:
        arch_cli.op_set_node_state(
            "entry_input",
            refs=[
                "docs/protocol.md#6",
                "docs/small.md",
                "analysis/case.json#mtu.android",
                "docs/protocol.md#99",
                "docs/missing.md#1",
                "src/main.c",
            ],
        )
        refs = {r["ref"]: r for r in json.loads(arch_cli.op_export_task("entry_input"))["ref_sections"]}
        self.assertIn("帧头 4 字节", refs["docs/protocol.md#6"]["content"])
        self.assertNotIn("概述正文", refs["docs/protocol.md#6"]["content"])
        self.assertIn("全文", refs["docs/small.md"]["content"])
        self.assertEqual(refs["analysis/case.json#mtu.android"]["content"], "185")
        self.assertIn("未找到章节", refs["docs/protocol.md#99"]["error"])
        self.assertIn("不存在", refs["docs/missing.md#1"]["error"])
        self.assertIn("note", refs["src/main.c"])

    def test_large_file_without_anchor_is_not_inlined(self) -> None:
        Path("docs/big.md").write_text("# 大\n" + "x" * (arch_cli.REF_WHOLE_FILE_LIMIT + 10), encoding="utf-8")
        arch_cli.op_set_node_state("entry_input", refs=["docs/big.md"])
        ref = json.loads(arch_cli.op_export_task("entry_input"))["ref_sections"][0]
        self.assertNotIn("content", ref)
        self.assertIn("#章节", ref["note"])


# Shaped like a real project's records before migration: GT entries with and
# without "-> 架构约束", a status table, nested headings, narrative with a code
# fence that looks like list items and headings, and an empty heading.
OLD_GROUND_TRUTH = """# 已验证现实事实与硬约束 (Ground Truth)

- [GT-01] (已验证) 板子只有 2 路 UART -> 架构约束：日志走 RTT
- [GT-02] BLE MTU 185 -> 架构约束：分片 ≤ 180
  补充：Android 12 以下默认 23
- [GT-03] 用户授权按已确认架构开发，不再逐项确认。
- [GT-05] 原生“小雷小雷”连续交互复用本机Agent对话。

## 实现状态

| 模块 | 状态 |
| --- | --- |
| ble | 已实现，未实测 |

## 调查记录
### 2026-10 延迟
先试了 A，指标 X=3.2，

又试了 B，指标 X=2.9。
```text
- 不是条目
# 也不是标题
```
1. 结论：选 B
## 空标题
"""

OLD_GRAVEYARD = """# 踩坑记录

- ❌ [节点 core_transform / 本地 Tesseract / OCR] 废弃原因：识别率不足 70%
- ❌ [节点 entry_input / 经典蓝牙] 废弃原因：iOS 不支持
随手记的一句话
"""

EXPECTED_CHUNKS = [
    ("ground_truth.md", "", "- [GT-01] (已验证) 板子只有 2 路 UART -> 架构约束：日志走 RTT"),
    ("ground_truth.md", "", "- [GT-02] BLE MTU 185 -> 架构约束：分片 ≤ 180\n  补充：Android 12 以下默认 23"),
    ("ground_truth.md", "", "- [GT-03] 用户授权按已确认架构开发，不再逐项确认。"),
    ("ground_truth.md", "", "- [GT-05] 原生“小雷小雷”连续交互复用本机Agent对话。"),
    ("ground_truth.md", "## 实现状态", "| 模块 | 状态 |\n| --- | --- |\n| ble | 已实现，未实测 |"),
    (
        "ground_truth.md",
        "## 调查记录 / ### 2026-10 延迟",
        "先试了 A，指标 X=3.2，\n\n又试了 B，指标 X=2.9。\n```text\n- 不是条目\n# 也不是标题\n```",
    ),
    ("ground_truth.md", "## 调查记录 / ### 2026-10 延迟", "1. 结论：选 B"),
    ("ground_truth.md", "", "## 空标题"),
    ("graveyard.md", "", "- ❌ [节点 core_transform / 本地 Tesseract / OCR] 废弃原因：识别率不足 70%"),
    ("graveyard.md", "", "- ❌ [节点 entry_input / 经典蓝牙] 废弃原因：iOS 不支持"),
    ("graveyard.md", "", "随手记的一句话"),
]


class MigrationTest(EngineTestCase):
    def setUp(self) -> None:
        super().setUp()
        # Turn the fresh project into one written by the previous version.
        Path(".arch/records.json").unlink()
        Path(".arch/open_items.md").unlink()
        Path(".arch/ground_truth.md").write_text(OLD_GROUND_TRUTH, encoding="utf-8")
        Path(".arch/graveyard.md").write_text(OLD_GRAVEYARD, encoding="utf-8")

    def legacy(self) -> list:
        return [(lg["source"], lg["section"], lg["text"]) for lg in _records()["legacy"]]

    def test_unmigrated_project_keeps_working_the_old_way(self) -> None:
        out = arch_cli.op_focus()
        self.assertIn("又试了 B", out)
        self.assertIn("随手记的一句话", out)
        self.assertIn("migrate-records", out)
        self.collapse("entry_input")
        task = json.loads(arch_cli.op_export_task("entry_input"))
        self.assertIn("又试了 B", task["global_ground_truth"])
        self.assertIn("migrate-records", task["records_hint"])
        arch_cli.op_verify("新事实", "新约束")
        self.assertIn("新约束", Path(".arch/ground_truth.md").read_text(encoding="utf-8"))
        self.assertFalse(Path(".arch/records.json").exists())
        for call in (
            lambda: arch_cli.op_open_add("q", "research", "user"),
            lambda: arch_cli.op_facts(),
            lambda: arch_cli.op_graveyard_add("entry_input", "s", "r"),
            lambda: arch_cli.op_verify("x", "y", scope="entry_input"),
        ):
            with self.assertRaisesRegex(arch_cli.ArchEngineError, "migrate-records"):
                call()
        self.assertIn("RECORDS_NOT_MIGRATED", arch_cli.op_status())

    def test_everything_becomes_small_legacy_chunks(self) -> None:
        out = arch_cli.op_migrate_records()
        self.assertIn("原文切为 11 条待处理记录", out)
        self.assertIn("legacy resolve --id LG-xx", out)  # the guide comes with the result
        self.assertIn("--supersedes", out)
        rec = _records()
        self.assertEqual((rec["facts"], rec["graveyard"]), ([], []))  # nothing is interpreted
        self.assertEqual(self.legacy(), EXPECTED_CHUNKS)
        self.assertTrue(all(lg["status"] == "open" for lg in rec["legacy"]))
        self.assertTrue(Path(".arch/ground_truth.md").read_text(encoding="utf-8").startswith(arch_cli.GENERATED_MARKER))

    def test_migration_is_lossless(self) -> None:
        arch_cli.op_migrate_records()
        chunks = _records()["legacy"]
        chunk_lines = Counter(ln for lg in chunks for ln in lg["text"].splitlines() if ln.strip())
        headings = {h for lg in chunks for h in lg["section"].split(" / ") if h}
        original = Counter()
        for text in (OLD_GROUND_TRUTH, OLD_GRAVEYARD):
            in_fence = False
            for line in text.splitlines():
                if line.startswith("```"):
                    in_fence = not in_fence
                if not line.strip() or line.strip() in arch_cli.DEFAULT_TITLES:
                    continue
                if not in_fence and arch_cli.MD_HEADING.match(line) and line in headings:
                    continue  # kept as the section of the chunks below it
                original[line] += 1
        self.assertEqual(chunk_lines, original)

    def test_migration_is_idempotent(self) -> None:
        arch_cli.op_migrate_records()
        before = Path(".arch/records.json").read_text(encoding="utf-8")
        md_before = Path(".arch/ground_truth.md").read_text(encoding="utf-8")
        self.assertIn("记录已是最新", arch_cli.op_migrate_records())
        self.assertEqual(Path(".arch/records.json").read_text(encoding="utf-8"), before)
        self.assertEqual(Path(".arch/ground_truth.md").read_text(encoding="utf-8"), md_before)
        # An old md restored over the generated one imports nothing twice,
        # including chunks that were already handled.
        arch_cli.op_legacy("resolve", "LG-01", "拆为 GT-01")
        Path(".arch/ground_truth.md").write_text(OLD_GROUND_TRUTH, encoding="utf-8")
        out = arch_cli.op_migrate_records()
        self.assertIn("跳过重复 8 条", out)
        self.assertEqual(len(_records()["legacy"]), 11)
        # A line added to the generated md by hand becomes one more chunk.
        gt = Path(".arch/ground_truth.md")
        gt.write_text(gt.read_text(encoding="utf-8") + "- 手写的新条目\n", encoding="utf-8")
        self.assertIn("原文切为 1 条", arch_cli.op_migrate_records())
        self.assertEqual(self.legacy()[-1], ("ground_truth.md", "", "- 手写的新条目"))

    def test_agent_works_through_the_chunks(self) -> None:
        arch_cli.op_migrate_records()
        self.assertIn("[LEGACY_RECORDS] 还有 11 条", arch_cli.op_status())
        self.assertIn("[LEGACY_RECORDS] 还有 11 条", arch_cli.op_focus())
        shown = arch_cli.op_legacy("show")  # next open chunk
        self.assertIn("[LG-01] 来自 ground_truth.md", shown)
        self.assertIn("日志走 RTT", shown)
        self.assertIn("legacy resolve --id LG-01", shown)
        self.assertIn("graveyard add", arch_cli.op_legacy("list"))

        arch_cli.op_verify("板子只有 2 路 UART", "日志走 RTT", scope="entry_input", source="legacy LG-01")
        self.assertIn("剩余待处理 10 条", arch_cli.op_legacy("resolve", "LG-01", "拆为 GT-01"))
        self.assertIn("[LG-02]", arch_cli.op_legacy("show"))
        arch_cli.op_graveyard_add("core_transform", "本地 Tesseract / OCR", "识别率不足 70%")
        arch_cli.op_legacy("resolve", "LG-09", "拆为 GY-01")

        gt = Path(".arch/ground_truth.md").read_text(encoding="utf-8")
        self.assertIn("又试了 B", gt)  # pending text stays visible
        self.assertNotIn("- [GT-01] (已验证)", gt)  # handled chunk leaves the md
        self.assertIn("- [GT-01] 板子只有 2 路 UART -> 架构约束：日志走 RTT", gt)
        self.assertIn("(已验证) 板子只有 2 路 UART", Path(".arch/records.json").read_text(encoding="utf-8"))
        self.assertIn("识别率不足", arch_cli.op_focus("core_transform"))

        for lg in _records()["legacy"]:
            if lg["status"] == "open":
                arch_cli.op_legacy("resolve", lg["id"], "测试：无用")
        self.assertIn("没有待处理", arch_cli.op_legacy("list"))
        self.assertIn("迁移已完成", arch_cli.op_legacy("show"))
        self.assertNotIn("LEGACY_RECORDS", arch_cli.op_status())
        self.assertIn("LG-01", arch_cli.op_legacy("list", include_resolved=True))

    def test_after_migration_focus_slices(self) -> None:
        arch_cli.op_migrate_records()
        out = arch_cli.op_focus("final_output")
        self.assertNotIn("又试了 B", out)  # migrated text is no longer concatenated
        self.assertNotIn("日志走 RTT", out)
        self.assertNotIn("RECORDS_NOT_MIGRATED", out)
        self.assertIn("[LEGACY_RECORDS]", out)

    def test_reinit_over_old_md_does_not_migrate_silently(self) -> None:
        arch_cli.op_init("again")
        self.assertFalse(Path(".arch/records.json").exists())
        self.assertIn("又试了 B", Path(".arch/ground_truth.md").read_text(encoding="utf-8"))


class GraveyardAddTest(EngineTestCase):
    def test_records_without_resetting_the_node(self) -> None:
        self.collapse("entry_input")
        out = arch_cli.op_graveyard_add("entry_input", "经典蓝牙", "iOS 不支持")
        self.assertIn("- ❌ [节点 entry_input / 经典蓝牙] 废弃原因：iOS 不支持", out)
        self.assertEqual(_node("entry_input")["status"], "solid")
        self.assertEqual(_records()["graveyard"][0]["id"], "GY-01")
        self.assertIn("iOS 不支持", Path(".arch/graveyard.md").read_text(encoding="utf-8"))
        with self.assertRaisesRegex(arch_cli.ArchEngineError, "不存在"):
            arch_cli.op_graveyard_add("nope", "s", "r")


class ForkKeepsRecordsTest(EngineTestCase):
    shadow = "on"

    def test_records_survive_fork(self) -> None:
        self.collapse("entry_input")
        arch_cli.op_verify("事实", "约束", scope="entry_input")
        arch_cli.op_open_add("问题", "research", "agent")
        arch_cli.op_fork("arch-step-01")
        rec = _records()
        self.assertEqual([f["id"] for f in rec["facts"]], ["GT-01"])
        self.assertEqual([o["id"] for o in rec["open_items"]], ["OI-01"])
        self.assertEqual(arch_cli._load_graph()["step"], 1)
        self.assertIn("约束", Path(".arch/ground_truth.md").read_text(encoding="utf-8"))

    def test_fork_reports_rewritten_source_files(self) -> None:
        from arch_engine.common import _run_shadow_git

        Path("src").mkdir()
        Path("src/impl.py").write_text("v1", encoding="utf-8")
        arch_cli.op_add_node(
            "impl",
            "impl",
            "spec",
            status="solid",
            after_node="entry_input",
            before_node="final_output",
        )
        arch_cli.op_commit_node("impl", "src/impl.py")
        Path("src/impl.py").write_text("v2", encoding="utf-8")
        arch_cli.op_commit_node("impl", "src/impl.py")
        first = sorted(t for t in _run_shadow_git(["tag"]).stdout.split() if t.startswith("node-impl-"))[0]

        out = arch_cli.op_fork(first)

        # Rolling bound source files back is documented behaviour; silently
        # doing it was the bug.
        self.assertEqual(Path("src/impl.py").read_text(encoding="utf-8"), "v1")
        self.assertIn("源码文件已随图一并回滚", out)
        self.assertIn("  - src/impl.py", out)


class McpToolsTest(EngineTestCase):
    def test_new_tools_are_listed_and_dispatch(self) -> None:
        names = {t["name"] for t in arch_mcp.TOOLS}
        for name in (
            "arch_set_node_state",
            "arch_open",
            "arch_facts",
            "arch_status",
            "arch_graveyard_add",
            "arch_migrate_records",
            "arch_rescope",
            "arch_legacy",
            "arch_config",
        ):
            self.assertIn(name, names)
        arch_mcp._dispatch_tool("arch_set_node_state", {"node_id": "entry_input", "impl": "building"})
        self.assertEqual(_node("entry_input")["impl"], "building")
        arch_mcp._dispatch_tool(
            "arch_open",
            {"action": "add", "question": "q", "kind": "research", "owner": "agent", "scope": ["entry_input"]},
        )
        self.assertIn("OI-01", arch_mcp._dispatch_tool("arch_open", {"action": "list", "node_id": "entry_input"}))
        arch_mcp._dispatch_tool("arch_verify", {"fact": "f", "constraint": "c", "scope": ["entry_input"]})
        self.assertIn("f -> 架构约束：c", arch_mcp._dispatch_tool("arch_facts", {"node_id": "entry_input"}))
        self.assertIn("项目状态", arch_mcp._dispatch_tool("arch_status", {}))
        with self.assertRaisesRegex(arch_cli.ArchEngineError, "file-path"):
            arch_mcp._dispatch_tool("arch_commit_node", {"node_id": "entry_input"})


class SignatureDetectionTest(unittest.TestCase):
    def check(self, line: str) -> bool:
        return bool(arch_cli.SIGNATURE_LINE.match(line))

    def test_detects_declarations_across_languages(self) -> None:
        for line in (
            "+def read(frame):",
            "-    async def read(frame):",
            "+export function encode(x) {",
            "+export default class Router {",
            "+func Encode(b []byte) error {",
            "+pub fn encode(b: &[u8]) -> Vec<u8> {",
            "+pub(crate) struct Frame {",
            "+public interface Port {",
            "+type Frame = { ts: number }",
            # Review finding: exported bindings are public API as well.
            "+export const encode = (value: number) => value",
            "-export const encode = (value: string) => value",
            "+export let handler = async (req) => {",
            "+export default (frame) => frame",
            "+module.exports = { encode }",
            "-export { encode }",
            "+export { decode as encode } from './codec'",
            "+export * from './frames'",
            "+export type { Frame } from './types'",
            "+export = Codec;",
            "+exports.encode = function (v) {",
        ):
            self.assertTrue(self.check(line), line)

    def test_ignores_keywords_inside_ordinary_lines(self) -> None:
        for line in (
            '+    print("def is a keyword")',
            "+    node_type = 'port'",
            "+    # refactor: function signature unchanged",
            "+    return classify(x)",
            "+    const local = (x) => x * 2",
            "+    exportedCount = 3",
        ):
            self.assertFalse(self.check(line), line)


class MultiTopologyTest(EngineTestCase):
    def test_feedback_edge_in_pipeline_preserves_walking_skeleton(self) -> None:
        for nid in ("entry_input", "core_transform", "final_output"):
            self.collapse(nid)
        out = arch_cli.op_connect("final_output", "entry_input", "审批回流", kind="feedback")
        self.assertIn(
            "[WALKING_SKELETON_READY] 检测到无空洞可运行主干: entry_input -> core_transform -> final_output", out
        )
        arch_cli.op_disconnect("final_output", "entry_input")
        edges = {(e["from"], e["to"]) for e in arch_cli._load_graph()["edges"]}
        self.assertNotIn(("final_output", "entry_input"), edges)

    def test_ring_topology_focus_order_and_skeleton(self) -> None:
        out = arch_cli.op_init("Agent 闭环", topology="ring", preset="agent")
        self.assertIn("topology: ring", out)
        # First focus should be the entry anchor `perceive`
        self.assertIn('"id": "perceive"', out.split('"focus_node"')[1].split("}")[0])
        self.collapse("perceive")
        out2 = self.collapse("decide")
        self.assertNotIn("WALKING_SKELETON_READY", out2)
        out3 = self.collapse("act")
        self.assertIn("[WALKING_SKELETON_READY] 检测到无空洞可运行闭环: perceive -> decide -> act -> perceive", out3)

    def test_ring_allows_folding_contiguous_arc_and_unfolds_cleanly(self) -> None:
        arch_cli.op_init("Ring fold", topology="ring")
        for nid in ("perceive", "decide", "act"):
            self.collapse(nid)
        arch_cli.op_add_node("reflect", "反思", "spec", status="solid", after_node="act", before_node="perceive")
        arch_cli.op_set_edge_contract("reflect", "perceive", "记忆回写", kind="feedback")
        # Folding an open arc without explicit --topology must infer `pipeline`,
        # not inherit `ring`, so the parent ring stays WALKING_SKELETON_READY.
        out = arch_cli.op_fold(["perceive", "decide"], "front_loop", "感知决策", "spec")
        self.assertIn("已将 2 个节点折叠为超级节点 'front_loop'", out)
        self.assertIn("topology=pipeline", out)
        self.assertIn("WALKING_SKELETON_READY", out)
        arch_cli.op_unfold("front_loop")
        ids = {n["id"] for n in arch_cli._load_graph()["nodes"]}
        self.assertTrue({"perceive", "decide", "act", "reflect"} <= ids)

    def test_deactivate_preserves_feedback_kind_on_bypass_edge(self) -> None:
        for nid in ("entry_input", "core_transform", "final_output"):
            self.collapse(nid)
        arch_cli.op_connect("final_output", "entry_input", "审批回流", kind="feedback")
        out = arch_cli.op_deactivate_node("final_output", "本轮先不做最终输出")
        bypass = next(
            e for e in arch_cli._load_graph()["edges"] if e["from"] == "core_transform" and e["to"] == "entry_input"
        )
        self.assertEqual(bypass.get("kind"), "feedback")
        self.assertIn(
            "[WALKING_SKELETON_READY] 检测到无空洞可运行主干: entry_input -> core_transform",
            out,
        )

    def test_star_topology_hub_first_focus_and_skeleton(self) -> None:
        out = arch_cli.op_init("事件总线", topology="star", preset="platform")
        self.assertIn("topology: star", out)
        # Focus prioritizes hub first
        self.assertIn('"id": "core_hub"', out.split('"focus_node"')[1].split("}")[0])
        out1 = self.collapse("core_hub")
        self.assertNotIn("WALKING_SKELETON_READY", out1)
        out2 = self.collapse("spoke_a")
        self.assertNotIn("WALKING_SKELETON_READY", out2)
        out3 = self.collapse("spoke_b")
        self.assertIn("[WALKING_SKELETON_READY] 检测到无空洞可运行星形中枢: core_hub <-> [spoke_a, spoke_b]", out3)

    def test_star_hub_deactivate_leaves_placeholder_slot(self) -> None:
        arch_cli.op_init("事件总线", topology="star")
        out = arch_cli.op_deactivate_node("core_hub", "先下线")
        self.assertIn("core_hub_slot", out)
        graph = arch_cli._load_graph()
        slot = next(n for n in graph["nodes"] if n["id"] == "core_hub_slot")
        self.assertEqual((slot["status"], slot["role"]), ("hole", "hub"))
        self.assertEqual(next(n for n in graph["nodes"] if n["id"] == "core_hub")["status"], "fog")
        # The star keeps its shape: every spoke now hangs off the slot.
        self.assertEqual(
            {(e["from"], e["to"], e.get("kind")) for e in graph["edges"]},
            {("core_hub_slot", "spoke_a", "bidirectional"), ("core_hub_slot", "spoke_b", "bidirectional")},
        )
        # The slot is the next hole to settle.
        from arch_engine.graph import _next_focus_hole

        self.assertEqual(_next_focus_hole(graph), "core_hub_slot")

    def test_folding_feedback_arc_and_whole_ring_preserves_readiness(self) -> None:
        # Codex round-3 regression: folding `act,perceive` (feedback-only arc) or
        # folding the entire ring must preserve parent readiness.
        arch_cli.op_init("Ring whole fold", topology="ring")
        for nid in ("perceive", "decide", "act"):
            self.collapse(nid)
        out = arch_cli.op_fold(["act", "perceive"], "wrap", "回流感知", "spec")
        self.assertIn("WALKING_SKELETON_READY", out)
        self.assertEqual(
            arch_cli._find_walking_skeleton(arch_cli._load_graph()),
            ["wrap", "decide", "wrap"],
        )
        # Folding the remaining node together collapses the entire ring into one ready module.
        out2 = arch_cli.op_fold(["wrap", "decide"], "loop_all", "完整闭环", "spec")
        self.assertIn("[WALKING_SKELETON_READY] 检测到无空洞可运行闭环: loop_all", out2)
        self.assertEqual(arch_cli._find_walking_skeleton(arch_cli._load_graph()), ["loop_all"])

    def test_folding_star_pair_and_whole_star_preserves_readiness(self) -> None:
        # Codex round-3 regression: folding `core_hub,spoke_a` (bidirectional pair) or
        # folding the entire star must preserve parent readiness, and resetting hub clears it.
        arch_cli.op_init("Star whole fold", topology="star")
        for nid in ("core_hub", "spoke_a", "spoke_b"):
            self.collapse(nid)
        out = arch_cli.op_fold(["core_hub", "spoke_a"], "core_a", "中枢+A", "spec")
        self.assertIn("WALKING_SKELETON_READY", out)
        self.assertEqual(arch_cli._find_walking_skeleton(arch_cli._load_graph()), ["core_a", "spoke_b"])

        out2 = arch_cli.op_fold(["core_a", "spoke_b"], "bus_all", "完整总线", "spec")
        self.assertIn("[WALKING_SKELETON_READY] 检测到无空洞可运行星形中枢: bus_all", out2)
        self.assertEqual(arch_cli._find_walking_skeleton(arch_cli._load_graph()), ["bus_all"])

        # Resetting hub inside nested fold must immediately clear readiness.
        arch_cli.op_reset_node("core_hub", "重选中枢", scope="core_a")
        self.assertIsNone(arch_cli._find_walking_skeleton(arch_cli._load_graph()))

    def test_promoted_star_spoke_gates_parent_star_readiness(self) -> None:
        # Codex round-4 regression: promoting a star's spoke into another star must
        # keep the spoke gated on its own subsystem readiness (collapsing only its
        # inner hub must NOT prematurely make the parent star ready).
        arch_cli.op_init("Nested star", topology="star")
        for nid in ("core_hub", "spoke_a", "spoke_b"):
            self.collapse(nid)
        arch_cli.op_promote("spoke_a", topology="star")
        arch_cli.op_collapse("spoke_a_hub", "子中枢", "spec", scope="spoke_a")
        self.assertIsNone(arch_cli._find_walking_skeleton(arch_cli._load_graph(), scope="spoke_a"))
        self.assertIsNone(arch_cli._find_walking_skeleton(arch_cli._load_graph()))

        # Once the promoted spoke's own star becomes ready, parent star becomes ready too.
        arch_cli.op_collapse("spoke_a_spoke_a", "子通道A", "spec", scope="spoke_a")
        arch_cli.op_collapse("spoke_a_spoke_b", "子通道B", "spec", scope="spoke_a")
        self.assertEqual(
            arch_cli._find_walking_skeleton(arch_cli._load_graph()),
            ["core_hub", "spoke_a", "spoke_b"],
        )


class SubsystemSuperNodeTest(EngineTestCase):
    def test_promote_creates_isolated_subsystem_with_compositional_skeleton(self) -> None:
        self.collapse("entry_input")
        self.collapse("final_output")
        out = arch_cli.op_promote("core_transform", topology="star", label="路由中枢")
        self.assertIn("升级为 star 子系统", out)
        self.assertIn('"scope": "core_transform"', out)
        self.assertIn('"boundary_in"', out)
        # Parent pipeline MUST NOT report ready while star subsystem still has holes inside
        self.assertIsNone(arch_cli._find_walking_skeleton(arch_cli._load_graph()))

        # Settle all nodes inside the star subsystem using --in scope (without unfolding!)
        arch_cli.op_collapse("core_transform_hub", "中心总线", "spec", scope="core_transform")
        arch_cli.op_collapse("core_transform_spoke_a", "通道A", "spec", scope="core_transform")
        sub_out = arch_cli.op_collapse("core_transform_spoke_b", "通道B", "spec", scope="core_transform")
        self.assertIn("检测到无空洞可运行星形中枢", sub_out)

        # Now parent pipeline skeleton becomes ready through the star subsystem!
        self.assertEqual(
            arch_cli._find_walking_skeleton(arch_cli._load_graph()),
            ["entry_input", "core_transform", "final_output"],
        )
        # Export task inside subsystem carries boundary contracts
        task = json.loads(arch_cli.op_export_task("core_transform_hub", scope="core_transform"))
        self.assertEqual(task["subsystem_scope"], "core_transform")
        self.assertEqual(task["subsystem_topology"], "star")
        self.assertTrue(task["boundary_in_contracts"])
        self.assertTrue(task["boundary_out_contracts"])

    def test_dashboard_embeds_subsystem_topology_and_drilldown_markers(self) -> None:
        self.collapse("entry_input")
        self.collapse("final_output")
        arch_cli.op_promote("core_transform", topology="ring", label="思考环")
        arch_cli.op_export_ui()
        page = Path(".arch/dashboard.html").read_text(encoding="utf-8")
        data = ExportUiTest.embedded(None, page)
        self.assertEqual(data["topology"], "pipeline")
        self.assertEqual(data["subsystems"]["core_transform"]["topology"], "ring")
        self.assertFalse(data["subsystems"]["core_transform"]["ready"])
        self.assertEqual(data["config"]["preset"], "standard")
        for snippet in ("layoutSelect", "进入子系统", "buildStarLayout", "buildRingLayout"):
            self.assertIn(snippet, page)

    def test_folded_star_subsystem_resolves_provenance_and_blocks_premature_skeleton(self) -> None:
        # Codex P1 regression: folding a star inside a pipeline with a 2-node solid prefix
        # must keep parent boundary edges resolved to the atomic subsystem node.
        for nid in ("entry_input", "core_transform", "final_output"):
            self.collapse(nid)
        arch_cli.op_add_node(
            "pre",
            "前置校验",
            "spec",
            status="solid",
            after_node="entry_input",
            before_node="core_transform",
        )
        arch_cli.op_add_node(
            "sp1", "通道1", "spec", status="solid", after_node="core_transform", edge_kind="bidirectional"
        )
        arch_cli.op_add_node(
            "sp2", "通道2", "spec", status="solid", after_node="core_transform", edge_kind="bidirectional"
        )
        arch_cli.op_collapse("core_transform", "中枢", "spec", role="hub")

        arch_cli.op_fold(
            ["core_transform", "sp1", "sp2"],
            "router",
            "星形路由",
            "spec",
            topology="star",
        )
        # Complete pipeline through folded star subsystem stays ready.
        self.assertEqual(
            arch_cli._find_walking_skeleton(arch_cli._load_graph()),
            ["entry_input", "pre", "router", "final_output"],
        )
        # Resetting hub inside `router` makes subsystem unready; parent MUST NOT
        # drop `pre -> router` and falsely report `entry_input -> pre` as ready!
        arch_cli.op_reset_node("core_transform", "重选协议", scope="router")
        self.assertIsNone(arch_cli._find_walking_skeleton(arch_cli._load_graph()))

    def test_edge_kind_edit_on_folded_module_survives_unfold_and_affects_skeleton(self) -> None:
        # Codex P2 regression: editing `kind` on an edge touching a folded module
        # must propagate into `members` provenance so both flattening and unfold keep it.
        for nid in ("entry_input", "core_transform", "final_output"):
            self.collapse(nid)
        arch_cli.op_add_node(
            "decoder",
            "解码",
            "spec",
            status="solid",
            after_node="entry_input",
            before_node="core_transform",
        )
        arch_cli.op_fold(["entry_input", "decoder"], "front", "前端", "spec")
        self.assertEqual(
            arch_cli._find_walking_skeleton(arch_cli._load_graph()),
            ["front", "core_transform", "final_output"],
        )
        arch_cli.op_set_edge_contract("front", "core_transform", "反馈流", kind="feedback")
        # Feedback edge is ignored by pipeline skeleton, so the path no longer crosses into core_transform.
        self.assertEqual(arch_cli._find_walking_skeleton(arch_cli._load_graph()), ["front"])
        arch_cli.op_unfold("front")
        restored = next(
            e for e in arch_cli._load_graph()["edges"] if e["from"] == "decoder" and e["to"] == "core_transform"
        )
        self.assertEqual(restored.get("kind"), "feedback")
        self.assertEqual(restored.get("contract"), "反馈流")

        # Also verify feedback -> primary override on a folded edge survives unfold.
        arch_cli.op_fold(["entry_input", "decoder"], "front2", "前端2", "spec")
        arch_cli.op_set_edge_contract("front2", "core_transform", "主流", kind="primary")
        self.assertEqual(
            arch_cli._find_walking_skeleton(arch_cli._load_graph()),
            ["front2", "core_transform", "final_output"],
        )
        arch_cli.op_unfold("front2")
        restored2 = next(
            e for e in arch_cli._load_graph()["edges"] if e["from"] == "decoder" and e["to"] == "core_transform"
        )
        self.assertNotIn("kind", restored2)

    def test_scoped_fold_and_unfold_remap_subsystem_boundary_ports(self) -> None:
        # Codex round-5 regression: folding/unfolding children inside a promoted
        # subsystem must remap its entry_children / exit_children so unfolding the
        # outer subsystem wires parent edges to existing direct children.
        for nid in ("entry_input", "final_output"):
            self.collapse(nid)
        arch_cli.op_promote("core_transform", topology="pipeline")
        for cid in ("core_transform_in", "core_transform_core", "core_transform_out"):
            arch_cli.op_collapse(cid, cid, "spec", scope="core_transform")

        arch_cli.op_fold(
            ["core_transform_in", "core_transform_core"],
            "front",
            "前段",
            "spec",
            scope="core_transform",
        )
        sub = arch_cli._find_any_node(arch_cli._load_graph(), "core_transform")
        self.assertEqual(sub["entry_children"], ["front"])
        self.assertEqual(sub["exit_children"], ["core_transform_out"])

        # Scoped unfold restores original boundary port IDs.
        arch_cli.op_unfold("front", scope="core_transform")
        sub = arch_cli._find_any_node(arch_cli._load_graph(), "core_transform")
        self.assertEqual(sub["entry_children"], ["core_transform_in"])

        # Re-fold inside subsystem, then unfold outer subsystem: parent edge must target `front`.
        arch_cli.op_fold(
            ["core_transform_in", "core_transform_core"],
            "front",
            "前段",
            "spec",
            scope="core_transform",
        )
        arch_cli.op_unfold("core_transform")
        g = arch_cli._load_graph()
        top_ids = {n["id"] for n in g["nodes"]}
        edges = {(e["from"], e["to"]) for e in g["edges"]}
        self.assertIn("front", top_ids)
        self.assertIn(("entry_input", "front"), edges)
        self.assertIn(("front", "core_transform_out"), edges)
        self.assertEqual(
            arch_cli._find_walking_skeleton(g),
            ["entry_input", "front", "core_transform_out", "final_output"],
        )

    def test_scoped_fold_round_trip_preserves_ring_boundary_port_subsets(self) -> None:
        # Codex round-6 regression: folding and unfolding `act,perceive` inside a
        # promoted ring must restore the exact separate entry & exit ports so a
        # subsequent outer unfold succeeds without ambiguity.
        for nid in ("entry_input", "final_output"):
            self.collapse(nid)
        arch_cli.op_promote("core_transform", topology="ring")
        for cid in ("core_transform_perceive", "core_transform_decide", "core_transform_act"):
            arch_cli.op_collapse(cid, cid, "spec", scope="core_transform")

        arch_cli.op_fold(
            ["core_transform_act", "core_transform_perceive"],
            "wrap",
            "回流入口",
            "spec",
            scope="core_transform",
        )
        arch_cli.op_unfold("wrap", scope="core_transform")
        sub = arch_cli._find_any_node(arch_cli._load_graph(), "core_transform")
        self.assertEqual(sub["entry_children"], ["core_transform_perceive"])
        self.assertEqual(sub["exit_children"], ["core_transform_act"])

        # Outer unfold must now resolve both parent edges unambiguously.
        arch_cli.op_unfold("core_transform")
        edges = {(e["from"], e["to"]) for e in arch_cli._load_graph()["edges"]}
        self.assertIn(("entry_input", "core_transform_perceive"), edges)
        self.assertIn(("core_transform_act", "final_output"), edges)

    def test_dashboard_accepts_single_module_skeleton(self) -> None:
        arch_cli.op_init("Single module star", topology="star")
        for nid in ("core_hub", "spoke_a", "spoke_b"):
            self.collapse(nid)
        arch_cli.op_fold(["core_hub", "spoke_a", "spoke_b"], "all_bus", "完整中枢", "spec")
        arch_cli.op_export_ui()
        page = Path(".arch/dashboard.html").read_text(encoding="utf-8")
        data = ExportUiTest.embedded(None, page)
        self.assertEqual(data["skeleton"], ["all_bus"])
        self.assertNotIn("skeleton.length < 2", page)
        self.assertIn("if (skeleton && !skeleton.length) skeleton = null;", page)


class PresetAndBootstrapTest(EngineTestCase):
    shadow = "on"

    def test_preset_enforces_max_depth_and_feedback_and_survives_fork(self) -> None:
        arch_cli.op_init("lean tool", preset="lean")
        cfg = arch_cli._load_config()
        self.assertEqual((cfg["preset"], cfg["max_depth"], cfg["allow_feedback"]), ("lean", 1, False))
        with self.assertRaisesRegex(arch_cli.ArchEngineError, "allow_feedback=false"):
            arch_cli.op_connect("final_output", "entry_input", "loop", kind="feedback")

        # Promote to depth 1 succeeds; promoting a child to depth 2 hits max_depth=1
        arch_cli.op_promote("core_transform", topology="pipeline")
        with self.assertRaisesRegex(arch_cli.ArchEngineError, "MaxDepthError"):
            arch_cli.op_promote("core_transform_core", topology="ring", scope="core_transform")

        # Raising max_depth via config unblocks depth 2 and survives fork
        arch_cli.op_config(max_depth=2, allow_feedback=True)
        arch_cli.op_promote("core_transform_core", topology="ring", scope="core_transform")
        arch_cli.op_fork("arch-step-01")
        self.assertEqual(arch_cli._load_config()["max_depth"], 2)
        self.assertTrue(arch_cli._load_config()["allow_feedback"])

    def test_chain_length_soft_warning(self) -> None:
        arch_cli.op_config(max_chain_len=3)
        for nid in ("entry_input", "core_transform", "final_output"):
            self.collapse(nid)
        out = arch_cli.op_add_node("extra", "第4节", "spec", status="solid", after_node="final_output")
        self.assertIn("[CHAIN_TOO_LONG]", out)

    def test_shadow_spends_a_bounded_number_of_git_subprocesses(self) -> None:
        """影子快照是每条命令的固定开销，必须守住 git 进程数。

        建库曾用 git init + 3 条 git config，写入用 add(逐文件) + diff +
        commit + rev-parse + tag；每次 git 调用在 Windows 上要 100ms 以上。
        """
        import arch_engine.common as common

        calls = []
        real_run = common._run_shadow_git

        def spy(args, check=True):
            calls.append(list(args))
            return real_run(args, check=check)

        fresh = Path(tempfile.mkdtemp(prefix="arch-shadow-init-"))
        try:
            with mock.patch.object(common, "_run_shadow_git", side_effect=spy), mock.patch.dict(
                os.environ, {"ARCH_SHADOW": "on"}
            ), mock.patch.object(common, "SHADOW_GIT_DIR", fresh / "shadow.git"):
                common._init_shadow_git()
            init_calls = list(calls)
        finally:
            shutil.rmtree(fresh, ignore_errors=True)

        calls.clear()
        with mock.patch.object(common, "_run_shadow_git", side_effect=spy), mock.patch.dict(
            os.environ, {"ARCH_SHADOW": "on"}
        ):
            arch_cli.op_collapse("core_transform", label="算账", spec="按月出报表")

        self.assertEqual(
            [c for c in init_calls if c and c[0] == "init"], [["init", "--quiet"]],
            f"建库应当只开一次 git init，实际：{init_calls}",
        )
        self.assertFalse(
            [c for c in init_calls if "config" in c],
            f"身份改由 -c 传入，不该再写 config：{init_calls}",
        )
        self.assertLessEqual(len(init_calls), 4, f"init 的 git 调用过多：{init_calls}")

        # 状态文件在首次快照后都已进索引，后续写用 `commit -a` 一次完成
        # 「暂存 + 提交」，不再单独起 `git add`。
        self.assertFalse(
            [c for c in calls if c and c[0] == "add"],
            f"已跟踪时应当用 commit -a 合并暂存，不该再单独 add：{calls}",
        )
        commits = [c for c in calls if "commit" in c]
        self.assertEqual(len(commits), 1, f"一次写入应当只有一个 commit：{calls}")
        self.assertIn("-a", commits[0], f"commit 应带 -a 合并暂存：{commits[0]}")
        self.assertFalse(
            [c for c in calls if c and c[0] in {"diff", "rev-parse", "tag", "ls-files"}],
            f"标签直写 ref、HEAD 读文件、索引直接解析，不该再起这些进程：{calls}",
        )
        self.assertLessEqual(len(calls), 1, f"一次写入最多一个 git 进程，实际：{calls}")

    def test_bootstrap_embeds_cli_and_shadow_git_excludes_scripts(self) -> None:
        out = arch_cli.op_bootstrap()
        self.assertIn(".arch/scripts", out)
        embedded_cli = Path(".arch/scripts/arch_cli.py")
        self.assertTrue(embedded_cli.exists())
        self.assertTrue(Path(".arch/scripts/arch_engine/graph.py").exists())
        self.assertTrue(Path(".arch/scripts/VERSION").exists())

        # Make a state commit and fork: Shadow Git must NOT track or roll back .arch/scripts/
        self.collapse("entry_input")
        marker = Path(".arch/scripts/CUSTOM_LOCAL_MARKER")
        marker.write_text("keep-me\n", encoding="utf-8")
        arch_cli.op_fork("arch-step-01")
        self.assertTrue(embedded_cli.exists())
        self.assertTrue(marker.exists())

    def test_shadow_git_uses_non_dot_git_dir_and_migrates_legacy(self) -> None:
        # Issue #4 regression: `.arch/shadow.git` avoids Git 2.34 nested-repo `.arch/.git` bug.
        self.assertTrue(Path(".arch/shadow.git").exists())
        self.assertFalse(Path(".arch/.git").exists())
        self.assertIn("shadow.git/", Path(".arch/.gitignore").read_text(encoding="utf-8"))

        from arch_engine.common import _run_shadow_git

        tracked = set(_run_shadow_git(["ls-files"]).stdout.splitlines())
        self.assertIn(".arch/graph.json", tracked)
        self.assertIn(".arch/config.json", tracked)
        self.assertFalse(any(p.startswith(".arch/shadow.git") for p in tracked))

        # Simulate a legacy project whose shadow repo still lives at `.arch/.git`
        self.collapse("entry_input")
        Path(".arch/shadow.git").rename(Path(".arch/.git"))
        self.assertTrue(Path(".arch/.git").exists())
        arch_cli.op_fork("arch-step-01")
        self.assertTrue(Path(".arch/shadow.git").exists())
        self.assertFalse(Path(".arch/.git").exists())
        self.assertEqual(arch_cli._load_graph()["step"], 1)

    def test_mcp_exposes_and_dispatches_v2_tools(self) -> None:
        names = {t["name"] for t in arch_mcp.TOOLS}
        for name in ("arch_bootstrap", "arch_connect", "arch_disconnect", "arch_promote"):
            self.assertIn(name, names)
        arch_mcp._dispatch_tool("arch_init", {"seed": "star app", "topology": "star", "preset": "platform"})
        arch_mcp._dispatch_tool("arch_promote", {"node_id": "spoke_a", "topology": "ring"})
        res = arch_mcp._dispatch_tool("arch_focus", {"scope": "spoke_a"})
        self.assertIn("topology: ring", res)
        arch_mcp._dispatch_tool("arch_config", {"max_chain_len": 9})
        self.assertEqual(arch_cli._load_config()["max_chain_len"], 9)


class ReviewRegressionTest(EngineTestCase):
    shadow_tests = {"test_fork_with_legacy_tracked_dashboard"}
    """Regressions from the full PR 5 review."""

    def _settle_trunk(self) -> None:
        for nid in ("entry_input", "core_transform", "final_output"):
            self.collapse(nid)

    def test_fold_rejects_new_primary_cycle_despite_feedback_edge(self) -> None:
        self._settle_trunk()
        arch_cli.op_connect("final_output", "entry_input", kind="feedback")
        with self.assertRaises(arch_cli.ArchEngineError):
            arch_cli.op_fold(["entry_input", "final_output"], "ends", "E", "spec")

    def test_config_keeps_legacy_global_fact_limit(self) -> None:
        arch_cli.op_config(global_fact_limit=5000)
        Path(".arch/config.json").unlink()  # project from before config.json existed
        arch_cli.op_config(max_depth=3)
        self.assertEqual(_records()["settings"]["global_fact_char_limit"], 5000)
        self.assertEqual(arch_cli._load_config()["global_fact_char_limit"], 5000)

    def test_nested_scoped_fold_then_unfold_remaps_saved_ports(self) -> None:
        arch_cli.op_config(max_depth=3)
        arch_cli.op_promote("core_transform", topology="pipeline")
        for nid in ("core_transform_in", "core_transform_core", "core_transform_out"):
            arch_cli.op_collapse(nid, nid, "spec", scope="core_transform")
        arch_cli.op_fold(["core_transform_in", "core_transform_core"], "front", "F", "s", scope="core_transform")
        arch_cli.op_fold(["core_transform_in", "core_transform_core"], "inner", "I", "s", scope="front")
        arch_cli.op_unfold("front", scope="core_transform")
        ct = _node("core_transform")
        self.assertEqual(ct["entry_children"], ["inner"])
        arch_cli.op_unfold("core_transform")
        edges = {(e["from"], e["to"]) for e in arch_cli._load_graph()["edges"]}
        self.assertIn(("entry_input", "inner"), edges)

    def test_deactivate_implicit_hub_keeps_edges_on_slot(self) -> None:
        arch_cli.op_init("Star", topology="star")
        graph = arch_cli._load_graph()
        for n in graph["nodes"]:
            n.pop("role", None)
        arch_cli._save_graph(graph)
        arch_cli.op_deactivate_node("core_hub")
        edges = {(e["from"], e["to"]) for e in arch_cli._load_graph()["edges"]}
        self.assertEqual(edges, {("core_hub_slot", "spoke_a"), ("core_hub_slot", "spoke_b")})

    def test_deactivate_over_bridge_limit_slot_keeps_folded_provenance(self) -> None:
        # Fan-in 3 x fan-out 2 = 6 bypass edges > auto_bridge_limit (4): leave a slot.
        for nid in ("entry_input", "core_transform", "final_output"):
            self.collapse(nid)
        for nid in ("src_b", "src_c"):
            arch_cli.op_add_node(nid, nid, "spec", status="solid", before_node="core_transform")
        arch_cli.op_add_node("sink_b", "sink_b", "spec", status="solid", after_node="core_transform")
        arch_cli.op_add_node("sink_c", "sink_c", "spec", status="solid", after_node="sink_b")
        arch_cli.op_fold(["sink_b", "sink_c"], "tail", "T", "spec")
        out = arch_cli.op_deactivate_node("core_transform")
        self.assertIn("core_transform_slot", out)
        graph = arch_cli._load_graph()
        edges = {(e["from"], e["to"]) for e in graph["edges"]}
        self.assertEqual(
            edges,
            {
                ("entry_input", "core_transform_slot"),
                ("src_b", "core_transform_slot"),
                ("src_c", "core_transform_slot"),
                ("core_transform_slot", "final_output"),
                ("core_transform_slot", "tail"),
            },
        )
        # Fold provenance follows the slot, so unfolding restores the edge onto it.
        self.assertNotIn('"core_transform"', json.dumps(graph["edges"]))
        arch_cli.op_unfold("tail")
        edges = {(e["from"], e["to"]) for e in arch_cli._load_graph()["edges"]}
        self.assertIn(("core_transform_slot", "sink_b"), edges)

    def test_deactivate_simple_chain_still_bridges(self) -> None:
        out = arch_cli.op_deactivate_node("core_transform")
        self.assertIn("已自动缝合主干旁路", out)
        edges = {(e["from"], e["to"]) for e in arch_cli._load_graph()["edges"]}
        self.assertEqual(edges, {("entry_input", "final_output")})

    def test_fork_with_legacy_tracked_dashboard(self) -> None:
        from arch_engine.common import _run_shadow_git

        arch_cli.op_export_ui()
        # Pre-whitelist snapshots staged the whole .arch/ dir, dashboard included.
        _run_shadow_git(["add", "-f", ".arch/dashboard.html"])
        _run_shadow_git(["commit", "-m", "legacy"])
        _run_shadow_git(["tag", "-f", "legacy-tag"])
        Path(".arch/dashboard.html").write_text("<!-- v2 -->", encoding="utf-8")
        _run_shadow_git(["add", "-f", ".arch/dashboard.html"])
        _run_shadow_git(["commit", "-m", "legacy2"])
        Path(".arch/dashboard.html").write_text("<!-- newest -->", encoding="utf-8")
        arch_cli.op_fork("legacy-tag")
        self.assertEqual(Path(".arch/dashboard.html").read_text(encoding="utf-8"), "<!-- newest -->")
        self.collapse("entry_input")
        tracked = _run_shadow_git(["ls-files", "--", ".arch"]).stdout.split()
        self.assertNotIn(".arch/dashboard.html", tracked)

    def test_bidirectional_edge_keeps_pipeline_skeleton(self) -> None:
        self._settle_trunk()
        arch_cli.op_set_edge_contract("entry_input", "core_transform", "req/resp", kind="bidirectional")
        self.assertEqual(
            arch_cli._find_walking_skeleton(arch_cli._load_graph()),
            ["entry_input", "core_transform", "final_output"],
        )

    def test_promote_guards_implemented_node_and_moves_kept_files(self) -> None:
        self._settle_trunk()
        Path("impl.py").write_text("x = 1\n", encoding="utf-8")
        arch_cli.op_commit_node("core_transform", "impl.py")
        with self.assertRaises(arch_cli.ArchEngineError):
            arch_cli.op_promote("core_transform")
        arch_cli.op_reset_node("core_transform", "split into a subsystem")
        out = arch_cli.op_promote("core_transform", topology="pipeline")
        self.assertIn("core_transform_core", out)
        ct = _node("core_transform")
        self.assertNotIn("file_path", ct)
        core = next(c for c in ct["children"] if c["id"] == "core_transform_core")
        self.assertEqual(core["file_path"], "impl.py")

    def test_cycle_guard_sees_long_loop_behind_short_feedback(self) -> None:
        from arch_engine.graph import _container_warnings

        arch_cli.op_init("Ring", topology="ring")
        for i in range(4):
            arch_cli.op_add_node(f"step{i}", f"s{i}", "spec", status="solid")
        graph = arch_cli._load_graph()
        chain = ["perceive", "decide", "step0", "step1", "step2", "step3", "act"]
        graph["edges"] = [{"from": a, "to": b, "contract": ""} for a, b in zip(chain, chain[1:])]
        graph["edges"] += [
            {"from": "act", "to": "perceive", "contract": "", "kind": "feedback"},
            {"from": "decide", "to": "perceive", "contract": "", "kind": "feedback"},
        ]
        warnings = _container_warnings(graph, arch_cli._load_config())
        self.assertTrue(any("CYCLE_TOO_LONG" in w for w in warnings), warnings)


def _edge(u: str, v: str, edges=None) -> dict:
    edges = arch_cli._load_graph()["edges"] if edges is None else edges
    return next(e for e in edges if e["from"] == u and e["to"] == v)


class EdgeSpliceTest(EngineTestCase):
    """Inserting a node between two linked nodes splits their edge, keeping it."""

    def test_add_node_into_ring_feedback_keeps_return_kind(self) -> None:
        arch_cli.op_init("Ring", topology="ring")
        arch_cli.op_add_node("verify", "Verify", "spec", status="solid", after_node="act", before_node="perceive")
        self.assertNotIn("kind", _edge("act", "verify"))
        back = _edge("verify", "perceive")
        self.assertEqual(back.get("kind"), "feedback")
        self.assertEqual(back["contract"], "TBD (闭环反馈)")
        self.assertFalse(any(e["from"] == "act" and e["to"] == "perceive" for e in arch_cli._load_graph()["edges"]))

    def test_activate_into_ring_feedback_and_explicit_kind_override(self) -> None:
        arch_cli.op_init("Ring", topology="ring", preset="agent")
        arch_cli.op_config(max_active_holes=9)
        arch_cli.op_add_node("log", "Log", "spec", status="fog")
        arch_cli.op_activate_node("log", after_node="act", before_node="perceive")
        self.assertEqual(_edge("log", "perceive").get("kind"), "feedback")
        self.assertNotIn("kind", _edge("act", "log"))
        arch_cli.op_add_node("trace", "Trace", "spec", status="fog")
        arch_cli.op_activate_node("trace", after_node="perceive", before_node="decide", edge_kind="bidirectional")
        self.assertEqual(_edge("perceive", "trace").get("kind"), "bidirectional")
        self.assertEqual(_edge("trace", "decide").get("kind"), "bidirectional")

    def test_insert_into_reversed_bidirectional_link(self) -> None:
        arch_cli.op_init("Star", topology="star")
        arch_cli.op_add_node("proxy", "Proxy", "spec", status="solid", after_node="spoke_a", before_node="core_hub")
        edges = arch_cli._load_graph()["edges"]
        self.assertEqual(_edge("spoke_a", "proxy", edges).get("kind"), "bidirectional")
        self.assertEqual(_edge("proxy", "core_hub", edges).get("kind"), "bidirectional")
        self.assertFalse(any({e["from"], e["to"]} == {"core_hub", "spoke_a"} for e in edges))

    def test_insert_after_folded_node_keeps_provenance(self) -> None:
        for nid in ("entry_input", "core_transform", "final_output"):
            self.collapse(nid)
        arch_cli.op_fold(["entry_input", "core_transform"], "front", "Front", "spec")
        arch_cli.op_add_node("mid", "Mid", "spec", after_node="front", before_node="final_output")
        arch_cli.op_unfold("front")
        edges = {(e["from"], e["to"]) for e in arch_cli._load_graph()["edges"]}
        self.assertIn(("core_transform", "mid"), edges)
        self.assertIn(("mid", "final_output"), edges)
        self.assertNotIn(("core_transform", "final_output"), edges)


class RingMainLoopTest(EngineTestCase):
    """A ring is ready only when its main loop, not a side retry loop, is solid."""

    def _ring_with_retry(self) -> None:
        arch_cli.op_init("Ring", topology="ring")
        self.collapse("decide")
        self.collapse("act")
        arch_cli.op_connect("act", "decide", kind="feedback")

    def test_retry_loop_is_not_the_main_loop(self) -> None:
        from arch_engine.graph import _find_walking_skeleton

        self._ring_with_retry()
        self.assertIsNone(_find_walking_skeleton(arch_cli._load_graph()))
        out = self.collapse("perceive")
        self.assertIn("perceive -> decide -> act -> perceive", out)

    def test_retry_loop_without_entry_role_uses_largest_loop(self) -> None:
        from arch_engine.graph import _find_walking_skeleton

        self._ring_with_retry()
        graph = arch_cli._load_graph()
        for n in graph["nodes"]:
            n.pop("role", None)
        arch_cli._save_graph(graph)
        self.assertIsNone(_find_walking_skeleton(arch_cli._load_graph()))


class ModeTest(EngineTestCase):
    """basic keeps a project on the minimal pipeline path; advanced unlocks the rest."""

    def _drop_mode_key(self) -> None:
        cfg_path = Path(".arch/config.json")
        raw = json.loads(cfg_path.read_text(encoding="utf-8"))
        raw.pop("mode", None)
        cfg_path.write_text(json.dumps(raw), encoding="utf-8")

    def test_new_project_is_basic_and_gates_advanced_commands(self) -> None:
        from arch_engine.common import _require_command

        self.assertEqual(arch_cli._load_config()["mode"], "basic")
        self.assertIn("mode=basic", arch_cli.op_status())
        with self.assertRaises(arch_cli.ArchEngineError) as ctx:
            _require_command("promote")
        self.assertIn("ADVANCED_MODE_REQUIRED", str(ctx.exception))
        _require_command("collapse")  # basic commands pass
        _require_command("set-node-state")
        out = arch_cli.op_config(mode="advanced")
        self.assertIn("mode = advanced", out)
        _require_command("promote")

    def test_init_with_advanced_topology_or_preset_starts_advanced(self) -> None:
        out = arch_cli.op_init("Ring", topology="ring")
        self.assertIn("[MODE]", out)
        self.assertEqual(arch_cli._load_config()["mode"], "advanced")
        arch_cli.op_init("Platform", preset="platform")
        self.assertEqual(arch_cli._load_config()["mode"], "advanced")
        with self.assertRaises(arch_cli.ArchEngineError):
            arch_cli.op_init("Star", topology="star", mode="basic")
        arch_cli.op_init("Pipe", preset="lean")
        self.assertEqual(arch_cli._load_config()["mode"], "basic")

    def test_config_preset_switch_keeps_or_upgrades_mode(self) -> None:
        out = arch_cli.op_config(preset="agent")
        self.assertIn("已自动切换", out)
        self.assertEqual(arch_cli._load_config()["mode"], "advanced")
        arch_cli.op_config(preset="lean")  # switching preset keeps the mode
        self.assertEqual(arch_cli._load_config()["mode"], "advanced")
        arch_cli.op_config(mode="basic")
        self.assertEqual(arch_cli._load_config()["mode"], "basic")
        with self.assertRaises(arch_cli.ArchEngineError):
            arch_cli.op_config(preset="platform", mode="basic")

    def test_cannot_downgrade_once_advanced_features_are_used(self) -> None:
        arch_cli.op_config(mode="advanced")
        arch_cli.op_promote("core_transform", topology="ring")
        with self.assertRaises(arch_cli.ArchEngineError):
            arch_cli.op_config(mode="basic")

    def test_projects_from_before_modes_are_detected(self) -> None:
        self._drop_mode_key()
        self.assertEqual(arch_cli._load_config()["mode"], "basic")
        arch_cli.op_promote("core_transform", topology="star")
        self._drop_mode_key()
        self.assertEqual(arch_cli._load_config()["mode"], "advanced")

    def test_project_with_unmigrated_records_is_advanced(self) -> None:
        self._drop_mode_key()
        Path(".arch/records.json").unlink()
        self.assertEqual(arch_cli._load_config()["mode"], "advanced")

    def test_mcp_basic_tool_list_and_gate(self) -> None:
        basic = arch_mcp._tools_for_mode("basic")
        names = {t["name"] for t in basic}
        self.assertNotIn("arch_fold", names)
        self.assertNotIn("arch_graveyard_add", names)
        self.assertIn("arch_set_node_state", names)
        self.assertEqual(len(arch_mcp._tools_for_mode("advanced")), len(arch_mcp.TOOLS))
        self.assertTrue(all("scope" not in t["inputSchema"].get("properties", {}) for t in basic))
        self.assertIn(
            "scope", next(t for t in arch_mcp.TOOLS if t["name"] == "arch_focus")["inputSchema"]["properties"]
        )
        with self.assertRaises(arch_cli.ArchEngineError):
            arch_mcp._dispatch_tool("arch_graveyard_add", {"node_id": "entry_input", "scheme": "s", "reason": "r"})
        arch_mcp._dispatch_tool("arch_config", {"mode": "advanced"})
        self.assertIn("arch_fold", {t["name"] for t in arch_mcp._tools_for_mode(arch_cli._load_config()["mode"])})

    def test_basic_fold_warning_mentions_advanced_mode(self) -> None:
        for nid in ("entry_input", "core_transform", "final_output"):
            self.collapse(nid)
        arch_cli.op_config(max_chain_len=2)
        out = arch_cli.op_focus()
        self.assertIn("arch_fold", out)
        self.assertIn("advanced 模式", out)


class InsertWiringGuardTest(EngineTestCase):
    """Found by invariant fuzzing: insert / activate wiring made loops and duplicates."""

    def setUp(self) -> None:
        super().setUp()
        arch_cli.op_config(max_active_holes=9)

    def test_activate_next_to_itself_is_rejected(self) -> None:
        arch_cli.op_add_node("cache", "Cache", "spec", status="fog")
        for kw in ({"after_node": "cache"}, {"before_node": "cache"}):
            with self.assertRaises(arch_cli.ArchEngineError):
                arch_cli.op_activate_node("cache", **kw)
        self.assertEqual(arch_cli._load_graph()["nodes"][-1]["status"], "fog")

    def test_after_equals_before_is_rejected(self) -> None:
        with self.assertRaises(arch_cli.ArchEngineError):
            arch_cli.op_add_node("n", "? N", "tbd", after_node="core_transform", before_node="core_transform")
        self.assertFalse(any(n["id"] == "n" for n in arch_cli._load_graph()["nodes"]))

    def test_activate_fog_branch_keeps_single_edge(self) -> None:
        # A fog branch keeps its edge to the trunk; activating it after the
        # same node must not add a second copy.
        arch_cli.op_add_node("backup", "Backup", "later", status="fog", after_node="final_output")
        arch_cli.op_activate_node("backup", after_node="final_output")
        edges = arch_cli._load_graph()["edges"]
        self.assertEqual(sum(1 for e in edges if (e["from"], e["to"]) == ("final_output", "backup")), 1)

    def test_activate_fog_branch_between_keeps_single_edges(self) -> None:
        arch_cli.op_add_node("tap", "Tap", "later", status="fog", after_node="entry_input")
        arch_cli.op_activate_node("tap", after_node="entry_input", before_node="core_transform")
        edges = arch_cli._load_graph()["edges"]
        pairs = [(e["from"], e["to"]) for e in edges]
        self.assertEqual(pairs.count(("entry_input", "tap")), 1)
        self.assertEqual(pairs.count(("tap", "core_transform")), 1)


class BidirectionalMergeTest(EngineTestCase):
    """A bidirectional link absorbs every other edge between the same pair."""

    def setUp(self) -> None:
        super().setUp()
        arch_cli.op_config(mode="advanced", max_active_holes=9)

    def pair(self, a: str, b: str, scope_edges=None) -> list:
        edges = arch_cli._load_graph()["edges"] if scope_edges is None else scope_edges
        return [e for e in edges if {e["from"], e["to"]} == {a, b}]

    def test_connect_bidirectional_over_reverse_edge_merges(self) -> None:
        out = arch_cli.op_connect("final_output", "core_transform", "sync", kind="bidirectional")
        self.assertIn("并入这条双向连线", out)
        [link] = self.pair("core_transform", "final_output")
        self.assertEqual(link["kind"], "bidirectional")
        flows = {(m["from"], m["to"], m.get("kind", "primary")) for m in link["members"]}
        self.assertEqual(
            flows,
            {
                ("core_transform", "final_output", "primary"),
                ("final_output", "core_transform", "bidirectional"),
            },
        )

    def test_connect_anything_onto_bidirectional_is_rejected(self) -> None:
        arch_cli.op_set_edge_contract("entry_input", "core_transform", "rpc", kind="bidirectional")
        for a, b, k in (
            ("core_transform", "entry_input", "primary"),
            ("core_transform", "entry_input", "bidirectional"),
            ("entry_input", "core_transform", "feedback"),
        ):
            with self.assertRaises(arch_cli.ArchEngineError):
                arch_cli.op_connect(a, b, kind=k)

    def test_set_kind_bidirectional_merges_and_back_splits(self) -> None:
        arch_cli.op_connect("final_output", "core_transform", "fb", kind="feedback")
        arch_cli.op_set_edge_contract("core_transform", "final_output", "sync", kind="bidirectional")
        [link] = self.pair("core_transform", "final_output")
        self.assertEqual(link["kind"], "bidirectional")
        self.assertEqual(len(link["members"]), 2)
        # Turning the merged link one-way again splits it per direction.
        out = arch_cli.op_set_edge_contract("core_transform", "final_output", "data", kind="primary")
        self.assertIn("已按方向拆为", out)
        dirs = {(e["from"], e["to"]) for e in self.pair("core_transform", "final_output")}
        self.assertEqual(dirs, {("core_transform", "final_output"), ("final_output", "core_transform")})

    def test_insert_into_merged_link_keeps_both_flows(self) -> None:
        # Before the merge rule, splitting a pair holding `a -> b` and `a <-> b`
        # kept only one of them (bucketed by endpoints) and silently lost a kind.
        arch_cli.op_connect("final_output", "core_transform", "sync", kind="bidirectional")
        arch_cli.op_add_node(
            "proxy", "Proxy", "spec", status="solid", after_node="core_transform", before_node="final_output"
        )
        g = arch_cli._load_graph()
        for a, b in (("core_transform", "proxy"), ("proxy", "final_output")):
            [half] = self.pair(a, b, g["edges"])
            self.assertEqual(half["kind"], "bidirectional")
            kinds = {m.get("kind", "primary") for m in half["members"]}
            self.assertEqual(kinds, {"primary", "bidirectional"})

    def test_merged_link_keeps_pipeline_skeleton(self) -> None:
        for nid in ("entry_input", "core_transform", "final_output"):
            self.collapse(nid)
        arch_cli.op_connect("final_output", "core_transform", "sync", kind="bidirectional")
        self.assertEqual(
            arch_cli._find_walking_skeleton(arch_cli._load_graph()),
            ["entry_input", "core_transform", "final_output"],
        )

    def test_fold_merges_two_way_boundary_and_unfold_restores(self) -> None:
        for nid in ("entry_input", "core_transform", "final_output"):
            self.collapse(nid)
        arch_cli.op_add_node("mon", "Monitor", "spec", status="solid")
        arch_cli.op_connect("entry_input", "mon", "probe", kind="bidirectional")
        arch_cli.op_connect("mon", "core_transform", "tune")
        before = sorted(
            (e["from"], e["to"], e.get("kind", "primary"), e["contract"]) for e in arch_cli._load_graph()["edges"]
        )
        arch_cli.op_fold(["entry_input", "core_transform"], "front", "前端", "spec")
        [link] = self.pair("mon", "front")
        self.assertEqual(link["kind"], "bidirectional")
        arch_cli.op_unfold("front")
        after = sorted(
            (e["from"], e["to"], e.get("kind", "primary"), e["contract"]) for e in arch_cli._load_graph()["edges"]
        )
        self.assertEqual(after, before)


class McpProtocolTest(unittest.TestCase):
    """stdio JSON-RPC framing: every frame must produce a reply."""

    def _serve(self, lines: str) -> list:
        out = io.StringIO()
        with mock.patch.object(sys, "stdin", io.StringIO(lines)), mock.patch.object(sys, "stdout", out):
            arch_mcp.serve_stdio()
        return [json.loads(raw) for raw in out.getvalue().splitlines() if raw.strip()]

    def test_ping_returns_empty_result(self) -> None:
        [resp] = self._serve('{"jsonrpc":"2.0","id":7,"method":"ping"}\n')
        self.assertEqual(resp["id"], 7)
        self.assertEqual(resp["result"], {})

    def test_cli_flavored_error_gets_a_translation_note(self) -> None:
        text = arch_mcp._mcp_error_text(arch_cli.ArchEngineError("JIT 指令：运行 arch config --max-depth 4。"))

        self.assertIn("MCP", text)
        self.assertIn("max_depth", text)

    def test_error_without_cli_syntax_is_left_alone(self) -> None:
        text = arch_mcp._mcp_error_text(arch_cli.ArchEngineError("节点 'x' 不存在。"))

        self.assertEqual(text, "节点 'x' 不存在。")

    def test_flag_without_the_word_arch_still_gets_the_note(self) -> None:
        # 引擎里有「commit-node 至少需要一个 --file-path」这种不含命令名的提示
        text = arch_mcp._mcp_error_text(arch_cli.ArchEngineError("commit-node 至少需要一个 --file-path。"))

        self.assertIn("MCP", text)

    def test_overlong_frame_is_rejected_and_the_stream_resyncs(self) -> None:
        original = arch_mcp.MAX_FRAME_CHARS
        arch_mcp.MAX_FRAME_CHARS = 64
        try:
            responses = self._serve(
                '{"jsonrpc":"2.0","id":1,"method":"ping","pad":"' + "x" * 200 + '"}\n'
                '{"jsonrpc":"2.0","id":2,"method":"ping"}\n'
            )
        finally:
            arch_mcp.MAX_FRAME_CHARS = original

        self.assertEqual(responses[0]["error"]["code"], -32600)
        self.assertIn("Frame too large", responses[0]["error"]["message"])
        self.assertEqual(responses[1]["result"], {}, "超长帧之后必须能继续服务")

    def test_client_disconnect_exits_without_a_traceback(self) -> None:
        class DeadPipe:
            def write(self, _text: str) -> int:
                raise OSError(22, "Invalid argument")

            def flush(self) -> None:
                raise OSError(22, "Invalid argument")

        with (
            mock.patch.object(sys, "stdin", io.StringIO('{"jsonrpc":"2.0","id":1,"method":"ping"}\n')),
            mock.patch.object(sys, "stdout", DeadPipe()),
        ):
            arch_mcp.serve_stdio()  # 断连不该抛异常

    def test_missing_required_argument_names_tool_and_field(self) -> None:
        [resp] = self._serve(
            '{"jsonrpc":"2.0","id":3,"method":"tools/call",'
            '"params":{"name":"arch_collapse","arguments":{"node_id":"core_transform"}}}\n'
        )

        text = resp["result"]["content"][0]["text"]
        self.assertTrue(resp["result"]["isError"])
        self.assertIn("arch_collapse", text)
        self.assertIn("label", text)
        self.assertNotIn("Internal Error", text, "不该把 KeyError 的内部信息暴露给调用方")

    def test_malformed_frame_answers_with_parse_error(self) -> None:
        responses = self._serve('not json at all\n{"jsonrpc":"2.0","id":9,"method":"ping"}\n')
        self.assertEqual(len(responses), 2)
        self.assertEqual(responses[0]["error"]["code"], -32700)
        self.assertIsNone(responses[0]["id"])
        self.assertEqual(responses[1]["id"], 9)


class AtomicWriteTest(unittest.TestCase):
    """A failed write must leave the previous file intact and no temp litter."""

    def setUp(self) -> None:
        from arch_engine.common import _atomic_write

        self._atomic_write = _atomic_write
        self._tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self._tmp.cleanup)
        self.dir = Path(self._tmp.name)

    def test_failed_replace_keeps_previous_content(self) -> None:
        target = self.dir / "state.json"
        target.write_text("old", encoding="utf-8")
        with mock.patch("os.replace", side_effect=OSError("disk full")):
            with self.assertRaises(OSError):
                self._atomic_write(target, "new")
        self.assertEqual(target.read_text(encoding="utf-8"), "old")
        self.assertEqual([p.name for p in self.dir.iterdir()], ["state.json"])

    def test_successful_write_replaces_content(self) -> None:
        target = self.dir / "nested" / "graph.json"
        self._atomic_write(target, "new")
        self.assertEqual(target.read_text(encoding="utf-8"), "new")
        self.assertEqual([p.name for p in target.parent.iterdir()], ["graph.json"])


class StdioEncodingTest(unittest.TestCase):
    """Engine output must survive a redirected/piped stdout.

    Windows pipes fall back to the ANSI code page (GBK on zh-CN). Graveyard
    entries start with U+274C, so `focus --node` and `graveyard add` used to
    die with UnicodeEncodeError before the caller — usually an agent — saw
    anything. This spawns the real CLI over a byte pipe, which is exactly how
    an agent invokes it.
    """

    CLI = Path(__file__).resolve().parent.parent / "scripts" / "arch_cli.py"

    def setUp(self) -> None:
        self._tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self._tmp.cleanup)
        res = self._run("init", "--seed", "编码回归", "--mode", "advanced")
        self.assertEqual(res.returncode, 0, res.stdout.decode("utf-8", "replace"))

    def _run(self, *args: str) -> "subprocess.CompletedProcess[bytes]":
        env = dict(os.environ)
        # The bug only shows up without these escape hatches.
        env.pop("PYTHONIOENCODING", None)
        env.pop("PYTHONUTF8", None)
        env["ARCH_SHADOW"] = "off"
        return subprocess.run(
            [sys.executable, str(self.CLI), *args],
            cwd=self._tmp.name,
            env=env,
            stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT,
        )

    def test_graveyard_add_survives_byte_pipe(self) -> None:
        res = self._run(
            "graveyard",
            "add",
            "--node",
            "entry_input",
            "--scheme",
            "旧方案",
            "--reason",
            "测试原因",
        )
        self.assertEqual(res.returncode, 0, res.stdout.decode("utf-8", "replace"))

    def test_focus_carries_emoji_through_byte_pipe(self) -> None:
        self._run("collapse", "--node", "entry_input", "--label", "A", "--spec", "s")
        self._run(
            "graveyard",
            "add",
            "--node",
            "entry_input",
            "--scheme",
            "旧方案",
            "--reason",
            "测试原因",
        )
        res = self._run("focus", "--node", "entry_input")
        self.assertEqual(res.returncode, 0, res.stdout.decode("utf-8", "replace"))
        self.assertIn("❌".encode(), res.stdout)


class DoctorTest(EngineTestCase):
    """`arch doctor` is the prerequisite for flipping ARCH_INVARIANTS to strict."""

    def _corrupt_graph(self) -> None:
        path = Path(".arch") / "graph.json"
        graph = json.loads(path.read_text(encoding="utf-8"))
        node_id = graph["nodes"][0]["id"]
        graph["edges"].append({"from": node_id, "to": node_id, "kind": "primary"})
        path.write_text(json.dumps(graph, ensure_ascii=False, indent=2), encoding="utf-8")

    def test_healthy_project_reports_no_violations(self) -> None:
        out = arch_cli.op_doctor()
        self.assertIn("OK：没有发现违规。", out)
        self.assertIn("OK：没有失效作用域。", out)
        self.assertNotIn("[GraphInvariant:", out)

    def test_self_loop_is_reported_with_repair_command_and_file_is_untouched(self) -> None:
        self._corrupt_graph()
        path = Path(".arch") / "graph.json"
        before = path.read_bytes()

        out = arch_cli.op_doctor()

        self.assertIn("[GraphInvariant:I3]", out)
        self.assertIn("arch disconnect", out)
        self.assertEqual(before, path.read_bytes(), "doctor 必须只读")

    def test_warn_mode_is_flagged_as_still_writing_broken_graphs(self) -> None:
        self._corrupt_graph()
        with mock.patch.dict(os.environ, {"ARCH_INVARIANTS": "warn"}):
            out = arch_cli.op_doctor()
        self.assertIn("ARCH_INVARIANTS=warn", out)
        self.assertIn("warn 模式下这些违规仍会被写盘", out)

    def test_foreign_arch_on_path_is_called_out(self) -> None:
        """coreutils / Git for Windows 的 `arch` 同名，误敲会静默成功。"""
        import shutil as shutil_module

        fake = r"C:\Program Files\Git\usr\bin\arch.exe"
        real_which = shutil_module.which
        with mock.patch(
            "arch_engine.views.shutil.which",
            side_effect=lambda name: fake if name == "arch" else real_which(name),
        ):
            out = arch_cli.op_doctor()

        self.assertIn("不是本工具", out)
        self.assertIn("arch-grower", out)

    def test_our_own_launcher_is_not_flagged(self) -> None:
        import shutil as shutil_module

        real_which = shutil_module.which
        with mock.patch(
            "arch_engine.views.shutil.which",
            side_effect=lambda name: "/usr/local/bin/arch-grower" if name == "arch" else real_which(name),
        ):
            out = arch_cli.op_doctor()

        self.assertNotIn("不是本工具", out)

    def test_scope_pointing_at_missing_node_is_reported(self) -> None:
        path = Path(".arch") / "records.json"
        rec = json.loads(path.read_text(encoding="utf-8"))
        rec.setdefault("facts", []).append(
            {
                "id": "GT-999",
                "fact": "孤儿作用域",
                "constraint": "",
                "scope": ["deleted_node"],
                "source": "",
                "date": "2026-01-01",
            }
        )
        path.write_text(json.dumps(rec, ensure_ascii=False, indent=2), encoding="utf-8")

        out = arch_cli.op_doctor()

        self.assertIn("GT-999 → deleted_node", out)
        self.assertIn("arch rescope", out)

    def test_arch_root_pins_project_root_from_another_directory(self) -> None:
        project = os.getcwd()
        cli = str(Path(__file__).resolve().parent.parent / "scripts" / "arch_cli.py")
        env = {k: v for k, v in os.environ.items() if k not in ("PYTHONIOENCODING", "PYTHONUTF8")}
        env["ARCH_ROOT"] = project
        env["ARCH_SHADOW"] = "off"
        with tempfile.TemporaryDirectory() as elsewhere:
            res = subprocess.run(
                [sys.executable, cli, "doctor"],
                cwd=elsewhere,
                capture_output=True,
                env=env,
            )
        self.assertEqual(res.returncode, 0, res.stderr.decode("utf-8", "replace"))
        self.assertIn("arch doctor", res.stdout.decode("utf-8", "replace"))

    def test_mcp_exposes_doctor_in_basic_mode(self) -> None:
        import arch_mcp

        names = [t["name"] for t in arch_mcp._tools_for_mode("basic")]
        self.assertIn("arch_doctor", names)


class ContextBudgetTest(EngineTestCase):
    """focus / export-task must fit a caller's context (roadmap C1 / C2 / C5)."""

    def _add_fog_with_edges(self, count: int) -> None:
        graph = arch_cli._load_graph()
        base = graph["nodes"][0]
        for i in range(count):
            graph["nodes"].append({**base, "id": f"fog_{i:02d}", "status": "fog", "label": f"储备{i}"})
            graph["edges"].append({"from": "entry_input", "to": f"fog_{i:02d}", "contract": "TBD"})
        arch_cli._save_graph(graph)

    def test_fact_budget_counts_the_rendered_line_not_just_the_body(self) -> None:
        from arch_engine.records import _fact_chars, _fact_line

        fact = {
            "id": "GT-01",
            "text": "正文",
            "constraint": "约束",
            "scope": ["global"],
            "source": "证据",
            "date": "2026-01-01",
        }
        old = len(fact["text"]) + len(fact["constraint"])
        self.assertEqual(_fact_chars(fact), len(_fact_line(fact, show_scope=False)))
        self.assertGreater(_fact_chars(fact), old, "id 与来源前缀必须计入预算")

    def test_focus_caps_neighbours_and_fog_then_says_how_to_expand(self) -> None:
        self._add_fog_with_edges(20)

        out = arch_cli.op_focus("entry_input")

        self.assertIn("未列入切片", out)
        self.assertNotIn("fog_15", out)
        full = arch_cli.op_focus("entry_input", full=True)
        self.assertIn("fog_19", full)
        self.assertNotIn("未列入切片", full)

    def test_focus_truncates_past_the_character_budget(self) -> None:
        out = arch_cli.op_focus(budget=250)
        self.assertIn("已按 250 字符预算截断", out)
        self.assertLess(len(out), 700)
        self.assertNotIn("已按 250 字符预算截断", arch_cli.op_focus(full=True))

    def test_global_facts_are_truncated_not_only_warned(self) -> None:
        from arch_engine.records import _read_records, _save_records

        self.collapse("entry_input")
        rec = _read_records()
        rec["settings"]["global_fact_char_limit"] = 200
        for i in range(6):
            rec["facts"].append(
                {
                    "id": f"GT-{i + 1:02d}",
                    "text": "全局事实" * 10,
                    "constraint": "",
                    "scope": ["global"],
                    "source": "",
                    "date": "2026-01-01",
                }
            )
        _save_records(rec)

        self.assertIn("超出预算未显示", arch_cli.op_focus())
        task = json.loads(arch_cli.op_export_task("entry_input"))
        self.assertIn("global_facts_omitted", task, "export-task 必须共用同一预算")

    def test_slice_drops_empty_fields_but_task_card_keeps_them(self) -> None:
        out = arch_cli.op_focus("entry_input")

        for noise in ('"file_path": ""', '"last_tag": ""', '"refs": []'):
            self.assertNotIn(noise, out, f"切片不该输出空字段 {noise}")
        self.assertIn('"id": "entry_input"', out)
        self.assertNotIn('"level": "none"', out)

        self.collapse("entry_input")
        task = arch_cli.op_export_task("entry_input")
        self.assertIn('"file_path": ""', task, "export-task 是给子代理的契约，保持完整形状")

    def test_export_task_caps_total_inlined_ref_content(self) -> None:
        from arch_engine.common import DEFAULT_EXPORT_TASK_CHAR_LIMIT

        self.collapse("entry_input")
        Path("docs").mkdir(exist_ok=True)
        Path("docs/big.md").write_text(
            "# 大文档\n\n## A\n\n" + "甲" * 25000 + "\n\n## B\n\n" + "乙" * 25000,
            encoding="utf-8",
        )
        graph = arch_cli._load_graph()
        node = next(n for n in graph["nodes"] if n["id"] == "entry_input")
        node["refs"] = ["docs/big.md#A", "docs/big.md#B"]
        arch_cli._save_graph(graph)

        task = json.loads(arch_cli.op_export_task("entry_input"))

        self.assertEqual(len(task["ref_sections"]), 2)
        self.assertIn("content", task["ref_sections"][0])
        self.assertIn("未内联", task["ref_sections"][1].get("note", ""))
        self.assertGreaterEqual(task["ref_budget"]["inlined_chars"], 20000)
        self.assertLess(task["ref_budget"]["inlined_chars"], 21000)
        self.assertEqual(task["ref_budget"]["limit"], DEFAULT_EXPORT_TASK_CHAR_LIMIT)

        full = json.loads(arch_cli.op_export_task("entry_input", full=True))
        self.assertIn("content", full["ref_sections"][1])


class CommitNodeFileTest(EngineTestCase):
    """commit-node must not anchor a 'built' node to a file nobody wrote."""

    def test_missing_file_is_refused_and_graph_is_untouched(self) -> None:
        self.collapse("entry_input")
        before = Path(".arch/graph.json").read_bytes()

        with self.assertRaises(arch_cli.ArchEngineError) as ctx:
            arch_cli.op_commit_node("entry_input", "src/does_not_exist.py")

        msg = str(ctx.exception)
        self.assertIn("不存在", msg)
        self.assertIn("does_not_exist.py", msg)
        self.assertEqual(before, Path(".arch/graph.json").read_bytes(), "拒绝时必须不落盘")

    def test_directory_is_refused(self) -> None:
        self.collapse("entry_input")
        Path("src").mkdir()

        with self.assertRaises(arch_cli.ArchEngineError) as ctx:
            arch_cli.op_commit_node("entry_input", "src")

        self.assertIn("目录", str(ctx.exception))

    def test_existing_file_is_accepted(self) -> None:
        self.collapse("entry_input")
        Path("src").mkdir()
        Path("src/impl.py").write_text("x = 1\n", encoding="utf-8")

        out = arch_cli.op_commit_node("entry_input", "src/impl.py")

        self.assertIn("已锚定", out)
        self.assertIn("src/impl.py", out)

    def test_superseded_facts_are_counted_not_silently_dropped(self) -> None:
        from arch_engine.records import _read_records, _save_records

        rec = _read_records()
        rec["facts"].extend(
            [
                {
                    "id": "GT-01",
                    "text": "旧结论",
                    "constraint": "",
                    "detail": "",
                    "scope": ["entry_input"],
                    "source": "",
                    "date": "2026-01-01",
                },
                {
                    "id": "GT-02",
                    "text": "新结论",
                    "constraint": "",
                    "detail": "",
                    "scope": ["entry_input"],
                    "source": "",
                    "date": "2026-01-02",
                    "supersedes": ["GT-01"],
                },
            ]
        )
        _save_records(rec)

        out = arch_cli.op_focus("entry_input")

        self.assertIn("新结论", out)
        self.assertNotIn("旧结论", out)
        self.assertIn("已被取代", out)
        self.assertIn("--with-superseded", out)


class PatchOrphanScopeTest(EngineTestCase):
    """Deleting a node must not silently orphan the records scoped to it."""

    def test_removing_node_reports_records_still_scoped_to_it(self) -> None:
        from arch_engine.records import _read_records, _save_records

        rec = _read_records()
        rec["facts"].append(
            {
                "id": "GT-01",
                "text": "关于核心变换的结论",
                "constraint": "",
                "detail": "",
                "scope": ["core_transform"],
                "source": "",
                "date": "2026-01-01",
            }
        )
        _save_records(rec)

        out = arch_cli.op_patch([{"op": "remove_node", "id": "core_transform"}])

        self.assertIn("作用域仍指向已删除的节点", out)
        self.assertIn("GT-01", out)
        self.assertIn("arch rescope", out)

    def test_removing_unreferenced_node_stays_quiet(self) -> None:
        out = arch_cli.op_patch([{"op": "remove_node", "id": "core_transform"}])
        self.assertNotIn("作用域仍指向已删除的节点", out)


class VersionFlagTest(EngineTestCase):
    def test_version_prints_engine_version_without_touching_the_project(self) -> None:
        cli = str(Path(__file__).resolve().parent.parent / "scripts" / "arch_cli.py")
        before = Path(".arch/graph.json").read_bytes()

        res = subprocess.run([sys.executable, cli, "--version"], capture_output=True)

        self.assertEqual(res.returncode, 0, res.stderr.decode("utf-8", "replace"))
        text = res.stdout.decode("utf-8", "replace")
        self.assertIn("arch-grower", text)
        self.assertIn(arch_cli.ENGINE_VERSION, text)
        self.assertEqual(before, Path(".arch/graph.json").read_bytes())


class HoleCircuitBreakerTest(EngineTestCase):
    """`init` seeds 3 holes, so the cap must leave room for the first add-node."""

    def test_first_add_node_after_init_is_accepted(self) -> None:
        arch_cli.op_add_node("extra", "额外分支", "待定", after_node="entry_input")
        ids = [n["id"] for n in arch_cli._load_graph()["nodes"]]
        self.assertIn("extra", ids)

    def test_circuit_breaker_explains_current_limit_and_how_to_raise(self) -> None:
        arch_cli.op_config(max_active_holes=3)

        with self.assertRaises(arch_cli.ArchEngineError) as ctx:
            arch_cli.op_add_node("extra", "额外分支", "待定")

        msg = str(ctx.exception)
        self.assertIn("当前 3 / 上限 3", msg)
        self.assertIn("preset standard", msg)
        self.assertIn("--max-active-holes", msg)
        self.assertIn("fog", msg)

    def test_fog_nodes_are_never_blocked_by_the_cap(self) -> None:
        arch_cli.op_config(max_active_holes=3)
        arch_cli.op_add_node("idea", "备选想法", "以后再说", status="fog")
        self.assertIn("idea", [n["id"] for n in arch_cli._load_graph()["nodes"]])


class SchemaVersionTest(EngineTestCase):
    """A state file from a newer engine must be refused, never silently rewritten."""

    def test_graph_gets_a_version_on_first_write(self) -> None:
        self.collapse("entry_input")
        raw = json.loads(Path(".arch/graph.json").read_text(encoding="utf-8"))
        self.assertEqual(raw["version"], 1)

    def test_newer_graph_version_is_refused_with_a_clear_message(self) -> None:
        path = Path(".arch/graph.json")
        raw = json.loads(path.read_text(encoding="utf-8"))
        raw["version"] = 99
        path.write_text(json.dumps(raw, ensure_ascii=False), encoding="utf-8")

        with self.assertRaises(arch_cli.ArchEngineError) as ctx:
            arch_cli.op_focus()

        msg = str(ctx.exception)
        self.assertIn("99", msg)
        self.assertIn("高于本引擎支持", msg)
        self.assertIn("bootstrap", msg)

    def test_newer_records_version_is_refused(self) -> None:
        path = Path(".arch/records.json")
        rec = json.loads(path.read_text(encoding="utf-8"))
        rec["version"] = 99
        path.write_text(json.dumps(rec, ensure_ascii=False), encoding="utf-8")

        with self.assertRaises(arch_cli.ArchEngineError) as ctx:
            arch_cli.op_focus()

        self.assertIn("records.json", str(ctx.exception))

    def test_missing_version_is_treated_as_the_earliest_format(self) -> None:
        path = Path(".arch/graph.json")
        raw = json.loads(path.read_text(encoding="utf-8"))
        raw.pop("version", None)
        path.write_text(json.dumps(raw, ensure_ascii=False), encoding="utf-8")

        arch_cli.op_focus()  # 不抛
        self.collapse("entry_input")  # 下一次写入补回版本号
        self.assertEqual(json.loads(path.read_text(encoding="utf-8"))["version"], 1)


class ExportTaskBlockingTest(EngineTestCase):
    """An unsettled requirement must not silently become a delegated task."""

    def _add_open(self, item_id: str, scope: list, blocking: bool) -> None:
        from arch_engine.records import _read_records, _save_records

        rec = _read_records()
        rec["open_items"].append(
            {
                "id": item_id,
                "question": "失败时丢数据还是丢可用性？",
                "kind": "decision",
                "owner": "user",
                "scope": scope,
                "blocking": blocking,
                "status": "open",
                "resolution": "",
                "date": "2026-01-01",
            }
        )
        _save_records(rec)

    def test_node_scoped_blocking_item_refuses_export(self) -> None:
        self.collapse("entry_input")
        self._add_open("OI-01", ["entry_input"], blocking=True)

        with self.assertRaises(arch_cli.ArchEngineError) as ctx:
            arch_cli.op_export_task("entry_input")

        msg = str(ctx.exception)
        self.assertIn("OI-01", msg)
        self.assertIn("--force", msg)
        self.assertIn("arch open resolve", msg)

    def test_force_exports_anyway(self) -> None:
        self.collapse("entry_input")
        self._add_open("OI-01", ["entry_input"], blocking=True)

        task = json.loads(arch_cli.op_export_task("entry_input", force=True))

        self.assertEqual(task["target_node"]["id"], "entry_input")

    def test_non_blocking_item_does_not_refuse(self) -> None:
        self.collapse("entry_input")
        self._add_open("OI-01", ["entry_input"], blocking=False)

        task = json.loads(arch_cli.op_export_task("entry_input"))

        self.assertEqual(task["target_node"]["id"], "entry_input")

    def test_global_blocker_does_not_refuse_but_reaches_the_card(self) -> None:
        self.collapse("entry_input")
        self._add_open("OI-09", ["global"], blocking=True)

        task = json.loads(arch_cli.op_export_task("entry_input"))

        self.assertIn("blocking_globals", task, "全局阻塞不拦截，但必须让 worker 看见")
        self.assertTrue(any("OI-09" in line for line in task["blocking_globals"]))


def _tool_branches(tree: "ast.Module"):
    """Yield (tool_name, body) for each `if name == "<tool>":` branch in the dispatcher."""
    for node in ast.walk(tree):
        if not isinstance(node, ast.If):
            continue
        cond = node.test
        if not (isinstance(cond, ast.Compare) and len(cond.ops) == 1 and isinstance(cond.ops[0], ast.Eq)):
            continue
        left, right = cond.left, cond.comparators[0]
        if (
            isinstance(left, ast.Name)
            and left.id == "name"
            and isinstance(right, ast.Constant)
            and isinstance(right.value, str)
        ):
            yield right.value, node.body  # 只看本分支；elif 是独立的 If 节点


def _tool_arg_usage(tree: "ast.Module") -> dict:
    """Per tool branch, the argument keys read as `args["key"]`."""
    usage: dict = {}
    for tool, body in _tool_branches(tree):
        keys = usage.setdefault(tool, set())
        for stmt in body:
            for sub in ast.walk(stmt):
                if (
                    isinstance(sub, ast.Subscript)
                    and isinstance(sub.value, ast.Name)
                    and sub.value.id == "args"
                    and isinstance(sub.slice, ast.Constant)
                    and isinstance(sub.slice.value, str)
                ):
                    keys.add(sub.slice.value)
    return usage


def _tool_defaulted_args(tree: "ast.Module") -> dict:
    """Per tool branch, the argument keys read as `args.get("key", <default>)`."""
    out: dict = {}
    for tool, body in _tool_branches(tree):
        keys = out.setdefault(tool, set())
        for stmt in body:
            for sub in ast.walk(stmt):
                if (
                    isinstance(sub, ast.Call)
                    and isinstance(sub.func, ast.Attribute)
                    and sub.func.attr == "get"
                    and isinstance(sub.func.value, ast.Name)
                    and sub.func.value.id == "args"
                    and len(sub.args) > 1
                    and isinstance(sub.args[0], ast.Constant)
                    and isinstance(sub.args[0].value, str)
                ):
                    keys.add(sub.args[0].value)
    return out


class RequiredArgsDeclarationTest(unittest.TestCase):
    """`inputSchema.required` must agree with what the dispatcher actually does.

    两个方向都会伤到调用方：声明少了，预校验放行后派发抛 KeyError，报错退化成
    `Internal Error`；声明多了，客户端被迫传一个引擎本来就有默认值的字段。
    """

    def test_declarations_match_the_dispatcher(self) -> None:
        tree = ast.parse(Path("scripts/arch_mcp.py").read_text(encoding="utf-8"))
        usage = _tool_arg_usage(tree)
        defaulted = _tool_defaulted_args(tree)

        problems = []
        for tool in sorted(usage):
            spec = arch_mcp._tool_spec(tool)
            if spec is None:
                continue
            declared = set((spec.get("inputSchema") or {}).get("required") or [])
            missing = sorted(usage[tool] - declared)
            over = sorted(declared & defaulted.get(tool, set()) - usage[tool])
            if missing:
                problems.append(f"{tool}: {', '.join(missing)} 被读取但未声明为必填")
            if over:
                problems.append(f"{tool}: {', '.join(over)} 声明为必填但派发有默认值")

        self.assertEqual(problems, [], "\n" + "\n".join(problems))


class RecordsCrashRecoveryTest(EngineTestCase):
    """中断点矩阵：_save_records 共 5 次原子写（json→3×md→json），断在哪都要能恢复。"""

    WRITE_COUNT = 5

    def _reset_project(self) -> None:
        import shutil

        shutil.rmtree(".arch", ignore_errors=True)
        arch_cli.op_init("test seed")

    def _break_at(self, n: int):
        import arch_engine.records as recmod

        real = recmod._atomic_write
        calls: list = []

        def flaky(path, text):
            calls.append(str(path))
            if len(calls) == n:
                raise OSError("模拟断电")
            return real(path, text)

        return mock.patch.object(recmod, "_atomic_write", side_effect=flaky)

    def _assert_consistent(self) -> None:
        from arch_engine.records import (
            _md_digest,
            _pending_md_edits,
            _read_records,
            _rendered_files,
        )

        rec = _read_records()
        self.assertEqual(_pending_md_edits(rec), [], "修复后不应再有未决手改")
        for path, text in _rendered_files(rec).items():
            self.assertTrue(path.exists(), f"{path.name} 缺失")
            self.assertEqual(path.read_text(encoding="utf-8"), text, f"{path.name} 与渲染不一致")
            self.assertEqual((rec.get("rendered") or {}).get(path.name), _md_digest(text))

    def test_any_single_crash_point_recovers_on_next_write(self) -> None:
        for n in range(1, self.WRITE_COUNT + 1):
            with self.subTest(crash_at=n):
                self._reset_project()
                with self._break_at(n):
                    with self.assertRaises(OSError):
                        arch_cli.op_open_add(f"崩溃点{n}？", "research", "agent")
                # 下一次写入必须成功，且 md 与 json 完全一致
                arch_cli.op_open_add("恢复后写入", "research", "agent")
                self._assert_consistent()

    def test_hand_edit_is_still_refused(self) -> None:
        arch_cli.op_open_add("基线问题", "research", "agent")
        gt = Path(".arch/ground_truth.md")
        gt.write_text(gt.read_text(encoding="utf-8") + "\n手改一行\n", encoding="utf-8")

        with self.assertRaises(arch_cli.ArchEngineError) as ctx:
            arch_cli.op_open_add("另一个问题", "research", "agent")
        self.assertIn("手改", str(ctx.exception))

    def test_legacy_project_without_digests_keeps_old_behaviour(self) -> None:
        arch_cli.op_open_add("基线问题", "research", "agent")
        rec_path = Path(".arch/records.json")
        rec = json.loads(rec_path.read_text(encoding="utf-8"))
        rec.pop("rendered", None)
        rec_path.write_text(json.dumps(rec, ensure_ascii=False, indent=2), encoding="utf-8")
        gt = Path(".arch/ground_truth.md")
        gt.write_text(gt.read_text(encoding="utf-8") + "\n手改一行\n", encoding="utf-8")

        with self.assertRaises(arch_cli.ArchEngineError):
            arch_cli.op_open_add("另一个问题", "research", "agent")

    def test_digests_appear_after_a_normal_write(self) -> None:
        from arch_engine.records import _md_digest, _read_records, _rendered_files

        arch_cli.op_open_add("基线问题", "research", "agent")
        rec = _read_records()
        self.assertEqual(
            rec["rendered"],
            {p.name: _md_digest(t) for p, t in _rendered_files(rec).items()},
        )


class FocusPayloadRedundancyTest(EngineTestCase):
    """表头已经给出 topology 时，切片里再写一遍是纯重复。"""

    def test_slice_does_not_repeat_the_topology_field(self) -> None:
        out = arch_cli.op_focus()

        self.assertNotIn('"topology"', out, "topology 由表头负责，切片不该再带一份")


class FuzzScriptHygieneTest(unittest.TestCase):
    """tests/fuzz_ops.py 是脚本，不是测试模块：导入不能跑 fuzz，缺参不能抛 IndexError。"""

    def test_importing_fuzz_ops_does_not_run_it(self) -> None:
        proc = subprocess.run(
            [sys.executable, "-c", "import sys; sys.path.insert(0, 'tests'); import fuzz_ops; print('ok')"],
            capture_output=True,
            text=True,
            encoding="utf-8",
            timeout=120,
        )

        self.assertEqual(proc.returncode, 0, proc.stderr[:400])
        self.assertEqual(proc.stdout.strip(), "ok", "导入不应产生任何输出")

    def test_missing_arguments_print_usage_instead_of_crashing(self) -> None:
        proc = subprocess.run(
            [sys.executable, "tests/fuzz_ops.py"],
            capture_output=True,
            text=True,
            encoding="utf-8",
            timeout=120,
        )

        self.assertIn("用法", proc.stdout + proc.stderr)
        self.assertNotIn("IndexError", proc.stderr)


class DocsCommandSurfaceTest(unittest.TestCase):
    """文档提到的 arch 命令必须真实存在——命令面漂移是这类项目最容易老化的地方。"""

    ALLOWED = {"grower"}

    def _cli_commands(self) -> set:
        proc = subprocess.run(
            [sys.executable, "scripts/arch_cli.py", "--help"],
            capture_output=True,
            text=True,
            encoding="utf-8",
            timeout=120,
        )
        match = re.search(r"positional arguments:\s*\n\s*\{([^}]+)\}", proc.stdout)
        self.assertIsNotNone(match, proc.stdout[:400])
        return {name.strip() for name in match.group(1).split(",")}

    def test_every_documented_command_exists(self) -> None:
        commands = self._cli_commands()
        self.assertGreater(len(commands), 10, "命令面解析失败会让这条测试变成空转")

        problems = []
        docs = ["SKILL.md", "README.md", *sorted(str(p) for p in Path("references").glob("*.md"))]
        for doc in docs:
            path = Path(doc)
            if not path.exists():
                continue
            for match in re.finditer(r"\barch ([a-z][a-z0-9-]+)", path.read_text(encoding="utf-8")):
                name = match.group(1)
                if name not in commands and name not in self.ALLOWED:
                    problems.append(f"{doc}: 文档提到 `arch {name}`，但 CLI 没有这个命令")

        self.assertEqual(problems, [], "\n".join(problems))


class ConcurrentWriteTest(EngineTestCase):
    """乐观锁：基于过期快照的写入必须被拒绝，除非显式强制。"""

    def test_write_increments_rev(self) -> None:
        from arch_engine.common import _load_graph

        before = _load_graph().get("rev", 0)
        arch_cli.op_collapse("entry_input", "拍照上传", "上传小票")
        self.assertEqual(_load_graph().get("rev"), before + 1)

    def test_stale_write_is_rejected(self) -> None:
        from arch_engine.common import ArchEngineError, _load_graph, _write_graph

        stale = _load_graph()
        stale["_expected_rev"] = 0  # 伪造：读完之后别人已经写过（init 后磁盘 rev 为 1）
        with self.assertRaises(ArchEngineError) as ctx:
            _write_graph(stale)
        self.assertIn("图已被其他进程修改", str(ctx.exception))

    def test_force_env_overrides_conflict(self) -> None:
        from arch_engine.common import _load_graph, _write_graph

        stale = _load_graph()
        stale["_expected_rev"] = 0
        stale["nodes"][0]["label"] = "强制改名"
        os.environ["ARCH_FORCE_WRITE"] = "1"
        try:
            _write_graph(stale)
        finally:
            os.environ.pop("ARCH_FORCE_WRITE", None)
        self.assertEqual(_load_graph()["nodes"][0]["label"], "强制改名")

    def test_two_transactions_detect_conflict(self) -> None:
        from arch_engine.common import ArchEngineError
        from arch_engine.kernel import GraphTx

        first = GraphTx()
        second = GraphTx()  # 与 first 读到同一个 rev
        first.graph["nodes"][0]["label"] = "先写者"
        first.commit("test", "先写者提交")
        second.graph["nodes"][0]["label"] = "后写者"
        with self.assertRaises(ArchEngineError):
            second.commit("test", "后写者提交")


class ReceiptTest(EngineTestCase):
    """执行回执：证据不符整体拒收，通过后才写状态。"""

    def _files(self) -> None:
        Path("src").mkdir()
        Path("src/ocr.py").write_text("value = 1\n", encoding="utf-8")
        Path("tests").mkdir()
        Path("tests/test_ocr.py").write_text("def test_cloud_fallback():\n    assert True\n", encoding="utf-8")

    def _impl(self, node: str = "core_transform") -> str:
        graph = json.loads(Path(".arch/graph.json").read_text(encoding="utf-8"))
        for item in graph["nodes"]:
            if item["id"] == node:
                return item.get("impl") or ""
        raise AssertionError(f"node {node} missing")

    def test_bad_evidence_is_rejected_whole(self) -> None:
        self._files()
        before = self._impl()
        out = arch_cli.op_apply_receipt(
            {
                "node": "core_transform",
                "impl": "built",
                "files": ["src/nope.py"],
                "tests": ["tests/test_ocr.py::test_missing"],
            }
        )
        self.assertIn("回执被拒", out)
        self.assertIn("src/nope.py", out)
        self.assertIn("test_missing", out)
        self.assertEqual(self._impl(), before)

    def test_good_receipt_applies_state(self) -> None:
        self._files()
        out = arch_cli.op_apply_receipt(
            {
                "node": "core_transform",
                "impl": "built",
                "verify": "unit",
                "files": ["src/ocr.py"],
                "tests": ["tests/test_ocr.py::test_cloud_fallback"],
            }
        )
        self.assertIn("已更新节点", out)
        self.assertEqual(self._impl(), "built")
        graph = json.loads(Path(".arch/graph.json").read_text(encoding="utf-8"))
        node = next(item for item in graph["nodes"] if item["id"] == "core_transform")
        self.assertIn("test:tests/test_ocr.py::test_cloud_fallback", node.get("refs") or [])
        self.assertNotIn("[D2 漂移]", arch_cli.op_doctor())

    def test_receipt_accepts_class_prefixed_test_name(self) -> None:
        Path("src").mkdir()
        Path("src/ocr.py").write_text("value = 1\n", encoding="utf-8")
        Path("tests").mkdir()
        Path("tests/test_ocr.py").write_text(
            "import unittest\n\n\nclass OcrTest(unittest.TestCase):\n"
            "    def test_cloud_fallback(self):\n        pass\n",
            encoding="utf-8",
        )
        payload = {
            "node": "core_transform",
            "impl": "built",
            "verify": "unit",
            "files": ["src/ocr.py"],
            "tests": ["tests/test_ocr.py::OcrTest.test_cloud_fallback"],
            "notes": "wrapped",
        }
        out = arch_cli.op_apply_receipt(payload)
        self.assertIn("已更新节点", out)
        self.assertEqual(self._impl(), "built")

    def test_path_traversal_rejected(self) -> None:
        out = arch_cli.op_apply_receipt({"node": "core_transform", "files": ["../outside.py"]})
        self.assertIn("相对路径", out)
        self.assertEqual(self._impl(), "")

    def test_missing_node_field_rejected(self) -> None:
        out = arch_cli.op_apply_receipt({"files": []})
        self.assertIn("缺少 node 字段", out)

    def test_force_skips_verification(self) -> None:
        out = arch_cli.op_apply_receipt(
            {"node": "core_transform", "impl": "built", "files": ["src/ghost.py"], "notes": "约定先写代码"}, force=True
        )
        self.assertIn("已用 --force 跳过核验", out)
        self.assertIn("src/ghost.py", out)
        self.assertIn("已记入 graveyard", out)
        self.assertEqual(self._impl(), "built")


class DoctorEvidenceTest(EngineTestCase):
    """doctor 的实现证据检查：D1 提示、D2/D3 漂移。"""

    def test_built_without_file_binding_warns(self) -> None:
        arch_cli.op_set_node_state("core_transform", impl="built")
        out = arch_cli.op_doctor()
        self.assertIn("[D1 提示]", out)
        self.assertIn("core_transform", out)

    def test_missing_impl_file_reports_drift(self) -> None:
        arch_cli.op_set_node_state("core_transform", impl="built", file_paths=["src/ghost.py"])
        out = arch_cli.op_doctor()
        self.assertIn("[D2 漂移]", out)
        self.assertIn("src/ghost.py", out)

    def test_existing_impl_file_is_clean(self) -> None:
        Path("src").mkdir()
        Path("src/ocr.py").write_text("value = 1\n", encoding="utf-8")
        arch_cli.op_set_node_state("core_transform", impl="built", file_paths=["src/ocr.py"])
        out = arch_cli.op_doctor()
        self.assertNotIn("[D2 漂移]", out)
        self.assertIn("OK：已绑定的实现文件与文档引用都真实存在。", out)

    def test_verify_unit_without_test_file_warns(self) -> None:
        Path("src").mkdir()
        Path("src/ocr.py").write_text("value = 1\n", encoding="utf-8")
        arch_cli.op_set_node_state("core_transform", impl="built", verify="unit", file_paths=["src/ocr.py"])
        self.assertIn("[D4 提示]", arch_cli.op_doctor())

    def test_test_ref_satisfies_evidence(self) -> None:
        Path("src").mkdir()
        Path("src/ocr.py").write_text("value = 1\n", encoding="utf-8")
        arch_cli.op_set_node_state(
            "core_transform",
            impl="built",
            verify="unit",
            file_paths=["src/ocr.py"],
            add_refs=["test:tests/test_ocr.py::test_x"],
        )
        self.assertNotIn("[D4 提示]", arch_cli.op_doctor())

    def test_verify_unit_with_test_file_is_clean(self) -> None:
        Path("tests").mkdir()
        Path("tests/test_ocr.py").write_text("def test_x():\n    assert True\n", encoding="utf-8")
        arch_cli.op_set_node_state("core_transform", impl="built", verify="unit", file_paths=["tests/test_ocr.py"])
        self.assertNotIn("[D4 提示]", arch_cli.op_doctor())

    def test_missing_ref_doc_and_anchor(self) -> None:
        Path("docs").mkdir()
        Path("docs/guide.md").write_text("# 采集\n正文\n", encoding="utf-8")
        arch_cli.op_set_node_state(
            "core_transform",
            add_refs=["docs/none.md#x", "docs/guide.md#采集", "docs/guide.md#不存在的锚点"],
        )
        out = arch_cli.op_doctor()
        self.assertIn("docs/none.md", out)
        self.assertIn("docs/guide.md#不存在的锚点", out)
        self.assertNotIn("[D3 漂移] core_transform 的参考锚点不存在：docs/guide.md#采集", out)


class DoctorFixTest(EngineTestCase):
    """doctor --fix：只修无争议项，默认 dry-run，落盘后复检为空。"""

    def _corrupt_edges(self) -> None:
        path = Path(".arch/graph.json")
        graph = json.loads(path.read_text(encoding="utf-8"))
        first = dict(graph["edges"][0])
        graph["edges"].append(dict(first))
        loop = dict(first)
        loop["from"] = loop["to"] = graph["nodes"][0]["id"]
        graph["edges"].append(loop)
        path.write_text(json.dumps(graph, ensure_ascii=False, indent=2), encoding="utf-8")

    def test_dry_run_reports_but_keeps_file(self) -> None:
        self._corrupt_edges()
        before = Path(".arch/graph.json").read_text(encoding="utf-8")
        out = arch_cli.op_doctor(fix=True)
        self.assertIn("删除重复边", out)
        self.assertIn("dry-run", out)
        self.assertEqual(Path(".arch/graph.json").read_text(encoding="utf-8"), before)

    def test_apply_removes_self_loop_and_duplicate(self) -> None:
        self._corrupt_edges()
        out = arch_cli.op_doctor(fix=True, dry_run=False)
        self.assertIn("已修复", out)
        graph = json.loads(Path(".arch/graph.json").read_text(encoding="utf-8"))
        pairs = [(e["from"], e["to"]) for e in graph["edges"]]
        self.assertEqual(len(pairs), len(set(pairs)), pairs)
        self.assertNotIn(("entry_input", "entry_input"), pairs)
        self.assertNotIn("删除重复边", arch_cli.op_doctor(fix=True))

    def test_readme_only_mode_still_lists_fixes(self) -> None:
        self._corrupt_edges()
        out = arch_cli.op_doctor()
        self.assertIn("可自动修复", out)
        self.assertIn("--fix --yes", out)

    def test_stale_record_scope_cleaned_but_all_stale_left_alone(self) -> None:
        arch_cli.op_verify("小票必须原图上传", "真机验证过")
        records = json.loads(Path(".arch/records.json").read_text(encoding="utf-8"))
        records["facts"][0]["scope"] = ["core_transform", "ghost_node"]
        records["facts"].append(
            {"id": "GT-99", "text": "孤立事实", "scope": ["ghost_a", "ghost_b"], "constraint": False}
        )
        Path(".arch/records.json").write_text(json.dumps(records, ensure_ascii=False, indent=2), encoding="utf-8")
        out = arch_cli.op_doctor(fix=True, dry_run=False)
        self.assertIn("移除失效作用域 ghost_node", out)
        self.assertIn("需人工 rescope", out)
        after = json.loads(Path(".arch/records.json").read_text(encoding="utf-8"))
        scopes = {f["id"]: f["scope"] for f in after["facts"]}
        self.assertEqual(scopes["GT-01"], ["core_transform"])
        self.assertEqual(scopes["GT-99"], ["ghost_a", "ghost_b"])


class MultiProcessWriteTest(EngineTestCase):
    """两个真实进程同时写图：结果必须要么都保留，要么有人明确报冲突。"""

    def test_concurrent_add_node_never_silently_loses(self) -> None:
        import subprocess
        import sys

        scripts_dir = str(Path(arch_cli.__file__).resolve().parent)
        Path("worker.py").write_text(
            "import sys, time\n"
            "from pathlib import Path\n"
            f"sys.path.insert(0, {scripts_dir!r})\n"
            "while not Path('go').exists():\n"
            "    time.sleep(0.001)\n"
            "from arch_engine import op_add_node\n"
            "try:\n"
            "    op_add_node(sys.argv[1], sys.argv[1], 'spec', status='solid', after_node='core_transform')\n"
            "    print('OK')\n"
            "except Exception as exc:\n"
            "    print('ERR', exc)\n",
            encoding="utf-8",
        )
        for round_index in range(5):
            tags = [f"alpha{round_index}", f"beta{round_index}"]
            procs = [
                subprocess.Popen(
                    [sys.executable, "worker.py", tag],
                    stdout=subprocess.PIPE,
                    stderr=subprocess.STDOUT,
                    text=True,
                    encoding="utf-8",
                    errors="replace",
                )
                for tag in tags
            ]
            Path("go").write_text("", encoding="utf-8")
            outputs = [proc.communicate(timeout=60)[0] or "" for proc in procs]
            Path("go").unlink()
            graph = json.loads(Path(".arch/graph.json").read_text(encoding="utf-8"))
            present = {node["id"] for node in graph["nodes"]} & set(tags)
            combined = "\n".join(outputs)
            self.assertNotEqual(present, set(), f"两个进程都没写成功：{combined}")
            if len(present) < 2:
                # 允许失败，但必须有人明确报错（CAS 冲突或 Windows 文件占用），不能静默丢数据。
                self.assertIn("ERR", combined, f"静默丢失了一次写入：{combined}")


class FocusNextRoundHintTest(EngineTestCase):
    """focus 末尾的下一轮建议：只摆事实，且洞为空时要给落地提示。"""

    def test_lists_holes_with_undecided_marks(self) -> None:
        out = arch_cli.op_focus("entry_input")
        self.assertIn("=== 下一轮建议 ===", out)
        self.assertIn("entry_input", out)
        self.assertIn("grilling.md", out)
        self.assertIn("未决词", out)  # 骨架 spec 里含「待定」

    def test_flags_blocking_open_item(self) -> None:
        arch_cli.op_open_add(
            question="识别精度靠什么保证", kind="decision", owner="user", blocking=True, scope="core_transform"
        )
        out = arch_cli.op_focus("core_transform")
        self.assertIn("卡开发的待办未结", out)

    def test_says_so_when_no_holes(self) -> None:
        arch_cli.op_collapse("entry_input", "拍照上传", "拍照上传小票", node_type="input", stage="S1")
        arch_cli.op_collapse("core_transform", "云 OCR", "调用云 OCR")
        arch_cli.op_collapse("final_output", "月度报表", "聚合支出", node_type="output")
        out = arch_cli.op_focus("core_transform")
        self.assertIn("无待定节点", out)


class OnboardingSmokeTest(EngineTestCase):
    """README 新手剧本必须端到端跑通：引擎改参数时先坏的往往是教程。"""

    def test_readme_quickstart_runs_end_to_end(self) -> None:
        arch_cli.op_collapse(
            "entry_input", "拍照上传", "小程序拍照上传", out_contract="JPEG 小票图", node_type="input", stage="S1"
        )
        arch_cli.op_collapse("core_transform", "本地 Tesseract OCR", "端侧识别")
        arch_cli.op_reset_node("core_transform", "识别率不足，改用云 OCR")
        arch_cli.op_collapse("core_transform", "云 OCR 识别", "调用云 OCR")
        arch_cli.op_add_node(
            "llm_extract",
            "LLM 结构化抽取",
            "抽取金额商户",
            status="solid",
            after_node="core_transform",
            before_node="final_output",
            contract="OCR 原文",
        )
        arch_cli.op_add_node(
            "categorize",
            "自动分类",
            "规则优先",
            status="solid",
            after_node="llm_extract",
            before_node="final_output",
            contract="{amount}",
        )
        arch_cli.op_set_edge_contract("categorize", "final_output", "带类别的交易记录")
        arch_cli.op_collapse("final_output", "月度报表", "聚合支出", node_type="output")
        arch_cli.op_add_node("budget_alert", "超支提醒", "待定", after_node="final_output", contract="月度合计")
        arch_cli.op_verify("热敏纸小票常褪色", "上传前必须本地裁剪")

        focus = arch_cli.op_focus("entry_input")
        self.assertIn("entry_input", focus)
        card = arch_cli.op_export_task("categorize")
        self.assertIn("categorize", card)
        out = arch_cli.op_export_ui()
        self.assertTrue(Path(".arch/dashboard.html").exists(), out)


class BootstrapSelfContainedTest(EngineTestCase):
    """内嵌目录必须能独立跑起来：只有 CLI 不够，MCP 服务端也是入口。"""

    def test_bootstrap_embeds_a_runnable_mcp_server(self) -> None:
        out = arch_cli.op_bootstrap()
        self.assertIn("arch_mcp.py", out)

        embedded = Path(".arch/scripts/arch_mcp.py")
        self.assertTrue(embedded.exists(), "bootstrap 必须一并内嵌 MCP 服务端")
        self.assertTrue(Path(".arch/scripts/arch_engine").is_dir())

        frame = b'{"jsonrpc":"2.0","id":1,"method":"ping"}\n'
        proc = subprocess.run(
            [sys.executable, str(embedded)],
            input=frame,
            capture_output=True,
            timeout=60,
        )

        self.assertEqual(proc.returncode, 0, proc.stderr.decode("utf-8", "replace")[:400])
        [resp] = [json.loads(line) for line in proc.stdout.decode("utf-8").splitlines() if line.strip()]
        self.assertEqual(resp["result"], {}, "内嵌的那份服务端必须真的能应答")


class WarnModeVisibilityTest(EngineTestCase):
    """warn 模式下的违例只进 stderr，MCP 调用方看不到——视图必须自己报出来。"""

    def _set_mode(self, mode: str) -> None:
        os.environ["ARCH_INVARIANTS"] = mode
        self.addCleanup(os.environ.pop, "ARCH_INVARIANTS", None)

    def _inject_self_loop(self) -> None:
        from arch_engine.common import _write_graph

        graph = arch_cli._load_graph()
        graph["edges"].append({"from": "entry_input", "to": "entry_input", "contract": "TBD", "kind": "primary"})
        _write_graph(graph)  # 绕过校验，模拟一个已经被写坏的图

    def test_focus_reports_violations_in_warn_mode(self) -> None:
        self._set_mode("warn")
        self._inject_self_loop()

        out = arch_cli.op_focus()

        self.assertIn("条违例", out)
        self.assertIn("ARCH_INVARIANTS=warn", out)
        self.assertIn("arch doctor", out)

    def test_status_reports_violations_too(self) -> None:
        self._set_mode("warn")
        self._inject_self_loop()

        self.assertIn("条违例", arch_cli.op_status())

    def test_clean_graph_gets_no_note(self) -> None:
        self._set_mode("warn")

        self.assertNotIn("条违例", arch_cli.op_focus())
        self.assertNotIn("条违例", arch_cli.op_status())

    def test_off_mode_silences_it(self) -> None:
        self._set_mode("off")
        self._inject_self_loop()

        self.assertNotIn("条违例", arch_cli.op_focus())


class CommitRollbackTest(EngineTestCase):
    """图前进而快照失败，会让 fork 出现历史缺口——必须退回写盘前。"""

    def test_snapshot_failure_rolls_the_graph_back(self) -> None:
        before = Path(".arch/graph.json").read_text(encoding="utf-8")

        with mock.patch("arch_engine.kernel._shadow_commit", side_effect=RuntimeError("git 不可用")):
            with self.assertRaises(arch_cli.ArchEngineError) as ctx:
                arch_cli.op_collapse(node_id="entry_input", label="入口", spec="接收输入")

        message = str(ctx.exception)
        self.assertIn("回滚", message)
        self.assertIn("ARCH_SHADOW=off", message)
        self.assertEqual(
            Path(".arch/graph.json").read_text(encoding="utf-8"),
            before,
            "快照失败后磁盘上的图必须与写盘前逐字节一致",
        )

    def test_snapshot_success_still_advances_the_graph(self) -> None:
        with mock.patch("arch_engine.kernel._shadow_commit") as snap:
            arch_cli.op_collapse(node_id="entry_input", label="入口", spec="接收输入")

        snap.assert_called_once()
        self.assertEqual(arch_cli._load_graph()["nodes"][0]["status"], "solid")


class CorruptConfigTest(EngineTestCase):
    """A broken config.json must degrade to one bad answer, never a dead server."""

    def _corrupt(self, text: str) -> None:
        Path(".arch/config.json").write_text(text, encoding="utf-8")

    def _serve(self, lines: str) -> list:
        out = io.StringIO()
        with mock.patch.object(sys, "stdin", io.StringIO(lines)), mock.patch.object(sys, "stdout", out):
            arch_mcp.serve_stdio()  # 不抛异常、不进死循环，本身就是断言
        return [json.loads(raw) for raw in out.getvalue().splitlines() if raw.strip()]

    def test_tools_list_survives_a_config_that_is_not_an_object(self) -> None:
        self.collapse("entry_input")
        self._corrupt("[]")  # 合法 JSON，但顶层不是对象

        responses = self._serve(
            '{"jsonrpc":"2.0","id":1,"method":"tools/list"}\n{"jsonrpc":"2.0","id":2,"method":"ping"}\n'
        )

        self.assertEqual(len(responses), 2, "第一帧出事后第二帧必须仍有人应答")
        self.assertIn("tools", responses[0]["result"])
        self.assertEqual(responses[1]["result"], {})

    def test_tool_call_reports_the_corrupt_config(self) -> None:
        self.collapse("entry_input")
        self._corrupt("{oops")

        [resp] = self._serve(
            '{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"arch_focus","arguments":{}}}\n'
        )

        self.assertTrue(resp["result"]["isError"])
        self.assertIn("config.json", resp["result"]["content"][0]["text"])

    def test_non_object_frame_is_rejected_without_killing_the_loop(self) -> None:
        responses = self._serve('[1,2]\n{"jsonrpc":"2.0","id":2,"method":"ping"}\n')

        self.assertEqual(responses[0]["error"]["code"], -32600)
        self.assertEqual(responses[1]["result"], {})

    def test_engine_error_names_the_file_and_the_way_out(self) -> None:
        self._corrupt("[]")

        with self.assertRaises(arch_cli.ArchEngineError) as ctx:
            arch_cli._load_config()

        msg = str(ctx.exception)
        self.assertIn("顶层必须是 JSON 对象", msg)
        self.assertIn("删除 .arch/config.json", msg)

    def test_a_bom_is_not_corruption(self) -> None:
        """Windows 记事本与 PowerShell 5.1 的 UTF8 都会加 BOM；那不该算坏文件。"""
        self.collapse("entry_input")
        for name in (".arch/config.json", ".arch/graph.json"):
            path = Path(name)
            path.write_text(path.read_text(encoding="utf-8"), encoding="utf-8-sig")

        out = arch_cli.op_doctor()
        self.assertNotIn("配置：损坏", out)

        self.collapse("core_transform")  # 带 BOM 的图仍能读并写回
        self.assertEqual(arch_cli._load_graph()["nodes"][1]["status"], "solid")

    def test_doctor_reports_it_instead_of_crashing(self) -> None:
        self.collapse("entry_input")
        self._corrupt("[]")

        out = arch_cli.op_doctor()

        self.assertIn("配置：损坏", out)
        self.assertIn("删除 .arch/config.json", out)


class ServeTest(unittest.TestCase):
    """活看板 HTTP 面：/api/data 只读，/api/node-state 只改实现状态与验证。"""

    @classmethod
    def setUpClass(cls) -> None:
        from http.server import ThreadingHTTPServer

        from arch_engine.serve import make_handler

        cls._cwd = os.getcwd()
        cls._tmp = tempfile.mkdtemp(prefix="arch-serve-")
        os.chdir(cls._tmp)
        arch_cli.op_init("看板服务测试")
        cls.httpd = ThreadingHTTPServer(("127.0.0.1", 0), make_handler("127.0.0.1", 0))
        cls.port = int(cls.httpd.server_address[1])
        cls._thread = threading.Thread(target=cls.httpd.serve_forever, daemon=True)
        cls._thread.start()

    @classmethod
    def tearDownClass(cls) -> None:
        cls.httpd.shutdown()
        cls.httpd.server_close()
        os.chdir(cls._cwd)
        shutil.rmtree(cls._tmp, ignore_errors=True)

    def _url(self, path: str) -> str:
        return f"http://127.0.0.1:{self.port}{path}"

    def _get_json(self, path: str) -> dict:
        with urllib.request.urlopen(self._url(path), timeout=5) as resp:
            return json.loads(resp.read().decode("utf-8"))

    def _post_json(self, path: str, payload: dict) -> tuple:
        req = urllib.request.Request(
            self._url(path),
            data=json.dumps(payload).encode("utf-8"),
            headers={"Content-Type": "application/json"},
            method="POST",
        )
        with urllib.request.urlopen(req, timeout=5) as resp:
            return resp.status, json.loads(resp.read().decode("utf-8"))

    def test_api_data_has_rev_and_payload(self) -> None:
        data = self._get_json("/api/data")
        self.assertIsInstance(data.get("rev"), int)
        self.assertIn("nodes", (data.get("payload") or {}).get("graph") or {})

    def test_post_updates_node_impl(self) -> None:
        status, body = self._post_json("/api/node-state", {"node": "core_transform", "impl": "building"})
        self.assertEqual(status, 200)
        self.assertIn("rev", body)
        graph = json.loads(Path(".arch/graph.json").read_text(encoding="utf-8"))
        node = next(item for item in graph["nodes"] if item["id"] == "core_transform")
        self.assertEqual(node.get("impl"), "building")

    def test_unknown_path_returns_404(self) -> None:
        with self.assertRaises(urllib.error.HTTPError) as ctx:
            urllib.request.urlopen(self._url("/nope"), timeout=5)
        self.assertEqual(ctx.exception.code, 404)

    def _post_error(self, path: str, payload: dict) -> tuple:
        with self.assertRaises(urllib.error.HTTPError) as ctx:
            self._post_json(path, payload)
        return ctx.exception.code, json.loads(ctx.exception.read().decode("utf-8"))

    def test_collapse_fills_a_hole_from_the_dashboard(self) -> None:
        rev = self._get_json("/api/data")["rev"]

        status, body = self._post_json(
            "/api/collapse",
            {"node": "entry_input", "label": "小票照片", "spec": "用户上传的小票图片", "rev": rev},
        )

        self.assertEqual(status, 200)
        self.assertEqual(body["rev"], rev + 1, "折叠后版本号必须递增，页面据此判断视图新鲜度")
        graph = json.loads(Path(".arch/graph.json").read_text(encoding="utf-8"))
        node = next(item for item in graph["nodes"] if item["id"] == "entry_input")
        self.assertEqual(node["status"], "solid")
        self.assertEqual(node["label"], "小票照片")

    def test_collapse_rejects_a_stale_view(self) -> None:
        """多标签页并发时，基于旧视图的折叠必须被拒，而不是静默覆盖。"""
        rev = self._get_json("/api/data")["rev"]

        code, body = self._post_error(
            "/api/collapse",
            {"node": "core_transform", "label": "算账", "spec": "按月出报表", "rev": rev - 1},
        )

        self.assertEqual(code, 409)
        self.assertIn("过期", body["error"])
        graph = json.loads(Path(".arch/graph.json").read_text(encoding="utf-8"))
        node = next(item for item in graph["nodes"] if item["id"] == "core_transform")
        self.assertNotEqual(node.get("label"), "算账", "被拒的请求不得落盘")

    def test_collapse_requires_node_label_and_spec(self) -> None:
        rev = self._get_json("/api/data")["rev"]

        code, body = self._post_error(
            "/api/collapse", {"node": "final_output", "label": "", "spec": "补全输出", "rev": rev}
        )

        self.assertEqual(code, 400)
        self.assertIn("label", body["error"])

    def test_collapse_rejects_an_overlong_spec(self) -> None:
        rev = self._get_json("/api/data")["rev"]

        code, body = self._post_error(
            "/api/collapse",
            {"node": "final_output", "label": "报表", "spec": "报" * 81, "rev": rev},
        )

        self.assertEqual(code, 400)
        self.assertIn("80", body["error"])

    def test_collapse_requires_rev_for_optimistic_concurrency(self) -> None:
        code, body = self._post_error(
            "/api/collapse", {"node": "final_output", "label": "报表", "spec": "月度报表"}
        )

        self.assertEqual(code, 400)
        self.assertIn("rev", body["error"])


class ArchifyIrExportTest(EngineTestCase):
    """export-ir：把我们的图翻译成 Archify architecture IR。

    schema 规则来自 archify/schemas/architecture.schema.json 与 common.schema.json，
    这里手校验而不引入 jsonschema（仓库零第三方依赖是硬约束）。
    """

    #: Archify componentType 的合法枚举
    COMPONENT_TYPES = {
        "frontend",
        "backend",
        "database",
        "cloud",
        "security",
        "messagebus",
        "external",
    }
    #: Archify 组件 id 的合法格式
    ID_PATTERN = re.compile(r"^[a-zA-Z][a-zA-Z0-9_-]*$")

    def export(self, *args) -> dict:
        path = Path(".arch/archify-architecture.json")
        arch_cli.op_export_ir(*args)
        self.assertTrue(path.exists(), "export-ir 没有产出文件")
        return json.loads(path.read_text(encoding="utf-8"))

    def assert_conforms(self, ir: dict) -> None:
        """最小但完整的 schema 结构断言。"""
        self.assertEqual(ir["schema_version"], 1)
        self.assertEqual(ir["diagram_type"], "architecture")
        self.assertIn("components", ir)
        self.assertIn("connections", ir)
        # 顶层不允许 schema 之外的多余字段
        allowed = {
            "schema_version",
            "diagram_type",
            "meta",
            "components",
            "connections",
            "boundaries",
            "cards",
            "layout",
        }
        self.assertEqual(set(ir) - allowed, set(), "顶层出现 schema 之外的字段")

        ids = set()
        for comp in ir["components"]:
            self.assertRegex(comp["id"], self.ID_PATTERN)
            self.assertNotIn(comp["id"], ids, "组件 id 重复")
            ids.add(comp["id"])
            self.assertIn(comp["type"], self.COMPONENT_TYPES)
            self.assertTrue(comp["label"], "label 不能为空")
            extra = set(comp) - {
                "id",
                "type",
                "label",
                "sublabel",
                "tag",
                "emphasis",
                "variant",
                "icon",
                "row",
                "col",
            }
            self.assertEqual(extra, set(), f"组件 {comp['id']} 有 schema 之外的字段")

        for conn in ir["connections"]:
            self.assertIn(conn["from"], ids, "连线 from 未指向已有组件")
            self.assertIn(conn["to"], ids, "连线 to 未指向已有组件")
            extra = set(conn) - {"id", "from", "to", "label", "variant", "route", "kind"}
            self.assertEqual(extra, set(), f"连线 {conn.get('id')} 有 schema 之外的字段")

    def test_default_export_conforms_to_schema(self) -> None:
        """开箱图（3 个 seed 空洞 + 2 条 seed 边）就能导出合法 IR。"""
        self.assert_conforms(self.export())

    def test_hole_is_not_emphasized_and_tagged_pending(self) -> None:
        """空洞不加重描边（让位给已定节点），并用 tag 标出「待定」。

        Archify 的 `change` 是审阅期的前后对照状态，普通图不该带，故这里
        断言它根本不存在——这正是官方校验器此前拒绝我们的原因之一。
        """
        ir = self.export()
        for comp in ir["components"]:
            self.assertEqual(comp["emphasis"], False)
            self.assertEqual(comp["tag"], "待定")
            self.assertNotIn("change", comp, "普通架构图不该带审阅期的 change 字段")

    def test_solid_node_is_emphasized(self) -> None:
        arch_cli.op_collapse("entry_input", "采集", "接收输入")
        ir = self.export()
        comp = next(item for item in ir["components"] if item["id"] == "entry_input")
        self.assertEqual(comp["emphasis"], True)
        self.assertEqual(comp["tag"], "已定")
        self.assertNotIn("change", comp)

    def test_fog_node_keeps_its_own_badge(self) -> None:
        arch_cli.op_add_node("mq", "事件总线", "异步解耦", status="fog", node_type="messagebus")
        ir = self.export()
        comp = next(item for item in ir["components"] if item["id"] == "mq")
        self.assertEqual(comp["tag"], "迷雾")
        # fog 与 hole 同属"未定"，都不加重描边
        self.assertEqual(comp["emphasis"], False)
        self.assertNotIn("change", comp)

    def test_node_type_is_mapped_to_archify_enum(self) -> None:
        arch_cli.op_config(max_active_holes=50)
        arch_cli.op_add_node("db", "订单库", "持久化", node_type="database")
        arch_cli.op_add_node("ui", "下单页", "用户入口", node_type="page")
        ir = self.export()
        by_id = {comp["id"]: comp for comp in ir["components"]}
        self.assertEqual(by_id["db"]["type"], "database")
        # "page" 不在 Archify 枚举内，应归一到 frontend
        self.assertEqual(by_id["ui"]["type"], "frontend")

    def test_unknown_type_falls_back_to_backend(self) -> None:
        arch_cli.op_add_node("zzz", "未知形态", "随便", node_type="这是什么")
        ir = self.export()
        comp = next(item for item in ir["components"] if item["id"] == "zzz")
        self.assertEqual(comp["type"], "backend")
        self.assert_conforms(ir)

    def test_chinese_node_id_is_slugified_to_ascii(self) -> None:
        """中文 id 必须折成 ASCII。

        `str.isalnum()` 对中文返回 True，早期实现因此把「订单服务」原样写进 IR，
        而 Archify 的 id 正则是纯 ASCII，整个 IR 会被官方校验器拒绝。
        label 保留中文，读图不受影响。
        """
        arch_cli.op_config(max_active_holes=50)
        arch_cli.op_add_node("订单服务", "订单服务", "中文 id")
        ir = self.export()
        for comp in ir["components"]:
            self.assertRegex(
                comp["id"], self.ID_PATTERN, "中文会产出非法 id，被 Archify 拒绝"
            )
            self.assertTrue(comp["id"].isascii())
        # 中文标签必须保留下来
        self.assertTrue(any(c["label"] == "订单服务" for c in ir["components"]))

    def test_multiple_chinese_ids_do_not_collide(self) -> None:
        """纯中文 id 会折成同一个 slug，必须靠去重后缀区分，否则连线会错乱。"""
        arch_cli.op_config(max_active_holes=50)
        arch_cli.op_add_node("订单", "订单", "a")
        arch_cli.op_add_node("支付", "支付", "b")
        ir = self.export()
        ids = [c["id"] for c in ir["components"]]
        self.assertEqual(len(ids), len(set(ids)), "组件 id 撞名会让连线指向错节点")
        self.assert_conforms(ir)

    def test_non_alpha_node_id_is_prefixed(self) -> None:
        """Archify 要求 id 以字母开头，纯数字/符号 id 必须改写。"""
        arch_cli.op_config(max_active_holes=50)
        arch_cli.op_add_node("123", "数字开头", "测试")
        arch_cli.op_add_node("a b/c", "含分隔符", "测试")
        ir = self.export()
        for comp in ir["components"]:
            self.assertRegex(comp["id"], self.ID_PATTERN)
        self.assert_conforms(ir)

    def test_edge_contract_becomes_connection_label(self) -> None:
        arch_cli.op_set_edge_contract("entry_input", "core_transform", "POST /order")
        ir = self.export()
        conn = next(
            item
            for item in ir["connections"]
            if item["from"] == "entry_input" and item["to"] == "core_transform"
        )
        self.assertEqual(conn["label"], "POST /order")

    def test_tbd_contract_is_not_exported_as_label(self) -> None:
        ir = self.export()
        for conn in ir["connections"]:
            self.assertNotIn("label", conn, "TBD 契约不该变成连线文字")

    def test_feedback_edge_maps_to_dashed(self) -> None:
        arch_cli.op_config(allow_feedback=True)
        arch_cli.op_connect("core_transform", "entry_input", "回流", kind="feedback")
        ir = self.export()
        conn = next(
            item
            for item in ir["connections"]
            if item["from"] == "core_transform" and item["to"] == "entry_input"
        )
        self.assertEqual(conn["variant"], "dashed")

    def test_sublabel_carries_progress(self) -> None:
        """collapse 只收敛决策，未落 commit-node，因此仍显示"未实现"。"""
        arch_cli.op_collapse("entry_input", "采集", "接收输入")
        ir = self.export()
        comp = next(item for item in ir["components"] if item["id"] == "entry_input")
        self.assertIn("未实现", comp["sublabel"])
        self.assertIn("接收输入", comp["sublabel"])

    def test_sublabel_reports_built_after_commit(self) -> None:
        """打过 last_tag 的节点在 IR 里必须显示为"已实现"。"""
        arch_cli.op_collapse("entry_input", "采集", "接收输入")
        source = Path("scripts/entry.py")
        source.parent.mkdir(parents=True, exist_ok=True)
        source.write_text("# entry\n", encoding="utf-8")
        arch_cli.op_commit_node("entry_input", "scripts/entry.py")
        ir = self.export()
        comp = next(item for item in ir["components"] if item["id"] == "entry_input")
        self.assertIn("已实现", comp["sublabel"])

    def test_export_is_idempotent(self) -> None:
        first = self.export()
        second = self.export()
        self.assertEqual(first, second)

    def test_export_does_not_mutate_graph(self) -> None:
        before = Path(".arch/graph.json").read_text(encoding="utf-8")
        self.export()
        after = Path(".arch/graph.json").read_text(encoding="utf-8")
        self.assertEqual(before, after, "导出必须是只读的")

    def test_explicit_out_path_is_honoured(self) -> None:
        target = Path("custom-ir.json")
        arch_cli.op_export_ir(str(target))
        self.assertTrue(target.exists())
        self.assertEqual(json.loads(target.read_text(encoding="utf-8"))["schema_version"], 1)

    def test_unknown_format_is_rejected(self) -> None:
        message = arch_cli.op_export_ir(fmt="mermaid")
        self.assertIn("不支持", message)
        self.assertFalse(Path(".arch/archify-architecture.json").exists())

    def test_meta_has_required_output(self) -> None:
        """meta.output 是 Archify 必填项，且必须是以 .html 结尾的相对路径。"""
        meta = self.export()["meta"]
        self.assertIn("output", meta)
        self.assertTrue(meta["output"].endswith(".html"))
        self.assertNotIn(":", meta["output"], "output 必须是相对路径，不能是盘符路径")


class ToolManifestParityTest(unittest.TestCase):
    """Python MCP 服务端与 Rust 工具清单必须暴露同一组工具。

    两份清单是人手维护的：Python 侧写在 arch_mcp.py 的 MCP_TOOLS 里，
    Rust 侧读 rust/assets/mcp_tools.json。插件按 Rust 清单派发、实际调用
    Python 引擎，任一侧漏登记都会让工具"有声明但调不到"。这里锁住一致性。
    """

    REPO_ROOT = Path(__file__).resolve().parent.parent

    def python_tool_names(self) -> set:
        source = (self.REPO_ROOT / "scripts" / "arch_mcp.py").read_text(encoding="utf-8")
        return set(re.findall(r'"name":\s*"(arch_[a-z_]+)"', source))

    def rust_tool_names(self) -> set:
        manifest = json.loads(
            (self.REPO_ROOT / "rust" / "assets" / "mcp_tools.json").read_text(encoding="utf-8")
        )
        tools = manifest["tools"] if isinstance(manifest, dict) else manifest
        return {item["name"] for item in tools}

    def test_both_manifests_exist_and_are_nonempty(self) -> None:
        self.assertGreater(len(self.python_tool_names()), 20)
        self.assertGreater(len(self.rust_tool_names()), 20)

    def test_manifests_are_identical(self) -> None:
        """Python 侧是完整工具面，Rust 侧只能登记它真正实现了的子集。

        Rust 当前处于 P1（只读）阶段，未接入的写命令与 export-ir 不应该
        出现在它清单里——声明了却跑不通比不声明更糟。因此断言方向是单向的：
        Rust 的每个工具都必须在 Python 侧存在，反之不作要求。
        """
        py = self.python_tool_names()
        rs = self.rust_tool_names()
        self.assertEqual(
            set(),
            rs - py,
            f"这些工具 Rust 声明了但 Python 服务端没有，调用必然失败：{sorted(rs - py)}",
        )

    def test_rust_implements_export_ir(self) -> None:
        """Rust 已实现 export-ir 子命令，两侧都必须登记。

        插件优先走 Rust 二进制（见 plugin/src/engine.ts），所以只要 Rust 侧
        漏登记，用户就调用不到这个工具——这正是它必须出现在两份清单里的原因。
        """
        self.assertIn("arch_export_ir", self.python_tool_names())
        self.assertIn("arch_export_ir", self.rust_tool_names())


class ArchifyOfficialValidatorTest(unittest.TestCase):
    """用 Archify 官方校验器验证真实产物。

    与 ArchifyIrExportTest 的手写断言互补：手写断言锁住"我们的映射意图"，
    这里锁住"上游真的接受了"。找不到 archify 时自动跳过，不阻塞 CI。
    """

    REPO_ROOT = Path(__file__).resolve().parent.parent

    def archify_bin(self):
        env = os.environ.get("ARCH_ARCHIFY_BIN", "")
        if env and Path(env).exists():
            return Path(env)
        for root in (Path(os.environ.get("TEMP", "/tmp")), self.REPO_ROOT):
            for candidate in root.glob("archify*/**/bin/archify.mjs"):
                if candidate.exists():
                    return candidate
        return None

    def _validate_with_official(self, diagram_type: str, use_chinese_ids: bool = False) -> None:
        """造一张图 → 导出 IR → 交给 Archify 官方校验器判定。"""
        bin_path = self.archify_bin()
        if bin_path is None:
            self.skipTest("本机没有 archify，跳过官方校验器验证")
        node = shutil.which("node")
        if node is None:
            self.skipTest("本机没有 node")

        with tempfile.TemporaryDirectory() as tmp:
            work = Path(tmp)
            env = {**os.environ, "ARCH_STATE_DIR": str(work), "ARCH_SHADOW": "off"}
            cli = self.REPO_ROOT / "scripts" / "arch_cli.py"
            # Windows 默认按 GBK 解码子进程输出，中文内容会直接炸；显式指定 UTF-8
            enc = dict(encoding="utf-8", errors="replace")

            def run_cli(*argv: str):
                return subprocess.run(
                    [sys.executable, str(cli), *argv],
                    cwd=str(work), capture_output=True, text=True, env=env, timeout=120, **enc,
                )

            run_cli("init", "--seed", "官方校验", "--preset", "standard")
            if use_chinese_ids:
                # 中文 id 曾因 isalnum() 被原样写进 IR 而被校验器拒绝
                run_cli("config", "--max-active-holes", "50")
                run_cli("add-node", "--node", "订单服务", "--label", "订单服务", "--spec", "下单")
                run_cli("add-node", "--node", "支付网关", "--label", "支付网关", "--spec", "扣款")
                run_cli("connect", "--from", "订单服务", "--to", "支付网关", "--contract", "发起扣款")

            ir_path = work / f"{diagram_type}.json"
            run = run_cli("export-ir", "--type", diagram_type, "--out", str(ir_path))
            self.assertEqual(run.returncode, 0, run.stderr)
            self.assertTrue(ir_path.exists())

            check = subprocess.run(
                [node, str(bin_path), "validate", diagram_type, str(ir_path), "--json"],
                cwd=str(work), capture_output=True, text=True, timeout=180, **enc,
            )
            self.assertEqual(
                check.returncode,
                0,
                f"官方校验器拒绝了 {diagram_type} IR：{check.stdout[:800]} {check.stderr[:400]}",
            )

    def test_official_validator_accepts_architecture(self) -> None:
        self._validate_with_official("architecture")

    def test_official_validator_accepts_architecture_with_chinese_ids(self) -> None:
        """中文节点 id 曾经产出非法 slug，被官方校验器整份拒绝。"""
        self._validate_with_official("architecture", use_chinese_ids=True)

    def test_official_validator_accepts_sequence(self) -> None:
        self._validate_with_official("sequence")

    def test_official_validator_accepts_sequence_with_chinese_ids(self) -> None:
        self._validate_with_official("sequence", use_chinese_ids=True)


class ArchifySequenceIrTest(EngineTestCase):
    """export-ir --type sequence：把图投影成 Archify 的时序图 IR。

    时序图表达「谁在什么顺序调用谁」。映射依据：拓扑序 = 数据流方向，
    参与者沿横轴按拓扑序排列，消息沿纵轴按边出现顺序推进。
    """

    #: Archify sequence 图允许的顶层字段
    SEQ_ALLOWED_TOP = {
        "schema_version",
        "diagram_type",
        "meta",
        "participants",
        "messages",
        "activations",
        "segments",
    }
    PART_ALLOWED = {"id", "type", "label", "sublabel", "emphasis", "group"}
    MSG_ALLOWED = {"from", "to", "y", "label", "variant", "note", "id", "offset"}

    #: Archify componentType 的合法枚举（参与者沿用同一套类型）
    COMPONENT_TYPES = ArchifyIrExportTest.COMPONENT_TYPES
    #: Archify 参与者 id 的合法格式
    ID_PATTERN = ArchifyIrExportTest.ID_PATTERN

    def export_seq(self) -> dict:
        path = Path(".arch/seq.json")
        arch_cli.op_export_ir(str(path), diagram_type="sequence")
        self.assertTrue(path.exists(), "时序图没有产出文件")
        return json.loads(path.read_text(encoding="utf-8"))

    def assert_seq_conforms(self, ir: dict) -> None:
        self.assertEqual(ir["schema_version"], 1)
        self.assertEqual(ir["diagram_type"], "sequence")
        self.assertEqual(set(ir) - self.SEQ_ALLOWED_TOP, set(), "顶层出现 schema 之外的字段")
        self.assertIn("output", ir["meta"])
        self.assertTrue(ir["meta"]["output"].endswith(".html"))

        self.assertGreaterEqual(len(ir["participants"]), 2, "时序图至少 2 个参与者")
        pids = set()
        for part in ir["participants"]:
            self.assertRegex(part["id"], self.ID_PATTERN)
            self.assertNotIn(part["id"], pids, "参与者 id 重复")
            pids.add(part["id"])
            self.assertIn(part["type"], self.COMPONENT_TYPES)
            self.assertTrue(part["label"])
            self.assertEqual(set(part) - self.PART_ALLOWED, set(), "参与者有 schema 之外的字段")

        last_y = 0
        for msg in ir["messages"]:
            self.assertIn(msg["from"], pids, "消息 from 未指向已有参与者")
            self.assertIn(msg["to"], pids, "消息 to 未指向已有参与者")
            self.assertGreaterEqual(msg["y"], 160, "y 的最小值是 160")
            self.assertGreater(msg["y"], last_y, "y 必须递增")
            last_y = msg["y"]
            self.assertTrue(msg["label"])
            self.assertEqual(set(msg) - self.MSG_ALLOWED, set(), "消息有 schema 之外的字段")

    def test_sequence_conforms_to_schema(self) -> None:
        self.assert_seq_conforms(self.export_seq())

    def test_participants_follow_topological_order(self) -> None:
        """参与者顺序必须来自拓扑序，而不是字典序或随意顺序。"""
        ir = self.export_seq()
        order = [p["id"] for p in ir["participants"]]
        self.assertEqual(order[0], "entry_input")
        self.assertLess(order.index("entry_input"), order.index("core_transform"))
        self.assertLess(order.index("core_transform"), order.index("final_output"))

    def test_message_y_steps_by_60_from_160(self) -> None:
        ir = self.export_seq()
        ys = [m["y"] for m in ir["messages"]]
        self.assertEqual(ys[0], 160)
        self.assertEqual(ys, [160 + 60 * i for i in range(len(ys))])

    def test_contract_becomes_message_label(self) -> None:
        arch_cli.op_set_edge_contract("entry_input", "core_transform", "POST /order")
        ir = self.export_seq()
        msg = next(
            m for m in ir["messages"]
            if m["from"] == "entry_input" and m["to"] == "core_transform"
        )
        self.assertEqual(msg["label"], "POST /order")

    def test_missing_contract_falls_back_to_labels_not_ids(self) -> None:
        """没写契约时用节点标签兜底，绝不能把内部 id 暴露给读图的人。"""
        ir = self.export_seq()
        msg = next(
            m for m in ir["messages"]
            if m["from"] == "entry_input" and m["to"] == "core_transform"
        )
        self.assertNotIn("entry_input", msg["label"], "消息标签不该出现内部 id")
        self.assertIn("触发与输入边界", msg["label"])

    def test_feedback_edge_becomes_return_variant(self) -> None:
        arch_cli.op_config(allow_feedback=True)
        arch_cli.op_connect("core_transform", "entry_input", "回调", kind="feedback")
        ir = self.export_seq()
        msg = next(
            m for m in ir["messages"]
            if m["from"] == "core_transform" and m["to"] == "entry_input"
        )
        self.assertEqual(msg["variant"], "return")

    def test_single_node_graph_is_rejected(self) -> None:
        """只有一个节点构不成时序图，必须明确报错而不是产出非法 IR。"""
        from arch_engine import archify_ir

        solo = {
            "nodes": [{"id": "only", "label": "独苗", "status": "hole", "type": "backend"}],
            "edges": [],
        }
        # archify_ir 里 `_load_graph` 是直接引用，因此必须打在它自己的命名空间上
        original = archify_ir._load_graph
        archify_ir._load_graph = lambda *a, **k: solo
        try:
            message = archify_ir.op_export_ir(diagram_type="sequence")
        finally:
            archify_ir._load_graph = original
        self.assertIn("至少需要", message)

    def test_unknown_diagram_type_is_rejected(self) -> None:
        message = arch_cli.op_export_ir(diagram_type="erd")
        self.assertIn("暂不支持", message)


if __name__ == "__main__":
    unittest.main()
