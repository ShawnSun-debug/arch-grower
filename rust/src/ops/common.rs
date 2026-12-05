//! ops 子模块共用的内部辅助：图/配置读写、节点值构造、预设解析等。
//!
//! 这些原本散在 1907 行的 ops.rs 里；拆出来后由各子模块 `use super::common::*`。

use crate::model::Project;
use crate::records;
use crate::{invariants, shadow, state, views};
use serde_json::{Map, Value};
use std::path::Path;

pub(super) fn bump_and_commit(state_dir: &Path, mut graph: Value, cfg: &Value, message: &str) -> Result<String, String> {
    let step = graph.get("step").and_then(Value::as_i64).unwrap_or(0) + 1;
    graph
        .as_object_mut()
        .unwrap()
        .insert("step".into(), Value::from(step));
    invariants::enforce(&graph, cfg, "")?;
    let rev = graph.get("rev").and_then(Value::as_i64).unwrap_or(0) + 1;
    graph
        .as_object_mut()
        .unwrap()
        .insert("rev".into(), Value::from(rev));
    let tag = format!("arch-step-{step:02}");
    state::write_json_atomic(&state_dir.join("graph.json"), &graph)?;
    shadow::commit(state_dir, &tag, message)?;
    Ok(tag)
}


pub(super) fn merge_contracts(contracts: &[&str]) -> String {
    let mut unique: Vec<&str> = Vec::new();
    for c in contracts {
        if !c.is_empty() && !unique.contains(c) {
            unique.push(c);
        }
    }
    if unique.is_empty() {
        "TBD".to_string()
    } else {
        unique.join(" | ")
    }
}

/// 对齐 `_edge_members`：该边代表的原始边（折叠时保留来源）。

pub(super) fn edge_members(edge: &Value) -> Vec<Value> {
    let members = edge.get("members").and_then(Value::as_array);
    match members {
        Some(items) if !items.is_empty() => {
            let edited = edge
                .get("auto_contract")
                .and_then(Value::as_str)
                .map(|a| edge.get("contract").and_then(Value::as_str).unwrap_or("") != a)
                .unwrap_or(false);
            items
                .iter()
                .map(|m| {
                    let mut m = m.clone();
                    if edited {
                        m["contract"] = edge
                            .get("contract")
                            .cloned()
                            .unwrap_or(Value::String(String::new()));
                    }
                    m
                })
                .collect()
        }
        _ => {
            let mut item = Map::new();
            item.insert("from".into(), edge.get("from").cloned().unwrap_or(Value::Null));
            item.insert("to".into(), edge.get("to").cloned().unwrap_or(Value::Null));
            item.insert(
                "contract".into(),
                edge.get("contract").cloned().unwrap_or(Value::String(String::new())),
            );
            let k = edge_kind(edge);
            if k != "primary" {
                item.insert("kind".into(), Value::String(k.to_string()));
            }
            vec![Value::Object(item)]
        }
    }
}

/// 对齐 `_edge_from_members`。

pub(super) fn edge_from_members(u: &str, v: &str, members: &[Value]) -> Value {
    if members.len() == 1
        && members[0].get("from").and_then(Value::as_str) == Some(u)
        && members[0].get("to").and_then(Value::as_str) == Some(v)
    {
        let m = &members[0];
        let mut out = Map::new();
        out.insert("from".into(), Value::String(u.to_string()));
        out.insert("to".into(), Value::String(v.to_string()));
        out.insert(
            "contract".into(),
            m.get("contract").cloned().unwrap_or(Value::String(String::new())),
        );
        let k = edge_kind(m);
        if k != "primary" {
            out.insert("kind".into(), Value::String(k.to_string()));
        }
        return Value::Object(out);
    }
    let contracts: Vec<&str> = members
        .iter()
        .map(|m| m.get("contract").and_then(Value::as_str).unwrap_or(""))
        .collect();
    let contract = merge_contracts(&contracts);
    let kinds: Vec<&str> = members.iter().map(edge_kind).collect();
    let mut out = Map::new();
    out.insert("from".into(), Value::String(u.to_string()));
    out.insert("to".into(), Value::String(v.to_string()));
    out.insert("contract".into(), Value::String(contract.clone()));
    out.insert("auto_contract".into(), Value::String(contract));
    out.insert("members".into(), Value::Array(members.to_vec()));
    if kinds.contains(&"bidirectional") {
        out.insert("kind".into(), Value::String("bidirectional".into()));
    } else {
        let first = kinds[0];
        if kinds.iter().all(|k| *k == first) && first != "primary" {
            out.insert("kind".into(), Value::String(first.to_string()));
        }
    }
    Value::Object(out)
}

