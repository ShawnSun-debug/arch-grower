//! MCP stdio 服务端：与 `scripts/arch_mcp.py` 的工具面保持一致。
//!
//! 工具清单来自构建期内嵌的 `assets/mcp_tools.json`（由 Python 版导出），
//! 因此 schema 与 Python 逐字段一致；`tools/call` 走参数映射，转发到本二进制的
//! 同名子命令，已移植与未移植命令的边界由这里的映射表决定。

use serde_json::{json, Map, Value};
use std::io::{BufRead, Write};

/// 与 Python 版一致的 34 个工具。
pub fn tools() -> Value {
    serde_json::from_str(include_str!("../assets/mcp_tools.json"))
        .expect("mcp_tools.json 必须是合法 JSON")
}

fn text_result(text: String, is_error: bool) -> Value {
    json!({
        "content": [{"type": "text", "text": text}],
        "isError": is_error,
    })
}

fn param_str<'a>(args: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    args.get(key).and_then(Value::as_str)
}

/// JS 侧常用的驼峰/下划线别名统一成 CLI 参数名。
fn scope_flag_is_in(tool: &str) -> bool {
    matches!(
        tool,
        "arch_focus"
            | "arch_collapse"
            | "arch_connect"
            | "arch_disconnect"
            | "arch_add_node"
            | "arch_add_fog"
            | "arch_deactivate"
            | "arch_activate"
            | "arch_fold"
            | "arch_promote"
            | "arch_unfold"
            | "arch_patch"
            | "arch_export_task"
            | "arch_commit_node"
            | "arch_sync_manual"
            | "arch_reset_node"
    )
}

/// MCP 参数名 → CLI 旗标。只在这里维护差异，避免每个工具手写一份 argv。
fn flag_for(tool: &str, key: &str) -> Option<String> {
    let mapped = match key {
        "state_dir" | "action" => return None,
        "receipt" if tool == "arch_apply_receipt" => return None,
        "attach" if tool == "arch_unfold" => return None,
        "ops" if tool == "arch_patch" => return None,
        "fact_id" => "fact",
        "from_tag" if tool == "arch_fork" => "tag",
        "tag" if tool == "arch_fork" => "tag",
        "node_id" => "node",
        "from_node" => "from",
        "to_node" => "to",
        "after_node" => "after",
        "before_node" => "before",
        "node_type" => "type",
        "diagram_type" => "type",
        "source_type" => "type",
        "out_path" => "out",
        "file_paths" => "file-path",
        "add_refs" => "add-ref",
        "drop_refs" => "drop-ref",
        "include_resolved" => "all",
        "apply" if tool == "arch_doctor" => "yes",
        "super_id" if tool == "arch_fold" => "id",
        "node_ids" if tool == "arch_fold" => "nodes",
        "scope" if scope_flag_is_in(tool) => "in",
        _ => key,
    };
    Some(format!("--{}", mapped.replace('_', "-")))
}

fn translate_args(tool: &str, args: &Map<String, Value>) -> Vec<String> {
    let mut out = Vec::new();
    let mut handled: Vec<&str> = vec!["state_dir", "action"];
    if tool == "arch_apply_receipt" {
        handled.push("receipt");
    }
    if tool == "arch_unfold" {
        handled.push("attach");
    }
    if tool == "arch_patch" {
        handled.push("ops");
        if let Some(ops) = args.get("ops") {
            if let Ok(text) = serde_json::to_string(ops) {
                out.push("--ops".to_string());
                out.push(text);
            }
        }
    }
    for (key, value) in args {
        if handled.contains(&key.as_str()) {
            continue;
        }
        let Some(flag) = flag_for(tool, key) else { continue };
        match value {
            Value::String(s) if s.trim().is_empty() => {}
            Value::String(s) => {
                out.push(flag);
                out.push(s.clone());
            }
            Value::Bool(true) => out.push(flag),
            Value::Bool(false) | Value::Null => {}
            Value::Number(n) => {
                out.push(flag);
                out.push(n.to_string());
            }
            Value::Array(items) if tool == "arch_fold" && key == "node_ids" => {
                let values: Vec<&str> = items.iter().filter_map(Value::as_str).collect();
                if !values.is_empty() {
                    out.push(flag);
                    out.push(values.join(","));
                }
            }
            Value::Array(items) => {
                for item in items {
                    if let Some(s) = item.as_str() {
                        out.push(flag.clone());
                        out.push(s.to_string());
                    }
                }
            }
            Value::Object(_) => {}
        }
    }
    if tool == "arch_unfold" {
        if let Some(Value::Object(pairs)) = args.get("attach") {
            let values: Vec<String> = pairs
                .iter()
                .filter_map(|(neighbour, child)| child.as_str().map(|child| format!("{neighbour}={child}")))
                .collect();
            if !values.is_empty() {
                out.push("--attach".to_string());
                out.push(values.join(","));
            }
        }
    }
    out
}

