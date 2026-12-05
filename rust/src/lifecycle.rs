//! 节点生命周期命令：`deactivate` / `activate` / `commit-node` / `reset-node` /
//! `apply-receipt` / `sync-manual`。
//!
//! 逐条对齐 `scripts/arch_engine/graph_ops.py` 的同名 `op_*` 函数（含输出文案）。
//! 写状态顺序与 Python 的 `GraphTx` 一致：
//! step+1 → `invariants::enforce` → rev+1 →（可选旁路文件）→ graph.json → 影子快照。
//!
//! 共享模块只读不改；容器/边的内核原语（`_edge_members`、`_edge_from_members`、
//! `_merge_bidirectional_pairs`、`covers`、`add_flows`、`wire_inserted`）在这里
//! 按 Python 逐行复刻，保持在模块内。

use crate::model::{self, Project};
use crate::{focus, invariants, records, shadow, state};
use serde_json::{json, Value};
use std::path::{Component, Path, PathBuf};

/// 对齐 `common.MAX_ACTIVE_HOLES`。
const MAX_ACTIVE_HOLES: i64 = 4;

// ---------------------------------------------------------------------------
// 读值小工具
// ---------------------------------------------------------------------------

fn text<'a>(v: &'a Value, key: &str) -> &'a str {
    v.get(key).and_then(Value::as_str).unwrap_or("")
}

fn truthy(v: &Value, key: &str) -> bool {
    !text(v, key).is_empty()
}

fn edge_kind(edge: &Value) -> &str {
    match text(edge, "kind") {
        "feedback" => "feedback",
        "bidirectional" => "bidirectional",
        _ => "primary",
    }
}

/// 对齐 `_is_feedback`。
fn is_feedback(edge: &Value) -> bool {
    edge_kind(edge) == "feedback"
}

/// 对齐 `_edge_members`：折叠时记下的原始流向，契约被改过则以边上的为准。
fn edge_members(edge: &Value) -> Vec<Value> {
    let stored = edge
        .get("members")
        .and_then(Value::as_array)
        .filter(|items| !items.is_empty());
    if let Some(items) = stored {
        let auto = edge.get("auto_contract").and_then(Value::as_str);
        let current = edge.get("contract").and_then(Value::as_str);
        if let (Some(auto), Some(current)) = (auto, current) {
            if current != auto {
                return items
                    .iter()
                    .map(|m| {
                        let mut copy = m.clone();
                        copy["contract"] = json!(current);
                        copy
                    })
                    .collect();
            }
        }
        return items.clone();
    }
    let mut item = json!({
        "from": text(edge, "from"),
        "to": text(edge, "to"),
        "contract": edge.get("contract").cloned().unwrap_or_else(|| json!("")),
    });
    let kind = edge_kind(edge);
    if kind != "primary" {
        item["kind"] = json!(kind);
    }
    vec![item]
}

/// 对齐 `_plain_edge`。
fn plain_edge(u: &str, v: &str, contract: &str, kind: &str) -> Value {
    let mut edge = json!({ "from": u, "to": v, "contract": contract });
    if !kind.is_empty() && kind != "primary" {
        edge["kind"] = json!(kind);
    }
    edge
}

/// 对齐 `_merge_contracts`。
fn merge_contracts(contracts: &[String]) -> String {
    let mut unique: Vec<String> = Vec::new();
    for item in contracts {
        if !item.is_empty() && !unique.contains(item) {
            unique.push(item.clone());
        }
    }
    if unique.is_empty() {
        "TBD".to_string()
    } else {
        unique.join(" | ")
    }
}

/// 对齐 `_edge_from_members`。
fn edge_from_members(u: &str, v: &str, members: &[Value]) -> Value {
    if members.len() == 1
        && text(&members[0], "from") == u
        && text(&members[0], "to") == v
    {
        let only = &members[0];
        let mut out = json!({
            "from": u,
            "to": v,
            "contract": only.get("contract").cloned().unwrap_or_else(|| json!("")),
        });
        let kind = edge_kind(only);
        if kind != "primary" {
            out["kind"] = json!(kind);
        }
        return out;
    }
    let contracts: Vec<String> = members
        .iter()
        .map(|m| text(m, "contract").to_string())
        .collect();
    let contract = merge_contracts(&contracts);
    let mut out = json!({
        "from": u,
        "to": v,
        "contract": contract,
        "auto_contract": contract,
        "members": Value::Array(members.to_vec()),
    });
    let has_bidirectional = members.iter().any(|m| edge_kind(m) == "bidirectional");
    if has_bidirectional {
        out["kind"] = json!("bidirectional");
    } else {
        let mut kinds: Vec<&str> = Vec::new();
        for m in members {
            let k = edge_kind(m);
            if !kinds.contains(&k) {
                kinds.push(k);
            }
        }
        if kinds.len() == 1 && kinds[0] != "primary" {
            out["kind"] = json!(kinds[0]);
        }
    }
    out
}

/// 对齐 `_covers`。
fn covers(edges: &[Value], u: &str, v: &str) -> bool {
    edges.iter().any(|e| {
        (text(e, "from") == u && text(e, "to") == v)
            || (text(e, "from") == v && text(e, "to") == u && edge_kind(e) == "bidirectional")
    })
}

/// 对齐 `_merge_bidirectional_pairs`：同一对节点只要有双向边就只留一条。
fn merge_bidirectional_pairs(edges: Vec<Value>) -> Vec<Value> {
    if edges.len() < 2 {
        return edges;
    }
    let pair_key = |e: &Value| -> (String, String) {
        let a = text(e, "from").to_string();
        let b = text(e, "to").to_string();
        if a <= b {
            (a, b)
        } else {
            (b, a)
        }
    };
    let mut groups: Vec<((String, String), Vec<usize>)> = Vec::new();
    for (idx, edge) in edges.iter().enumerate() {
        let key = pair_key(edge);
        match groups.iter_mut().find(|(k, _)| *k == key) {
            Some((_, bucket)) => bucket.push(idx),
            None => groups.push((key, vec![idx])),
        }
    }
    let mut replace: Vec<(usize, Value)> = Vec::new();
    let mut dropped: Vec<usize> = Vec::new();
    for (_, idxs) in groups.iter() {
        if idxs.len() < 2 {
            continue;
        }
        let bidir: Vec<usize> = idxs
            .iter()
            .copied()
            .filter(|&i| edge_kind(&edges[i]) == "bidirectional")
            .collect();
        if bidir.is_empty() {
            continue;
        }
        let anchor = &edges[bidir[0]];
        let mut members: Vec<Value> = Vec::new();
        let mut seen: Vec<(String, String, String)> = Vec::new();
        for &i in idxs {
            for m in edge_members(&edges[i]) {
                let key = (
                    text(&m, "from").to_string(),
                    text(&m, "to").to_string(),
                    edge_kind(&m).to_string(),
                );
                if !seen.contains(&key) {
                    seen.push(key);
                    members.push(m);
                }
            }
        }
        replace.push((
            bidir[0],
            edge_from_members(text(anchor, "from"), text(anchor, "to"), &members),
        ));
        for &i in idxs {
            if i != bidir[0] {
                dropped.push(i);
            }
        }
    }
    if replace.is_empty() {
        return edges;
    }
    edges
        .into_iter()
        .enumerate()
        .filter(|(i, _)| !dropped.contains(i))
        .map(|(i, edge)| match replace.iter().find(|(j, _)| *j == i) {
            Some((_, merged)) => merged.clone(),
            None => edge,
        })
        .collect()
}

