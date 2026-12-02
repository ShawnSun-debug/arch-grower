//! P2 对拍：`config` / `facts` / `open list` 与 `config.json`、`records.json` 落盘。

use arch_grower::ops;
use arch_grower::model::Project;
use std::path::PathBuf;

fn manifest_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn golden(name: &str) -> String {
    let path = manifest_dir().join("tests").join("golden").join(name);
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("读 {name} 失败：{e}"));
    text.replace("\r\n", "\n").trim_end_matches('\n').to_string()
}

fn copy_tree(src: &std::path::Path, dst: &std::path::Path) {
    std::fs::create_dir_all(dst).unwrap();
    for entry in std::fs::read_dir(src).unwrap() {
        let entry = entry.unwrap();
        let target = dst.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_tree(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).unwrap();
        }
    }
}

fn fixture(name: &str) -> PathBuf {
    let dst = std::env::temp_dir().join(format!("arch-rs-read-{name}"));
    let _ = std::fs::remove_dir_all(&dst);
    copy_tree(
        &manifest_dir().join("tests").join("fixtures").join("rich"),
        &dst,
    );
    dst
}

#[test]
fn read_commands_match_python() {
    let dir = fixture("basic");
    let project = Project::load(&dir).unwrap();

    let view = ops::config_show(&project);
    assert_eq!(view, golden("read-config-view.txt"), "config 视图不一致");

    let facts = ops::facts(&project, false).unwrap();
    assert_eq!(facts, golden("read-facts.txt"), "facts 不一致");

    let all = ops::facts(&project, true).unwrap();
    assert_eq!(all, golden("read-facts-all.txt"), "facts --all 不一致");

    let open = ops::open_list(&project, false).unwrap();
    assert_eq!(open, golden("read-open.txt"), "open list 不一致");

    let open_all = ops::open_list(&project, true).unwrap();
    assert_eq!(open_all, golden("read-open-all.txt"), "open list --all 不一致");
}

#[test]
fn config_writes_match_python() {
    let dir = fixture("writes");
    let project = Project::load(&dir).unwrap();

    let mode = ops::config_set(
        &project,
        &ops::ConfigSetArgs {
            mode: Some("advanced".into()),
            preset: None,
            max_active_holes: None,
            allow_feedback: None,
        },
    )
    .unwrap();
    assert_eq!(mode, golden("read-config-mode.txt"), "config --mode 输出不一致");

    let project = Project::load(&dir).unwrap();
    let preset = ops::config_set(
        &project,
        &ops::ConfigSetArgs {
            mode: None,
            preset: Some("lean".into()),
            max_active_holes: None,
            allow_feedback: None,
        },
    )
    .unwrap();
    assert_eq!(preset, golden("read-config-preset.txt"), "config --preset 输出不一致");

    let cfg = std::fs::read(dir.join("config.json")).unwrap();
    assert_eq!(
        String::from_utf8_lossy(&cfg).trim_end(),
        golden("read-config.json"),
        "config.json 不一致"
    );
    let rec = std::fs::read(dir.join("records.json")).unwrap();
    assert_eq!(
        String::from_utf8_lossy(&rec).trim_end(),
        golden("read-records.json"),
        "records.json 不一致"
    );

    // 写命令应留下影子快照；rich fixture 本来没有影子仓库，需要按需创建。
    assert!(
        dir.join("shadow.git").join("refs").join("tags").join("config").exists(),
        "config 写入后缺少 config 标签"
    );
}
