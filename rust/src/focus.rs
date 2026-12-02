//! `focus`：北极星锚点 → 1-Hop 切片 → 相关记录 → 下一轮建议。
//!
//! 输出面向 agent 阅读，格式是契约的一部分：Python 版的每一行都被 SKILL.md
//! 与用户的既有习惯依赖，所以这里逐字符复刻（对拍见 `tests/focus.rs`）。

use crate::dashboard;
use crate::model::{self, Project};
use crate::views;
use serde_json::{Map, Value};
use std::collections::{HashMap, VecDeque};

const SPEC_MARKS: [&str; 2] = ["待定", "待定义"];

pub fn focus(project: &Project, node: Option<&str>) -> String {
    let active = active_ids(project);
    let focus_id = node
        .map(str::to_string)
        .or_else(|| dashboard::next_focus(project))
        .or_else(|| active.first().cloned());

    let mut out: Vec<String> = Vec::new();
    out.push("=== 北极星锚点与硬约束 ===".to_string());

    // 北极星议程：只有真的写了 SEED.md 才输出。排版按 Python：
    // 有种子时「标题 → 种子原文（自带上部标题与空行）」；没有种子时补一个空行。
    if let Some(seed) = read_seed(project) {
        out.push(seed);
    } else {
        out.push(String::new());
    }

    out.push("--- 全局事实 (global) ---".to_string());
    let global_lines = global_fact_lines(project);
    if global_lines.is_empty() {
        out.push("（无）".to_string());
    } else {
        out.extend(global_lines);
    }
    out.push("========================".to_string());

    let Some(focus_id) = focus_id else {
        out.push("（还没有任何节点）".to_string());
        return out.join("\n");
    };
    // 非流水线（advanced）时先声明作用域，让 agent 知道自己在哪一层容器里。
    if project.topology() != "pipeline" {
        out.push(format!(
            "=== 当前作用域: root [topology: {} · depth 0/{} · preset: {}] ===",
            project.topology(),
            project.config_i64("max_depth"),
            project
                .config
                .get("preset")
                .and_then(Value::as_str)
                .unwrap_or("standard")
        ));
    }
    let slice = build_slice(project, &focus_id);
    out.push("=== 当前焦点 1-Hop 切片 ===".to_string());
    out.push(serde_json::to_string_pretty(&slice).unwrap_or_else(|_| "{}".into()));

    let keys = related_keys(project, &focus_id);
    out.push(format!("=== 相关记录（作用域：{}）===", keys.join(", ")));
    let related = related_records(project, &keys);
    if related.is_empty() {
        out.push("（没有与当前节点相关的事实、墓志或待办项）".to_string());
    } else {
        out.extend(related);
    }
    out.push(String::new());

    out.push("=== 下一轮建议 ===".to_string());
    out.push("按 references/grilling.md 先对齐边界、再给 A/B；候选按距当前焦点的步数排序：".to_string());
    let mut candidates = candidates(project, &focus_id);
    if candidates.is_empty() {
        out.push("  （暂无待定节点，可 add-node --status fog 记录储备想法）".to_string());
    } else {
        for (i, c) in candidates.iter().take(3).enumerate() {
            let mut bits: Vec<String> = Vec::new();
            if !c.reachable {
                bits.push("与焦点不连通".to_string());
            }
            if c.spec_empty {
                bits.push("spec 为空".to_string());
            } else if !c.marks.is_empty() {
                bits.push(format!("未决词：{}", c.marks.join("、")));
            }
            if c.blocking > 0 {
                bits.push(format!("{} 条卡开发的待办未结", c.blocking));
            }
            if bits.is_empty() {
                out.push(format!("  {}. {}「{}」", i + 1, c.id, c.label));
            } else {
                out.push(format!(
                    "  {}. {}「{}」（{}）",
                    i + 1,
                    c.id,
                    c.label,
                    bits.join("；")
                ));
            }
        }
        let first = &candidates[0];
        out.push(format!(
            "建议先讨论 '{}'：问清后 collapse 固化；需要用户决定但暂时定不下来的，open add --kind decision --blocking 挂起。",
            first.id
        ));
    }
    let text = out.join("\n");
    // 焦点输出是每次会话都要读的东西；超过上限时截断并明说，避免淹上下文。
    let limit = 12_000;
    if text.chars().count() <= limit {
        return text;
    }
    let truncated: String = text.chars().take(limit).collect();
    format!("{truncated}\n\n（输出超过 {limit} 字符，已截断。需要完整内容时用 --node 缩小范围。）")
}