/// 工具名 → CLI 子命令前缀；`None` 表示尚未移植。
///
/// `arch_export_ir` 已在 `export-ir` 子命令中实现（见 `archify_ir.rs`），
/// 本表与 `assets/mcp_tools.json` 均已登记。注意它只支持 `architecture`：
/// `sequence` 尚未移植到本二进制，`export-ir --type sequence` 会明确报错，
/// 不会静默退化成架构图。
fn command_for(tool: &str, args: &Map<String, Value>) -> Option<Vec<String>> {
    let base: &[&str] = match tool {
        "arch_status" => &["status"],
        "arch_init" => &["init"],
        "arch_focus" => &["focus"],
        "arch_collapse" => &["collapse"],
        "arch_connect" => &["connect"],
        "arch_disconnect" => &["disconnect"],
        "arch_set_edge_contract" => &["set-edge-contract"],
        "arch_add_node" => &["add-node"],
        "arch_add_fog" => &["add-node", "--status", "fog"],
        "arch_deactivate" => &["deactivate"],
        "arch_activate" => &["activate"],
        "arch_fold" => &["fold"],
        "arch_promote" => &["promote"],
        "arch_unfold" => &["unfold"],
        "arch_patch" => &["patch"],
        "arch_verify" => &["verify"],
        "arch_set_node_state" => &["set-node-state"],
        "arch_facts" => &["facts"],
        "arch_doctor" => &["doctor"],
        "arch_config" => &["config"],
        "arch_graveyard_add" => &["graveyard", "add"],
        "arch_export_ui" => &["export-ui"],
        "arch_export_ir" => &["export-ir"],
        "arch_open" => &["open"],
        "arch_rescope" => &["rescope"],
        "arch_legacy" => &["legacy"],
        "arch_ground" => &["ground"],
        "arch_migrate_records" => &["migrate-records"],
        "arch_export_task" => &["export-task"],
        "arch_commit_node" => &["commit-node"],
        "arch_sync_manual" => &["sync-manual"],
        "arch_reset_node" => &["reset-node"],
        "arch_fork" => &["fork"],
        _ => return None,
    };
    let mut argv: Vec<String> = base.iter().map(|s| s.to_string()).collect();
    if tool == "arch_open" {
        let action = param_str(args, "action").unwrap_or("list");
        argv.push(action.to_string());
    }
    if tool == "arch_legacy" {
        let action = param_str(args, "action").unwrap_or("list");
        argv.push(action.to_string());
    }
    Some(argv)
}

fn run_cli(argv: &[String]) -> Result<String, String> {
    let exe = std::env::current_exe().map_err(|e| format!("定位当前可执行文件失败：{e}"))?;
    let mut cmd = std::process::Command::new(exe);
    cmd.args(argv);
    if let Ok(dir) = std::env::var("ARCH_STATE_DIR") {
        if !dir.trim().is_empty() {
            cmd.args(["--state-dir", dir.trim()]);
        }
    }
    cmd.env(
        "PYTHONIOENCODING",
        std::env::var("PYTHONIOENCODING").unwrap_or_default(),
    );
    let output = cmd
        .output()
        .map_err(|e| format!("执行 arch-grower 失败：{e}"))?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).trim_end().to_string())
    } else {
        let err = String::from_utf8_lossy(&output.stderr).trim_end().to_string();
        let err = err.strip_prefix("ERROR: ").unwrap_or(&err).to_string();
        Err(if err.is_empty() {
            format!("命令执行失败（退出码 {:?}）。", output.status.code())
        } else {
            err
        })
    }
}

fn call_tool(name: &str, args: &Map<String, Value>) -> Value {
    if name == "arch_apply_receipt" {
        let Some(receipt) = args.get("receipt") else {
            return text_result("工具 arch_apply_receipt 缺少必填参数：receipt。".to_string(), true);
        };
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let path = std::env::temp_dir().join(format!("arch-receipt-{}-{nanos}.json", std::process::id()));
        let text = match serde_json::to_string_pretty(receipt) {
            Ok(text) => text,
            Err(err) => return text_result(format!("回执序列化失败：{err}"), true),
        };
        if let Err(err) = std::fs::write(&path, text) {
            return text_result(format!("写临时回执失败：{err}"), true);
        }
        let mut argv = vec!["apply-receipt".to_string(), path.display().to_string()];
        if args.get("force").and_then(Value::as_bool).unwrap_or(false) {
            argv.push("--force".to_string());
        }
        let result = run_cli(&argv);
        let _ = std::fs::remove_file(path);
        return match result {
            Ok(text) => text_result(text, false),
            Err(msg) => text_result(msg, true),
        };
    }
    if name == "arch_bootstrap" {
        return text_result(
            "插件已自带 Rust 引擎，无需 bootstrap Python 脚本。直接调用 arch_init 初始化项目即可；如需显式引擎路径，可设置 ARCH_GROWER_BIN。".to_string(),
            false,
        );
    }
    let Some(mut argv) = command_for(name, args) else {
        return text_result(
            format!("[NOT_PORTED] {name} 尚未移植到 Rust 引擎。"),
            true,
        );
    };
    argv.extend(translate_args(name, args));
    match run_cli(&argv) {
        Ok(text) => text_result(text, false),
        Err(msg) => text_result(msg, true),
    }
}

