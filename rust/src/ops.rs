//! 写路径。P2 从 `collapse` 开始：它是最高频的结构变更，
//! 也是「rev 递增 + 快照 + 焦点回执」三件事凑齐的最小闭环。

use crate::focus;
use crate::model::Project;
use crate::shadow;
use crate::state;
use serde_json::{Map, Value};
use std::path::Path;

pub const SPEC_MAX_CHARS: usize = 240;
const NODE_ROLES: [&str; 4] = ["entry", "exit", "hub", "spoke"];

pub struct CollapseArgs {
    pub node: String,
    pub label: Option<String>,
    pub spec: Option<String>,
    pub file_path: Option<String>,
    pub stage: Option<String>,
    pub role: Option<String>,
}

/// 校验 spec 长度；返回去空白后的文本（对齐 `check_spec`）。
pub fn check_spec(spec: &str) -> Result<String, String> {
    let text = spec.trim();
    if text.chars().count() > SPEC_MAX_CHARS {
        return Err(format!(
            "spec 最多 {SPEC_MAX_CHARS} 字（当前 {} 字）。看板右侧只放一句话职责：实现细节写进代码与 --summary，验收标准写进 verify / ground，不要整段塞进 spec。",
            text.chars().count()
        ));
    }
    Ok(text.to_string())
}

/// 对齐 `_validate_node_role`。
pub fn validate_role(role: &str) -> Result<String, String> {
    let r = role.trim();
    if r.is_empty() {
        return Ok(String::new());
    }
    if NODE_ROLES.contains(&r) {
        Ok(r.to_string())
    } else {
        Err(format!("未知节点角色 '{r}'。可选：entry / exit / hub / spoke（或留空）。"))
    }
}

fn find_node_index(nodes: &[Value], id: &str) -> Option<usize> {
    nodes
        .iter()
        .position(|n| n.get("id").and_then(Value::as_str) == Some(id))
}

/// 锁定一个待定节点：写 label/spec/状态，step+1，落盘并打快照，再回一份焦点。
pub fn collapse(state_dir: &Path, args: &CollapseArgs) -> Result<String, String> {
    let project = Project::load(state_dir)?;
    let mut graph = project.graph.clone();
    let nodes = graph
        .get_mut("nodes")
        .and_then(Value::as_array_mut)
        .ok_or_else(|| "图里没有 nodes 数组".to_string())?;
    let idx = find_node_index(nodes, &args.node)
        .ok_or_else(|| format!("找不到节点 '{}'", args.node))?;
    let node = &mut nodes[idx];
    if node.get("status").and_then(Value::as_str) == Some("super_node") {
        return Err("超级节点只能通过 arch_fold 折叠子图或 arch_promote 升级子系统生成，不能用 collapse / add-node 直接指定类型。".to_string());
    }
    if let Some(kind) = node.get("type").and_then(Value::as_str) {
        if kind == "super_node" {
            return Err("超级节点只能通过 arch_fold 折叠子图或 arch_promote 升级子系统生成，不能用 collapse / add-node 直接指定类型。".to_string());
        }
    }

    let spec = check_spec(args.spec.as_deref().unwrap_or(""))?;
    let label = args
        .label
        .as_deref()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(str::to_string)
        .or_else(|| {
            node.get("label")
                .and_then(Value::as_str)
                .filter(|l| !l.is_empty())
                .map(str::to_string)
        })
        .ok_or_else(|| "collapse 需要 --label（节点标题）".to_string())?;

    let role = match args.role.as_deref() {
        Some(r) => validate_role(r)?,
        None => String::new(),
    };

    // 先写已有键（保持键序），再按 Python 的赋值顺序补新键。
    node.as_object_mut().unwrap().insert("label".into(), Value::String(label.clone()));
    node.as_object_mut()
        .unwrap()
        .insert("spec".into(), Value::String(spec));
    node.as_object_mut()
        .unwrap()
        .insert("status".into(), Value::String("solid".into()));
    if let Some(fp) = args.file_path.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        node.as_object_mut()
            .unwrap()
            .insert("file_path".into(), Value::String(fp.to_string()));
    }
    if let Some(stage) = args.stage.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        node.as_object_mut()
            .unwrap()
            .insert("stage".into(), Value::String(stage.to_string()));
    }
    if !role.is_empty() {
        node.as_object_mut()
            .unwrap()
            .insert("role".into(), Value::String(role));
    }

    let tag = bump_and_commit(state_dir, graph, &format!("collapse {}: {label}", args.node))?;

    let project = Project::load(state_dir)?;
    Ok(format!(
        "已锁定节点 '{}' ({label})，快照 {tag}。\n\n{}",
        args.node,
        focus::focus(&project, None)
    ))
}