// ---------------------------------------------------------------------------
// 容器访问（根容器或某个 super_node 的体内）
// ---------------------------------------------------------------------------

fn nodes_key(scope: &str) -> &'static str {
    if scope.is_empty() {
        "nodes"
    } else {
        "children"
    }
}

fn edges_key(scope: &str) -> &'static str {
    if scope.is_empty() {
        "edges"
    } else {
        "inner_edges"
    }
}

/// 取容器（`scope` 为空即根图）。对齐 `_resolve_container` 的节点定位部分。
fn resolve<'a>(graph: &'a mut Value, scope: &str) -> Result<&'a mut Value, String> {
    if scope.is_empty() {
        return Ok(graph);
    }
    fn find<'a>(nodes: &'a mut [Value], scope: &str) -> Option<&'a mut Value> {
        for node in nodes.iter_mut() {
            if text(node, "id") == scope {
                return Some(node);
            }
            if let Some(children) = node.get_mut("children").and_then(Value::as_array_mut) {
                if let Some(hit) = find(children, scope) {
                    return Some(hit);
                }
            }
        }
        None
    }
    let nodes = graph
        .get_mut("nodes")
        .and_then(Value::as_array_mut)
        .ok_or_else(|| "graph.nodes 缺失。".to_string())?;
    find(nodes, scope).ok_or_else(|| format!("子系统 '{scope}' 不存在。"))
}

fn container_nodes<'a>(container: &'a Value, scope: &str) -> &'a [Value] {
    container
        .get(nodes_key(scope))
        .and_then(Value::as_array)
        .map(|items| items.as_slice())
        .unwrap_or(&[])
}

fn container_edges<'a>(container: &'a Value, scope: &str) -> &'a [Value] {
    container
        .get(edges_key(scope))
        .and_then(Value::as_array)
        .map(|items| items.as_slice())
        .unwrap_or(&[])
}

/// 对齐 `Container.set_edges`（写回时合并双向对）。
fn set_container_edges(container: &mut Value, scope: &str, edges: Vec<Value>) {
    if let Some(map) = container.as_object_mut() {
        map.insert(
            edges_key(scope).to_string(),
            Value::Array(merge_bidirectional_pairs(edges)),
        );
    }
}

/// 对齐 `Container.get`：找不到就报错；`allow_super=false` 时拒绝子系统节点。
fn find_node(
    container: &Value,
    scope: &str,
    node_id: &str,
    allow_super: bool,
) -> Result<Value, String> {
    let node = container_nodes(container, scope)
        .iter()
        .find(|n| text(n, "id") == node_id)
        .ok_or_else(|| format!("节点 '{node_id}' 不存在。"))?;
    if !allow_super && text(node, "status") == "super_node" {
        return Err(format!(
            "'{node_id}' 是子系统，请先用 unfold 展开后再对它调用该命令。"
        ));
    }
    Ok(node.clone())
}

fn node_mut<'a>(
    container: &'a mut Value,
    scope: &str,
    node_id: &str,
) -> Result<&'a mut Value, String> {
    let key = nodes_key(scope);
    let nodes = container
        .get_mut(key)
        .and_then(Value::as_array_mut)
        .ok_or_else(|| format!("{key} 缺失。"))?;
    nodes
        .iter_mut()
        .find(|n| text(n, "id") == node_id)
        .ok_or_else(|| format!("节点 '{node_id}' 不存在。"))
}

fn all_ids(graph: &Value) -> Vec<String> {
    fn walk(nodes: &[Value], out: &mut Vec<String>) {
        for node in nodes {
            out.push(text(node, "id").to_string());
            if let Some(children) = node.get("children").and_then(Value::as_array) {
                walk(children, out);
            }
        }
    }
    let mut out = Vec::new();
    if let Some(nodes) = graph.get("nodes").and_then(Value::as_array) {
        walk(nodes, &mut out);
    }
    out
}

fn subtree_ids(container: &Value, scope: &str, node_id: &str) -> Vec<String> {
    fn walk(node: &Value, out: &mut Vec<String>) {
        out.push(text(node, "id").to_string());
        if let Some(children) = node.get("children").and_then(Value::as_array) {
            for child in children {
                walk(child, out);
            }
        }
    }
    let mut out = Vec::new();
    match container_nodes(container, scope)
        .iter()
        .find(|n| text(n, "id") == node_id)
    {
        Some(node) => walk(node, &mut out),
        None => out.push(node_id.to_string()),
    }
    out
}

/// 对齐 `_container_topology`。
fn container_topology(container: &Value) -> &str {
    match text(container, "topology") {
        "star" => "star",
        "pipeline" => "pipeline",
        "layered" => "layered",
        _ => "pipeline",
    }
}

/// 对齐 `_star_hub_id`：显式 role=hub 优先，否则按活跃度数。
fn star_hub_id(container: &Value, scope: &str) -> Option<String> {
    let active: Vec<&Value> = container_nodes(container, scope)
        .iter()
        .filter(|n| text(n, "status") != "fog")
        .collect();
    if active.is_empty() {
        return None;
    }
    if let Some(hub) = active.iter().find(|n| text(n, "role") == "hub") {
        return Some(text(hub, "id").to_string());
    }
    let ids: Vec<&str> = active.iter().map(|n| text(n, "id")).collect();
    let mut degree: Vec<i64> = vec![0; ids.len()];
    for edge in container_edges(container, scope) {
        for end in [text(edge, "from"), text(edge, "to")] {
            if let Some(idx) = ids.iter().position(|id| *id == end) {
                degree[idx] += 1;
            }
        }
    }
    let mut best = 0usize;
    for idx in 1..ids.len() {
        if degree[idx] > degree[best] {
            best = idx;
        }
    }
    Some(ids[best].to_string())
}

