//! 二进制入口。P1：只读命令（status / export-ui / serve）；写命令在 P2 接入。

use arch_grower::{archify_ir, dashboard, doctor, focus, lifecycle, model::Project, ops, records_ops, state, subsystem, views};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

/// 解析 `--key value` / `--key=value` 形式的选项。
fn take_option(args: &mut Vec<String>, name: &str) -> Option<String> {
    let mut found = None;
    let mut kept = Vec::with_capacity(args.len());
    let mut it = std::mem::take(args).into_iter();
    let prefix = format!("{name}=");
    while let Some(arg) = it.next() {
        if arg == name {
            found = it.next();
        } else if let Some(rest) = arg.strip_prefix(&prefix) {
            found = Some(rest.to_string());
        } else {
            kept.push(arg);
        }
    }
    *args = kept;
    found
}

/// 解析不带值的开关（如 `--blocking`）。
fn take_flag(args: &mut Vec<String>, name: &str) -> bool {
    let before = args.len();
    args.retain(|a| a != name);
    before != args.len()
}

/// 收集可重复出现的选项（如 `--scope a --scope b`）。
fn take_multi(args: &mut Vec<String>, name: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < args.len() {
        if args[i] == name {
            if i + 1 < args.len() {
                out.push(args[i + 1].clone());
                args.drain(i..=i + 1);
                continue;
            }
            args.remove(i);
            continue;
        }
        if let Some(rest) = args[i].strip_prefix(&format!("{name}=")) {
            out.push(rest.to_string());
            args.remove(i);
            continue;
        }
        i += 1;
    }
    out
}

fn lifecycle_branch<F>(
    state_dir: Option<String>,
    args: &mut Vec<String>,
    _name: &str,
    run: F,
) -> ExitCode
where
    F: FnOnce(&Project, &mut Vec<String>) -> Result<String, String>,
{
    match open_project(state_dir) {
        Ok(project) => match run(&project, args) {
            Ok(text) => {
                println!("{text}");
                ExitCode::SUCCESS
            }
            Err(msg) => {
                eprintln!("ERROR: {msg}");
                ExitCode::FAILURE
            }
        },
        Err(code) => code,
    }
}

fn require_advanced(project: &Project, command: &str) -> Result<(), String> {
    if project.mode() != "basic" {
        return Ok(());
    }
    Err(format!(
        "[ADVANCED_MODE_REQUIRED] `{command}` 属于 advanced 模式，当前项目处于 basic 模式（只走流水线最小路径）。JIT 指令：先确认最小路径确实不够用，并征得用户同意后运行 arch config --mode advanced（MCP：arch_config mode=advanced），再重试。"
    ))
}

fn open_project(state_dir: Option<String>) -> Result<Project, ExitCode> {
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let dir = state_dir
        .map(PathBuf::from)
        .unwrap_or_else(|| state::resolve_state_dir(&cwd));
    match Project::load(&dir) {
        Ok(p) => Ok(p),
        Err(msg) => {
            eprintln!("ERROR: {msg}");
            Err(ExitCode::FAILURE)
        }
    }
}

/// 打印用法摘要。按命令给出各自的关键参数，避免用户凭记忆写参数。
fn print_help(topic: &str) {
    let specific = match topic {
        "init" => Some("init --seed <一句话意图> [--preset standard|lean] [--topology pipeline] [--mode basic]"),
        "add-node" => Some("add-node --node <id> --label <名> [--spec <一句话>] [--type backend] [--status hole]"),
        "collapse" => Some("collapse --node <id> --label <名> --spec <一句话>"),
        "connect" => Some("connect --from <id> --to <id> [--contract <契约>] [--kind unidirectional]"),
        "export-ir" => Some("export-ir [--out <路径>] [--type architecture|sequence]"),
        "export-ui" => Some("export-ui [--out <路径>]"),
        "serve" => Some("serve [--port 7701]"),
        "status" => Some("status"),
        _ => None,
    };
    match specific {
        Some(usage) => {
            println!("用法：arch-grower {usage}");
            println!("通用：--state-dir <目录> 指定状态位置（也在全局索引里自动查找）");
        }
        None => {
            println!("用法：arch-grower <命令> [选项]");
            println!();
            println!("常用命令：");
            for line in [
                "  init        初始化项目（需 --seed）",
                "  add-node    加一个待定节点",
                "  collapse    锁定节点（需 --label --spec）",
                "  connect     连边（需 --from --to）",
                "  status      项目总览",
                "  serve       起本地看板",
                "  export-ui   导出交互式看板 HTML",
                "  export-ir   导出 Archify IR（architecture / sequence）",
                "  version     打印版本",
            ] {
                println!("{line}");
            }
            println!();
            println!("用 `arch-grower <命令> --help` 看该命令的参数。");
        }
    }
}

