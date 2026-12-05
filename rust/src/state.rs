//! 状态目录解析与 JSON 读写。
//!
//! 对应 Python 的 `arch_engine/common.py`。两条硬约束：
//!
//! 1. **格式必须逐字节兼容**：Python 用
//!    `json.dumps(data, ensure_ascii=False, indent=2) + "\n"` 写盘，
//!    这里用 serde_json pretty + 手动补换行来复刻，非 ASCII 原样输出。
//! 2. **键顺序必须保留**：Python dict 保插入序，状态文件写回若重排键，
//!    会让「同一状态」在两边产生不同的字节，对拍噪声掩盖真问题。
//!    这由 `preserve_order` 特性保证。

use serde_json::Value;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

/// 读 JSON。容忍 UTF-8 BOM（Python 侧读 `CONFIG_FILE` 时就这么做）。
pub fn read_json(path: &Path) -> Result<Value, String> {
    let bytes = fs::read(path).map_err(|e| format!("读取 {} 失败：{e}", path.display()))?;
    let text = String::from_utf8(bytes).map_err(|e| format!("{} 不是合法 UTF-8：{e}", path.display()))?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    serde_json::from_str(text).map_err(|e| format!("解析 {} 失败：{e}", path.display()))
}

/// 按 Python 的格式序列化：两空格缩进、不转义非 ASCII、结尾一个换行。
pub fn to_python_bytes(value: &Value) -> Result<Vec<u8>, String> {
    let mut text = serde_json::to_string_pretty(value).map_err(|e| format!("序列化失败：{e}"))?;
    text.push('\n');
    Ok(text.into_bytes())
}

/// 原子写：先写同目录临时文件再 rename，避免半截文件（对齐 `_atomic_write`）。
pub fn write_json_atomic(path: &Path, value: &Value) -> Result<(), String> {
    let bytes = to_python_bytes(value)?;
    let dir = path.parent().ok_or_else(|| format!("{} 没有父目录", path.display()))?;
    fs::create_dir_all(dir).map_err(|e| format!("创建 {} 失败：{e}", dir.display()))?;
    let tmp = dir.join(format!(
        ".{}.tmp-{}",
        path.file_name().and_then(|s| s.to_str()).unwrap_or("state"),
        std::process::id()
    ));
    {
        let mut f = fs::File::create(&tmp).map_err(|e| format!("创建临时文件失败：{e}"))?;
        f.write_all(&bytes).map_err(|e| format!("写临时文件失败：{e}"))?;
        f.flush().map_err(|e| format!("flush 失败：{e}"))?;
    }
    fs::rename(&tmp, path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("替换 {} 失败：{e}", path.display())
    })
}

/// 读入再写出，返回是否与原文逐字节相同；不同时给出首个差异位置。
pub fn roundtrip_check(path: &Path) -> Result<(bool, Option<usize>), String> {
    let original = fs::read(path).map_err(|e| format!("读取 {} 失败：{e}", path.display()))?;
    let value = read_json(path)?;
    let rewritten = to_python_bytes(&value)?;
    if original == rewritten {
        return Ok((true, None));
    }
    let idx = original
        .iter()
        .zip(rewritten.iter())
        .position(|(a, b)| a != b)
        .unwrap_or_else(|| original.len().min(rewritten.len()));
    Ok((false, Some(idx)))
}

/// 把「工作区 → 外部状态目录」登记进全局索引。
///
/// 只在状态目录不在工作区内时调用：外部模式下工作区里没有 `.arch`，
/// 引擎全靠这张表才能找回来。索引格式与 Python 版保持一致：
/// `{"projects": {"<小写正斜杠路径>": {"state_dir": ..., "project_root": ...}}}`。
pub fn register_in_index(workspace: &Path, state_dir: &Path) -> Result<(), String> {
    let index_file = store_home().join("index.json");
    let mut root = read_json(&index_file).unwrap_or_else(|_| serde_json::json!({}));
    if !root.is_object() {
        root = serde_json::json!({});
    }
    let projects = root
        .as_object_mut()
        .unwrap()
        .entry("projects")
        .or_insert_with(|| serde_json::json!({}));
    if !projects.is_object() {
        *projects = serde_json::json!({});
    }
    projects.as_object_mut().unwrap().insert(
        index_key(workspace),
        serde_json::json!({
            "state_dir": state_dir.to_string_lossy(),
            "project_root": workspace.to_string_lossy(),
        }),
    );
    write_json_atomic(&index_file, &root)
}

/// 从全局索引里移除一条登记（状态迁回工作区后清理）。
pub fn unregister_from_index(workspace: &Path) -> Result<(), String> {
    let index_file = store_home().join("index.json");
    let Ok(mut root) = read_json(&index_file) else {
        return Ok(());
    };
    let Some(projects) = root.get_mut("projects").and_then(|v| v.as_object_mut()) else {
        return Ok(());
    };
    if projects.remove(&index_key(workspace)).is_none() {
        return Ok(());
    }
    write_json_atomic(&index_file, &root)
}

/// 全局索引位置：`ARCH_STORE_HOME` 优先，否则 `<home>/.arch-grower`。
/// 与 Python 的 `_store_home()` 一致。
pub fn store_home() -> PathBuf {
    if let Ok(v) = std::env::var("ARCH_STORE_HOME") {
        if !v.trim().is_empty() {
            return PathBuf::from(v);
        }
    }
    let home = std::env::var("USERPROFILE")
        .or_else(|_| std::env::var("HOME"))
        .unwrap_or_else(|_| ".".to_string());
    PathBuf::from(home).join(".arch-grower")
}

/// 索引键：小写 + 正斜杠（Windows 大小写不敏感，与 Python 端规则一致）。
pub fn index_key(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/").to_lowercase()
}

/// 在工作区找不到 `.arch` 时，查全局索引里登记的外部状态目录。
fn lookup_state_dir(cwd: &Path) -> Option<PathBuf> {
    let index_file = store_home().join("index.json");
    let value = read_json(&index_file).ok()?;
    let projects = value.get("projects")?.as_object()?;
    let hit = projects.get(&index_key(cwd))?;
    let dir = hit.get("state_dir").and_then(|v| v.as_str())?;
    let path = PathBuf::from(dir);
    path.is_dir().then_some(path)
}

/// 解析状态目录，顺序与 Python 端一致：
/// `ARCH_STATE_DIR` → `<cwd>/.arch` → 全局索引 → `<cwd>/.arch`（可能不存在）。
pub fn resolve_state_dir(cwd: &Path) -> PathBuf {
    if let Ok(v) = std::env::var("ARCH_STATE_DIR") {
        if !v.trim().is_empty() {
            return PathBuf::from(v);
        }
    }
    let local = cwd.join(".arch");
    if local.is_dir() {
        return local;
    }
    if let Some(found) = lookup_state_dir(cwd) {
        return found;
    }
    local
}
