//! 写路径。P2 从 `collapse` 开始：它是最高频的结构变更，
//! 也是「rev 递增 + 快照 + 焦点回执」三件事凑齐的最小闭环。

use crate::focus;
use crate::invariants;
use crate::model::Project;
use crate::records;
use crate::views;
use crate::shadow;
use crate::state;
use serde_json::{Map, Value};
use std::path::Path;

// 与 Python 版保持一致（原 common.py 的 SPEC_MAX_CHARS=80）。
// 曾是 240，属移植时的无意识漂移：同一份文档在两个后端会得到不同的约束。
pub const SPEC_MAX_CHARS: usize = 80;
const NODE_ROLES: [&str; 4] = ["entry", "exit", "hub", "spoke"];

pub struct CollapseArgs {
    pub node: String,
    pub label: Option<String>,
    pub spec: Option<String>,
    pub file_path: Option<String>,
    pub in_contract: Option<String>,
    pub out_contract: Option<String>,
    pub node_type: String,
    pub stage: Option<String>,
    pub role: Option<String>,
    pub scope: String,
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
    if args.node_type == "super_node" {
        return Err("超级节点只能通过 arch_fold 折叠子图或 arch_promote 升级子系统生成，不能用 collapse / add-node 直接指定类型。".to_string());
    }
    let project = Project::load(state_dir)?;
    let mut graph = project.graph.clone();
    let nodes_key = if args.scope.is_empty() { "nodes" } else { "children" };
    let container = crate::subsystem::resolve_scope_mut(&mut graph, &args.scope)?;
    let nodes = container
        .get_mut(nodes_key)
        .and_then(Value::as_array_mut)
        .ok_or_else(|| "容器没有节点数组".to_string())?;
    let idx = find_node_index(nodes, &args.node)
        .ok_or_else(|| format!("节点 '{}' 不存在。", args.node))?;
    if nodes[idx].get("status").and_then(Value::as_str) == Some("super_node") {
        return Err(format!(
            "节点 '{}' 是折叠后的超级节点，不能直接执行该操作。\nJIT 指令：可传入 --in {} 进入该子系统操作其内部节点，或先调用 arch_unfold(node_id='{}') 展开。",
            args.node, args.node, args.node
        ));
    }
    let node = &mut nodes[idx];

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

    // 严格按 Python 的赋值顺序写：label → spec → status → type → stage? → role? → file_path?，
    // 新键会按这个顺序追加，字节对拍才稳。
    node.as_object_mut()
        .unwrap()
        .insert("label".into(), Value::String(label.clone()));
    node.as_object_mut()
        .unwrap()
        .insert("spec".into(), Value::String(spec));
    node.as_object_mut()
        .unwrap()
        .insert("status".into(), Value::String("solid".into()));
    if !args.node_type.trim().is_empty() {
        node.as_object_mut()
            .unwrap()
            .insert("type".into(), Value::String(args.node_type.clone()));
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
    if let Some(fp) = args.file_path.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        node.as_object_mut()
            .unwrap()
            .insert("file_path".into(), Value::String(fp.to_string()));
    }

    // 契约覆盖：入口边改 to，出口边改 from（Python 不做类型过滤）。
    let in_contract = args.in_contract.as_deref().map(str::trim).unwrap_or("");
    let out_contract = args.out_contract.as_deref().map(str::trim).unwrap_or("");
    if !in_contract.is_empty() || !out_contract.is_empty() {
        let edges_key = if args.scope.is_empty() { "edges" } else { "inner_edges" };
        let edges = graph
            .get_mut(edges_key)
            .and_then(Value::as_array_mut)
            .ok_or_else(|| "图里没有连线数组".to_string())?;
        for e in edges.iter_mut() {
            let is_in = e.get("to").and_then(Value::as_str) == Some(args.node.as_str());
            let is_out = e.get("from").and_then(Value::as_str) == Some(args.node.as_str());
            if is_in && !in_contract.is_empty() {
                e.as_object_mut()
                    .unwrap()
                    .insert("contract".into(), Value::String(in_contract.to_string()));
            }
            if is_out && !out_contract.is_empty() {
                e.as_object_mut()
                    .unwrap()
                    .insert("contract".into(), Value::String(out_contract.to_string()));
            }
        }
    }

