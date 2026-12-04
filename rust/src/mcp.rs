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
fn flag_for(key: &str) -> Option<String> {
    let mapped = match key {
        "fact_id" => "fact",
        "node_id" => "node",
        "from_node" => "from",
        "to_node" => "to",
        "after_node" => "after",
        "before_node" => "before",
        "state_dir" | "action" => return None,
        "source_type" => "type",
        "include_resolved" => "all",
        _ => key,
    };
    Some(format!("--{}", mapped.replace('_', "-")))
}

fn translate_args(tool: &str, args: &Map<String, Value>) -> Vec<String> {
    let mut out = Vec::new();
    for (key, value) in args {
        let flag = if tool == "arch_export_task" && key == "scope" {
            Some("--in".to_string())
        } else {
            flag_for(key)
        };
        let Some(flag) = flag else { continue };
        match value {
            Value::String(s) if s.is_empty() => {}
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
    out
}

/// 工具名 → CLI 子命令前缀；`None` 表示尚未移植。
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
        "arch_verify" => &["verify"],
        "arch_set_node_state" => &["set-node-state"],
        "arch_facts" => &["facts"],
        "arch_config" => &["config"],
        "arch_graveyard_add" => &["graveyard", "add"],
        "arch_export_ui" => &["export-ui"],
        "arch_open" => &["open"],
        "arch_rescope" => &["rescope"],
        "arch_legacy" => &["legacy"],
        "arch_ground" => &["ground"],
        "arch_migrate_records" => &["migrate-records"],
        "arch_export_task" => &["export-task"],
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