/// 对齐 `GraphTx.replace_node_refs`：连线端点、来源成员与端口都指向新 id。
fn replace_node_refs(graph: &mut Value, old_id: &str, new_id: &str) {
    fn swap_scalar(value: &mut Value, old_id: &str, new_id: &str) {
        if value.as_str() == Some(old_id) {
            *value = json!(new_id);
        }
    }
    fn swap_object_field(map: &mut serde_json::Map<String, Value>, key: &str, old_id: &str, new_id: &str) {
        if map.get(key).and_then(Value::as_str) == Some(old_id) {
            map.insert(key.to_string(), json!(new_id));
        }
    }
    fn walk(container: &mut Value, is_root: bool, old_id: &str, new_id: &str) {
        let edge_key = if is_root { "edges" } else { "inner_edges" };
        let node_key = if is_root { "nodes" } else { "children" };
        if let Some(edges) = container.get_mut(edge_key).and_then(Value::as_array_mut) {
            for edge in edges.iter_mut() {
                let Some(map) = edge.as_object_mut() else { continue };
                swap_object_field(map, "from", old_id, new_id);
                swap_object_field(map, "to", old_id, new_id);
                if let Some(members) = map.get_mut("members").and_then(Value::as_array_mut) {
                    for member in members.iter_mut() {
                        if let Some(mm) = member.as_object_mut() {
                            swap_object_field(mm, "from", old_id, new_id);
                            swap_object_field(mm, "to", old_id, new_id);
                        }
                    }
                }
            }
        }
        for key in ["entry_children", "exit_children"] {
            if let Some(list) = container.get_mut(key).and_then(Value::as_array_mut) {
                for item in list.iter_mut() {
                    swap_scalar(item, old_id, new_id);
                }
            }
        }
        if let Some(ports) = container.get_mut("parent_ports").and_then(Value::as_object_mut) {
            for (_, list) in ports.iter_mut() {
                if let Some(items) = list.as_array_mut() {
                    for item in items.iter_mut() {
                        swap_scalar(item, old_id, new_id);
                    }
                }
            }
        }
        if let Some(nodes) = container.get_mut(node_key).and_then(Value::as_array_mut) {
            for node in nodes.iter_mut() {
                if text(node, "status") == "super_node" {
                    walk(node, false, old_id, new_id);
                }
            }
        }
    }
    walk(graph, true, old_id, new_id);
}

// ---------------------------------------------------------------------------
// 边列表操作
// ---------------------------------------------------------------------------

/// 对齐 `Container.link`。
fn link(container: &mut Value, scope: &str, u: &str, v: &str, contract: &str, kind: &str) -> bool {
    if covers(container_edges(container, scope), u, v) {
        return false;
    }
    let mut edges = container_edges(container, scope).to_vec();
    edges.push(plain_edge(u, v, contract, kind));
    set_container_edges(container, scope, edges);
    true
}

/// 对齐 `Container.add_flows`：把原始流向记到 u->v 这条边上，没有就建一条。
fn add_flows(container: &mut Value, scope: &str, u: &str, v: &str, flows: Vec<Value>) -> bool {
    let edges = container_edges(container, scope).to_vec();
    let position = edges
        .iter()
        .position(|e| text(e, "from") == u && text(e, "to") == v);
    let Some(idx) = position else {
        let mut next = edges;
        next.push(edge_from_members(u, v, &flows));
        set_container_edges(container, scope, next);
        return true;
    };
    let existing = &edges[idx];
    let known: Vec<(String, String)> = edge_members(existing)
        .iter()
        .map(|m| (text(m, "from").to_string(), text(m, "to").to_string()))
        .collect();
    let extra: Vec<Value> = flows
        .into_iter()
        .filter(|m| {
            !known.contains(&(text(m, "from").to_string(), text(m, "to").to_string()))
        })
        .collect();
    if extra.is_empty() {
        return false;
    }
    let mut members = edge_members(existing);
    members.extend(extra);
    let merged = edge_from_members(u, v, &members);
    let mut next = edges;
    next[idx] = merged;
    set_container_edges(container, scope, next);
    false
}

