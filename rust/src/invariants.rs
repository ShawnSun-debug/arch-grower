//! 整图结构不变式，对应 Python 的 `invariants.py`。
//!
//! 每个写命令落盘前都会跑一遍：strict 模式下硬违规直接拒绝写入，
//! 避免把坏图快照下来、让下一条命令死在离真正原因很远的 JSON 解析错误上。

use crate::model::Project;
use serde_json::Value;
use std::fmt;

pub const NODE_STATUSES: [&str; 4] = ["hole", "solid", "fog", "super_node"];
const TOPOLOGIES: [&str; 3] = ["pipeline", "star", "ring"];
const NODE_ROLES: [&str; 4] = ["entry", "exit", "hub", "spoke"];

#[derive(Debug, Clone)]
pub struct Violation {
    pub code: &'static str,
    pub severity: &'static str,
    pub at: String,
    pub message: String,
}

impl fmt::Display for Violation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "[GraphInvariant:{}] {}: {}", self.code, self.at, self.message)
    }
}

fn children_key(c: &Value) -> &'static str {
    if c.get("children").is_some() {
        "children"
    } else {
        "nodes"
    }
}

fn edges_key(c: &Value) -> &'static str {
    if c.get("inner_edges").is_some() {
        "inner_edges"
    } else {
        "edges"
    }
}

fn edge_kind(e: &Value) -> &str {
    match e.get("kind").and_then(Value::as_str) {
        Some(k) => k,
        None => "primary",
    }
}

fn node_id(n: &Value) -> &str {
    n.get("id").and_then(Value::as_str).unwrap_or("")
}

/// 节点自身 + 所有后代 id（超级节点的子图）。
fn subtree_ids(node: &Value) -> Vec<String> {
    let mut out = vec![node_id(node).to_string()];
    let mut stack = vec![node.clone()];
    while let Some(cur) = stack.pop() {
        if let Some(children) = cur.get("children").and_then(Value::as_array) {
            for c in children {
                out.push(node_id(c).to_string());
                stack.push(c.clone());
            }
        }
    }
    out
}

struct Checker<'a> {
    cfg: Option<&'a Value>,
    out: Vec<Violation>,
    seen_ids: std::collections::HashMap<String, String>,
    max_depth: usize,
}

impl<'a> Checker<'a> {
    fn add(&mut self, code: &'static str, severity: &'static str, at: &str, message: String) {
        self.out.push(Violation {
            code,
            severity,
            at: at.to_string(),
            message,
        });
    }

