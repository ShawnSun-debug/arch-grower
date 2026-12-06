//! 记录维护命令：`rescope` / `legacy` / `ground` / `migrate-records` / `export-task`。
//!
//! 前半段（scope 与 legacy）逐字符复刻 Python `record_ops.py`；migrate 与
//! export-task 的较大渲染见文件后半段。

use crate::model::{self, Project};
use crate::records;
use crate::refs;
use crate::shadow;
use crate::state;
use crate::views;
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};
use std::process::Command;

pub const LEGACY_GUIDE: &str = concat!(
    "迁移旧项目：逐条处理待处理记录（LG-xx），一次处理一条。\n",
    "1. arch legacy show 显示下一条原文、来源文件和所在标题（或 --id LG-xx 指定）。\n",
    "2. 判断内容类型并记录，一条原文可以拆成多条：\n",
    "   - 决策与硬约束 → arch verify --fact --constraint --scope <节点ID或阶段名> [--source 证据路径]\n",
    "     只有对所有节点都成立才省略 --scope（即 global）；与已有事实矛盾或更新它时加 --supersedes GT-xx。\n",
    "     改写用户确认过的约束时保持原意，不要加减条件。\n",
    "   - 废弃方案 → arch graveyard add --node <节点ID> --scheme <方案> --reason <原因>\n",
    "   - 待实测 / 待调研 / 待决策 → arch open add --question --scope <节点> [--blocking]\n",
    "      kind 选 device_test | research | decision，owner 选 user | agent\n",
    "   - 实现进度、验证程度、文档引用、实现文件 → arch set-node-state --node <节点ID> --impl/--verify/--add-ref/--file-path\n",
    "   - 流程规则（怎么提交、怎么评审等）→ 移到项目的 AGENTS.md，不进 arch 记录\n",
    "   - 调查过程 → 只把结论记为事实，用 --source 指向证据，不抄过程\n",
    "   - 过时、重复或无用 → 不记录\n",
    "3. arch legacy resolve --id LG-xx --note \"拆为 GT-12、OI-03\"（不记录的写明原因，如“过时：已被 GT-08 取代”）。\n",
    "4. arch legacy list 为空才算迁移完成。原文始终保留在 records.json，可用 legacy list --all / legacy show --id 对照。"
);

pub const NOT_MIGRATED_HINT: &str = "[RECORDS_NOT_MIGRATED] 本项目的 ground_truth.md / graveyard.md 还是旧格式，focus 与 export-task 会全文拼接。征得用户同意后运行 arch migrate-records：原文会切块存为待处理记录，再按 SKILL.md「迁移旧项目」逐条分类，之后 focus 只带与当前节点相关的内容。";

fn scope_text(scopes: &[String]) -> String {
    if scopes.is_empty() {
        "global".to_string()
    } else {
        scopes.join(", ")
    }
}

fn scopes_from_value(item: &Value) -> Vec<String> {
    match item.get("scope") {
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_string)
            .collect(),
        Some(Value::String(s)) => vec![s.clone()],
        _ => vec!["global".to_string()],
    }
}

fn walk_nodes(nodes: &[Value], ids: &mut Vec<String>, stages: &mut Vec<String>) {
    for node in nodes {
        if let Some(id) = node.get("id").and_then(Value::as_str) {
            ids.push(id.to_string());
        }
        if let Some(stage) = node.get("stage").and_then(Value::as_str) {
            if !stage.is_empty() {
                stages.push(stage.to_string());
            }
        }
        if let Some(children) = node.get("children").and_then(Value::as_array) {
            walk_nodes(children, ids, stages);
        }
    }
}

pub fn normalize_scopes(project: &Project, raw: &[String]) -> Result<Vec<String>, String> {
    let mut scopes: Vec<String> = Vec::new();
    for item in raw {
        let value = item.trim();
        if !value.is_empty() && !scopes.iter().any(|s| s == value) {
            scopes.push(value.to_string());
        }
    }
    if scopes.is_empty() {
        scopes.push("global".to_string());
    }
    if scopes.len() > 1 && scopes.iter().any(|s| s == "global") {
        return Err("作用域 global 不能和节点 / 阶段作用域混用。".to_string());
    }
    let mut ids: Vec<String> = Vec::new();
    let mut stages: Vec<String> = Vec::new();
    if let Some(nodes) = project.graph.get("nodes").and_then(Value::as_array) {
        walk_nodes(nodes, &mut ids, &mut stages);
    }
    let mut bad: Vec<String> = Vec::new();
    for scope in &scopes {
        if scope != "global" && !ids.contains(scope) && !stages.contains(scope) {
            bad.push(scope.clone());
        }
    }
    if !bad.is_empty() {
        stages.sort();
        stages.dedup();
        return Err(format!(
            "未知作用域：{}。作用域只能是 global、节点 ID（含折叠在模块内的子节点）或阶段名（节点的 stage）。现有阶段：{}。",
            bad.join(", "),
            if stages.is_empty() { "无".to_string() } else { stages.join(", ") }
        ));
    }
    Ok(scopes)
}

fn records_available(project: &Project) -> bool {
    project.dir.join("records.json").is_file()
}

fn no_records_error() -> String {
    "本项目还没有结构化记录 (.arch/records.json)。\nJIT 指令：先运行 arch migrate-records（MCP: arch_migrate_records）把现有 md 记录导入，再重试本命令。".to_string()
}

fn md_is_boilerplate(text: &str) -> bool {
    const TITLES: [&str; 4] = [
        "# 已验证现实事实与硬约束 (Ground Truth)",
        "# 废弃分支与踩坑记录 (Graveyard)",
        "# 待办项 (Open Items)",
        "# 踩坑记录",
    ];
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .all(|line| TITLES.contains(&line))
}

