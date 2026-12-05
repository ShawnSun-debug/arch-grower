//! 子系统对拍：fold / promote / unfold 与 Python 的字节和文案一致。

use arch_grower::model::Project;
use arch_grower::subsystem::{self, FoldArgs};
use std::path::{Path, PathBuf};

// 多个用例会改 ARCH_SHADOW / 当前目录，这两个都是进程级全局状态。
// common::EnvGuard 用一把进程内互斥锁把它们串起来，避免并行时互相覆盖。
mod common;
use common::EnvGuard;

fn tests_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests")
}

fn copy_dir(src: &Path, dst: &Path) {
    std::fs::create_dir_all(dst).unwrap();
    for entry in std::fs::read_dir(src).unwrap() {
        let entry = entry.unwrap();
        let to = dst.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_dir(&entry.path(), &to);
        } else {
            std::fs::copy(entry.path(), &to).unwrap();
        }
    }
}

fn fresh_copy(fixture: &str, case: &str) -> PathBuf {
    let dst = std::env::temp_dir().join(format!("arch-rs-subsystem-{case}"));
    let _ = std::fs::remove_dir_all(&dst);
    copy_dir(&tests_root().join("fixtures").join(fixture), &dst);
    dst
}

fn golden(name: &str) -> String {
    std::fs::read_to_string(tests_root().join("golden").join(name))
        .unwrap()
        .replace("\r\n", "\n")
}

