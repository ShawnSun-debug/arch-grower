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
    // work-tree 必须取真实路径：macOS 上 /tmp 是指向 /private/tmp 的符号链接，
    // 不解析的话 git 按链接侧写入、调用方按另一侧读取，checkout 后内容对不上
    // （fork_reports_rewritten_bound_source_files 因此在 macOS 上读回 v2）。
    // canonicalize 失败时退回原路径——目录可能尚未创建，由 git 自己报错。
    let work_tree = if state_dir.file_name().and_then(|s| s.to_str()) == Some(".arch") {
        state_dir.parent().unwrap_or(state_dir)
    } else {
        state_dir
    };
    let resolved = work_tree.canonicalize().unwrap_or_else(|_| work_tree.to_path_buf());

    cmd.env("GIT_DIR", shadow_dir(state_dir))
        .env("GIT_WORK_TREE", &resolved)
        // 让 git 自己在 work-tree 里跑：只设 GIT_WORK_TREE 不够，`git add <path>`
        // 的 pathspec 仍按进程 CWD 解析。macOS 上 CWD 是 /var/... 而 work-tree
        // 解析成 /private/var/...，两者前缀不同，add 会静默什么都不加——
        // 快照里没有源码，回滚自然无效（读回 v2）。
        .current_dir(&resolved)
        // 用显式身份，避免依赖用户全局 git 配置（CI 上通常没有）。
        .args(["-c", "user.name=arch-grower", "-c", "user.email=arch@local"])
        // 关掉换行转换：影子仓库要按字节回滚源码。macOS 上 core.autocrlf
        // 默认是 input，checkout 会把 CRLF 转成 LF——回滚后的文件与提交时
        // 不一致，内容哈希对不上。仓库是 bare + GIT_WORK_TREE 的用法，
        // 更不该让全局配置介入。
        .args(["-c", "core.autocrlf=false", "-c", "core.safecrlf=false"]);
    cmd
}

/// 提交一次快照并打 tag；影子仓库不存在时静默跳过（对齐 `_shadow_enabled`）。
pub fn commit_with_paths(state_dir: &Path, tag: &str, message: &str, extra: &[String]) -> Result<(), String> {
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
    let prefix = if state_dir.file_name().and_then(|s| s.to_str()) == Some(".arch") { ".arch/" } else { "" };
    let mut existing: Vec<String> = STATE_FILES
        .iter()
        .copied()
        .filter(|f| state_dir.join(f).exists())
        .map(|f| format!("{prefix}{f}"))
        .collect();
    // 源码文件相对项目根给出；git 的 add 需要相对 work-tree 的路径，
    // 而 work-tree 是 state_dir 的父目录（.arch 在项目内时）。
    // 早先拿 state_dir 当基准，导致 strip_prefix 失败、退回绝对路径后
    // 被 `if rel.is_absolute() { continue }` 静默跳过——源码压根没进快照，
    // fork 回滚后自然还是新内容（macOS 上因此读回 v2 而不是 v1）。
    let work_tree = if prefix.is_empty() {
        state_dir.to_path_buf()
    } else {
        state_dir.parent().unwrap_or(state_dir).to_path_buf()
    };
    // strip_prefix 是字面前缀比较，所以两边都要先解掉符号链接，否则
    // macOS 上 /var/... 与 /private/var/... 明明指同一处却匹配失败，
    // 源码被当成"工作树外"静默跳过，快照里根本没有它。
    let work_tree_canonical = work_tree.canonicalize().unwrap_or_else(|_| work_tree.clone());
    for path in extra {
        let raw = path.trim();
        if raw.is_empty() { continue; }
        let candidate = std::path::Path::new(raw);
        let resolved = if candidate.is_absolute() {
            candidate.to_path_buf()
        } else {
            std::env::current_dir()
                .unwrap_or_else(|_| work_tree_canonical.clone())
                .join(candidate)
        };
        let resolved = resolved.canonicalize().unwrap_or(resolved);
        let rel = match resolved.strip_prefix(&work_tree_canonical) {
            Ok(p) => p.to_path_buf(),
            // 工作树外的文件无法被 git 跟踪；绑定仍然有效（commit-node 负责记录），
            // 但快照只能包含工作树内路径，不能让整次提交因此失败。
            Err(_) => continue,
        };
        if let Some(text) = rel.to_str() {
            let text = text.replace('\\', "/");
            if !existing.contains(&text) { existing.push(text); }
        }
    }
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

pub fn commit(state_dir: &Path, tag: &str, message: &str) -> Result<(), String> {
    commit_with_paths(state_dir, tag, message, &[])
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
/// 在影子仓库执行 git，返回 (成功, stdout, stderr)。
/// 调用方负责把失败转成面向用户的中文错误。
pub fn run_git(state_dir: &Path, args: &[&str]) -> Result<(bool, String, String), String> {
    let out = git(state_dir)
        .args(args)
        .output()
        .map_err(|e| format!("执行 git 失败：{e}"))?;
    Ok((
        out.status.success(),
        String::from_utf8_lossy(&out.stdout).trim_end().to_string(),
        String::from_utf8_lossy(&out.stderr).trim_end().to_string(),
    ))
}

/// 列出某个提交里被跟踪的路径（`git ls-tree -r --name-only <rev>`）。
pub fn ls_tree(state_dir: &Path, rev: &str) -> Vec<String> {
    match run_git(state_dir, &["ls-tree", "-r", "--name-only", rev]) {
        Ok((true, stdout, _)) => stdout.lines().map(str::to_string).filter(|l| !l.trim().is_empty()).collect(),
        _ => Vec::new(),
    }
}

/// `git checkout -b <branch> <from>`。
pub fn checkout_branch(state_dir: &Path, branch: &str, from: &str) -> Result<(), String> {
    let (ok, _stdout, stderr) = run_git(state_dir, &["checkout", "-b", branch, from])?;
    if ok { Ok(()) } else { Err(format!("无法从快照 {} 分叉：{}", from, stderr)) }
}

/// 当前分支名（fork 的 tag 里会用）。
pub fn current_branch(state_dir: &Path) -> Option<String> {
    match run_git(state_dir, &["rev-parse", "--abbrev-ref", "HEAD"]) {
        Ok((true, stdout, _)) if !stdout.trim().is_empty() && stdout.trim() != "HEAD" => Some(stdout.trim().to_string()),
        _ => None,
    }
}
