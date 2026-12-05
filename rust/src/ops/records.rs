//! 记录与查询：墓园、事实、焦点、晋升、回执、配置、状态、体检。

use super::common::*;
use crate::model::Project;
// 本模块叫 records，直接写 `store::` 会被解析成自己；给它一个别名。
use crate::records as store;
use crate::{shadow, state, views};
use serde_json::{Map, Value};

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
    let mut rec = store::load(project)?;
    let items = rec
        .get("graveyard")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let id = store::next_id(&items, "GY");
    let mut item = Map::new();
    item.insert("id".into(), Value::String(id.clone()));
    item.insert("node".into(), Value::String(node.to_string()));
    item.insert("scheme".into(), Value::String(args.scheme.trim().to_string()));
    item.insert("reason".into(), Value::String(args.reason.trim().to_string()));
    item.insert("date".into(), Value::String(store::today()));
    item.insert("detail".into(), Value::String(String::new()));
    let item = Value::Object(item);
    rec["graveyard"].as_array_mut().unwrap().push(item.clone());
    store::save(project, rec)?;
    shadow::commit(
        &project.dir,
        &format!("grave-{id}"),
        &format!("grave {id}: {node}"),
    )?;
    Ok(format!("已记入墓志：\n{}", views::grave_line(&item)))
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
        let mut rec = store::load(project)?;
        if let Some(settings) = rec.get_mut("settings").and_then(Value::as_object_mut) {
            settings.insert("global_fact_char_limit".into(), Value::from(chars));
        }
        store::save(project, rec)?;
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


pub fn facts(project: &Project, all: bool) -> Result<String, String> {
    let rec = store::load(project)?;
    let facts = rec.get("facts").and_then(Value::as_array).cloned().unwrap_or_default();
    let graveyard = rec
        .get("graveyard")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if !all {
        let global: Vec<&Value> = facts
            .iter()
            .filter(|f| store::scopes_of(f).iter().any(|s| s == "global"))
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
        for s in store::scopes_of(f) {
            if !order.contains(&s) {
                order.push(s);
            }
        }
    }
    for scope in order {
        let items: Vec<&Value> = facts
            .iter()
            .filter(|f| store::scopes_of(f).contains(&scope))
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
