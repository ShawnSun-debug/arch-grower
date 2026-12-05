//! 节点相关操作：加节点、折叠、验证、重置、停用、改状态。

use super::common::*;
// node 的 add_node 需要校验连线类型，该函数住在 edge 子模块。
use super::edge::validate_edge_kind;
use crate::model::Project;
use crate::records;
use crate::{focus, invariants, shadow, state, views};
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

    let _tag = bump_and_commit(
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

pub struct OpenAddArgs {
    pub question: String,
    pub kind: String,
    pub owner: String,
    pub scope: String,
    pub blocking: bool,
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
