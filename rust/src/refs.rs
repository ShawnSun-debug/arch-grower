//! 节点引用解析：`docs/x.md#6`、`case.json#a.b` 等，对齐 Python `refs.py`。

use serde_json::{Map, Value};
use std::path::Path;

const REF_WHOLE_FILE_LIMIT: usize = 4000;
const REF_SECTION_LIMIT: usize = 20000;

#[derive(Clone)]
struct Heading {
    line: usize,
    level: usize,
    title: String,
}

fn heading_of(line: &str) -> Option<(usize, String)> {
    let level = line.chars().take_while(|c| *c == '#').count();
    if !(1..=6).contains(&level) {
        return None;
    }
    let after = line.chars().nth(level)?;
    if !after.is_whitespace() {
        return None;
    }
    let rest = line.chars().skip(level).collect::<String>();
    Some((level, rest.trim().trim_end_matches('#').trim_end().to_string()))
}

fn md_headings(lines: &[&str]) -> Vec<Heading> {
    let mut out = Vec::new();
    let mut fence = String::new();
    for (i, line) in lines.iter().enumerate() {
        let trimmed = line.trim_start();
        let mark = if trimmed.starts_with("```") {
            Some("```".to_string())
        } else if trimmed.starts_with("~~~") {
            Some("~~~".to_string())
        } else {
            None
        };
        if let Some(mark) = mark {
            if fence == mark {
                fence.clear();
            } else if fence.is_empty() {
                fence = mark;
            }
            continue;
        }
        if !fence.is_empty() {
            continue;
        }
        if let Some((level, title)) = heading_of(line) {
            out.push(Heading { line: i, level, title });
        }
    }
    out
}

fn slug(text: &str) -> String {
    let mut kept = String::new();
    for c in text.trim().to_lowercase().chars() {
        if c.is_alphanumeric() || c == '_' || c == '-' || c.is_whitespace() {
            kept.push(c);
        }
    }
    let mut out = String::new();
    let mut in_space = false;
    for c in kept.chars() {
        if c.is_whitespace() {
            if !in_space {
                out.push('-');
                in_space = true;
            }
        } else {
            out.push(c);
            in_space = false;
        }
    }
    out
}

fn is_section_number(value: &str) -> bool {
    let mut parts = value.split('.');
    let Some(first) = parts.next() else { return false; };
    if first.is_empty() || !first.chars().all(|c| c.is_ascii_digit()) {
        return false;
    }
    parts.all(|part| !part.is_empty() && part.chars().all(|c| c.is_ascii_digit()))
}

fn strip_title_prefix(title: &str) -> &str {
    let mut rest = title.trim_start();
    if let Some(after) = rest.strip_prefix('§') {
        rest = after.trim_start();
    } else if let Some(after) = rest.strip_prefix("第") {
        rest = after.trim_start();
    }
    rest
}

fn number_prefix(title: &str, number: &str) -> bool {
    let rest = strip_title_prefix(title);
    let Some(after) = rest.strip_prefix(number) else { return false; };
    if let Some(first) = after.chars().next() {
        if first.is_ascii_digit() {
            return false;
        }
        let mut chars = after.chars();
        if chars.next() == Some('.') && chars.next().map(|c| c.is_ascii_digit()).unwrap_or(false) {
            return false;
        }
    }
    true
}

fn extract_md_section(text: &str, anchor: &str) -> Option<String> {
    let lines: Vec<&str> = text.split('\n').collect();
    let heads = md_headings(&lines);
    let want = anchor.trim();
    let number = want.trim_start_matches('§').trim();
    let tests: [&dyn Fn(&str) -> bool; 4] = [
        &|title| title.to_lowercase() == want.to_lowercase(),
        &|title| is_section_number(number) && number_prefix(title, number),
        &|title| slug(title) == slug(want),
        &|title| title.to_lowercase().contains(&want.to_lowercase()),
    ];
    for test in tests {
        for (idx, heading) in heads.iter().enumerate() {
            if test(&heading.title) {
                let end = heads
                    .iter()
                    .skip(idx + 1)
                    .find(|next| next.level <= heading.level)
                    .map(|next| next.line)
                    .unwrap_or(lines.len());
                return Some(lines[heading.line..end].join("\n").trim_end().to_string());
            }
        }
    }
    None
}

