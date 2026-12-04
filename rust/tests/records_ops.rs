//! 记录维护命令对拍：`rescope` / `legacy` / `ground` / `migrate-records`。
//!
//! golden 由 Python 引擎在同一 fixture 上执行同样命令生成；时间固定在
//! 2026-12-02T12:34:56，影子 Git 关闭，避免 golden 依赖机器日期或提交顺序。

use arch_grower::{model::Project, records_ops, state};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::Once;

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("crate 应在仓库根的 rust/ 下")
        .to_path_buf()
}

fn tests_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests")
}

static SETUP: Once = Once::new();

fn setup() {
    SETUP.call_once(|| {
        std::env::set_var("ARCH_SHADOW", "off");
        std::env::set_var("ARCH_TODAY", "2026-12-02");
        std::env::set_var("ARCH_NOW", "2026-12-02T12:34:56");
        std::env::set_var("ARCH_STAMP", "20261202-123456");
        std::env::set_current_dir(repo_root()).expect("切到仓库根，refs 按项目根解析");
    });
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

fn fresh_copy(fixture: &str, case: &str) -> PathBuf {
    setup();
    let dst = std::env::temp_dir().join(format!("arch-rs-recops-{case}"));
    let _ = std::fs::remove_dir_all(&dst);
    copy_dir(&tests_root().join("fixtures").join(fixture), &dst);
    dst
}

fn advanced_config(dir: &Path) {
    let raw = std::fs::read_to_string(tests_root().join("fixtures/ops-init/config.json")).unwrap();
    let mut cfg: Value = serde_json::from_str(&raw).unwrap();
    cfg["mode"] = Value::String("advanced".into());
    state::write_json_atomic(&dir.join("config.json"), &cfg).unwrap();
}

fn golden(name: &str) -> String {
    std::fs::read_to_string(tests_root().join("golden").join(name))
        .unwrap_or_else(|e| panic!("读 golden {name} 失败：{e}"))
        .replace("\r\n", "\n")
}

fn assert_output(actual: &str, name: &str) {
    assert_eq!(format!("{actual}\n"), golden(name), "输出与 Python 不一致：{name}");
}

fn assert_file(dir: &Path, name: &str, golden_name: &str) {
    let actual = std::fs::read(dir.join(name)).unwrap();
    let expected = std::fs::read(tests_root().join("golden").join(golden_name)).unwrap();
    assert_eq!(actual, expected, "{name} 与 Python 字节不一致");
}

fn normalize_state_path(text: &str) -> String {
    for prefix in ["已迁移到 ", "已导入到 "] {
        if let Some(start) = text.find(prefix) {
            let path_start = start + prefix.len();
            if let Some(end_rel) = text[path_start..].find("（迁移前快照") {
                let mut out = text.to_string();
                out.replace_range(path_start..path_start + end_rel, "<STATE>");
                return out.replace("\r\n", "\n");
            }
        }
    }
    text.replace("\r\n", "\n")
}

#[test]
fn rescope_sequence_matches_python() {
    let dir = fresh_copy("rich", "rescope");
    advanced_config(&dir);
    let project = Project::load(&dir).unwrap();

    let first = records_ops::rescope(&project, "GT-01", &["core_transform".into()]).unwrap();
    assert_output(&first, "rescope-1.txt");
    let project = Project::load(&dir).unwrap();
    let second = records_ops::rescope(&project, "OI-01", &["global".into()]).unwrap();
    assert_output(&second, "rescope-2.txt");
    let project = Project::load(&dir).unwrap();
    let third = records_ops::rescope(&project, "GT-01", &["core_transform".into()]).unwrap();
    assert_output(&third, "rescope-3.txt");

    for (name, golden_name) in [
        ("records.json", "rescope-records.json"),
        ("ground_truth.md", "rescope-ground_truth.md"),
        ("graveyard.md", "rescope-graveyard.md"),
        ("open_items.md", "rescope-open_items.md"),
    ] {
        assert_file(&dir, name, golden_name);
    }
}

#[test]
fn legacy_sequence_matches_python() {
    let dir = fresh_copy("legacy", "legacy");
    let project = Project::load(&dir).unwrap();
    assert_output(
        &records_ops::legacy(&project, "list", "", "", false).unwrap(),
        "legacy-list.txt",
    );
    assert_output(
        &records_ops::legacy(&project, "show", "", "", false).unwrap(),
        "legacy-show.txt",
    );
    assert_output(
        &records_ops::legacy(&project, "show", "LG-03", "", false).unwrap(),
        "legacy-show-id.txt",
    );

    let project = Project::load(&dir).unwrap();
    assert_output(
        &records_ops::legacy(&project, "resolve", "LG-01", "拆为 GT-02、OI-02", false).unwrap(),
        "legacy-resolve.txt",
    );
    let project = Project::load(&dir).unwrap();
    assert_output(
        &records_ops::legacy(&project, "list", "", "", false).unwrap(),
        "legacy-list-after.txt",
    );
    assert_output(
        &records_ops::legacy(&project, "list", "", "", true).unwrap(),
        "legacy-list-all.txt",
    );

    for (name, golden_name) in [
        ("records.json", "legacy-records.json"),
        ("ground_truth.md", "legacy-ground_truth.md"),
        ("graveyard.md", "legacy-graveyard.md"),
        ("open_items.md", "legacy-open_items.md"),
    ] {
        assert_file(&dir, name, golden_name);
    }
}

#[test]
fn ground_matches_python() {
    let dir = fresh_copy("ops-init", "ground");
    let project = Project::load(&dir).unwrap();
    let out = records_ops::ground(&project, "doc_ref", "docs/bench/weak-net.md", "弱网基准数据").unwrap();
    assert_output(&out, "ground-out.txt");
    assert_file(&dir, "grounding.json", "ground-grounding.json");
}

#[test]
fn migrate_first_and_idempotent_match_python() {
    let dir = fresh_copy("legacy-pre", "migrate");
    let project = Project::load(&dir).unwrap();
    let first = records_ops::migrate_records(&project).unwrap();
    let expected = normalize_state_path(&golden("migrate-first.txt"));
    assert_eq!(
        normalize_state_path(&format!("{first}\n")),
        expected,
        "migrate-records 首次输出与 Python 不一致"
    );
    for (name, golden_name) in [
        ("records.json", "migrate-records.json"),
        ("ground_truth.md", "migrate-ground_truth.md"),
        ("graveyard.md", "migrate-graveyard.md"),
        ("open_items.md", "migrate-open_items.md"),
    ] {
        assert_file(&dir, name, golden_name);
    }

    let project = Project::load(&dir).unwrap();
    let second = records_ops::migrate_records(&project).unwrap();
    assert_output(&second, "migrate-second.txt");
}


#[test]
fn export_task_blocked_and_hole_match_python() {
    let dir = fresh_copy("task", "export-errors");
    let project = Project::load(&dir).unwrap();
    let blocked = records_ops::export_task(&project, "entry_input", "", false, false).unwrap_err();
    assert_eq!(
        format!("ERROR: {blocked}\n"),
        golden("export-task-blocked.txt"),
        "阻塞项错误文案与 Python 不一致"
    );
    let hole = records_ops::export_task(&project, "core_transform", "", false, true).unwrap_err();
    assert_eq!(
        format!("ERROR: {hole}\n"),
        golden("export-task-hole.txt"),
        "待定节点错误文案与 Python 不一致"
    );
}

#[test]
fn export_task_card_matches_python() {
    let dir = fresh_copy("task", "export-card");
    let project = Project::load(&dir).unwrap();
    let normal = records_ops::export_task(&project, "entry_input", "", false, true).unwrap();
    assert_eq!(
        format!("{normal}\n"),
        golden("export-task-success.json"),
        "export-task JSON 与 Python 不一致"
    );
    let full = records_ops::export_task(&project, "entry_input", "", true, true).unwrap();
    assert_eq!(
        format!("{full}\n"),
        golden("export-task-full.json"),
        "export-task --full JSON 与 Python 不一致"
    );
}


#[test]
fn export_task_global_budget_and_blocker_match_python() {
    let dir = fresh_copy("task", "export-globals");
    let path = dir.join("records.json");
    let mut rec: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    rec["facts"].as_array_mut().unwrap().push(json!({
        "id": "GT-02",
        "scope": ["global"],
        "text": "全局性能约束：".repeat(500),
        "constraint": "所有路径都必须满足端到端延迟上限",
        "source": "docs/bench/global.md",
        "date": "2026-12-02",
        "supersedes": [],
        "detail": "",
    }));
    rec["facts"].as_array_mut().unwrap().push(json!({
        "id": "GT-03",
        "scope": ["global"],
        "text": "第二条全局事实",
        "constraint": "用于触发预算省略",
        "source": "",
        "date": "2026-12-02",
        "supersedes": [],
        "detail": "",
    }));
    rec["open_items"].as_array_mut().unwrap().push(json!({
        "id": "OI-02",
        "scope": ["global"],
        "question": "目标设备是否已到位？",
        "kind": "decision",
        "owner": "user",
        "blocking": true,
        "status": "open",
        "resolution": "",
        "created": "2026-12-02",
        "resolved_at": "",
    }));
    std::fs::write(&path, arch_grower::state::to_python_bytes(&rec).unwrap()).unwrap();

    let project = Project::load(&dir).unwrap();
    let actual = records_ops::export_task(&project, "entry_input", "", false, true).unwrap();
    assert_eq!(
        format!("{actual}\n"),
        golden("export-task-globals.json"),
        "export-task global facts / blocker 与 Python 不一致"
    );
}

#[test]
fn export_task_records_disabled_matches_python() {
    let dir = fresh_copy("task", "export-norecords");
    std::fs::remove_file(dir.join("records.json")).unwrap();
    let project = Project::load(&dir).unwrap();
    let actual = records_ops::export_task(&project, "entry_input", "", false, true).unwrap();
    assert_eq!(
        format!("{actual}\n"),
        golden("export-task-norecords.json"),
        "export-task 未迁移分支与 Python 不一致"
    );
}
