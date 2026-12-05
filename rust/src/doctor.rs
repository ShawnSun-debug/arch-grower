//! `doctor`：只读健康报告 + 受控修复。
//!
//! 对应 Python `views.op_doctor`。默认绝不写盘；只有 `fix && !dry_run` 才
//! 修复无争议项（自环边、完全重复边、记录里部分失效作用域），并先打快照。

use crate::invariants::{self, Violation};
use crate::model::{self, Project};
use crate::records;
use crate::shadow;
use crate::state;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

const FIX_HINTS: [(&str, &str); 11] = [
    ("I1", "节点 ID 必须全局唯一：用 arch patch 重命名重复的那个"),
    ("I2", "边的两端必须同属一个容器：跨层连线用 connect 重建，或先 fold/unfold 调整层级"),
    ("I3", "不允许自环：用 arch disconnect 去掉 from == to 的边"),
    ("I4", "同一对节点之间只允许一条边：disconnect 去掉重复的，或用 set-edge-contract 改契约"),
    ("I5", "枚举值非法：status / role / kind / topology 只接受常量表内的值，用对应命令重设"),
    ("I6", "super_node 形态非法：折叠与展开必须走 fold / unfold，不要手工增删 children"),
    ("I7", "entry_children / exit_children 必须指向本 super_node 的直接子节点且非空：重新 fold"),
    ("I8", "parent_ports 里有失效 ID：在该子系统内重做一次 fold/unfold 会重建端口；旧图可忽略"),
    ("I9", "边的 members 溯源对不上（通常来自一次折叠）：unfold 后重新 fold"),
    ("I10", "容器结构非法：检查是否缺少 nodes/edges 或 children/inner_edges"),
    ("I11", "嵌套深度超过 preset 上限：用 arch config 放宽 max_depth，或减少一层折叠"),
];

fn text<'a>(v: &'a Value, key: &str) -> &'a str { v.get(key).and_then(Value::as_str).unwrap_or("") }

fn hint(code: &str) -> Option<&'static str> { FIX_HINTS.iter().find(|(c, _)| *c == code).map(|(_, h)| *h) }

fn all_nodes(graph: &Value) -> Vec<Value> {
    fn walk(nodes: &[Value], out: &mut Vec<Value>) {
        for n in nodes { out.push(n.clone()); if let Some(children) = n.get("children").and_then(Value::as_array) { walk(children, out); } }
    }
    let mut out = Vec::new();
    if let Some(nodes) = graph.get("nodes").and_then(Value::as_array) { walk(nodes, &mut out); }
    out
}

fn looks_like_test(path: &str) -> bool {
    let name = Path::new(path).file_name().and_then(|s| s.to_str()).unwrap_or("");
    if name.starts_with("test_") || name.ends_with("_test.py") || name.ends_with("_test.go") || name.ends_with("Test.java") || name.ends_with("Tests.cs") || name.ends_with("Test.cs") { return true; }
    if ["_test.", ".test.", ".spec.", "_spec."].iter().any(|m| name.contains(m)) { return true; }
    let normalized = path.replace('\\', "/");
    let parts: Vec<&str> = normalized.split('/').collect();
    parts[..parts.len().saturating_sub(1)].iter().any(|p| ["tests", "test", "__tests__", "spec"].contains(p))
}

fn evidence_for(project: &Project, graph: &Value) -> Vec<String> {
    let mut out = Vec::new();
    for node in all_nodes(graph) {
        if text(&node, "status") == "super_node" { continue; }
        let st = model::node_state(&node);
        let nid = node.get("id").and_then(Value::as_str).unwrap_or("?");
        if st.impl_level == "built" && st.files.is_empty() {
            out.push(format!("[D1 提示] {nid} 标为 built 但没绑定实现文件 → set-node-state --node {nid} --file-path <路径>"));
        }
        for file in &st.files {
            if !Path::new(file).exists() { out.push(format!("[D2 漂移] {nid} 绑定的实现文件不存在：{file}")); }
        }
        for reference in &st.refs {
            let (doc, anchor) = match reference.split_once('#') { Some((d, a)) => (d, Some(a)), None => (reference.as_str(), None) };
            if doc.is_empty() || !Path::new(doc).exists() { out.push(format!("[D3 漂移] {nid} 的参考文档不存在：{}", if doc.is_empty() { reference } else { doc })); continue; }
            if let Some(anchor) = anchor {
                if !anchor.is_empty() {
                    if let Ok(body) = std::fs::read_to_string(doc) { if !body.contains(anchor) { out.push(format!("[D3 漂移] {nid} 的参考锚点不存在：{reference}")); } }
                }
            }
        }
        let verify_level = match node.get("verify") {
            Some(Value::String(s)) => s.as_str(),
            Some(Value::Object(o)) => o.get("level").and_then(Value::as_str).unwrap_or("none"),
            _ => "none",
        };
        let has_test_ref = st.refs.iter().any(|r| r.starts_with("test:"));
        if ["unit", "api"].contains(&verify_level) && !st.files.is_empty() && !has_test_ref && !st.files.iter().any(|f| looks_like_test(f)) {
            out.push(format!("[D4 提示] {nid} 标为 verify={verify_level}，但没有测试证据（既无 test: 引用，绑定文件里也没有测试文件）→ apply-receipt 时带上 tests，或 set-node-state --node {nid} --add-ref test:<测试文件>::<测试名>"));
        }
    }
    let _ = project;
    out
}