/// 对齐 `_merge_bidirectional_pairs`：一对节点一旦有双向边，其余同对连线并入它。

pub(super) fn merge_bidirectional_pairs(edges: Vec<Value>) -> Vec<Value> {
    let n = edges.len();
    let mut order: Vec<(String, Vec<usize>)> = Vec::new();
    for (i, edge) in edges.iter().enumerate() {
        let u = edge.get("from").and_then(Value::as_str).unwrap_or("");
        let v = edge.get("to").and_then(Value::as_str).unwrap_or("");
        let key = if u <= v { format!("{u}\u{0}{v}") } else { format!("{v}\u{0}{u}") };
        match order.iter_mut().find(|(k, _)| *k == key) {
            Some((_, idxs)) => idxs.push(i),
            None => order.push((key, vec![i])),
        }
    }

    let mut replace: Vec<(usize, Value)> = Vec::new();
    let mut drop: Vec<bool> = vec![false; n];
    for (_, idxs) in order {
        if idxs.len() < 2 {
            continue;
        }
        let anchor = match idxs
            .iter()
            .copied()
            .find(|i| edge_kind(&edges[*i]) == "bidirectional")
        {
            Some(i) => i,
            None => continue,
        };
        let mut members: Vec<Value> = Vec::new();
        let mut seen: Vec<(String, String, String)> = Vec::new();
        for i in idxs.iter().copied() {
            for m in edge_members(&edges[i]) {
                let key = (
                    m.get("from").and_then(Value::as_str).unwrap_or("").to_string(),
                    m.get("to").and_then(Value::as_str).unwrap_or("").to_string(),
                    edge_kind(&m).to_string(),
                );
                if !seen.contains(&key) {
                    seen.push(key);
                    members.push(m);
                }
            }
        }
        let u = edges[anchor].get("from").and_then(Value::as_str).unwrap_or("");
        let v = edges[anchor].get("to").and_then(Value::as_str).unwrap_or("");
        replace.push((anchor, edge_from_members(u, v, &members)));
        for i in idxs.iter().copied() {
            if i != anchor {
                drop[i] = true;
            }
        }
    }
    if replace.is_empty() {
        return edges;
    }
    edges
        .into_iter()
        .enumerate()
        .filter_map(|(i, e)| {
            if drop[i] {
                None
            } else if let Some((_, v)) = replace.iter().find(|(idx, _)| *idx == i) {
                Some(v.clone())
            } else {
                Some(e)
            }
        })
        .collect()
}


pub(super) fn plain_edge(u: &str, v: &str, contract: &str, kind: &str) -> Value {
    let mut e = Map::new();
    e.insert("from".into(), Value::String(u.to_string()));
    e.insert("to".into(), Value::String(v.to_string()));
    e.insert("contract".into(), Value::String(contract.to_string()));
    if kind != "primary" {
        e.insert("kind".into(), Value::String(kind.to_string()));
    }
    Value::Object(e)
}


pub(super) fn covers(edges: &[Value], u: &str, v: &str) -> bool {
    edges.iter().any(|e| {
        let (eu, ev) = (
            e.get("from").and_then(Value::as_str).unwrap_or(""),
            e.get("to").and_then(Value::as_str).unwrap_or(""),
        );
        (eu == u && ev == v) || (eu == v && ev == u && edge_kind(e) == "bidirectional")
    })
}


pub(super) fn normalize_scopes(project: &Project, raw: &str) -> Result<Vec<String>, String> {
    let raw = raw.trim();
    if raw.is_empty() || raw == "root" {
        return Ok(vec!["global".to_string()]);
    }
    let mut out: Vec<String> = Vec::new();
    for part in raw.split(',') {
        let s = part.trim();
        if s.is_empty() {
            continue;
        }
        let s = if s == "root" { "global" } else { s };
        let known = s == "global"
            || project
                .nodes()
                .iter()
                .any(|n| n.get("id").and_then(Value::as_str) == Some(s));
        if !known {
            return Err(format!("未知作用域 '{s}'：既不是 global，也不是已有节点。"));
        }
        if !out.iter().any(|x| x == s) {
            out.push(s.to_string());
        }
    }
    if out.is_empty() {
        out.push("global".to_string());
    }
    Ok(out)
}


