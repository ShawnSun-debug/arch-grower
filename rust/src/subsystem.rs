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
    // 在子系统内折叠时，父容器的 entry/exit 端口要改指超级节点，并把被替换的
    // 原始端口保存在 super_node.parent_ports，展开时才能精确回滚。
    if !args.scope.is_empty() {
        let member_ids: HashSet<String> = ids.iter().cloned().collect();
        let mut parent_ports = Map::new();
        for key in ["entry_children", "exit_children"] {
            let ports: Vec<String> = container.get(key).and_then(Value::as_array)
                .map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect())
                .unwrap_or_default();
            let matched: Vec<String> = ports.iter().filter(|p| member_ids.contains(*p)).cloned().collect();
            if !matched.is_empty() { parent_ports.insert(key.to_string(), json!(matched)); }
            let mut next: Vec<String> = Vec::new();
            for port in ports {
                let value = if member_ids.contains(&port) { args.super_id.clone() } else { port };
                if !next.contains(&value) { next.push(value); }
            }
            container.as_object_mut().unwrap().insert(key.to_string(), json!(next));
        }
        if !parent_ports.is_empty() {
            if let Some(sn) = container.get_mut(nodes_key(&args.scope)).and_then(Value::as_array_mut)
                .and_then(|items| items.iter_mut().find(|n| text(n, "id") == args.super_id)) {
                sn["parent_ports"] = Value::Object(parent_ports);
            }
        }
    }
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

fn keys_nodes(scope: &str) -> &'static str { if scope.is_empty() { "nodes" } else { "children" } }

pub struct PromoteArgs {
    pub node: String,
    pub topology: String,
    pub label: String,
    pub spec: String,
    pub scope: String,
}

fn starter_skeleton(prefix: &str, topology: &str, stage: &str) -> (Vec<Value>, Vec<Value>, Vec<String>, Vec<String>) {
    fn mk(id: String, label: &str, spec: &str, stage: &str, role: &str) -> Value {
        let mut node = Map::new();
        node.insert("id".into(), json!(id));
        node.insert("label".into(), json!(label));
        node.insert("status".into(), json!("hole"));
        node.insert("type".into(), json!("port"));
        node.insert("spec".into(), json!(spec));
        node.insert("file_path".into(), json!(""));
        node.insert("last_tag".into(), json!(""));
        if !stage.is_empty() { node.insert("stage".into(), json!(stage)); }
        if !role.is_empty() { node.insert("role".into(), json!(role)); }
        Value::Object(node)
    }
    fn edge(u: &str, v: &str, contract: &str, kind: Option<&str>) -> Value {
        let mut e = Map::new();
        e.insert("from".into(), json!(u)); e.insert("to".into(), json!(v)); e.insert("contract".into(), json!(contract));
        if let Some(kind) = kind { e.insert("kind".into(), json!(kind)); }
        Value::Object(e)
    }
    if topology == "star" {
        let hub = format!("{prefix}_hub"); let a = format!("{prefix}_spoke_a"); let b = format!("{prefix}_spoke_b");
        let children = vec![
            mk(hub.clone(), "? 子系统中枢", "待定义子系统中心总线/路由器的协议与分发职责", stage, "hub"),
            mk(a.clone(), "? 外围模块 A", "待定义接入子系统中枢的第一个模块", stage, "spoke"),
            mk(b.clone(), "? 外围模块 B", "待定义接入子系统中枢的第二个模块", stage, "spoke"),
        ];
        let edges = vec![edge(&hub, &a, "TBD", Some("bidirectional")), edge(&hub, &b, "TBD", Some("bidirectional"))];
        return (children, edges, vec![hub.clone()], vec![hub]);
    }
    if topology == "ring" {
        let p = format!("{prefix}_perceive"); let d = format!("{prefix}_decide"); let a = format!("{prefix}_act");
        let children = vec![
            mk(p.clone(), "? 感知与输入边界", "待定义子系统循环每轮接收的观测或状态", stage, "entry"),
            mk(d.clone(), "? 决策与推演核心", "待定义子系统循环内的决策与路由逻辑", stage, ""),
            mk(a.clone(), "? 执行与状态更新", "待定义子系统循环内的动作执行与输出", stage, "exit"),
        ];
        let edges = vec![edge(&p, &d, "TBD", None), edge(&d, &a, "TBD", None), edge(&a, &p, "TBD (闭环反馈)", Some("feedback"))];
        return (children, edges, vec![p], vec![a]);
    }
    let i = format!("{prefix}_in"); let c = format!("{prefix}_core"); let o = format!("{prefix}_out");
    let children = vec![
        mk(i.clone(), "? 子系统输入边界", "待定义子系统的入口适配与协议解包", stage, "entry"),
        mk(c.clone(), "? 子系统核心处理", "待定义子系统的内部核心逻辑", stage, ""),
        mk(o.clone(), "? 子系统输出边界", "待定义子系统的结果封装与出口交付", stage, "exit"),
    ];
    let edges = vec![edge(&i, &c, "TBD", None), edge(&c, &o, "TBD", None)];
    (children, edges, vec![i], vec![o])
}