fn orphan_scopes(records_value: Option<&Value>, known: &std::collections::HashSet<String>) -> Vec<String> {
    let mut out = Vec::new();
    let Some(rec) = records_value else { return out; };
    for bucket in ["facts", "open_items"] {
        for item in rec.get(bucket).and_then(Value::as_array).into_iter().flatten() {
            for scope in item.get("scope").and_then(Value::as_array).into_iter().flatten() {
                let s = scope.as_str().unwrap_or("");
                if !s.is_empty() && s != "global" && !known.contains(s) { out.push(format!("{} → {}", text(item, "id"), s)); }
            }
        }
    }
    out
}

fn repair_graph(graph: &mut Value, actions: &mut Vec<String>) {
    fn walk(container: &mut Value, actions: &mut Vec<String>) {
        let key = if container.get("inner_edges").is_some() { "inner_edges" } else { "edges" };
        let edges = container.get(key).and_then(Value::as_array).cloned().unwrap_or_default();
        let mut seen: Vec<(String, String, Option<Value>, Option<Value>)> = Vec::new();
        let mut keep = Vec::new();
        for edge in edges {
            let u = text(&edge, "from").to_string(); let v = text(&edge, "to").to_string();
            if !u.is_empty() && u == v { actions.push(format!("删除自环边 {u} → {v}")); continue; }
            let first = seen.iter().find(|(a, b, _, _)| *a == u && *b == v);
            if let Some((_, _, kind, contract)) = first {
                if *kind == edge.get("kind").cloned() && *contract == edge.get("contract").cloned() { actions.push(format!("删除重复边 {u} → {v}")); continue; }
                actions.push(format!("重复边 {u} → {v} 契约不同，需人工")); keep.push(edge); continue;
            }
            seen.push((u, v, edge.get("kind").cloned(), edge.get("contract").cloned()));
            keep.push(edge);
        }
        if keep.len() != container.get(key).and_then(Value::as_array).map(|a| a.len()).unwrap_or(0) { container.as_object_mut().unwrap().insert(key.to_string(), Value::Array(keep)); }
        let nkey = if container.get("children").is_some() { "children" } else { "nodes" };
        if let Some(items) = container.get_mut(nkey).and_then(Value::as_array_mut) { for n in items { if n.get("children").is_some() { walk(n, actions); } } }
    }
    walk(graph, actions);
}

fn repair_records(rec: &mut Value, known: &std::collections::HashSet<String>, actions: &mut Vec<String>) {
    for bucket in ["facts", "open_items"] {
        if let Some(items) = rec.get_mut(bucket).and_then(Value::as_array_mut) {
            for item in items {
                let scopes = item.get("scope").and_then(Value::as_array).cloned().unwrap_or_default();
                let stale: Vec<String> = scopes.iter().filter_map(Value::as_str).filter(|s| !s.is_empty() && *s != "global" && !known.contains(*s)).map(str::to_string).collect();
                if stale.is_empty() { continue; }
                let kept: Vec<Value> = scopes.into_iter().filter(|s| !stale.contains(&s.as_str().unwrap_or("").to_string())).collect();
                if kept.is_empty() { actions.push(format!("{} 作用域全部失效（{}），需人工 rescope", text(item, "id"), stale.join("、"))); }
                else { item["scope"] = Value::Array(kept); actions.push(format!("{} 移除失效作用域 {}", text(item, "id"), stale.join("、"))); }
            }
        }
    }
}

fn which(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path) {
        let candidate = dir.join(name);
        if candidate.is_file() { return Some(candidate); }
        #[cfg(windows)] for ext in ["exe", "cmd", "bat"] { let candidate = dir.join(format!("{name}.{ext}")); if candidate.is_file() { return Some(candidate); } }
    }
    None
}

pub struct DoctorArgs { pub fix: bool, pub yes: bool }