pub(super) fn preset_numbers(preset: &str) -> (i64, i64, i64, i64, i64, i64, i64, bool, i64) {
    // (max_depth, max_chain_len, max_hub_degree, max_cycle_len, max_active_holes,
    //  max_unfolded_solid, auto_bridge_limit, allow_feedback, global_fact_char_limit)
    match preset {
        "lean" => (1, 5, 4, 4, 4, 5, 2, false, 2000),
        "agent" => (2, 6, 6, 6, 4, 7, 4, true, 3000),
        "platform" => (3, 8, 8, 6, 5, 9, 4, true, 4000),
        _ => (2, 6, 6, 5, 4, 7, 4, true, 3000),
    }
}


pub(super) fn node_value(
    id: &str,
    label: &str,
    role: Option<&str>,
    spec: &str,
) -> Value {
    let mut n = Map::new();
    n.insert("id".into(), Value::String(id.into()));
    n.insert("label".into(), Value::String(label.into()));
    n.insert("status".into(), Value::String("hole".into()));
    n.insert("type".into(), Value::String("port".into()));
    if let Some(role) = role {
        n.insert("role".into(), Value::String(role.into()));
    }
    n.insert("spec".into(), Value::String(spec.into()));
    n.insert("file_path".into(), Value::String(String::new()));
    n.insert("last_tag".into(), Value::String(String::new()));
    Value::Object(n)
}


pub(super) fn edge_value(from: &str, to: &str, contract: &str, kind: Option<&str>) -> Value {
    let mut e = Map::new();
    e.insert("from".into(), Value::String(from.into()));
    e.insert("to".into(), Value::String(to.into()));
    e.insert("contract".into(), Value::String(contract.into()));
    if let Some(kind) = kind {
        e.insert("kind".into(), Value::String(kind.into()));
    }
    Value::Object(e)
}


pub(super) fn init_graph(topology: &str) -> Value {
    let (nodes, edges) = match topology {
        "ring" => (
            vec![
                node_value("perceive", "? 感知与观测入口", Some("entry"), "待定义系统每轮闭环如何接收外部触发或观测最新状态"),
                node_value("decide", "? 决策与规划核心", None, "待定义基于当前状态做决策、路由或生成行动计划的逻辑"),
                node_value("act", "? 执行与状态回写", Some("exit"), "待定义执行外部动作并将结果反馈回下一轮感知的逻辑"),
            ],
            vec![
                edge_value("perceive", "decide", "TBD", None),
                edge_value("decide", "act", "TBD", None),
                edge_value("act", "perceive", "TBD (闭环反馈)", Some("feedback")),
            ],
        ),
        "star" => (
            vec![
                node_value("core_hub", "? 核心调度与事件中枢", Some("hub"), "待定义中心中枢的通信协议、状态边界与事件分发规则"),
                node_value("spoke_a", "? 外围通道 / 模块 A", Some("spoke"), "待定义接入中枢的第一个核心能力或交互通道"),
                node_value("spoke_b", "? 外围通道 / 模块 B", Some("spoke"), "待定义接入中枢的第二个核心能力或执行模块"),
            ],
            vec![
                edge_value("core_hub", "spoke_a", "TBD", Some("bidirectional")),
                edge_value("core_hub", "spoke_b", "TBD", Some("bidirectional")),
            ],
        ),
        _ => (
            vec![
                node_value("entry_input", "? 触发与输入边界", None, "待定义系统如何接收初始触发或输入数据"),
                node_value("core_transform", "? 核心处理黑盒", None, "待定义核心业务变换逻辑"),
                node_value("final_output", "? 最终输出与动作", None, "待定义系统的最终交付形态或副作用"),
            ],
            vec![
                edge_value("entry_input", "core_transform", "TBD", None),
                edge_value("core_transform", "final_output", "TBD", None),
            ],
        ),
    };
    let mut graph = Map::new();
    graph.insert("step".into(), Value::from(1));
    graph.insert("topology".into(), Value::String(topology.into()));
    graph.insert("nodes".into(), Value::Array(nodes));
    graph.insert("edges".into(), Value::Array(edges));
    graph.insert("version".into(), Value::from(1));
    graph.insert("rev".into(), Value::from(1));
    Value::Object(graph)
}