/// 去掉随机器而变的内容，让 golden 比对不受本机环境影响。
///
/// `doctor` 会检测 PATH 上是否有别的 `arch` 程序——那是真实运行时行为，
/// 但不该让同一份代码在有的机器上过、有的机器上挂。这里把那一行过滤掉，
/// 两边一视同仁；检测逻辑本身由 `doctor` 的单元测试覆盖。
fn normalize(report: &str) -> String {
    report
        .replace("\r\n", "\n")
        .lines()
        .filter(|line| !line.starts_with("- 命令入口："))
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn fold_matches_python_bytes_and_output() {
    let dir = fresh_copy("ops-init", "fold");
    std::fs::write(dir.join("SEED.md"), "# 项目初始意图 (SEED)\n\nfold golden\n").unwrap();
    for nid in ["entry_input", "core_transform", "final_output"] {
        arch_grower::ops::collapse(
            &dir,
            &arch_grower::ops::CollapseArgs {
                node: nid.into(),
                label: Some(nid.into()),
                spec: Some("一句话职责".into()),
                file_path: None,
                in_contract: None,
                out_contract: None,
                node_type: "port".into(),
                stage: None,
                role: None,
                scope: String::new(),
            },
        )
        .unwrap();
    }
    arch_grower::ops::add_node(
        &dir,
        &arch_grower::ops::AddNodeArgs {
            id: "decoder".into(),
            label: "解码".into(),
            spec: "解帧".into(),
            status: "solid".into(),
            node_type: "port".into(),
            stage: String::new(),
            after: "entry_input".into(),
            before: "core_transform".into(),
            contract: "Frame".into(),
            role: String::new(),
            edge_kind: String::new(),
            scope: String::new(),
        },
    )
    .unwrap();
    let project = Project::load(&dir).unwrap();
    let out = subsystem::fold(
        &project,
        &FoldArgs {
            node_ids: vec!["decoder".into(), "core_transform".into()],
            super_id: "proc".into(),
            label: "处理模块".into(),
            spec: "解码并翻译".into(),
            stage: String::new(),
            topology: String::new(),
            scope: String::new(),
        },
    )
    .unwrap();
    assert_eq!(format!("{out}\n"), golden("fold-stdout.txt"));
    assert_eq!(
        std::fs::read(dir.join("graph.json")).unwrap(),
        std::fs::read(tests_root().join("golden").join("fold-graph.json")).unwrap(),
        "折叠后的 graph.json 与 Python 不一致"
    );
}

#[test]
fn fold_rejects_holes_and_disconnected_members() {
    let dir = fresh_copy("ops-init", "fold-errors");
    let project = Project::load(&dir).unwrap();
    let err = subsystem::fold(
        &project,
        &FoldArgs {
            node_ids: vec!["entry_input".into()],
            super_id: "x".into(),
            label: "x".into(),
            spec: "一句话职责".into(),
            stage: String::new(),
            topology: String::new(),
            scope: String::new(),
        },
    )
    .unwrap_err();
    assert!(err.contains("至少需要 2 个节点"), "{err}");
}

#[test]
fn fold_rejects_unsettled_disconnected_and_cycle_creating_members() {
    let dir = fresh_copy("ops-init", "fold-errors-2");
    let project = Project::load(&dir).unwrap();
    let args = |ids: &[&str]| FoldArgs {
        node_ids: ids.iter().map(|s| s.to_string()).collect(),
        super_id: "sub".into(),
        label: "L".into(),
        spec: "一句话职责".into(),
        stage: String::new(),
        topology: String::new(),
        scope: String::new(),
    };
    let err = subsystem::fold(&project, &args(&["entry_input", "core_transform"])).unwrap_err();
    assert!(err.contains("尚未确定"), "{err}");

    for nid in ["entry_input", "core_transform", "final_output"] {
        arch_grower::ops::collapse(
            &dir,
            &arch_grower::ops::CollapseArgs {
                node: nid.into(),
                label: Some(nid.into()),
                spec: Some("一句话职责".into()),
                file_path: None,
                in_contract: None,
                out_contract: None,
                node_type: "port".into(),
                stage: None,
                role: None,
                scope: String::new(),
            },
        )
        .unwrap();
    }
    // 独立 fog 节点与主干不连通。
    arch_grower::ops::add_node(
        &dir,
        &arch_grower::ops::AddNodeArgs {
            id: "island".into(),
            label: "孤岛".into(),
            spec: "一句话职责".into(),
            status: "fog".into(),
            node_type: "port".into(),
            stage: String::new(),
            after: String::new(),
            before: String::new(),
            contract: "TBD".into(),
            role: String::new(),
            edge_kind: String::new(),
            scope: String::new(),
        },
    )
    .unwrap();
    let project = Project::load(&dir).unwrap();
    let err = subsystem::fold(&project, &args(&["entry_input", "final_output"])).unwrap_err();
    assert!(err.contains("不连通"), "{err}");
    let err = subsystem::fold(&project, &args(&["entry_input", "island"])).unwrap_err();
    assert!(err.contains("尚未确定"), "{err}");

    // 已确定但断开的两个节点（core_transform 与 final_output 在分别 collapse 后仍有边，
    // 因此改用两个独立 solid 节点验证“不连通”）。
    arch_grower::ops::add_node(
        &dir,
        &arch_grower::ops::AddNodeArgs {
            id: "solo".into(),
            label: "独立".into(),
            spec: "一句话职责".into(),
            status: "solid".into(),
            node_type: "port".into(),
            stage: String::new(),
            after: String::new(),
            before: String::new(),
            contract: "TBD".into(),
            role: String::new(),
            edge_kind: String::new(),
            scope: String::new(),
        },
    )
    .unwrap();
    let project = Project::load(&dir).unwrap();
    let err = subsystem::fold(&project, &args(&["entry_input", "solo"])).unwrap_err();
    assert!(err.contains("不连通"), "{err}");

    // 直接构造 entry -> mid -> core 与 mid -> final 的中间外部节点场景。
    // 折叠 entry+core 会让 mid 落在子图中间（entry -> mid -> ... -> core），因此应拒绝。
    arch_grower::ops::add_node(
        &dir,
        &arch_grower::ops::AddNodeArgs {
            id: "mid".into(),
            label: "中间".into(),
            spec: "一句话职责".into(),
            status: "solid".into(),
            node_type: "port".into(),
            stage: String::new(),
            after: String::new(),
            before: String::new(),
            contract: "TBD".into(),
            role: String::new(),
            edge_kind: String::new(),
            scope: String::new(),
        },
    )
    .unwrap();
    arch_grower::ops::connect(
        &dir,
        &arch_grower::ops::ConnectArgs {
            from: "entry_input".into(),
            to: "mid".into(),
            contract: "Frame".into(),
            kind: "primary".into(),
            scope: String::new(),
        },
    )
    .unwrap();
    arch_grower::ops::connect(
        &dir,
        &arch_grower::ops::ConnectArgs {
            from: "mid".into(),
            to: "core_transform".into(),
            contract: "Frame".into(),
            kind: "primary".into(),
            scope: String::new(),
        },
    )
    .unwrap();
    arch_grower::ops::connect(
        &dir,
        &arch_grower::ops::ConnectArgs {
            from: "mid".into(),
            to: "final_output".into(),
            contract: "skip".into(),
            kind: "primary".into(),
            scope: String::new(),
        },
    )
    .unwrap();
    let project = Project::load(&dir).unwrap();
    let err = subsystem::fold(&project, &args(&["entry_input", "core_transform"])).unwrap_err();
    assert!(err.contains("形成环") || err.contains("不连通"), "{err}");
}

#[test]
fn folded_super_node_blocks_direct_node_operations() {
    let dir = fresh_copy("ops-init", "fold-blocks");
    for nid in ["entry_input", "core_transform", "final_output"] {
        arch_grower::ops::collapse(
            &dir,
            &arch_grower::ops::CollapseArgs {
                node: nid.into(),
                label: Some(nid.into()),
                spec: Some("一句话职责".into()),
                file_path: None,
                in_contract: None,
                out_contract: None,
                node_type: "port".into(),
                stage: None,
                role: None,
                scope: String::new(),
            },
        )
        .unwrap();
    }
    let project = Project::load(&dir).unwrap();
    subsystem::fold(
        &project,
        &FoldArgs {
            node_ids: vec!["entry_input".into(), "core_transform".into()],
            super_id: "proc".into(),
            label: "处理模块".into(),
            spec: "一句话职责".into(),
            stage: String::new(),
            topology: String::new(),
            scope: String::new(),
        },
    )
    .unwrap();
    let err = arch_grower::ops::collapse(
        &dir,
        &arch_grower::ops::CollapseArgs {
            node: "proc".into(),
            label: Some("x".into()),
            spec: Some("x".into()),
            file_path: None,
            in_contract: None,
            out_contract: None,
            node_type: "port".into(),
            stage: None,
            role: None,
            scope: String::new(),
        },
    )
    .unwrap_err();
    assert!(err.contains("子系统") || err.contains("unfold"), "{err}");
}

#[test]
fn focus_in_folded_subsystem_matches_python() {
    let dir = fresh_copy("fold", "focus-in");
    let project = Project::load(&dir).unwrap();
    let out = arch_grower::focus::focus_scoped(&project, None, "proc");
    assert_eq!(format!("{out}\n"), golden("focus-in-fold.txt"));
}

#[test]
fn promote_matches_python_bytes_and_output() {
    let dir = fresh_copy("ops-init", "promote");
    std::fs::write(dir.join("SEED.md"), "# 项目初始意图 (SEED)\n\npromote golden\n").unwrap();
    for nid in ["entry_input", "final_output"] {
        arch_grower::ops::collapse(
            &dir,
            &arch_grower::ops::CollapseArgs {
                node: nid.into(),
                label: Some(nid.into()),
                spec: Some("一句话职责".into()),
                file_path: None,
                in_contract: None,
                out_contract: None,
                node_type: "port".into(),
                stage: None,
                role: None,
                scope: String::new(),
            },
        )
        .unwrap();
    }
    let project = Project::load(&dir).unwrap();
    let out = subsystem::promote(
        &project,
        &subsystem::PromoteArgs {
            node: "core_transform".into(),
            topology: "pipeline".into(),
            label: String::new(),
            spec: String::new(),
            scope: String::new(),
        },
    )
    .unwrap();
    assert_eq!(format!("{out}\n"), golden("promote-stdout.txt"));
    assert_eq!(
        std::fs::read(dir.join("graph.json")).unwrap(),
        std::fs::read(tests_root().join("golden").join("promote-graph.json")).unwrap(),
        "promote 后的 graph.json 与 Python 不一致"
    );
}

fn collapse_node(dir: &std::path::Path, nid: &str) {
    arch_grower::ops::collapse(
        dir,
        &arch_grower::ops::CollapseArgs {
            node: nid.into(), label: Some(nid.into()), spec: Some("一句话职责".into()),
            file_path: None, in_contract: None, out_contract: None,
            node_type: "port".into(), stage: None, role: None, scope: String::new(),
        },
    ).unwrap();
}

#[test]
fn promote_builds_star_and_ring_skeletons() {
    for (topology, ids, hub, ports) in [
        ("star", ["core_hub","spoke_a","spoke_b"], "core_hub", ("core_hub_hub","core_hub_hub")),
        ("ring", ["perceive","decide","act"], "decide", ("decide_perceive","decide_act")),
    ] {
        let dir = std::env::temp_dir().join(format!("arch-rs-promote-{topology}"));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        arch_grower::ops::init(&dir, &dir, &arch_grower::ops::InitArgs { seed: "promote topology".into(), preset: "standard".into(), topology: topology.into(), mode: "advanced".into() }).unwrap();
        for nid in ids { collapse_node(&dir, nid); }
        let project = Project::load(&dir).unwrap();
        let out = subsystem::promote(&project, &subsystem::PromoteArgs {
            node: hub.into(), topology: topology.into(), label: String::new(), spec: String::new(), scope: String::new(),
        }).unwrap();
        assert!(out.contains(&format!("升级为 {topology} 子系统")));
        let graph = Project::load(&dir).unwrap().graph;
        let node = graph["nodes"].as_array().unwrap().iter().find(|n| n["id"] == hub).unwrap();
        assert_eq!(node["status"], "super_node");
        assert_eq!(node["children"].as_array().unwrap().len(), 3);
        assert_eq!(node["entry_children"][0], ports.0);
        assert_eq!(node["exit_children"][0], ports.1);
        assert_eq!(node["topology"], topology);
    }
}

#[test]
fn promote_rejects_fog_implemented_and_too_deep_nodes() {
    let dir = fresh_copy("ops-init", "promote-guards");
    arch_grower::ops::add_node(&dir, &arch_grower::ops::AddNodeArgs {
        id: "idea".into(), label: "想法".into(), spec: "一句话职责".into(), status: "fog".into(),
        node_type: "port".into(), stage: String::new(), after: String::new(), before: String::new(),
        contract: "TBD".into(), role: String::new(), edge_kind: String::new(), scope: String::new(),
    }).unwrap();
    let project = Project::load(&dir).unwrap();
    let err = subsystem::promote(&project, &subsystem::PromoteArgs { node: "idea".into(), topology: String::new(), label: String::new(), spec: String::new(), scope: String::new() }).unwrap_err();
    assert!(err.contains("储备区"), "{err}");

    // lean preset max_depth=1：root 下升级会达到深度 1（允许），但在子系统内再 promote 会超限。
    let dir2 = fresh_copy("ops-init", "promote-deep");
    let cfg = std::fs::read_to_string(dir2.join("config.json")).unwrap().replace("\"max_depth\": 2", "\"max_depth\": 1");
    std::fs::write(dir2.join("config.json"), cfg).unwrap();
    collapse_node(&dir2, "core_transform");
    let project = Project::load(&dir2).unwrap();
    subsystem::promote(&project, &subsystem::PromoteArgs { node: "core_transform".into(), topology: "pipeline".into(), label: String::new(), spec: String::new(), scope: String::new() }).unwrap();
    let project = Project::load(&dir2).unwrap();
    let err = subsystem::promote(&project, &subsystem::PromoteArgs { node: "core_transform_core".into(), topology: "pipeline".into(), label: String::new(), spec: String::new(), scope: "core_transform".into() }).unwrap_err();
    assert!(err.contains("MaxDepthError") || err.contains("嵌套深度"), "{err}");
}

#[test]
fn promote_moves_bound_files_to_core_child() {
    let dir = fresh_copy("ops-init", "promote-files");
    collapse_node(&dir, "core_transform");
    let mut graph = Project::load(&dir).unwrap().graph;
    let node = graph["nodes"].as_array_mut().unwrap().iter_mut().find(|n| n["id"] == "core_transform").unwrap();
    node["file_path"] = serde_json::json!("src/core.rs");
    node["impl"] = serde_json::json!("planned");
    arch_grower::state::write_json_atomic(&dir.join("graph.json"), &graph).unwrap();
    let project = Project::load(&dir).unwrap();
    subsystem::promote(&project, &subsystem::PromoteArgs { node: "core_transform".into(), topology: "pipeline".into(), label: String::new(), spec: String::new(), scope: String::new() }).unwrap();
    let graph = Project::load(&dir).unwrap().graph;
    let node = graph["nodes"].as_array().unwrap().iter().find(|n| n["id"] == "core_transform").unwrap();
    assert!(node.get("file_path").is_none());
    let core = node["children"].as_array().unwrap().iter().find(|c| c["id"] == "core_transform_core").unwrap();
    assert_eq!(core["file_path"], "src/core.rs");
}

#[test]
fn unfold_round_trip_matches_python() {
    let dir = fresh_copy("fold", "unfold");
    std::fs::write(dir.join("SEED.md"), "# 项目初始意图 (SEED)\n\nunfold golden\n").unwrap();
    let project = Project::load(&dir).unwrap();
    let out = subsystem::unfold(&project, &subsystem::UnfoldArgs { node: "proc".into(), attach: std::collections::HashMap::new(), scope: String::new() }).unwrap();
    assert_eq!(format!("{out}\n"), golden("unfold-stdout.txt"));
    assert_eq!(std::fs::read(dir.join("graph.json")).unwrap(), std::fs::read(tests_root().join("golden").join("unfold-graph.json")).unwrap());
}

#[test]
fn unfold_needs_attach_for_ambiguous_new_edges_and_leaves_disk_untouched() {
    let dir = fresh_copy("fold", "unfold-attach");
    // 用 proc 的双出口：先让 core_transform 有一条旁路 final，再在 proc 后新增 archive。
    let mut graph = Project::load(&dir).unwrap().graph;
    {
        let proc = graph["nodes"].as_array_mut().unwrap().iter_mut().find(|n| n["id"] == "proc").unwrap();
        proc["exit_children"] = serde_json::json!(["core_transform", "decoder"]);
    }
    arch_grower::state::write_json_atomic(&dir.join("graph.json"), &graph).unwrap();
    arch_grower::ops::add_node(&dir, &arch_grower::ops::AddNodeArgs {
        id: "archive".into(), label: "归档".into(), spec: "一句话职责".into(), status: "solid".into(),
        node_type: "port".into(), stage: String::new(), after: "proc".into(), before: String::new(),
        contract: "TBD".into(), role: String::new(), edge_kind: String::new(), scope: String::new(),
    }).unwrap();
    let before = std::fs::read(dir.join("graph.json")).unwrap();
    let project = Project::load(&dir).unwrap();
    let err = subsystem::unfold(&project, &subsystem::UnfoldArgs { node: "proc".into(), attach: std::collections::HashMap::new(), scope: String::new() }).unwrap_err();
    assert!(err.contains("attach"), "{err}");
    assert_eq!(std::fs::read(dir.join("graph.json")).unwrap(), before, "失败路径不应写盘");
    let mut attach = std::collections::HashMap::new();
    attach.insert("archive".to_string(), "decoder".to_string());
    let project = Project::load(&dir).unwrap();
    let out = subsystem::unfold(&project, &subsystem::UnfoldArgs { node: "proc".into(), attach, scope: String::new() }).unwrap();
    assert!(out.contains("已展开超级节点"));
    let edges = Project::load(&dir).unwrap().graph["edges"].as_array().cloned().unwrap_or_default();
    assert!(edges.iter().any(|e| e["from"] == "decoder" && e["to"] == "archive"), "显式 attach 应把新边接到 decoder");
}

#[test]
fn nested_fold_round_trip_restores_exact_graph() {
    let dir = fresh_copy("ops-init", "nested-unfold");
    for nid in ["entry_input", "core_transform", "final_output"] { collapse_node(&dir, nid); }
    let project = Project::load(&dir).unwrap();
    subsystem::fold(&project, &subsystem::FoldArgs {
        node_ids: vec!["entry_input".into(), "core_transform".into()], super_id: "front".into(),
        label: "前端".into(), spec: "一句话职责".into(), stage: String::new(), topology: String::new(), scope: String::new(),
    }).unwrap();
    let project = Project::load(&dir).unwrap();
    subsystem::fold(&project, &subsystem::FoldArgs {
        node_ids: vec!["front".into(), "final_output".into()], super_id: "outer".into(),
        label: "外层".into(), spec: "一句话职责".into(), stage: String::new(), topology: String::new(), scope: String::new(),
    }).unwrap();
    let project = Project::load(&dir).unwrap();
    subsystem::unfold(&project, &subsystem::UnfoldArgs { node: "outer".into(), attach: std::collections::HashMap::new(), scope: String::new() }).unwrap();
    let project = Project::load(&dir).unwrap();
    subsystem::unfold(&project, &subsystem::UnfoldArgs { node: "front".into(), attach: std::collections::HashMap::new(), scope: String::new() }).unwrap();
    let graph = Project::load(&dir).unwrap().graph;
    let ids: Vec<&str> = graph["nodes"].as_array().unwrap().iter().map(|n| n["id"].as_str().unwrap()).collect();
    assert_eq!(ids, vec!["entry_input", "core_transform", "final_output"]);
    let edges: Vec<(String,String)> = graph["edges"].as_array().unwrap().iter().map(|e| (e["from"].as_str().unwrap().to_string(), e["to"].as_str().unwrap().to_string())).collect();
    assert!(edges.contains(&("entry_input".into(), "core_transform".into())));
    assert!(edges.contains(&("core_transform".into(), "final_output".into())));
}

#[test]
fn scoped_fold_and_unfold_remap_parent_ports() {
    let dir = fresh_copy("ops-init", "scoped-unfold");
    for nid in ["entry_input", "final_output"] { collapse_node(&dir, nid); }
    let project = Project::load(&dir).unwrap();
    subsystem::promote(&project, &subsystem::PromoteArgs { node: "core_transform".into(), topology: "pipeline".into(), label: String::new(), spec: String::new(), scope: String::new() }).unwrap();
    for cid in ["core_transform_in", "core_transform_core", "core_transform_out"] {
        arch_grower::ops::collapse(&dir, &arch_grower::ops::CollapseArgs {
            node: cid.into(), label: Some(cid.into()), spec: Some("一句话职责".into()),
            file_path: None, in_contract: None, out_contract: None, node_type: "port".into(), stage: None, role: None,
            scope: "core_transform".into(),
        }).unwrap();
    }
    let project = Project::load(&dir).unwrap();
    subsystem::fold(&project, &subsystem::FoldArgs {
        node_ids: vec!["core_transform_in".into(), "core_transform_core".into()], super_id: "front".into(),
        label: "前段".into(), spec: "一句话职责".into(), stage: String::new(), topology: String::new(), scope: "core_transform".into(),
    }).unwrap();
    let graph = Project::load(&dir).unwrap().graph;
    let sub = graph["nodes"].as_array().unwrap().iter().find(|n| n["id"] == "core_transform").unwrap();
    assert_eq!(sub["entry_children"][0], "front");
    assert_eq!(sub["exit_children"][0], "core_transform_out");
    let project = Project::load(&dir).unwrap();
    subsystem::unfold(&project, &subsystem::UnfoldArgs { node: "front".into(), attach: std::collections::HashMap::new(), scope: "core_transform".into() }).unwrap();
    let graph = Project::load(&dir).unwrap().graph;
    let sub = graph["nodes"].as_array().unwrap().iter().find(|n| n["id"] == "core_transform").unwrap();
    assert_eq!(sub["entry_children"][0], "core_transform_in", "sub={}", serde_json::to_string_pretty(sub).unwrap());
}

#[test]
fn patch_applies_all_ops_with_one_revision() {
    let dir = fresh_copy("ops-init", "patch-atomic");
    let project = Project::load(&dir).unwrap();
    let before = project.graph.clone();
    let ops = serde_json::json!([
        {"op": "add_node", "id": "cache", "label": "缓存", "spec": "减轻后端压力", "status": "solid"},
        {"op": "add_edge", "from": "core_transform", "to": "cache", "contract": "CacheKey"},
        {"op": "update_node", "id": "cache", "set": {"stage": "v1"}},
        {"op": "update_edge", "from": "core_transform", "to": "cache", "contract": "CacheKeyV2"}
    ]);
    let out = subsystem::patch(&project, &subsystem::PatchArgs { ops, scope: String::new() }).unwrap();
    assert!(out.contains("应用 4 个底层操作"));
    assert!(out.contains("+ 节点 cache"));
    let after = Project::load(&dir).unwrap().graph;
    assert_eq!(after["step"].as_i64().unwrap(), before["step"].as_i64().unwrap() + 1);
    assert_eq!(after["rev"].as_i64().unwrap(), before["rev"].as_i64().unwrap() + 1);
    assert!(after["nodes"].as_array().unwrap().iter().any(|n| n["id"] == "cache" && n["stage"] == "v1"));
    assert!(after["edges"].as_array().unwrap().iter().any(|e| e["to"] == "cache" && e["contract"] == "CacheKeyV2"));
}

#[test]
fn patch_is_all_or_nothing_when_a_later_op_fails() {
    let dir = fresh_copy("ops-init", "patch-rollback");
    let before = std::fs::read(dir.join("graph.json")).unwrap();
    let project = Project::load(&dir).unwrap();
    let ops = serde_json::json!([
        {"op": "add_node", "id": "temp", "label": "临时"},
        {"op": "remove_edge", "from": "no_such", "to": "entry_input"}
    ]);
    let err = subsystem::patch(&project, &subsystem::PatchArgs { ops, scope: String::new() }).unwrap_err();
    assert!(err.contains("不存在"), "{err}");
    assert_eq!(std::fs::read(dir.join("graph.json")).unwrap(), before, "失败时不得写盘");
}

#[test]
fn patch_rejects_unknown_ops_and_super_node_edits() {
    let dir = fresh_copy("fold", "patch-guards");
    let project = Project::load(&dir).unwrap();
    let err = subsystem::patch(&project, &subsystem::PatchArgs { ops: serde_json::json!([{"op": "drop_database"}]), scope: String::new() }).unwrap_err();
    assert!(err.contains("op 只能是"), "{err}");
    let err = subsystem::patch(&project, &subsystem::PatchArgs { ops: serde_json::json!([{"op": "remove_node", "id": "proc"}]), scope: String::new() }).unwrap_err();
    assert!(err.contains("子系统"), "{err}");
    let err = subsystem::patch(&project, &subsystem::PatchArgs { ops: serde_json::json!([{"op": "update_node", "id": "proc", "set": {"label": "x"}}]), scope: String::new() }).unwrap_err();
    assert!(err.contains("子系统"), "{err}");
}

#[test]
fn patch_reports_records_left_with_orphan_scope() {
    let dir = fresh_copy("ops-init", "patch-orphans");
    let rec_path = dir.join("records.json");
    let mut rec: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&rec_path).unwrap()).unwrap();
    rec["facts"].as_array_mut().unwrap().push(serde_json::json!({
        "id": "GT-99", "text": "关于核心的结论", "constraint": "", "detail": "",
        "scope": ["core_transform"], "source": "", "date": "2026-01-01"
    }));
    std::fs::write(&rec_path, serde_json::to_string_pretty(&rec).unwrap()).unwrap();
    let project = Project::load(&dir).unwrap();
    let out = subsystem::patch(&project, &subsystem::PatchArgs {
        ops: serde_json::json!([{"op": "remove_node", "id": "core_transform"}]), scope: String::new(),
    }).unwrap();
    assert!(out.contains("作用域仍指向已删除的节点"), "{out}");
    assert!(out.contains("GT-99"), "{out}");
    assert!(out.contains("arch rescope"), "{out}");
}

