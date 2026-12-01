//! P1 对拍：导出的 payload 与整页 HTML 必须与 Python 版一致。
//!
//! golden 由 `gen_golden.cjs` 从 Python 的真实导出生成（时间戳已归一化），
//! 不是手写的期望值。整页只留一份（basic）当模板接线的守门用例，
//! 其余三份比 payload，避免仓库里堆四份 124KB 的 HTML。

use arch_grower::dashboard;
use arch_grower::model::Project;
use std::path::PathBuf;

const FIXED_TS: &str = "1970-01-01 00:00";

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests")
}

fn fixture(name: &str) -> PathBuf {
    root().join("fixtures").join(name)
}

/// 断言失败时只报首个差异位置与上下文，不把 124KB 整页打出来。
fn assert_same(actual: &str, expected: &str, what: &str) {
    if actual == expected {
        return;
    }
    let a = actual.as_bytes();
    let b = expected.as_bytes();
    let mut i = 0;
    while i < a.len().min(b.len()) && a[i] == b[i] {
        i += 1;
    }
    let ctx = |s: &[u8]| {
        let start = i.saturating_sub(60);
        let end = (i + 160).min(s.len());
        String::from_utf8_lossy(&s[start..end]).replace('\r', "\\r").replace('\n', "\\n")
    };
    panic!(
        "{what} 不一致：首个差异在字节 {i}（actual {} 字节 / expected {} 字节）\n  actual: {}\n  expect: {}",
        a.len(),
        b.len(),
        ctx(a),
        ctx(b)
    );
}

#[test]
fn payload_matches_python_for_every_fixture() {
    for name in ["basic", "rich", "ring", "star"] {
        let project = Project::load(&fixture(name)).expect("fixture 应能加载");
        let actual = dashboard::python_json(&dashboard::payload_at(&project, FIXED_TS));
        let expected = std::fs::read_to_string(root().join("golden").join(format!("payload-{name}.json")))
            .unwrap_or_else(|e| panic!("golden payload-{name}.json 应存在：{e}"));
        assert_same(
            &actual,
            expected.trim_end_matches('\n'),
            &format!("fixture {name} 的 payload"),
        );
    }
}

#[test]
fn full_html_matches_python_byte_for_byte() {
    let project = Project::load(&fixture("basic")).expect("fixture 应能加载");
    let rev = project.graph.get("rev").and_then(|v| v.as_i64()).unwrap_or(0);
    let html = dashboard::render_html_at(&project, false, rev, FIXED_TS);
    let actual = dashboard::to_file_bytes(&html);
    let expected = std::fs::read(root().join("golden").join("export-basic.html"))
        .expect("golden export-basic.html 应存在");
    let actual = String::from_utf8(actual).expect("导出应是合法 UTF-8");
    let expected = String::from_utf8(expected).expect("golden 应是合法 UTF-8");
    assert_same(&actual, &expected, "整页 HTML");
}