const EDGE_KINDS: [&str; 3] = ["primary", "feedback", "bidirectional"];

/// 对齐 `_validate_edge_kind`。
pub fn validate_edge_kind(kind: &str) -> Result<String, String> {
    let k = if kind.trim().is_empty() { "primary" } else { kind.trim() };
    if EDGE_KINDS.contains(&k) {
        Ok(k.to_string())
    } else {
        Err(format!("未知连线类型 '{k}'。可选：{}。", EDGE_KINDS.join(" / ")))
    }
}

/// step+1、rev+1、原子写、快照提交；返回快照 tag。
fn bump_and_commit(state_dir: &Path, mut graph: Value, message: &str) -> Result<String, String> {
    let step = graph.get("step").and_then(Value::as_i64).unwrap_or(0) + 1;
    graph
        .as_object_mut()
        .unwrap()
        .insert("step".into(), Value::from(step));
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

fn edge_kind(edge: &Value) -> &str {
    match edge.get("kind").and_then(Value::as_str) {
        Some(k) if EDGE_KINDS.contains(&k) => k,
        _ => "primary",
    }
}

fn edges_between(edges: &[Value], a: &str, b: &str) -> Vec<Value> {
    edges
        .iter()
        .filter(|e| {
            let (u, v) = (
                e.get("from").and_then(Value::as_str).unwrap_or(""),
                e.get("to").and_then(Value::as_str).unwrap_or(""),
            );
            (u == a && v == b) || (u == b && v == a)
        })
        .cloned()
        .collect()
}

/// 对齐 `_merge_contracts`。
fn merge_contracts(contracts: &[&str]) -> String {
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
fn edge_members(edge: &Value) -> Vec<Value> {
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
fn edge_from_members(u: &str, v: &str, members: &[Value]) -> Value {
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
fn merge_bidirectional_pairs(edges: Vec<Value>) -> Vec<Value> {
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

pub struct ConnectArgs {
    pub from: String,
    pub to: String,
    pub contract: String,
    pub kind: String,
    pub scope: String,
}

pub fn connect(state_dir: &Path, args: &ConnectArgs) -> Result<String, String> {
    let ekind = validate_edge_kind(&args.kind)?;
    if args.from == args.to {
        return Err("不支持将节点连向自身（自环）。".to_string());
    }
    if !args.scope.trim().is_empty() {
        return Err(format!(
            "Rust 版尚未支持作用于子系统的作用域 '{}'（Python 版支持）。",
            args.scope
        ));
    }
    let project = Project::load(state_dir)?;
    if ekind == "feedback" && !project.config_bool("allow_feedback", true) {
        return Err("当前项目 preset 禁止回流边 (allow_feedback=false)。\nJIT 指令：若该架构确实需要闭环反馈，向用户确认后运行 arch config --allow-feedback true。".to_string());
    }
    let mut graph = project.graph.clone();
    let edges = graph
        .get("edges")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let nodes = graph
        .get("nodes")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    for id in [&args.from, &args.to] {
        if !nodes.iter().any(|n| n.get("id").and_then(Value::as_str) == Some(id)) {
            return Err(format!("找不到节点 '{id}'"));
        }
    }
    let between = edges_between(&edges, &args.from, &args.to);
    if between.iter().any(|e| edge_kind(e) == "bidirectional") {
        return Err(format!(
            "'{}' 与 '{}' 之间已有双向连线，它已覆盖两个方向；如需修改契约请使用 set-edge-contract。",
            args.from, args.to
        ));
    }
    if ekind != "bidirectional"
        && between.iter().any(|e| {
            e.get("from").and_then(Value::as_str) == Some(args.from.as_str())
                && e.get("to").and_then(Value::as_str) == Some(args.to.as_str())
        })
    {
        return Err(format!(
            "连线 '{} -> {}' 已存在；如需修改契约请使用 set-edge-contract。",
            args.from, args.to
        ));
    }
    let mut edge = Map::new();
    edge.insert("from".into(), Value::String(args.from.clone()));
    edge.insert("to".into(), Value::String(args.to.clone()));
    edge.insert("contract".into(), Value::String(args.contract.clone()));
    if ekind != "primary" {
        edge.insert("kind".into(), Value::String(ekind.clone()));
    }
    let mut next_edges = edges.clone();
    next_edges.push(Value::Object(edge));
    let merged = ekind == "bidirectional" && !between.is_empty();
    let next_edges = merge_bidirectional_pairs(next_edges);
    graph
        .as_object_mut()
        .unwrap()
        .insert("edges".into(), Value::Array(next_edges));
    let arrow = if ekind == "bidirectional" { "<->" } else { "->" };
    let tag = bump_and_commit(
        state_dir,
        graph,
        &format!("connect {} {arrow} {} ({ekind})", args.from, args.to),
    )?;
    let note = if merged {
        let absorbed = between
            .iter()
            .map(|e| {
                format!(
                    "{} -> {}",
                    e.get("from").and_then(Value::as_str).unwrap_or(""),
                    e.get("to").and_then(Value::as_str).unwrap_or("")
                )
            })
            .collect::<Vec<_>>()
            .join(", ");
        format!("\n已将原有单向连线（{absorbed}）并入这条双向连线，原连线保留为溯源成员。")
    } else {
        String::new()
    };
    let project = Project::load(state_dir)?;
    Ok(format!(
        "已建立连线 '{} {arrow} {}'（类型：{ekind}，契约：{}），快照 {tag}。{note}\n\n{}",
        args.from,
        args.to,
        args.contract,
        focus::focus(&project, Some(&args.from))
    ))
}

pub struct DisconnectArgs {
    pub from: String,
    pub to: String,
    pub scope: String,
}

pub fn disconnect(state_dir: &Path, args: &DisconnectArgs) -> Result<String, String> {
    if !args.scope.trim().is_empty() {
        return Err(format!(
            "Rust 版尚未支持作用于子系统的作用域 '{}'（Python 版支持）。",
            args.scope
        ));
    }
    let project = Project::load(state_dir)?;
    let mut graph = project.graph.clone();
    let edges = graph
        .get("edges")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let exact = edges.iter().position(|e| {
        e.get("from").and_then(Value::as_str) == Some(args.from.as_str())
            && e.get("to").and_then(Value::as_str) == Some(args.to.as_str())
    });
    let idx = match exact {
        Some(i) => i,
        None => edges
            .iter()
            .position(|e| {
                edge_kind(e) == "bidirectional"
                    && e.get("from").and_then(Value::as_str) == Some(args.to.as_str())
                    && e.get("to").and_then(Value::as_str) == Some(args.from.as_str())
            })
            .ok_or_else(|| format!("连线 '{} -> {}' 不存在。", args.from, args.to))?,
    };
    let removed = edges[idx].clone();
    let mut next_edges = edges.clone();
    next_edges.remove(idx);
    graph
        .as_object_mut()
        .unwrap()
        .insert("edges".into(), Value::Array(next_edges));
    let (u, v) = (
        removed.get("from").and_then(Value::as_str).unwrap_or("").to_string(),
        removed.get("to").and_then(Value::as_str).unwrap_or("").to_string(),
    );
    let tag = bump_and_commit(state_dir, graph, &format!("disconnect {u} -> {v}"))?;
    let project = Project::load(state_dir)?;
    Ok(format!(
        "已移除连线 '{u} -> {v}'，快照 {tag}。\n\n{}",
        focus::focus(&project, None)
    ))
}
