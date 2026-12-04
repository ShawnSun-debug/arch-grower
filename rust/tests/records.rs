//! P2 对拍：记录类写命令（`open add` / `open resolve`）。
//!
//! 记录写路径同时产出 records.json 与三份 markdown，且含两阶段摘要回写；
//! 这里按 Python 的同一序列执行，逐步比输出、最后比全部落盘文件字节。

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
    // golden 的登记/解决日期固定为 2026-12-02，测试也用同一日期。
    std::env::set_var("ARCH_TODAY", "2026-12-02");
    let dst = std::env::temp_dir().join(format!("arch-rs-records-{name}"));
    let _ = std::fs::remove_dir_all(&dst);
    copy_dir(&root().join("fixtures").join("ops-init"), &dst);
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
    let b = std::fs::read(root().join("golden").join(format!("records-{name}"))).unwrap();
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
fn open_add_and_resolve_match_python() {
    let dst = fresh_copy("flow");
    let project = Project::load(&dst).unwrap();

    let first = ops::open_add(
        &project,
        &ops::OpenAddArgs {
            question: "缓存失效策略选哪种？".into(),
            kind: "decision".into(),
            owner: "user".into(),
            scope: String::new(),
            blocking: true,
        },
    )
    .expect("open add 应成功");
    assert_output(&first, "open-add-stdout.txt");

    let second = ops::open_add(
        &project,
        &ops::OpenAddArgs {
            question: "选择消息队列？".into(),
            kind: "research".into(),
            owner: "agent".into(),
            scope: "core_transform".into(),
            blocking: false,
        },
    )
    .expect("open add 应成功");
    assert_output(&second, "open-add2-stdout.txt");

    let resolved = ops::open_resolve(
        &project,
        &ops::OpenResolveArgs {
            id: "OI-01".into(),
            resolution: "采用 LRU + TTL，容量 512".into(),
            constraint: None,
            source: None,
        },
    )
    .expect("open resolve 应成功");
    assert_output(&resolved, "open-resolve-stdout.txt");

    for name in ["records.json", "ground_truth.md", "graveyard.md", "open_items.md"] {
        assert_file(&dst, name);
    }
}

#[test]
fn resolve_missing_id_matches_python() {
    let dst = fresh_copy("missing");
    let project = Project::load(&dst).unwrap();
    let err = ops::open_resolve(
        &project,
        &ops::OpenResolveArgs {
            id: "OI-99".into(),
            resolution: "x".into(),
            constraint: None,
            source: None,
        },
    )
    .expect_err("不存在的编号应报错");
    assert_eq!(format!("ERROR: {err}\n"), golden("open-missing.txt"));
}
