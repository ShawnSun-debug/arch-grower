//! `fork`：从 Shadow Git 快照安全回退，保留知识记录与项目预设。

use crate::focus;
use crate::model::Project;
use crate::shadow;
use serde_json::Value;
use std::collections::HashSet;
use std::path::{Path, PathBuf};

const KEPT: [&str; 5] = ["graveyard.md", "ground_truth.md", "open_items.md", "records.json", "config.json"];

fn text<'a>(v: &'a Value, key: &str) -> &'a str { v.get(key).and_then(Value::as_str).unwrap_or("") }

fn bound_source_files(project: &Project) -> Vec<String> {
    fn walk(nodes: &[Value], out: &mut Vec<String>) {
        for node in nodes {
            let st = crate::model::node_state(node);
            for f in st.files { if !f.is_empty() && !out.contains(&f) { out.push(f); } }
            if let Some(children) = node.get("children").and_then(Value::as_array) { walk(children, out); }
        }
    }
    let mut out = Vec::new();
    if let Some(nodes) = project.graph.get("nodes").and_then(Value::as_array) { walk(nodes, &mut out); }
    out
}

fn local_hhmmss() -> String {
    // 只用于分支名，不参与数据语义；取本地时分秒。
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs();
    let secs = (now % 86400) as u32;
    format!("{:02}{:02}{:02}", secs / 3600, (secs % 3600) / 60, secs % 60)
}

pub fn fork(project: &Project, from_tag: &str) -> Result<String, String> {
    let shadow_off = std::env::var("ARCH_SHADOW").map(|v| v.trim().to_lowercase()).map(|v| ["off", "0", "false", "no"].contains(&v.as_str())).unwrap_or(false);
    if shadow_off || !shadow::enabled(&project.dir) {
        return Err("ARCH_SHADOW=off 时无法 fork：回滚依赖 Shadow Git 快照。请去掉该环境变量后重试。".to_string());
    }
    if shadow::tag_sha(&project.dir, from_tag).is_none() {
        return Err(format!("快照 {} 不存在；先用 arch status 或 shadow 历史确认 tag。", from_tag));
    }
    // 记录源码回滚前的字节，checkout 后逐项对比。
    let bound = bound_source_files(project);
    let mut before: Vec<(String, Option<Vec<u8>>)> = Vec::new();
    for rel in &bound {
        let path = Path::new(rel);
        before.push((rel.clone(), std::fs::read(path).ok()));
    }
    let mut kept_backup: Vec<(&str, String)> = Vec::new();
    for name in KEPT {
        let path = project.dir.join(name);
        if let Ok(body) = std::fs::read_to_string(&path) { kept_backup.push((name, body)); }
    }
    // 旧快照可能跟踪过 dashboard.html 等非状态文件：先记下来，checkout 后恢复，避免被覆盖或阻塞。
    let mut extras: HashSet<String> = HashSet::new();
    for rev in ["HEAD", from_tag] {
        for path in shadow::ls_tree(&project.dir, rev) {
            if path.contains("/.arch/") || path.starts_with(".arch/") {
                let name = path.rsplit('/').next().unwrap_or(&path);
                if !KEPT.contains(&name) && name != "graph.json" && name != "SEED.md" && name != "grounding.json" && name != "state.json" {
                    extras.insert(path);
                }
            }
        }
    }
    let mut extra_backup: Vec<(String, Option<Vec<u8>>)> = Vec::new();
    for path in &extras {
        let candidate = if path.starts_with(".arch/") { project.dir.parent().unwrap_or(Path::new(".")).join(path) } else { PathBuf::from(path) };
        extra_backup.push((path.clone(), std::fs::read(&candidate).ok()));
    }
    let branch = format!("fork-{}-{}", from_tag, local_hhmmss());
    if let Err(err) = shadow::checkout_branch(&project.dir, &branch, from_tag) {
        // checkout 失败时恢复可能被改动的额外文件。
        for (path, bytes) in &extra_backup {
            let candidate = if path.starts_with(".arch/") { project.dir.parent().unwrap_or(Path::new(".")).join(path) } else { PathBuf::from(path) };
            match bytes { Some(b) => { let _ = std::fs::write(candidate, b); }, None => { let _ = std::fs::remove_file(candidate); } }
        }
        return Err(err);
    }
    for (name, body) in &kept_backup {
        if !body.is_empty() { let _ = std::fs::write(project.dir.join(name), body); }
    }
    for (path, bytes) in &extra_backup {
        let candidate = if path.starts_with(".arch/") { project.dir.parent().unwrap_or(Path::new(".")).join(path) } else { PathBuf::from(path) };
        match bytes { Some(b) => { let _ = std::fs::write(candidate, b); }, None => { let _ = std::fs::remove_file(candidate); } }
    }
    let start_tag = format!("{branch}-start");
    // checkout 已把 graph 回到旧快照；快照本身要记录「保留记录后的状态」。
    shadow::commit(&project.dir, &start_tag, &format!("fork from {from_tag}"))?;
    let mut reverted = Vec::new();
    for (rel, old) in &before {
        let now = std::fs::read(rel).ok();
        match (old, now) {
            (Some(old), Some(new)) if old == &new => {}
            (Some(_), None) => reverted.push(format!("{rel}（该快照中不存在，已被删除）")),
            (Some(_), Some(_)) => reverted.push(rel.clone()),
            (None, None) => {}
            (None, Some(_)) => reverted.push(rel.clone()),
        }
    }
    let mut msg = format!("已成功安全回滚至 {from_tag} 并开启新分支 {branch}（已保留所有避坑记录与项目预设）。");
    if !reverted.is_empty() {
        msg.push_str("\n\n注意：以下已绑定节点的源码文件已随图一并回滚到该快照的内容：\n");
        for r in &reverted { msg.push_str(&format!("  - {r}\n")); }
        msg.push_str("如需保留当前实现，请先复制这些文件再执行 fork。");
    }
    let project_after = Project::load(&project.dir)?;
    Ok(format!("{msg}\n\n{}", focus::focus(&project_after, None)))
}
