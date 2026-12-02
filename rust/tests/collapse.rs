//! P2 对拍：`collapse` 必须产出与 Python 完全相同的结果。
//!
//! fixture 是 Python `init` 出来的真实状态（含 SEED.md 与 shadow.git），
//! golden 是 Python 在同一初始状态上折叠一次后的 graph.json 与完整输出。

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
    let dst = std::env::temp_dir().join(format!("arch-rs-collapse-{name}"));
    let _ = std::fs::remove_dir_all(&dst);
    copy_dir(&root().join("fixtures").join("ops-init"), &dst);
    dst
}

#[test]
fn collapse_matches_python_bytes_and_output() {
    let dst = fresh_copy("basic");
    let project = Project::load(&dst).unwrap();
    let node_id = project
        .nodes()
        .iter()
        .find(|n| n.get("status").and_then(|v| v.as_str()) == Some("hole"))
        .map(|n| n.get("id").and_then(|v| v.as_str()).unwrap().to_string())
        .expect("fixture 至少有一个待定节点");

    let args = ops::CollapseArgs {
        node: node_id.clone(),
        label: Some("核心变换".into()),
        spec: Some("把输入转成输出，失败重试两次。".into()),
        file_path: Some("src/core.py".into()),
        in_contract: None,
        out_contract: None,
        node_type: "port".into(),
        stage: None,
        role: None,
        scope: String::new(),
    };
    let out = ops::collapse(&dst, &args).expect("collapse 应成功");

    let actual_graph = std::fs::read(dst.join("graph.json")).unwrap();
    let expected_graph = std::fs::read(root().join("golden").join("collapse-graph.json")).unwrap();
    if actual_graph != expected_graph {
        let a = String::from_utf8_lossy(&actual_graph);
        let b = String::from_utf8_lossy(&expected_graph);
        let pos = a
            .bytes()
            .zip(b.bytes())
            .position(|(x, y)| x != y)
            .unwrap_or(0);
        panic!(
            "graph.json 与 Python 不一致（首个差异 @{pos}）\n  actual: {}\n  expect: {}",
            &a[pos.saturating_sub(60)..(pos + 200).min(a.len())],
            &b[pos.saturating_sub(60)..(pos + 200).min(b.len())]
        );
    }

    let expected_out = std::fs::read_to_string(root().join("golden").join("collapse-stdout.txt"))
        .unwrap()
        .replace("\r\n", "\n");
    let actual_out = format!("{out}\n");
    if actual_out != expected_out {
        let a: Vec<char> = actual_out.chars().collect();
        let b: Vec<char> = expected_out.chars().collect();
        let mut i = 0;
        while i < a.len().min(b.len()) && a[i] == b[i] {
            i += 1;
        }
        let from = i.saturating_sub(40);
        let ctx = |s: &[char]| s[from..(i + 160).min(s.len())].iter().collect::<String>().replace('\n', "\\n");
        panic!(
            "collapse 输出与 Python 不一致（首个差异在字符 {i}）\n  actual: {}\n  expect: {}",
            ctx(&a),
            ctx(&b)
        );
    }    assert!(
        dst.join("shadow.git").join("refs").join("tags").join("arch-step-02").exists(),
        "应当打上与 Python 相同的快照 tag"
    );
}