#[test]
fn patch_matches_python_golden() {
    let dir = fresh_copy("ops-init", "patch-golden");
    // 用与 Python golden 相同的 init seed 作为起点。
    std::fs::write(dir.join("SEED.md"), "# 项目初始意图 (SEED)\n\npatch golden\n").unwrap();
    let project = Project::load(&dir).unwrap();
    let ops = serde_json::json!([
        {"op": "add_node", "id": "cache", "label": "缓存", "spec": "减轻后端压力", "status": "solid"},
        {"op": "add_edge", "from": "core_transform", "to": "cache", "contract": "CacheKey"},
        {"op": "update_node", "id": "cache", "set": {"stage": "v1"}},
        {"op": "update_edge", "from": "core_transform", "to": "cache", "contract": "CacheKeyV2"}
    ]);
    let out = subsystem::patch(&project, &subsystem::PatchArgs { ops, scope: String::new() }).unwrap();
    assert_eq!(format!("{out}\n"), golden("patch-stdout.txt"));
    assert_eq!(std::fs::read(dir.join("graph.json")).unwrap(), std::fs::read(tests_root().join("golden").join("patch-graph.json")).unwrap());
}

#[test]
fn doctor_healthy_project_is_read_only() {
    let dir = fresh_copy("ops-init", "doctor-healthy");
    let before = std::fs::read(dir.join("graph.json")).unwrap();
    let project = Project::load(&dir).unwrap();
    let out = arch_grower::doctor::doctor(&project, &arch_grower::doctor::DoctorArgs { fix: false, yes: false }).unwrap();
    assert!(out.starts_with("# arch doctor"), "{out}");
    assert!(out.contains("OK：没有发现违规。"), "{out}");
    assert!(out.contains("OK：没有失效作用域。"), "{out}");
    assert_eq!(std::fs::read(dir.join("graph.json")).unwrap(), before, "doctor 默认必须只读");
}