pub fn doctor(project: &Project, args: &DoctorArgs) -> Result<String, String> {
    let graph = project.graph.clone();
    let violations: Vec<Violation> = invariants::validate_graph(&graph, Some(&project.config));
    let errors: Vec<&Violation> = violations.iter().filter(|v| v.severity == "error").collect();
    let softs: Vec<&Violation> = violations.iter().filter(|v| v.severity != "error").collect();
    let mode = invariants::invariants_mode();
    let mut out = vec!["# arch doctor".to_string(), String::new(), format!("## 图结构 (ARCH_INVARIANTS={mode})")];
    if violations.is_empty() { out.push("OK：没有发现违规。".to_string()); }
    else {
        out.push(format!("{} 个硬错误 / {} 个软告警", errors.len(), softs.len()));
        for v in errors.iter().chain(softs.iter()) {
            out.push(format!("- {v} [{}]", v.severity));
            if let Some(h) = hint(v.code) { out.push(format!("  → {h}")); }
        }
        if mode != "strict" { out.push(String::new()); out.push("注意：warn 模式下这些违规仍会被写盘并打快照。修完后可用 ARCH_INVARIANTS=strict 让引擎直接拦截。".to_string()); }
    }
    out.push(String::new());
    let known: std::collections::HashSet<String> = all_nodes(&graph).into_iter().flat_map(|n| {
        let mut v = Vec::new(); if !text(&n, "id").is_empty() { v.push(text(&n, "id").to_string()); } if !text(&n, "stage").is_empty() { v.push(text(&n, "stage").to_string()); } v
    }).collect();
    let records_value = project.records.clone();
    let orphans = orphan_scopes(records_value.as_ref(), &known);
    out.push(String::new());
    let evidence = evidence_for(project, &graph);
    out.push("## 实现证据".to_string());
    if evidence.is_empty() { out.push("OK：已绑定的实现文件与文档引用都真实存在。".to_string()); } else { out.extend(evidence.into_iter().map(|x| format!("- {x}"))); }
    out.push("## 记录作用域".to_string());
    if orphans.is_empty() { out.push("OK：没有失效作用域。".to_string()); }
    else { out.push(format!("{} 条作用域指向已不存在的节点/阶段：", orphans.len())); out.extend(orphans.into_iter().map(|x| format!("- {x}"))); out.push("  → 用 arch rescope --id <记录ID> --scope <新作用域> 修正".to_string()); }
    out.push(String::new());
    out.push("## 运行环境".to_string());
    out.push(format!("- git：{}", if which("git").is_some() { "可用" } else { "缺失（快照与 fork 不可用）" }));
    out.push(format!("- 影子快照：{}", if shadow::enabled(&project.dir) { "开启" } else { "关闭（ARCH_SHADOW=off）" }));
    if let Some(found) = which("arch") {
        let stem = found.file_stem().and_then(|s| s.to_str()).unwrap_or("").to_lowercase();
        if !stem.starts_with("arch-grower") {
            out.push(format!("- 命令入口：PATH 上的 `arch` 是别的程序（{}），不是本工具；照着简写敲会打印机器架构并以 0 退出、看起来像成功。请用 `arch-grower` 或 `python .arch/scripts/arch_cli.py`。", found.display()));
        }
    }
    let mut planned_graph = graph.clone();
    let mut graph_actions = Vec::new();
    repair_graph(&mut planned_graph, &mut graph_actions);
    let mut planned_records = records_value.clone();
    let mut record_actions = Vec::new();
    if let Some(rec) = planned_records.as_mut() { repair_records(rec, &known, &mut record_actions); }
    let mut actions = graph_actions;
    actions.extend(record_actions);
    let (touchable, manual): (Vec<String>, Vec<String>) = actions.into_iter().partition(|a| !a.contains("需人工"));
    if !touchable.is_empty() || !manual.is_empty() {
        out.push(String::new()); out.push("## 可自动修复".to_string());
        for a in &touchable { out.push(format!("- {a}")); }
        for a in &manual { out.push(format!("- {a}")); }
        if !args.fix { out.push("  → 加 --fix 看 dry-run 结果，加 --fix --yes 落盘。".to_string()); }
    }
    if args.fix && !touchable.is_empty() {
        if !args.yes {
            out.push(format!("  （dry-run：以上 {} 项未落盘，加 --yes 执行。）", touchable.len()));
        } else {
            let mut fixed = graph;
            let mut ignored = Vec::new();
            repair_graph(&mut fixed, &mut ignored);
            let cfg = project.config.clone();
            let step = fixed.get("step").and_then(Value::as_i64).unwrap_or(0) + 1;
            fixed["step"] = json!(step);
            invariants::enforce(&fixed, &cfg, "")?;
            let rev = fixed.get("rev").and_then(Value::as_i64).unwrap_or(0) + 1;
            fixed["rev"] = json!(rev);
            let tag = format!("doctor-s{:02}", step);
            state::write_json_atomic(&project.dir.join("graph.json"), &fixed)?;
            shadow::commit(&project.dir, &tag, "doctor fix")?;
            if let Some(mut rec) = planned_records {
                let mut ignored = Vec::new();
                repair_records(&mut rec, &known, &mut ignored);
                records::save_in(&project.dir, rec)?;
            }
            out.push(format!("  ✅ 已修复 {} 项（写盘前已打快照）。", touchable.len()));
        }
    }
    Ok(out.join("\n"))
}