    fn walk(&mut self, container: &Value, path: &str, depth: usize) {
        self.max_depth = self.max_depth.max(depth);
        let nodes = match container.get(children_key(container)).and_then(Value::as_array) {
            Some(n) => n,
            None => {
                self.add("I6", "error", path, "容器缺少节点或连线列表".to_string());
                return;
            }
        };
        let edges = match container.get(edges_key(container)).and_then(Value::as_array) {
            Some(e) => e,
            None => {
                self.add("I6", "error", path, "容器缺少节点或连线列表".to_string());
                return;
            }
        };

        if let Some(topo) = container.get("topology").and_then(Value::as_str) {
            if !TOPOLOGIES.contains(&topo) {
                self.add("I5", "error", path, format!("未知拓扑 '{topo}'"));
            }
        }

        let mut by_id: std::collections::HashMap<String, Value> = std::collections::HashMap::new();
        for n in nodes {
            if !n.is_object() {
                continue;
            }
            let nid = node_id(n);
            if nid.is_empty() {
                let dump: String = format!("{n:?}").chars().take(80).collect();
                self.add("I6", "error", path, format!("节点缺少 id：{dump}"));
                continue;
            }
            // I1: id 跨层级唯一。
            if let Some(first) = self.seen_ids.get(nid) {
                self.add(
                    "I1",
                    "error",
                    path,
                    format!("节点 ID '{nid}' 重复（另一处在 {first}）"),
                );
            } else {
                self.seen_ids.insert(nid.to_string(), path.to_string());
            }
            by_id.insert(nid.to_string(), n.clone());

            // I5: 枚举值。
            let status = n.get("status").and_then(Value::as_str).unwrap_or("");
            if !NODE_STATUSES.contains(&status) {
                self.add(
                    "I5",
                    "error",
                    path,
                    format!("节点 '{nid}' 状态非法：{:?}", n.get("status")),
                );
            }
            // I5: 角色只在字段存在时校验（Python 是 `role is not None`）。
            if let Some(role_val) = n.get("role") {
                if !role_val.is_null() {
                    let role = role_val.as_str().unwrap_or("");
                    if !NODE_ROLES.contains(&role) {
                        self.add(
                            "I5",
                            "error",
                            path,
                            format!("节点 '{nid}' 角色非法：{role_val:?}"),
                        );
                    }
                }
            }

            // I6: 超级节点形状。
            let has_body = n.get("children").is_some() || n.get("inner_edges").is_some();
            if status == "super_node" {
                let ok = n.get("children").map(Value::is_array).unwrap_or(false)
                    && n.get("inner_edges").map(Value::is_array).unwrap_or(false);
                if !ok {
                    self.add(
                        "I6",
                        "error",
                        path,
                        format!("超级节点 '{nid}' 缺少 children / inner_edges"),
                    );
                } else if n
                    .get("children")
                    .and_then(Value::as_array)
                    .map(|c| c.is_empty())
                    .unwrap_or(true)
                {
                    self.add("I6", "error", path, format!("超级节点 '{nid}' 没有子节点"));
                }
            } else if has_body {
                self.add(
                    "I6",
                    "error",
                    path,
                    format!("非超级节点 '{nid}'（{status}）带有 children / inner_edges"),
                );
            }
        }

        // I7 / I8: 超级节点边界端口。
        if path != "root" {
            for key in ["entry_children", "exit_children"] {
                let ports = container.get(key).and_then(Value::as_array);
                match ports {
                    Some(p) if !p.is_empty() => {
                        let bad: Vec<String> = p
                            .iter()
                            .filter(|x| {
                                x.as_str()
                                    .map(|s| !by_id.contains_key(s))
                                    .unwrap_or(true)
                            })
                            .map(|x| x.to_string())
                            .collect();
                        if !bad.is_empty() {
                            self.add(
                                "I7",
                                "error",
                                path,
                                format!("{key} 指向非直接子节点：{}", bad.join(", ")),
                            );
                        }
                    }
                    _ => self.add("I7", "error", path, format!("{key} 缺失或为空")),
                }
            }
            let sub: Vec<String> = subtree_ids(container);
            if let Some(parent_ports) = container.get("parent_ports").and_then(Value::as_object) {
                for (key, ids) in parent_ports {
                    let stale: Vec<String> = ids
                        .as_array()
                        .map(|items| {
                            items
                                .iter()
                                .filter(|p| {
                                    p.as_str()
                                        .map(|s| !sub.iter().any(|x| x == s))
                                        .unwrap_or(true)
                                })
                                .map(|p| p.to_string())
                                .collect()
                        })
                        .unwrap_or_default();
                    if !stale.is_empty() {
                        self.add(
                            "I8",
                            "warning",
                            path,
                            format!("parent_ports.{key} 含已失效 ID：{}", stale.join(", ")),
                        );
                    }
                }
            }
        }

        // 连线。
        let mut pairs: std::collections::HashMap<(String, String), usize> =
            std::collections::HashMap::new();
        let mut bidir: Vec<(String, String)> = Vec::new();
        for (i, e) in edges.iter().enumerate() {
            let u = e.get("from").and_then(Value::as_str).unwrap_or("");
            let v = e.get("to").and_then(Value::as_str).unwrap_or("");
            let label = format!("连线 #{i} '{u} -> {v}'");
            let missing: Vec<&str> = [u, v]
                .into_iter()
                .filter(|x| !by_id.contains_key(*x))
                .collect();
            if !missing.is_empty() {
                self.add(
                    "I2",
                    "error",
                    path,
                    format!("{label} 端点不在本容器内：{}", missing.join(", ")),
                );
                continue;
            }
            if u == v {
                self.add("I3", "error", path, format!("{label} 是自环"));
            }
            let kind = edge_kind(e);
            if !["primary", "feedback", "bidirectional"].contains(&kind) {
                self.add(
                    "I5",
                    "error",
                    path,
                    format!("{label} 类型非法：{:?}", e.get("kind")),
                );
            }
            let pair = (u.to_string(), v.to_string());
            let count = pairs.entry(pair.clone()).or_insert(0);
            *count += 1;
            if *count == 2 {
                self.add("I4", "error", path, format!("{label} 重复"));
            }
            let key = if u <= v { (u.to_string(), v.to_string()) } else { (v.to_string(), u.to_string()) };
            if kind == "bidirectional" {
                if bidir.contains(&key) || pairs.contains_key(&(v.to_string(), u.to_string())) {
                    self.add(
                        "I4",
                        "error",
                        path,
                        format!("{label} 与反向连线重复（双向边）"),
                    );
                }
                if !bidir.contains(&key) {
                    bidir.push(key);
                }
            } else if bidir.contains(&key) && pairs.contains_key(&(v.to_string(), u.to_string())) {
                self.add("I4", "error", path, format!("{label} 与反向的双向边重复"));
            }

            // I9: 溯源成员必须落在端点子树内，只有双向边允许反向成员。
            let members = e.get("members").and_then(Value::as_array);
            if e.get("auto_contract").is_some() && members.map(|m| m.is_empty()).unwrap_or(true) {
                self.add("I9", "error", path, format!("{label} 有 auto_contract 但没有 members"));
            }
            if let Some(members) = members {
                let u_ids = by_id.get(u).map(subtree_ids).unwrap_or_default();
                let v_ids = by_id.get(v).map(subtree_ids).unwrap_or_default();
                for m in members {
                    let mf = m.get("from").and_then(Value::as_str).unwrap_or("");
                    let mt = m.get("to").and_then(Value::as_str).unwrap_or("");
                    let forward = u_ids.iter().any(|x| x == mf) && v_ids.iter().any(|x| x == mt);
                    let backward = kind == "bidirectional"
                        && v_ids.iter().any(|x| x == mf)
                        && u_ids.iter().any(|x| x == mt);
                    if !(forward || backward) {
                        self.add(
                            "I9",
                            "error",
                            path,
                            format!("{label} 的溯源成员 '{mf} -> {mt}' 不在端点子树内"),
                        );
                    }
                }
            }
        }

        // 递归进超级节点。
        for n in nodes {
            if n.get("status").and_then(Value::as_str) == Some("super_node") {
                let child_path = format!("{path}/{}", node_id(n));
                self.walk(n, &child_path, depth + 1);
            }
        }
    }
}