/// 对齐 `Container.wire_inserted`：把节点插到 after 与 before 之间。
fn wire_inserted(
    container: &mut Value,
    scope: &str,
    node_id: &str,
    after_node: &str,
    before_node: &str,
    contract: &str,
    edge_kind_arg: &str,
) -> Result<(), String> {
    if node_id == after_node || node_id == before_node {
        return Err(format!(
            "节点 '{node_id}' 不能接在自己前后（会形成自环）。\nJIT 指令：--after / --before 应指向其他已有节点。"
        ));
    }
    if !after_node.is_empty() && after_node == before_node {
        return Err(format!(
            "--after 与 --before 不能是同一个节点 '{after_node}'（会形成 {after_node} -> {node_id} -> {after_node} 的往返）。\nJIT 指令：挂成旁支只给 --after；需要双向交互时先只给 --after，再用 connect --kind bidirectional。"
        ));
    }
    for reference in [after_node, before_node] {
        if !reference.is_empty() {
            find_node(container, scope, reference, true)?;
        }
    }

    let edges = container_edges(container, scope).to_vec();
    let default_kind = if edge_kind_arg.is_empty() {
        "primary"
    } else {
        edge_kind_arg
    };

    if after_node.is_empty() || before_node.is_empty() {
        if !after_node.is_empty() {
            link(container, scope, after_node, node_id, contract, default_kind);
        } else if !before_node.is_empty() {
            link(container, scope, node_id, before_node, contract, default_kind);
        }
        return Ok(());
    }

    let is_split = |e: &Value| -> bool {
        (text(e, "from") == after_node && text(e, "to") == before_node)
            || (text(e, "from") == before_node
                && text(e, "to") == after_node
                && edge_kind(e) == "bidirectional")
    };
    let old: Vec<Value> = edges.iter().filter(|e| is_split(e)).cloned().collect();
    let mut kept: Vec<Value> = edges.iter().filter(|e| !is_split(e)).cloned().collect();

    if old.is_empty() {
        for (u, v) in [(after_node, node_id), (node_id, before_node)] {
            if !covers(&kept, u, v) {
                kept.push(plain_edge(u, v, contract, default_kind));
            }
        }
        set_container_edges(container, scope, kept);
        return Ok(());
    }

    let after_ids = subtree_ids(container, scope, after_node);
    let inherit_contract = contract.trim() == "TBD";
    // (pair, [(u, v, kind, contract)])，同 key 先到先得。
    let mut halves: Vec<((String, String), Vec<(String, String, String, String)>)> = Vec::new();
    for original in &old {
        for member in edge_members(original) {
            let member_kind = edge_kind(&member).to_string();
            let mut from = text(&member, "from").to_string();
            let mut to = text(&member, "to").to_string();
            let mut forward = after_ids.contains(&from);
            if !forward && member_kind == "bidirectional" {
                std::mem::swap(&mut from, &mut to);
                forward = true;
            }
            let k1 = if !edge_kind_arg.is_empty() {
                edge_kind_arg.to_string()
            } else if member_kind == "feedback" {
                "primary".to_string()
            } else {
                member_kind.clone()
            };
            let k2 = if !edge_kind_arg.is_empty() {
                edge_kind_arg.to_string()
            } else {
                member_kind.clone()
            };
            let mut chosen = if inherit_contract {
                text(&member, "contract").to_string()
            } else {
                contract.to_string()
            };
            if chosen.is_empty() {
                chosen = "TBD".to_string();
            }
            let (first_pair, second_pair) = if forward {
                (
                    (after_node.to_string(), node_id.to_string()),
                    (node_id.to_string(), before_node.to_string()),
                )
            } else {
                (
                    (before_node.to_string(), node_id.to_string()),
                    (node_id.to_string(), after_node.to_string()),
                )
            };
            let entries = [
                (first_pair, from, node_id.to_string(), k1),
                (second_pair, node_id.to_string(), to, k2),
            ];
            for (pair, u, v, kind) in entries {
                let bucket = match halves.iter_mut().find(|(p, _)| *p == pair) {
                    Some((_, bucket)) => bucket,
                    None => {
                        halves.push((pair, Vec::new()));
                        &mut halves.last_mut().unwrap().1
                    }
                };
                if !bucket
                    .iter()
                    .any(|(bu, bv, bk, _)| *bu == u && *bv == v && *bk == kind)
                {
                    bucket.push((u, v, kind, chosen.clone()));
                }
            }
        }
    }
    for ((u, v), bucket) in halves {
        if covers(&kept, &u, &v) {
            continue;
        }
        let members: Vec<Value> = bucket
            .iter()
            .map(|(a, b, k, contract_value)| plain_edge(a, b, contract_value, k))
            .collect();
        kept.push(edge_from_members(&u, &v, &members));
    }
    set_container_edges(container, scope, kept);
    Ok(())
}

// ---------------------------------------------------------------------------
// 提交
// ---------------------------------------------------------------------------

fn step_next(graph: &Value) -> i64 {
    graph.get("step").and_then(Value::as_i64).unwrap_or(0) + 1
}

fn config_i64(config: &Value, key: &str, default: i64) -> i64 {
    config
        .get(key)
        .and_then(Value::as_i64)
        .unwrap_or(default)
}

fn config_bool(config: &Value, key: &str, default: bool) -> bool {
    config.get(key).and_then(Value::as_bool).unwrap_or(default)
}

/// 对齐 `GraphTx.commit`：校验 →（可选旁路写入）→ 图落盘 → 影子快照。
fn commit(
    state_dir: &Path,
    graph: &mut Value,
    config: &Value,
    tag: &str,
    message: &str,
    before_write: Option<&dyn Fn() -> Result<(), String>>,
) -> Result<(), String> {
    let step = step_next(graph);
    graph["step"] = json!(step);
    invariants::enforce(graph, config, "")?;
    let rev = graph.get("rev").and_then(Value::as_i64).unwrap_or(0) + 1;
    graph["rev"] = json!(rev);
    if let Some(callback) = before_write {
        callback()?;
    }
    state::write_json_atomic(&state_dir.join("graph.json"), graph)?;
    shadow::commit(state_dir, tag, message)?;
    Ok(())
}

fn project_with(project: &Project, graph: &Value) -> Project {
    Project {
        dir: project.dir.clone(),
        graph: graph.clone(),
        records: project.records.clone(),
        config: project.config.clone(),
    }
}

fn focus_text(project: &Project, graph: &Value, node: Option<&str>) -> String {
    // Python 的 `op_focus` 每次都重新读 records；reset / receipt 先落盘再渲染，
    // 若继续用调用方传入的 Project.records，新墓志/事实不会出现在 focus 段。
    let mut current = project_with(project, graph);
    let records_path = current.dir.join("records.json");
    current.records = if records_path.is_file() {
        state::read_json(&records_path).ok()
    } else {
        None
    };
    focus::focus(&current, node)
}

fn head(text_value: &str, limit: usize) -> String {
    text_value.chars().take(limit).collect()
}

// ---------------------------------------------------------------------------
// deactivate
// ---------------------------------------------------------------------------

pub struct DeactivateArgs {
    pub node: String,
    pub reason: String,
    pub bypass_contract: String,
    pub scope: String,
}