    let tag = bump_and_commit(state_dir, graph, &project.config, &format!("collapse {}: {label}", args.node))?;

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
fn bump_and_commit(state_dir: &Path, mut graph: Value, cfg: &Value, message: &str) -> Result<String, String> {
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

pub struct AddNodeArgs {
    pub id: String,
    pub label: String,
    pub spec: String,
    pub status: String,
    pub node_type: String,
    pub stage: String,
    pub after: String,
    pub before: String,
    pub contract: String,
    pub role: String,
    pub edge_kind: String,
    pub scope: String,
}

fn plain_edge(u: &str, v: &str, contract: &str, kind: &str) -> Value {
    let mut e = Map::new();
    e.insert("from".into(), Value::String(u.to_string()));
    e.insert("to".into(), Value::String(v.to_string()));
    e.insert("contract".into(), Value::String(contract.to_string()));
    if kind != "primary" {
        e.insert("kind".into(), Value::String(kind.to_string()));
    }
    Value::Object(e)
}

fn covers(edges: &[Value], u: &str, v: &str) -> bool {
    edges.iter().any(|e| {
        let (eu, ev) = (
            e.get("from").and_then(Value::as_str).unwrap_or(""),
            e.get("to").and_then(Value::as_str).unwrap_or(""),
        );
        (eu == u && ev == v) || (eu == v && ev == u && edge_kind(e) == "bidirectional")
    })
}

pub fn add_node(state_dir: &Path, args: &AddNodeArgs) -> Result<String, String> {
    if args.node_type == "super_node" {
        return Err("超级节点只能通过 arch_fold 折叠子图或 arch_promote 升级子系统生成，不能用 collapse / add-node 直接指定类型。".to_string());
    }
    let spec = check_spec(&args.spec)?;
    let ekind = if args.edge_kind.trim().is_empty() {
        String::new()
    } else {
        validate_edge_kind(&args.edge_kind)?
    };
    let role = validate_role(&args.role)?;
    if !args.scope.trim().is_empty() {
        return Err(format!(
            "Rust 版尚未支持作用于子系统的作用域 '{}'（Python 版支持）。",
            args.scope
        ));
    }
    let project = Project::load(state_dir)?;
    if ekind == "feedback" && !project.config_bool("allow_feedback", true) {
        return Err("当前项目 preset 禁止回流边 (allow_feedback=false)。请先通过 arch config --allow-feedback true 放开。".to_string());
    }
    let status = if args.status.trim().is_empty() { "hole" } else { args.status.trim() };
    if status == "super_node" {
        return Err("超级节点只能通过 arch_fold 折叠子图或 arch_promote 升级子系统生成，不能用 collapse / add-node 直接指定类型。".to_string());
    }
    let mut graph = project.graph.clone();
    let nodes = graph.get("nodes").and_then(Value::as_array).cloned().unwrap_or_default();
    if nodes.iter().any(|n| n.get("id").and_then(Value::as_str) == Some(args.id.as_str())) {
        return Err(format!("节点 '{}' 已存在。", args.id));
    }
    for r in [&args.after, &args.before] {
        if !r.is_empty() && !nodes.iter().any(|n| n.get("id").and_then(Value::as_str) == Some(r.as_str())) {
            return Err(format!("节点 '{r}' 不存在。"));
        }
    }
    let max_holes = project.config_i64_or("max_active_holes", 4);
    let holes = nodes
        .iter()
        .filter(|n| n.get("status").and_then(Value::as_str) == Some("hole"))
        .count();
    if status == "hole" && holes as i64 >= max_holes {
        let preset = project
            .config
            .get("preset")
            .and_then(Value::as_str)
            .unwrap_or("standard");
        return Err(format!(
            "[CircuitBreakerError] 未决空洞已达上限：当前 {holes} / 上限 {max_holes}（preset {preset}）。\nJIT 指令：先 arch collapse 把现有空洞收敛成已定节点；只是备选想法就建成 status='fog' 储备节点——fog 不计入空洞上限。确需放宽：arch config --max-active-holes N。"
        ));
    }

    let mut new_node = Map::new();
    new_node.insert("id".into(), Value::String(args.id.clone()));
    new_node.insert("label".into(), Value::String(args.label.clone()));
    new_node.insert("status".into(), Value::String(status.to_string()));
    new_node.insert("type".into(), Value::String(args.node_type.clone()));
    new_node.insert("stage".into(), Value::String(args.stage.clone()));
    new_node.insert("spec".into(), Value::String(spec));
    new_node.insert("file_path".into(), Value::String(String::new()));
    new_node.insert("last_tag".into(), Value::String(String::new()));
    if !role.is_empty() {
        new_node.insert("role".into(), Value::String(role));
    }
    let mut next_nodes = nodes.clone();
    next_nodes.push(Value::Object(new_node));
    graph.as_object_mut().unwrap().insert("nodes".into(), Value::Array(next_nodes));

    // wire_inserted：只给一端就挂成链；两端都给则在 after -> before 之间劈开。
    let mut edges = graph
        .get("edges")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if args.id == args.after || args.id == args.before {
        return Err(format!(
            "节点 '{}' 不能接在自己前后（会形成自环）。\nJIT 指令：--after / --before 应指向其他已有节点。",
            args.id
        ));
    }
    if !args.after.is_empty() && args.after == args.before {
        return Err(format!(
            "--after 与 --before 不能是同一个节点 '{}'（会形成 {} -> {} -> {} 的往返）。\nJIT 指令：挂成旁支只给 --after；需要双向交互时先只给 --after，再用 connect --kind bidirectional。",
            args.after, args.after, args.id, args.after
        ));
    }
    if args.after.is_empty() || args.before.is_empty() {
        if !args.after.is_empty() {
            edges.push(plain_edge(&args.after, &args.id, &args.contract, if ekind.is_empty() { "primary" } else { &ekind }));
        } else if !args.before.is_empty() {
            edges.push(plain_edge(&args.id, &args.before, &args.contract, if ekind.is_empty() { "primary" } else { &ekind }));
        }
    } else {
        let is_split = |e: &Value| -> bool {
            let (u, v) = (
                e.get("from").and_then(Value::as_str).unwrap_or(""),
                e.get("to").and_then(Value::as_str).unwrap_or(""),
            );
            (u == args.after && v == args.before)
                || (u == args.before && v == args.after && edge_kind(e) == "bidirectional")
        };
        let old: Vec<Value> = edges.iter().filter(|e| is_split(e)).cloned().collect();
        let mut kept: Vec<Value> = edges.iter().filter(|e| !is_split(e)).cloned().collect();
        if old.is_empty() {
            let kind = if ekind.is_empty() { "primary" } else { &ekind };
            for (u, v) in [(&args.after, &args.id), (&args.id, &args.before)] {
                if !covers(&kept, u, v) {
                    kept.push(plain_edge(u, v, &args.contract, kind));
                }
            }
        } else {
            let after_ids: Vec<&str> = vec![args.after.as_str()];
            let inherit = (args.contract.trim() == "TBD") || args.contract.trim().is_empty();
            let mut halves: Vec<((String, String), Vec<(String, String, String, String)>)> = Vec::new();
            for oe in &old {
                for m in edge_members(oe) {
                    let mkind = edge_kind(&m).to_string();
                    let m_from = m.get("from").and_then(Value::as_str).unwrap_or("").to_string();
                    let m_to = m.get("to").and_then(Value::as_str).unwrap_or("").to_string();
                    let m_contract = m.get("contract").and_then(Value::as_str).unwrap_or("").to_string();
                    let mut m_from_eff = m_from.clone();
                    let mut forward = after_ids.contains(&m_from.as_str());
                    if !forward && mkind == "bidirectional" {
                        m_from_eff = m_to.clone();
                        forward = true;
                    }
                    let k1 = if ekind.is_empty() {
                        if mkind == "feedback" { "primary".to_string() } else { mkind.clone() }
                    } else {
                        ekind.clone()
                    };
                    let k2 = if ekind.is_empty() { mkind.clone() } else { ekind.clone() };
                    let contract = if inherit { m_contract.clone() } else { args.contract.clone() };
                    let contract = if contract.is_empty() { "TBD".to_string() } else { contract };
                    let _ = m_from_eff;
                    let parts = if forward {
                        vec![
                            (args.after.clone(), args.id.clone(), k1),
                            (args.id.clone(), args.before.clone(), k2),
                        ]
                    } else {
                        vec![
                            (args.before.clone(), args.id.clone(), k1),
                            (args.id.clone(), args.after.clone(), k2),
                        ]
                    };
                    for (u, v, k) in parts {
                        let pair = (u.clone(), v.clone());
                        let bucket = match halves.iter_mut().find(|(p, _)| *p == pair) {
                            Some((_, b)) => b,
                            None => {
                                halves.push((pair, Vec::new()));
                                &mut halves.last_mut().unwrap().1
                            }
                        };
                        let key = (u.clone(), v.clone(), k.clone(), contract.clone());
                        if !bucket.contains(&key) {
                            bucket.push(key);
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
                    .map(|(member_node, target, k, c)| {
                        let mut m = Map::new();
                        m.insert("from".into(), Value::String(member_node.clone()));
                        // Python 的 member 只记方向两端；这里 from 用原成员节点，
                        // 仍保证 (from, to, kind) 去重与合并语义一致。
                        m.insert("to".into(), Value::String(target.clone()));
                        m.insert("contract".into(), Value::String(c.clone()));
                        if k != "primary" {
                            m.insert("kind".into(), Value::String(k.clone()));
                        }
                        Value::Object(m)
                    })
                    .collect();
                kept.push(edge_from_members(&u, &v, &members));
            }
        }
        edges = merge_bidirectional_pairs(kept);
    }
    graph
        .as_object_mut()
        .unwrap()
        .insert("edges".into(), Value::Array(edges));

    let tag = bump_and_commit(
        state_dir,
        graph,
        &project.config,
        &format!("add-node {} ({status})", args.id),
    )?;
    let project = Project::load(state_dir)?;
    let focus_text = if status == "hole" {
        focus::focus(&project, Some(&args.id))
    } else {
        focus::focus(&project, None)
    };
    Ok(format!("已添加节点 '{}' ({status})。\n\n{focus_text}", args.id))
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

pub struct OpenAddArgs {
    pub question: String,
    pub kind: String,
    pub owner: String,
    pub scope: String,
    pub blocking: bool,
}

fn normalize_scopes(project: &Project, raw: &str) -> Result<Vec<String>, String> {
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

pub fn open_add(project: &Project, args: &OpenAddArgs) -> Result<String, String> {
    let kind = if args.kind.trim().is_empty() {
        "decision".to_string()
    } else {
        args.kind.trim().to_string()
    };
    if !records::OPEN_KINDS.contains(&kind.as_str()) {
        return Err(format!(
            "未知待办类型 '{kind}'。可选：{}。",
            records::OPEN_KINDS.join(" / ")
        ));
    }
    let owner = if args.owner.trim().is_empty() {
        "user".to_string()
    } else {
        args.owner.trim().to_string()
    };
    if !records::OPEN_OWNERS.contains(&owner.as_str()) {
        return Err(format!(
            "未知待办归属 '{owner}'。可选：{}。",
            records::OPEN_OWNERS.join(" / ")
        ));
    }
    let question = args.question.trim();
    if question.is_empty() {
        return Err("待办问题不能为空。".to_string());
    }
    let scopes = normalize_scopes(project, &args.scope)?;
    let mut rec = records::load(project)?;
    let items = rec
        .get("open_items")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let id = records::next_id(&items, "OI");
    let mut item = Map::new();
    item.insert("id".into(), Value::String(id.clone()));
    item.insert(
        "scope".into(),
        Value::Array(scopes.into_iter().map(Value::String).collect()),
    );
    item.insert("question".into(), Value::String(question.to_string()));
    item.insert("kind".into(), Value::String(kind));
    item.insert("owner".into(), Value::String(owner));
    item.insert("blocking".into(), Value::Bool(args.blocking));
    item.insert("status".into(), Value::String("open".into()));
    item.insert("resolution".into(), Value::String(String::new()));
    item.insert("created".into(), Value::String(records::today()));
    item.insert("resolved_at".into(), Value::String(String::new()));
    let item = Value::Object(item);
    rec["open_items"].as_array_mut().unwrap().push(item.clone());
    records::save(project, rec)?;
    shadow::commit(
        &project.dir,
        &format!("open-{id}"),
        &format!("open {id}: {question}"),
    )?;
    Ok(format!("已登记待办项：\n{}", views::open_line(&item)))
}

pub struct OpenResolveArgs {
    pub id: String,
    pub resolution: String,
    pub constraint: Option<String>,
    pub source: Option<String>,
}

pub fn open_resolve(project: &Project, args: &OpenResolveArgs) -> Result<String, String> {
    let mut rec = records::load(project)?;
    let id = args.id.trim().to_string();
    let items = rec
        .get("open_items")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let pos = items
        .iter()
        .position(|o| o.get("id").and_then(Value::as_str) == Some(id.as_str()))
        .ok_or_else(|| format!("待办项 '{id}' 不存在。用 arch open list --all 查看编号。"))?;
    if items[pos].get("status").and_then(Value::as_str) == Some("resolved") {
        let date = items[pos].get("resolved_at").and_then(Value::as_str).unwrap_or("");
        let resolution = items[pos].get("resolution").and_then(Value::as_str).unwrap_or("");
        return Err(format!("待办项 '{id}' 已在 {date} 解决：{resolution}"));
    }
    let resolution = args.resolution.trim().to_string();
    if resolution.is_empty() {
        return Err("resolve 需要 --resolution（结论）。".to_string());
    }
    let today = records::today();
    {
        let item = &mut rec["open_items"].as_array_mut().unwrap()[pos];
        // 键在登记时已经齐了，原地更新即可保持顺序。
        item["status"] = Value::String("resolved".into());
        item["resolution"] = Value::String(resolution.clone());
        item["resolved_at"] = Value::String(today.clone());
    }
    let item = rec["open_items"].as_array().unwrap()[pos].clone();

    if let Some(constraint) = args
        .constraint
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let facts = rec
            .get("facts")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let gid = records::next_id(&facts, "GT");
        let mut fact = Map::new();
        fact.insert("id".into(), Value::String(gid));
        fact.insert("scope".into(), item.get("scope").cloned().unwrap_or(Value::Null));
        fact.insert(
            "text".into(),
            Value::String(format!("{} → {}", args.id.trim(), resolution)),
        );
        fact.insert("constraint".into(), Value::String(constraint.to_string()));
        if let Some(src) = args.source.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            fact.insert("source".into(), Value::String(src.to_string()));
        }
        fact.insert("date".into(), Value::String(today.clone()));
        rec["facts"].as_array_mut().unwrap().push(Value::Object(fact));
    }
    records::save(project, rec)?;
    shadow::commit(
        &project.dir,
        &format!("resolve-{id}"),
        &format!("resolve {id}"),
    )?;
    Ok(format!(
        "已关闭待办项：\n{}\n  → 已解决 {today}：{resolution}",
        views::open_line(&item)
    ))
}

pub struct VerifyArgs {
    pub fact: String,
    pub constraint: String,
    pub scopes: Vec<String>,
    pub source: Option<String>,
    pub supersedes: Vec<String>,
}

pub fn verify(project: &Project, args: &VerifyArgs) -> Result<String, String> {
    let fact_text = args.fact.trim();
    let constraint = args.constraint.trim();
    if fact_text.is_empty() || constraint.is_empty() {
        return Err("verify 需要 --fact（观察到的事实）和 --constraint（要钉死的约束）。".to_string());
    }
    let mut scopes: Vec<String> = Vec::new();
    if args.scopes.is_empty() {
        scopes.push("global".to_string());
    } else {
        for raw in &args.scopes {
            for s in normalize_scopes(project, raw)? {
                if !scopes.contains(&s) {
                    scopes.push(s);
                }
            }
        }
    }
    let mut rec = records::load(project)?;
    let facts = rec
        .get("facts")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    for sid in &args.supersedes {
        if !facts.iter().any(|f| f.get("id").and_then(Value::as_str) == Some(sid.as_str())) {
            return Err(format!("要取代的事实不存在：{sid}。用 arch facts --all 查看现有编号。"));
        }
    }
    let id = records::next_id(&facts, "GT");
    let mut fact = Map::new();
    fact.insert("id".into(), Value::String(id.clone()));
    fact.insert(
        "scope".into(),
        Value::Array(scopes.into_iter().map(Value::String).collect()),
    );
    fact.insert("text".into(), Value::String(fact_text.to_string()));
    fact.insert("constraint".into(), Value::String(constraint.to_string()));
    fact.insert(
        "source".into(),
        Value::String(
            args.source
                .as_deref()
                .map(str::trim)
                .unwrap_or("")
                .to_string(),
        ),
    );
    fact.insert("date".into(), Value::String(records::today()));
    fact.insert(
        "supersedes".into(),
        Value::Array(args.supersedes.iter().cloned().map(Value::String).collect()),
    );
    fact.insert("detail".into(), Value::String(String::new()));
    let fact = Value::Object(fact);
    rec["facts"].as_array_mut().unwrap().push(fact.clone());
    records::save(project, rec)?;
    let tag = id.to_lowercase();
    shadow::commit(&project.dir, &tag, &format!("verify {id}"))?;
    Ok(format!(
        "已永久沉淀现实事实：\n{}",
        views::fact_line(&fact, true)
    ))
}

pub struct GraveyardAddArgs {
    pub node: String,
    pub scheme: String,
    pub reason: String,
}

pub fn graveyard_add(project: &Project, args: &GraveyardAddArgs) -> Result<String, String> {
    if project.mode() != "advanced" {
        return Err(
            "[ADVANCED_MODE_REQUIRED] `graveyard` 属于 advanced 模式，当前项目处于 basic 模式（只走流水线最小路径）。JIT 指令：先确认最小路径确实不够用，并征得用户同意后运行 arch config --mode advanced（MCP：arch_config mode=advanced），再重试。"
                .to_string(),
        );
    }
    let node = args.node.trim();
    if node.is_empty() || args.scheme.trim().is_empty() || args.reason.trim().is_empty() {
        return Err("graveyard add 需要 --node、--scheme 和 --reason。".to_string());
    }
    let mut rec = records::load(project)?;
    let items = rec
        .get("graveyard")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let id = records::next_id(&items, "GY");
    let mut item = Map::new();
    item.insert("id".into(), Value::String(id.clone()));
    item.insert("node".into(), Value::String(node.to_string()));
    item.insert("scheme".into(), Value::String(args.scheme.trim().to_string()));
    item.insert("reason".into(), Value::String(args.reason.trim().to_string()));
    item.insert("date".into(), Value::String(records::today()));
    item.insert("detail".into(), Value::String(String::new()));
    let item = Value::Object(item);
    rec["graveyard"].as_array_mut().unwrap().push(item.clone());
    records::save(project, rec)?;
    shadow::commit(
        &project.dir,
        &format!("grave-{id}"),
        &format!("grave {id}: {node}"),
    )?;
    Ok(format!("已记入墓志：\n{}", views::grave_line(&item)))
}

pub struct InitArgs {
    pub seed: String,
    pub topology: String,
    pub mode: String,
    pub preset: String,
}

fn preset_numbers(preset: &str) -> (i64, i64, i64, i64, i64, i64, i64, bool, i64) {
    // (max_depth, max_chain_len, max_hub_degree, max_cycle_len, max_active_holes,
    //  max_unfolded_solid, auto_bridge_limit, allow_feedback, global_fact_char_limit)
    match preset {
        "lean" => (1, 5, 4, 4, 4, 5, 2, false, 2000),
        "agent" => (2, 6, 6, 6, 4, 7, 4, true, 3000),
        "platform" => (3, 8, 8, 6, 5, 9, 4, true, 4000),
        _ => (2, 6, 6, 5, 4, 7, 4, true, 3000),
    }
}

fn node_value(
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

fn edge_value(from: &str, to: &str, contract: &str, kind: Option<&str>) -> Value {
    let mut e = Map::new();
    e.insert("from".into(), Value::String(from.into()));
    e.insert("to".into(), Value::String(to.into()));
    e.insert("contract".into(), Value::String(contract.into()));
    if let Some(kind) = kind {
        e.insert("kind".into(), Value::String(kind.into()));
    }
    Value::Object(e)
}

fn init_graph(topology: &str) -> Value {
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

pub fn init(state_dir: &Path, project_root: &Path, args: &InitArgs) -> Result<String, String> {
    // Python 用文本模式写这四个小文件，Windows 上会落成 CRLF；graph/records/md 则是 LF。
    fn write_text(path: &Path, text: &str) -> Result<(), String> {
        let text = if cfg!(windows) {
            text.replace('\n', "\r\n")
        } else {
            text.to_string()
        };
        std::fs::write(path, text.as_bytes()).map_err(|e| format!("写 {} 失败：{e}", path.display()))
    }
    fn write_json_text(path: &Path, value: &Value) -> Result<(), String> {
        let bytes = state::to_python_bytes(value)?;
        let text = String::from_utf8(bytes).map_err(|e| format!("序列化失败：{e}"))?;
        write_text(path, &text)
    }
    let seed = args.seed.trim();
    if seed.is_empty() {
        return Err("init 需要 --seed（一句话说明项目意图）。".to_string());
    }
    if !["pipeline", "ring", "star"].contains(&args.topology.as_str()) {
        return Err(format!(
            "未知拓扑 '{}'。可选：pipeline / ring / star。",
            args.topology
        ));
    }
    if !["basic", "advanced"].contains(&args.mode.as_str()) {
        return Err(format!("未知模式 '{}'。可选：basic / advanced。", args.mode));
    }
    if !["standard", "lean", "agent", "platform"].contains(&args.preset.as_str()) {
        return Err(format!(
            "未知预设 '{}'。可选：standard / lean / agent / platform。",
            args.preset
        ));
    }
    if state_dir.exists()
        && std::fs::read_dir(state_dir)
            .map(|mut it| it.next().is_some())
            .unwrap_or(false)
    {
        return Err(format!(
            "状态目录已存在且非空：{}。换一个 --state-dir，或先清理。",
            state_dir.display()
        ));
    }
    std::fs::create_dir_all(state_dir).map_err(|e| format!("创建状态目录失败：{e}"))?;

    write_text(
        &state_dir.join("SEED.md"),
        &format!("# 项目初始意图 (SEED)\n\n{seed}\n"),
    )?;

    let graph = init_graph(&args.topology);
    state::write_json_atomic(&state_dir.join("graph.json"), &graph)?;

    let (depth, chain, hub, cycle, holes, unfolded, bridge, feedback, chars) =
        preset_numbers(&args.preset);
    let mut cfg = Map::new();
    cfg.insert("preset".into(), Value::String(args.preset.clone()));
    cfg.insert("default_topology".into(), Value::String(args.topology.clone()));
    cfg.insert("max_depth".into(), Value::from(depth));
    cfg.insert("max_chain_len".into(), Value::from(chain));
    cfg.insert("max_hub_degree".into(), Value::from(hub));
    cfg.insert("max_cycle_len".into(), Value::from(cycle));
    cfg.insert("max_active_holes".into(), Value::from(holes));
    cfg.insert("max_unfolded_solid".into(), Value::from(unfolded));
    cfg.insert("auto_bridge_limit".into(), Value::from(bridge));
    cfg.insert("allow_feedback".into(), Value::Bool(feedback));
    cfg.insert("global_fact_char_limit".into(), Value::from(chars));
    cfg.insert("mode".into(), Value::String(args.mode.clone()));
    state::write_json_atomic(&state_dir.join("config.json"), &Value::Object(cfg))?;

    records::save_in(state_dir, records::default_records(chars))?;

    let mut grounding = Map::new();
    grounding.insert("sources".into(), Value::Array(vec![]));
    write_json_text(&state_dir.join("grounding.json"), &Value::Object(grounding))?;

    let mut st = Map::new();
    st.insert(
        "project_root".into(),
        Value::String(project_root.display().to_string()),
    );
    write_json_text(&state_dir.join("state.json"), &Value::Object(st))?;

    write_text(&state_dir.join(".gitignore"), "shadow.git/\n")?;

    shadow::init(state_dir)?;
    shadow::commit(state_dir, "arch-step-01", "init")?;

    let project = Project::load(state_dir)?;
    Ok(focus::focus(&project, None))
}

fn preset_row(preset: &str) -> (i64, i64, i64, i64, i64, i64, i64, bool, i64) {
    preset_numbers(preset)
}

fn config_view(project: &Project) -> String {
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

pub struct ConfigSetArgs {
    pub mode: Option<String>,
    pub preset: Option<String>,
    pub max_active_holes: Option<i64>,
    pub allow_feedback: Option<bool>,
}

pub fn config_set(project: &Project, args: &ConfigSetArgs) -> Result<String, String> {
    let mut cfg = match project.config.clone() {
        Value::Object(m) => m,
        _ => Map::new(),
    };
    if let Some(preset) = &args.preset {
        if !["standard", "lean", "agent", "platform"].contains(&preset.as_str()) {
            return Err(format!(
                "未知预设 '{preset}'。可选：standard / lean / agent / platform。"
            ));
        }
        let (depth, chain, hub, cycle, holes, unfolded, bridge, feedback, chars) =
            preset_row(preset);
        cfg.insert("preset".into(), Value::String(preset.clone()));
        cfg.insert("max_depth".into(), Value::from(depth));
        cfg.insert("max_chain_len".into(), Value::from(chain));
        cfg.insert("max_hub_degree".into(), Value::from(hub));
        cfg.insert("max_cycle_len".into(), Value::from(cycle));
        cfg.insert("max_active_holes".into(), Value::from(holes));
        cfg.insert("max_unfolded_solid".into(), Value::from(unfolded));
        cfg.insert("auto_bridge_limit".into(), Value::from(bridge));
        cfg.insert("allow_feedback".into(), Value::Bool(feedback));
        cfg.insert("global_fact_char_limit".into(), Value::from(chars));
        let mut rec = records::load(project)?;
        if let Some(settings) = rec.get_mut("settings").and_then(Value::as_object_mut) {
            settings.insert("global_fact_char_limit".into(), Value::from(chars));
        }
        records::save(project, rec)?;
    }
    if let Some(mode) = &args.mode {
        if !["basic", "advanced"].contains(&mode.as_str()) {
            return Err(format!("未知模式 '{mode}'。可选：basic / advanced。"));
        }
        cfg.insert("mode".into(), Value::String(mode.clone()));
    }
    if let Some(v) = args.max_active_holes {
        cfg.insert("max_active_holes".into(), Value::from(v));
    }
    if let Some(v) = args.allow_feedback {
        cfg.insert("allow_feedback".into(), Value::Bool(v));
    }
    // Python 的 config 写入是重建规范键序，而不是在旧对象上原地改。
    let canonical = |k: &str, d: Value| -> Value { cfg.get(k).cloned().unwrap_or(d) };
    let mut ordered = Map::new();
    ordered.insert("preset".into(), canonical("preset", Value::String("standard".into())));
    ordered.insert(
        "default_topology".into(),
        canonical("default_topology", Value::String("pipeline".into())),
    );
    for key in [
        "max_depth",
        "max_chain_len",
        "max_hub_degree",
        "max_cycle_len",
        "max_active_holes",
        "max_unfolded_solid",
        "auto_bridge_limit",
        "allow_feedback",
        "global_fact_char_limit",
    ] {
        if let Some(v) = cfg.get(key) {
            ordered.insert(key.into(), v.clone());
        }
    }
    if let Some(v) = cfg.get("mode") {
        ordered.insert("mode".into(), v.clone());
    }
    state::write_json_atomic(
        &project.dir.join("config.json"),
        &Value::Object(ordered),
    )?;
    let final_cfg = Project::load(&project.dir)?;
    shadow::commit(
        &project.dir,
        "config",
        &format!(
            "config mode={} preset={}",
            final_cfg.config.get("mode").and_then(Value::as_str).unwrap_or("basic"),
            final_cfg.config.get("preset").and_then(Value::as_str).unwrap_or("standard")
        ),
    )?;
    let mut out = String::new();
    if let Some(mode) = &args.mode {
        out.push_str(&format!(
            "[MODE] 已切换为 {mode} 模式。MCP 工具列表已更新；高级命令说明见 references/advanced.md。\n"
        ));
    }
    out.push_str(&config_view(&final_cfg));
    Ok(out)
}

pub fn config_show(project: &Project) -> String {
    config_view(project)
}

pub fn facts(project: &Project, all: bool) -> Result<String, String> {
    let rec = records::load(project)?;
    let facts = rec.get("facts").and_then(Value::as_array).cloned().unwrap_or_default();
    let graveyard = rec
        .get("graveyard")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if !all {
        let global: Vec<&Value> = facts
            .iter()
            .filter(|f| records::scopes_of(f).iter().any(|s| s == "global"))
            .collect();
        let chars: usize = global
            .iter()
            .map(|f| {
                f.get("text").and_then(Value::as_str).unwrap_or("").chars().count()
                    + f.get("constraint").and_then(Value::as_str).unwrap_or("").chars().count()
            })
            .sum();
        let limit = rec
            .get("settings")
            .and_then(|s| s.get("global_fact_char_limit"))
            .and_then(Value::as_i64)
            .unwrap_or(3000);
        let mut out = format!("global 事实 {} 条，共 {} 字符（上限 {limit}）：", global.len(), chars);
        if global.is_empty() {
            out.push_str("\n（无）");
        } else {
            for f in global {
                out.push('\n');
                out.push_str(&views::fact_line(f, true));
            }
        }
        return Ok(out);
    }
    let mut out = String::new();
    let mut order: Vec<String> = Vec::new();
    for f in &facts {
        for s in records::scopes_of(f) {
            if !order.contains(&s) {
                order.push(s);
            }
        }
    }
    for scope in order {
        let items: Vec<&Value> = facts
            .iter()
            .filter(|f| records::scopes_of(f).iter().any(|s| *s == scope))
            .collect();
        if items.is_empty() {
            continue;
        }
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(&format!("--- 作用域 {scope}（{} 条）---", items.len()));
        for f in items {
            out.push('\n');
            out.push_str(&views::fact_line(f, false));
        }
    }
    if !graveyard.is_empty() {
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(&format!("--- 墓志（{} 条）---", graveyard.len()));
        for g in &graveyard {
            out.push('\n');
            out.push_str(&views::grave_line(g));
        }
    }
    if out.is_empty() {
        out.push_str("（无）");
    }
    Ok(out)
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

fn link_kind(edge: &Value) -> String {
    edge.get("kind")
        .and_then(Value::as_str)
        .unwrap_or("primary")
        .to_string()
}

fn set_link_kind(edge: &mut Value, kind: &str) {
    if let Some(obj) = edge.as_object_mut() {
        if kind == "primary" {
            obj.remove("kind");
        } else {
            obj.insert("kind".into(), Value::String(kind.into()));
        }
    }
}

fn find_link_indices(edges: &[Value], u: &str, v: &str) -> Vec<usize> {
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

fn find_node_any<'a>(nodes: &'a [Value], id: &str) -> Option<&'a Value> {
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

fn find_node_any_mut<'a>(nodes: &'a mut [Value], id: &str) -> Option<&'a mut Value> {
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

const IMPL_TEXT: [(&str, &str); 3] = [
    ("planned", "未实现"),
    ("building", "实现中"),
    ("built", "已实现"),
];
const VERIFY_TEXT: [(&str, &str); 4] = [
    ("none", "未验证"),
    ("unit", "单测"),
    ("api", "接口实测"),
    ("device", "真机实测"),
];

fn node_files(node: &Value) -> Vec<String> {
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

fn node_refs(node: &Value) -> Vec<String> {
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

fn node_impl(node: &Value) -> String {
    let impl_ = node.get("impl").and_then(Value::as_str).unwrap_or("");
    if ["planned", "building", "built"].contains(&impl_) {
        impl_.to_string()
    } else if node.get("last_tag").and_then(Value::as_str).is_some() {
        "built".to_string()
    } else {
        "planned".to_string()
    }
}

fn node_verify(node: &Value) -> (String, String) {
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

fn node_state_tuple(node: &Value) -> (String, String, String, Vec<String>, Vec<String>) {
    let (level, date) = node_verify(node);
    (
        node_impl(node),
        level,
        date,
        node_refs(node),
        node_files(node),
    )
}

fn state_text(node: &Value) -> String {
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

pub struct SetNodeStateArgs {
    pub node: String,
    pub impl_: Option<String>,
    pub verify: Option<String>,
    pub verify_date: Option<String>,
    pub refs: Option<Vec<String>>,
    pub add_refs: Vec<String>,
    pub drop_refs: Vec<String>,
    pub file_paths: Option<Vec<String>>,
}

pub fn set_node_state(project: &Project, args: &SetNodeStateArgs) -> Result<String, String> {
    let mut graph = project.graph.clone();
    let nodes = graph
        .get_mut("nodes")
        .and_then(Value::as_array_mut)
        .ok_or_else(|| "graph.nodes 缺失。".to_string())?;
    let node = find_node_any_mut(nodes, &args.node)
        .ok_or_else(|| format!("节点 '{}' 不存在。", args.node))?;
    if node.get("status").and_then(Value::as_str) == Some("super_node") {
        return Err(format!(
            "'{}' 是折叠模块，它的进度由子节点汇总。请对其中的子节点调用 set-node-state。",
            args.node
        ));
    }
    if let Some(impl_) = &args.impl_ {
        if !["planned", "building", "built"].contains(&impl_.as_str()) {
            return Err(format!(
                "impl 只能是 planned / building / built，收到：{impl_}"
            ));
        }
    }
    if let Some(verify) = &args.verify {
        if !["none", "unit", "api", "device"].contains(&verify.as_str()) {
            return Err(format!(
                "verify 只能是 none / unit / api / device，收到：{verify}"
            ));
        }
    }
    if let Some(date) = &args.verify_date {
        let ok = date.len() == 10
            && date.as_bytes()[4] == b'-'
            && date.as_bytes()[7] == b'-'
            && date.chars().enumerate().all(|(i, c)| {
                (i == 4 || i == 7) || c.is_ascii_digit()
            });
        if !ok {
            return Err(format!("verify_date 需为 YYYY-MM-DD，收到：{date}"));
        }
    }
    let before = node_state_tuple(node);
    if let Some(impl_) = &args.impl_ {
        if let Some(obj) = node.as_object_mut() {
            obj.insert("impl".into(), Value::String(impl_.clone()));
        }
    }
    if args.verify.is_some() || args.verify_date.is_some() {
        let (old_level, _) = node_verify(node);
        let level = args
            .verify
            .clone()
            .filter(|s| !s.is_empty())
            .unwrap_or(old_level);
        if level == "none" && args.verify_date.is_some() {
            return Err("验证程度为 none 时不能设置验证日期，请同时给出 --verify。".into());
        }
        let date = if level == "none" {
            String::new()
        } else {
            args.verify_date
                .clone()
                .filter(|s| !s.is_empty())
                .unwrap_or_else(records::today)
        };
        if let Some(obj) = node.as_object_mut() {
            let mut verify = Map::new();
            verify.insert("level".into(), Value::String(level));
            verify.insert("date".into(), Value::String(date));
            obj.insert("verify".into(), Value::Object(verify));
        }
    }
    if args.refs.is_some() || !args.add_refs.is_empty() || !args.drop_refs.is_empty() {
        let existing = node_refs(node);
        let mut next: Vec<String> = args.refs.clone().unwrap_or(existing.clone());
        next.extend(args.add_refs.iter().cloned());
        let drop_set: Vec<String> = args.drop_refs.iter().map(|s| s.trim().to_string()).collect();
        let have: Vec<String> = next.iter().map(|s| s.trim().to_string()).collect();
        let mut missing: Vec<String> = drop_set
            .iter()
            .filter(|d| !have.contains(d))
            .cloned()
            .collect();
        missing.sort();
        missing.dedup();
        if !missing.is_empty() {
            return Err(format!(
                "要移除的引用不存在：{}。当前引用：{}",
                missing.join(", "),
                if existing.is_empty() {
                    "无".to_string()
                } else {
                    existing.join(", ")
                }
            ));
        }
        let mut dedup: Vec<String> = Vec::new();
        for r in next {
            let r = r.trim().to_string();
            if r.is_empty() || drop_set.contains(&r) || dedup.contains(&r) {
                continue;
            }
            dedup.push(r);
        }
        if let Some(obj) = node.as_object_mut() {
            obj.insert(
                "refs".into(),
                Value::Array(dedup.into_iter().map(Value::String).collect()),
            );
        }
    }
    if let Some(files) = &args.file_paths {
        let mut uniq: Vec<String> = Vec::new();
        for f in files {
            let f = f.trim().to_string();
            if !f.is_empty() && !uniq.contains(&f) {
                uniq.push(f);
            }
        }
        let value = if uniq.is_empty() {
            Value::String(String::new())
        } else if uniq.len() == 1 {
            Value::String(uniq[0].clone())
        } else {
            Value::Array(uniq.into_iter().map(Value::String).collect())
        };
        if let Some(obj) = node.as_object_mut() {
            obj.insert("file_path".into(), value);
        }
    }
    let node_after = find_node_any(
        graph
            .get("nodes")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or(&[]),
        &args.node,
    )
    .ok_or_else(|| format!("节点 '{}' 不存在。", args.node))?;
    let after = node_state_tuple(node_after);
    let changed = before != after;
    if !changed {
        return Ok(format!(
            "节点 '{}' 的状态没有变化：{}。",
            args.node,
            state_text(node_after)
        ));
    }
    let text = state_text(node_after);
    let (files, refs) = (after.4, after.3);
    let step = graph.get("step").and_then(Value::as_i64).unwrap_or(0) + 1;
    if let Some(obj) = graph.as_object_mut() {
        obj.insert("step".into(), Value::from(step));
    }
    let mode = invariants::invariants_mode();
    invariants::enforce(&graph, &project.config, &mode)?;
    if let Some(obj) = graph.as_object_mut() {
        let rev = obj.get("rev").and_then(Value::as_i64).unwrap_or(0);
        obj.insert("rev".into(), Value::from(rev + 1));
    }
    state::write_json_atomic(&project.dir.join("graph.json"), &graph)?;
    let tag = format!("state-{}-s{step:02}", args.node);
    shadow::commit(
        &project.dir,
        &tag,
        &format!("set-node-state {}", args.node),
    )?;
    let mut lines = vec![format!(
        "已更新节点 '{}' 的状态，快照 {tag}：{text}",
        args.node
    )];
    if !files.is_empty() {
        lines.push(format!("实现文件：{}", files.join(", ")));
    }
    if !refs.is_empty() {
        lines.push(format!("引用：{}", refs.join(", ")));
    }
    Ok(lines.join("\n"))
}