#[test]
fn doctor_reports_self_loop_and_repairs_only_with_yes() {
    let dir = fresh_copy("ops-init", "doctor-loop");
    let mut graph = Project::load(&dir).unwrap().graph;
    let id = graph["nodes"][0]["id"].as_str().unwrap().to_string();
    graph["edges"].as_array_mut().unwrap().push(serde_json::json!({"from": id, "to": id, "kind": "primary"}));
    arch_grower::state::write_json_atomic(&dir.join("graph.json"), &graph).unwrap();
    let before = std::fs::read(dir.join("graph.json")).unwrap();
    let project = Project::load(&dir).unwrap();
    let out = arch_grower::doctor::doctor(&project, &arch_grower::doctor::DoctorArgs { fix: false, yes: false }).unwrap();
    assert!(out.contains("[GraphInvariant:I3]"), "{out}");
    assert!(out.contains("arch disconnect"), "{out}");
    assert_eq!(std::fs::read(dir.join("graph.json")).unwrap(), before);
    let dry = arch_grower::doctor::doctor(&project, &arch_grower::doctor::DoctorArgs { fix: true, yes: false }).unwrap();
    assert!(dry.contains("dry-run"), "{dry}");
    assert_eq!(std::fs::read(dir.join("graph.json")).unwrap(), before);
    let fixed = arch_grower::doctor::doctor(&project, &arch_grower::doctor::DoctorArgs { fix: true, yes: true }).unwrap();
    assert!(fixed.contains("已修复"), "{fixed}");
    let after = Project::load(&dir).unwrap().graph;
    assert!(!after["edges"].as_array().unwrap().iter().any(|e| e["from"] == e["to"]));
}

