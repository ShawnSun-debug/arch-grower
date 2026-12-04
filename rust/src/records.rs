//! 记录文件的落盘与渲染，对应 Python 的 `records.py`。
//!
//! 结构：`records.json` 是唯一事实源，三份 markdown 是它的渲染产物。
//! 保存必须走「两阶段」：先写带旧摘要的 json、再写 md、最后回写新摘要，
//! 这样任何中途崩溃都能被 `_reconcile_rendered` 识别并自愈。

use crate::model::Project;
use crate::state;
use crate::views;
use serde_json::{json, Map, Value};
use std::path::Path;

pub const MARKER: &str = "<!-- arch-grower：本文件由 .arch/records.json 生成，请勿手改；用 arch verify / open / rescope / legacy 等命令维护 -->";
pub const GT_FILE: &str = "ground_truth.md";
pub const GY_FILE: &str = "graveyard.md";
pub const OPEN_FILE: &str = "open_items.md";

const GT_TITLE: &str = "# 已验证现实事实与硬约束 (Ground Truth)";
const GY_TITLE: &str = "# 废弃分支与踩坑记录 (Graveyard)";
const OPEN_TITLE: &str = "# 待办项 (Open Items)";

pub const OPEN_KINDS: [&str; 3] = ["decision", "research", "device_test"];
pub const OPEN_OWNERS: [&str; 2] = ["user", "agent"];

// ---------- SHA-256（标准实现，避免为一个摘要引入依赖） ----------

const K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

pub fn sha256_hex(data: &[u8]) -> String {
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
    ];
    let mut msg = data.to_vec();
    let bit_len = (data.len() as u64).wrapping_mul(8);
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in msg.chunks(64) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([chunk[i * 4], chunk[i * 4 + 1], chunk[i * 4 + 2], chunk[i * 4 + 3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let (mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh) =
            (h[0], h[1], h[2], h[3], h[4], h[5], h[6], h[7]);
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let mj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(mj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }
    h.iter().map(|x| format!("{x:08x}")).collect()
}

// ---------- 本地日期 ----------

/// 本地日期。`ARCH_TODAY` 只作为集成测试接缝：golden 里写死了 2026-12-02，
/// 直接用系统时钟会让逐字节对拍在隔天必然失败。
pub fn today() -> String {
    if let Ok(raw) = std::env::var("ARCH_TODAY") {
        let value = raw.trim();
        if !value.is_empty() {
            return value.to_string();
        }
    }
    platform_today()
}

#[cfg(windows)]
fn platform_today() -> String {
    #[repr(C)]
    struct SystemTime {
        year: u16,
        month: u16,
        day_of_week: u16,
        day: u16,
        hour: u16,
        minute: u16,
        second: u16,
        milliseconds: u16,
    }
    extern "system" {
        fn GetLocalTime(st: *mut SystemTime);
    }
    let mut st = SystemTime {
        year: 0,
        month: 0,
        day_of_week: 0,
        day: 0,
        hour: 0,
        minute: 0,
        second: 0,
        milliseconds: 0,
    };
    unsafe { GetLocalTime(&mut st) };
    format!("{:04}-{:02}-{:02}", st.year, st.month, st.day)
}

#[cfg(not(windows))]
fn platform_today() -> String {
    // 非 Windows 先按 UTC 出日期；对拍机是 Windows，实际路径不会走到这里。
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let days = secs.div_euclid(86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02}")
}

/// 本地时间戳（`datetime.now().isoformat(timespec="seconds")` 等价）。
/// `ARCH_NOW` 是测试接缝，用来生成与 Python golden 相同的时间。
pub fn now_iso() -> String {
    if let Ok(raw) = std::env::var("ARCH_NOW") {
        let value = raw.trim();
        if !value.is_empty() {
            return value.to_string();
        }
    }
    platform_now_iso()
}

/// migrate-records 快照标签用的本地紧凑时间：`YYYYMMDD-HHMMSS`。
pub fn stamp() -> String {
    if let Ok(raw) = std::env::var("ARCH_STAMP") {
        let value = raw.trim();
        if !value.is_empty() {
            return value.to_string();
        }
    }
    let head: String = now_iso().chars().take(19).collect();
    let digits: String = head.chars().filter(|c| c.is_ascii_digit()).collect();
    if digits.len() >= 14 {
        format!("{}-{}", &digits[..8], &digits[8..14])
    } else {
        head.replace("-", "").replace(":", "").replace("T", "")
    }
}

#[cfg(windows)]
fn platform_now_iso() -> String {
    #[repr(C)]
    struct SystemTime {
        year: u16,
        month: u16,
        day_of_week: u16,
        day: u16,
        hour: u16,
        minute: u16,
        second: u16,
        milliseconds: u16,
    }
    extern "system" {
        fn GetLocalTime(st: *mut SystemTime);
    }
    let mut st = SystemTime {
        year: 0,
        month: 0,
        day_of_week: 0,
        day: 0,
        hour: 0,
        minute: 0,
        second: 0,
        milliseconds: 0,
    };
    unsafe { GetLocalTime(&mut st) };
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}",
        st.year, st.month, st.day, st.hour, st.minute, st.second
    )
}

