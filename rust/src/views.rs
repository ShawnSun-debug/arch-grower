//! 只读视图。P1 先做 `status`，逐行对齐 Python 输出（对拍用例在
//! `rust/tests/status.rs`）。

use crate::model::{self, Project};
use serde_json::Value;

const NOT_MIGRATED_HINT: &str = "[RECORDS_NOT_MIGRATED] 本项目的 ground_truth.md / graveyard.md 还是旧格式，focus 与 export-task 会全文拼接。征得用户同意后运行 arch migrate-records：原文会切块存为待处理记录，再按 SKILL.md「迁移旧项目」逐条分类，之后 focus 只带与当前节点相关的内容。";

/// 与 Python `op_status` 同构：逐节拼接，不做二次排版。
pub fn status(project: &Project) -> String {
    let mode = project.mode();
    let topology = project.topology();
    let preset = project
        .config
        .get("preset")
        .and_then(Value::as_str)
        .unwrap_or("standard")
        .to_string();
    let step = project.graph.get("step").and_then(Value::as_i64).unwrap_or(0);

    let nodes = project.nodes();
    let mut out: Vec<String> = Vec::new();
    out.push(format!("=== 项目状态 · step {step} ==="));
    out.push(format!(
        "模式、拓扑与预设：mode={mode} · topology={topology} · preset={preset} · 嵌套深度 {}/{} · 链长上限 {}",
        subtree_depth(project),
        project.config_i64("max_depth"),
        project.config_i64("max_chain_len")
    ));

    let solid = nodes.iter().filter(|n| model::is_solid(n)).count();
    let hole = nodes
        .iter()
        .filter(|n| n.get("status").and_then(Value::as_str) == Some("hole"))
        .count();
    let fog = nodes
        .iter()
        .filter(|n| n.get("status").and_then(Value::as_str) == Some("fog"))
        .count();
    let folded = nodes
        .iter()
        .filter(|n| n.get("status").and_then(Value::as_str) == Some("super_node"))
        .count();
    out.push(format!(
        "节点：已确定 {solid} · 待定 {hole} · 储备 {fog} · 折叠模块 {folded}"
    ));

    // 实现进度 / 验证程度：按逆序输出，未出现的档位也要给 0。
    let mut impl_counts: Vec<(&str, usize)> = model::IMPL_LEVELS
        .iter()
        .map(|k| (*k, 0usize))
        .collect();
    let mut verify_counts: Vec<(&str, usize)> = model::VERIFY_LEVELS
        .iter()
        .map(|k| (*k, 0usize))
        .collect();
    for n in nodes.iter().filter(|n| model::is_solid(n)) {
        let st = model::node_state(n);
        if let Some(slot) = impl_counts.iter_mut().find(|(k, _)| *k == st.impl_level) {
            slot.1 += 1;
        }
        if let Some(slot) = verify_counts.iter_mut().find(|(k, _)| *k == st.verify_level) {
            slot.1 += 1;
        }
    }
    let impl_line: Vec<String> = impl_counts
        .iter()
        .rev()
        .map(|(k, n)| format!("{} {}", model::impl_text(k), n))
        .collect();
    out.push(format!(
        "实现进度（已确定节点，含折叠子节点）：{}",
        impl_line.join(" · ")
    ));
    let verify_line: Vec<String> = verify_counts
        .iter()
        .rev()
        .map(|(k, n)| format!("{} {}", model::verify_text(k), n))
        .collect();
    out.push(format!("验证程度：{}", verify_line.join(" · ")));

    out.extend(warnings(project));
    out.push("--- 节点明细 ---".to_string());
    for n in &nodes {
        out.push(describe(n, 0));
    }

    out.push("--- 记录 ---".to_string());
    if project.records().is_none() {
        out.push(NOT_MIGRATED_HINT.to_string());
        return out.join("\n");
    }

    let facts = project.records_array("facts");
    let superseded: Vec<&str> = facts
        .iter()
        .filter_map(|f| f.get("supersedes").and_then(Value::as_str))
        .collect();
    let active: Vec<&Value> = facts
        .iter()
        .filter(|f| {
            !superseded.contains(&f.get("id").and_then(Value::as_str).unwrap_or(""))
        })
        .copied()
        .collect();
    let n_global = active.iter().filter(|f| is_global(f)).count();
    let (used, limit) = global_budget(project);
    out.push(format!(
        "事实：生效 {} 条（global {} 条 / {} 字符，上限 {}；节点/阶段 {} 条），已被取代 {} 条",
        active.len(),
        n_global,
        used,
        limit,
        active.len() - n_global,
        facts.len() - active.len()
    ));
    out.push(format!(
        "墓志：{} 条",
        project.records_array("graveyard").len()
    ));

    let opens: Vec<&Value> = project
        .records_array("open_items")
        .into_iter()
        .filter(|o| o.get("status").and_then(Value::as_str) != Some("resolved"))
        .collect();
    let blocking: Vec<&Value> = opens
        .iter()
        .filter(|o| o.get("blocking").and_then(Value::as_bool).unwrap_or(false))
        .copied()
        .collect();
    let users = opens
        .iter()
        .filter(|o| o.get("owner").and_then(Value::as_str) == Some("user"))
        .count();
    let agents = opens
        .iter()
        .filter(|o| o.get("owner").and_then(Value::as_str) == Some("agent"))
        .count();
    out.push(format!(
        "待办项：未关闭 {} 条（卡开发 {}；用户 {} / 代理 {}），已解决 {} 条",
        opens.len(),
        blocking.len(),
        users,
        agents,
        project.records_array("open_items").len() - opens.len()
    ));
    out.extend(blocking.iter().map(|o| open_line(o)));

    if let Some(warn) = budget_warning(project) {
        out.push(warn);
    }
    if let Some(orphans) = orphan_scopes(project) {
        out.push(orphans);
    }
    out.join("\n")
}