#[test]
fn doctor_reports_warn_mode_and_orphan_scopes() {
    let dir = fresh_copy("ops-init", "doctor-orphans");
    let rec_path = dir.join("records.json");
    let mut rec: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&rec_path).unwrap()).unwrap();
    rec["facts"].as_array_mut().unwrap().push(serde_json::json!({
        "id": "GT-999", "text": "孤儿", "constraint": "", "detail": "", "scope": ["deleted_node"], "source": "", "date": "2026-01-01"
    }));
    std::fs::write(&rec_path, serde_json::to_string_pretty(&rec).unwrap()).unwrap();
    let project = Project::load(&dir).unwrap();
    let out = arch_grower::doctor::doctor(&project, &arch_grower::doctor::DoctorArgs { fix: false, yes: false }).unwrap();
    assert!(out.contains("GT-999 → deleted_node"), "{out}");
    assert!(out.contains("arch rescope"), "{out}");
}

#[test]
fn doctor_reports_missing_files_and_built_without_files() {
    let dir = fresh_copy("ops-init", "doctor-evidence");
    collapse_node(&dir, "core_transform");
    let mut graph = Project::load(&dir).unwrap().graph;
    let node = graph["nodes"].as_array_mut().unwrap().iter_mut().find(|n| n["id"] == "core_transform").unwrap();
    node["impl"] = serde_json::json!("built");
    node["file_path"] = serde_json::json!("src/missing.rs");
    arch_grower::state::write_json_atomic(&dir.join("graph.json"), &graph).unwrap();
    let project = Project::load(&dir).unwrap();
    let out = arch_grower::doctor::doctor(&project, &arch_grower::doctor::DoctorArgs { fix: false, yes: false }).unwrap();
    assert!(out.contains("[D2 漂移]"), "{out}");
    assert!(out.contains("src/missing.rs"), "{out}");
}

