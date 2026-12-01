//! 二进制入口。P0 阶段只有自检命令，后续按计划接入完整命令面。

use arch_grower::state;
use std::path::PathBuf;
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("version") | Some("--version") => {
            println!("arch-grower {} (rust)", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        Some("roundtrip") => {
            let mut dir: Option<PathBuf> = None;
            let mut it = args[1..].iter();
            while let Some(arg) = it.next() {
                match arg.as_str() {
                    "--state-dir" => dir = it.next().map(PathBuf::from),
                    other => {
                        eprintln!("未知参数：{other}");
                        return ExitCode::from(2);
                    }
                }
            }
            let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
            let state_dir = dir.unwrap_or_else(|| state::resolve_state_dir(&cwd));
            roundtrip(&state_dir)
        }
        _ => {
            eprintln!("用法：arch-grower <version|roundtrip> [--state-dir DIR]");
            ExitCode::from(2)
        }
    }
}

/// 自检：把状态文件读入再按 Python 格式写出，逐字节比对。
/// 这是整个移植的第一道门——格式漂移在这里就会被抓住。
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