pub fn deactivate(project: &Project, args: &DeactivateArgs) -> Result<String, String> {
    let config = project.config.clone();
    let mut graph = project.graph.clone();
    let node_id = args.node.as_str();
    let known_ids = all_ids(&graph);

    let mut slot_reasons: Vec<String> = Vec::new();
    let mut bridged_edges: Vec<String> = Vec::new();
    let mut bidir_edges: Vec<Value> = Vec::new();
    let mut slot_id: Option<String> = None;
    let mut hole_warning = String::new();
    let old_status: String;
    let mut early_return: Option<String> = None;

    {
        let container = resolve(&mut graph, &args.scope)?;
        let nodes = container_nodes(container, &args.scope);
        let index = nodes
            .iter()
            .position(|n| text(n, "id") == node_id)
            .ok_or_else(|| format!("节点 '{node_id}' 不存在。"))?;
        let (status, label, node_type, spec, stage, role) = {
            let node = &nodes[index];
            if text(node, "status") == "super_node" {
                return Err(format!(
                    "'{node_id}' 是子系统，请先用 unfold 展开后再对它调用该命令。"
                ));
            }
            (
                text(node, "status").to_string(),
                text(node, "label").to_string(),
                text(node, "type").to_string(),
                text(node, "spec").to_string(),
                text(node, "stage").to_string(),
                text(node, "role").to_string(),
            )
        };
        old_status = status.clone();

        let edges = container_edges(container, &args.scope).to_vec();
        let incoming: Vec<Value> = edges
            .iter()
            .filter(|e| text(e, "to") == node_id && edge_kind(e) != "bidirectional")
            .cloned()
            .collect();
        let outgoing: Vec<Value> = edges
            .iter()
            .filter(|e| text(e, "from") == node_id && edge_kind(e) != "bidirectional")
            .cloned()
            .collect();
        bidir_edges = edges
            .iter()
            .filter(|e| {
                edge_kind(e) == "bidirectional"
                    && (text(e, "from") == node_id || text(e, "to") == node_id)
            })
            .cloned()
            .collect();

        if status == "fog" {
            early_return = Some(format!(
                "节点 '{node_id}' 已经在迷雾区 (fog) 中。\n\n{}",
                focus_text(project, &graph, None)
            ));
        } else {
            let bridge_pairs: Vec<(Value, Value)> = incoming
                .iter()
                .flat_map(|inc| {
                    outgoing
                        .iter()
                        .filter(move |out| text(inc, "from") != text(out, "to"))
                        .map(move |out| (inc.clone(), out.clone()))
                })
                .collect();
            let bridge_limit = config_i64(&config, "auto_bridge_limit", 4);
            let is_hub = role == "hub"
                || (container_topology(container) == "star"
                    && star_hub_id(container, &args.scope).as_deref() == Some(node_id));
            if is_hub && (!bridge_pairs.is_empty() || bidir_edges.len() >= 2) {
                slot_reasons.push("它是星形中枢，缝合会把外围节点两两连成网状".to_string());
            }
            if bidir_edges.len() >= 2 {
                slot_reasons.push(format!(
                    "它有 {} 条双向连线，双向边无法自动缝合",
                    bidir_edges.len()
                ));
            }
            if bridge_pairs.len() as i64 > bridge_limit {
                slot_reasons.push(format!(
                    "需要 {} 条旁路缝合边，超过 preset 上限 ({bridge_limit})",
                    bridge_pairs.len()
                ));
            }

            {
                let node = node_mut(container, &args.scope, node_id)?;
                node["status"] = json!("fog");
                node["last_tag"] = json!("");
            }

            if slot_reasons.is_empty() {
                let kept: Vec<Value> = edges
                    .iter()
                    .filter(|e| text(e, "from") != node_id && text(e, "to") != node_id)
                    .cloned()
                    .collect();
                set_container_edges(container, &args.scope, kept);
                for (inc, out) in bridge_pairs {
                    let u = text(&inc, "from").to_string();
                    let v = text(&out, "to").to_string();
                    let contract = if !args.bypass_contract.is_empty() {
                        args.bypass_contract.clone()
                    } else if truthy(&inc, "contract") {
                        text(&inc, "contract").to_string()
                    } else if truthy(&out, "contract") {
                        text(&out, "contract").to_string()
                    } else {
                        "Bypass-Bridged".to_string()
                    };
                    let inc_fb = is_feedback(&inc);
                    let out_fb = is_feedback(&out);
                    let mut bypass: Vec<Value> = Vec::new();
                    for a in edge_members(&inc) {
                        for b in edge_members(&out) {
                            if text(&a, "from") == text(&b, "to") {
                                continue;
                            }
                            let mut item = json!({
                                "from": text(&a, "from"),
                                "to": text(&b, "to"),
                                "contract": contract,
                            });
                            if inc_fb || out_fb || is_feedback(&a) || is_feedback(&b) {
                                item["kind"] = json!("feedback");
                            }
                            bypass.push(item);
                        }
                    }
                    if !bypass.is_empty() && add_flows(container, &args.scope, &u, &v, bypass) {
                        bridged_edges.push(format!("{u} -> {v}"));
                    }
                }
            } else {
                let mut base_label = label.trim_start_matches(['?', ' ']).trim().to_string();
                if base_label.is_empty() {
                    base_label = node_id.to_string();
                }
                let mut candidate = format!("{node_id}_slot");
                let mut counter = 2;
                while known_ids.contains(&candidate) {
                    candidate = format!("{node_id}_slot{counter}");
                    counter += 1;
                }
                slot_id = Some(candidate.clone());
                let mut slot = json!({
                    "id": candidate,
                    "label": format!("? 待定：{base_label}"),
                    "status": "hole",
                    "type": if node_type.is_empty() { "port" } else { &node_type },
                    "spec": format!("占位：原方案 '{node_id}' 已移入储备区，此位置待重新设计。原职责：{spec}"),
                    "file_path": "",
                    "last_tag": "",
                });
                if !stage.is_empty() {
                    slot["stage"] = json!(stage);
                }
                if !role.is_empty() {
                    slot["role"] = json!(role);
                }
                let holes = container_nodes(container, &args.scope)
                    .iter()
                    .filter(|n| text(n, "status") == "hole")
                    .count() as i64;
                let max_holes = config_i64(&config, "max_active_holes", MAX_ACTIVE_HOLES);
                if holes >= max_holes {
                    hole_warning = format!(
                        "\n[CIRCUIT_BREAKER_WARNING] 占位后未决空洞已超过上限 ({max_holes})，请优先收敛现有空洞。"
                    );
                }
                let key = nodes_key(&args.scope).to_string();
                if let Some(list) = container.get_mut(&key).and_then(Value::as_array_mut) {
                    list.insert(index + 1, slot);
                }
            }
        }
    }

    if let Some(text_output) = early_return {
        return Ok(text_output);
    }
    if let Some(created) = &slot_id {
        replace_node_refs(&mut graph, node_id, created);
    }

    let tag = format!("deactivate-{node_id}-s{:02}", step_next(&graph));
    let mut message = format!("deactivate {node_id} ({old_status} -> fog)");
    if let Some(created) = &slot_id {
        message.push_str(&format!(", slot {created}"));
    }
    if !args.reason.is_empty() {
        message.push_str(&format!(": {}", head(&args.reason, 30)));
    }
    commit(
        &project.dir,
        &mut graph,
        &config,
        &tag,
        &message,
        None,
    )?;

    let mut info = format!("已将节点 '{node_id}' 移入战争迷雾区 (fog)。");
    if let Some(created) = &slot_id {
        info.push_str(&format!(
            "\n不适合自动缝合旁路（{}），已在原位置留下空白节点 '{created}' 占位，原有连线全部转到它身上。\nJIT 指令：与用户一起重新设计这个位置，确定后对 '{created}' 执行 collapse。{hole_warning}",
            slot_reasons.join("；")
        ));
        return Ok(format!(
            "{info}\n\n{}",
            focus_text(project, &graph, Some(created))
        ));
    }
    if !bridged_edges.is_empty() {
        info.push_str(&format!(
            "\n已自动缝合主干旁路：{}。",
            bridged_edges.join(", ")
        ));
    }
    if !bidir_edges.is_empty() {
        let dropped: Vec<String> = bidir_edges
            .iter()
            .map(|e| format!("{} <-> {}", text(e, "from"), text(e, "to")))
            .collect();
        info.push_str(&format!("\n已移除双向连线：{}。", dropped.join(", ")));
    }
    Ok(format!("{info}\n\n{}", focus_text(project, &graph, None)))
}

