//! P2 对拍：`connect` / `disconnect`。
//!
//! golden 均由 Python 在同一初始 fixture 上执行同样命令后抓取：
//! 三组成功路径比 graph.json 字节与完整输出，一组错误路径比文案。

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
    let dst = std::env::temp_dir().join(format!("arch-rs-edges-{name}"));
    let _ = std::fs::remove_dir_all(&dst);
    copy_dir(&root().join("fixtures").join("ops-init"), &dst);
    dst
}

fn assert_same_bytes(actual: &Path, expected_name: &str) {
    let a = std::fs::read(actual).unwrap();
    let b = std::fs::read(root().join("golden").join(expected_name)).unwrap();
    if a != b {
        let pos = a.iter().zip(&b).position(|(x, y)| x != y).unwrap_or(0);
        let ctx = |buf: &[u8]| -> String {
            let from = pos.saturating_sub(80);
            let to = (pos + 240).min(buf.len());
            String::from_utf8_lossy(&buf[from..to]).to_string()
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
fn connect_feedback_matches_python() {
    let dst = fresh_copy("feedback");
    let args = ops::ConnectArgs {
        from: "final_output".into(),
        to: "entry_input".into(),
        contract: "失败回退".into(),
        kind: "feedback".into(),
        scope: String::new(),
    };
    let out = ops::connect(&dst, &args).expect("connect 应成功");
    assert_same_bytes(&dst.join("graph.json"), "connect-feedback-graph.json");
    assert_same_output(&out, "connect-feedback-stdout.txt");
}

#[test]
fn connect_bidirectional_merges_existing_edge() {
    let dst = fresh_copy("merge");
    let args = ops::ConnectArgs {
        from: "entry_input".into(),
        to: "core_transform".into(),
        contract: "双向协议".into(),
        kind: "bidirectional".into(),
        scope: String::new(),
    };
    let out = ops::connect(&dst, &args).expect("connect 应成功");
    assert_same_bytes(&dst.join("graph.json"), "connect-merge-graph.json");
    assert_same_output(&out, "connect-merge-stdout.txt");
}

#[test]
fn disconnect_matches_python() {
    let dst = fresh_copy("disconnect");
    let args = ops::DisconnectArgs {
        from: "entry_input".into(),
        to: "core_transform".into(),
        scope: String::new(),
    };
    let out = ops::disconnect(&dst, &args).expect("disconnect 应成功");
    assert_same_bytes(&dst.join("graph.json"), "disconnect-graph.json");
    assert_same_output(&out, "disconnect-stdout.txt");
}

#[test]
fn duplicate_edge_error_text_matches_python() {
    let dst = fresh_copy("duplicate");
    let args = ops::ConnectArgs {
        from: "entry_input".into(),
        to: "core_transform".into(),
        contract: "TBD".into(),
        kind: "primary".into(),
        scope: String::new(),
    };
    let err = ops::connect(&dst, &args).expect_err("重复连线应报错");
    let expected = std::fs::read_to_string(root().join("golden").join("connect-duplicate.txt"))
        .unwrap()
        .replace("\r\n", "\n");
    assert_eq!(format!("ERROR: {err}\n"), expected);
    // 失败时不能写盘：step/rev 保持不动。
    let project = Project::load(&dst).unwrap();
    assert_eq!(project.graph.get("step").and_then(|v| v.as_i64()), Some(1));
}