pub fn promote(project: &Project, args: &PromoteArgs) -> Result<String, String> {
    let mut graph = project.graph.clone();
    let all_before = all_ids(&graph);
    let container = resolve(&mut graph, &args.scope)?;
    let nodes = container_nodes(container, &args.scope).to_vec();
    let Some(node_index) = nodes.iter().position(|n| text(n, "id") == args.node) else { return Err(format!("节点 '{}' 不存在。", args.node)); };
    let node = &nodes[node_index];
    if text(node, "status") == "super_node" { return Err(format!("节点 '{}' 是折叠后的超级节点，不能直接执行该操作。", args.node)); }
    if text(node, "status") == "fog" { return Err(format!("节点 '{}' 处于储备区 (fog)，请先 activate 激活后再升级为子系统。", args.node)); }
    let state = crate::model::node_state(node);
    if state.impl_level != "planned" {
        let bound = if state.files.is_empty() { String::new() } else { format!("，已绑定文件：{}", state.files.join(", ")) };
        return Err(format!("节点 '{}' 已有实现（impl={}{bound}），升级为子系统后这些实现记录将无处挂载。\nJIT 指令：先向用户确认拆分方案；若确认重新拆解，请先 arch reset-node --node {} --reason \"拆分为子系统\" 记录原实现，再 promote（已绑定文件会转到子系统的核心子节点上），之后在子系统内用 commit-node 重新绑定到对应子节点。", args.node, state.impl_level, args.node));
    }
    let depth = if args.scope.is_empty() { 0 } else { 1 };
    let max_depth = project.config_i64("max_depth");
    if depth + 1 > max_depth { return Err(format!("[MaxDepthError] 升级为子系统后嵌套深度将达到 {}，超过项目 preset 上限 ({max_depth})。\nJIT 指令：若确需更深层级，请先与用户确认后运行 arch config --max-depth {}。", depth + 1, depth + 1)); }
    let topology = if args.topology.trim().is_empty() {
        project.config.get("default_topology").and_then(Value::as_str).unwrap_or("pipeline").to_string()
    } else { args.topology.trim().to_string() };
    if !TOPOLOGIES.contains(&topology.as_str()) { return Err(format!("未知拓扑 '{topology}'。可选：pipeline / star / ring。")); }
    let stage = text(node, "stage").to_string();
    let (children, inner_edges, entry, exit) = starter_skeleton(&args.node, &topology, &stage);
    let all = all_before;
    let collisions: Vec<String> = children.iter().map(|c| text(c, "id").to_string()).filter(|id| all.contains(id)).collect();
    if !collisions.is_empty() { return Err(format!("子系统初始子节点 ID 冲突：{}。", collisions.join(", "))); }
    // 按 Python promote 的最终键序重建节点：原字段保持位置，尾部固定为
    // spec/last_tag/children/inner_edges/entry_children/exit_children/topology/promoted。
    let label_value = if args.label.trim().is_empty() { text(&nodes[node_index], "label").to_string() } else { args.label.trim().to_string() };
    let clean_label = label_value.trim_start_matches("? ").trim().to_string();
    let moved_files = state.files.clone();
    let moved_path = nodes[node_index].get("file_path").cloned().unwrap_or(json!(""));
    let source = nodes[node_index].as_object().cloned().unwrap_or_default();
    // 明确按 Python 最终键序写入（Map::insert 覆盖不会移动已有键位，必须新建）。
    let mut target = Map::new();
    target.insert("id".into(), source.get("id").cloned().unwrap_or(json!(args.node)));
    target.insert("label".into(), json!(clean_label));
    target.insert("status".into(), json!("super_node"));
    target.insert("type".into(), json!("super_node"));
    if let Some(spec) = source.get("spec") { target.insert("spec".into(), spec.clone()); }
    target.insert("last_tag".into(), json!(""));
    target.insert("children".into(), Value::Array(children.clone()));
    target.insert("inner_edges".into(), Value::Array(inner_edges));
    target.insert("entry_children".into(), json!(entry));
    target.insert("exit_children".into(), json!(exit));
    target.insert("topology".into(), json!(topology));
    target.insert("promoted".into(), json!(true));
    if !moved_files.is_empty() {
        let suffix = match topology.as_str() { "star" => "_hub", "ring" => "_decide", _ => "_core" };
        let core_id = format!("{}{}", args.node, suffix);
        if let Some(items) = target.get_mut("children").and_then(Value::as_array_mut) {
            if let Some(core) = items.iter_mut().find(|c| text(c, "id") == core_id) {
                core["file_path"] = json!(moved_path.as_str().unwrap_or(""));
            }
        }
    }
    if !args.spec.trim().is_empty() { target.insert("spec".into(), json!(args.spec.trim())); }
    // stage 若原本非空，Python 仍保留它在 spec 后；放在末尾之前重新插回会破坏顺序，
    // 因此在上面按原位置插入。这里只补 stage。
    if let Some(stage) = source.get("stage").and_then(Value::as_str).filter(|s| !s.is_empty()) {
        let mut rebuilt = Map::new();
        for (k, v) in target { if k == "children" { rebuilt.insert("stage".into(), json!(stage)); } rebuilt.insert(k, v); }
        target = rebuilt;
    }
    let target = Value::Object(target);
    let mut new_nodes = nodes.clone(); new_nodes[node_index] = target;
    container.as_object_mut().unwrap().insert(keys_nodes(&args.scope).to_string(), Value::Array(new_nodes));
    let step = graph.get("step").and_then(Value::as_i64).unwrap_or(0) + 1; graph["step"] = json!(step);
    invariants::enforce(&graph, &project.config, "")?;
    let rev = graph.get("rev").and_then(Value::as_i64).unwrap_or(0) + 1; graph["rev"] = json!(rev);
    let tag = format!("promote-{}-s{:02}", args.node, step);
    state::write_json_atomic(&project.dir.join("graph.json"), &graph)?;
    shadow::commit(&project.dir, &tag, &format!("promote {} -> {} subsystem", args.node, topology))?;
    let project_after = Project { dir: project.dir.clone(), graph, records: project.records.clone(), config: project.config.clone() };
    let files_line = if moved_files.is_empty() { String::new() } else { format!("原绑定文件已转到子节点 '{}_{}'：{}。\n", args.node, match topology.as_str() { "star" => "hub", "ring" => "decide", _ => "core" }, moved_files.join(", ")) };
    Ok(format!("已将节点 '{}' 升级为 {} 子系统超级节点（快照 {}），内部生成 3 个待定空洞，外层连线已保留为边界端口。\n{}后续可用 --in {} 在该子系统内部演进。\n\n{}", args.node, topology, tag, files_line, args.node, focus::focus_scoped(&project_after, None, &args.node)))
}