// ---------------------------------------------------------------------------
// activate
// ---------------------------------------------------------------------------

pub struct ActivateArgs {
    pub node: String,
    pub after: String,
    pub before: String,
    pub contract: String,
    pub edge_kind: String,
    pub scope: String,
}

pub fn activate(project: &Project, args: &ActivateArgs) -> Result<String, String> {
    let config = project.config.clone();
    let ekind = if args.edge_kind.trim().is_empty() {
        String::new()
    } else {
        crate::ops::validate_edge_kind(&args.edge_kind)?
    };
    if ekind == "feedback" && !config_bool(&config, "allow_feedback", true) {
        return Err(
            "当前项目 preset 禁止回流边 (allow_feedback=false)。请先通过 arch config --allow-feedback true 放开。"
                .to_string(),
        );
    }

    let mut graph = project.graph.clone();
    let node_id = args.node.as_str();
    let mut early_return: Option<String> = None;

    {
        let container = resolve(&mut graph, &args.scope)?;
        let node = find_node(container, &args.scope, node_id, true)?;
        let status = text(&node, "status").to_string();
        if status != "fog" {
            early_return = Some(format!(
                "节点 '{node_id}' 当前状态为 '{status}'，并非处于迷雾区。\n\n{}",
                focus_text(project, &graph, Some(node_id))
            ));
        } else {
            let max_holes = config_i64(&config, "max_active_holes", MAX_ACTIVE_HOLES);
            let holes = container_nodes(container, &args.scope)
                .iter()
                .filter(|n| text(n, "status") == "hole")
                .count() as i64;
            if holes >= max_holes {
                return Err(format!(
                    "[CircuitBreakerError] 未决空洞已达上限 ({max_holes})！JIT 指令：必须先通过 collapse 收敛现有空洞，才能激活新的迷雾节点。"
                ));
            }
            for reference in [args.after.as_str(), args.before.as_str()] {
                if !reference.is_empty() {
                    find_node(container, &args.scope, reference, true)?;
                }
            }

            {
                let target = node_mut(container, &args.scope, node_id)?;
                target["status"] = json!("hole");
                let label = text(target, "label").to_string();
                if !label.starts_with('?') {
                    target["label"] = json!(format!("? {label}"));
                }
            }
            wire_inserted(
                container,
                &args.scope,
                node_id,
                &args.after,
                &args.before,
                &args.contract,
                &ekind,
            )?;
        }
    }

    if let Some(text_output) = early_return {
        return Ok(text_output);
    }

    let tag = format!("activate-{node_id}-s{:02}", step_next(&graph));
    commit(
        &project.dir,
        &mut graph,
        &config,
        &tag,
        &format!("activate {node_id} (fog -> hole)"),
        None,
    )?;
    Ok(format!(
        "已成功从迷雾区激活节点 '{node_id}' 并接入主干！\n\n{}",
        focus_text(project, &graph, Some(node_id))
    ))
}

// ---------------------------------------------------------------------------
// commit-node / sync-manual / reset-node
// ---------------------------------------------------------------------------

fn text_scalar(value: &Value) -> String {
    match value {
        Value::String(s) => s.trim().to_string(),
        Value::Null => String::new(),
        other => other.to_string().trim_matches('"').trim().to_string(),
    }
}

/// 对齐 `_store_files`：一个路径存字符串，多个存列表。
fn store_files(node: &mut Value, files: &[String]) {
    let mut unique: Vec<String> = Vec::new();
    for file in files {
        let trimmed = file.trim();
        if !trimmed.is_empty() && !unique.iter().any(|u| u == trimmed) {
            unique.push(trimmed.to_string());
        }
    }
    if unique.is_empty() {
        node["file_path"] = json!("");
    } else if unique.len() == 1 {
        node["file_path"] = json!(unique[0]);
    } else {
        node["file_path"] = Value::Array(unique.into_iter().map(Value::String).collect());
    }
}

/// 对齐 `Path.resolve()` 展示用的绝对路径（不做符号链接解析）。
fn resolve_display(raw: &str) -> String {
    let path = Path::new(raw);
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join(path)
    };
    let mut normalized = PathBuf::new();
    for component in absolute.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                normalized.pop();
            }
            other => normalized.push(other.as_os_str()),
        }
    }
    normalized.to_string_lossy().to_string()
}

/// 对齐 `_check_bound_files`：绑定的文件必须存在，且不能是目录。
fn check_bound_files(files: &[String]) -> Result<(), String> {
    let mut missing: Vec<String> = Vec::new();
    let mut dirs: Vec<String> = Vec::new();
    for raw in files {
        let path = Path::new(raw);
        if !path.exists() {
            missing.push(format!("{raw}  →  {}", resolve_display(raw)));
        } else if path.is_dir() {
            dirs.push(format!("{raw}  →  {}", resolve_display(raw)));
        }
    }
    if missing.is_empty() && dirs.is_empty() {
        return Ok(());
    }
    let mut lines = vec!["commit-node 拒绝绑定这些路径，本次修改未写入：".to_string()];
    lines.extend(missing.iter().map(|item| format!("  - 不存在：{item}")));
    lines.extend(
        dirs.iter()
            .map(|item| format!("  - 是目录，应指向具体文件：{item}")),
    );
    lines.push(
        "JIT 指令：确认 worker 实际把文件写到了哪里——常见原因是路径相对项目根还是子目录不一致、\
或写进了项目外的临时目录。路径相对于项目根目录；确认文件存在后再 commit-node。\
确实要预绑定尚未创建的文件，先建出文件（空文件也可以）。"
            .to_string(),
    );
    Err(lines.join("\n"))
}

pub struct CommitNodeArgs {
    pub node: String,
    pub files: Vec<String>,
    pub scope: String,
}