#[cfg(not(windows))]
fn platform_now_iso() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let days = secs.div_euclid(86_400);
    let sod = secs.rem_euclid(86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}",
        sod / 3600, (sod % 3600) / 60, sod % 60
    )
}

// ---------- 读取与默认结构 ----------

pub fn default_records(char_limit: i64) -> Value {
    json!({
        "version": 1,
        "settings": {"global_fact_char_limit": char_limit},
        "rendered": {},
        "facts": [],
        "graveyard": [],
        "open_items": [],
        "legacy": []
    })
}

pub fn load(project: &Project) -> Result<Value, String> {
    let path = project.dir.join("records.json");
    let mut rec = match std::fs::read_to_string(&path) {
        Ok(text) => serde_json::from_str::<Value>(&text)
            .map_err(|e| format!("records.json 解析失败：{e}"))?,
        Err(_) => return Ok(default_records(3000)),
    };
    if !rec.is_object() {
        return Err("records.json 顶层必须是对象".to_string());
    }
    for (key, default) in [
        ("facts", json!([])),
        ("graveyard", json!([])),
        ("open_items", json!([])),
        ("legacy", json!([])),
        ("rendered", json!({})),
    ] {
        if !rec.get(key).map(Value::is_array).unwrap_or(false)
            && !(key == "rendered" && rec.get(key).map(Value::is_object).unwrap_or(false))
        {
            rec.as_object_mut().unwrap().insert(key.into(), default);
        }
    }
    Ok(rec)
}

fn list(rec: &Value, key: &str) -> Vec<Value> {
    rec.get(key).and_then(Value::as_array).cloned().unwrap_or_default()
}

pub fn scopes_of(item: &Value) -> Vec<String> {
    match item.get("scope") {
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(|s| s.as_str().map(str::to_string))
            .collect(),
        Some(Value::String(s)) => vec![s.clone()],
        _ => vec!["global".to_string()],
    }
}

/// 编号：`GT-01` / `GY-01` / `OI-01`，取同前缀最大值 +1。
pub fn next_id(items: &[Value], prefix: &str) -> String {
    let mut max = 0u32;
    for item in items {
        if let Some(id) = item.get("id").and_then(Value::as_str) {
            if let Some(rest) = id.strip_prefix(&format!("{prefix}-")) {
                if let Ok(n) = rest.parse::<u32>() {
                    max = max.max(n);
                }
            }
        }
    }
    format!("{prefix}-{:02}", max + 1)
}

// ---------- 渲染 ----------

fn fact_detail(f: &Value) -> String {
    let mut bits = Vec::new();
    if let Some(source) = f.get("source").and_then(Value::as_str).filter(|s| !s.is_empty()) {
        bits.push(format!("来源：{source}"));
    }
    if let Some(date) = f.get("date").and_then(Value::as_str).filter(|s| !s.is_empty()) {
        bits.push(format!("日期：{date}"));
    }
    let supersedes: Vec<String> = f
        .get("supersedes")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|s| s.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    if !supersedes.is_empty() {
        bits.push(format!("取代：{}", supersedes.join("、")));
    }
    if bits.is_empty() {
        String::new()
    } else {
        format!("  - {}", bits.join(" · "))
    }
}

/// markdown 里的事实行：只有 id/文本/约束，来源与取代放在缩进明细里。
fn fact_line_plain(f: &Value) -> String {
    let id = f.get("id").and_then(Value::as_str).unwrap_or("");
    let text = f.get("text").and_then(Value::as_str).unwrap_or("");
    let mut line = format!("- [{id}] {text}");
    if let Some(constraint) = f.get("constraint").and_then(Value::as_str) {
        if !constraint.is_empty() {
            line.push_str(&format!(" -> 架构约束：{constraint}"));
        }
    }
    line
}