// ---------------------------------------------------------------------------
// unfold
// ---------------------------------------------------------------------------

/// 容器在根图中的索引路径；空路径即根图。对齐 `_resolve_container`。
fn resolve_path(graph: &Value, scope: &str) -> Result<Vec<usize>, String> {
    if scope.is_empty() { return Ok(Vec::new()); }
    fn search(nodes: &[Value], target: &str, path: &mut Vec<usize>) -> Result<bool, String> {
        for (index, node) in nodes.iter().enumerate() {
            if text(node, "id") == target {
                if text(node, "status") != "super_node" {
                    return Err(format!("节点 {} 不是子系统超级节点（当前状态：{}），不能作为作用域。", target, text(node, "status")));
                }
                path.push(index);
                return Ok(true);
            }
            if text(node, "status") == "super_node" {
                path.push(index);
                let children = node.get("children").and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[]);
                if search(children, target, path)? { return Ok(true); }
                path.pop();
            }
        }
        Ok(false)
    }
    let mut path = Vec::new();
    let nodes = graph.get("nodes").and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[]);
    if search(nodes, scope, &mut path)? { Ok(path) } else { Err(format!("子系统作用域 {} 不存在。", scope)) }
}

fn child_list(node: &Value) -> &[Value] {
    node.get("children").and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[])
}

fn get_at(node: &Value, path: &[usize]) -> Value {
    if path.is_empty() { return node.clone(); }
    let nodes = node
        .get("nodes").and_then(Value::as_array)
        .or_else(|| node.get("children").and_then(Value::as_array))
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    get_at(&nodes[path[0]], &path[1..])
}

fn mutate_at<F: FnOnce(&mut Value)>(node: &mut Value, path: &[usize], f: F) {
    if path.is_empty() { f(node); return; }
    let key = if node.get("nodes").is_some() { "nodes" } else { "children" };
    let nodes = node.get_mut(key).and_then(Value::as_array_mut).expect("container path");
    mutate_at(&mut nodes[path[0]], &path[1..], f);
}

fn super_edges(container: &Value, is_root: bool) -> Vec<Value> {
    let key = if is_root { "edges" } else { "inner_edges" };
    container.get(key).and_then(Value::as_array).cloned().unwrap_or_default()
}

fn super_nodes(container: &Value, is_root: bool) -> Vec<Value> {
    let key = if is_root { "nodes" } else { "children" };
    if let Some(items) = container.get(key).and_then(Value::as_array) {
        return items.clone();
    }
    // 根图一定带 nodes；super_node 一定带 children，按存在字段兜底（不要用 edges 猜）。
    container.get("nodes").or_else(|| container.get("children")).and_then(Value::as_array).cloned().unwrap_or_default()
}

fn owner_map(children: &[Value]) -> HashMap<String, String> {
    fn walk(node: &Value, top: &str, out: &mut HashMap<String, String>) {
        out.insert(text(node, "id").to_string(), top.to_string());
        for child in child_list(node) { walk(child, top, out); }
    }
    let mut out = HashMap::new();
    for child in children { walk(child, text(child, "id"), &mut out); }
    out
}

fn route_port(sn: &Value, attach: &HashMap<String, String>, child_ids: &HashSet<String>, unresolved: &mut Vec<String>, inbound: bool, neighbour: &str, where_: &str) -> String {
    let key = if inbound { "entry_children" } else { "exit_children" };
    if let Some(child) = attach.get(neighbour) { return child.clone(); }
    let candidates: Vec<String> = sn
        .get(key).and_then(Value::as_array)
        .map(|items| items.iter().filter_map(Value::as_str).map(str::to_string).collect())
        .unwrap_or_default();
    if candidates.len() == 1 { return candidates[0].clone(); }
    let super_id = text(sn, "id");
    let arrow = if inbound { format!("{neighbour} -> {super_id}") } else { format!("{super_id} -> {neighbour}") };
    let choices = if candidates.is_empty() {
        let mut ids: Vec<String> = child_ids.iter().cloned().collect(); ids.sort(); ids.join(", ")
    } else { candidates.join(", ") };
    let item = format!("{arrow}{where_}（可选：{choices}）");
    if !unresolved.contains(&item) { unresolved.push(item); }
    String::new()
}

fn group_members(grouped: &mut Vec<((String, String), Vec<Value>)>, key: (String, String), members: Vec<Value>) {
    if let Some((_, bucket)) = grouped.iter_mut().find(|(k, _)| *k == key) {
        bucket.extend(members);
    } else {
        grouped.push((key, members));
    }
}

pub struct UnfoldArgs {
    pub node: String,
    pub attach: HashMap<String, String>,
    pub scope: String,
}

