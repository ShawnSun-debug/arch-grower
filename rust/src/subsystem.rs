//! 子系统：`fold` / `promote` / `unfold` 的容器与边溯源原语。
//!
//! 与 Python `fold_ops.py` + `kernel.py` 的同名操作对齐。super_node 的数据
//! 仍然只是 JSON：children / inner_edges / entry_children / exit_children，
//! 不引入 Rust 专有结构，保证与 Python 状态文件互读。

use crate::focus;
use crate::invariants;
use crate::model::Project;
use crate::state;
use crate::{shadow, ops};
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};

const TOPOLOGIES: [&str; 3] = ["pipeline", "star", "ring"];

fn text<'a>(v: &'a Value, key: &str) -> &'a str {
    v.get(key).and_then(Value::as_str).unwrap_or("")
}

fn nodes_key(scope: &str) -> &'static str { if scope.is_empty() { "nodes" } else { "children" } }
fn edges_key(scope: &str) -> &'static str { if scope.is_empty() { "edges" } else { "inner_edges" } }

fn resolve<'a>(graph: &'a mut Value, scope: &str) -> Result<&'a mut Value, String> {
    if scope.is_empty() { return Ok(graph); }
    fn find<'a>(nodes: &'a mut [Value], scope: &str, depth: usize) -> Option<&'a mut Value> {
        for node in nodes.iter_mut() {
            if text(node, "id") == scope {
                return Some(node);
            }
            if let Some(children) = node.get_mut("children").and_then(Value::as_array_mut) {
                if let Some(hit) = find(children, scope, depth + 1) { return Some(hit); }
            }
        }
        None
    }
    let nodes = graph.get_mut("nodes").and_then(Value::as_array_mut)
        .ok_or_else(|| "graph.nodes 缺失。".to_string())?;
    find(nodes, scope, 0).ok_or_else(|| format!("子系统作用域 '{scope}' 不存在。"))
}

fn container_nodes<'a>(container: &'a Value, scope: &str) -> &'a [Value] {
    container.get(nodes_key(scope)).and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[])
}
fn container_edges<'a>(container: &'a Value, scope: &str) -> Vec<Value> {
    container.get(edges_key(scope)).and_then(Value::as_array).cloned().unwrap_or_default()
}

fn all_ids(graph: &Value) -> HashSet<String> {
    fn walk(nodes: &[Value], out: &mut HashSet<String>) {
        for n in nodes {
            out.insert(text(n, "id").to_string());
            if let Some(children) = n.get("children").and_then(Value::as_array) { walk(children, out); }
        }
    }
    let mut out = HashSet::new();
    if let Some(nodes) = graph.get("nodes").and_then(Value::as_array) { walk(nodes, &mut out); }
    out
}

fn max_subtree_depth(nodes: &[Value]) -> i64 {
    nodes.iter().map(|n| if text(n, "status") == "super_node" { 1 + max_subtree_depth(n.get("children").and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[])) } else { 0 }).max().unwrap_or(0)
}

fn edge_kind(e: &Value) -> &str {
    match text(e, "kind") { "feedback" | "bidirectional" => text(e, "kind"), _ => "primary" }
}
fn is_feedback(e: &Value) -> bool { edge_kind(e) == "feedback" }

fn merge_contracts(values: impl IntoIterator<Item = String>) -> String {
    let mut out: Vec<String> = Vec::new();
    for v in values { if !v.is_empty() && !out.contains(&v) { out.push(v); } }
    if out.is_empty() { "TBD".to_string() } else { out.join(" | ") }
}

fn edge_members(e: &Value) -> Vec<Value> {
    let members = e.get("members").and_then(Value::as_array);
    match members {
        Some(items) if !items.is_empty() => {
            let edited = e.get("auto_contract").and_then(Value::as_str).map(|auto| text(e, "contract") != auto).unwrap_or(false);
            items.iter().map(|m| {
                let mut m = m.clone();
                if edited { m["contract"] = e.get("contract").cloned().unwrap_or(json!("")); }
                m
            }).collect()
        }
        _ => {
            let mut m = Map::new();
            m.insert("from".into(), e.get("from").cloned().unwrap_or(Value::Null));
            m.insert("to".into(), e.get("to").cloned().unwrap_or(Value::Null));
            m.insert("contract".into(), e.get("contract").cloned().unwrap_or(json!("")));
            if edge_kind(e) != "primary" { m.insert("kind".into(), json!(edge_kind(e))); }
            vec![Value::Object(m)]
        }
    }
}

