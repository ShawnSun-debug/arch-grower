//! 状态模型：读取图、记录与配置，提供带默认值的访问器。
//!
//! 刻意不做严格 struct：引擎的历史版本给节点补过字段，旧图里缺字段是常态。
//! 这里所有访问器都按 Python 的 `.get(..., default)` 语义走，缺字段等价于默认值，
//! 读旧数据不会因为少一个键就报错。

use crate::state;

/// 「分组键 → 成员边」的中间结构。
///
/// 成员边是 `(from, to, kind, contract)`：断开或跨容器搬动时，同一对节点
/// 可能派生多条边，先按 (from, to) 归类再统一落图。`collapse` 与 `fold`
/// 都要用它，而两者分处 ops 与 lifecycle，所以类型放在数据层。
pub type EdgeHalves = ((String, String), Vec<(String, String, String, String)>);
use serde_json::Value;
use std::path::{Path, PathBuf};

pub const IMPL_LEVELS: [&str; 3] = ["planned", "building", "built"];
pub const VERIFY_LEVELS: [&str; 4] = ["none", "unit", "api", "device"];

pub fn impl_text(level: &str) -> &'static str {
    match level {
        "built" => "已实现",
        "building" => "实现中",
        _ => "未实现",
    }
}

pub fn verify_text(level: &str) -> &'static str {
    match level {
        "device" => "真机实测",
        "api" => "接口实测",
        "unit" => "单测",
        _ => "未验证",
    }
}

pub fn kind_text(kind: &str) -> &str {
    match kind {
        "device_test" => "真机实测",
        "research" => "调研",
        "decision" => "待决策",
        other => other,
    }
}

pub fn owner_text(owner: &str) -> &str {
    match owner {
        "user" => "用户处理",
        "agent" => "代理处理",
        other => other,
    }
}

/// 一个已加载的项目状态。
pub struct Project {
    pub dir: PathBuf,
    pub graph: Value,
    pub records: Option<Value>,
    pub config: Value,
}

impl Project {
    pub fn load(dir: &Path) -> Result<Project, String> {
        let graph_path = dir.join("graph.json");
        if !graph_path.is_file() {
            return Err(format!("{} 不存在，先运行 init", graph_path.display()));
        }
        let graph = state::read_json(&graph_path)?;
        let records_path = dir.join("records.json");
        let records = if records_path.is_file() {
            Some(state::read_json(&records_path)?)
        } else {
            None
        };
        let config_path = dir.join("config.json");
        let config = if config_path.is_file() {
            state::read_json(&config_path)?
        } else {
            Value::Object(Default::default())
        };
        Ok(Project {
            dir: dir.to_path_buf(),
            graph,
            records,
            config,
        })
    }

    pub fn nodes(&self) -> Vec<&Value> {
        self.graph
            .get("nodes")
            .and_then(Value::as_array)
            .map(|a| a.iter().collect())
            .unwrap_or_default()
    }

    pub fn records(&self) -> Option<&Value> {
        self.records.as_ref()
    }

    pub fn records_array(&self, key: &str) -> Vec<&Value> {
        self.records()
            .and_then(|r| r.get(key))
            .and_then(Value::as_array)
            .map(|a| a.iter().collect())
            .unwrap_or_default()
    }

    /// 配置项，缺省时按 preset 的默认值补齐（对齐 `_default_config`）。
    pub fn config_value(&self, key: &str) -> Value {
        if let Some(v) = self.config.get(key) {
            if !v.is_null() {
                return v.clone();
            }
        }
        let preset = self
            .config
            .get("preset")
            .and_then(Value::as_str)
            .unwrap_or("standard");
        preset_default(preset, key)
    }

    pub fn config_i64(&self, key: &str) -> i64 {
        self.config_value(key).as_i64().unwrap_or(0)
    }

    pub fn config_i64_or(&self, key: &str, default: i64) -> i64 {
        self.config_value(key).as_i64().unwrap_or(default)
    }