pub fn unfold(project: &Project, args: &UnfoldArgs) -> Result<String, String> {
    let mut graph = project.graph.clone();
    let parent_path = resolve_path(&graph, &args.scope)?;
    let parent = get_at(&graph, &parent_path);
    let parent_is_root = parent_path.is_empty();
    let siblings = super_nodes(&parent, parent_is_root);
    let Some(node_index) = siblings.iter().position(|n| text(n, "id") == args.node) else {
        return Err(format!("节点 {} 不存在。", args.node));
    };
    let super_id = args.node.as_str();
    let sn = siblings[node_index].clone();
    if text(&sn, "status") != "super_node" {
        return Err(format!("节点 {} 不是超级节点，无需展开。", super_id));
    }
    let children = child_list(&sn).to_vec();
    if children.is_empty() { return Err(format!("超级节点 {} 没有子节点，无法展开。", super_id)); }
    let child_ids: HashSet<String> = children.iter().map(|c| text(c, "id").to_string()).collect();
    let bad: Vec<(String, String)> = args.attach.iter().filter(|(_, child)| !child_ids.contains(child.as_str())).map(|(k, v)| (k.clone(), v.clone())).collect();
    if !bad.is_empty() {
        let bad_text = bad.iter().map(|(k, v)| format!("{}: {}", k, v)).collect::<Vec<_>>().join(", ");
        let mut choices: Vec<String> = child_ids.iter().cloned().collect(); choices.sort();
        return Err(format!("attach 指定的子节点不在 {} 内：{{{bad_text}}}。可选子节点：{}。", super_id, choices.join(", ")));
    }
    let owner = owner_map(&children);
    let mut unresolved: Vec<String> = Vec::new();
    let mut grouped: Vec<((String, String), Vec<Value>)> = Vec::new();
    // 1. 父容器中连到 super_node 的边界边。
    for edge in super_edges(&parent, parent_is_root).iter().filter(|e| text(e, "from") == super_id || text(e, "to") == super_id) {
        let inbound = text(edge, "to") == super_id;
        let neighbour = if inbound { text(edge, "from") } else { text(edge, "to") };
        for mut member in edge_members(edge) {
            let (member_inbound, inner_end) = if owner.contains_key(text(&member, "to")) {
                (true, "to")
            } else if owner.contains_key(text(&member, "from")) {
                (false, "from")
            } else if text(&member, "to") == super_id {
                (true, "to")
            } else if text(&member, "from") == super_id {
                (false, "from")
            } else {
                (inbound, if inbound { "to" } else { "from" })
            };
            let child = match owner.get(text(&member, inner_end)).cloned() {
                Some(child) => child,
                None => {
                    let child = route_port(&sn, &args.attach, &child_ids, &mut unresolved, member_inbound, neighbour, "");
                    if child.is_empty() { continue; }
                    child
                }
            };
            member[inner_end] = json!(child);
            let key = if member_inbound { (neighbour.to_string(), child) } else { (child, neighbour.to_string()) };
            group_members(&mut grouped, key, vec![member]);
        }
    }
    // 2. 祖先容器 provenance 中直接点名 super_node 的 member。
    let mut edge_paths: Vec<Vec<usize>> = vec![parent_path.clone()];
    for end in (0..parent_path.len()).rev() { edge_paths.push(parent_path[..end].to_vec()); }
    edge_paths.dedup();
    let mut rewrites: Vec<(Vec<usize>, usize, Vec<Value>)> = Vec::new();
    for edge_path in &edge_paths {
        let holder = get_at(&graph, edge_path);
        let holder_id = holder.get("id").and_then(Value::as_str).unwrap_or("root");
        let where_ = format!("（{} 层连线的溯源）", holder_id);
        let holder_edges = super_edges(&holder, edge_path.is_empty());
        for (idx, edge) in holder_edges.iter().enumerate() {
            let members = edge.get("members").and_then(Value::as_array).cloned().unwrap_or_default();
            if !members.iter().any(|m| text(m, "from") == super_id || text(m, "to") == super_id) { continue; }
            let mut next_members = Vec::new();
            for mut member in members {
                if text(&member, "to") == super_id {
                    let child = route_port(&sn, &args.attach, &child_ids, &mut unresolved, true, text(&member, "from"), &where_);
                    member["to"] = json!(if child.is_empty() { super_id.to_string() } else { child });
                } else if text(&member, "from") == super_id {
                    let child = route_port(&sn, &args.attach, &child_ids, &mut unresolved, false, text(&member, "to"), &where_);
                    member["from"] = json!(if child.is_empty() { super_id.to_string() } else { child });
                }
                next_members.push(member);
            }
            rewrites.push((edge_path.clone(), idx, next_members));
        }
    }
    if !unresolved.is_empty() {
        return Err(format!("超级节点 {} 折叠期间新增了无法自动归位的连线：\n  - {}\nJIT 指令：向用户确认每条连线应接到哪个子节点，然后带上 attach={{外部节点ID: 子节点ID}} 重新调用 arch_unfold。", super_id, unresolved.join("\n  - ")));
    }
    // 3. 端口展开。
    let saved_ports = sn.get("parent_ports").and_then(Value::as_object).cloned().unwrap_or_default();
    // `owner` 是“任意后代 → sn 的直接子节点”映射。折叠加深后 saved_ports 里的 id
    // 可能已不是直接子节点，必须先映射回持有它的直接子节点。
    let current_children = |ids: &[String]| -> Vec<String> {
        let mut out = Vec::new();
        for id in ids {
            if let Some(child) = owner.get(id) {
                if !out.contains(child) { out.push(child.clone()); }
            }
        }
        out
    };
    let port_children = |key: &str| -> Vec<String> {
        let saved: Vec<String> = saved_ports.get(key).and_then(Value::as_array)
            .map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect())
            .unwrap_or_default();
        let current: Vec<String> = sn.get(key).and_then(Value::as_array)
            .map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect())
            .unwrap_or_default();
        let a = current_children(&saved);
        if !a.is_empty() { return a; }
        let b = current_children(&current);
        if !b.is_empty() { return b; }
        children.iter().map(|c| text(c, "id").to_string()).collect()
    };
    let expand_ids = |ids: &[String], key: &str| -> Vec<String> {
        let mut out = Vec::new();
        for id in ids {
            let parts = if id == super_id { port_children(key) } else { vec![id.clone()] };
            for part in parts { if !out.contains(&part) { out.push(part); } }
        }
        out
    };
    let mut port_updates: Vec<(Vec<usize>, String, Vec<String>)> = Vec::new();
    if !parent_is_root {
        for key in ["entry_children", "exit_children"] {
            let ids: Vec<String> = if let Some(values) = saved_ports.get(key) {
                values.as_array().map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect()).unwrap_or_default()
            } else {
                parent.get(key).and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect()).unwrap_or_default()
            };
            if !ids.is_empty() { port_updates.push((parent_path.clone(), key.to_string(), expand_ids(&ids, key))); }
        }
    }
    let mut holder_paths: Vec<Vec<usize>> = vec![parent_path.clone()];
    for end in (0..parent_path.len()).rev() { holder_paths.push(parent_path[..end].to_vec()); }
    holder_paths.dedup();
    for holder_path in &holder_paths {
        let holder = get_at(&graph, holder_path);
        if let Some(parent_ports) = holder.get("parent_ports").and_then(Value::as_object) {
            for (key, values) in parent_ports {
                let ids: Vec<String> = values.as_array().map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect()).unwrap_or_default();
                let expanded = expand_ids(&ids, key);
                if !expanded.is_empty() { port_updates.push((holder_path.clone(), key.clone(), expanded)); }
            }
        }
    }
    // 4. 应用。
    let mut restored: Vec<Value> = sn.get("inner_edges").and_then(Value::as_array).cloned().unwrap_or_default();
    for ((u, v), members) in &grouped { restored.push(edge_from_members(u, v, members)); }
    {
        let key_nodes = if parent_is_root { "nodes" } else { "children" };
        let key_edges = if parent_is_root { "edges" } else { "inner_edges" };
        mutate_at(&mut graph, &parent_path, |container| {
            let items = container.get(key_nodes).and_then(Value::as_array).cloned().unwrap_or_default();
            let mut next_nodes: Vec<Value> = items[..node_index].to_vec();
            next_nodes.extend(children.iter().cloned());
            next_nodes.extend(items[node_index + 1..].iter().cloned());
            container.as_object_mut().unwrap().insert(key_nodes.to_string(), Value::Array(next_nodes));
            let kept: Vec<Value> = container.get(key_edges).and_then(Value::as_array).cloned().unwrap_or_default()
                .into_iter().filter(|e| text(e, "from") != super_id && text(e, "to") != super_id).collect();
            container.as_object_mut().unwrap().insert(key_edges.to_string(), Value::Array(merge_bidirectional_pairs([kept, restored.clone()].concat())));
        });
    }
    for (path, idx, members) in rewrites {
        let key = if path.is_empty() { "edges" } else { "inner_edges" };
        mutate_at(&mut graph, &path, |container| {
            if let Some(edge) = container.get_mut(key).and_then(Value::as_array_mut).and_then(|items| items.get_mut(idx)) {
                edge["members"] = Value::Array(members);
            }
        });
    }
    for (path, key, ids) in port_updates {
        mutate_at(&mut graph, &path, |container| {
            let value = json!(ids);
            if key == "entry_children" || key == "exit_children" {
                container.as_object_mut().unwrap().insert(key, value);
            } else if let Some(map) = container.get_mut("parent_ports").and_then(Value::as_object_mut) {
                map.insert(key, value);
            }
        });
    }
    let step = graph.get("step").and_then(Value::as_i64).unwrap_or(0) + 1;
    graph["step"] = json!(step);
    invariants::enforce(&graph, &project.config, "")?;
    let rev = graph.get("rev").and_then(Value::as_i64).unwrap_or(0) + 1;
    graph["rev"] = json!(rev);
    let tag = format!("unfold-{}-s{:02}", super_id, step);
    state::write_json_atomic(&project.dir.join("graph.json"), &graph)?;
    shadow::commit(&project.dir, &tag, &format!("unfold {}", super_id))?;
    let project_after = Project { dir: project.dir.clone(), graph, records: project.records.clone(), config: project.config.clone() };
    Ok(format!("已展开超级节点 '{}'，恢复 {} 个子节点，快照 {}。\n\n{}", super_id, children.len(), tag, focus::focus_scoped(&project_after, None, &args.scope)))
}

