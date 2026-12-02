//! 不变式：合法 fixture 必须零违规；坏图必须在 strict 模式被拒绝且不写盘。
//!
//! 文案与 Python 对齐（`[GraphInvariant:CODE] path: message`），
//! 这里断言的是每类坏图对应的 code 与关键片段，避免逐字复制长报错。

use arch_grower::{invariants, model::Project, ops};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

fn root() -> PathBuf {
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

fn fresh_ops(name: &str) -> PathBuf {
    let dst = std::env::temp_dir().join(format!("arch-rs-inv-{name}"));
    let _ = std::fs::remove_dir_all(&dst);
    copy_dir(&root().join("fixtures").join("ops-init"), &dst);
    dst
}

#[test]
fn valid_fixtures_have_no_errors() {
    for name in ["basic", "rich", "ring", "star"] {
        let dir = root().join("fixtures").join(name);
        let project = Project::load(&dir).unwrap();
        let violations = invariants::validate_graph(&project.graph, Some(&project.config));
        let errors: Vec<&invariants::Violation> = violations
            .iter()
            .filter(|v| v.severity == "error")
            .collect();
        assert!(
            errors.is_empty(),
            "{name} 不应有硬违规，实际：{:?}",
            errors.iter().map(|v| v.to_string()).collect::<Vec<_>>()
        );
    }
}

fn corrupt(dir: &Path, mutate: impl FnOnce(&mut Value)) {
    let path = dir.join("graph.json");
    let mut graph: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    mutate(&mut graph);
    std::fs::write(&path, arch_grower::state::to_python_bytes(&graph).unwrap()).unwrap();
}

fn first_error(graph: &Value) -> String {
    invariants::validate_graph(graph, None)
        .into_iter()
        .find(|v| v.severity == "error")
        .map(|v| v.to_string())
        .unwrap_or_default()
}

#[test]
fn duplicate_id_rejected_with_i1() {
    let dir = fresh_ops("dup");
    corrupt(&dir, |g| {
        let first = g["nodes"][0].clone();
        g["nodes"].as_array_mut().unwrap().push(first);
    });
    let project = Project::load(&dir).unwrap();
    let msg = first_error(&project.graph);
    assert!(msg.contains("[GraphInvariant:I1]"), "实际：{msg}");
    assert!(msg.contains("节点 ID 'entry_input' 重复"), "实际：{msg}");
}

#[test]
fn self_loop_rejected_with_i3_and_nothing_written() {
    let dir = fresh_ops("self");
    corrupt(&dir, |g| {
        g["edges"]
            .as_array_mut()
            .unwrap()
            .push(json!({"from": "entry_input", "to": "entry_input", "contract": "TBD"}));
    });
    let before = std::fs::read(dir.join("graph.json")).unwrap();
    let err = ops::collapse(
        &dir,
        &ops::CollapseArgs {
            node: "core_transform".into(),
            label: Some("核心".into()),
            spec: Some("测试".into()),
            file_path: None,
            in_contract: None,
            out_contract: None,
            node_type: "port".into(),
            stage: None,
            role: None,
            scope: String::new(),
        },
    )
    .expect_err("strict 模式应拒绝写入");
    assert!(err.contains("[GraphInvariant:I3]"), "实际：{err}");
    assert!(err.contains("是自环"), "实际：{err}");
    assert_eq!(
        std::fs::read(dir.join("graph.json")).unwrap(),
        before,
        "失败时不得改动 graph.json"
    );
}

#[test]
fn dangling_edge_rejected_with_i2() {
    let dir = fresh_ops("dangling");
    corrupt(&dir, |g| {
        g["edges"]
            .as_array_mut()
            .unwrap()
            .push(json!({"from": "ghost", "to": "core_transform", "contract": "TBD"}));
    });
    let project = Project::load(&dir).unwrap();
    let msg = first_error(&project.graph);
    assert!(msg.contains("[GraphInvariant:I2]"), "实际：{msg}");
    assert!(msg.contains("端点不在本容器内：ghost"), "实际：{msg}");
}
