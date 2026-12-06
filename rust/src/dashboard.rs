//! 看板 payload 与 HTML 导出，对应 Python 的 `dashboard.py`。
//!
//! 目标是「同一个状态渲染出同一份 HTML」：payload 的键序、记录行文案、
//! 拓扑序都必须与 Python 一致，否则导出的静态页与活看板会显示不同内容。

use crate::model::{self, Project};
use crate::views;
use serde_json::{Map, Value};
use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::path::Path;

const TEMPLATE: &str = include_str!("../assets/dashboard_template.html");

/// 种子文本：去掉空行与 Markdown 注释行，保留其余全部内容。
pub fn seed_text(project: &Project) -> String {
    let path = project.dir.join("SEED.md");
    let raw = fs::read_to_string(&path).unwrap_or_default();
    let joined: Vec<&str> = raw
        .split('\n')
        .map(|l| l.trim_end_matches('\r'))
        .filter(|l| !l.trim().is_empty() && !l.trim_start().starts_with('#'))
        .collect();
    let text = joined.join("\n");
    let trimmed = text.trim();
    if trimmed.is_empty() {
        "架构图".to_string()
    } else {
        trimmed.to_string()
    }
}

/// 配置：preset 默认值打底，再用 config.json 覆盖（键序沿用 Python 的写法）。
pub fn effective_config(project: &Project) -> Map<String, Value> {
    let preset = project
        .config
        .get("preset")
        .and_then(Value::as_str)
        .unwrap_or("standard");
    let mut cfg = preset_values(preset);
    if let Value::Object(raw) = &project.config {
        for (k, v) in raw {
            cfg.insert(k.clone(), v.clone());
        }
    }
    // Python 的 `_load_config` 末尾会补 mode（未显式设置时按 preset/拓扑推导）。
    if !cfg.contains_key("mode") {
        cfg.insert("mode".into(), Value::String(project.mode()));
    }
    cfg
}

pub fn preset_values(preset: &str) -> Map<String, Value> {
    let table: &[(&str, Value)] = match preset {
        "lean" => &[
            ("preset", Value::String("lean".into())),
            ("default_topology", Value::String("pipeline".into())),
            ("max_depth", Value::from(1)),
            ("max_chain_len", Value::from(5)),
            ("max_hub_degree", Value::from(4)),
            ("max_cycle_len", Value::from(4)),
            ("max_active_holes", Value::from(5)),
            ("max_unfolded_solid", Value::from(2)),
            ("auto_bridge_limit", Value::from(4)),
            ("allow_feedback", Value::Bool(false)),
            ("global_fact_char_limit", Value::from(2000)),
        ],
        "agent" => &[
            ("preset", Value::String("agent".into())),
            ("default_topology", Value::String("pipeline".into())),
            ("max_depth", Value::from(2)),
            ("max_chain_len", Value::from(6)),
            ("max_hub_degree", Value::from(6)),
            ("max_cycle_len", Value::from(6)),
            ("max_active_holes", Value::from(4)),
            ("max_unfolded_solid", Value::from(7)),
            ("auto_bridge_limit", Value::from(4)),
            ("allow_feedback", Value::Bool(true)),
            ("global_fact_char_limit", Value::from(3000)),
        ],
        "platform" => &[
            ("preset", Value::String("platform".into())),
            ("default_topology", Value::String("star".into())),
            ("max_depth", Value::from(3)),
            ("max_chain_len", Value::from(8)),
            ("max_hub_degree", Value::from(8)),
            ("max_cycle_len", Value::from(6)),
            ("max_active_holes", Value::from(5)),
            ("max_unfolded_solid", Value::from(9)),
            ("auto_bridge_limit", Value::from(4)),
            ("allow_feedback", Value::Bool(true)),
            ("global_fact_char_limit", Value::from(4000)),
        ],
        _ => &[
            ("preset", Value::String("standard".into())),
            ("default_topology", Value::String("pipeline".into())),
            ("max_depth", Value::from(2)),
            ("max_chain_len", Value::from(6)),
            ("max_hub_degree", Value::from(6)),
            ("max_cycle_len", Value::from(5)),
            ("max_active_holes", Value::from(4)),
            ("max_unfolded_solid", Value::from(7)),
            ("auto_bridge_limit", Value::from(4)),
            ("allow_feedback", Value::Bool(true)),
            ("global_fact_char_limit", Value::from(3000)),
        ],
    };
    let mut map = Map::new();
    for (k, v) in table {
        map.insert((*k).to_string(), v.clone());
    }
    map
}

