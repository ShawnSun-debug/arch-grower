//! 项目初始化与蓝图：init / bootstrap / roundtrip。

use crate::{focus, records, shadow, state};
use super::common::*;
use crate::model::Project;
use serde_json::{Map, Value};
use std::path::Path;

pub struct InitArgs {
    pub seed: String,
    pub topology: String,
    pub mode: String,
    pub preset: String,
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
