//! 连边相关操作：连接、断开、设置契约、边的构造与查询。

use crate::{focus};
use super::common::*;
use crate::model::Project;
use serde_json::{Map, Value};
use std::path::Path;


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
            return Err(format!("节点 '{id}' 不存在。"));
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
        &project.config,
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
    let tag = bump_and_commit(state_dir, graph, &project.config, &format!("disconnect {u} -> {v}"))?;
    let project = Project::load(state_dir)?;
    Ok(format!(
        "已移除连线 '{u} -> {v}'，快照 {tag}。\n\n{}",
        focus::focus(&project, None)
    ))
}


pub struct SetEdgeContractArgs {
    pub from: String,
    pub to: String,
    pub contract: String,
    pub kind: Option<String>,
}


pub fn set_edge_contract(project: &Project, args: &SetEdgeContractArgs) -> Result<String, String> {
    let mut graph = project.graph.clone();
    let label = format!("{} -> {}", args.from, args.to);
    let mut edges = graph
        .get("edges")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let matches = find_link_indices(&edges, &args.from, &args.to);
    if matches.len() != 1 {
        return Err(format!(
            "需要唯一的连线 '{label}'，找到 {} 条。",
            matches.len()
        ));
    }
    let idx = matches[0];
    let edge = edges[idx].clone();
    let new_kind = match &args.kind {
        Some(k) if !k.is_empty() => {
            if !["primary", "feedback", "bidirectional"].contains(&k.as_str()) {
                return Err(format!(
                    "kind 只能是 primary / feedback / bidirectional，收到：{k}"
                ));
            }
            k.clone()
        }
        _ => link_kind(&edge),
    };
    if new_kind == "feedback"
        && !project
            .config
            .get("allow_feedback")
            .and_then(Value::as_bool)
            .unwrap_or(true)
    {
        return Err(
            "当前项目 preset 禁止回流边 (allow_feedback=false)。请先通过 arch config --allow-feedback true 放开。"
                .into(),
        );
    }
    let members_match = args.kind.as_deref().map(|k| k.is_empty()).unwrap_or(true)
        || edge
            .get("members")
            .and_then(Value::as_array)
            .map(|ms| {
                ms.iter().all(|m| {
                    args.kind.as_deref().map(|k| k.is_empty()).unwrap_or(true)
                        || link_kind(m) == new_kind
                })
            })
            .unwrap_or(true);
    if edge.get("contract").and_then(Value::as_str) == Some(args.contract.as_str())
        && link_kind(&edge) == new_kind
        && members_match
    {
        return Ok(format!("连线 '{label}' 已使用该契约。"));
    }

    let mut updated = edge.clone();
    if let Some(obj) = updated.as_object_mut() {
        obj.insert("contract".into(), Value::String(args.contract.clone()));
    }
    if let Some(k) = &args.kind {
        if !k.is_empty() {
            set_link_kind(&mut updated, &new_kind);
        }
    }
    // 显式改成 bidirectional 时，把同一对节点间的其他连线并入（保留为 members）。
    if new_kind == "bidirectional" {
        edges[idx] = updated;
        edges = merge_bidirectional_pairs(edges);
    } else {
        edges[idx] = updated;
    }
    if let Some(obj) = graph.as_object_mut() {
        obj.insert("edges".into(), Value::Array(edges));
    }
    let tag = bump_and_commit(
        &project.dir,
        graph,
        &project.config,
        &format!("set-edge-contract {label}"),
    )?;
    let reloaded = Project::load(&project.dir)?;
    Ok(format!(
        "已更新连线 '{label}' 的契约，快照 {tag}。\n\n{}",
        focus::focus(&reloaded, Some(&args.from))
    ))
}
