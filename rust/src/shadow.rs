//! 影子 git 快照，对应 Python 的 `_shadow_commit`。
//!
//! 首版仍然 spawn `git`：行为与 Python 完全一致，风险最低。等写路径对拍稳定后
//! 再考虑换纯 Rust 的 git 实现（那时才谈得上省掉进程）。
//!
//! 关键点：`git` 自己会写 loose tag ref，这里也直接写 ref 文件，省一次进程。

use std::path::Path;
use std::process::Command;

const STATE_FILES: [&str; 7] = [
    "graph.json",
    "records.json",
    "config.json",
    "SEED.md",
    "ground_truth.md",
    "graveyard.md",
    "open_items.md",
];

fn shadow_dir(state_dir: &Path) -> std::path::PathBuf {
    state_dir.join("shadow.git")
}

pub fn enabled(state_dir: &Path) -> bool {
    shadow_dir(state_dir).is_dir()
}

/// 初始化影子仓库（bare，配合 GIT_WORK_TREE 使用）。
pub fn init(state_dir: &Path) -> Result<(), String> {
    let git_dir = shadow_dir(state_dir);
    if git_dir.is_dir() {
        return Ok(());
    }
    std::fs::create_dir_all(state_dir).map_err(|e| format!("创建状态目录失败：{e}"))?;
    let out = Command::new("git")
        .args(["init", "--bare", "--quiet"])
        .arg(&git_dir)
        .output()
        .map_err(|e| format!("初始化影子仓库失败：{e}"))?;
    if !out.status.success() {
        return Err(format!(
            "初始化影子仓库失败：{}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(())
}

fn git(state_dir: &Path) -> Command {
    let mut cmd = Command::new("git");
    cmd.env("GIT_DIR", shadow_dir(state_dir))
        .env("GIT_WORK_TREE", state_dir)
        // 用显式身份，避免依赖用户全局 git 配置（CI 上通常没有）。
        .args(["-c", "user.name=arch-grower", "-c", "user.email=arch@local"]);
    cmd
}

/// 提交一次快照并打 tag；影子仓库不存在时静默跳过（对齐 `_shadow_enabled`）。
pub fn commit(state_dir: &Path, tag: &str, message: &str) -> Result<(), String> {
    if !enabled(state_dir) {
        // Python 在写命令里按需创建影子仓库；ARCH_SHADOW=off 时保持关闭。
        let off = std::env::var("ARCH_SHADOW")
            .map(|v| v.trim().eq_ignore_ascii_case("off"))
            .unwrap_or(false);
        if off {
            return Ok(());
        }
        init(state_dir)?;
    }
    let existing: Vec<&str> = STATE_FILES
        .iter()
        .copied()
        .filter(|f| state_dir.join(f).exists())
        .collect();
    if existing.is_empty() {
        return Ok(());
    }
    let add = git(state_dir)
        .args(["add", "-f", "--"])
        .args(&existing)
        .output()
        .map_err(|e| format!("Shadow Git 暂存失败：{e}"))?;
    if !add.status.success() {
        return Err(format!(
            "Shadow Git 暂存失败：{}",
            String::from_utf8_lossy(&add.stderr).trim()
        ));
    }
    let com = git(state_dir)
        .args(["commit", "-m", message])
        .output()
        .map_err(|e| format!("Shadow Git 提交快照失败：{e}"))?;
    if !com.status.success() {
        let detail = format!(
            "{}{}",
            String::from_utf8_lossy(&com.stderr),
            String::from_utf8_lossy(&com.stdout)
        );
        let nothing = detail.contains("nothing to commit") || detail.contains("nothing added to commit");
        if !nothing {
            return Err(format!("Shadow Git 提交快照失败：{}", detail.trim()));
        }
    }
    if let Some(sha) = head_sha(state_dir) {
        write_tag(state_dir, tag, &sha)?;
    }
    Ok(())
}

fn head_sha(state_dir: &Path) -> Option<String> {
    let head = std::fs::read_to_string(shadow_dir(state_dir).join("HEAD")).ok()?;
    let head = head.trim();
    let sha = if let Some(rest) = head.strip_prefix("ref:") {
        let ref_name = rest.trim();
        std::fs::read_to_string(shadow_dir(state_dir).join(ref_name))
            .ok()?
            .trim()
            .to_string()
    } else {
        head.to_string()
    };
    if sha.is_empty() {
        None
    } else {
        Some(sha)
    }
}

fn write_tag(state_dir: &Path, tag: &str, sha: &str) -> Result<(), String> {
    let path = shadow_dir(state_dir).join("refs").join("tags").join(tag);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("创建 tag 目录失败：{e}"))?;
    }
    std::fs::write(&path, format!("{sha}\n")).map_err(|e| format!("写 tag 失败：{e}"))
}

/// 读取某一步的快照提交号（`fork`/`export-task` 将来要用）。
pub fn tag_sha(state_dir: &Path, tag: &str) -> Option<String> {
    std::fs::read_to_string(shadow_dir(state_dir).join("refs").join("tags").join(tag))
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}