/// 供其它命令复用的 scope 容器定位：不存在/非子系统时按 Python 文案报错。
pub fn resolve_scope_mut<'a>(graph: &'a mut Value, scope: &str) -> Result<&'a mut Value, String> {
    if scope.is_empty() { return Ok(graph); }
    fn find<'a>(nodes: &'a mut [Value], scope: &str) -> Result<Option<&'a mut Value>, String> {
        for node in nodes.iter_mut() {
            if text(node, "id") == scope {
                if text(node, "status") != "super_node" {
                    return Err(format!("节点 {} 不是子系统超级节点（当前状态：{}），不能作为作用域。", scope, text(node, "status")));
                }
                return Ok(Some(node));
            }
            if text(node, "status") == "super_node" {
                let children = node.get_mut("children").and_then(Value::as_array_mut).expect("children");
                if let Some(hit) = find(children, scope)? { return Ok(Some(hit)); }
            }
        }
        Ok(None)
    }
    let nodes = graph.get_mut("nodes").and_then(Value::as_array_mut).ok_or_else(|| "graph.nodes 缺失。".to_string())?;
    find(nodes, scope)?.ok_or_else(|| format!("子系统作用域 {} 不存在。", scope))
}

// ---------------------------------------------------------------------------
// patch：低层批处理（all or nothing）
// ---------------------------------------------------------------------------