fn pending_md_edits(project: &Project, rec: &Value) -> Vec<String> {
    let mut out = Vec::new();
    let recorded = rec.get("rendered").and_then(Value::as_object);
    let rendered = records::render_all(rec);
    for (name, expected) in rendered {
        let path = project.dir.join(name);
        if !path.is_file() {
            continue;
        }
        let disk = std::fs::read_to_string(&path).unwrap_or_default();
        if disk == expected {
            continue;
        }
        let fresh_digest = format!("sha256:{}", records::sha256_hex(disk.as_bytes()));
        if let Some(recorded) = recorded {
            if recorded.get(name).and_then(Value::as_str) == Some(fresh_digest.as_str()) {
                continue;
            }
            if recorded.is_empty() && md_is_boilerplate(&disk) {
                continue;
            }
        } else if md_is_boilerplate(&disk) {
            continue;
        }
        out.push(name.to_string());
    }
    out
}

fn guard_rendered_md(project: &Project, rec: &Value) -> Result<(), String> {
    let pending = pending_md_edits(project, rec);
    if pending.is_empty() {
        return Ok(());
    }
    Err(format!(
        "{} 里有手改内容（与 records.json 的渲染结果不一致）。这些 md 由工具从 .arch/records.json 生成，继续写入会覆盖手改部分。\nJIT 指令：先运行 arch migrate-records 导入这些内容，再重试本命令；之后用 CLI / MCP 命令维护记录，不要手改 md。（写入中断导致的过期 md 会在加载时自动修复，不会触发本错误。）",
        pending.join("、")
    ))
}

fn load_for_write(project: &Project) -> Result<Value, String> {
    if !records_available(project) {
        return Err(no_records_error());
    }
    let rec = records::load(project)?;
    guard_rendered_md(project, &rec)?;
    Ok(rec)
}

fn load_for_read(project: &Project) -> Result<Value, String> {
    if !records_available(project) {
        return Err(no_records_error());
    }
    records::load(project)
}

fn superseded_map(rec: &Value) -> HashMap<String, String> {
    let mut out = HashMap::new();
    if let Some(facts) = rec.get("facts").and_then(Value::as_array) {
        for fact in facts {
            let replacement = fact.get("id").and_then(Value::as_str).unwrap_or("");
            if let Some(items) = fact.get("supersedes").and_then(Value::as_array) {
                for old in items.iter().filter_map(Value::as_str) {
                    out.entry(old.to_string())
                        .or_insert_with(|| replacement.to_string());
                }
            }
        }
    }
    out
}

fn global_fact_budget(rec: &Value) -> (usize, i64) {
    let gone = superseded_map(rec);
    let mut used = 0usize;
    if let Some(facts) = rec.get("facts").and_then(Value::as_array) {
        for fact in facts {
            let id = fact.get("id").and_then(Value::as_str).unwrap_or("");
            if gone.contains_key(id) || !views::is_global(fact) {
                continue;
            }
            used += views::fact_line(fact, false).chars().count();
        }
    }
    let limit = rec
        .get("settings")
        .and_then(|s| s.get("global_fact_char_limit"))
        .and_then(Value::as_i64)
        .filter(|n| *n > 0)
        .unwrap_or(3000);
    (used, limit)
}

pub fn rescope(project: &Project, record_id: &str, raw_scope: &[String]) -> Result<String, String> {
    let mut rec = load_for_write(project)?;
    let pool_key = if record_id.starts_with("GT-") {
        "facts"
    } else if record_id.starts_with("OI-") {
        "open_items"
    } else {
        return Err("rescope 只适用于事实 (GT-xx) 和待办项 (OI-xx)。墓志的作用域就是它记录的节点。".to_string());
    };
    let index = rec
        .get(pool_key)
        .and_then(Value::as_array)
        .and_then(|items| {
            items.iter().position(|item| {
                item.get("id").and_then(Value::as_str) == Some(record_id)
            })
        });
    let Some(index) = index else {
        return Err(format!("记录 '{record_id}' 不存在。"));
    };
    let scopes = normalize_scopes(project, raw_scope)?;
    let old_scopes = scopes_from_value(&rec[pool_key][index]);
    let old = scope_text(&old_scopes);
    if old_scopes == scopes {
        return Ok(format!("{record_id} 的作用域已经是 {}。", scope_text(&scopes)));
    }
    let new_text = scope_text(&scopes);
    rec[pool_key][index]["scope"] = Value::Array(scopes.into_iter().map(Value::String).collect());
    records::save(project, rec.clone())?;
    shadow::commit(
        &project.dir,
        &format!("rescope-{record_id}"),
        &format!("rescope {record_id}: {old} -> {new_text}"),
    )?;
    let (used, limit) = global_fact_budget(&rec);
    Ok(format!(
        "已把 {record_id} 的作用域从 {old} 改为 {new_text}。\nglobal 事实现为 {used} / {limit} 字符。"
    ))
}

