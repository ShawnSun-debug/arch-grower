//! `export-ir`：把当前架构图导出成 Archify 的 architecture JSON IR。
//!
//! 与 Python 侧的 `scripts/arch_engine/archify_ir.py` 输出保持同构——两边都是
//! 同一份图的投影，字段语义必须一致，否则同一张图在两个后端会导出不同的 IR。
//! 对拍用例在 `rust/tests/archify_ir.rs`。
//!
//! 只读：不修改图、不写 `.arch/` 之外的东西。

use crate::model::{impl_text, Project};
use serde_json::{json, Map, Value};
use std::collections::BTreeSet;

/// Archify componentType 的合法枚举。
const COMPONENT_TYPES: [&str; 7] = [
    "frontend",
    "backend",
    "database",
    "cloud",
    "security",
    "messagebus",
    "external",
];

/// 把节点 id 归一到 Archify 要求的 `^[a-zA-Z][a-zA-Z0-9_-]*$`。
fn slug(node_id: &str) -> String {
    let cleaned: String = node_id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let trimmed = cleaned.trim_matches(|c| c == '-' || c == '_');
    let base = if trimmed.is_empty() { "node" } else { trimmed };
    if base.chars().next().map(|c| c.is_ascii_alphabetic()).unwrap_or(false) {
        base.to_string()
    } else {
        format!("n_{base}")
    }
}

/// 供集成测试直接验证归一化规则；生产路径只通过 build_architecture_ir 调用。
pub fn test_slug(node_id: &str) -> String {
    slug(node_id)
}

/// 节点类型映射到 Archify 的七类枚举，未知值回落到 backend。
fn component_type(node: &Value) -> &'static str {
    let raw = node
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    if let Some(found) = COMPONENT_TYPES.iter().find(|t| **t == raw) {
        return found;
    }
    match raw.as_str() {
        "ui" | "ui_" | "client" | "page" | "web" | "view" => "frontend",
        "db" | "store" | "storage" | "cache" | "persist" => "database",
        "mq" | "queue" | "bus" | "event" | "stream" => "messagebus",
        "auth" | "guard" | "acl" | "sec" => "security",
        "external" | "third_party" | "saas" | "vendor" => "external",
        _ => "backend",
    }
}

fn text_of(node: &Value, key: &str) -> String {
    node.get(key)
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string()
}

fn label_of(node: &Value) -> String {
    let label = text_of(node, "label");
    let fallback = text_of(node, "id");
    let text = if label.is_empty() { fallback } else { label };
    truncate(&text, 120)
}

fn truncate(text: &str, max: usize) -> String {
    text.chars().take(max).collect()
}

/// 用 sublabel 承载进度信息：实现状态 · 阶段 · 角色 · spec 摘要。
fn sublabel_of(node: &Value) -> String {
    let mut parts: Vec<String> = Vec::new();
    let impl_level = text_of(node, "impl");
    let impl_level = if impl_level.is_empty() { "planned".to_string() } else { impl_level };
    parts.push(impl_text(&impl_level).to_string());

    let stage = text_of(node, "stage");
    if !stage.is_empty() {
        parts.push(format!("阶段 {stage}"));
    }
    let role = text_of(node, "role");
    if !role.is_empty() {
        parts.push(role);
    }
    let spec = text_of(node, "spec").replace('\n', " ");
    if !spec.is_empty() {
        let head = truncate(&spec, 60);
        if spec.chars().count() > 60 {
            parts.push(format!("{head}…"));
        } else {
            parts.push(head);
        }
    }
    truncate(&parts.join(" · "), 160)
}

/// 状态徽标：空洞/迷雾/已定一眼可辨。
fn tag_of(node: &Value) -> &'static str {
    match node.get("status").and_then(Value::as_str).unwrap_or("") {
        "super_node" => "子系统",
        "hole" => "待定",
        "fog" => "迷雾",
        "solid" => "已定",
        _ => "",
    }
}

/// 已定的节点加重描边，未定的让位。
fn emphasis_of(node: &Value) -> Option<bool> {
    match node.get("status").and_then(Value::as_str).unwrap_or("") {
        "hole" | "fog" => Some(false),
        "solid" | "super_node" => Some(true),
        _ => None,
    }
}