const PATCH_OPS: [&str; 6] = ["add_node", "update_node", "remove_node", "add_edge", "update_edge", "remove_edge"];
const PATCH_STATUSES: [&str; 3] = ["hole", "solid", "fog"];
const PATCH_FIELDS: [&str; 6] = ["label", "spec", "status", "type", "stage", "role"];

fn patch_node_fields(fields: &Map<String, Value>, where_: &str) -> Result<Map<String, Value>, String> {
    let mut out = Map::new();
    for (key, value) in fields {
        if !PATCH_FIELDS.contains(&key.as_str()) {
            return Err(format!("{}：不允许通过 patch 修改字段 {}。可改字段：{}；子系统结构请用 fold / promote / unfold，实现文件用 commit-node / set-node-state。", where_, key, PATCH_FIELDS.join(" / ")));
        }
        out.insert(key.clone(), value.clone());
    }
    if let Some(status) = out.get("status").and_then(Value::as_str) {
        if !PATCH_STATUSES.contains(&status) {
            return Err(format!("{}：status 只能是 {}。", where_, PATCH_STATUSES.join(" / ")));
        }
    }
    if out.get("type").and_then(Value::as_str) == Some("super_node") {
        return Err(format!("{}：超级节点只能通过 arch_fold 折叠子图或 arch_promote 升级子系统生成，不能用 patch 指定类型。", where_));
    }
    if let Some(role) = out.get("role").and_then(Value::as_str) {
        if !["", "entry", "exit", "hub", "spoke"].contains(&role) {
            return Err(format!("{}：未知节点角色 {}。可选：entry / exit / hub / spoke。", where_, role));
        }
    }
    Ok(out)
}

fn patch_add_node(container: &mut Value, is_root: bool, op: &Map<String, Value>, where_: &str) -> Result<String, String> {
    let id = op.get("id").and_then(Value::as_str).unwrap_or("").trim().to_string();
    let label = op.get("label").and_then(Value::as_str).unwrap_or("");
    if id.is_empty() || label.is_empty() { return Err(format!("{}：add_node 需要 id 与 label。", where_)); }
    let fields: Map<String, Value> = op.iter().filter(|(k, _)| k.as_str() != "op" && k.as_str() != "id").map(|(k, v)| (k.clone(), v.clone())).collect();
    let fields = patch_node_fields(&fields, where_)?;
    let key = if is_root { "nodes" } else { "children" };
    let items = container.get_mut(key).and_then(Value::as_array_mut).ok_or_else(|| format!("容器缺少 {key}"))?;
    if items.iter().any(|n| text(n, "id") == id) { return Err(format!("{}：节点 {} 已存在。", where_, id)); }
    let mut node = Map::new();
    node.insert("id".into(), json!(id));
    node.insert("label".into(), json!(label));
    node.insert("status".into(), fields.get("status").cloned().unwrap_or(json!("hole")));
    node.insert("type".into(), fields.get("type").cloned().unwrap_or(json!("port")));
    node.insert("stage".into(), fields.get("stage").cloned().unwrap_or(json!("")));
    node.insert("spec".into(), fields.get("spec").cloned().unwrap_or(json!("")));
    node.insert("file_path".into(), json!(""));
    node.insert("last_tag".into(), json!(""));
    if let Some(role) = fields.get("role").and_then(Value::as_str).filter(|r| !r.is_empty()) { node.insert("role".into(), json!(role)); }
    let status = node["status"].as_str().unwrap_or("hole").to_string();
    items.push(Value::Object(node));
    Ok(format!("+ 节点 {} ({})", id, status))
}

fn patch_update_node(container: &mut Value, is_root: bool, op: &Map<String, Value>, where_: &str) -> Result<String, String> {
    let id = op.get("id").and_then(Value::as_str).unwrap_or("").to_string();
    let set = op.get("set").and_then(Value::as_object).cloned().unwrap_or_default();
    let fields = patch_node_fields(&set, where_)?;
    if fields.is_empty() { return Err(format!("{}：update_node 需要非空的 set。", where_)); }
    let key = if is_root { "nodes" } else { "children" };
    let items = container.get_mut(key).and_then(Value::as_array_mut).ok_or_else(|| format!("容器缺少 {key}"))?;
    let node = items.iter_mut().find(|n| text(n, "id") == id).ok_or_else(|| format!("{}：节点 {} 不存在。", where_, id))?;
    if text(node, "status") == "super_node" { return Err(format!("{}：{} 是子系统，patch 不修改子系统节点。", where_, id)); }
    for (k, v) in &fields {
        if k == "role" && v.as_str().unwrap_or("").is_empty() { node.as_object_mut().unwrap().remove("role"); }
        else { node[k] = v.clone(); }
    }
    let mut names: Vec<&str> = fields.keys().map(String::as_str).collect(); names.sort();
    Ok(format!("~ 节点 {}：{}", id, names.join(", ")))
}