fn read_seed(project: &Project) -> Option<String> {
    // Python 用文本模式读，通用换行会把 CRLF 归一成 LF；这里显式做一遍，
    // 否则 Windows 上种子段多出 \r，输出对拍会差一个字节。
    let raw = std::fs::read_to_string(project.dir.join("SEED.md"))
        .ok()?
        .replace("\r\n", "\n");
    let text = raw.trim();
    if text.is_empty() {
        None
    } else {
        Some(text.to_string())
    }
}

fn active_ids(project: &Project) -> Vec<String> {
    project
        .nodes()
        .iter()
        .filter(|n| n.get("status").and_then(Value::as_str) != Some("fog"))
        .map(|n| model::node_id(n).to_string())
        .collect()
}

fn node_by_id<'a>(project: &'a Project, id: &str) -> Option<&'a Value> {
    project
        .nodes()
        .into_iter()
        .find(|n| model::node_id(n) == id)
}

fn global_fact_lines(project: &Project) -> Vec<String> {
    let mut lines = Vec::new();
    for f in project.records_array("facts") {
        if views::is_global(f) && !is_superseded(project, f) {
            lines.push(views::fact_line(f, false));
        }
    }
    lines
}

fn is_superseded(project: &Project, fact: &Value) -> bool {
    let id = fact.get("id").and_then(Value::as_str).unwrap_or("");
    project.records_array("facts").iter().any(|f| {
        f.get("supersedes")
            .and_then(Value::as_array)
            .map(|a| a.iter().any(|v| v.as_str() == Some(id)))
            .unwrap_or(false)
    })
}

/// 切片里的节点：只保留 agent 需要的字段，键序与 Python 一致。
fn compact_node(n: &Value) -> Value {
    let st = model::node_state(n);
    let mut map = Map::new();
    map.insert("id".into(), n.get("id").cloned().unwrap_or(Value::Null));
    map.insert("label".into(), n.get("label").cloned().unwrap_or(Value::Null));
    map.insert("status".into(), n.get("status").cloned().unwrap_or(Value::Null));
    map.insert(
        "type".into(),
        Value::String(
            n.get("type")
                .and_then(Value::as_str)
                .unwrap_or("port")
                .to_string(),
        ),
    );
    if let Some(role) = n.get("role").and_then(Value::as_str) {
        if !role.is_empty() {
            map.insert("role".into(), Value::String(role.to_string()));
        }
    }
    map.insert("spec".into(), n.get("spec").cloned().unwrap_or(Value::Null));
    if let Some(fp) = n.get("file_path").and_then(Value::as_str) {
        if !fp.is_empty() {
            map.insert("file_path".into(), Value::String(fp.to_string()));
        }
    }
    map.insert("impl".into(), Value::String(st.impl_level));
    Value::Object(map)
}

fn edge_pair(project: &Project, from: &str, to: &str) -> Value {
    // 切片只暴露契约与必要的边类型；members 这类内部簿记不外泄。
    let found = project
        .graph
        .get("edges")
        .and_then(Value::as_array)
        .and_then(|es| {
            es.iter().find(|e| {
                e.get("from").and_then(Value::as_str) == Some(from)
                    && e.get("to").and_then(Value::as_str) == Some(to)
            })
        });
    let contract = found
        .and_then(|e| e.get("contract"))
        .cloned()
        .unwrap_or(Value::String("TBD".into()));
    let mut map = Map::new();
    map.insert("from".into(), Value::String(from.to_string()));
    map.insert("to".into(), Value::String(to.to_string()));
    map.insert("contract".into(), contract);
    if let Some(kind) = found.and_then(|e| e.get("kind")).and_then(Value::as_str) {
        if kind != "primary" {
            map.insert("kind".into(), Value::String(kind.to_string()));
        }
    }
    Value::Object(map)
}