    /// 布尔配置项；缺省时用 Python 的 `cfg.get(key, default)` 语义。
    pub fn config_bool(&self, key: &str, default: bool) -> bool {
        match self.config.get(key) {
            Some(Value::Bool(b)) => *b,
            Some(v) if !v.is_null() => v.as_bool().unwrap_or(default),
            _ => default,
        }
    }

    pub fn mode(&self) -> String {
        if let Some(m) = self.config.get("mode").and_then(Value::as_str) {
            return m.to_string();
        }
        let preset = self
            .config
            .get("preset")
            .and_then(Value::as_str)
            .unwrap_or("standard");
        let topology = self.topology();
        if preset == "standard" && topology == "pipeline" {
            "basic".to_string()
        } else {
            "advanced".to_string()
        }
    }

    /// 容器拓扑；P1 只处理顶层图（超级节点内部图留到 P2）。
    pub fn topology(&self) -> String {
        self.graph
            .get("topology")
            .and_then(Value::as_str)
            .unwrap_or("pipeline")
            .to_string()
    }
}

fn preset_default(preset: &str, key: &str) -> Value {
    let standard = preset == "standard";
    match key {
        "preset" => Value::String(preset.to_string()),
        "default_topology" => Value::String("pipeline".into()),
        "max_depth" => Value::from(if standard { 2 } else { 3 }),
        "max_chain_len" => Value::from(if standard { 6 } else { 8 }),
        "max_hub_degree" => Value::from(if standard { 6 } else { 8 }),
        "max_cycle_len" => Value::from(if standard { 5 } else { 7 }),
        "max_active_holes" => Value::from(4),
        "max_unfolded_solid" => Value::from(6),
        "auto_bridge_limit" => Value::from(4),
        "allow_feedback" => Value::Bool(true),
        "global_fact_char_limit" => Value::from(3000),
        _ => Value::Null,
    }
}

/// 节点的实现/验证/文件/引用，缺字段时按 Python 的推导规则补默认值。
pub struct NodeState {
    pub impl_level: String,
    pub verify_level: String,
    pub files: Vec<String>,
    pub refs: Vec<String>,
}

pub fn node_state(node: &Value) -> NodeState {
    let impl_level = node
        .get("impl")
        .and_then(Value::as_str)
        .filter(|s| IMPL_LEVELS.contains(s))
        .map(str::to_string)
        .unwrap_or_else(|| {
            // 有实现快照的都算已实现，否则未实现。注意空字符串也算「没有」——
            // Python 侧是 `"built" if node.get("last_tag") else "planned"`，走真值判断。
            let has_tag = node
                .get("last_tag")
                .map(|v| match v {
                    Value::Null => false,
                    Value::String(s) => !s.is_empty(),
                    other => !other.is_null(),
                })
                .unwrap_or(false);
            if has_tag {
                "built".to_string()
            } else {
                "planned".to_string()
            }
        });

    let verify_level = match node.get("verify") {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Object(o)) => o
            .get("level")
            .and_then(Value::as_str)
            .unwrap_or("none")
            .to_string(),
        _ => "none".to_string(),
    };
    let verify_level = if VERIFY_LEVELS.contains(&verify_level.as_str()) {
        verify_level
    } else {
        "none".to_string()
    };

    let mut files: Vec<String> = node
        .get("files")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    if files.is_empty() {
        if let Some(fp) = node.get("file_path").and_then(Value::as_str) {
            if !fp.trim().is_empty() {
                files.push(fp.to_string());
            }
        }
    }

    let refs = node
        .get("refs")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();

    NodeState {
        impl_level,
        verify_level,
        files,
        refs,
    }
}

/// 节点是否为「已确定」：solid 以及后加的等价状态。
pub fn is_solid(node: &Value) -> bool {
    matches!(
        node.get("status").and_then(Value::as_str).unwrap_or(""),
        "solid" | "collapsed" | "sealed"
    )
}

pub fn node_id(node: &Value) -> &str {
    node.get("id").and_then(Value::as_str).unwrap_or("")
}