fn patch_remove_node(container: &mut Value, is_root: bool, op: &Map<String, Value>, where_: &str) -> Result<String, String> {
    let id = op.get("id").and_then(Value::as_str).unwrap_or("").to_string();
    let nkey = if is_root { "nodes" } else { "children" };
    let ekey = if is_root { "edges" } else { "inner_edges" };
    let items_snapshot = container.get(nkey).and_then(Value::as_array).cloned().unwrap_or_default();
    let node = items_snapshot.iter().find(|n| text(n, "id") == id).ok_or_else(|| format!("{}：节点 {} 不存在。", where_, id))?;
    if text(node, "status") == "super_node" { return Err(format!("{}：{} 是子系统，请先 unfold 再删除其中的节点。", where_, id)); }
    let edges = container.get(ekey).and_then(Value::as_array).cloned().unwrap_or_default();
    let dropped = edges.iter().filter(|e| text(e, "from") == id || text(e, "to") == id).count();
    let remaining: Vec<Value> = edges.into_iter().filter(|e| text(e, "from") != id && text(e, "to") != id).collect();
    let kept_nodes: Vec<Value> = items_snapshot.into_iter().filter(|n| text(n, "id") != id).collect();
    container.as_object_mut().unwrap().insert(nkey.to_string(), Value::Array(kept_nodes));
    container.as_object_mut().unwrap().insert(ekey.to_string(), Value::Array(remaining));
    Ok(format!("- 节点 {}（连带 {} 条连线）", id, dropped))
}

fn patch_add_edge(container: &mut Value, is_root: bool, op: &Map<String, Value>, where_: &str) -> Result<String, String> {
    let key = if is_root { "edges" } else { "inner_edges" };
    let u = op.get("from").and_then(Value::as_str).unwrap_or("").to_string();
    let v = op.get("to").and_then(Value::as_str).unwrap_or("").to_string();
    if u == v { return Err(format!("{}：不支持自环。", where_)); }
    let kind = op.get("kind").and_then(Value::as_str).unwrap_or("primary");
    let kind = crate::ops::validate_edge_kind(kind)?;
    let nkey = if is_root { "nodes" } else { "children" };
    let items = container.get(nkey).and_then(Value::as_array).cloned().unwrap_or_default();
    for id in [&u, &v] { if !items.iter().any(|n| text(n, "id") == id.as_str()) { return Err(format!("{}：节点 {} 不存在。", where_, id)); } }
    let edges = container.get(key).and_then(Value::as_array).cloned().unwrap_or_default();
    let between: Vec<&Value> = edges.iter().filter(|e| (text(e, "from") == u && text(e, "to") == v) || (text(e, "from") == v && text(e, "to") == u)).collect();
    if between.iter().any(|e| edge_kind(e) == "bidirectional") { return Err(format!("{}：{} 与 {} 之间已有双向连线。", where_, u, v)); }
    if kind != "bidirectional" && between.iter().any(|e| text(e, "from") == u && text(e, "to") == v) { return Err(format!("{}：连线 {} -> {} 已存在。", where_, u, v)); }
    let mut edge = Map::new(); edge.insert("from".into(), json!(u)); edge.insert("to".into(), json!(v)); edge.insert("contract".into(), op.get("contract").cloned().unwrap_or(json!("TBD")));
    if kind != "primary" { edge.insert("kind".into(), json!(kind)); }
    let mut next = edges; next.push(Value::Object(edge));
    container.as_object_mut().unwrap().insert(key.to_string(), Value::Array(merge_bidirectional_pairs(next)));
    Ok(format!("+ 连线 {} -> {} ({})", u, v, kind))
}

fn patch_update_edge(container: &mut Value, is_root: bool, op: &Map<String, Value>, where_: &str) -> Result<String, String> {
    let key = if is_root { "edges" } else { "inner_edges" };
    let u = op.get("from").and_then(Value::as_str).unwrap_or("").to_string();
    let v = op.get("to").and_then(Value::as_str).unwrap_or("").to_string();
    let edges = container.get(key).and_then(Value::as_array).cloned().unwrap_or_default();
    let idx = edges.iter().position(|e| (text(e, "from") == u && text(e, "to") == v) || (edge_kind(e) == "bidirectional" && text(e, "from") == v && text(e, "to") == u))
        .ok_or_else(|| format!("{}：连线 {} -> {} 不存在。", where_, u, v))?;
    let new_kind = op.get("kind").and_then(Value::as_str).unwrap_or("");
    if !op.contains_key("contract") && new_kind.is_empty() { return Err(format!("{}：update_edge 需要 contract 或 kind。", where_)); }
    let kind = if new_kind.is_empty() { String::new() } else { crate::ops::validate_edge_kind(new_kind)? };
    let mut edge = edges[idx].clone();
    let contract = op.get("contract").cloned().unwrap_or_else(|| edge.get("contract").cloned().unwrap_or(json!("TBD")));
    edge["contract"] = contract;
    if !kind.is_empty() {
        if kind == "primary" { edge.as_object_mut().unwrap().remove("kind"); } else { edge["kind"] = json!(kind); }
        if let Some(members) = edge.get_mut("members").and_then(Value::as_array_mut) {
            for m in members { if kind == "primary" { m.as_object_mut().unwrap().remove("kind"); } else { m["kind"] = json!(kind); } }
        }
    }
    let mut next = edges; next[idx] = edge;
    container.as_object_mut().unwrap().insert(key.to_string(), Value::Array(merge_bidirectional_pairs(next)));
    Ok(format!("~ 连线 {} -> {}", u, v))
}