pub(super) fn preset_row(preset: &str) -> (i64, i64, i64, i64, i64, i64, i64, bool, i64) {
    preset_numbers(preset)
}


pub(super) fn config_view(project: &Project) -> String {
    let cfg = &project.config;
    let s = |k: &str, d: &str| -> String {
        cfg.get(k)
            .and_then(Value::as_str)
            .unwrap_or(d)
            .to_string()
    };
    let n = |k: &str, d: i64| -> i64 { cfg.get(k).and_then(Value::as_i64).unwrap_or(d) };
    let allow = cfg
        .get("allow_feedback")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let limit = cfg
        .get("global_fact_char_limit")
        .and_then(Value::as_i64)
        .unwrap_or(3000);
    let rec = records::load(project).unwrap_or_else(|_| records::default_records(limit));
    let global_chars: usize = rec
        .get("facts")
        .and_then(Value::as_array)
        .map(|facts| {
            facts
                .iter()
                .filter(|f| records::scopes_of(f).iter().any(|s| s == "global"))
                .map(|f| {
                    f.get("text").and_then(Value::as_str).unwrap_or("").chars().count()
                        + f.get("constraint").and_then(Value::as_str).unwrap_or("").chars().count()
                })
                .sum()
        })
        .unwrap_or(0);
    format!(
        "mode = {} | preset = {} | default_topology = {}\n\
max_depth = {} | max_chain_len = {} | max_hub_degree = {} | max_cycle_len = {}\n\
max_active_holes = {} | max_unfolded_solid = {} | auto_bridge_limit = {} | allow_feedback = {}\n\
global_fact_char_limit = {}（当前 global 事实 {} 字符）",
        s("mode", "basic"),
        s("preset", "standard"),
        s("default_topology", "pipeline"),
        n("max_depth", 2),
        n("max_chain_len", 6),
        n("max_hub_degree", 6),
        n("max_cycle_len", 5),
        n("max_active_holes", 4),
        n("max_unfolded_solid", 7),
        n("auto_bridge_limit", 4),
        if allow { "True" } else { "False" },
        limit,
        global_chars
    )
}


pub fn config_show(project: &Project) -> String {
    config_view(project)
}


pub fn open_list(project: &Project, all: bool) -> Result<String, String> {
    let rec = records::load(project)?;
    let items = rec
        .get("open_items")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let shown: Vec<&Value> = items
        .iter()
        .filter(|o| {
            all || o.get("status").and_then(Value::as_str) != Some("resolved")
        })
        .collect();
    let mut out = format!("待办项 {} 条：", shown.len());
    if shown.is_empty() {
        out.push_str("\n（无）");
    } else {
        for o in shown {
            out.push('\n');
            out.push_str(&views::open_line(o));
        }
    }
    Ok(out)
}

// ---------- 结构编辑：set-edge-contract / set-node-state ----------


pub(super) fn link_kind(edge: &Value) -> String {
    edge.get("kind")
        .and_then(Value::as_str)
        .unwrap_or("primary")
        .to_string()
}


pub(super) fn set_link_kind(edge: &mut Value, kind: &str) {
    if let Some(obj) = edge.as_object_mut() {
        if kind == "primary" {
            obj.remove("kind");
        } else {
            obj.insert("kind".into(), Value::String(kind.into()));
        }
    }
}


pub(super) fn find_link_indices(edges: &[Value], u: &str, v: &str) -> Vec<usize> {
    let direct: Vec<usize> = edges
        .iter()
        .enumerate()
        .filter(|(_, e)| {
            e.get("from").and_then(Value::as_str) == Some(u)
                && e.get("to").and_then(Value::as_str) == Some(v)
        })
        .map(|(i, _)| i)
        .collect();
    if !direct.is_empty() {
        return direct;
    }
    edges
        .iter()
        .enumerate()
        .filter(|(_, e)| {
            e.get("from").and_then(Value::as_str) == Some(v)
                && e.get("to").and_then(Value::as_str) == Some(u)
        })
        .map(|(i, _)| i)
        .collect()
}