pub fn legacy(
    project: &Project,
    action: &str,
    record_id: &str,
    note: &str,
    include_resolved: bool,
) -> Result<String, String> {
    if action == "resolve" {
        let mut rec = load_for_write(project)?;
        let index = rec
            .get("legacy")
            .and_then(Value::as_array)
            .and_then(|items| items.iter().position(|lg| lg.get("id").and_then(Value::as_str) == Some(record_id)))
            .ok_or_else(|| format!("遗留记录 '{record_id}' 不存在。用 arch legacy list 查看编号。"))?;
        if rec["legacy"][index].get("status").and_then(Value::as_str) == Some("resolved") {
            return Ok(format!("{record_id} 已处理过。"));
        }
        rec["legacy"][index]["status"] = json!("resolved");
        rec["legacy"][index]["note"] = json!(note.trim());
        rec["legacy"][index]["resolved_at"] = json!(records::today());
        records::save(project, rec.clone())?;
        shadow::commit(
            &project.dir,
            &format!("legacy-{record_id}"),
            &format!("legacy resolve {record_id}"),
        )?;
        let left = rec
            .get("legacy")
            .and_then(Value::as_array)
            .map(|items| {
                items.iter().filter(|lg| lg.get("status").and_then(Value::as_str) != Some("resolved")).count()
            })
            .unwrap_or(0);
        return Ok(format!(
            "已将 {record_id} 标记为已处理（原文仍保存在 records.json）。剩余待处理 {left} 条。"
        ));
    }

    let rec = load_for_read(project)?;
    if action == "list" {
        let items: Vec<&Value> = rec
            .get("legacy")
            .and_then(Value::as_array)
            .map(|items| {
                items.iter().filter(|lg| {
                    include_resolved || lg.get("status").and_then(Value::as_str) != Some("resolved")
                }).collect()
            })
            .unwrap_or_default();
        if items.is_empty() {
            return Ok("没有待处理的未分类遗留记录。".to_string());
        }
        let mut out = vec![format!("迁移原文 {} 条（arch legacy show 看下一条全文）：", items.len())];
        for lg in &items {
            let text = lg.get("text").and_then(Value::as_str).unwrap_or("");
            let first = text.lines().map(str::trim).find(|line| !line.is_empty()).unwrap_or("");
            let first: String = first.chars().take(60).collect();
            let state = if lg.get("status").and_then(Value::as_str) == Some("resolved") { "已处理" } else { "待处理" };
            let source = lg.get("source").and_then(Value::as_str).unwrap_or("");
            let section = lg.get("section").and_then(Value::as_str).unwrap_or("");
            let where_text = format!("{source}{}", if section.is_empty() { String::new() } else { format!(" · {section}") });
            let chars = text.chars().count();
            out.push(format!("- [{}] {state} · {where_text} · {chars} 字符：{first}", lg.get("id").and_then(Value::as_str).unwrap_or("")));
        }
        if items.iter().any(|lg| lg.get("status").and_then(Value::as_str) != Some("resolved")) {
            out.push(LEGACY_GUIDE.to_string());
        }
        return Ok(out.join("\n"));
    }

    let mut target_id = record_id.to_string();
    if action == "show" && target_id.is_empty() {
        let pending = rec
            .get("legacy")
            .and_then(Value::as_array)
            .and_then(|items| items.iter().find(|lg| lg.get("status").and_then(Value::as_str) != Some("resolved")));
        let Some(pending) = pending else {
            return Ok("没有待处理的迁移原文，迁移已完成。".to_string());
        };
        target_id = pending.get("id").and_then(Value::as_str).unwrap_or("").to_string();
    }
    let item = rec
        .get("legacy")
        .and_then(Value::as_array)
        .and_then(|items| items.iter().find(|lg| lg.get("id").and_then(Value::as_str) == Some(target_id.as_str())))
        .ok_or_else(|| format!("遗留记录 '{target_id}' 不存在。用 arch legacy list 查看编号。"))?;
    if action == "show" {
        let source = item.get("source").and_then(Value::as_str).unwrap_or("");
        let section = item.get("section").and_then(Value::as_str).unwrap_or("");
        let mut head = format!("[{target_id}] 来自 {source}");
        if !section.is_empty() {
            head.push_str(&format!(" · 标题：{section}"));
        }
        let text = item.get("text").and_then(Value::as_str).unwrap_or("");
        if item.get("status").and_then(Value::as_str) == Some("resolved") {
            return Ok(format!("{head}（已处理：{}）\n\n{text}", item.get("note").and_then(Value::as_str).unwrap_or("")));
        }
        let left = rec
            .get("legacy")
            .and_then(Value::as_array)
            .map(|items| items.iter().filter(|lg| lg.get("status").and_then(Value::as_str) != Some("resolved")).count())
            .unwrap_or(0);
        return Ok(format!(
            "{head}（待处理共 {left} 条）\n\n{text}\n\n处理：按类型用 verify --scope [--supersedes] / graveyard add / open add / set-node-state 记录，流程规则移到项目 AGENTS.md，无用的不记；然后 arch legacy resolve --id {target_id} --note \"拆为 ...\"（完整步骤：arch legacy list）。"
        ));
    }
    Err(format!("legacy 的操作只能是 list / show / resolve，收到：{action}"))
}

pub fn ground(project: &Project, source_type: &str, source: &str, note: &str) -> Result<String, String> {
    let path = project.dir.join("grounding.json");
    let mut data = if path.is_file() {
        state::read_json(&path)?
    } else {
        json!({"sources": []})
    };
    let mut item = Map::new();
    item.insert("type".into(), Value::String(source_type.to_string()));
    item.insert("source".into(), Value::String(source.to_string()));
    item.insert("note".into(), Value::String(note.to_string()));
    item.insert("added_at".into(), Value::String(records::now_iso()));
    let item = Value::Object(item);
    match data.get_mut("sources").and_then(Value::as_array_mut) {
        Some(items) => items.push(item),
        None => return Err("grounding.json 的 sources 必须是数组。".to_string()),
    }
    // 一律写 LF，与 graph/records 的约定一致；不再复刻 Python 文本模式
    // 在 Windows 上的 CRLF 行为（Python 引擎已移除）。
    let mut text = serde_json::to_string_pretty(&data)
        .map_err(|e| format!("序列化 grounding.json 失败：{e}"))?;
    text.push('\n');
    std::fs::write(&path, text.as_bytes())
        .map_err(|e| format!("写 {} 失败：{e}", path.display()))?;
    Ok(format!("已挂载 Grounding 数据源 ({source_type}): {source}"))
}


