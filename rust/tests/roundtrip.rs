//! P0 的验收门：Python 写出的真实状态文件，Rust 读入再写出必须逐字节相同。
//!
//! fixture 全部来自真实运行（不是手搓样例）：手搓的永远漏掉缩进、空数组、
//! 中文、尾换行这些真正会漂的地方。

use arch_grower::state;
use std::path::PathBuf;

fn fixtures_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
}

/// 遍历 tests/fixtures 下的每个场景目录，逐文件对拍。
#[test]
fn every_fixture_roundtrips_byte_identical() {
    let root = fixtures_root();
    let mut checked = 0;
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(&root)
        .expect("fixtures 目录应存在")
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    dirs.sort();
    assert!(!dirs.is_empty(), "至少要有一个 fixture 目录");

    for dir in dirs {
        for name in ["graph.json", "records.json"] {
            let path = dir.join(name);
            if !path.is_file() {
                continue;
            }
            let (same, idx) = state::roundtrip_check(&path)
                .unwrap_or_else(|e| panic!("{} 对拍出错：{e}", path.display()));
            assert!(
                same,
                "{} 写回后与原文不同，首个差异字节：{idx:?}",
                path.display()
            );
            checked += 1;
        }
    }
    assert!(checked >= 2, "实际对拍了 {checked} 个文件，太少");
}

#[test]
fn unicode_is_not_escaped() {
    let value: serde_json::Value = serde_json::from_str(r#"{"label":"触发与输入边界"}"#).unwrap();
    let bytes = state::to_python_bytes(&value).unwrap();
    let text = String::from_utf8(bytes).unwrap();
    assert!(text.contains("触发与输入边界"), "非 ASCII 必须原样输出：{text}");
    assert!(!text.contains("\\u"), "不应转义成 \\uXXXX：{text}");
}

#[test]
fn ends_with_single_newline() {
    let value: serde_json::Value = serde_json::from_str("{}").unwrap();
    let text = String::from_utf8(state::to_python_bytes(&value).unwrap()).unwrap();
    assert!(text.ends_with("}\n"));
    assert!(!text.ends_with("\n\n"));
}

#[test]
fn key_order_is_preserved() {
    let value: serde_json::Value =
        serde_json::from_str(r#"{"step":1,"topology":"pipeline","nodes":[]}"#).unwrap();
    let text = String::from_utf8(state::to_python_bytes(&value).unwrap()).unwrap();
    let step = text.find("\"step\"").unwrap();
    let topo = text.find("\"topology\"").unwrap();
    let nodes = text.find("\"nodes\"").unwrap();
    assert!(step < topo && topo < nodes, "键序必须按原顺序：{text}");
}