fn response(id: Value, result: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "result": result})
}

fn error_response(id: Value, code: i64, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}

/// 处理一行 JSON-RPC；通知（无 id）返回 `None`。
pub fn handle_request(line: &str) -> Option<Value> {
    let request: Value = match serde_json::from_str(line) {
        Ok(v) => v,
        Err(e) => {
            return Some(error_response(
                Value::Null,
                -32700,
                &format!("Parse error: {e}"),
            ))
        }
    };
    let id = request.get("id").cloned();
    let method = request.get("method").and_then(Value::as_str).unwrap_or("");
    let params = request
        .get("params")
        .cloned()
        .unwrap_or_else(|| Value::Object(Map::new()));
    if method.starts_with("notifications/") {
        return None;
    }
    let Some(id) = id else {
        return None;
    };
    let result = match method {
        "initialize" => json!({
            "protocolVersion": "2024-11-05",
            "capabilities": {"tools": {"listChanged": true}},
            "serverInfo": {"name": "arch-grower", "version": env!("CARGO_PKG_VERSION")},
        }),
        "ping" => json!({}),
        "tools/list" => json!({"tools": tools()}),
        "tools/call" => {
            let name = params
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let arguments = params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| Value::Object(Map::new()));
            let args = arguments.as_object().cloned().unwrap_or_default();
            return Some(response(id, call_tool(&name, &args)));
        }
        _ => {
            return Some(error_response(
                id,
                -32601,
                &format!("Method not found: {method}"),
            ))
        }
    };
    Some(response(id, result))
}

