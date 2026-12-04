//! P2 对拍：`verify` 与 `graveyard add`。
//!
//! 两条事实（含来源与取代）+ 一条墓志：事实被取代后要落进「已被取代」小节，
//! 墓志只在 advanced 模式可写。所有落盘文件与输出都比字节。

use arch_grower::{model::Project, ops};
use serde_json::Value;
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

fn fresh_copy(name: &str, advanced: bool) -> PathBuf {
    // 事实/墓志 goldens 的日期固定为 2026-12-02。
    std::env::set_var("ARCH_TODAY", "2026-12-02");
    let dst = std::env::temp_dir().join(format!("arch-rs-verify-{name}"));
    let _ = std::fs::remove_dir_all(&dst);
    copy_dir(&root().join("fixtures").join("ops-init"), &dst);
    if advanced {
        let path = dst.join("config.json");
        let mut cfg: Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        cfg["mode"] = Value::String("advanced".into());
        std::fs::write(&path, arch_grower::state::to_python_bytes(&cfg).unwrap()).unwrap();
    }
    dst
}

fn golden(name: &str) -> String {
    std::fs::read_to_string(root().join("golden").join(name))
        .unwrap()
        .replace("\r\n", "\n")
}

fn assert_output(actual: &str, name: &str) {
    assert_eq!(format!("{actual}\n"), golden(name), "输出与 Python 不一致：{name}");
}

fn assert_file(dir: &Path, name: &str) {
    let a = std::fs::read(dir.join(name)).unwrap();
    let b = std::fs::read(root().join("golden").join(format!("gt-{name}"))).unwrap();
    if a != b {
        let pos = a.iter().zip(&b).position(|(x, y)| x != y).unwrap_or(0);
        let ctx = |buf: &[u8]| -> String {
            let from = pos.saturating_sub(100);
            String::from_utf8_lossy(&buf[from..(pos + 260).min(buf.len())]).to_string()
        };
        panic!("{name} 与 Python 不一致（首个差异 @{pos}）\n  actual: {}\n  expect: {}", ctx(&a), ctx(&b));
    }
}

#[test]
fn verify_and_graveyard_match_python() {
    let dst = fresh_copy("flow", true);
    let project = Project::load(&dst).unwrap();

    let first = ops::verify(
        &project,
        &ops::VerifyArgs {
            fact: "并发上传单节点实测 QPS 1200".into(),
            constraint: "上传路径必须支持断点续传".into(),
            scopes: vec![],
            source: Some("analysis/bench.json#upload".into()),
            supersedes: vec![],
        },
    )
    .expect("verify 应成功");
    assert_output(&first, "verify1-stdout.txt");

    let second = ops::verify(
        &project,
        &ops::VerifyArgs {
            fact: "断点续传实测通过".into(),
            constraint: "上传失败自动续传".into(),
            scopes: vec!["entry_input".into()],
            source: None,
            supersedes: vec!["GT-01".into()],
        },
    )
    .expect("verify 应成功");
    assert_output(&second, "verify2-stdout.txt");

    let grave = ops::graveyard_add(
        &project,
        &ops::GraveyardAddArgs {
            node: "core_transform".into(),
            scheme: "同步阻塞上传".into(),
            reason: "移动网络下卡顿明显".into(),
        },
    )
    .expect("graveyard add 应成功");
    assert_output(&grave, "grave1-stdout.txt");

    for name in ["records.json", "ground_truth.md", "graveyard.md", "open_items.md"] {
        assert_file(&dst, name);
    }
}

#[test]
fn graveyard_in_basic_mode_matches_python() {
    let dst = fresh_copy("basic", false);
    let project = Project::load(&dst).unwrap();
    let err = ops::graveyard_add(
        &project,
        &ops::GraveyardAddArgs {
            node: "core_transform".into(),
            scheme: "S".into(),
            reason: "R".into(),
        },
    )
    .expect_err("basic 模式应拒绝墓志");
    assert_eq!(format!("ERROR: {err}\n"), golden("grave-basic-mode.txt"));
}