fn build_slice(project: &Project, focus_id: &str) -> Value {
    let mut upstream: Vec<Value> = Vec::new();
    let mut downstream: Vec<Value> = Vec::new();
    let mut neighbor_ids: Vec<String> = Vec::new();
    let mut fog: Vec<Value> = Vec::new();

    if let Some(edges) = project.graph.get("edges").and_then(Value::as_array) {
        for e in edges {
            let from = e.get("from").and_then(Value::as_str).unwrap_or("");
            let to = e.get("to").and_then(Value::as_str).unwrap_or("");
            let kind = e.get("kind").and_then(Value::as_str).unwrap_or("primary");
            if from.is_empty() || to.is_empty() {
                continue;
            }
            // 双向边在两个视角里都算「上/下游」，两边都列，方向信息才不会丢。
            let both = kind == "bidirectional" && (from == focus_id || to == focus_id);
            if to == focus_id || both {
                upstream.push(edge_pair(project, from, to));
                if !neighbor_ids.iter().any(|x| x == from) {
                    neighbor_ids.push(from.to_string());
                }
            }
            if from == focus_id || both {
                downstream.push(edge_pair(project, from, to));
                if !neighbor_ids.iter().any(|x| x == to) {
                    neighbor_ids.push(to.to_string());
                }
            }
        }
    }
    neighbor_ids.retain(|x| x != focus_id);
    neighbor_ids.sort();
    neighbor_ids.dedup();

    let mut neighbors: Vec<Value> = Vec::new();
    for id in &neighbor_ids {
        if let Some(n) = node_by_id(project, id) {
            if n.get("status").and_then(Value::as_str) == Some("fog") {
                fog.push(compact_node(n));
            } else {
                neighbors.push(compact_node(n));
            }
        }
    }

    let mut out = Map::new();
    out.insert(
        "current_step".into(),
        project.graph.get("step").cloned().unwrap_or(Value::from(1)),
    );
    out.insert(
        "focus_node".into(),
        node_by_id(project, focus_id)
            .map(compact_node)
            .unwrap_or(Value::Null),
    );
    out.insert("upstream_edges".into(), Value::Array(upstream));
    out.insert("downstream_edges".into(), Value::Array(downstream));
    out.insert("neighbors".into(), Value::Array(neighbors));
    out.insert("fog_backlog".into(), Value::Array(fog));
    Value::Object(out)
}
fn related_keys(project: &Project, focus_id: &str) -> Vec<String> {
    let mut keys: Vec<String> = vec![focus_id.to_string()];
    if let Some(edges) = project.graph.get("edges").and_then(Value::as_array) {
        for e in edges {
            let from = e.get("from").and_then(Value::as_str).unwrap_or("");
            let to = e.get("to").and_then(Value::as_str).unwrap_or("");
            if from == focus_id && !to.is_empty() {
                keys.push(to.to_string());
            }
            if to == focus_id && !from.is_empty() {
                keys.push(from.to_string());
            }
        }
    }
    keys.sort();
    keys.dedup();
    keys
}

fn scopes_of(record: &Value) -> Vec<String> {
    record
        .get("scope")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect())
        .unwrap_or_default()
}

fn related_records(project: &Project, keys: &[String]) -> Vec<String> {
    let scope_hit = |r: &Value| scopes_of(r).iter().any(|s| keys.iter().any(|k| k == s));
    let mut out: Vec<String> = Vec::new();

    let facts: Vec<&Value> = project
        .records_array("facts")
        .into_iter()
        .filter(|f| !views::is_global(f) && scope_hit(f) && !is_superseded(project, f))
        .collect();
    if !facts.is_empty() {
        out.push("事实：".to_string());
        out.extend(facts.iter().map(|f| views::fact_line(f, true)));
    }

    let graves: Vec<&Value> = project
        .records_array("graveyard")
        .into_iter()
        .filter(|g| {
            g.get("node")
                .and_then(Value::as_str)
                .map(|n| keys.iter().any(|k| k == n))
                .unwrap_or(false)
        })
        .collect();
    if !graves.is_empty() {
        out.push("墓志（已废弃方案）：".to_string());
        out.extend(graves.iter().map(|g| views::grave_line(g)));
    }

    let opens: Vec<&Value> = project
        .records_array("open_items")
        .into_iter()
        .filter(|o| o.get("status").and_then(Value::as_str) != Some("resolved") && scope_hit(o))
        .collect();
    if !opens.is_empty() {
        out.push("待办项：".to_string());
        out.extend(opens.iter().map(|o| views::open_line(o)));
    }
    out
}