pub fn commit_node(project: &Project, args: &CommitNodeArgs) -> Result<String, String> {
    let config = project.config.clone();
    let mut graph = project.graph.clone();
    let node_id = args.node.as_str();
    {
        let container = resolve(&mut graph, &args.scope)?;
        find_node(container, &args.scope, node_id, false)?;
    }
    let files: Vec<String> = args
        .files
        .iter()
        .map(|f| f.trim().to_string())
        .filter(|f| !f.is_empty())
        .collect();
    if files.is_empty() {
        return Err("commit-node 至少需要一个 --file-path。".to_string());
    }
    check_bound_files(&files)?;

    let tag = format!("node-{node_id}-s{:02}", step_next(&graph));
    let snapshot_files = files.clone();
    {
        let container = resolve(&mut graph, &args.scope)?;
        let node = node_mut(container, &args.scope, node_id)?;
        store_files(node, &files);
        node["last_tag"] = json!(tag);
        node["impl"] = json!("built");
    }
    let shown = files.join(", ");
    {
        let step = step_next(&graph);
        graph["step"] = json!(step);
        invariants::enforce(&graph, &config, "")?;
        let rev = graph.get("rev").and_then(Value::as_i64).unwrap_or(0) + 1;
        graph["rev"] = json!(rev);
        state::write_json_atomic(&project.dir.join("graph.json"), &graph)?;
        shadow::commit_with_paths(&project.dir, &tag, &format!("implement {node_id} -> {shown}"), &snapshot_files)?;
    }

    let level = {
        let container = resolve(&mut graph, &args.scope)?;
        let node = find_node(container, &args.scope, node_id, true)?;
        model::node_state(&node).verify_level
    };
    Ok(format!(
        "节点 '{node_id}' 代码已锚定至 {shown}，影子快照 {tag} 已生成，实现进度记为 built。\n验证程度仍为 {}；测过后用 arch set-node-state --verify unit|api|device 记录。",
        model::verify_text(&level)
    ))
}

pub struct SyncManualArgs {
    pub node: String,
    pub summary: String,
    pub scope: String,
}

pub fn sync_manual(project: &Project, args: &SyncManualArgs) -> Result<String, String> {
    let config = project.config.clone();
    let mut graph = project.graph.clone();
    let node_id = args.node.as_str();
    let summary = args.summary.trim().to_string();

    let tag = {
        let container = resolve(&mut graph, &args.scope)?;
        find_node(container, &args.scope, node_id, false)?;
        let tag = format!("manual-{node_id}-s{:02}", step_next(&graph));
        let container = resolve(&mut graph, &args.scope)?;
        let node = node_mut(container, &args.scope, node_id)?;
        let spec = text(node, "spec").to_string();
        node["spec"] = json!(format!("{spec} | [人工微调: {summary}]"));
        node["last_tag"] = json!(tag);
        tag
    };
    commit(
        &project.dir,
        &mut graph,
        &config,
        &tag,
        &format!("sync-manual {node_id}: {}", head(&summary, 40)),
        None,
    )?;
    Ok(format!("已同步人工修改摘要并更新快照 {tag}。"))
}

/// 对齐 `record_ops.op_graveyard_add`：只写墓志，不动节点；不拦 advanced 模式。
fn append_graveyard(
    project: &Project,
    node_id: &str,
    scheme: &str,
    reason: &str,
) -> Result<(), String> {
    let scheme = scheme.trim();
    let reason = reason.trim();
    if scheme.is_empty() || reason.is_empty() {
        return Err("墓志需要写明废弃的方案和原因。".to_string());
    }
    if project.records.is_none() {
        return Err("records 未启用。".to_string());
    }
    let known = all_ids(&project.graph);
    if !known.iter().any(|id| id == node_id) {
        return Err(format!(
            "节点 '{node_id}' 不存在。墓志必须挂在图中的节点上。"
        ));
    }
    let mut rec = records::load(project)?;
    let entry_id = {
        let items = rec
            .get("graveyard")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        records::next_id(&items, "GY")
    };
    let entry = json!({
        "id": entry_id,
        "node": node_id,
        "scheme": scheme,
        "reason": reason,
        "date": records::today(),
        "detail": "",
    });
    match rec.get_mut("graveyard").and_then(Value::as_array_mut) {
        Some(items) => items.push(entry),
        None => {
            if let Some(map) = rec.as_object_mut() {
                map.insert("graveyard".to_string(), Value::Array(vec![entry]));
            }
        }
    }
    records::save(project, rec)?;
    shadow::commit(
        &project.dir,
        &format!("grave-{entry_id}"),
        &format!("graveyard add {entry_id} ({node_id})"),
    )
}

pub struct ResetNodeArgs {
    pub node: String,
    pub reason: String,
    pub scope: String,
}

pub fn reset_node(project: &Project, args: &ResetNodeArgs) -> Result<String, String> {
    let config = project.config.clone();
    let mut graph = project.graph.clone();
    let node_id = args.node.as_str();
    let reason = args.reason.trim().to_string();

    let old_label = {
        let container = resolve(&mut graph, &args.scope)?;
        let node = find_node(container, &args.scope, node_id, false)?;
        let old_label = text(&node, "label").to_string();
        let container = resolve(&mut graph, &args.scope)?;
        let target = node_mut(container, &args.scope, node_id)?;
        target["status"] = json!("hole");
        target["label"] = json!(format!("? 待替换: {old_label}"));
        target["last_tag"] = json!("");
        target["impl"] = json!("planned");
        target["verify"] = json!({ "level": "none", "date": "" });
        old_label
    };

    let record = if project.records.is_some() {
        Some(records::load(project)?)
    } else {
        None
    };
    let graveyard_file = project.dir.join(records::GY_FILE);
    let write_graveyard = || -> Result<(), String> {
        match &record {
            Some(value) => {
                let mut rec = value.clone();
                let entry = {
                    let items = rec
                        .get("graveyard")
                        .and_then(Value::as_array)
                        .cloned()
                        .unwrap_or_default();
                    json!({
                        "id": records::next_id(&items, "GY"),
                        "node": node_id,
                        "scheme": old_label,
                        "reason": reason,
                        "date": records::today(),
                        "detail": "",
                    })
                };
                match rec.get_mut("graveyard").and_then(Value::as_array_mut) {
                    Some(items) => items.push(entry),
                    None => {
                        if let Some(map) = rec.as_object_mut() {
                            map.insert("graveyard".to_string(), Value::Array(vec![entry]));
                        }
                    }
                }
                records::save(project, rec)
            }
            None => {
                let existing = std::fs::read_to_string(&graveyard_file).unwrap_or_default();
                let base = if existing.is_empty() {
                    "# 踩坑记录\n\n".to_string()
                } else {
                    existing
                };
                let appended = format!(
                    "{base}- ❌ [节点 {node_id} / {old_label}] 废弃原因：{reason}\n"
                );
                std::fs::write(&graveyard_file, appended)
                    .map_err(|e| format!("写 {} 失败：{e}", graveyard_file.display()))
            }
        }
    };

    let tag = format!("reset-{node_id}-s{:02}", step_next(&graph));
    commit(
        &project.dir,
        &mut graph,
        &config,
        &tag,
        &format!("reset {node_id}: {}", head(&reason, 40)),
        Some(&write_graveyard),
    )?;
    Ok(format!(
        "已将节点 '{node_id}' 重置为 '?' 待定状态并记录进踩坑备忘。\n\n{}",
        focus_text(project, &graph, Some(node_id))
    ))
}