fn edge_from_members(u: &str, v: &str, members: &[Value]) -> Value {
    if members.len() == 1 && text(&members[0], "from") == u && text(&members[0], "to") == v {
        let m = &members[0];
        let mut out = Map::new();
        out.insert("from".into(), json!(u)); out.insert("to".into(), json!(v));
        out.insert("contract".into(), m.get("contract").cloned().unwrap_or(json!("")));
        if edge_kind(m) != "primary" { out.insert("kind".into(), json!(edge_kind(m))); }
        return Value::Object(out);
    }
    let contract = merge_contracts(members.iter().map(|m| text(m, "contract").to_string()));
    let kinds: HashSet<&str> = members.iter().map(edge_kind).collect();
    let mut out = Map::new();
    out.insert("from".into(), json!(u)); out.insert("to".into(), json!(v));
    out.insert("contract".into(), json!(contract));
    out.insert("auto_contract".into(), json!(contract));
    out.insert("members".into(), Value::Array(members.to_vec()));
    if kinds.contains("bidirectional") { out.insert("kind".into(), json!("bidirectional")); }
    else if kinds.len() == 1 { let k = *kinds.iter().next().unwrap(); if k != "primary" { out.insert("kind".into(), json!(k)); } }
    Value::Object(out)
}

fn merge_bidirectional_pairs(edges: Vec<Value>) -> Vec<Value> {
    let len = edges.len();
    let mut groups: Vec<Vec<usize>> = Vec::new();
    for (i, e) in edges.iter().enumerate() {
        let a = text(e, "from"); let b = text(e, "to");
        let mut found = false;
        for group in &mut groups {
            let r = &edges[group[0]];
            if (text(r, "from") == a && text(r, "to") == b) || (text(r, "from") == b && text(r, "to") == a) {
                group.push(i); found = true; break;
            }
        }
        if !found { groups.push(vec![i]); }
    }
    let mut replace: HashMap<usize, Value> = HashMap::new();
    let mut drop = vec![false; len];
    for group in groups {
        if group.len() < 2 { continue; }
        let Some(anchor) = group.iter().copied().find(|i| edge_kind(&edges[*i]) == "bidirectional") else { continue; };
        let mut members = Vec::new(); let mut seen = HashSet::new();
        for i in &group {
            for m in edge_members(&edges[*i]) {
                let key = (text(&m, "from").to_string(), text(&m, "to").to_string(), edge_kind(&m).to_string());
                if seen.insert(key) { members.push(m); }
            }
        }
        replace.insert(anchor, edge_from_members(text(&edges[anchor], "from"), text(&edges[anchor], "to"), &members));
        for i in group { if i != anchor { drop[i] = true; } }
    }
    edges.into_iter().enumerate().filter_map(|(i, e)| if drop[i] { None } else { Some(replace.get(&i).cloned().unwrap_or(e)) }).collect()
}

fn set_edges(container: &mut Value, scope: &str, edges: Vec<Value>) {
    container.as_object_mut().unwrap().insert(edges_key(scope).to_string(), Value::Array(merge_bidirectional_pairs(edges)));
}

