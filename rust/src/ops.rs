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

    let step = graph.get("step").and_then(Value::as_i64).unwrap_or(0) + 1;
    graph
        .as_object_mut()
        .unwrap()
        .insert("step".into(), Value::from(step));
    let tag = format!("arch-step-{step:02}");
    let rev = graph.get("rev").and_then(Value::as_i64).unwrap_or(0) + 1;
    graph
        .as_object_mut()
        .unwrap()
        .insert("rev".into(), Value::from(rev));

    state::write_json_atomic(&state_dir.join("graph.json"), &graph)?;
    shadow::commit(state_dir, &tag, &format!("collapse {}: {label}", args.node))?;

    let project = Project::load(state_dir)?;
    Ok(format!(
        "已锁定节点 '{}' ({label})，快照 {tag}。\n\n{}",
        args.node,
        focus::focus(&project, None)
    ))
}

#[allow(dead_code)]
fn unused(_: Map<String, Value>) {}