// ---------------------------------------------------------------------------
// migrate-records
// ---------------------------------------------------------------------------

#[derive(Clone)]
struct Heading {
    level: usize,
    raw: String,
    used: bool,
}

#[derive(Clone)]
struct Chunk {
    text: String,
    section: String,
}

#[derive(Default)]
struct MigrateStats {
    legacy: usize,
    skipped: usize,
}

fn strip_blank_edges(mut lines: Vec<String>) -> Vec<String> {
    while lines.first().map(|line| line.trim().is_empty()).unwrap_or(false) {
        lines.remove(0);
    }
    while lines.last().map(|line| line.trim().is_empty()).unwrap_or(false) {
        lines.pop();
    }
    lines
}

fn heading_of(raw: &str) -> Option<(usize, String)> {
    let level = raw.chars().take_while(|c| *c == '#').count();
    if !(1..=6).contains(&level) {
        return None;
    }
    let after = raw.chars().nth(level)?;
    if !after.is_whitespace() {
        return None;
    }
    let rest = raw.chars().skip(level).collect::<String>();
    let title = rest.trim().trim_end_matches('#').trim_end().to_string();
    Some((level, title))
}

fn fence_marker(raw: &str) -> Option<String> {
    let trimmed = raw.trim_start();
    if trimmed.starts_with("```") {
        Some("```".to_string())
    } else if trimmed.starts_with("~~~") {
        Some("~~~".to_string())
    } else {
        None
    }
}

fn is_item_line(raw: &str) -> bool {
    let bytes = raw.as_bytes();
    if bytes.is_empty() {
        return false;
    }
    let after_marker = if matches!(bytes[0], b'-' | b'*' | b'+') {
        1
    } else {
        let digits = bytes.iter().take_while(|b| b.is_ascii_digit()).count();
        if digits == 0 || !matches!(bytes.get(digits), Some(b'.') | Some(b')')) {
            return false;
        }
        digits + 1
    };
    if after_marker >= raw.len() || !raw[after_marker..].starts_with(char::is_whitespace) {
        return false;
    }
    let rest = raw[after_marker..].trim_start();
    !rest.is_empty()
}

fn emit_chunk(chunks: &mut Vec<Chunk>, stack: &mut [Heading], lines: Vec<String>) {
    if lines.is_empty() {
        return;
    }
    let section = stack
        .iter()
        .map(|h| h.raw.as_str())
        .collect::<Vec<_>>()
        .join(" / ");
    for heading in stack.iter_mut() {
        heading.used = true;
    }
    chunks.push(Chunk {
        text: lines.join("\n"),
        section,
    });
}

fn flush_block(
    chunks: &mut Vec<Chunk>,
    stack: &mut [Heading],
    block: &mut Vec<String>,
    kind: &mut String,
) {
    let lines = strip_blank_edges(std::mem::take(block));
    *kind = String::new();
    emit_chunk(chunks, stack, lines);
}

fn close_headings(chunks: &mut Vec<Chunk>, stack: &mut Vec<Heading>, level: usize) {
    while let Some(last) = stack.last() {
        if last.level < level {
            break;
        }
        let heading = stack.pop().unwrap();
        if !heading.used {
            emit_chunk(chunks, stack, vec![heading.raw]);
        }
    }
}

fn chunk_md(text: &str) -> Vec<Chunk> {
    const DEFAULT_TITLES: [&str; 4] = [
        "# 已验证现实事实与硬约束 (Ground Truth)",
        "# 废弃分支与踩坑记录 (Graveyard)",
        "# 待办项 (Open Items)",
        "# 踩坑记录",
    ];
    let mut chunks = Vec::new();
    let mut stack: Vec<Heading> = Vec::new();
    let mut block: Vec<String> = Vec::new();
    let mut kind = String::new();
    let mut fence: Option<String> = None;

    for raw in text.lines() {
        let stripped = raw.trim();
        if let Some(open) = &fence {
            block.push(raw.to_string());
            if stripped.starts_with(open.as_str()) {
                fence = None;
            }
            continue;
        }
        if stripped == records::MARKER || DEFAULT_TITLES.contains(&stripped) {
            continue;
        }
        if let Some(mark) = fence_marker(raw) {
            if !(kind == "item" && (raw.starts_with(' ') || raw.starts_with('\t')))
                && kind != "para" {
                    flush_block(&mut chunks, &mut stack, &mut block, &mut kind);
                    kind = "para".to_string();
                }
            block.push(raw.to_string());
            fence = Some(mark);
            continue;
        }
        if let Some((level, _title)) = heading_of(raw) {
            flush_block(&mut chunks, &mut stack, &mut block, &mut kind);
            close_headings(&mut chunks, &mut stack, level);
            // Python 的 heading stack 保存去掉首尾空白的原始标题行（含 `##`）。
            stack.push(Heading {
                level,
                raw: raw.trim().to_string(),
                used: false,
            });
            continue;
        }
        if is_item_line(raw) {
            flush_block(&mut chunks, &mut stack, &mut block, &mut kind);
            kind = "item".to_string();
            block.push(raw.to_string());
            continue;
        }
        if kind == "item" && (stripped.is_empty() || raw.starts_with(' ') || raw.starts_with('\t')) {
            block.push(raw.to_string());
            continue;
        }
        if kind != "para" {
            if stripped.is_empty() {
                continue;
            }
            flush_block(&mut chunks, &mut stack, &mut block, &mut kind);
            kind = "para".to_string();
        }
        block.push(raw.to_string());
    }
    flush_block(&mut chunks, &mut stack, &mut block, &mut kind);
    close_headings(&mut chunks, &mut stack, 0);
    chunks
}