fn sccs(ids: &[String], edges: &[Value], include_feedback: bool) -> HashMap<String, usize> {
    let set: HashSet<&str> = ids.iter().map(String::as_str).collect();
    let mut adj: HashMap<String, Vec<String>> = ids.iter().map(|id| (id.clone(), Vec::new())).collect();
    for e in edges {
        if !include_feedback && is_feedback(e) { continue; }
        let u = text(e, "from"); let v = text(e, "to");
        if !set.contains(u) || !set.contains(v) { continue; }
        adj.get_mut(u).unwrap().push(v.to_string());
        if edge_kind(e) == "bidirectional" && u != v { adj.get_mut(v).unwrap().push(u.to_string()); }
    }
    // Kosaraju 实现，结果与 Tarjan 一样只比较“是否同一分量”。
    let mut visited = HashSet::new(); let mut order = Vec::new();
    fn dfs(v: &str, adj: &HashMap<String, Vec<String>>, seen: &mut HashSet<String>, order: &mut Vec<String>) {
        if !seen.insert(v.to_string()) { return; }
        if let Some(next) = adj.get(v) { for w in next { dfs(w, adj, seen, order); } }
        order.push(v.to_string());
    }
    for id in ids { dfs(id, &adj, &mut visited, &mut order); }
    let mut rev: HashMap<String, Vec<String>> = ids.iter().map(|id| (id.clone(), Vec::new())).collect();
    for (u, vs) in &adj { for v in vs { rev.get_mut(v).unwrap().push(u.clone()); } }
    let mut comp = HashMap::new(); let mut current = 0usize;
    fn rdfs(v: &str, rev: &HashMap<String, Vec<String>>, seen: &mut HashSet<String>, comp: &mut HashMap<String, usize>, id: usize) {
        if !seen.insert(v.to_string()) { return; }
        comp.insert(v.to_string(), id);
        if let Some(prev) = rev.get(v) { for w in prev { rdfs(w, rev, seen, comp, id); } }
    }
    let mut seen = HashSet::new();
    for id in order.iter().rev() { if !seen.contains(id) { rdfs(id, &rev, &mut seen, &mut comp, current); current += 1; } }
    comp
}

pub struct FoldArgs {
    pub node_ids: Vec<String>,
    pub super_id: String,
    pub label: String,
    pub spec: String,
    pub stage: String,
    pub topology: String,
    pub scope: String,
}