pub fn validate_graph(graph: &Value, cfg: Option<&Value>) -> Vec<Violation> {
    let mut c = Checker {
        cfg,
        out: Vec::new(),
        seen_ids: std::collections::HashMap::new(),
        max_depth: 0,
    };
    if !graph.get("nodes").map(Value::is_array).unwrap_or(false)
        || !graph.get("edges").map(Value::is_array).unwrap_or(false)
    {
        c.add("I6", "error", "root", "根图缺少 nodes / edges 列表".to_string());
        return c.out;
    }
    c.walk(graph, "root", 0);
    if let Some(cfg) = cfg {
        // I11（软）：嵌套深度超过 preset 上限。
        let limit = cfg.get("max_depth").and_then(Value::as_i64).unwrap_or(2);
        if c.max_depth as i64 > limit {
            let depth = c.max_depth;
            c.add(
                "I11",
                "warning",
                "root",
                format!("嵌套深度 {depth} 超过 preset 上限 {limit}"),
            );
        }
    }
    c.out
}

pub fn invariants_mode() -> String {
    match std::env::var("ARCH_INVARIANTS") {
        Ok(v) => {
            let v = v.trim().to_lowercase();
            if ["off", "warn", "strict"].contains(&v.as_str()) {
                v
            } else {
                "strict".to_string()
            }
        }
        Err(_) => "strict".to_string(),
    }
}

/// 对齐 `enforce`：strict 模式遇到硬违规直接返回错误，什么都不写。
pub fn enforce(graph: &Value, cfg: &Value, mode: &str) -> Result<(), String> {
    let resolved = if ["off", "warn", "strict"].contains(&mode) {
        mode.to_string()
    } else {
        invariants_mode()
    };
    let mode = resolved.as_str();
    if mode == "off" {
        return Ok(());
    }
    let violations = validate_graph(graph, Some(cfg));
    if violations.is_empty() {
        return Ok(());
    }
    let errors: Vec<&Violation> = violations.iter().filter(|v| v.severity == "error").collect();
    if mode == "strict" && !errors.is_empty() {
        let body = errors
            .iter()
            .map(|v| v.to_string())
            .collect::<Vec<_>>()
            .join("\n  - ");
        return Err(format!(
            "图结构校验失败，本次修改未写入：\n  - {body}\nJIT 指令：这是引擎内部错误，不是用户输入问题。先跑 arch doctor 查看完整违规及各自对应的修复命令；需要保留现场时用 arch fork 回退到上一个快照。确实要放行本次修改，可临时设 ARCH_INVARIANTS=warn。"
        ));
    }
    for v in &violations {
        eprintln!("{v} ({})", v.severity);
    }
    Ok(())
}

/// 便捷入口：deep 模式下的写命令都走这里。
pub fn enforce_project(project: &Project, graph: &Value) -> Result<(), String> {
    enforce(graph, &project.config, "")
}