fn added_lines(text: &str, expected: &str) -> String {
    let mut budget: HashMap<String, usize> = HashMap::new();
    for line in expected.split('\n') {
        *budget.entry(line.to_string()).or_insert(0) += 1;
    }
    let mut kept: Vec<&str> = Vec::new();
    for line in text.split('\n') {
        if let Some(left) = budget.get_mut(line) {
            if *left > 0 {
                *left -= 1;
                continue;
            }
        }
        kept.push(line);
    }
    kept.join("\n")
}

fn import_chunks(
    rec: &mut Value,
    chunks: Vec<Chunk>,
    source: &str,
    known: &mut HashSet<(String, String, String)>,
    stats: &mut MigrateStats,
) {
    for chunk in chunks {
        let key = (source.to_string(), chunk.section.clone(), chunk.text.clone());
        if known.contains(&key) {
            stats.skipped += 1;
            continue;
        }
        known.insert(key);
        let items = rec
            .get("legacy")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let id = records::next_id(&items, "LG");
        let entry = json!({
            "id": id,
            "source": source,
            "section": chunk.section,
            "text": chunk.text,
            "status": "open",
            "note": "",
            "imported": records::today(),
        });
        if let Some(items) = rec.get_mut("legacy").and_then(Value::as_array_mut) {
            items.push(entry);
        }
        stats.legacy += 1;
    }
}

pub fn migrate_records(project: &Project) -> Result<String, String> {
    if !project.dir.is_dir() {
        return Err("未找到 .arch/ 目录。请在持有 .arch/ 的项目根目录执行。".to_string());
    }
    let first_time = !records_available(project);
    let mut rec = if first_time {
        records::default_records(3000)
    } else {
        records::load(project)?
    };
    let expected = records::render_all(&rec);
    let mut stats = MigrateStats::default();
    let mut known: HashSet<(String, String, String)> = HashSet::new();
    if let Some(items) = rec.get("legacy").and_then(Value::as_array) {
        for item in items {
            known.insert((
                item.get("source").and_then(Value::as_str).unwrap_or("").to_string(),
                item.get("section").and_then(Value::as_str).unwrap_or("").to_string(),
                item.get("text").and_then(Value::as_str).unwrap_or("").to_string(),
            ));
        }
    }
    for name in [records::GT_FILE, records::GY_FILE, records::OPEN_FILE] {
        let path = project.dir.join(name);
        if !path.is_file() {
            continue;
        }
        let mut text = std::fs::read_to_string(&path)
            .map_err(|e| format!("读 {} 失败：{e}", path.display()))?
            .replace("\r\n", "\n");
        let expected_text = expected
            .iter()
            .find(|(expected_name, _)| *expected_name == name)
            .map(|(_, text)| text.as_str())
            .unwrap_or("");
        if text == expected_text || md_is_boilerplate(&text) {
            continue;
        }
        if text.contains(records::MARKER) {
            text = added_lines(&text, expected_text);
        }
        let chunks = chunk_md(&text);
        import_chunks(&mut rec, chunks, name, &mut known, &mut stats);
    }

    if !first_time && stats.legacy == 0 {
        let mut out = "记录已是最新：没有需要导入的新内容。".to_string();
        if stats.skipped > 0 {
            out.push_str(&format!("（跳过重复 {} 条）", stats.skipped));
        }
        if !pending_md_edits(project, &rec).is_empty() {
            records::save(project, rec.clone())?;
            out.push_str("\nmd 里的删改不会生效，已按 records.json 重新生成；改动记录请用 verify --supersedes、rescope 等命令。");
        }
        return Ok(out);
    }

    let stamp = records::stamp();
    shadow::commit(
        &project.dir,
        &format!("pre-migrate-records-{stamp}"),
        "snapshot before migrate-records",
    )?;
    records::save(project, rec.clone())?;
    shadow::commit(
        &project.dir,
        &format!("migrate-records-{stamp}"),
        "migrate-records",
    )?;
    let pending = rec
        .get("legacy")
        .and_then(Value::as_array)
        .map(|items| items.iter().filter(|lg| lg.get("status").and_then(Value::as_str) != Some("resolved")).count())
        .unwrap_or(0);
    // 只报文件名，不报绝对路径：后者随机器而变（临时目录、CI 的
    // /home/runner/...），会让输出不可重现，golden 无从比对。
    let records_path = project.dir.join("records.json");
    let records_label = records_path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "records.json".to_string());
    let mut out = vec![
        format!(
            "已{}到 {}（迁移前快照：pre-migrate-records-{stamp}）：",
            if first_time { "迁移" } else { "导入" },
            records_label
        ),
        format!(
            "原文切为 {} 条待处理记录（跳过重复 {} 条），现共 {pending} 条待处理。原文一字不改地保存在 records.json，处理完前仍显示在生成的 md 里。",
            stats.legacy, stats.skipped
        ),
        "ground_truth.md / graveyard.md / open_items.md 现由工具生成，不要再手改。".to_string(),
    ];
    if pending > 0 {
        out.push(format!("[LEGACY_RECORDS] JIT 指令：现在逐条处理这 {pending} 条记录。\n{LEGACY_GUIDE}"));
    }
    Ok(out.join("\n"))
}