fn patch_remove_edge(container: &mut Value, is_root: bool, op: &Map<String, Value>, where_: &str) -> Result<String, String> {
    let key = if is_root { "edges" } else { "inner_edges" };
    let u = op.get("from").and_then(Value::as_str).unwrap_or("").to_string();
    let v = op.get("to").and_then(Value::as_str).unwrap_or("").to_string();
    let edges = container.get(key).and_then(Value::as_array).cloned().unwrap_or_default();
    let idx = edges.iter().position(|e| text(e, "from") == u && text(e, "to") == v).ok_or_else(|| format!("{}：连线 {} -> {} 不存在。", where_, u, v))?;
    let mut next = edges; next.remove(idx);
    container.as_object_mut().unwrap().insert(key.to_string(), Value::Array(next));
    Ok(format!("- 连线 {} -> {}", u, v))
}

fn orphan_scope_report(project: &Project, removed: &[String]) -> String {
    let gone: HashSet<&str> = removed.iter().map(String::as_str).filter(|s| !s.is_empty()).collect();
    if gone.is_empty() { return String::new(); }
    let Some(records) = project.records.as_ref() else { return String::new(); };
    let mut hits = Vec::new();
    for (bucket, label) in [("facts", "事实"), ("open_items", "待办项")] {
        for item in records.get(bucket).and_then(Value::as_array).into_iter().flatten() {
            let stale: Vec<String> = item.get("scope").and_then(Value::as_array).into_iter().flatten()
                .filter_map(Value::as_str).filter(|s| gone.contains(s)).map(str::to_string).collect();
            if !stale.is_empty() {
                hits.push(format!("{}（{}，作用域 {}）", text(item, "id"), label, stale.join(", ")));
            }
        }
    }
    if hits.is_empty() { return String::new(); }
    format!("\n\n注意：以下记录的作用域仍指向已删除的节点，它们不会再出现在任何 focus 里：\n  - {}\n  用 arch rescope --id <记录ID> --scope <新作用域> 修正；已过时的旧结论用 arch verify --supersedes 取代。", hits.join("\n  - "))
}

pub struct PatchArgs { pub ops: Value, pub scope: String }

pub fn patch(project: &Project, args: &PatchArgs) -> Result<String, String> {
    let ops: Vec<Value> = match &args.ops {
        Value::String(s) => serde_json::from_str(s).map_err(|e| format!("patch 操作不是合法 JSON：{e}"))?,
        Value::Array(items) => items.clone(),
        Value::Object(map) => {
            if let Some(items) = map.get("ops").and_then(Value::as_array) { items.clone() } else { vec![args.ops.clone()] }
        }
        _ => Vec::new(),
    };
    if ops.is_empty() { return Err("patch 需要非空的操作列表。".to_string()); }
    for (i, op) in ops.iter().enumerate() {
        let obj = op.as_object();
        let name = obj.and_then(|o| o.get("op")).and_then(Value::as_str).unwrap_or("");
        if obj.is_none() || !PATCH_OPS.contains(&name) {
            return Err(format!("第 {} 个操作无效：{}。op 只能是 {}。", i + 1, op.to_string().chars().take(120).collect::<String>(), PATCH_OPS.join(" / ")));
        }
    }
    let mut graph = project.graph.clone();
    let is_root = args.scope.is_empty();
    let mut lines = Vec::new();
    let feedback_ok = project.config_bool("allow_feedback", true);
    for (i, op) in ops.iter().enumerate() {
        let obj = op.as_object().unwrap();
        let name = obj.get("op").and_then(Value::as_str).unwrap_or("");
        let where_ = format!("第 {} 个操作 ({})", i + 1, name);
        if obj.get("kind").and_then(Value::as_str) == Some("feedback") && !feedback_ok {
            return Err(format!("{}：当前项目 preset 禁止回流边 (allow_feedback=false)。", where_));
        }
        let container = resolve_scope_mut(&mut graph, &args.scope)?;
        let line = match name {
            "add_node" => patch_add_node(container, is_root, obj, &where_)?,
            "update_node" => patch_update_node(container, is_root, obj, &where_)?,
            "remove_node" => patch_remove_node(container, is_root, obj, &where_)?,
            "add_edge" => patch_add_edge(container, is_root, obj, &where_)?,
            "update_edge" => patch_update_edge(container, is_root, obj, &where_)?,
            "remove_edge" => patch_remove_edge(container, is_root, obj, &where_)?,
            _ => unreachable!(),
        };
        lines.push(line);
    }
    let step = graph.get("step").and_then(Value::as_i64).unwrap_or(0) + 1;
    graph["step"] = json!(step);
    // patch 始终 strict：即使 ARCH_INVARIANTS=warn 也不能写坏结构。
    invariants::enforce(&graph, &project.config, "strict")?;
    let rev = graph.get("rev").and_then(Value::as_i64).unwrap_or(0) + 1;
    graph["rev"] = json!(rev);
    let tag = format!("patch-s{:02}", step);
    state::write_json_atomic(&project.dir.join("graph.json"), &graph)?;
    let msg = format!("patch {} ops{}", ops.len(), if args.scope.is_empty() { String::new() } else { format!(" in {}", args.scope) });
    shadow::commit(&project.dir, &tag, &msg)?;
    let project_after = Project { dir: project.dir.clone(), graph, records: project.records.clone(), config: project.config.clone() };
    let removed: Vec<String> = ops.iter().filter(|o| o.get("op").and_then(Value::as_str) == Some("remove_node"))
        .filter_map(|o| o.get("id").and_then(Value::as_str).map(str::to_string)).collect();
    let prefix = if args.scope.is_empty() { "顶层".to_string() } else { format!("子系统 {}", args.scope) };
    Ok(format!("已在{}应用 {} 个底层操作，快照 {}：\n  {}{}\n\n{}", prefix, ops.len(), tag, lines.join("\n  "), orphan_scope_report(&project_after, &removed), focus::focus_scoped(&project_after, None, &args.scope)))
}