fn main() -> ExitCode {
    let mut args: Vec<String> = std::env::args().skip(1).collect();

    // `--help`/`-h` 必须在解析前拦下：否则会被当成位置参数吃掉，
    // 报出「节点 '' 不存在」这类与真实意图无关的错误。
    if args.iter().any(|a| a == "--help" || a == "-h") {
        let topic = args
            .iter()
            .find(|a| !a.starts_with('-'))
            .map(String::as_str)
            .unwrap_or("");
        print_help(topic);
        return ExitCode::SUCCESS;
    }

    let state_dir = take_option(&mut args, "--state-dir");

    match args.first().map(String::as_str) {
        Some("version") | Some("--version") => {
            println!("arch-grower {} (rust)", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        Some("roundtrip") => {
            let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
            let dir = state_dir
                .map(PathBuf::from)
                .unwrap_or_else(|| state::resolve_state_dir(&cwd));
            roundtrip(&dir)
        }
        Some("status") => match open_project(state_dir) {
            Ok(project) => {
                println!("{}", views::status(&project));
                ExitCode::SUCCESS
            }
            Err(code) => code,
        },
        Some("init") => {
            let seed = take_option(&mut args, "--seed").unwrap_or_default();
            let topology = take_option(&mut args, "--topology")
                .unwrap_or_else(|| "pipeline".into());
            let mode = take_option(&mut args, "--mode").unwrap_or_else(|| "basic".into());
            let preset = take_option(&mut args, "--preset").unwrap_or_else(|| "standard".into());
            let args = ops::InitArgs {
                seed,
                topology,
                mode,
                preset,
            };
            let root = std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."));
            let target = state_dir
                .map(std::path::PathBuf::from)
                .unwrap_or_else(|| root.join(".arch"));
            match ops::init(&target, &root, &args) {
                Ok(text) => {
                    // 状态在工作区之外时登记全局索引——否则后续命令无从找回状态。
                    let inside = target.starts_with(&root);
                    if !inside {
                        if let Err(err) = state::register_in_index(&root, &target) {
                            eprintln!("WARN: 登记全局索引失败（后续命令需显式 --state-dir）：{err}");
                        }
                    }
                    println!("{text}");
                    ExitCode::SUCCESS
                }
                Err(msg) => {
                    eprintln!("ERROR: {msg}");
                    ExitCode::FAILURE
                }
            }
        }
        Some("verify") => {
            let args = ops::VerifyArgs {
                fact: take_option(&mut args, "--fact").unwrap_or_default(),
                constraint: take_option(&mut args, "--constraint").unwrap_or_default(),
                scopes: take_multi(&mut args, "--scope"),
                source: take_option(&mut args, "--source"),
                supersedes: take_multi(&mut args, "--supersedes"),
            };
            match open_project(state_dir) {
                Ok(project) => match ops::verify(&project, &args) {
                    Ok(text) => {
                        println!("{text}");
                        ExitCode::SUCCESS
                    }
                    Err(msg) => {
                        eprintln!("ERROR: {msg}");
                        ExitCode::FAILURE
                    }
                },
                Err(code) => code,
            }
        }
        Some("graveyard") => {
            let sub = args.get(1).cloned().unwrap_or_default();
            match sub.as_str() {
                "add" => {
                    let args = ops::GraveyardAddArgs {
                        node: take_option(&mut args, "--node").unwrap_or_default(),
                        scheme: take_option(&mut args, "--scheme").unwrap_or_default(),
                        reason: take_option(&mut args, "--reason").unwrap_or_default(),
                    };
                    match open_project(state_dir) {
                        Ok(project) => match ops::graveyard_add(&project, &args) {
                            Ok(text) => {
                                println!("{text}");
                                ExitCode::SUCCESS
                            }
                            Err(msg) => {
                                eprintln!("ERROR: {msg}");
                                ExitCode::FAILURE
                            }
                        },
                        Err(code) => code,
                    }
                }
                other => {
                    eprintln!("ERROR: 未知 graveyard 子命令 '{other}'。可选：add / list。");
                    ExitCode::FAILURE
                }
            }
        }
        Some("fork") => {
            let tag = take_option(&mut args, "--tag").or_else(|| args.first().cloned()).unwrap_or_default();
            match open_project(state_dir) {
                Ok(project) => match arch_grower::fork::fork(&project, &tag) {
                    Ok(text) => { println!("{text}"); ExitCode::SUCCESS }
                    Err(msg) => { eprintln!("ERROR: {msg}"); ExitCode::FAILURE }
                },
                Err(code) => code,
            }
        }
        Some("doctor") => {
            let doctor_args = doctor::DoctorArgs {
                fix: args.iter().any(|a| a == "--fix"),
                yes: args.iter().any(|a| a == "--yes"),
            };
            match open_project(state_dir) {
                Ok(project) => match doctor::doctor(&project, &doctor_args) {
                    Ok(text) => { println!("{text}"); ExitCode::SUCCESS }
                    Err(msg) => { eprintln!("ERROR: {msg}"); ExitCode::FAILURE }
                },
                Err(code) => code,
            }
        }
        Some("patch") => {
            let ops_text = take_option(&mut args, "--ops").unwrap_or_default();
            let scope = take_option(&mut args, "--in").unwrap_or_default();
            let ops = match serde_json::from_str(&ops_text) {
                Ok(value) => value,
                Err(err) => { eprintln!("ERROR: patch 操作不是合法 JSON：{err}"); return ExitCode::FAILURE; }
            };
            match open_project(state_dir) {
                Ok(project) => match subsystem::patch(&project, &subsystem::PatchArgs { ops, scope }) {
                    Ok(text) => { println!("{text}"); ExitCode::SUCCESS }
                    Err(msg) => { eprintln!("ERROR: {msg}"); ExitCode::FAILURE }
                },
                Err(code) => code,
            }
        }
        Some("unfold") => {
            let attach = take_option(&mut args, "--attach").unwrap_or_default();
            let mut pairs = std::collections::HashMap::new();
            for item in attach.split(',') {
                if let Some((k, v)) = item.split_once('=') {
                    if !k.trim().is_empty() && !v.trim().is_empty() {
                        pairs.insert(k.trim().to_string(), v.trim().to_string());
                    }
                }
            }
            let unfold_args = subsystem::UnfoldArgs {
                node: take_option(&mut args, "--node").or_else(|| take_option(&mut args, "--node-id")).or_else(|| {
                    let pos = args.iter().position(|x| !x.starts_with("--")).map(|i| args.remove(i));
                    pos
                }).unwrap_or_default(),
                attach: pairs,
                scope: take_option(&mut args, "--in").unwrap_or_default(),
            };
            match open_project(state_dir) {
                Ok(project) => match subsystem::unfold(&project, &unfold_args) {
                    Ok(text) => { println!("{text}"); ExitCode::SUCCESS }
                    Err(msg) => { eprintln!("ERROR: {msg}"); ExitCode::FAILURE }
                },
                Err(code) => code,
            }
        }
        Some("promote") => {
            let promote_args = subsystem::PromoteArgs {
                node: take_option(&mut args, "--node").unwrap_or_default(),
                topology: take_option(&mut args, "--topology").unwrap_or_default(),
                label: take_option(&mut args, "--label").unwrap_or_default(),
                spec: take_option(&mut args, "--spec").unwrap_or_default(),
                scope: take_option(&mut args, "--in").unwrap_or_default(),
            };
            match open_project(state_dir) {
                Ok(project) => match subsystem::promote(&project, &promote_args) {
                    Ok(text) => { println!("{text}"); ExitCode::SUCCESS }
                    Err(msg) => { eprintln!("ERROR: {msg}"); ExitCode::FAILURE }
                },
                Err(code) => code,
            }
        }
        Some("fold") => {
            let node_ids: Vec<String> = take_option(&mut args, "--nodes")
                .unwrap_or_default()
                .split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .collect();
            let fold_args = subsystem::FoldArgs {
                node_ids,
                super_id: take_option(&mut args, "--id").unwrap_or_default(),
                label: take_option(&mut args, "--label").unwrap_or_default(),
                spec: take_option(&mut args, "--spec").unwrap_or_default(),
                stage: take_option(&mut args, "--stage").unwrap_or_default(),
                topology: take_option(&mut args, "--topology").unwrap_or_default(),
                scope: take_option(&mut args, "--in").unwrap_or_default(),
            };
            match open_project(state_dir) {
                Ok(project) => match subsystem::fold(&project, &fold_args) {
                    Ok(text) => { println!("{text}"); ExitCode::SUCCESS }
                    Err(msg) => { eprintln!("ERROR: {msg}"); ExitCode::FAILURE }
                },
                Err(code) => code,
            }
        }
        Some("export-task") => {
            let node = take_option(&mut args, "--node").unwrap_or_default();
            let scope = take_option(&mut args, "--in").unwrap_or_default();
            let full = take_flag(&mut args, "--full");
            let force = take_flag(&mut args, "--force");
            match open_project(state_dir) {
                Ok(project) => match records_ops::export_task(&project, &node, &scope, full, force) {
                    Ok(text) => {
                        println!("{text}");
                        ExitCode::SUCCESS
                    }
                    Err(msg) => {
                        eprintln!("ERROR: {msg}");
                        ExitCode::FAILURE
                    }
                },
                Err(code) => code,
            }
        }
        Some("migrate-records") => match open_project(state_dir) {
            Ok(project) => match require_advanced(&project, "migrate-records")
                .and_then(|_| records_ops::migrate_records(&project))
            {
                Ok(text) => {
                    println!("{text}");
                    ExitCode::SUCCESS
                }
                Err(msg) => {
                    eprintln!("ERROR: {msg}");
                    ExitCode::FAILURE
                }
            },
            Err(code) => code,
        },
        Some("rescope") => {
            let id = take_option(&mut args, "--id");
            let scopes = take_multi(&mut args, "--scope");
            match (id, open_project(state_dir)) {
                (Some(id), Ok(project)) => match require_advanced(&project, "rescope")
                    .and_then(|_| records_ops::rescope(&project, &id, &scopes))
                {
                    Ok(text) => {
                        println!("{text}");
                        ExitCode::SUCCESS
                    }
                    Err(msg) => {
                        eprintln!("ERROR: {msg}");
                        ExitCode::FAILURE
                    }
                },
                (None, _) => {
                    eprintln!("ERROR: 需要 --id 和至少一个 --scope。");
                    ExitCode::FAILURE
                }
                (_, Err(code)) => code,
            }
        }
        Some("legacy") => {
            let action = args.get(1).cloned().unwrap_or_default();
            let all = take_flag(&mut args, "--all");
            let id = take_option(&mut args, "--id").unwrap_or_default();
            let note = take_option(&mut args, "--note").unwrap_or_default();
            match open_project(state_dir) {
                Ok(project) => match require_advanced(&project, "legacy")
                    .and_then(|_| records_ops::legacy(&project, &action, &id, &note, all))
                {
                    Ok(text) => {
                        println!("{text}");
                        ExitCode::SUCCESS
                    }
                    Err(msg) => {
                        eprintln!("ERROR: {msg}");
                        ExitCode::FAILURE
                    }
                },
                Err(code) => code,
            }
        }
        Some("ground") => {
            let source_type = take_option(&mut args, "--type").unwrap_or_default();
            let source = take_option(&mut args, "--source").unwrap_or_default();
            let note = take_option(&mut args, "--note").unwrap_or_default();
            let allowed = ["human_verify", "doc_ref", "probe_cmd", "code_ref"];
            if !allowed.contains(&source_type.as_str()) || source.is_empty() {
                eprintln!("ERROR: ground 需要合法的 --type（human_verify / doc_ref / probe_cmd / code_ref）和 --source。");
                return ExitCode::FAILURE;
            }
            match open_project(state_dir) {
                Ok(project) => match records_ops::ground(&project, &source_type, &source, &note) {
                    Ok(text) => {
                        println!("{text}");
                        ExitCode::SUCCESS
                    }
                    Err(msg) => {
                        eprintln!("ERROR: {msg}");
                        ExitCode::FAILURE
                    }
                },
                Err(code) => code,
            }
        }

        Some("config") => {
            let mode = take_option(&mut args, "--mode");
            let preset = take_option(&mut args, "--preset");
            let max_active_holes = take_option(&mut args, "--max-active-holes")
                .and_then(|v| v.parse::<i64>().ok());
            let allow_feedback = take_option(&mut args, "--allow-feedback").map(|v| {
                matches!(v.trim().to_lowercase().as_str(), "true" | "1" | "yes" | "on")
            });
            match open_project(state_dir) {
                Ok(project) => {
                    if mode.is_none()
                        && preset.is_none()
                        && max_active_holes.is_none()
                        && allow_feedback.is_none()
                    {
                        println!("{}", ops::config_show(&project));
                        ExitCode::SUCCESS
                    } else {
                        match ops::config_set(
                            &project,
                            &ops::ConfigSetArgs {
                                mode,
                                preset,
                                max_active_holes,
                                allow_feedback,
                            },
                        ) {
                            Ok(text) => {
                                println!("{text}");
                                ExitCode::SUCCESS
                            }
                            Err(msg) => {
                                eprintln!("ERROR: {msg}");
                                ExitCode::FAILURE
                            }
                        }
                    }
                }
                Err(code) => code,
            }
        }
        Some("facts") => {
            let all = take_flag(&mut args, "--all");
            match open_project(state_dir) {
                Ok(project) => match ops::facts(&project, all) {
                    Ok(text) => {
                        println!("{text}");
                        ExitCode::SUCCESS
                    }
                    Err(msg) => {
                        eprintln!("ERROR: {msg}");
                        ExitCode::FAILURE
                    }
                },
                Err(code) => code,
            }
        }
        Some("set-edge-contract") => {
            let from = take_option(&mut args, "--from");
            let to = take_option(&mut args, "--to");
            let contract = take_option(&mut args, "--contract");
            let kind = take_option(&mut args, "--kind");
            match (from, to, contract) {
                (Some(from), Some(to), Some(contract)) => match open_project(state_dir) {
                    Ok(project) => match ops::set_edge_contract(
                        &project,
                        &ops::SetEdgeContractArgs {
                            from,
                            to,
                            contract,
                            kind,
                        },
                    ) {
                        Ok(text) => {
                            println!("{text}");
                            ExitCode::SUCCESS
                        }
                        Err(msg) => {
                            eprintln!("ERROR: {msg}");
                            ExitCode::FAILURE
                        }
                    },
                    Err(code) => code,
                },
                _ => {
                    eprintln!("ERROR: 需要 --from、--to、--contract。");
                    ExitCode::FAILURE
                }
            }
        }
        Some("set-node-state") => {
            let node = take_option(&mut args, "--node");
            let impl_ = take_option(&mut args, "--impl");
            let verify = take_option(&mut args, "--verify");
            let verify_date = take_option(&mut args, "--verify-date");
            let refs = take_multi(&mut args, "--ref");
            let add_refs = take_multi(&mut args, "--add-ref");
            let drop_refs = take_multi(&mut args, "--drop-ref");
            let file_paths = take_multi(&mut args, "--file-path");
            match node {
                Some(node) => match open_project(state_dir) {
                    Ok(project) => match ops::set_node_state(
                        &project,
                        &ops::SetNodeStateArgs {
                            node,
                            impl_,
                            verify,
                            verify_date,
                            refs: if refs.is_empty() { None } else { Some(refs) },
                            add_refs,
                            drop_refs,
                            file_paths: if file_paths.is_empty() {
                                None
                            } else {
                                Some(file_paths)
                            },
                        },
                    ) {
                        Ok(text) => {
                            println!("{text}");
                            ExitCode::SUCCESS
                        }
                        Err(msg) => {
                            eprintln!("ERROR: {msg}");
                            ExitCode::FAILURE
                        }
                    },
                    Err(code) => code,
                },
                None => {
                    eprintln!("ERROR: 需要 --node。");
                    ExitCode::FAILURE
                }
            }
        }
        Some("mcp") => match arch_grower::mcp::run_stdio() {
            Ok(()) => ExitCode::SUCCESS,
            Err(msg) => {
                eprintln!("ERROR: {msg}");
                ExitCode::FAILURE
            }
        },
        Some("deactivate") => lifecycle_branch(
            state_dir,
            &mut args,
            "deactivate",
            |project, args| {
                let node = take_option(args, "--node").unwrap_or_default();
                lifecycle::deactivate(
                    project,
                    &lifecycle::DeactivateArgs {
                        node,
                        reason: take_option(args, "--reason").unwrap_or_default(),
                        bypass_contract: take_option(args, "--bypass-contract")
                            .unwrap_or_default(),
                        scope: take_option(args, "--in").unwrap_or_default(),
                    },
                )
            },
        ),
        Some("activate") => lifecycle_branch(state_dir, &mut args, "activate", |project, args| {
            let node = take_option(args, "--node").unwrap_or_default();
            lifecycle::activate(
                project,
                &lifecycle::ActivateArgs {
                    node,
                    after: take_option(args, "--after").unwrap_or_default(),
                    before: take_option(args, "--before").unwrap_or_default(),
                    contract: take_option(args, "--contract").unwrap_or_else(|| "TBD".into()),
                    edge_kind: take_option(args, "--kind").unwrap_or_default(),
                    scope: take_option(args, "--in").unwrap_or_default(),
                },
            )
        }),
        Some("commit-node") => lifecycle_branch(
            state_dir,
            &mut args,
            "commit-node",
            |project, args| {
                let node = take_option(args, "--node").unwrap_or_default();
                lifecycle::commit_node(
                    project,
                    &lifecycle::CommitNodeArgs {
                        node,
                        files: take_multi(args, "--file-path"),
                        scope: take_option(args, "--in").unwrap_or_default(),
                    },
                )
            },
        ),
        Some("sync-manual") => lifecycle_branch(
            state_dir,
            &mut args,
            "sync-manual",
            |project, args| {
                let node = take_option(args, "--node").unwrap_or_default();
                lifecycle::sync_manual(
                    project,
                    &lifecycle::SyncManualArgs {
                        node,
                        summary: take_option(args, "--summary").unwrap_or_default(),
                        scope: take_option(args, "--in").unwrap_or_default(),
                    },
                )
            },
        ),
        Some("reset-node") => lifecycle_branch(
            state_dir,
            &mut args,
            "reset-node",
            |project, args| {
                let node = take_option(args, "--node").unwrap_or_default();
                lifecycle::reset_node(
                    project,
                    &lifecycle::ResetNodeArgs {
                        node,
                        reason: take_option(args, "--reason").unwrap_or_default(),
                        scope: take_option(args, "--in").unwrap_or_default(),
                    },
                )
            },
        ),
        Some("apply-receipt") => {
            let force = take_flag(&mut args, "--force");
            let sub_pos = args.iter().position(|a| a == "apply-receipt");
            let path = args.iter().enumerate().filter(|(i, a)| !a.starts_with("--") && sub_pos.map(|p| *i > p).unwrap_or(true)).map(|(_, a)| a.clone()).next();
            match (path, open_project(state_dir)) {
                (Some(path), Ok(project)) => {
                    let payload = match std::fs::read_to_string(&path)
                        .map_err(|e| format!("读回执 {path} 失败：{e}"))
                        .and_then(|text| {
                            serde_json::from_str::<serde_json::Value>(&text)
                                .map_err(|e| format!("回执 {path} 不是合法 JSON：{e}"))
                        }) {
                        Ok(v) => v,
                        Err(msg) => {
                            eprintln!("ERROR: {msg}");
                            return ExitCode::FAILURE;
                        }
                    };
                    match lifecycle::apply_receipt(
                        &project,
                        &lifecycle::ReceiptArgs { payload, force },
                    ) {
                        Ok(text) => {
                            println!("{text}");
                            ExitCode::SUCCESS
                        }
                        Err(msg) => {
                            eprintln!("ERROR: {msg}");
                            ExitCode::FAILURE
                        }
                    }
                }
                (None, _) => {
                    eprintln!("ERROR: 需要回执 JSON 文件路径。");
                    ExitCode::FAILURE
                }
                (_, Err(code)) => code,
            }
        }
        Some("open") => {
            let sub = args.get(1).cloned().unwrap_or_default();
            match sub.as_str() {
                "add" => {
                    let blocking = take_flag(&mut args, "--blocking");
                    let args = ops::OpenAddArgs {
                        question: take_option(&mut args, "--question").unwrap_or_default(),
                        kind: take_option(&mut args, "--kind").unwrap_or_default(),
                        owner: take_option(&mut args, "--owner").unwrap_or_default(),
                        scope: take_option(&mut args, "--scope").unwrap_or_default(),
                        blocking,
                    };
                    match open_project(state_dir) {
                        Ok(project) => match ops::open_add(&project, &args) {
                            Ok(text) => {
                                println!("{text}");
                                ExitCode::SUCCESS
                            }
                            Err(msg) => {
                                eprintln!("ERROR: {msg}");
                                ExitCode::FAILURE
                            }
                        },
                        Err(code) => code,
                    }
                }
                "list" => {
                    let all = take_flag(&mut args, "--all");
                    match open_project(state_dir) {
                        Ok(project) => match ops::open_list(&project, all) {
                            Ok(text) => {
                                println!("{text}");
                                ExitCode::SUCCESS
                            }
                            Err(msg) => {
                                eprintln!("ERROR: {msg}");
                                ExitCode::FAILURE
                            }
                        },
                        Err(code) => code,
                    }
                }
                "resolve" => {
                    let args = ops::OpenResolveArgs {
                        id: take_option(&mut args, "--id").unwrap_or_default(),
                        resolution: take_option(&mut args, "--resolution").unwrap_or_default(),
                        constraint: take_option(&mut args, "--constraint"),
                        source: take_option(&mut args, "--source"),
                    };
                    match open_project(state_dir) {
                        Ok(project) => match ops::open_resolve(&project, &args) {
                            Ok(text) => {
                                println!("{text}");
                                ExitCode::SUCCESS
                            }
                            Err(msg) => {
                                eprintln!("ERROR: {msg}");
                                ExitCode::FAILURE
                            }
                        },
                        Err(code) => code,
                    }
                }
                other => {
                    eprintln!("ERROR: 未知 open 子命令 '{other}'。可选：add / resolve / list。");
                    ExitCode::FAILURE
                }
            }
        }
        Some("add-node") => {
            let args = ops::AddNodeArgs {
                id: take_option(&mut args, "--node").unwrap_or_default(),
                label: take_option(&mut args, "--label").unwrap_or_default(),
                spec: take_option(&mut args, "--spec").unwrap_or_default(),
                status: take_option(&mut args, "--status").unwrap_or_else(|| "hole".into()),
                node_type: take_option(&mut args, "--type").unwrap_or_else(|| "port".into()),
                stage: take_option(&mut args, "--stage").unwrap_or_default(),
                after: take_option(&mut args, "--after").unwrap_or_default(),
                before: take_option(&mut args, "--before").unwrap_or_default(),
                contract: take_option(&mut args, "--contract").unwrap_or_else(|| "TBD".into()),
                role: take_option(&mut args, "--role").unwrap_or_default(),
                edge_kind: take_option(&mut args, "--kind").unwrap_or_default(),
                scope: take_option(&mut args, "--in").unwrap_or_default(),
            };
            match open_project(state_dir) {
                Ok(project) => match ops::add_node(&project.dir, &args) {
                    Ok(text) => { println!("{text}"); ExitCode::SUCCESS }
                    Err(msg) => { eprintln!("ERROR: {msg}"); ExitCode::FAILURE }
                },
                Err(code) => code,
            }
        }
        Some("connect") => {
            let args = ops::ConnectArgs {
                from: take_option(&mut args, "--from").unwrap_or_default(),
                to: take_option(&mut args, "--to").unwrap_or_default(),
                contract: take_option(&mut args, "--contract").unwrap_or_else(|| "TBD".into()),
                kind: take_option(&mut args, "--kind").unwrap_or_else(|| "primary".into()),
                scope: take_option(&mut args, "--in").unwrap_or_default(),
            };
            match open_project(state_dir) {
                Ok(project) => match ops::connect(&project.dir, &args) {
                    Ok(text) => { println!("{text}"); ExitCode::SUCCESS }
                    Err(msg) => { eprintln!("ERROR: {msg}"); ExitCode::FAILURE }
                },
                Err(code) => code,
            }
        }
        Some("disconnect") => {
            let args = ops::DisconnectArgs {
                from: take_option(&mut args, "--from").unwrap_or_default(),
                to: take_option(&mut args, "--to").unwrap_or_default(),
                scope: take_option(&mut args, "--in").unwrap_or_default(),
            };
            match open_project(state_dir) {
                Ok(project) => match ops::disconnect(&project.dir, &args) {
                    Ok(text) => { println!("{text}"); ExitCode::SUCCESS }
                    Err(msg) => { eprintln!("ERROR: {msg}"); ExitCode::FAILURE }
                },
                Err(code) => code,
            }
        }
        Some("collapse") => {
            let node = take_option(&mut args, "--node").unwrap_or_default();
            let label = take_option(&mut args, "--label");
            let spec = take_option(&mut args, "--spec");
            let file_path = take_option(&mut args, "--file-path");
            let in_contract = take_option(&mut args, "--in-contract");
            let out_contract = take_option(&mut args, "--out-contract");
            let node_type = take_option(&mut args, "--type").unwrap_or_else(|| "port".into());
            let scope = take_option(&mut args, "--in").unwrap_or_default();
            let stage = take_option(&mut args, "--stage");
            let role = take_option(&mut args, "--role");
            let args = ops::CollapseArgs { node, label, spec, file_path, in_contract, out_contract, node_type, stage, role, scope };
            match open_project(state_dir) {
                Ok(project) => match ops::collapse(&project.dir, &args) {
                    Ok(text) => { println!("{text}"); ExitCode::SUCCESS }
                    Err(msg) => { eprintln!("ERROR: {msg}"); ExitCode::FAILURE }
                },
                Err(code) => code,
            }
        }
        Some("focus") => {
            let node = take_option(&mut args, "--node");
            let scope = take_option(&mut args, "--in").unwrap_or_default();
            match open_project(state_dir) {
                Ok(project) => {
                    println!("{}", focus::focus_scoped(&project, node.as_deref(), &scope));
                    ExitCode::SUCCESS
                }
                Err(code) => code,
            }
        }
        Some("export-ir") => {
            let out = take_option(&mut args, "--out");
            let diagram_type = take_option(&mut args, "--type")
                .unwrap_or_else(|| "architecture".to_string())
                .to_ascii_lowercase();
            match open_project(state_dir) {
                Ok(project) => {
                    // 两种图型都由 build_ir 分派；不支持的图型会返回明确错误，
                    // 绝不静默退化成架构图（那会让调用方拿到错图）。
                    let ir = match archify_ir::build_ir(&project, &diagram_type) {
                        Ok(value) => value,
                        Err(message) => {
                            eprintln!("ERROR: {message}");
                            return ExitCode::FAILURE;
                        }
                    };
                    let target = match out {
                        Some(path) => PathBuf::from(path),
                        // 默认路径与 Python 侧保持一致：<state_dir>/archify-<type>.json
                        None => project.dir.join(format!("archify-{diagram_type}.json")),
                    };
                    if let Some(parent) = target.parent() {
                        let _ = fs::create_dir_all(parent);
                    }
                    let body = match serde_json::to_string_pretty(&ir) {
                        Ok(text) => text,
                        Err(err) => {
                            eprintln!("ERROR: 序列化 IR 失败：{err}");
                            return ExitCode::FAILURE;
                        }
                    };
                    match fs::write(&target, body) {
                        Ok(()) => {
                            let list_len = |key: &str| {
                                ir.get(key)
                                    .and_then(|v| v.as_array())
                                    .map(|a| a.len())
                                    .unwrap_or(0)
                            };
                            let detail = if diagram_type == "sequence" {
                                format!(
                                    "{} 个参与者，{} 条消息",
                                    list_len("participants"),
                                    list_len("messages")
                                )
                            } else {
                                format!(
                                    "{} 个组件，{} 条连线",
                                    list_len("components"),
                                    list_len("connections")
                                )
                            };
                            println!("已成功导出 Archify IR 至：{}", target.display());
                            println!("（{detail}）");
                            ExitCode::SUCCESS
                        }
                        Err(err) => {
                            eprintln!("ERROR: 写入 IR 失败：{err}");
                            ExitCode::FAILURE
                        }
                    }
                }
                Err(code) => code,
            }
        }
        Some("export-ui") => {
            let out = take_option(&mut args, "--out");
            let Some(out) = out else {
                eprintln!("用法：arch-grower export-ui --out <文件路径>");
                return ExitCode::from(2);
            };
            match open_project(state_dir) {
                Ok(project) => match dashboard::export(&project, &PathBuf::from(&out)) {
                    Ok(()) => {
                        println!("已导出交互式架构看板：{out}");
                        ExitCode::SUCCESS
                    }
                    Err(msg) => {
                        eprintln!("ERROR: {msg}");
                        ExitCode::FAILURE
                    }
                },
                Err(code) => code,
            }
        }
        Some("serve") => {
            let port = take_option(&mut args, "--port")
                .and_then(|p| p.parse::<u16>().ok())
                .unwrap_or(8765);
            let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
            let dir = state_dir
                .map(PathBuf::from)
                .unwrap_or_else(|| state::resolve_state_dir(&cwd));
            if !dir.is_dir() {
                eprintln!("状态目录不存在：{}", dir.display());
                return ExitCode::FAILURE;
            }
            match arch_grower::serve::run(dir, port) {
                Ok(()) => ExitCode::SUCCESS,
                Err(msg) => {
                    eprintln!("ERROR: {msg}");
                    ExitCode::FAILURE
                }
            }
        }
        _ => {
            eprintln!(
                "用法：arch-grower <version|roundtrip|status|export-ui|export-ir|serve> [--state-dir DIR]"
            );
            ExitCode::from(2)
        }
    }
}

/// 自检：把状态文件读入再按 Python 格式写出，逐字节比对。
fn roundtrip(state_dir: &Path) -> ExitCode {
    if !state_dir.is_dir() {
        eprintln!("状态目录不存在：{}", state_dir.display());
        return ExitCode::from(2);
    }
    let mut failed = false;
    for name in ["graph.json", "records.json"] {
        let path = state_dir.join(name);
        if !path.is_file() {
            println!("{name}: 跳过（不存在）");
            continue;
        }
        match state::roundtrip_check(&path) {
            Ok((true, _)) => println!("{name}: 一致"),
            Ok((false, Some(idx))) => {
                failed = true;
                println!("{name}: 不一致，首个差异在字节 {idx}");
            }
            Ok((false, None)) => {
                failed = true;
                println!("{name}: 不一致");
            }
            Err(msg) => {
                failed = true;
                println!("{name}: 失败 —— {msg}");
            }
        }
    }
    if failed {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}
