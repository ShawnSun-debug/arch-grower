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