fn fact_block(f: &Value) -> Vec<String> {
    let mut out = vec![fact_line_plain(f)];
    let detail = fact_detail(f);
    if !detail.is_empty() {
        out.push(detail);
    }
    if let Some(extra) = f.get("detail").and_then(Value::as_str).filter(|s| !s.is_empty()) {
        for line in extra.lines() {
            out.push(format!("  {line}"));
        }
    }
    out
}

fn render_ground_truth(rec: &Value) -> String {
    let mut out = vec![MARKER.to_string(), GT_TITLE.to_string(), String::new()];
    let facts = list(rec, "facts");
    let mut superseded_by: std::collections::HashMap<String, String> =
        std::collections::HashMap::new();
    for f in &facts {
        if let Some(items) = f.get("supersedes").and_then(Value::as_array) {
            for s in items {
                if let Some(sid) = s.as_str() {
                    superseded_by.insert(
                        sid.to_string(),
                        f.get("id").and_then(Value::as_str).unwrap_or("").to_string(),
                    );
                }
            }
        }
    }
    let active: Vec<&Value> = facts
        .iter()
        .filter(|f| {
            let id = f.get("id").and_then(Value::as_str).unwrap_or("");
            !superseded_by.contains_key(id)
        })
        .collect();

    let mut groups: Vec<(String, Vec<Value>)> = Vec::new();
    for f in &active {
        for scope in scopes_of(f) {
            match groups.iter_mut().find(|(s, _)| *s == scope) {
                Some((_, items)) => items.push((*f).clone()),
                None => groups.push((scope, vec![(*f).clone()])),
            }
        }
    }
    groups.sort_by(|a, b| a.0.cmp(&b.0));
    if groups.is_empty() {
        out.push("暂无记录。".to_string());
        out.push(String::new());
    }
    for (scope, items) in groups {
        out.push(format!("## 作用域 · {scope}"));
        out.push(String::new());
        for f in items {
            out.extend(fact_block(&f));
        }
        out.push(String::new());
    }

    let replaced: Vec<&Value> = facts
        .iter()
        .filter(|f| {
            let id = f.get("id").and_then(Value::as_str).unwrap_or("");
            superseded_by.contains_key(id)
        })
        .collect();
    if !replaced.is_empty() {
        out.push("## 已被取代（focus / export-task 默认不展示）".to_string());
        out.push(String::new());
        for f in replaced {
            let id = f.get("id").and_then(Value::as_str).unwrap_or("");
            out.push(fact_line_plain(f));
            out.push(format!(
                "  - 作用域：{} · 由 {} 取代",
                scopes_of(f).join(", "),
                superseded_by.get(id).cloned().unwrap_or_default()
            ));
        }
        out.push(String::new());
    }
    out.extend(render_legacy(rec, GT_FILE));
    out.join("\n")
}

fn render_graveyard(rec: &Value) -> String {
    let mut out = vec![MARKER.to_string(), GY_TITLE.to_string(), String::new()];
    let items = list(rec, "graveyard");
    if items.is_empty() {
        out.push("暂无记录。".to_string());
        out.push(String::new());
    }
    for g in &items {
        out.push(views::grave_line(g));
        let id = g.get("id").and_then(Value::as_str).unwrap_or("");
        let date = g.get("date").and_then(Value::as_str).unwrap_or("");
        out.push(format!("  - {id} · {date}"));
        if let Some(detail) = g.get("detail").and_then(Value::as_str).filter(|s| !s.is_empty()) {
            for line in detail.lines() {
                out.push(format!("  {line}"));
            }
        }
    }
    if !items.is_empty() {
        out.push(String::new());
    }
    out.extend(render_legacy(rec, GY_FILE));
    out.join("\n")
}

fn scope_join(item: &Value) -> String {
    let s = scopes_of(item).join(", ");
    if s.is_empty() {
        "global".to_string()
    } else {
        s
    }
}

fn kind_text(kind: &str) -> &'static str {
    match kind {
        "decision" => "待决策",
        "research" => "调研",
        "device_test" => "真机验证",
        _ => "待办",
    }
}

fn owner_text(owner: &str) -> &'static str {
    match owner {
        "user" => "用户处理",
        "agent" => "代理处理",
        _ => "待处理",
    }
}

