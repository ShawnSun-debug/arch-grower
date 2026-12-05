//! `export-ir` 的 IR 构造测试。
//!
//! 断言的是 Archify `architecture.schema.json` 的硬约束：id 格式、类型枚举、
//! 顶层字段白名单。这些约束是被上游校验器真实拒绝过之后总结出来的，
//! 手写"看起来对"的 JSON 过不了。

use arch_grower::{archify_ir, model::Project};
use serde_json::Value;
use std::path::PathBuf;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests")
}

fn fixture(name: &str) -> PathBuf {
    root().join("fixtures").join(name)
}

fn load(name: &str) -> Project {
    let dir = fixture(name);
    Project::load(&dir).unwrap_or_else(|e| panic!("fixture {name} 应能加载：{e:?}"))
}

fn is_valid_id(id: &str) -> bool {
    let mut chars = id.chars();
    match chars.next() {
        Some(c) if c.is_ascii_alphabetic() => {}
        _ => return false,
    }
    chars.all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

fn assert_conforms(ir: &Value) {
    assert_eq!(ir["schema_version"], 1);
    assert_eq!(ir["diagram_type"], "architecture");

    let allowed = [
        "schema_version",
        "diagram_type",
        "meta",
        "components",
        "connections",
        "boundaries",
        "cards",
        "layout",
    ];
    for key in ir.as_object().expect("顶层应为对象").keys() {
        assert!(allowed.contains(&key.as_str()), "顶层出现 schema 之外的字段：{key}");
    }

    // meta.output 是必填，且必须是以 .html 结尾的相对路径
    let output = ir["meta"]["output"].as_str().expect("meta.output 必填");
    assert!(output.ends_with(".html"), "output 必须以 .html 结尾");
    assert!(!output.contains(':'), "output 必须是相对路径");

    let types = [
        "frontend",
        "backend",
        "database",
        "cloud",
        "security",
        "messagebus",
        "external",
    ];
    let mut ids = std::collections::BTreeSet::new();
    for comp in ir["components"].as_array().expect("components 应为数组") {
        let id = comp["id"].as_str().expect("id 必填");
        assert!(is_valid_id(id), "组件 id 非法：{id}");
        assert!(ids.insert(id.to_string()), "组件 id 重复：{id}");
        let ty = comp["type"].as_str().expect("type 必填");
        assert!(types.contains(&ty), "type 非法：{ty}");
        assert!(!comp["label"].as_str().unwrap_or("").is_empty(), "label 不能为空");
        if let Some(emphasis) = comp.get("emphasis") {
            assert!(emphasis.is_boolean(), "emphasis 必须是布尔值");
        }
        assert!(comp.get("change").is_none(), "普通图不该带审阅期的 change");
    }

    for conn in ir["connections"].as_array().expect("connections 应为数组") {
        let from = conn["from"].as_str().expect("from 必填");
        let to = conn["to"].as_str().expect("to 必填");
        assert!(ids.contains(from), "连线 from 未指向已有组件：{from}");
        assert!(ids.contains(to), "连线 to 未指向已有组件：{to}");
    }
}

#[test]
fn every_fixture_exports_valid_ir() {
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(root().join("fixtures"))
        .expect("fixtures 目录应存在")
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    dirs.sort();
    assert!(!dirs.is_empty());

    let mut checked = 0;
    for dir in dirs {
        let name = dir.file_name().unwrap().to_string_lossy().to_string();
        let project = Project::load(&dir).unwrap_or_else(|e| panic!("{name} 应能加载：{e:?}"));
        let ir = archify_ir::build_architecture_ir(&project);
        assert_conforms(&ir);
        checked += 1;
    }
    assert!(checked >= 10, "至少要覆盖 10 个 fixture，实际 {checked}");
}

#[test]
fn hole_nodes_are_not_emphasized_and_tagged() {
    let project = load("basic");
    let ir = archify_ir::build_architecture_ir(&project);
    let comps = ir["components"].as_array().unwrap();
    let holes: Vec<&Value> = comps
        .iter()
        .filter(|c| c["tag"].as_str() == Some("待定"))
        .collect();
    assert!(!holes.is_empty(), "basic fixture 应含空洞");
    for comp in holes {
        assert_eq!(comp["emphasis"], false, "空洞不该加重描边");
    }
}

#[test]
fn contract_becomes_connection_label_but_tbd_does_not() {
    let project = load("rich");
    let ir = archify_ir::build_architecture_ir(&project);
    for conn in ir["connections"].as_array().unwrap() {
        if let Some(label) = conn.get("label").and_then(Value::as_str) {
            assert_ne!(label, "TBD", "TBD 契约不该变成连线文字");
            assert!(!label.is_empty());
        }
    }
}

#[test]
fn exported_ir_is_deterministic() {
    let a = archify_ir::build_architecture_ir(&load("rich"));
    let b = archify_ir::build_architecture_ir(&load("rich"));
    assert_eq!(a, b, "同一张图导出必须稳定");
}

#[test]
fn slug_prefixes_non_alpha_ids() {
    // 通过 fixture 间接覆盖不到纯数字 id，这里直接验证归一化规则
    assert_eq!(archify_ir::test_slug("123"), "n_123");
    assert_eq!(archify_ir::test_slug("a b/c"), "a_b_c");
    assert_eq!(archify_ir::test_slug("ok_id-1"), "ok_id-1");
}