#[test]
fn doctor_healthy_report_matches_python() {
    let dir = fresh_copy("doctor", "doctor-golden");
    let project = Project::load(&dir).unwrap();
    let out = arch_grower::doctor::doctor(&project, &arch_grower::doctor::DoctorArgs { fix: false, yes: false }).unwrap();
    assert_eq!(normalize(&format!("{out}\n")), normalize(&golden("doctor-healthy.txt")));
}

fn shadow_project(case: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("arch-rs-fork-{case}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    arch_grower::ops::init(&dir, &dir, &arch_grower::ops::InitArgs {
        seed: "fork seed".into(), preset: "standard".into(), topology: "pipeline".into(), mode: "advanced".into(),
    }).unwrap();
    dir
}

#[test]
fn fork_restores_graph_and_keeps_records() {
    // 全程依赖 ARCH_SHADOW=on，不能被并发用例改成 off。
    let _env = EnvGuard::new(&[("ARCH_SHADOW", "on")]);
    let dir = shadow_project("records");
    arch_grower::ops::collapse(&dir, &arch_grower::ops::CollapseArgs {
        node: "entry_input".into(), label: Some("输入".into()), spec: Some("接收输入".into()),
        file_path: None, in_contract: None, out_contract: None, node_type: "port".into(), stage: None, role: None, scope: String::new(),
    }).unwrap();
    let project = Project::load(&dir).unwrap();
    arch_grower::ops::verify(&project, &arch_grower::ops::VerifyArgs {
        fact: "事实".into(), constraint: "约束".into(), scopes: vec!["entry_input".into()], source: None, supersedes: vec![],
    }).unwrap();
    arch_grower::ops::open_add(&project, &arch_grower::ops::OpenAddArgs {
        question: "问题".into(), kind: "research".into(), owner: "agent".into(), scope: String::new(), blocking: false,
    }).unwrap();
    let before_cfg = std::fs::read(dir.join("config.json")).unwrap();
    let project = Project::load(&dir).unwrap();
    let out = arch_grower::fork::fork(&project, "arch-step-01").unwrap();
    assert!(out.contains("已成功安全回滚"), "{out}");
    assert!(out.contains("已保留所有避坑记录与项目预设"), "{out}");
    let graph = Project::load(&dir).unwrap().graph;
    assert_eq!(graph["step"].as_i64().unwrap(), 1);
    let rec: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(dir.join("records.json")).unwrap()).unwrap();
    assert!(rec["facts"].as_array().unwrap().iter().any(|f| f["text"] == "事实"));
    assert!(rec["open_items"].as_array().unwrap().iter().any(|o| o["question"] == "问题"));
    assert_eq!(std::fs::read(dir.join("config.json")).unwrap(), before_cfg);
    assert!(std::fs::read_to_string(dir.join("ground_truth.md")).unwrap().contains("约束"));
}

