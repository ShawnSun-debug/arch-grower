//! 二进制入口。P1 阶段只有只读命令，写命令在 P2 接入。

use arch_grower::{model::Project, state, views};
use std::path::PathBuf;
use std::process::ExitCode;

/// 支持的全局选项：`--state-dir DIR`（必须在子命令之后，与 Python 的预扫描语义
/// 不同——Rust 版统一允许放在任意位置）。
fn take_state_dir(args: &mut Vec<String>) -> Option<PathBuf> {
    let mut found = None;
    let mut kept = Vec::with_capacity(args.len());
    let mut it = std::mem::take(args).into_iter();
    while let Some(arg) = it.next() {
        if arg == "--state-dir" {
            found = it.next().map(PathBuf::from);
        } else if let Some(rest) = arg.strip_prefix("--state-dir=") {
            found = Some(PathBuf::from(rest));
        } else {
            kept.push(arg);
        }
    }
    *args = kept;
    found
}

fn open_project(state_dir: Option<PathBuf>) -> Result<Project, ExitCode> {
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let dir = state_dir.unwrap_or_else(|| state::resolve_state_dir(&cwd));
    match Project::load(&dir) {
        Ok(p) => Ok(p),
        Err(msg) => {
            eprintln!("{msg}");
            Err(ExitCode::FAILURE)
        }
    }
}

fn main() -> ExitCode {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let state_dir = take_state_dir(&mut args);

    match args.first().map(String::as_str) {
        Some("version") | Some("--version") => {
            println!("arch-grower {} (rust)", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        Some("roundtrip") => {
            let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
            let dir = state_dir.unwrap_or_else(|| state::resolve_state_dir(&cwd));
            roundtrip(&dir)
        }
        Some("status") => match open_project(state_dir) {
            Ok(project) => {
                println!("{}", views::status(&project));
                ExitCode::SUCCESS
            }
            Err(code) => code,
        },
        _ => {
            eprintln!("用法：arch-grower <version|roundtrip|status> [--state-dir DIR]");
            ExitCode::from(2)
        }
    }
}

/// 自检：把状态文件读入再按 Python 格式写出，逐字节比对。
fn roundtrip(state_dir: &PathBuf) -> ExitCode {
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