/// 活跃节点 id 列表（fog 节点不参与拓扑计算）。
fn active_nodes(project: &Project) -> Vec<String> {
    project
        .nodes()
        .iter()
        .filter(|n| n.get("status").and_then(Value::as_str) != Some("fog"))
        .map(|n| model::node_id(n).to_string())
        .collect()
}

fn edges_of(project: &Project) -> Vec<(String, String, String)> {
    project
        .graph
        .get("edges")
        .and_then(Value::as_array)
        .map(|es| {
            es.iter()
                .map(|e| {
                    (
                        e.get("from").and_then(Value::as_str).unwrap_or("").to_string(),
                        e.get("to").and_then(Value::as_str).unwrap_or("").to_string(),
                        e.get("kind")
                            .and_then(Value::as_str)
                            .unwrap_or("primary")
                            .to_string(),
                    )
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Kahn 拓扑序，跳过回流边；同层按节点在图中出现的顺序稳定排序。
pub fn topological_order(project: &Project) -> Vec<String> {
    let active = active_nodes(project);
    let order: Vec<&String> = project
        .nodes()
        .iter()
        .map(|n| model::node_id(n))
        .collect::<Vec<&str>>()
        .into_iter()
        .filter_map(|id| active.iter().find(|a| a.as_str() == id))
        .collect();
    let edges: Vec<(String, String)> = edges_of(project)
        .into_iter()
        .filter(|(_, _, kind)| kind != "feedback")
        .map(|(u, v, _)| (u, v))
        .filter(|(u, v)| u != v && active.contains(u) && active.contains(v))
        .collect();
    let mut indeg: std::collections::HashMap<&str, usize> = active.iter().map(|id| (id.as_str(), 0)).collect();
    for (_, v) in &edges {
        *indeg.get_mut(v.as_str()).unwrap() += 1;
    }
    let mut ready: Vec<&str> = order
        .iter()
        .map(|s| s.as_str())
        .filter(|id| indeg[*id] == 0)
        .collect();
    let mut out: Vec<String> = Vec::new();
    while let Some(id) = ready.first().copied() {
        ready.remove(0);
        out.push(id.to_string());
        for (u, v) in &edges {
            if u == id {
                let d = indeg.get_mut(v.as_str()).unwrap();
                *d -= 1;
                if *d == 0 {
                    ready.push(v.as_str());
                }
            }
        }
        // 保持稳定：按原图顺序排序待处理集合。
        ready.sort_by_key(|x| order.iter().position(|o| o.as_str() == *x).unwrap_or(usize::MAX));
    }
    out
}

/// 行走骨架：P1 只实现流水线（有连续已确定节点时返回其路径）。
pub fn walking_skeleton(project: &Project) -> Option<Vec<String>> {
    if project.topology() != "pipeline" {
        return None;
    }
    solid_path(project)
}

fn solid_path(project: &Project) -> Option<Vec<String>> {
    let nodes = project.nodes();
    let ids: Vec<String> = nodes.iter().map(|n| model::node_id(n).to_string()).collect();
    let solid: Vec<&str> = nodes
        .iter()
        .filter(|n| model::is_solid(n))
        .map(|n| model::node_id(n))
        .collect();
    if solid.is_empty() {
        return None;
    }
    let edges = edges_of(project);
    // 入口：没有入边。沿 primary/solid 边走最长路径。
    let entry = solid.iter().find(|id| {
        !edges
            .iter()
            .any(|(_, v, kind)| kind != "feedback" && v == *id && solid.contains(&v.as_str()))
    });
    let start = (*entry.unwrap_or(&solid[0])).to_string();
    let mut path = vec![start.clone()];
    let mut cur = start;
    loop {
        let next = edges.iter().find(|(u, v, kind)| {
            kind != "feedback" && *u == cur && solid.contains(&v.as_str()) && !path.contains(v)
        });
        match next {
            Some((_, v, _)) => {
                path.push(v.clone());
                cur = v.clone();
            }
            None => break,
        }
    }
    let _ = ids;
    // 「行走骨架」至少是一段可走的路径；只有一个已确定节点时 Python 返回 None。
    if path.len() < 2 {
        return None;
    }
    Some(path)
}

/// 下一个焦点：按拓扑序找第一个待定节点。
/// 对齐 Python 的 `_active_topology`：只统计非 fog 节点，双向边算两个方向。
/// `active_topology` 的返回值：邻接表、入度、出度。
type Topology = (
    HashMap<String, Vec<String>>,
    HashMap<String, usize>,
    HashMap<String, usize>,
);

fn active_topology(project: &Project, include_feedback: bool) -> Topology {
    let nodes = project.nodes();
    let active: Vec<&str> = nodes
        .iter()
        .filter(|n| n.get("status").and_then(Value::as_str) != Some("fog"))
        .map(|n| model::node_id(n))
        .collect();
    let mut adj: HashMap<String, Vec<String>> = HashMap::new();
    let mut in_deg: HashMap<String, usize> = HashMap::new();
    let mut out_deg: HashMap<String, usize> = HashMap::new();
    for id in &active {
        adj.insert(id.to_string(), Vec::new());
        in_deg.insert(id.to_string(), 0);
        out_deg.insert(id.to_string(), 0);
    }
    let edges = project
        .graph
        .get("edges")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    for e in edges {
        let kind = e.get("kind").and_then(Value::as_str).unwrap_or("primary");
        if !include_feedback && kind == "feedback" {
            continue;
        }
        let u = e.get("from").and_then(Value::as_str).unwrap_or("");
        let v = e.get("to").and_then(Value::as_str).unwrap_or("");
        if !in_deg.contains_key(u) || !in_deg.contains_key(v) {
            continue;
        }
        adj.entry(u.to_string()).or_default().push(v.to_string());
        *in_deg.get_mut(v).unwrap() += 1;
        *out_deg.get_mut(u).unwrap() += 1;
        if kind == "bidirectional" && u != v {
            adj.entry(v.to_string()).or_default().push(u.to_string());
            *in_deg.get_mut(u).unwrap() += 1;
            *out_deg.get_mut(v).unwrap() += 1;
        }
    }
    (adj, in_deg, out_deg)
}

/// 对齐 `_next_focus_hole`：按拓扑决定心理序列化的下一个待定节点。
pub fn next_focus_hole(project: &Project) -> Option<String> {
    let nodes = project.nodes();
    let holes: Vec<&&Value> = nodes
        .iter()
        .filter(|n| n.get("status").and_then(Value::as_str) == Some("hole"))
        .collect();
    if holes.is_empty() {
        return None;
    }
    let hole_ids: Vec<String> = holes.iter().map(|n| model::node_id(n).to_string()).collect();
    let order_idx: HashMap<String, usize> = nodes
        .iter()
        .enumerate()
        .map(|(i, n)| (model::node_id(n).to_string(), i))
        .collect();
    let topo = project.topology();

    if topo == "star" {
        if let Some(hub) = holes
            .iter()
            .find(|n| n.get("role").and_then(Value::as_str) == Some("hub"))
        {
            return Some(model::node_id(hub).to_string());
        }
        let (_adj, in_deg, out_deg) = active_topology(project, true);
        return hole_ids.into_iter().max_by_key(|id| {
            (
                in_deg.get(id).copied().unwrap_or(0) + out_deg.get(id).copied().unwrap_or(0),
                std::cmp::Reverse(order_idx.get(id).copied().unwrap_or(usize::MAX)),
            )
        });
    }

    if topo == "ring" {
        let active: Vec<&&Value> = nodes
            .iter()
            .filter(|n| n.get("status").and_then(Value::as_str) != Some("fog"))
            .collect();
        if active.is_empty() {
            return hole_ids.first().cloned();
        }
        let start = active
            .iter()
            .find(|n| n.get("role").and_then(Value::as_str) == Some("entry"))
            .map(|n| model::node_id(n).to_string())
            .unwrap_or_else(|| model::node_id(active[0]).to_string());
        let (adj_pri, _, _) = active_topology(project, false);
        let (adj_all, _, _) = active_topology(project, true);
        let mut visited: HashSet<String> = HashSet::new();
        let mut queue: VecDeque<String> = VecDeque::new();
        visited.insert(start.clone());
        queue.push_back(start);
        while let Some(cur) = queue.pop_front() {
            if hole_ids.contains(&cur) {
                return Some(cur);
            }
            let mut nexts = adj_pri.get(&cur).cloned().unwrap_or_default();
            nexts.extend(adj_all.get(&cur).cloned().unwrap_or_default());
            for nxt in nexts {
                if visited.insert(nxt.clone()) {
                    queue.push_back(nxt);
                }
            }
        }
        return hole_ids.first().cloned();
    }

    topological_order(project)
        .into_iter()
        .find(|id| hole_ids.contains(id))
        .or_else(|| hole_ids.first().cloned())
}

pub fn next_focus(project: &Project) -> Option<String> {
    next_focus_hole(project)
}

fn local_now_minutes() -> String {
    // P1 用 UTC 近似；generated_at 在 UI 上只是「导出时间」，对拍时会被归一化。
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let (y, m, d) = civil_from_days(days);
    format!(
        "{y:04}-{m:02}-{d:02} {:02}:{:02}",
        rem / 3600,
        (rem % 3600) / 60
    )
}

/// Howard Hinnant 的 civil_from_days 算法（无第三方依赖）。
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    ((if m <= 2 { y + 1 } else { y }), m, d)
}

fn records_payload(project: &Project, cfg: &Map<String, Value>) -> (Value, Vec<Value>, Vec<Value>) {
    let mut out = Map::new();
    out.insert("enabled".into(), Value::Bool(true));
    let facts = project.records_array("facts");
    let superseded: Vec<String> = facts
        .iter()
        .filter_map(|f| f.get("supersedes").and_then(Value::as_str).map(str::to_string))
        .collect();
    let active: Vec<&Value> = facts
        .iter()
        .filter(|f| {
            !superseded.contains(&f.get("id").and_then(Value::as_str).unwrap_or("").to_string())
        })
        .copied()
        .collect();
    let mut fact_lines: Vec<Value> = Vec::new();
    let mut ground_truth: Vec<Value> = Vec::new();
    for f in &active {
        if views::is_global(f) {
            ground_truth.push(Value::String(views::fact_line(f, false)));
        }
        let mut item = Map::new();
        item.insert("id".into(), f.get("id").cloned().unwrap_or(Value::Null));
        item.insert("scope".into(), f.get("scope").cloned().unwrap_or(Value::Null));
        item.insert("line".into(), Value::String(views::fact_line(f, false)));
        fact_lines.push(Value::Object(item));
    }
    let mut graves: Vec<Value> = Vec::new();
    let mut grave_entries: Vec<Value> = Vec::new();
    for g in project.records_array("graveyard") {
        let line = views::grave_line(g);
        grave_entries.push(Value::String(line.clone()));
        let mut item = Map::new();
        item.insert("id".into(), g.get("id").cloned().unwrap_or(Value::Null));
        item.insert("node".into(), g.get("node").cloned().unwrap_or(Value::Null));
        item.insert("line".into(), Value::String(line));
        graves.push(Value::Object(item));
    }
    out.insert("facts".into(), Value::Array(fact_lines));
    out.insert("graveyard".into(), Value::Array(graves));
    let opens: Vec<Value> = project
        .records_array("open_items")
        .into_iter()
        .filter(|o| o.get("status").and_then(Value::as_str) != Some("resolved")).cloned()
        .collect();
    out.insert("open_items".into(), Value::Array(opens));
    out.insert("legacy_open".into(), Value::from(0));
    let _ = cfg;
    (Value::Object(out), ground_truth, grave_entries)
}

/// 完整 payload；键序与 Python 的 `build_payload` 一致。
pub fn payload(project: &Project) -> Value {
    payload_at(project, &local_now_minutes())
}

/// 可注入时间戳的 payload：测试用它抹掉「导出时间」这个不稳定量。
pub fn payload_at(project: &Project, generated_at: &str) -> Value {
    let cfg = effective_config(project);
    let mut out = Map::new();
    out.insert("seed".into(), Value::String(seed_text(project)));
    out.insert(
        "step".into(),
        project.graph.get("step").cloned().unwrap_or(Value::from(1)),
    );
    out.insert("generated_at".into(), Value::String(generated_at.to_string()));
    out.insert("topology".into(), Value::String(project.topology()));
    out.insert("config".into(), Value::Object(cfg.clone()));
    out.insert("graph".into(), project.graph.clone());
    out.insert(
        "topo_order".into(),
        Value::Array(
            topological_order(project)
                .into_iter()
                .map(Value::String)
                .collect(),
        ),
    );
    out.insert(
        "skeleton".into(),
        match walking_skeleton(project) {
            Some(path) => Value::Array(path.into_iter().map(Value::String).collect()),
            None => Value::Null,
        },
    );
    out.insert(
        "next_focus".into(),
        match next_focus(project) {
            Some(id) => Value::String(id),
            None => Value::Null,
        },
    );
    out.insert(
        "warnings".into(),
        Value::Array(
            views::warnings(project)
                .into_iter()
                .map(Value::String)
                .collect(),
        ),
    );
    out.insert("subsystems".into(), Value::Object(Map::new()));

    let mut limits = Map::new();
    limits.insert(
        "holes".into(),
        cfg.get("max_active_holes").cloned().unwrap_or(Value::Null),
    );
    limits.insert(
        "solids".into(),
        cfg.get("max_unfolded_solid")
            .cloned()
            .unwrap_or(Value::Null),
    );
    for key in [
        "max_depth",
        "max_chain_len",
        "max_hub_degree",
        "max_cycle_len",
    ] {
        limits.insert(key.into(), cfg.get(key).cloned().unwrap_or(Value::Null));
    }
    out.insert("limits".into(), Value::Object(limits));

    let mut node_state = Map::new();
    for n in project.nodes() {
        let st = model::node_state(n);
        let mut entry = Map::new();
        entry.insert("impl".into(), Value::String(st.impl_level));
        let mut verify = Map::new();
        verify.insert("level".into(), Value::String(st.verify_level));
        verify.insert(
            "date".into(),
            Value::String(
                n.get("verify_date")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
            ),
        );
        entry.insert("verify".into(), Value::Object(verify));
        entry.insert(
            "refs".into(),
            Value::Array(st.refs.into_iter().map(Value::String).collect()),
        );
        entry.insert(
            "files".into(),
            Value::Array(st.files.into_iter().map(Value::String).collect()),
        );
        node_state.insert(model::node_id(n).to_string(), Value::Object(entry));
    }
    out.insert("node_state".into(), Value::Object(node_state));
    let (records, ground_truth, graveyard) = records_payload(project, &cfg);
    out.insert("records".into(), records);
    out.insert("ground_truth".into(), Value::Array(ground_truth));
    out.insert("graveyard".into(), Value::Array(graveyard));
    Value::Object(out)
}

/// Python `json.dumps(..., ensure_ascii=False)` 的默认格式：
/// 分隔符是 `", "` 与 `": "`，非 ASCII 原样输出。serde 的紧凑格式与它不同，
/// 而嵌入 HTML 的 payload 要与 Python 版逐字节一致，所以自己序列化。
fn py_dumps(value: &Value, out: &mut String) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(true) => out.push_str("true"),
        Value::Bool(false) => out.push_str("false"),
        Value::Number(n) => out.push_str(&n.to_string()),
        Value::String(s) => out.push_str(&py_str(s)),
        Value::Array(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                py_dumps(item, out);
            }
            out.push(']');
        }
        Value::Object(map) => {
            out.push('{');
            for (i, (k, v)) in map.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                out.push_str(&py_str(k));
                out.push_str(": ");
                py_dumps(v, out);
            }
            out.push('}');
        }
    }
}