fn describe(node: &Value, depth: usize) -> String {
    let pad = "  ".repeat(depth);
    let id = model::node_id(node);
    let state = node.get("status").and_then(Value::as_str).unwrap_or("");
    let st = model::node_state(node);
    let mut extra: Vec<String> = Vec::new();
    if let Some(role) = node.get("role").and_then(Value::as_str) {
        if !role.is_empty() {
            extra.push(format!("role:{role}"));
        }
    }
    if !st.files.is_empty() {
        extra.push(format!("文件 {}", st.files.len()));
    }
    if !st.refs.is_empty() {
        extra.push(format!("引用 {}", st.refs.len()));
    }
    let state_text = if state == "solid" {
        format!(
            "{} · {}",
            model::impl_text(&st.impl_level),
            model::verify_text(&st.verify_level)
        )
    } else {
        match state {
            "hole" => "待定".to_string(),
            "fog" => "储备".to_string(),
            other => other.to_string(),
        }
    };
    let suffix = if extra.is_empty() {
        String::new()
    } else {
        format!(" · {}", extra.join(" · "))
    };
    format!("{pad}{id} [{state}] {state_text}{suffix}")
}

fn subtree_depth(project: &Project) -> i64 {
    // P1：还没有超级节点内部图，嵌套深度恒为 0；P2 随折叠一起实现。
    if project
        .nodes()
        .iter()
        .any(|n| n.get("status").and_then(Value::as_str) == Some("super_node"))
    {
        1
    } else {
        0
    }
}

pub fn is_global(record: &Value) -> bool {
    // Python `_is_global`: `"global" in (record.get("scope") or ["global"])`。
    // 缺省 scope 与空数组都按 global 处理，否则空作用域事实会从 focus 中漏掉。
    match record.get("scope").and_then(Value::as_array) {
        Some(scopes) => scopes.is_empty() || scopes.iter().any(|s| s.as_str() == Some("global")),
        None => true,
    }
}

fn global_budget(project: &Project) -> (usize, i64) {
    let limit = project.config_i64("global_fact_char_limit");
    // P1：只统计 global 事实的渲染长度，逐条按 `_fact_line` 的可见部分计。
    let used: usize = project
        .records_array("facts")
        .iter()
        .filter(|f| is_global(f))
        .map(|f| fact_line(f, false).chars().count())
        .sum();
    (used, limit)
}

fn scope_text(scopes: Option<&Value>) -> String {
    match scopes.and_then(Value::as_array) {
        Some(a) => {
            let joined = a
                .iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(", ");
            if joined.is_empty() {
                "global".to_string()
            } else {
                joined
            }
        }
        None => "global".to_string(),
    }
}

