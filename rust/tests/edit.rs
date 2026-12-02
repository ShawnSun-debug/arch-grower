//! P2 对拍：`set-edge-contract` / `set-node-state` 的文案、图字节与快照标签。

use arch_grower::model::Project;
use arch_grower::ops;
use std::path::PathBuf;

fn manifest_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn golden(name: &str) -> String {
    let path = manifest_dir().join("tests").join("golden").join(name);
    std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("读 {name} 失败：{e}"))
        .replace("\r\n", "\n")
        .trim_end_matches('\n')
        .to_string()
}

fn copy_tree(src: &std::path::Path, dst: &std::path::Path) {
    std::fs::create_dir_all(dst).unwrap();
    for entry in std::fs::read_dir(src).unwrap() {
        let entry = entry.unwrap();
        let target = dst.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_tree(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).unwrap();
        }
    }
}

fn fixture(name: &str) -> PathBuf {
    let dst = std::env::temp_dir().join(format!("arch-rs-edit-{name}"));
    let _ = std::fs::remove_dir_all(&dst);
    copy_tree(
        &manifest_dir().join("tests").join("fixtures").join("ops-init"),
        &dst,
    );
    dst
}

#[test]
fn set_edge_contract_matches_python() {
    let dir = fixture("edges");
    let cases = [
        ("edit-edge-1.txt", "entry_input", "core_transform", "JSON schema v1", None),
        ("edit-edge-2.txt", "entry_input", "core_transform", "JSON schema v1", None),
        (
            "edit-edge-3.txt",
            "core_transform",
            "final_output",
            "X",
            Some("feedback"),
        ),
    ];
    for (name, from, to, contract, kind) in cases {
        let project = Project::load(&dir).unwrap();
        let text = ops::set_edge_contract(
            &project,
            &ops::SetEdgeContractArgs {
                from: from.into(),
                to: to.into(),
                contract: contract.into(),
                kind: kind.map(str::to_string),
            },
        )
        .unwrap();
        assert_eq!(text, golden(name), "{name} 输出不一致");
    }
}

#[test]
fn set_node_state_matches_python() {
    let dir = fixture("nodes");
    // golden 是在三次 set-edge-contract 之后录的，先复现同样的前置步骤。
    for (from, to, contract, kind) in [
        ("entry_input", "core_transform", "JSON schema v1", None),
        ("entry_input", "core_transform", "JSON schema v1", None),
        ("core_transform", "final_output", "X", Some("feedback")),
    ] {
        let project = Project::load(&dir).unwrap();
        ops::set_edge_contract(
            &project,
            &ops::SetEdgeContractArgs {
                from: from.into(),
                to: to.into(),
                contract: contract.into(),
                kind: kind.map(str::to_string),
            },
        )
        .unwrap();
    }
    let steps: Vec<(&str, ops::SetNodeStateArgs)> = vec![
        (
            "edit-node-1.txt",
            ops::SetNodeStateArgs {
                node: "core_transform".into(),
                impl_: Some("building".into()),
                verify: None,
                verify_date: None,
                refs: None,
                add_refs: vec![],
                drop_refs: vec![],
                file_paths: None,
            },
        ),
        (
            "edit-node-2.txt",
            ops::SetNodeStateArgs {
                node: "core_transform".into(),
                impl_: None,
                verify: Some("unit".into()),
                verify_date: Some("2024-05-01".into()),
                refs: None,
                add_refs: vec![],
                drop_refs: vec![],
                file_paths: Some(vec!["src/core.py".into()]),
            },
        ),
        (
            "edit-node-3.txt",
            ops::SetNodeStateArgs {
                node: "core_transform".into(),
                impl_: None,
                verify: None,
                verify_date: None,
                refs: None,
                add_refs: vec!["docs/a.md".into()],
                drop_refs: vec![],
                file_paths: None,
            },
        ),
        (
            "edit-node-4.txt",
            ops::SetNodeStateArgs {
                node: "core_transform".into(),
                impl_: None,
                verify: None,
                verify_date: None,
                refs: None,
                add_refs: vec!["docs/a.md".into()],
                drop_refs: vec![],
                file_paths: None,
            },
        ),
    ];
    for (name, args) in steps {
        let project = Project::load(&dir).unwrap();
        let text = ops::set_node_state(&project, &args).unwrap();
        assert_eq!(text, golden(name), "{name} 输出不一致");
    }

    let project = Project::load(&dir).unwrap();
    let err = ops::set_node_state(
        &project,
        &ops::SetNodeStateArgs {
            node: "core_transform".into(),
            impl_: None,
            verify: None,
            verify_date: None,
            refs: None,
            add_refs: vec![],
            drop_refs: vec!["docs/nope.md".into()],
            file_paths: None,
        },
    )
    .unwrap_err();
    let expected = golden("edit-node-5.txt");
    let expected = expected.strip_prefix("ERROR: ").unwrap_or(&expected);
    assert_eq!(err, expected);

    let graph = std::fs::read(dir.join("graph.json")).unwrap();
    let expect_graph = std::fs::read(
        manifest_dir()
            .join("tests")
            .join("golden")
            .join("edit-final-graph.json"),
    )
    .unwrap();
    assert_eq!(
        String::from_utf8_lossy(&graph),
        String::from_utf8_lossy(&expect_graph),
        "最终 graph.json 不一致"
    );

    for tag in ["state-core_transform-s04", "state-core_transform-s05", "state-core_transform-s06"] {
        assert!(
            dir.join("shadow.git").join("refs").join("tags").join(tag).exists(),
            "缺少标签 {tag}"
        );
    }
}

#[test]
fn set_node_state_rejects_super_node_and_bad_levels() {
    let dir = fixture("invalid");
    let project = Project::load(&dir).unwrap();
    let err = ops::set_node_state(
        &project,
        &ops::SetNodeStateArgs {
            node: "nope".into(),
            impl_: None,
            verify: None,
            verify_date: None,
            refs: None,
            add_refs: vec![],
            drop_refs: vec![],
            file_paths: None,
        },
    )
    .unwrap_err();
    assert_eq!(err, "节点 'nope' 不存在。");

    let err = ops::set_node_state(
        &project,
        &ops::SetNodeStateArgs {
            node: "core_transform".into(),
            impl_: Some("done".into()),
            verify: None,
            verify_date: None,
            refs: None,
            add_refs: vec![],
            drop_refs: vec![],
            file_paths: None,
        },
    )
    .unwrap_err();
    assert_eq!(err, "impl 只能是 planned / building / built，收到：done");
}
