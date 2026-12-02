//! P2 对拍：`init`。
//!
//! 覆盖 pipeline/basic/standard、ring/advanced/standard、star/advanced/platform 三种骨架；
//! 逐字节比对 graph/config/SEED/记录三件套/grounding/.gitignore，stdout 即焦点视图。

use arch_grower::ops;
use serde_json::Value;
use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests")
}

fn golden(name: &str) -> PathBuf {
    root().join("golden").join(name)
}

fn temp_dir(name: &str) -> PathBuf {
    let dst = std::env::temp_dir().join(format!("arch-rs-init-{name}"));
    let _ = std::fs::remove_dir_all(&dst);
    dst
}

fn run(name: &str, topology: &str, mode: &str, preset: &str) -> PathBuf {
    let dst = temp_dir(name);
    let args = ops::InitArgs {
        seed: "并发上传与断点续传".into(),
        topology: topology.into(),
        mode: mode.into(),
        preset: preset.into(),
    };
    ops::init(&dst, Path::new(env!("CARGO_MANIFEST_DIR")), &args).expect("init 应成功");
    dst
}

fn assert_file(dir: &Path, golden_name: &str, actual_name: &str) {
    let a = std::fs::read(dir.join(actual_name)).unwrap();
    let b = std::fs::read(golden(golden_name)).unwrap();
    if a != b {
        let pos = a.iter().zip(&b).position(|(x, y)| x != y).unwrap_or(0);
        let ctx = |buf: &[u8]| -> String {
            let from = pos.saturating_sub(80);
            String::from_utf8_lossy(&buf[from..(pos + 200).min(buf.len())]).to_string()
        };
        panic!(
            "{} 与 Python 不一致（首个差异 @{pos}）\n  actual: {}\n  expect: {}",
            actual_name,
            ctx(&a),
            ctx(&b)
        );
    }
}

fn check_skeleton(prefix: &str) {
    let dst = match prefix {
        "default" => run("default", "pipeline", "basic", "standard"),
        "ring" => run("ring", "ring", "advanced", "standard"),
        _ => run("star", "star", "advanced", "platform"),
    };
    assert_file(&dst, &format!("init-{prefix}-graph.json"), "graph.json");
    assert_file(&dst, &format!("init-{prefix}-config.json"), "config.json");
    assert_file(&dst, &format!("init-{prefix}-SEED.md"), "SEED.md");
    assert_file(&dst, &format!("init-{prefix}-records.json"), "records.json");
    assert_file(&dst, &format!("init-{prefix}-ground_truth.md"), "ground_truth.md");
    assert_file(&dst, &format!("init-{prefix}-graveyard.md"), "graveyard.md");
    assert_file(&dst, &format!("init-{prefix}-open_items.md"), "open_items.md");
    assert_file(&dst, &format!("init-{prefix}-grounding.json"), "grounding.json");
    assert_file(&dst, &format!("init-{prefix}-dotgitignore"), ".gitignore");

    // state.json 里的 project_root 是运行目录，按实际值断言而不是比 golden。
    let state: Value =
        serde_json::from_str(&std::fs::read_to_string(dst.join("state.json")).unwrap()).unwrap();
    assert_eq!(
        state.get("project_root").and_then(|v| v.as_str()),
        Some(env!("CARGO_MANIFEST_DIR"))
    );
}

#[test]
fn init_pipeline_matches_python() {
    check_skeleton("default");
}

#[test]
fn init_ring_matches_python() {
    check_skeleton("ring");
}

#[test]
fn init_star_matches_python() {
    check_skeleton("star");
}

#[test]
fn init_refuses_non_empty_dir() {
    let dst = run("refuse", "pipeline", "basic", "standard");
    let err = ops::init(
        &dst,
        Path::new(env!("CARGO_MANIFEST_DIR")),
        &ops::InitArgs {
            seed: "x".into(),
            topology: "pipeline".into(),
            mode: "basic".into(),
            preset: "standard".into(),
        },
    )
    .expect_err("非空目录应拒绝");
    assert!(err.contains("状态目录已存在且非空"), "实际：{err}");
}