// ---------------------------------------------------------------------------
// export-task helpers
// ---------------------------------------------------------------------------

fn normalized_verify_export(node: &Value) -> Value {
    let mut map = Map::new();
    let (level, date) = match node.get("verify") {
        Some(Value::String(s)) if model::VERIFY_LEVELS.contains(&s.as_str()) => (s.as_str(), ""),
        Some(Value::Object(o)) => {
            let level = o.get("level").and_then(Value::as_str).unwrap_or("");
            if model::VERIFY_LEVELS.contains(&level) {
                (level, o.get("date").and_then(Value::as_str).unwrap_or(""))
            } else {
                ("none", "")
            }
        }
        _ => ("none", ""),
    };
    map.insert("level".into(), Value::String(level.to_string()));
    map.insert("date".into(), Value::String(date.to_string()));
    Value::Object(map)
}

fn node_view(node: &Value) -> Value {
    let st = model::node_state(node);
    let mut map = match node.as_object() {
        Some(o) => o.clone(),
        None => Map::new(),
    };
    map.insert("impl".into(), Value::String(st.impl_level));
    map.insert("verify".into(), normalized_verify_export(node));
    map.insert(
        "refs".into(),
        Value::Array(st.refs.iter().cloned().map(Value::String).collect()),
    );
    Value::Object(map)
}

fn public_edge(edge: &Value) -> Value {
    let mut map = match edge.as_object() {
        Some(o) => o.clone(),
        None => Map::new(),
    };
    map.remove("members");
    map.remove("auto_contract");
    Value::Object(map)
}

fn find_node(nodes: &[Value], id: &str) -> Option<Value> {
    for node in nodes {
        if node.get("id").and_then(Value::as_str) == Some(id) {
            return Some(node.clone());
        }
        if let Some(children) = node.get("children").and_then(Value::as_array) {
            if let Some(found) = find_node(children, id) {
                return Some(found);
            }
        }
    }
    None
}

fn collect_child_ids(node: &Value, out: &mut HashSet<String>) {
    if let Some(children) = node.get("children").and_then(Value::as_array) {
        for child in children {
            if let Some(id) = child.get("id").and_then(Value::as_str) {
                out.insert(id.to_string());
            }
            collect_child_ids(child, out);
        }
    }
}

fn context_keys(project: &Project, node_id: &str) -> HashSet<String> {
    let mut keys = HashSet::new();
    keys.insert(node_id.to_string());
    let nodes: Vec<Value> = project.nodes().into_iter().cloned().collect();
    if let Some(node) = find_node(&nodes, node_id) {
        if let Some(stage) = node.get("stage").and_then(Value::as_str) {
            if !stage.is_empty() {
                keys.insert(stage.to_string());
            }
        }
        collect_child_ids(&node, &mut keys);
    }
    keys
}

fn scope_list_for_match(record: &Value) -> Vec<String> {
    match record.get("scope") {
        Some(Value::Array(items)) if !items.is_empty() => items
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_string)
            .collect(),
        Some(Value::String(s)) if !s.is_empty() => vec![s.clone()],
        _ => vec!["global".to_string()],
    }
}

fn scope_matches(record: &Value, keys: &HashSet<String>) -> bool {
    scope_list_for_match(record)
        .iter()
        .any(|scope| keys.contains(scope))
}

fn active_facts_value(rec: &Value) -> Vec<Value> {
    let gone = superseded_map(rec);
    rec.get("facts")
        .and_then(Value::as_array)
        .map(|items| {
            items.iter().filter(|f| {
                let id = f.get("id").and_then(Value::as_str).unwrap_or("");
                !gone.contains_key(id)
            }).cloned().collect()
        })
        .unwrap_or_default()
}

fn fit_global_facts(rec: &Value) -> (Vec<Value>, usize) {
    let mut kept: Vec<Value> = Vec::new();
    let mut used = 0usize;
    let mut total = 0usize;
    let limit = rec
        .get("settings")
        .and_then(|s| s.get("global_fact_char_limit"))
        .and_then(Value::as_i64)
        .filter(|n| *n > 0)
        .unwrap_or(3000);
    for fact in active_facts_value(rec) {
        if !views::is_global(&fact) {
            continue;
        }
        total += 1;
        let size = views::fact_line(&fact, false).chars().count();
        if !kept.is_empty() && used + size > limit as usize {
            continue;
        }
        kept.push(fact);
        used += size;
    }
    let hidden = total - kept.len();
    (kept, hidden)
}

fn signature_line(line: &str) -> bool {
    if !line.starts_with("+") && !line.starts_with("-") {
        return false;
    }
    let mut rest = line[1..].trim_start();
    const MODIFIERS: [&str; 10] = [
        "export", "default", "public", "private", "protected", "internal", "static", "abstract", "async", "unsafe",
    ];
    if rest.starts_with("export") || rest.starts_with("module.exports") || rest.starts_with("exports") {
        return true;
    }
    loop {
        let mut stripped = false;
        if let Some(after) = rest.strip_prefix("pub") {
            let after = after.trim_start();
            if let Some(close) = after.strip_prefix("(") {
                if let Some(position) = close.find(")") {
                    rest = close[position + 1..].trim_start();
                    stripped = true;
                }
            } else if after.starts_with(char::is_whitespace) {
                rest = after;
                stripped = true;
            }
        }
        if !stripped {
            for modifier in MODIFIERS {
                if let Some(after) = rest.strip_prefix(modifier) {
                    if after.starts_with(char::is_whitespace) {
                        rest = after.trim_start();
                        stripped = true;
                        break;
                    }
                }
            }
        }
        if !stripped {
            break;
        }
    }
    for keyword in ["def", "class", "function", "interface", "fn", "func", "struct", "trait", "enum", "type", "impl"] {
        if let Some(after) = rest.strip_prefix(keyword) {
            let next = after.chars().next();
            if !next.map(|c| c.is_alphanumeric() || c == '_').unwrap_or(false) {
                return true;
            }
        }
    }
    false
}