fn indent(text: &str, pad: &str) -> String {
    text.split('\n')
        .map(|l| format!("{pad}{l}"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// 对齐 `_fact_line`：`- [GT-x] 文本 -> 架构约束：xxx（作用域 …；来源 …；取代 …）`
pub fn fact_line(fact: &Value, show_scope: bool) -> String {
    let id = fact.get("id").and_then(Value::as_str).unwrap_or("");
    let text = fact.get("text").and_then(Value::as_str).unwrap_or("");
    let mut line = format!("- [{id}] {text}");
    if let Some(constraint) = fact.get("constraint").and_then(Value::as_str) {
        if !constraint.is_empty() {
            line.push_str(&format!(" -> 架构约束：{constraint}"));
        }
    }
    let mut meta: Vec<String> = Vec::new();
    if show_scope && !is_global(fact) {
        meta.push(format!("作用域 {}", scope_text(fact.get("scope"))));
    }
    if let Some(source) = fact.get("source").and_then(Value::as_str) {
        if !source.is_empty() {
            meta.push(format!("来源 {source}"));
        }
    }
    if let Some(items) = fact.get("supersedes").and_then(Value::as_array) {
        let ids: Vec<&str> = items.iter().filter_map(Value::as_str).collect();
        if !ids.is_empty() {
            meta.push(format!("取代 {}", ids.join(", ")));
        }
    }
    if !meta.is_empty() {
        line.push_str(&format!("（{}）", meta.join("；")));
    }
    if let Some(detail) = fact.get("detail").and_then(Value::as_str) {
        if !detail.is_empty() {
            line.push('\n');
            line.push_str(&indent(detail, "  "));
        }
    }
    line
}

/// 对齐 `_grave_line`。
pub fn grave_line(g: &Value) -> String {
    let node = g.get("node").and_then(Value::as_str).unwrap_or("");
    let scheme = g.get("scheme").and_then(Value::as_str).unwrap_or("");
    let reason = g.get("reason").and_then(Value::as_str).unwrap_or("");
    let mut line = format!("- ❌ [节点 {node} / {scheme}] 废弃原因：{reason}");
    if let Some(detail) = g.get("detail").and_then(Value::as_str) {
        if !detail.is_empty() {
            line.push('\n');
            line.push_str(&indent(detail, "  "));
        }
    }
    line
}

pub fn open_line(o: &Value) -> String {
    let scope = scope_text(o.get("scope"));
    let kind = o.get("kind").and_then(Value::as_str).unwrap_or("");
    let owner = o.get("owner").and_then(Value::as_str).unwrap_or("");
    let mut meta = vec![scope, model::kind_text(kind).to_string(), model::owner_text(owner).to_string()];
    if o.get("blocking").and_then(Value::as_bool).unwrap_or(false) {
        meta.push("卡开发".to_string());
    }
    format!(
        "- [{}] {}（{}）",
        o.get("id").and_then(Value::as_str).unwrap_or(""),
        o.get("question").and_then(Value::as_str).unwrap_or(""),
        meta.join(" · ")
    )
}

fn budget_warning(project: &Project) -> Option<String> {
    let (used, limit) = global_budget(project);
    if used <= limit as usize {
        return None;
    }
    Some(format!(
        "[GLOBAL_FACTS_OVER_BUDGET] global 事实共 {used} 字符，超过上限 {limit}（每次 focus 都会带上）。"
    ))
}

fn orphan_scopes(project: &Project) -> Option<String> {
    let nodes = project.nodes();
    let ids: Vec<&str> = nodes.iter().map(|n| model::node_id(n)).collect();
    let stages: Vec<&str> = nodes
        .iter()
        .filter_map(|n| n.get("stage").and_then(Value::as_str))
        .collect();
    let mut orphans: Vec<String> = Vec::new();
    for rec in project
        .records_array("facts")
        .into_iter()
        .chain(project.records_array("open_items"))
    {
        if let Some(scopes) = rec.get("scope").and_then(Value::as_array) {
            for s in scopes.iter().filter_map(Value::as_str) {
                if s != "global" && !ids.contains(&s) && !stages.contains(&s) {
                    let id = rec.get("id").and_then(Value::as_str).unwrap_or("");
                    orphans.push(format!("{id}→{s}"));
                }
            }
        }
    }
    for g in project.records_array("graveyard") {
        let node = g.get("node").and_then(Value::as_str).unwrap_or("");
        if !ids.contains(&node) {
            orphans.push(format!(
                "{}→{}",
                g.get("id").and_then(Value::as_str).unwrap_or(""),
                node
            ));
        }
    }
    if orphans.is_empty() {
        None
    } else {
        Some(format!(
            "[ORPHAN_SCOPES] 以下记录指向图中已不存在的节点或阶段：{}（可用 rescope 改正）",
            orphans.join(", ")
        ))
    }
}

/// 护栏告警。P1 只覆盖不依赖超级节点内部图的几类。
pub fn warnings(project: &Project) -> Vec<String> {
    let nodes = project.nodes();
    let mut warnings: Vec<String> = Vec::new();
    let holes = nodes
        .iter()
        .filter(|n| n.get("status").and_then(Value::as_str) == Some("hole"))
        .count() as i64;
    let max_holes = project.config_i64("max_active_holes");
    if holes > max_holes {
        warnings.push(format!(
            "[TOO_MANY_ACTIVE_HOLES] 待定节点 {holes} 个，超过上限 {max_holes}，先把现有洞收掉再开新的。"
        ));
    }
    let chain = longest_primary_chain(project);
    let max_chain = project.config_i64("max_chain_len");
    if chain > max_chain {
        warnings.push(format!(
            "[CHAIN_TOO_LONG] 最长主链 {chain} 个节点，超过 preset 上限 {max_chain}。"
        ));
    }
    let (hub, deg) = max_active_degree(project);
    let max_hub = project.config_i64("max_hub_degree");
    if deg > max_hub {
        let mut w = format!(
            "[HUB_OVERLOADED] 节点 '{hub}' 连接了 {deg} 个活跃邻居（preset 上限 {max_hub}），建议把同类分支收拢为子系统超级节点，或用 arch_config --max-hub-degree 调整。"
        );
        if project.mode() == "basic" {
            w.push_str("（折叠 / 子系统属于 advanced 模式：确需时先征得用户同意 arch config --mode advanced）");
        }
        warnings.push(w);
    }
    warnings
}

fn active_edges(project: &Project) -> Vec<(String, String, String)> {
    project
        .graph
        .get("edges")
        .and_then(Value::as_array)
        .map(|es| {
            es.iter()
                .map(|e| {
                    (
                        e.get("from").and_then(Value::as_str).unwrap_or("").to_string(),
                        e.get("to").and_then(Value::as_str).unwrap_or("").to_string(),
                        e.get("kind")
                            .and_then(Value::as_str)
                            .unwrap_or("primary")
                            .to_string(),
                    )
                })
                .collect()
        })
        .unwrap_or_default()
}

fn longest_primary_chain(project: &Project) -> i64 {
    let active: Vec<String> = project
        .nodes()
        .iter()
        .filter(|n| n.get("status").and_then(Value::as_str) != Some("fog"))
        .map(|n| model::node_id(n).to_string())
        .collect();
    if active.is_empty() {
        return 0;
    }
    let edges: Vec<(String, String)> = active_edges(project)
        .into_iter()
        .filter(|(_, _, kind)| kind == "primary")
        .map(|(u, v, _)| (u, v))
        .filter(|(u, v)| u != v && active.contains(u) && active.contains(v))
        .collect();
    // 动态规划求最长路径（图是 DAG；有环时按访问栈截断）。
    let mut best = 0;
    for start in &active {
        let len = walk(&edges, start, &mut Vec::new());
        best = best.max(len);
    }
    best
}

fn walk(edges: &[(String, String)], at: &str, stack: &mut Vec<String>) -> i64 {
    if stack.iter().any(|s| s == at) {
        return 0;
    }
    stack.push(at.to_string());
    let mut best = 1;
    for (u, v) in edges {
        if u == at {
            let n = 1 + walk(edges, v, stack);
            best = best.max(n);
        }
    }
    stack.pop();
    best
}

fn max_active_degree(project: &Project) -> (String, i64) {
    let active: Vec<String> = project
        .nodes()
        .iter()
        .filter(|n| n.get("status").and_then(Value::as_str) != Some("fog"))
        .map(|n| model::node_id(n).to_string())
        .collect();
    let mut best_id = String::new();
    let mut best = 0i64;
    for id in &active {
        let mut nbrs: Vec<&String> = Vec::new();
        for (u, v, _) in active_edges(project) {
            if &u == id && active.contains(&v) && v != *id && !nbrs.contains(&&v) {
                nbrs.push(active.iter().find(|x| **x == v).unwrap());
            }
            if &v == id && active.contains(&u) && u != *id && !nbrs.contains(&&u) {
                nbrs.push(active.iter().find(|x| **x == u).unwrap());
            }
        }
        let deg = nbrs.len() as i64;
        if deg > best {
            best = deg;
            best_id = id.clone();
        }
    }
    (best_id, best)
}