/// 阻塞式 stdio 循环：逐行读请求、写响应。
pub fn run_stdio() -> Result<(), String> {
    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout();
    for line in stdin.lock().lines() {
        let line = line.map_err(|e| format!("读 stdin 失败：{e}"))?;
        if line.trim().is_empty() {
            continue;
        }
        if let Some(resp) = handle_request(&line) {
            let text = serde_json::to_string(&resp).map_err(|e| format!("序列化响应失败：{e}"))?;
            writeln!(stdout, "{text}").map_err(|e| format!("写 stdout 失败：{e}"))?;
            stdout.flush().map_err(|e| format!("刷新 stdout 失败：{e}"))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| value.to_string()).collect()
    }

    #[test]
    fn scope_maps_to_in_only_for_structural_commands() {
        assert_eq!(flag_for("arch_focus", "scope").as_deref(), Some("--in"));
        assert_eq!(flag_for("arch_fold", "scope").as_deref(), Some("--in"));
        assert_eq!(flag_for("arch_verify", "scope").as_deref(), Some("--scope"));
        assert_eq!(flag_for("arch_open", "scope").as_deref(), Some("--scope"));
        assert_eq!(flag_for("arch_rescope", "scope").as_deref(), Some("--scope"));
    }

    #[test]
    fn field_aliases_match_cli_flags() {
        assert_eq!(flag_for("arch_collapse", "node_type").as_deref(), Some("--type"));
        assert_eq!(flag_for("arch_export_ui", "out_path").as_deref(), Some("--out"));
        assert_eq!(flag_for("arch_doctor", "apply").as_deref(), Some("--yes"));
        assert_eq!(flag_for("arch_commit_node", "file_paths").as_deref(), Some("--file-path"));
        assert_eq!(flag_for("arch_fold", "super_id").as_deref(), Some("--id"));
        assert_eq!(flag_for("arch_fold", "node_ids").as_deref(), Some("--nodes"));
    }

    #[test]
    fn fold_node_ids_become_one_comma_separated_argument() {
        let args = serde_json::json!({
            "node_ids": ["a", "b", "c"],
            "super_id": "sub",
            "label": "模块",
            "spec": "负责模块边界",
            "scope": "parent"
        })
        .as_object()
        .cloned()
        .unwrap();
        let argv = translate_args("arch_fold", &args);
        assert!(argv.windows(2).any(|pair| pair == ["--nodes", "a,b,c"]));
        assert!(argv.windows(2).any(|pair| pair == ["--id", "sub"]));
        assert!(argv.windows(2).any(|pair| pair == ["--in", "parent"]));
    }

    #[test]
    fn unfold_attach_and_patch_ops_are_serialized() {
        let unfold = serde_json::json!({"node_id": "sub", "attach": {"north": "child_a", "south": "child_b"}})
            .as_object()
            .cloned()
            .unwrap();
        let argv = translate_args("arch_unfold", &unfold);
        assert!(argv.windows(2).any(|pair| pair == ["--attach", "north=child_a,south=child_b"]));

        let patch = serde_json::json!({"ops": [{"op": "add_edge", "from": "a", "to": "b"}]})
            .as_object()
            .cloned()
            .unwrap();
        let argv = translate_args("arch_patch", &patch);
        let pos = argv.iter().position(|item| item == "--ops").expect("--ops 应存在");
        let parsed: Value = serde_json::from_str(&argv[pos + 1]).unwrap();
        assert_eq!(parsed[0]["op"], "add_edge");
    }

    #[test]
    fn patch_ops_become_one_json_argument() {
        let args = serde_json::json!({"ops": [{"op": "add_node", "id": "x", "label": "X"}], "scope": "sub"})
            .as_object().cloned().unwrap();
        let argv = translate_args("arch_patch", &args);
        let pos = argv.iter().position(|a| a == "--ops").expect("--ops");
        let parsed: Value = serde_json::from_str(&argv[pos + 1]).unwrap();
        assert_eq!(parsed[0]["op"], "add_node");
        assert!(argv.windows(2).any(|pair| pair == ["--in", "sub"]));
        assert!(!argv.iter().any(|a| a == "ops" || a == "scope"));
    }

    #[test]
    fn add_fog_is_add_node_with_forced_status() {
        let args = serde_json::json!({"node_id": "idea", "label": "想法", "spec": "以后再做"})
            .as_object()
            .cloned()
            .unwrap();
        assert_eq!(
            command_for("arch_add_fog", &args),
            Some(strings(&["add-node", "--status", "fog"]))
        );
    }

    #[test]
    fn unfold_request_reaches_cli_with_attach() {
        let args = serde_json::json!({"node_id": "missing", "attach": {"n": "c"}, "scope": "parent"})
            .as_object().cloned().unwrap();
        let argv = translate_args("arch_unfold", &args);
        assert!(argv.windows(2).any(|pair| pair == ["--node", "missing"]));
        assert!(argv.windows(2).any(|pair| pair == ["--in", "parent"]));
        assert!(argv.windows(2).any(|pair| pair == ["--attach", "n=c"]));
        assert_eq!(command_for("arch_unfold", &args), Some(strings(&["unfold"])));
    }

    #[test]
    fn doctor_fix_and_apply_map_to_cli_flags() {
        let args = serde_json::json!({"fix": true, "apply": true}).as_object().cloned().unwrap();
        let argv = translate_args("arch_doctor", &args);
        assert!(argv.iter().any(|a| a == "--fix"));
        assert!(argv.iter().any(|a| a == "--yes"));
    }

    #[test]
    fn fork_tag_maps_to_cli() {
        for key in ["tag", "from_tag"] {
            let args = serde_json::json!({key: "arch-step-01"}).as_object().cloned().unwrap();
            let argv = translate_args("arch_fork", &args);
            assert!(argv.windows(2).any(|pair| pair[1] == "arch-step-01"), "{key}: {argv:?}");
        }
        assert_eq!(command_for("arch_fork", &Map::new()), Some(strings(&["fork"])));
    }

    #[test]
    fn every_ported_tool_has_a_command_mapping() {
        let args = Map::new();
        for tool in [
            "arch_init",
            "arch_focus",
            "arch_collapse",
            "arch_connect",
            "arch_disconnect",
            "arch_set_edge_contract",
            "arch_add_node",
            "arch_add_fog",
            "arch_deactivate",
            "arch_activate",
            "arch_fold",
            "arch_promote",
            "arch_unfold",
            "arch_patch",
            "arch_verify",
            "arch_set_node_state",
            "arch_open",
            "arch_facts",
            "arch_status",
            "arch_doctor",
            "arch_migrate_records",
            "arch_graveyard_add",
            "arch_rescope",
            "arch_legacy",
            "arch_config",
            "arch_ground",
            "arch_export_task",
            "arch_commit_node",
            "arch_sync_manual",
            "arch_reset_node",
            "arch_fork",
            "arch_export_ui",
        ] {
            assert!(command_for(tool, &args).is_some(), "{tool} 缺少命令映射");
        }
        assert_eq!(command_for("arch_apply_receipt", &args), None);
        // bootstrap 由 call_tool 直接给出自包含说明，不依赖 CLI 映射。
        assert_eq!(command_for("arch_bootstrap", &args), None);
    }
}