fn render_open_items(rec: &Value) -> String {
    let mut out = vec![MARKER.to_string(), OPEN_TITLE.to_string(), String::new()];
    let items = list(rec, "open_items");
    let active: Vec<&Value> = items
        .iter()
        .filter(|o| o.get("status").and_then(Value::as_str) != Some("resolved"))
        .collect();
    out.push("## 未关闭".to_string());
    out.push(String::new());
    if active.is_empty() {
        out.push("暂无。".to_string());
    } else {
        for o in active {
            let id = o.get("id").and_then(Value::as_str).unwrap_or("");
            let question = o.get("question").and_then(Value::as_str).unwrap_or("");
            out.push(format!("- [{id}] {question}"));
            let blocking = o.get("blocking").and_then(Value::as_bool).unwrap_or(false);
            let mut bits = vec![
                scope_join(o),
                kind_text(o.get("kind").and_then(Value::as_str).unwrap_or("")).to_string(),
                owner_text(o.get("owner").and_then(Value::as_str).unwrap_or("")).to_string(),
            ];
            if blocking {
                bits.push("卡开发".to_string());
            }
            if let Some(created) = o.get("created").and_then(Value::as_str) {
                bits.push(format!("登记：{created}"));
            }
            out.push(format!("  - 作用域：{}", bits.join(" · ")));
        }
    }
    out.push(String::new());
    let resolved: Vec<&Value> = items
        .iter()
        .filter(|o| o.get("status").and_then(Value::as_str) == Some("resolved"))
        .collect();
    if resolved.is_empty() {
        out.extend(render_legacy(rec, OPEN_FILE));
        return out.join("\n");
    }
    out.push("## 已解决".to_string());
    out.push(String::new());
    {
        for o in resolved {
            let id = o.get("id").and_then(Value::as_str).unwrap_or("");
            let question = o.get("question").and_then(Value::as_str).unwrap_or("");
            out.push(format!("- [{id}] {question}"));
            let date = o.get("resolved_at").and_then(Value::as_str).unwrap_or("");
            out.push(format!("  - 作用域：{} · 解决：{date}", scope_join(o)));
            if let Some(resolution) = o.get("resolution").and_then(Value::as_str) {
                if !resolution.is_empty() {
                    out.push(format!("  - 结论：{resolution}"));
                }
            }
        }
    }
    out.push(String::new());
    out.extend(render_legacy(rec, OPEN_FILE));
    out.join("\n")
}

fn render_legacy(rec: &Value, source: &str) -> Vec<String> {
    let legacy_items = list(rec, "legacy");
    let items: Vec<&Value> = legacy_items
        .iter()
        .filter(|lg| {
            lg.get("source").and_then(Value::as_str) == Some(source)
                && lg.get("status").and_then(Value::as_str) != Some("resolved")
        })
        .collect();
    if items.is_empty() {
        return Vec::new();
    }
    let mut out = vec![
        "## 未分类遗留记录（待人工处理：arch legacy list / legacy show / legacy resolve）".to_string(),
        String::new(),
    ];
    for lg in items {
        out.push(format!("### {}", lg.get("id").and_then(Value::as_str).unwrap_or("")));
        out.push(String::new());
        out.push(lg.get("text").and_then(Value::as_str).unwrap_or("").to_string());
        out.push(String::new());
    }
    out
}

pub fn render_all(rec: &Value) -> Vec<(&'static str, String)> {
    vec![
        (GT_FILE, render_ground_truth(rec)),
        (GY_FILE, render_graveyard(rec)),
        (OPEN_FILE, render_open_items(rec)),
    ]
}

fn digests(rendered: &[(&'static str, String)]) -> Value {
    let mut map = Map::new();
    for (name, text) in rendered {
        map.insert(
            name.to_string(),
            Value::String(format!("sha256:{}", sha256_hex(text.as_bytes()))),
        );
    }
    Value::Object(map)
}

/// 两阶段保存：旧摘要的 json → md → 新摘要的 json。
pub fn save(project: &Project, rec: Value) -> Result<(), String> {
    save_in(&project.dir, rec)
}

pub fn save_in(dir: &Path, mut rec: Value) -> Result<(), String> {
    let rendered = render_all(&rec);
    let old_digests = rec
        .get("rendered")
        .cloned()
        .unwrap_or_else(|| Value::Object(Map::new()));
    rec.as_object_mut()
        .unwrap()
        .insert("rendered".into(), old_digests);
    state::write_json_atomic(&dir.join("records.json"), &rec)?;
    for (name, text) in &rendered {
        std::fs::write(dir.join(name), text.as_bytes())
            .map_err(|e| format!("写 {name} 失败：{e}"))?;
    }
    let new_digests = digests(&rendered);
    rec.as_object_mut()
        .unwrap()
        .insert("rendered".into(), new_digests);
    state::write_json_atomic(&dir.join("records.json"), &rec)?;
    Ok(())
}
