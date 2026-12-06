//! 本地活看板服务，对应 Python 的 `serve.py`。
//!
//! P1 只做只读路由：页面、`/api/data`、`/api/rev`。折叠等写接口在 P2 接入，
//! 现在收到 POST 会明确返回 501，而不是假装成功。
//!
//! 只绑定 127.0.0.1：看板里能改状态，绑到 0.0.0.0 等于把写入口挂到局域网。

use crate::dashboard;
use crate::model::Project;
use serde_json::Value;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};

pub fn run(state_dir: PathBuf, port: u16) -> Result<(), String> {
    let listener = TcpListener::bind(("127.0.0.1", port))
        .map_err(|e| format!("绑定 127.0.0.1:{port} 失败：{e}"))?;
    println!("看板已启动：http://127.0.0.1:{port}/");
    for stream in listener.incoming() {
        match stream {
            Ok(s) => {
                let dir = state_dir.clone();
                std::thread::spawn(move || {
                    let _ = handle(s, &dir);
                });
            }
            Err(e) => eprintln!("接受连接失败：{e}"),
        }
    }
    Ok(())
}

fn handle(mut stream: TcpStream, state_dir: &Path) -> std::io::Result<()> {
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut request_line = String::new();
    reader.read_line(&mut request_line)?;
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("").to_string();
    let path = parts.next().unwrap_or("/").to_string();
    // 读掉请求头，POST 的 body 在 P2 才消费。
    let mut len = 0usize;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line)? == 0 {
            break;
        }
        if line.trim().is_empty() {
            break;
        }
        if let Some(rest) = line.to_ascii_lowercase().strip_prefix("content-length:") {
            len = rest.trim().parse().unwrap_or(0);
        }
    }
    let mut body = vec![0u8; len];
    if len > 0 {
        reader.read_exact(&mut body)?;
    }

    let project = match Project::load(state_dir) {
        Ok(p) => p,
        Err(msg) => return respond(&mut stream, 500, "text/plain; charset=utf-8", msg.as_bytes()),
    };
    let rev = project.graph.get("rev").and_then(Value::as_i64).unwrap_or(0);

    match (method.as_str(), path.split('?').next().unwrap_or("/")) {
        ("GET", "/") => {
            let html = dashboard::render_html(&project, true, rev);
            respond(&mut stream, 200, "text/html; charset=utf-8", html.as_bytes())
        }
        ("GET", "/api/data") => {
            let mut data = dashboard::payload(&project);
            if let Value::Object(ref mut map) = data {
                map.insert("rev".into(), Value::from(rev));
            }
            let text = serde_json::to_string(&data).unwrap_or_else(|_| "null".into());
            respond(&mut stream, 200, "application/json; charset=utf-8", text.as_bytes())
        }
        ("GET", "/api/rev") => {
            let text = format!("{{\"rev\":{rev}}}");
            respond(&mut stream, 200, "application/json; charset=utf-8", text.as_bytes())
        }
        ("GET", "/favicon.ico") => respond(&mut stream, 204, "text/plain", b""),
        ("POST", _) => respond(
            &mut stream,
            501,
            "application/json; charset=utf-8",
            r#"{"error":"写接口在 Rust 版 P2 阶段接入"}"#.as_bytes(),
        ),
        _ => respond(&mut stream, 404, "text/plain; charset=utf-8", b"not found"),
    }
}

fn respond(stream: &mut TcpStream, status: u16, ctype: &str, body: &[u8]) -> std::io::Result<()> {
    let reason = match status {
        200 => "OK",
        204 => "No Content",
        404 => "Not Found",
        500 => "Internal Server Error",
        501 => "Not Implemented",
        _ => "OK",
    };
    let head = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(head.as_bytes())?;
    stream.write_all(body)?;
    stream.flush()
}