/// 递归展开嵌套节点（超级节点带 children/nodes），得到扁平节点表。
fn flatten(nodes: &[Value], out: &mut Vec<Value>) {
    for node in nodes {
        if node.get("id").is_none() {
            continue;
        }
        out.push(node.clone());
        for key in ["children", "nodes"] {
            if let Some(nested) = node.get(key).and_then(Value::as_array) {
                flatten(nested, out);
            }
        }
    }
}

/// 收集所有带 edges 的容器（含超级节点内部的 skeleton）。
fn containers(nodes: &[Value], out: &mut Vec<Value>) {
    for node in nodes {
        if node.get("edges").and_then(Value::as_array).map(|e| !e.is_empty()).unwrap_or(false) {
            out.push(node.clone());
        }
        for key in ["children", "nodes"] {
            if let Some(nested) = node.get(key).and_then(Value::as_array) {
                containers(nested, out);
            }
        }
    }
}

fn title_of(project: &Project) -> String {
    if let Some(label) = project.graph.get("label").and_then(Value::as_str) {
        let trimmed = label.trim();
        if !trimmed.is_empty() {
            return truncate(trimmed, 80);
        }
    }
    // 图里通常没有 label，退一步用状态目录的上级目录名（即项目目录）
    if let Some(name) = project.dir.parent().and_then(|p| p.file_name()) {
        let text = name.to_string_lossy().trim().to_string();
        if !text.is_empty() && text != ".arch" {
            return truncate(&text, 80);
        }
    }
    "架构图".to_string()
}

/// 构造 Archify architecture IR（schema_version=1）。
pub fn build_architecture_ir(project: &Project) -> Value {
    let graph = &project.graph;
    let empty = Vec::new();
    let nodes = graph.get("nodes").and_then(Value::as_array).unwrap_or(&empty);

    let mut flat: Vec<Value> = Vec::new();
    flatten(nodes, &mut flat);

    let mut seen: BTreeSet<String> = BTreeSet::new();
    let mut components: Vec<Value> = Vec::new();
    let mut id_map: std::collections::HashMap<String, String> = std::collections::HashMap::new();

    for node in &flat {
        let original = text_of(node, "id");
        let base = slug(&original);
        let mut unique = base.clone();
        let mut counter = 0;
        while seen.contains(&unique) {
            counter += 1;
            unique = format!("{base}_{counter}");
        }
        seen.insert(unique.clone());
        id_map.insert(original, unique.clone());

        let mut comp = Map::new();
        comp.insert("id".into(), json!(unique));
        comp.insert("type".into(), json!(component_type(node)));
        comp.insert("label".into(), json!(label_of(node)));

        let sub = sublabel_of(node);
        if !sub.is_empty() {
            comp.insert("sublabel".into(), json!(sub));
        }
        let tag = tag_of(node);
        if !tag.is_empty() {
            comp.insert("tag".into(), json!(tag));
        }
        if let Some(emphasis) = emphasis_of(node) {
            comp.insert("emphasis".into(), json!(emphasis));
        }
        components.push(Value::Object(comp));
    }

    let mut both: Vec<Value> = vec![graph.clone()];
    containers(nodes, &mut both);

    let mut connections: Vec<Value> = Vec::new();
    let mut edge_seen: BTreeSet<String> = BTreeSet::new();
    for container in &both {
        let Some(edges) = container.get("edges").and_then(Value::as_array) else {
            continue;
        };
        for edge in edges {
            let src = text_of(edge, "from");
            let dst = text_of(edge, "to");
            let (Some(a), Some(b)) = (id_map.get(&src), id_map.get(&dst)) else {
                continue;
            };
            if a == b {
                continue;
            }
            let key = format!("{a}->{b}");
            if !edge_seen.insert(key) {
                continue;
            }

            let mut conn = Map::new();
            conn.insert("id".into(), json!(format!("e{}", connections.len())));
            conn.insert("from".into(), json!(a));
            conn.insert("to".into(), json!(b));

            let contract = text_of(edge, "contract");
            if !contract.is_empty() && contract != "TBD" {
                conn.insert("label".into(), json!(truncate(&contract, 80)));
            }
            let kind = text_of(edge, "kind");
            if kind == "feedback" {
                conn.insert("variant".into(), json!("dashed"));
            }
            connections.push(Value::Object(conn));
        }
    }

    json!({
        "schema_version": 1,
        "diagram_type": "architecture",
        "meta": {
            "title": title_of(project),
            "locale": "zh-CN",
            "output": "architecture.html",
        },
        "layout": { "mode": "auto" },
        "components": components,
        "connections": connections,
    })
}