pub(super) fn find_node_any<'a>(nodes: &'a [Value], id: &str) -> Option<&'a Value> {
    for node in nodes {
        if node.get("id").and_then(Value::as_str) == Some(id) {
            return Some(node);
        }
        if let Some(children) = node.get("children").and_then(Value::as_array) {
            if let Some(found) = find_node_any(children, id) {
                return Some(found);
            }
        }
    }
    None
}


pub(super) fn find_node_any_mut<'a>(nodes: &'a mut [Value], id: &str) -> Option<&'a mut Value> {
    for node in nodes.iter_mut() {
        if node.get("id").and_then(Value::as_str) == Some(id) {
            return Some(node);
        }
        if let Some(children) = node.get_mut("children").and_then(Value::as_array_mut) {
            if let Some(found) = find_node_any_mut(children, id) {
                return Some(found);
            }
        }
    }
    None
}


pub(super) const IMPL_TEXT: [(&str, &str); 3] = [
    ("planned", "未实现"),
    ("building", "实现中"),
    ("built", "已实现"),
];

pub(super) const VERIFY_TEXT: [(&str, &str); 4] = [
    ("none", "未验证"),
    ("unit", "单测"),
    ("api", "接口实测"),
    ("device", "真机实测"),
];


pub(super) fn node_files(node: &Value) -> Vec<String> {
    match node.get("file_path") {
        Some(Value::String(s)) if !s.is_empty() => vec![s.clone()],
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect(),
        _ => Vec::new(),
    }
}


pub(super) fn node_refs(node: &Value) -> Vec<String> {
    node.get("refs")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect()
        })
        .unwrap_or_default()
}


pub(super) fn node_impl(node: &Value) -> String {
    let impl_ = node.get("impl").and_then(Value::as_str).unwrap_or("");
    if ["planned", "building", "built"].contains(&impl_) {
        impl_.to_string()
    } else if node.get("last_tag").and_then(Value::as_str).is_some() {
        "built".to_string()
    } else {
        "planned".to_string()
    }
}


pub(super) fn node_verify(node: &Value) -> (String, String) {
    match node.get("verify") {
        Some(Value::String(s)) if ["none", "unit", "api", "device"].contains(&s.as_str()) => {
            (s.clone(), String::new())
        }
        Some(Value::Object(m)) => {
            let level = m.get("level").and_then(Value::as_str).unwrap_or("none");
            let level = if ["none", "unit", "api", "device"].contains(&level) {
                level.to_string()
            } else {
                "none".to_string()
            };
            let date = m.get("date").and_then(Value::as_str).unwrap_or("").to_string();
            (level, date)
        }
        _ => ("none".to_string(), String::new()),
    }
}


pub(super) fn node_state_tuple(node: &Value) -> (String, String, String, Vec<String>, Vec<String>) {
    let (level, date) = node_verify(node);
    (
        node_impl(node),
        level,
        date,
        node_refs(node),
        node_files(node),
    )
}


pub(super) fn state_text(node: &Value) -> String {
    let (impl_, level, date) = {
        let (level, date) = node_verify(node);
        (node_impl(node), level, date)
    };
    let impl_text_ = IMPL_TEXT
        .iter()
        .find(|(k, _)| *k == impl_)
        .map(|(_, v)| *v)
        .unwrap_or("未实现");
    let mut verify_text_ = VERIFY_TEXT
        .iter()
        .find(|(k, _)| *k == level)
        .map(|(_, v)| *v)
        .unwrap_or("未验证")
        .to_string();
    if !date.is_empty() {
        verify_text_ = format!("{verify_text_} {date}");
    }
    format!("{impl_text_} · {verify_text_}")
}

pub(super) fn edge_kind(edge: &Value) -> &str {
    match edge.get("kind").and_then(Value::as_str) {
        Some(k) if EDGE_KINDS.contains(&k) => k,
        _ => "primary",
    }
}

pub(super) const EDGE_KINDS: [&str; 3] = ["primary", "feedback", "bidirectional"];