fn check_node_drift(project: &Project, node: &Value) -> Result<(), String> {
    let files = model::node_state(node).files;
    let existing: Vec<String> = files
        .into_iter()
        .filter(|f| std::path::Path::new(f).is_file())
        .collect();
    let last_tag = node.get("last_tag").and_then(Value::as_str).unwrap_or("");
    if existing.is_empty() || last_tag.is_empty() || !shadow::enabled(&project.dir) {
        return Ok(());
    }
    let file_path = existing.join(", ");
    let mut command = Command::new("git");
    for key in ["GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE"] {
        command.env_remove(key);
    }
    let output = command
        .env("GIT_DIR", project.dir.join("shadow.git"))
        .env("GIT_WORK_TREE", &project.dir)
        .args(["-c", "user.name=arch-grower", "-c", "user.email=arch@local"])
        .arg("diff")
        .arg(last_tag)
        .arg("--")
        .args(&existing)
        .output()
        .map_err(|e| format!("Shadow Git diff 失败：{e}"))?;
    let diff = String::from_utf8_lossy(&output.stdout);
    if diff.trim().is_empty() {
        return Ok(());
    }
    let signature_changed = diff.lines().any(|line| {
        !line.starts_with("+++") && !line.starts_with("---") && signature_line(line)
    });
    if signature_changed {
        return Err(format!(
            "[ContractDriftError] 检测到人类手动修改了 {file_path} 的函数/接口签名！\nJIT 指令：\n1. 严禁直接覆盖该文件。\n2. 立即向用户确认：是以当前代码签名为准同步更新上下游契约，还是回退签名？\n3. 确认后运行 sync-manual 更新快照。"
        ));
    }
    Err(format!(
        "[ManualDriftError] 检测到人类手动微调了 {file_path} 的内部实现！\nJIT 指令：\n1. 严禁直接覆盖该文件。\n2. 拉起轻量子代理阅读 diff 并用一句话总结人类改动。\n3. 调用 sync-manual (node='{}', summary='...') 更新影子快照后再继续。",
        node.get("id").and_then(Value::as_str).unwrap_or("")
    ))
}


