//! 子系统对拍：fold / promote / unfold 与 Python 的字节和文案一致。

use arch_grower::model::Project;
use arch_grower::subsystem::{self, FoldArgs};
use std::path::{Path, PathBuf};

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

#[test]
fn fold_matches_python_bytes_and_output() {
    std::env::set_var("ARCH_SHADOW", "off");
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
    std::env::set_var("ARCH_SHADOW", "off");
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
    std::env::set_var("ARCH_SHADOW", "off");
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
    std::env::set_var("ARCH_SHADOW", "off");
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
    std::env::set_var("ARCH_SHADOW", "off");
    let dir = fresh_copy("fold", "focus-in");
    let project = Project::load(&dir).unwrap();
    let out = arch_grower::focus::focus_scoped(&project, None, "proc");
    assert_eq!(format!("{out}\n"), golden("focus-in-fold.txt"));
}

#[test]
fn promote_matches_python_bytes_and_output() {
    std::env::set_var("ARCH_SHADOW", "off");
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
    std::env::set_var("ARCH_SHADOW", "off");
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
    std::env::set_var("ARCH_SHADOW", "off");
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
    std::env::set_var("ARCH_SHADOW", "off");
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
    std::env::set_var("ARCH_SHADOW", "off");
    let dir = fresh_copy("fold", "unfold");
    std::fs::write(dir.join("SEED.md"), "# 项目初始意图 (SEED)\n\nunfold golden\n").unwrap();
    let project = Project::load(&dir).unwrap();
    let out = subsystem::unfold(&project, &subsystem::UnfoldArgs { node: "proc".into(), attach: std::collections::HashMap::new(), scope: String::new() }).unwrap();
    assert_eq!(format!("{out}\n"), golden("unfold-stdout.txt"));
    assert_eq!(std::fs::read(dir.join("graph.json")).unwrap(), std::fs::read(tests_root().join("golden").join("unfold-graph.json")).unwrap());
}

#[test]
fn unfold_needs_attach_for_ambiguous_new_edges_and_leaves_disk_untouched() {
    std::env::set_var("ARCH_SHADOW", "off");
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
    std::env::set_var("ARCH_SHADOW", "off");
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
    std::env::set_var("ARCH_SHADOW", "off");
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