fn json_pointer(data: &Value, anchor: &str) -> Result<Value, String> {
    if let Some(value) = data.get(anchor) {
        return Ok(value.clone());
    }
    let mut current = data;
    for part in anchor.split('.') {
        match current {
            Value::Object(map) => {
                let Some(value) = map.get(part) else {
                    return Err(format!("key '{anchor}' not found"));
                };
                current = value;
            }
            Value::Array(items) => {
                let Ok(index) = part.parse::<usize>() else {
                    return Err(format!("list index '{part}' invalid"));
                };
                let Some(value) = items.get(index) else {
                    return Err(format!("list index '{part}' out of range"));
                };
                current = value;
            }
            _ => return Err(format!("pointer '{anchor}' not found")),
        }
    }
    Ok(current.clone())
}

fn char_len(value: &str) -> usize {
    value.chars().count()
}

/// Python `_resolve_ref` 的等价实现；返回对象键序为 ref → error/note/content。
pub fn resolve_ref(reference: &str) -> Value {
    let (path_text, anchor) = match reference.split_once('#') {
        Some((path, anchor)) => (path, anchor),
        None => (reference, ""),
    };
    let mut item = Map::new();
    item.insert("ref".into(), Value::String(reference.to_string()));
    let path = Path::new(path_text);
    if path_text.is_empty() || !path.is_file() {
        item.insert(
            "error".into(),
            Value::String("文件不存在（路径相对于项目根目录）".to_string()),
        );
        return Value::Object(item);
    }
    let suffix = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_lowercase();
    let content = if suffix == "md" || suffix == "markdown" {
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text.replace("\r\n", "\n"),
            Err(err) => {
                item.insert("error".into(), Value::String(format!("无法读取引用：{err}")));
                return Value::Object(item);
            }
        };
        if anchor.is_empty() {
            if char_len(&text) > REF_WHOLE_FILE_LIMIT {
                item.insert(
                    "note".into(),
                    Value::String(format!(
                        "整篇 {} 字符，未内联；请在引用里加 #章节 或让子代理自行查阅",
                        char_len(&text)
                    )),
                );
                return Value::Object(item);
            }
            text.trim().to_string()
        } else {
            match extract_md_section(&text, anchor) {
                Some(section) => section,
                None => {
                    let titles: Vec<String> = md_headings(&text.split('\n').collect::<Vec<_>>())
                        .into_iter()
                        .take(30)
                        .map(|heading| heading.title)
                        .collect();
                    let titles = if titles.is_empty() { "无".to_string() } else { titles.join(" | ") };
                    item.insert(
                        "error".into(),
                        Value::String(format!("未找到章节 '{anchor}'。可用标题：{titles}")),
                    );
                    return Value::Object(item);
                }
            }
        }
    } else if suffix == "json" && !anchor.is_empty() {
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(err) => {
                item.insert("error".into(), Value::String(format!("无法读取引用：{err}")));
                return Value::Object(item);
            }
        };
        let data: Value = match serde_json::from_str(&text) {
            Ok(value) => value,
            Err(err) => {
                item.insert("error".into(), Value::String(format!("无法读取引用：{err}")));
                return Value::Object(item);
            }
        };
        match json_pointer(&data, anchor) {
            Ok(value) => serde_json::to_string_pretty(&value).unwrap_or_default(),
            Err(err) => {
                item.insert("error".into(), Value::String(format!("无法读取引用：{err}")));
                return Value::Object(item);
            }
        }
    } else {
        item.insert(
            "note".into(),
            Value::String("非 Markdown 章节引用，内容未内联；请子代理按路径自行读取".to_string()),
        );
        return Value::Object(item);
    };
    let content = if char_len(&content) > REF_SECTION_LIMIT {
        let truncated: String = content.chars().take(REF_SECTION_LIMIT).collect();
        format!("{truncated}\n…（已截断，原文 {} 字符）", char_len(&content))
    } else {
        content
    };
    item.insert("content".into(), Value::String(content));
    Value::Object(item)
}
