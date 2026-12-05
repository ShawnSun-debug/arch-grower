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
    // 与 Python 侧完全一致：读 state.json 的 project_root，取其目录名。
    // 不能用 project.dir.parent()——那会拿到临时状态目录的名字（如 rsseq-xxxx）。
    let state_file = project.dir.join("state.json");
    if let Ok(state) = crate::state::read_json(&state_file) {
        if let Some(root) = state.get("project_root").and_then(Value::as_str) {
            if let Some(name) = std::path::Path::new(root).file_name() {
                let text = name.to_string_lossy().trim().to_string();
                if !text.is_empty() {
                    return truncate(&text, 80);
                }
            }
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

/// 构造 Archify sequence IR（schema_version=1）。
///
/// 映射依据与 Python 侧一致：参与者沿横轴按**拓扑序**排列（即数据流方向左→右），
/// 消息沿纵轴按边的出现顺序推进，`y` 从 160 起每步 +60（schema 最小值 160）。
/// 回流边标 `variant=return`，语义是响应/回调而不是新请求。
pub fn build_sequence_ir(project: &Project) -> Value {
    let graph = &project.graph;
    let empty = Vec::new();
    let nodes = graph.get("nodes").and_then(Value::as_array).unwrap_or(&empty);

    let mut flat: Vec<Value> = Vec::new();
    flatten(nodes, &mut flat);

    // 拓扑序里没有的节点（孤立点）补在后面，否则会被静默丢掉
    let order = crate::dashboard::topological_order(project);
    let mut ordered: Vec<String> = order.clone();
    let flat_ids: Vec<String> = flat.iter().map(|n| text_of(n, "id")).collect();
    for id in &flat_ids {
        if !ordered.contains(id) {
            ordered.push(id.clone());
        }
    }

    let mut seen: BTreeSet<String> = BTreeSet::new();
    let mut participants: Vec<Value> = Vec::new();
    let mut id_map: std::collections::HashMap<String, String> = std::collections::HashMap::new();
    let mut label_map: std::collections::HashMap<String, String> = std::collections::HashMap::new();

    for nid in &ordered {
        let Some(node) = flat.iter().find(|n| text_of(n, "id") == *nid) else {
            continue;
        };
        let base = slug(nid);
        let mut unique = base.clone();
        let mut counter = 0;
        // 中文 id 会被折成同一个 slug，必须去重，否则组件 id 撞名会让校验器整份拒绝
        while seen.contains(&unique) {
            counter += 1;
            unique = format!("{base}_{counter}");
        }
        seen.insert(unique.clone());
        id_map.insert(nid.clone(), unique.clone());

        let label = label_of(node);
        label_map.insert(nid.clone(), label.clone());

        let mut part = Map::new();
        part.insert("id".into(), json!(unique));
        part.insert("type".into(), json!(component_type(node)));
        part.insert("label".into(), json!(label));
        let tag = tag_of(node);
        if !tag.is_empty() {
            part.insert("sublabel".into(), json!(tag));
        }
        participants.push(Value::Object(part));
    }

    if participants.len() < 2 {
        return json!({ "error": "时序图至少需要 2 个节点作为参与者" });
    }

    let mut both: Vec<Value> = vec![graph.clone()];
    containers(nodes, &mut both);

    let mut messages: Vec<Value> = Vec::new();
    let mut y = 160;
    let mut edge_seen: BTreeSet<String> = BTreeSet::new();
    for container in &both {
        let Some(edges) = container.get("edges").and_then(Value::as_array) else {
            continue;
        };
        for edge in edges {
            let src = text_of(edge, "from");
            let dst = text_of(edge, "to");
            let (Some(from), Some(to)) = (id_map.get(&src), id_map.get(&dst)) else {
                continue;
            };
            // Archify 的 sequence 渲染器不支持自消息，直接跳过而不是让整份 IR 被拒
            if from == to {
                continue;
            }
            if !edge_seen.insert(format!("{from}->{to}")) {
                continue;
            }

            let mut label = text_of(edge, "contract");
            if label.is_empty() || label == "TBD" {
                // 用节点标签兜底，绝不把内部 id 暴露给读图的人
                let a = label_map.get(&src).cloned().unwrap_or_else(|| src.clone());
                let b = label_map.get(&dst).cloned().unwrap_or_else(|| dst.clone());
                label = format!("{a} → {b}");
            }

            let mut msg = Map::new();
            msg.insert("from".into(), json!(from));
            msg.insert("to".into(), json!(to));
            msg.insert("y".into(), json!(y));
            msg.insert("label".into(), json!(truncate(&label, 80)));
            let kind = text_of(edge, "kind");
            if kind == "feedback" || kind == "bidirectional" {
                msg.insert("variant".into(), json!("return"));
            }
            messages.push(Value::Object(msg));
            y += 60;
        }
    }

    if messages.is_empty() {
        return json!({ "error": "时序图至少需要 1 条连线作为消息" });
    }

    json!({
        "schema_version": 1,
        "diagram_type": "sequence",
        "meta": {
            "title": format!("{}（时序）", title_of(project)),
            "locale": "zh-CN",
            "output": "sequence.html",
        },
        "participants": participants,
        "messages": messages,
    })
}

/// 按图型构造 IR。当前支持 architecture 与 sequence。
pub fn build_ir(project: &Project, diagram_type: &str) -> Result<Value, String> {
    match diagram_type.trim().to_ascii_lowercase().as_str() {
        "" | "architecture" => Ok(build_architecture_ir(project)),
        "sequence" => {
            let ir = build_sequence_ir(project);
            match ir.get("error").and_then(Value::as_str) {
                Some(message) => Err(message.to_string()),
                None => Ok(ir),
            }
        }
        other => Err(format!("暂不支持的图型：{other}（可选：architecture / sequence）")),
    }
}