struct Candidate {
    id: String,
    label: String,
    reachable: bool,
    spec_empty: bool,
    marks: Vec<String>,
    blocking: usize,
}

/// 候选：全部待定节点，按与当前焦点的无向距离排序，距离相同按图中出现顺序；
/// 推荐的下一个节点（`_next_focus_hole`）稳定地提到第一位。
fn candidates(project: &Project, focus_id: &str) -> Vec<Candidate> {
    let nodes = project.nodes();
    let adj = adjacency(project);
    let mut dist: HashMap<String, usize> = HashMap::new();
    let mut queue: VecDeque<String> = VecDeque::new();
    dist.insert(focus_id.to_string(), 0);
    queue.push_back(focus_id.to_string());
    while let Some(cur) = queue.pop_front() {
        let d = dist[&cur];
        for next in adj.get(&cur).cloned().unwrap_or_default() {
            if !dist.contains_key(&next) {
                dist.insert(next.clone(), d + 1);
                queue.push_back(next);
            }
        }
    }
    let open_items = project.records_array("open_items");
    let blocking_of = |id: &str| -> usize {
        open_items
            .iter()
            .filter(|o| {
                o.get("blocking").and_then(Value::as_bool).unwrap_or(false)
                    && o.get("status").and_then(Value::as_str) != Some("resolved")
                    && scope_contains(o, id)
            })
            .count()
    };
    let mut list: Vec<(usize, String, Candidate)> = nodes
        .iter()
        .enumerate()
        .filter(|(_, n)| n.get("status").and_then(Value::as_str) == Some("hole"))
        .map(|(i, n)| {
            let id = model::node_id(n).to_string();
            let d = dist.get(&id).copied();
            let label = n
                .get("label")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let spec = n.get("spec").and_then(Value::as_str).unwrap_or("");
            let candidate = Candidate {
                reachable: d.is_some(),
                spec_empty: spec.trim().is_empty(),
                marks: spec_marks(&label, spec),
                blocking: blocking_of(&id),
                id: id.clone(),
                label,
            };
            let _ = i;
            (d.unwrap_or(usize::MAX / 2), id.clone(), candidate)
        })
        .collect();
    list.sort_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)));
    let mut out: Vec<Candidate> = list.into_iter().map(|(_, _, c)| c).collect();
    if let Some(recommended) = dashboard::next_focus_hole(project) {
        if let Some(pos) = out.iter().position(|c| c.id == recommended) {
            let item = out.remove(pos);
            out.insert(0, item);
        }
    }
    out
}

/// 待办项的作用域是否覆盖该节点（`_scopes_of` 的扁平版）。
fn scope_contains(item: &Value, id: &str) -> bool {
    match item.get("scope") {
        Some(Value::Array(items)) => items.iter().any(|s| s.as_str() == Some(id)),
        Some(Value::String(s)) => s == id,
        _ => false,
    }
}

fn adjacency(project: &Project) -> HashMap<String, Vec<String>> {
    let mut adj: HashMap<String, Vec<String>> = HashMap::new();
    if let Some(edges) = project.graph.get("edges").and_then(Value::as_array) {
        for e in edges {
            let from = e.get("from").and_then(Value::as_str).unwrap_or("");
            let to = e.get("to").and_then(Value::as_str).unwrap_or("");
            if from.is_empty() || to.is_empty() || from == to {
                continue;
            }
            adj.entry(from.to_string()).or_default().push(to.to_string());
            adj.entry(to.to_string()).or_default().push(from.to_string());
        }
    }
    adj
}

/// spec/标题里的未决词；固定顺序，避免输出随字典顺序漂移。
fn spec_marks(label: &str, spec: &str) -> Vec<String> {
    let haystack = format!("{label}{spec}");
    SPEC_MARKS
        .iter()
        .filter(|m| haystack.contains(**m))
        .map(|m| m.to_string())
        .collect()
}

