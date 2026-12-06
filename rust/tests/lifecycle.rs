//! 节点生命周期命令的对拍测试：`deactivate` / `activate` / `commit-node` /
//! `reset-node` / `apply-receipt` / `sync-manual`。
//!
//! golden 由 Python CLI 在同一 fixture 的副本上生成：
//! stdout 存 `golden/life-<case>.txt`，关键文件存 `golden/life-<case>.<文件名>`。
//! 每个命令覆盖正常、边界、错误三类场景。

use arch_grower::lifecycle::{
    self, ActivateArgs, CommitNodeArgs, DeactivateArgs, ReceiptArgs, ResetNodeArgs, SyncManualArgs,
};
use arch_grower::model::Project;
use serde_json::json;
use std::path::{Path, PathBuf};
use std::sync::Once;

fn tests_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests")
}

/// Python 侧是用仓库根当 cwd 跑 CLI 的，相对路径（--file-path / 回执里的 files）
/// 只有在对齐 cwd 后才解析到同一个文件。
fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("crate 应在仓库根的 rust/ 下")
        .to_path_buf()
}

static SETUP: Once = Once::new();

fn setup() {
    SETUP.call_once(|| {
        std::env::set_var("ARCH_SHADOW", "off");
        // receipt/reset goldens 的日期固定为 2026-12-02。
        std::env::set_var("ARCH_TODAY", "2026-12-02");
        std::env::set_current_dir(repo_root()).expect("切到仓库根");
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
    let dst = std::env::temp_dir().join(format!("arch-rs-life-{case}"));
    let _ = std::fs::remove_dir_all(&dst);
    copy_dir(&tests_root().join("fixtures").join(fixture), &dst);
    dst
}

fn golden(case: &str, suffix: &str) -> PathBuf {
    tests_root()
        .join("golden")
        .join(format!("life-{case}.{suffix}"))
}

enum Cmd {
    Deactivate(DeactivateArgs),
    Activate(ActivateArgs),
    CommitNode(CommitNodeArgs),
    ResetNode(ResetNodeArgs),
    Receipt(ReceiptArgs),
    SyncManual(SyncManualArgs),
}

impl Cmd {
    fn run(&self, project: &Project) -> Result<String, String> {
        match self {
            Cmd::Deactivate(args) => lifecycle::deactivate(project, args),
            Cmd::Activate(args) => lifecycle::activate(project, args),
            Cmd::CommitNode(args) => lifecycle::commit_node(project, args),
            Cmd::ResetNode(args) => lifecycle::reset_node(project, args),
            Cmd::Receipt(args) => lifecycle::apply_receipt(project, args),
            Cmd::SyncManual(args) => lifecycle::sync_manual(project, args),
        }
    }
}

fn deactivate(node: &str, reason: &str) -> Cmd {
    Cmd::Deactivate(DeactivateArgs {
        node: node.into(),
        reason: reason.into(),
        bypass_contract: String::new(),
        scope: String::new(),
    })
}

fn activate(node: &str, after: &str, before: &str) -> Cmd {
    Cmd::Activate(ActivateArgs {
        node: node.into(),
        after: after.into(),
        before: before.into(),
        contract: "TBD".into(),
        edge_kind: String::new(),
        scope: String::new(),
    })
}

const KEY_FILES: [&str; 5] = [
    "graph.json",
    "records.json",
    "ground_truth.md",
    "graveyard.md",
    "open_items.md",
];

/// `focus.rs` 已对齐 Python 的三处渲染差异（全作用域 fog、隐藏记录汇总行、
/// 节点原键序）；这里恢复整段 stdout 逐字节对拍，防止共享渲染逻辑漂移。
const FOCUS_PARITY: bool = true;

fn command_part(output: &str) -> &str {
    match output.split_once("\n\n=== 北极星锚点") {
        Some((head, _)) => head,
        None => output,
    }
}

fn run_case(case: &str, fixture: &str, steps: &[Cmd]) {
    setup();
    let dir = fresh_copy(fixture, case);
    let mut outputs: Vec<Result<String, String>> = Vec::new();
    for step in steps {
        let project = Project::load(&dir).unwrap();
        outputs.push(step.run(&project));
    }
    for (idx, out) in outputs.iter().enumerate().take(outputs.len() - 1) {
        assert!(
            out.is_ok(),
            "{case} 第 {} 步应成功，实际：{:?}",
            idx + 1,
            out
        );
    }
    let actual = outputs.last().expect("至少一步");
    // `BLESS_GOLDEN=1` 时把当前实际输出写回 golden，而不是断言。
    // golden 里有些字段是内容哈希（graveyard.md 等），输入一变就要重算；
    // 手工算哈希既易错又说不清来由，留一个显式的重生成入口更可靠。
    let bless = std::env::var("BLESS_GOLDEN").is_ok();
    // 先比文件字节：它只受本模块的状态变更影响，与 focus 渲染无关。
    for name in KEY_FILES {
        let expected_path = golden(case, name);
        let got = std::fs::read(dir.join(name)).unwrap();
        if bless {
            std::fs::write(&expected_path, &got).unwrap();
            continue;
        }
        if !expected_path.exists() {
            continue;
        }
        let want = std::fs::read(&expected_path).unwrap();
        assert_eq!(
            got,
            want,
            "{case} / {name} 与预期字节不一致：\n实际:\n{}\n期望:\n{}",
            String::from_utf8_lossy(&got),
            String::from_utf8_lossy(&want)
        );
    }
    let want = std::fs::read_to_string(golden(case, "txt")).unwrap();
    match actual {
        Ok(out) => {
            if FOCUS_PARITY {
                assert_eq!(out, &want, "{case} stdout 与 Python 不一致");
            } else {
                assert_eq!(
                    command_part(out),
                    command_part(&want),
                    "{case} 命令输出与 Python 不一致"
                );
            }
        }
        Err(err) => assert_eq!(
            format!("ERROR: {err}"),
            want,
            "{case} 错误文本与 Python 不一致"
        ),
    }
}

#[test]
fn deactivate_bridges_bypass() {
    run_case(
        "deact-bridge",
        "rich",
        &[deactivate("core_transform", "换成批量写入")],
    );
}

#[test]
fn deactivate_leaves_slot_on_star_hub() {
    run_case(
        "deact-slot",
        "star",
        &[deactivate("core_hub", "中枢职责过重")],
    );
}

#[test]
fn deactivate_rejects_unknown_node() {
    run_case("deact-missing", "rich", &[deactivate("nope", "")]);
}

#[test]
fn deactivate_reports_already_fog() {
    run_case(
        "deact-fog",
        "rich",
        &[
            deactivate("core_transform", "第一轮"),
            deactivate("core_transform", ""),
        ],
    );
}

#[test]
fn activate_rewires_after_and_before() {
    run_case(
        "activate-ok",
        "rich",
        &[
            deactivate("core_transform", "换方案"),
            activate("core_transform", "entry_input", "final_output"),
        ],
    );
}

#[test]
fn activate_reports_not_in_fog() {
    run_case(
        "activate-notfog",
        "rich",
        &[activate("entry_input", "", "")],
    );
}

#[test]
fn activate_rejects_self_link() {
    run_case(
        "activate-self",
        "rich",
        &[
            deactivate("final_output", "空着"),
            activate("final_output", "final_output", ""),
        ],
    );
}

#[test]
fn commit_node_binds_single_file() {
    run_case(
        "commit-ok",
        "rich",
        &[Cmd::CommitNode(CommitNodeArgs {
            node: "entry_input".into(),
            files: vec![r"rust/src/lib.rs".into()],
            scope: String::new(),
        })],
    );
}

#[test]
fn commit_node_binds_multiple_files() {
    run_case(
        "commit-multi",
        "ops-init",
        &[Cmd::CommitNode(CommitNodeArgs {
            node: "core_transform".into(),
            files: vec![r"rust/src/lib.rs".into(), r"rust/src/main.rs".into()],
            scope: String::new(),
        })],
    );
}

#[test]
fn commit_node_rejects_missing_file() {
    run_case(
        "commit-missing",
        "rich",
        &[Cmd::CommitNode(CommitNodeArgs {
            node: "entry_input".into(),
            files: vec![r"rust/src/nope.rs".into()],
            scope: String::new(),
        })],
    );
}

#[test]
fn reset_node_writes_graveyard() {
    run_case(
        "reset-ok",
        "rich",
        &[Cmd::ResetNode(ResetNodeArgs {
            node: "core_transform".into(),
            reason: "方案不成立".into(),
            scope: String::new(),
        })],
    );
}

#[test]
fn reset_node_rejects_unknown_node() {
    run_case(
        "reset-missing",
        "rich",
        &[Cmd::ResetNode(ResetNodeArgs {
            node: "nope".into(),
            reason: "x".into(),
            scope: String::new(),
        })],
    );
}

#[test]
fn receipt_writes_state_and_refs() {
    run_case(
        "receipt-ok",
        "rich",
        &[Cmd::Receipt(ReceiptArgs {
            payload: json!({
                "node": "core_transform",
                "impl": "built",
                "verify": "unit",
                "files": [r"rust/src/lib.rs"],
                "tests": [r"rust/src/lib.rs::lifecycle"],
                "notes": "补了冒烟测试",
            }),
            force: false,
        })],
    );
}

#[test]
fn receipt_force_records_graveyard() {
    run_case(
        "receipt-force",
        "rich",
        &[Cmd::Receipt(ReceiptArgs {
            payload: json!({
                "node": "core_transform",
                "impl": "built",
                "verify": "unit",
                "files": [r"rust/src/nope.rs"],
                "notes": "临时跳过",
            }),
            force: true,
        })],
    );
}

#[test]
fn receipt_rejects_illegal_paths() {
    run_case(
        "receipt-reject",
        "rich",
        &[Cmd::Receipt(ReceiptArgs {
            payload: json!({
                "node": "core_transform",
                "files": ["C:/Windows/x.rs", r"..\escape.rs"],
            }),
            force: false,
        })],
    );
}

#[test]
fn sync_manual_appends_summary() {
    run_case(
        "sync-ok",
        "rich",
        &[Cmd::SyncManual(SyncManualArgs {
            node: "entry_input".into(),
            summary: "手改为分块校验".into(),
            scope: String::new(),
        })],
    );
}

#[test]
fn sync_manual_rejects_unknown_node() {
    run_case(
        "sync-missing",
        "rich",
        &[Cmd::SyncManual(SyncManualArgs {
            node: "nope".into(),
            summary: "x".into(),
            scope: String::new(),
        })],
    );
}