/// Python 的字符串转义规则（ensure_ascii=False）。
fn py_str(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0c}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

pub fn python_json(value: &Value) -> String {
    let mut text = String::new();
    py_dumps(value, &mut text);
    text
}

fn json_for_script(value: &Value) -> String {
    let mut text = String::new();
    py_dumps(value, &mut text);
    text.replace('<', "\\u003c")
        .replace('>', "\\u003e")
        .replace('&', "\\u0026")
        .replace('\u{2028}', "\\u2028")
        .replace('\u{2029}', "\\u2029")
}

fn html_escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// 渲染整页；`live` 为真时注入轮询脚本，静态导出只读。
pub fn render_html(project: &Project, live: bool, rev: i64) -> String {
    render_html_at(project, live, rev, &local_now_minutes())
}

/// 可注入时间戳的渲染：golden 对拍用它复现同一份页面。
pub fn render_html_at(project: &Project, live: bool, rev: i64, generated_at: &str) -> String {
    let data = payload_at(project, generated_at);
    let title: String = seed_text(project).chars().take(40).collect();
    let inject = if live {
        format!("window.__ARCH_LIVE__ = true; window.__ARCH_REV__ = {rev};")
    } else {
        // 静态导出不注入任何脚本：Python 版同样把占位符替换成空串。
        String::new()
    };
    TEMPLATE
        .replace("__ARCH_TITLE__", &html_escape(&title))
        .replace("__ARCH_DATA__", &json_for_script(&data))
        .replace("__ARCH_LIVE_INJECT__", &inject)
}

/// 导出字节一律用 LF，不随平台变化。
///
/// 早先这里复刻了 Python 的文本模式写入（Windows 上转 CRLF），但 Python 引擎
/// 已于 0.6.0 移除，那份兼容性没有意义，代价却是同一份状态在两个平台产出
/// 不同字节：Windows 写 CRLF、Linux/macOS 写 LF，逐字节对拍的 golden 只在
/// 其中一个平台成立。跨平台一致比复刻历史更重要。
pub fn to_file_bytes(html: &str) -> Vec<u8> {
    html.as_bytes().to_vec()
}

/// 导出到文件；返回写入路径。
pub fn export(project: &Project, out: &Path) -> Result<(), String> {
    let rev = project.graph.get("rev").and_then(Value::as_i64).unwrap_or(0);
    let html = render_html(project, false, rev);
    let bytes = to_file_bytes(&html);
    if let Some(dir) = out.parent() {
        let _ = fs::create_dir_all(dir);
    }
    fs::write(out, bytes).map_err(|e| format!("写入 {} 失败：{e}", out.display()))
}