pub fn export_task(
    project: &Project,
    node_id: &str,
    scope: &str,
    full: bool,
    force: bool,
) -> Result<String, String> {
    if !scope.is_empty() {
        return Err("[NOT_PORTED] export-task 的子系统作用域尚未移植（subsystem 模块为后续任务）。".to_string());
    }
    let nodes_snapshot: Vec<Value> = project.nodes().into_iter().cloned().collect();
    let node = find_node(&nodes_snapshot, node_id)
        .ok_or_else(|| format!("节点 '{node_id}' 不存在。"))?;
    if node.get("status").and_then(Value::as_str) == Some("hole") {
        return Err(format!(
            "节点 '{node_id}' 仍处于 '?' 待定状态，请先通过 collapse 确定节点规范后再导出编码任务。"
        ));
    }
    check_node_drift(project, &node)?;

    let records_enabled = records_available(project);
    let keys = context_keys(project, node_id);
    let mut blocking: Vec<(String, String)> = Vec::new();
    if records_enabled {
        let rec = load_for_read(project)?;
        for item in rec.get("open_items").and_then(Value::as_array).into_iter().flatten() {
            if item.get("status").and_then(Value::as_str) == Some("resolved") {
                continue;
            }
            if !item.get("blocking").and_then(Value::as_bool).unwrap_or(false) {
                continue;
            }
            if views::is_global(item) || !scope_matches(item, &keys) {
                continue;
            }
            blocking.push((
                item.get("id").and_then(Value::as_str).unwrap_or("").to_string(),
                item.get("question").and_then(Value::as_str).unwrap_or("").to_string(),
            ));
        }
    }
    if !blocking.is_empty() && !force {
        return Err(format!(
            "节点 '{node_id}' 还有未决的阻塞问题，先对齐需求再派活：\n  - {}\nJIT 指令：用 arch open resolve --id <ID> --resolution <结论> 结案（结论会同时沉淀为同作用域的事实）。确认这些阻塞与本次任务无关时，加 --force 强行导出。",
            blocking
                .iter()
                .map(|(id, question)| format!("{id}：{question}"))
                .collect::<Vec<_>>()
                .join("\n  - ")
        ));
    }

    let mut task = Map::new();
    task.insert("worker_instruction".into(), Value::String("你是独立的实现子代理。严格仅实现以下单节点契约：1) 采用 Port/Adapter 分离易变外部接口；2) 按主代理给定的变更范围和项目规则验证上下游契约；3) 若 type=='reality_gate'，按项目要求验证真实环境约束；4) 按主代理给定的快照安排处理 commit-node，并返回 <=3 行结果摘要。".to_string()));
    task.insert("target_node".into(), node_view(&node));

    let edges = project.graph.get("edges").and_then(Value::as_array).cloned().unwrap_or_default();
    let in_edges: Vec<Value> = edges
        .iter()
        .filter(|edge| {
            edge.get("to").and_then(Value::as_str) == Some(node_id)
                || (edge.get("kind").and_then(Value::as_str) == Some("bidirectional")
                    && edge.get("from").and_then(Value::as_str) == Some(node_id))
        })
        .map(public_edge)
        .collect();
    let out_edges: Vec<Value> = edges
        .iter()
        .filter(|edge| {
            edge.get("from").and_then(Value::as_str) == Some(node_id)
                || (edge.get("kind").and_then(Value::as_str) == Some("bidirectional")
                    && edge.get("to").and_then(Value::as_str) == Some(node_id))
        })
        .map(public_edge)
        .collect();
    task.insert("input_contracts".into(), Value::Array(in_edges));
    task.insert("output_contracts".into(), Value::Array(out_edges));

    if records_enabled {
        let rec = load_for_read(project)?;
        let active = active_facts_value(&rec);
        let (kept_globals, hidden_globals) = fit_global_facts(&rec);
        task.insert(
            "global_facts".into(),
            Value::Array(kept_globals.iter().map(|f| Value::String(views::fact_line(f, false))).collect()),
        );
        if hidden_globals > 0 {
            task.insert(
                "global_facts_omitted".into(),
                Value::String(format!(
                    "{hidden_globals} 条 global 事实超出预算未内联；arch facts --all 查看，或用 arch rescope 收窄作用域"
                )),
            );
        }
        task.insert(
            "node_facts".into(),
            Value::Array(
                active
                    .iter()
                    .filter(|f| !views::is_global(f) && scope_matches(f, &keys))
                    .map(|f| Value::String(views::fact_line(f, true)))
                    .collect(),
            ),
        );
        task.insert(
            "graveyard".into(),
            Value::Array(
                rec.get("graveyard")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter(|g| g.get("node").and_then(Value::as_str) == Some(node_id))
                    .map(|g| Value::String(views::grave_line(g)))
                    .collect(),
            ),
        );
        task.insert(
            "open_items".into(),
            Value::Array(
                rec.get("open_items")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter(|o| {
                        o.get("status").and_then(Value::as_str) != Some("resolved")
                            && (scope_matches(o, &keys)
                                || (views::is_global(o)
                                    && o.get("blocking").and_then(Value::as_bool).unwrap_or(false)))
                    })
                    .map(|o| Value::String(views::open_line(o)))
                    .collect(),
            ),
        );
        let blocking_globals: Vec<Value> = rec
            .get("open_items")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter(|o| {
                o.get("status").and_then(Value::as_str) != Some("resolved")
                    && o.get("blocking").and_then(Value::as_bool).unwrap_or(false)
                    && views::is_global(o)
            })
            .map(|o| Value::String(views::open_line(o)))
            .collect();
        if !blocking_globals.is_empty() {
            task.insert("blocking_globals".into(), Value::Array(blocking_globals));
        }
    } else {
        let gt = std::fs::read_to_string(project.dir.join(records::GT_FILE))
            .unwrap_or_default()
            .trim()
            .to_string();
        let gy = std::fs::read_to_string(project.dir.join(records::GY_FILE))
            .unwrap_or_default()
            .trim()
            .to_string();
        task.insert("global_ground_truth".into(), Value::String(gt));
        task.insert("global_graveyard".into(), Value::String(gy));
        task.insert("records_hint".into(), Value::String(NOT_MIGRATED_HINT.to_string()));
    }

    let all_refs = model::node_state(&node).refs;
    if !all_refs.is_empty() {
        let cap = if full { 0usize } else { 30000usize };
        let mut items: Vec<Value> = Vec::new();
        let mut inlined = 0usize;
        for reference in all_refs {
            let mut item = refs::resolve_ref(&reference);
            let size = item
                .get("content")
                .and_then(Value::as_str)
                .map(|s| s.chars().count())
                .unwrap_or(0);
            if cap > 0 && size > 0 && inlined + size > cap {
                let mut replacement = Map::new();
                replacement.insert("ref".into(), Value::String(reference.clone()));
                replacement.insert(
                    "note".into(),
                    Value::String(format!(
                        "未内联：本卡引用内容已达聚合上限 {cap} 字符（此前已内联 {inlined} 字符）。请按路径自行读取该章节；确需全部内联用 arch export-task --full"
                    )),
                );
                item = Value::Object(replacement);
            } else {
                inlined += size;
            }
            items.push(item);
        }
        task.insert("ref_sections".into(), Value::Array(items));
        let mut budget = Map::new();
        budget.insert("inlined_chars".into(), Value::from(inlined as u64));
        if cap == 0 {
            budget.insert("limit".into(), Value::String("unlimited".to_string()));
        } else {
            budget.insert("limit".into(), Value::from(cap as u64));
        }
        task.insert("ref_budget".into(), Value::Object(budget));
    }

    let mut receipt = Map::new();
    receipt.insert("说明".into(), Value::String("实现完成后把本模板填好另存为一份 JSON，运行 arch apply-receipt <该文件>；证据不符会被整体拒收".to_string()));
    receipt.insert("node".into(), Value::String(node_id.to_string()));
    receipt.insert("impl".into(), Value::String("built".to_string()));
    receipt.insert("verify".into(), Value::String("unit".to_string()));
    receipt.insert("files".into(), Value::Array(vec![Value::String("<实现文件的相对路径>".to_string())]));
    receipt.insert("tests".into(), Value::Array(vec![Value::String("<测试文件>::<测试函数名>".to_string())]));
    receipt.insert("notes".into(), Value::String(String::new()));
    task.insert("receipt".into(), Value::Object(receipt));

    serde_json::to_string_pretty(&Value::Object(task))
        .map_err(|e| format!("序列化 export-task 失败：{e}"))
}
