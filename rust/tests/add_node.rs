//! P2 对拍：`add-node`。
//!
//! 覆盖三条成功路径（只挂后、两端劈边、只挂前）与一条错误路径（自环），
//! golden 由 Python 在同一 fixture 上执行同样命令生成。

use arch_grower::{model::Project, ops};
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

fn fresh_copy(name: &str) -> PathBuf {
    let dst = std::env::temp_dir().join(format!("arch-rs-add-{name}"));
    let _ = std::fs::remove_dir_all(&dst);
    copy_dir(&root().join("fixtures").join("ops-init"), &dst);
    dst
}

fn args(node: &str, label: &str, spec: &str, after: &str, before: &str) -> ops::AddNodeArgs {
    ops::AddNodeArgs {
        id: node.into(),
        label: label.into(),
        spec: spec.into(),
        status: "hole".into(),
        node_type: "port".into(),
        stage: String::new(),
        after: after.into(),
        before: before.into(),
        contract: "TBD".into(),
        role: String::new(),
        edge_kind: String::new(),
        scope: String::new(),
    }
}

fn assert_same_bytes(actual: &Path, expected_name: &str) {
    let a = std::fs::read(actual).unwrap();
    let b = std::fs::read(root().join("golden").join(expected_name)).unwrap();
    if a != b {
        let pos = a.iter().zip(&b).position(|(x, y)| x != y).unwrap_or(0);
        let ctx = |buf: &[u8]| -> String {
            let from = pos.saturating_sub(80);
            String::from_utf8_lossy(&buf[from..(pos + 240).min(buf.len())]).to_string()
        };
        panic!(
            "graph.json 与 Python 不一致（首个差异 @{pos}）\n  actual: {}\n  expect: {}",
            ctx(&a),
            ctx(&b)
        );
    }
}

fn assert_same_output(actual: &str, expected_name: &str) {
    let expected = std::fs::read_to_string(root().join("golden").join(expected_name))
        .unwrap()
        .replace("\r\n", "\n");
    if format!("{actual}\n") != expected {
        let a: Vec<char> = format!("{actual}\n").chars().collect();
        let b: Vec<char> = expected.chars().collect();
        let mut i = 0;
        while i < a.len().min(b.len()) && a[i] == b[i] {
            i += 1;
        }
        let from = i.saturating_sub(60);
        let ctx = |s: &[char]| s[from..(i + 240).min(s.len())].iter().collect::<String>();
        panic!(
            "输出与 Python 不一致（首个差异在字符 {i}）\n  actual: {}\n  expect: {}",
            ctx(&a),
            ctx(&b)
        );
    }
}

#[test]
fn add_after_matches_python() {
    let dst = fresh_copy("after");
    let out = ops::add_node(
        &dst,
        &args("cache_layer", "缓存层", "缓存热点数据，命中直接返回。", "core_transform", ""),
    )
    .expect("add-node 应成功");
    assert_same_bytes(&dst.join("graph.json"), "add-after-graph.json");
    assert_same_output(&out, "add-after-stdout.txt");
}

#[test]
fn add_between_splits_edge_like_python() {
    let dst = fresh_copy("split");
    let out = ops::add_node(
        &dst,
        &args("metrics", "指标采集", "记录每次请求耗时。", "entry_input", "core_transform"),
    )
    .expect("add-node 应成功");
    assert_same_bytes(&dst.join("graph.json"), "add-split-graph.json");
    assert_same_output(&out, "add-split-stdout.txt");
}

#[test]
fn add_before_matches_python() {
    let dst = fresh_copy("before");
    let out = ops::add_node(
        &dst,
        &args("retry", "重试", "失败重试两次。", "", "final_output"),
    )
    .expect("add-node 应成功");
    assert_same_bytes(&dst.join("graph.json"), "add-before-graph.json");
    assert_same_output(&out, "add-before-stdout.txt");
}

#[test]
fn self_loop_error_text_matches_python() {
    let dst = fresh_copy("selfloop");
    let err = ops::add_node(&dst, &args("x", "X", "测试", "x", "")).expect_err("自环应报错");
    let expected = std::fs::read_to_string(root().join("golden").join("add-selfloop.txt"))
        .unwrap()
        .replace("\r\n", "\n");
    assert_eq!(format!("ERROR: {err}\n"), expected);
    let project = Project::load(&dst).unwrap();
    assert_eq!(project.graph.get("step").and_then(|v| v.as_i64()), Some(1));
}