pub fn fold(project: &Project, args: &FoldArgs) -> Result<String, String> {
    let mut ids: Vec<String> = Vec::new();
    for id in &args.node_ids { let s = id.trim(); if !s.is_empty() && !ids.iter().any(|x| x == s) { ids.push(s.to_string()); } }
    if ids.len() < 2 { return Err("折叠至少需要 2 个节点。".to_string()); }
    let spec = ops::check_spec(&args.spec)?;
    let mut graph = project.graph.clone();
    if all_ids(&graph).contains(&args.super_id) { return Err(format!("节点 '{}' 已存在，请换一个超级节点 ID。", args.super_id)); }
    let cfg = project.config.clone();
    let max_depth = project.config_i64("max_depth");
    let container = resolve(&mut graph, &args.scope)?;
    let nodes = container_nodes(container, &args.scope).to_vec();
    let by_id: HashMap<String, Value> = nodes.iter().map(|n| (text(n, "id").to_string(), n.clone())).collect();
    let mut members = Vec::new();
    let mut unsettled = Vec::new();
    for id in &ids {
        let Some(node) = by_id.get(id) else { return Err(format!("节点 '{id}' 不存在。")); };
        if !matches!(text(node, "status"), "solid" | "collapsed" | "sealed" | "super_node") { unsettled.push(format!("{id}({})", text(node, "status"))); }
        members.push(node.clone());
    }
    if !unsettled.is_empty() { return Err(format!("只能折叠已确定的节点，以下节点尚未确定：{}。\nJIT 指令：折叠用于收起已稳定的子图；待定节点请先 collapse，迷雾节点不应纳入折叠。", unsettled.join(", "))); }
    let depth = if args.scope.is_empty() { 0 } else { 1 };
    let new_depth = depth + 1 + max_subtree_depth(&members);
    if new_depth > max_depth { return Err(format!("[MaxDepthError] 折叠后嵌套深度将达到 {new_depth}，超过项目 preset 上限 ({max_depth})。\nJIT 指令：请先向用户确认是否需要拆分或精简层级；若确需更深嵌套，经用户确认后执行 arch config --max-depth {new_depth} 再重试。")); }
    let member_set: HashSet<String> = ids.iter().cloned().collect();
    let edges = container_edges(container, &args.scope);
    let inner: Vec<Value> = edges.iter().filter(|e| member_set.contains(text(e,"from")) && member_set.contains(text(e,"to"))).cloned().collect();
    let incoming: Vec<Value> = edges.iter().filter(|e| member_set.contains(text(e,"to")) && !member_set.contains(text(e,"from"))).cloned().collect();
    let outgoing: Vec<Value> = edges.iter().filter(|e| member_set.contains(text(e,"from")) && !member_set.contains(text(e,"to"))).cloned().collect();
    // 弱连通检查
    let mut adj: HashMap<&str, Vec<&str>> = ids.iter().map(|id| (id.as_str(), Vec::new())).collect();
    for e in &inner { adj.get_mut(text(e,"from")).unwrap().push(text(e,"to")); adj.get_mut(text(e,"to")).unwrap().push(text(e,"from")); }
    let mut seen = HashSet::new(); let mut stack = vec![ids[0].as_str()];
    while let Some(cur) = stack.pop() { if seen.insert(cur) { for next in adj.get(cur).cloned().unwrap_or_default() { stack.push(next); } } }
    let disconnected: Vec<&str> = ids.iter().map(String::as_str).filter(|id| !seen.contains(id)).collect();
    if !disconnected.is_empty() { return Err(format!("待折叠节点之间并不连通（与 {} 不相连：{}）。\nJIT 指令：只折叠彼此有连线的同一模块，不相关的部分请分别折叠。", ids[0], { let mut v = disconnected; v.sort(); v.join(", ") })); }
    // SCC-aware 环检查
    let all_ids_vec: Vec<String> = nodes.iter().map(|n| text(n,"id").to_string()).collect();
    let comp = sccs(&all_ids_vec, &edges, !args.scope.is_empty() && text(container, "topology") != "pipeline");
    let member_comps: HashSet<usize> = ids.iter().filter_map(|id| comp.get(id).copied()).collect();
    let mut frontier: Vec<String> = outgoing.iter().filter(|e| !is_feedback(e)).map(|e| text(e,"to").to_string()).collect();
    let mut reachable: HashSet<String> = frontier.iter().cloned().collect();
    while let Some(curr) = frontier.pop() {
        for e in &edges {
            if is_feedback(e) || text(e,"from") != curr { continue; }
            let to = text(e,"to");
            if member_set.contains(to) {
                if !comp.get(&curr).map(|c| member_comps.contains(c)).unwrap_or(false) {
                    return Err(format!("外部节点 '{curr}' 位于待折叠子图的中间（存在 子图 → {curr} → 子图 的路径），折叠后会形成环。\nJIT 指令：把它一并纳入折叠，或缩小折叠范围。"));
                }
            } else if reachable.insert(to.to_string()) { frontier.push(to.to_string()); }
        }
    }
    let primary_inner: Vec<&Value> = inner.iter().filter(|e| !is_feedback(e)).collect();
    let mut entry_children: Vec<String> = ids.iter().filter(|id| !primary_inner.iter().any(|e| text(e,"to") == id.as_str())).cloned().collect();
    if entry_children.is_empty() {
        let mut from_in: Vec<String> = Vec::new(); for e in &incoming { let x = text(e,"from").to_string(); if !from_in.contains(&x) { from_in.push(x); } }
        entry_children = if !from_in.is_empty() { from_in } else { ids.iter().filter(|id| matches!(text(by_id.get(*id).unwrap(),"role"),"hub"|"entry")).cloned().collect() };
        if entry_children.is_empty() { entry_children.push(ids[0].clone()); }
    }
    let mut exit_children: Vec<String> = ids.iter().filter(|id| !primary_inner.iter().any(|e| text(e,"from") == id.as_str())).cloned().collect();
    if exit_children.is_empty() {
        let mut from_out: Vec<String> = Vec::new(); for e in &outgoing { let x = text(e,"to").to_string(); if !from_out.contains(&x) { from_out.push(x); } }
        exit_children = if !from_out.is_empty() { from_out } else { ids.iter().filter(|id| matches!(text(by_id.get(*id).unwrap(),"role"),"hub"|"exit")).cloned().collect() };
        if exit_children.is_empty() { exit_children.push(ids.last().unwrap().clone()); }
    }
    let topology = if args.topology.trim().is_empty() { infer_fold_topology(&ids, &inner) } else {
        if !TOPOLOGIES.contains(&args.topology.as_str()) { return Err(format!("未知拓扑 '{}'。可选：pipeline / star / ring。", args.topology)); } args.topology.clone()
    };
    let stages: HashSet<String> = ids.iter().map(|id| text(by_id.get(id).unwrap(),"stage").to_string()).collect();
    let stage = if !args.stage.trim().is_empty() { args.stage.clone() } else if stages.len() == 1 { stages.into_iter().next().unwrap() } else { String::new() };
    // 键序对齐 Python：id/label/status/type/stage/spec/file_path/last_tag/ports/children/inner_edges。
    let mut super_node = Map::new();
    super_node.insert("id".into(), json!(args.super_id));
    super_node.insert("label".into(), json!(args.label));
    super_node.insert("status".into(), json!("super_node"));
    super_node.insert("type".into(), json!("super_node"));
    // Python 的 dict 总是构造 stage 键（即使为空），fold 时也会写入空 stage。
    super_node.insert("stage".into(), json!(stage));
    super_node.insert("spec".into(), json!(spec));
    super_node.insert("file_path".into(), json!(""));
    super_node.insert("last_tag".into(), json!(""));
    super_node.insert("entry_children".into(), json!(entry_children));
    super_node.insert("exit_children".into(), json!(exit_children));
    super_node.insert("children".into(), Value::Array(members));
    super_node.insert("inner_edges".into(), Value::Array(inner.clone()));
    if topology != "pipeline" || !args.topology.is_empty() { super_node.insert("topology".into(), json!(topology)); }
    // 边界边按对端分组并保留 members
    let mut grouped: Vec<(String, String, Vec<Value>)> = Vec::new();
    for e in &incoming { let key = (text(e,"from").to_string(), args.super_id.clone()); let ms = edge_members(e); if let Some((_,_,bucket)) = grouped.iter_mut().find(|(u,v,_)| *u==key.0 && *v==key.1) { bucket.extend(ms); } else { grouped.push((key.0,key.1,ms)); } }
    for e in &outgoing { let key = (args.super_id.clone(), text(e,"to").to_string()); let ms = edge_members(e); if let Some((_,_,bucket)) = grouped.iter_mut().find(|(u,v,_)| *u==key.0 && *v==key.1) { bucket.extend(ms); } else { grouped.push((key.0,key.1,ms)); } }
    let folded_edges: Vec<Value> = grouped.iter().map(|(u,v,ms)| edge_from_members(u,v,ms)).collect();
    // 替换节点，super node 占据第一个成员位置
    let insert_at = nodes.iter().position(|n| member_set.contains(text(n,"id"))).unwrap();
    let mut remaining: Vec<Value> = nodes.iter().filter(|n| !member_set.contains(text(n,"id"))).cloned().collect();
    // 修正插入位置：前面保留下来的数量
    let before_count = nodes[..insert_at].iter().filter(|n| !member_set.contains(text(n,"id"))).count();
    remaining.insert(before_count, Value::Object(super_node));
    container.as_object_mut().unwrap().insert(nodes_key(&args.scope).to_string(), Value::Array(remaining));
    let kept: Vec<Value> = edges.iter().filter(|e| !member_set.contains(text(e,"from")) && !member_set.contains(text(e,"to"))).cloned().collect();
    set_edges(container, &args.scope, [kept, folded_edges].concat());
    // commit
    let step = graph.get("step").and_then(Value::as_i64).unwrap_or(0) + 1; graph["step"] = json!(step);
    invariants::enforce(&graph, &cfg, "")?;
    let rev = graph.get("rev").and_then(Value::as_i64).unwrap_or(0) + 1; graph["rev"] = json!(rev);
    let tag = format!("fold-{}-s{:02}", args.super_id, step);
    state::write_json_atomic(&project.dir.join("graph.json"), &graph)?;
    shadow::commit(&project.dir, &tag, &format!("fold {} -> {}", ids.join(", "), args.super_id))?;
    let project_after = Project { dir: project.dir.clone(), graph, records: project.records.clone(), config: project.config.clone() };
    Ok(format!("已将 {} 个节点折叠为超级节点 '{}' ({} · topology={})，快照 {}。\n入口子节点：{}；出口子节点：{}。\n\n{}", ids.len(), args.super_id, args.label, topology, tag, entry_children.join(", "), exit_children.join(", "), focus::focus(&project_after, None)))
}

fn infer_fold_topology(ids: &[String], inner: &[Value]) -> String {
    let _ = ids;
    if inner.iter().any(|e| edge_kind(e) == "bidirectional") { return "star".to_string(); }
    let directed: Vec<Value> = inner.iter().filter(|e| edge_kind(e) != "bidirectional").cloned().collect();
    let ids_vec: Vec<String> = ids.to_vec();
    let comp = sccs(&ids_vec, &directed, true);
    let mut counts: HashMap<usize, usize> = HashMap::new(); for c in comp.values() { *counts.entry(*c).or_insert(0) += 1; }
    if counts.values().any(|n| *n >= 2) { return "ring".to_string(); }
    "pipeline".to_string()
}