// ---------------------------------------------------------------------------
// apply-receipt
// ---------------------------------------------------------------------------

fn path_is_absolute(raw: &str) -> bool {
    Path::new(raw).is_absolute()
}

fn has_parent_part(raw: &str) -> bool {
    Path::new(raw)
        .components()
        .any(|c| matches!(c, Component::ParentDir))
}

/// 对齐 `_receipt_problems`：路径合法性、文件存在性、点名的测试函数是否存在。
fn receipt_problems(payload: &Value) -> Vec<String> {
    let mut problems: Vec<String> = Vec::new();
    if !text(payload, "node").trim().is_empty() {
        // ok
    } else {
        problems.push("缺少 node 字段".to_string());
    }
    let files: Vec<&Value> = match payload.get("files") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(items)) => items.iter().collect(),
        Some(_) => {
            problems.push("files 必须是数组".to_string());
            Vec::new()
        }
    };
    for raw in files {
        let item = text_scalar(raw);
        if item.is_empty() {
            continue;
        }
        if path_is_absolute(&item) || has_parent_part(&item) {
            problems.push(format!("路径必须是不含 .. 的相对路径：{item}"));
        } else if !Path::new(&item).exists() {
            problems.push(format!("文件不存在：{item}"));
        }
    }
    let tests: Vec<&Value> = match payload.get("tests") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(items)) => items.iter().collect(),
        Some(_) => {
            problems.push("tests 必须是数组".to_string());
            Vec::new()
        }
    };
    for raw in tests {
        let item = text_scalar(raw);
        if item.is_empty() {
            continue;
        }
        let (path_text, name) = match item.split_once("::") {
            Some((a, b)) => (a.to_string(), b.to_string()),
            None => (item.clone(), String::new()),
        };
        if path_is_absolute(&path_text) || has_parent_part(&path_text) {
            problems.push(format!("测试路径必须是不含 .. 的相对路径：{path_text}"));
            continue;
        }
        if !Path::new(&path_text).exists() {
            problems.push(format!("测试文件不存在：{path_text}"));
            continue;
        }
        if name.is_empty() {
            continue;
        }
        let body = match std::fs::read_to_string(&path_text) {
            Ok(text_body) => text_body,
            Err(_) => {
                problems.push(format!("测试文件读不了：{path_text}"));
                continue;
            }
        };
        let method = name.rsplit('.').next().unwrap_or("").trim().to_string();
        if method.is_empty() {
            continue;
        }
        if !body.contains(&format!("def {method}")) && !body.contains(&name) {
            problems.push(format!("测试函数未找到：{item}"));
        }
    }
    problems
}

pub struct ReceiptArgs {
    pub payload: Value,
    pub force: bool,
}

pub fn apply_receipt(project: &Project, args: &ReceiptArgs) -> Result<String, String> {
    let payload = &args.payload;
    let problems = receipt_problems(payload);
    if !problems.is_empty() && !args.force {
        let mut lines = vec!["回执被拒，未写入任何状态：".to_string()];
        lines.extend(problems.iter().map(|item| format!("  - {item}")));
        lines.push(
            "修正后重跑；确需跳过核验用 --force（跳过即为弱证据，建议在 notes 写清原因）。".to_string(),
        );
        return Ok(lines.join("\n"));
    }

    let node_id = text(payload, "node").trim().to_string();
    let files: Vec<String> = match payload.get("files") {
        Some(Value::Array(items)) => items
            .iter()
            .map(text_scalar)
            .filter(|item| !item.is_empty())
            .collect(),
        _ => Vec::new(),
    };
    let mut lines: Vec<String> = Vec::new();
    if !problems.is_empty() {
        lines.push("已用 --force 跳过核验，以下证据未通过：".to_string());
        lines.extend(problems.iter().map(|item| format!("  - {item}")));
        let outcome = append_graveyard(project, &node_id, "回执跳过核验", &problems.join("；"));
        match outcome {
            Ok(()) => lines.push("已记入 graveyard：回执跳过核验（便于日后追问）。".to_string()),
            Err(err) => lines.push(format!("（graveyard 记录失败：{err}）")),
        }
    }

    let existing_refs: Vec<String> = project
        .graph
        .get("nodes")
        .and_then(Value::as_array)
        .and_then(|nodes| nodes.iter().find(|n| text(n, "id") == node_id))
        .map(|node| {
            node.get("refs")
                .and_then(Value::as_array)
                .map(|items| items.iter().map(|item| text_scalar(item)).collect())
                .unwrap_or_default()
        })
        .unwrap_or_default();
    let mut merged_refs = existing_refs.clone();
    if let Some(Value::Array(items)) = payload.get("tests") {
        for item in items {
            let value = text_scalar(item);
            if value.is_empty() {
                continue;
            }
            let reference = format!("test:{value}");
            if !merged_refs.contains(&reference) {
                merged_refs.push(reference);
            }
        }
    }

    let impl_level = {
        let value = text(payload, "impl").to_string();
        if value.is_empty() {
            "built".to_string()
        } else {
            value
        }
    };
    let verify_level = text(payload, "verify").to_string();
    let state_args = crate::ops::SetNodeStateArgs {
        node: node_id.clone(),
        impl_: Some(impl_level),
        verify: if verify_level.trim().is_empty() { None } else { Some(verify_level) },
        verify_date: None,
        refs: if merged_refs.is_empty() {
            None
        } else {
            Some(merged_refs)
        },
        add_refs: Vec::new(),
        drop_refs: Vec::new(),
        file_paths: if files.is_empty() { None } else { Some(files) },
    };
    lines.push(crate::ops::set_node_state(project, &state_args)?);

    let notes = text(payload, "notes").trim().to_string();
    if !notes.is_empty() {
        lines.push(format!("备注：{notes}"));
    }
    Ok(lines.join("\n"))
}