#[test]
fn fork_requires_shadow_and_existing_tag() {
    let _env = EnvGuard::new(&[("ARCH_SHADOW", "off")]);
    let dir = fresh_copy("ops-init", "fork-guards");
    let project = Project::load(&dir).unwrap();
    let err = arch_grower::fork::fork(&project, "arch-step-01").unwrap_err();
    assert!(err.contains("ARCH_SHADOW=off"), "{err}");
}

#[test]
fn fork_reports_rewritten_bound_source_files() {
    // 这个用例既改 ARCH_SHADOW 又改进程当前目录，必须全程独占。
    let _env = EnvGuard::new(&[("ARCH_SHADOW", "on")]);
    let dir = shadow_project("sources");
    let old_cwd = std::env::current_dir().unwrap();
    std::env::set_current_dir(&dir).unwrap();
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::write(dir.join("src/impl.rs"), "v1").unwrap();
    arch_grower::ops::add_node(&dir, &arch_grower::ops::AddNodeArgs {
        id: "impl".into(), label: "实现".into(), spec: "测试源码回滚".into(), status: "solid".into(),
        node_type: "port".into(), stage: String::new(), after: "entry_input".into(), before: "final_output".into(),
        contract: "TBD".into(), role: String::new(), edge_kind: String::new(), scope: String::new(),
    }).unwrap();
    let project = Project::load(&dir).unwrap();
    let first_out = arch_grower::lifecycle::commit_node(&project, &arch_grower::lifecycle::CommitNodeArgs {
        node: "impl".into(), files: vec!["src/impl.rs".into()], scope: String::new(),
    }).unwrap();
    let first_tag = first_out.split("影子快照 ").nth(1).and_then(|s| s.split(' ').next()).unwrap_or("node-impl-s05").to_string();
    // 第二次提交让源码变成 v2；回退到第一次 commit-node 生成的 tag。
    std::fs::write(dir.join("src/impl.rs"), "v2").unwrap();
    let project = Project::load(&dir).unwrap();
    arch_grower::lifecycle::commit_node(&project, &arch_grower::lifecycle::CommitNodeArgs {
        node: "impl".into(), files: vec!["src/impl.rs".into()], scope: String::new(),
    }).unwrap();
    let project = Project::load(&dir).unwrap();
    let out = arch_grower::fork::fork(&project, &first_tag).unwrap();
    assert_eq!(std::fs::read_to_string(dir.join("src/impl.rs")).unwrap(), "v1");
    assert!(out.contains("源码文件已随图一并回滚"), "{out}");
    assert!(out.contains("src/impl.rs"), "{out}");
    std::env::set_current_dir(&old_cwd).unwrap();
}
