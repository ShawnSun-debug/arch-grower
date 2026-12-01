//! P1 对拍：`status` 的输出必须与 Python 版逐字符相同。
//!
//! golden 由 Python CLI 生成（`rust/tests/golden/status-*.txt`），不是手写的：
//! 手写的期望值只会把「我以为的格式」固化下来。

use arch_grower::{model::Project, views};
use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests")
}

fn fixture(name: &str) -> PathBuf {
    root().join("fixtures").join(name)
}

fn golden(name: &str) -> String {
    let path: &Path = &root().join("golden").join(format!("status-{name}.txt"));
    std::fs::read_to_string(path).expect("golden 应存在")
}

/// status 本身不带结尾换行；golden 文件以单个换行结尾。
#[test]
fn status_matches_python_output() {
    for name in ["basic", "rich"] {
        let project = Project::load(&fixture(name)).expect("fixture 应能加载");
        let actual = format!("{}\n", views::status(&project));
        assert_eq!(
            actual,
            golden(name),
            "fixture {name} 的 status 输出与 Python 不一致"
        );
    }
}

/// 记录缺失时应提示迁移，而不是静默输出空表。
#[test]
fn missing_records_hint_is_explicit() {
    let tmp = std::env::temp_dir().join("arch-rs-status-no-records");
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();
    std::fs::copy(fixture("basic").join("graph.json"), tmp.join("graph.json")).unwrap();
    let project = Project::load(&tmp).expect("只有 graph.json 也应能加载");
    let text = views::status(&project);
    assert!(
        text.contains("[RECORDS_NOT_MIGRATED]"),
        "缺 records.json 时要给出迁移提示：\n{text}"
    );
}
