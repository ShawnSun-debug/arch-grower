//! P1 对拍：`focus` 的输出必须与 Python 版逐字符相同。
//!
//! golden 由 Python CLI 生成：四份 fixture（流水线/富状态/环形/星形）
//! 加一个 `--node` 指定聚焦的变体。

use arch_grower::{focus, model::Project};
use std::path::PathBuf;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests")
}

fn fixture(name: &str) -> PathBuf {
    root().join("fixtures").join(name)
}

fn golden(name: &str) -> String {
    std::fs::read_to_string(root().join("golden").join(name))
        .unwrap_or_else(|e| panic!("golden {name} 应存在：{e}"))
}

fn assert_same(actual: &str, expected: &str, what: &str) {
    if actual == expected {
        return;
    }
    let a: Vec<char> = actual.chars().collect();
    let b: Vec<char> = expected.chars().collect();
    let mut i = 0;
    while i < a.len().min(b.len()) && a[i] == b[i] {
        i += 1;
    }
    let start = i.saturating_sub(30);
    let ctx = |s: &[char]| s[start..(i + 60).min(s.len())].iter().collect::<String>();
    panic!(
        "{what} 不一致：首个差异在字符 {i}（actual {} / expected {}）\n  actual: {}\n  expect: {}",
        a.len(),
        b.len(),
        ctx(&a),
        ctx(&b)
    );
}

#[test]
fn focus_matches_python_for_every_fixture() {
    for name in ["basic", "rich", "ring", "star"] {
        let project = Project::load(&fixture(name)).expect("fixture 应能加载");
        let actual = format!("{}\n", focus::focus(&project, None));
        assert_same(
            &actual,
            &golden(&format!("focus-{name}.txt")),
            &format!("fixture {name} 的 focus"),
        );
    }
}

#[test]
fn focus_on_specific_node_matches_python() {
    let project = Project::load(&fixture("rich")).expect("fixture 应能加载");
    let actual = format!("{}\n", focus::focus(&project, Some("core_transform")));
    assert_same(&actual, &golden("focus-rich-node.txt"), "rich --node core_transform");
}
