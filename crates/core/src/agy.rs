//! Antigravity (Gemini), the desktop app. Its conversations are rows of ~/.gemini/antigravity/conversation_summaries.db;
//! what was said is brain/<id>/.system_generated/logs/transcript.jsonl. Calls another program made through the
//! command-line tool live in the same table (thousands a week) and are left out.
use crate::text::short;
use crate::{project, Conv, Msg};
use rusqlite::{Connection, OpenFlags};
use serde_json::Value;
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

fn unescape(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// "file:///C:/a/b" or "file:///Users/a/b" as a folder of this computer.
fn folder(uris: &str) -> String {
    let first = serde_json::from_str::<Vec<String>>(uris).ok().and_then(|v| v.into_iter().next()).unwrap_or_default();
    let p = unescape(first.trim_start_matches("file://"));
    let p = if p.len() > 2 && p.as_bytes()[0] == b'/' && p.as_bytes()[2] == b':' { p[1..].to_string() } else { p };
    if cfg!(windows) { p.replace('/', "\\") } else { p }
}

pub fn list(home: &Path, machine: &str, days: u64) -> Vec<Conv> {
    let root = home.join(".gemini").join("antigravity");
    let Ok(con) = Connection::open_with_flags(root.join("conversation_summaries.db"), OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX) else { return vec![] };
    let _ = con.busy_timeout(Duration::from_millis(1500));
    // Conversations this workbench started go through the command-line tool and are kept in its own folder; they are listed too.
    let mine: Vec<String> = crate::owned().into_iter().filter(|i| i.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')).map(|i| format!("'{i}'")).collect();
    let sql = format!("SELECT conversation_id, title, workspace_uris, status, app_data_dir FROM conversation_summaries WHERE parent_conversation_id='' AND (app_data_dir='antigravity' OR conversation_id IN ({})) ORDER BY last_modified_time DESC LIMIT 300", mine.join(","));
    let Ok(mut q) = con.prepare(&sql) else { return vec![] };
    let Ok(rows) = q.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, String>(3)?, r.get::<_, String>(4)?))) else { return vec![] };
    let since = SystemTime::now() - Duration::from_secs(days * 86400);
    rows.flatten()
        .filter_map(|(id, title, uris, status, dir)| {
            let cli = dir == "antigravity-cli";
            if !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
                return None;
            }
            let path = home.join(".gemini").join(if cli { "antigravity-cli" } else { "antigravity" }).join("brain").join(&id).join(".system_generated").join("logs").join("transcript.jsonl");
            let changed = std::fs::metadata(&path).ok()?.modified().ok()?;
            if changed < since {
                return None;
            }
            let cwd = folder(&uris);
            let fresh = SystemTime::now().duration_since(changed).map(|d| d < Duration::from_secs(180)).unwrap_or(false);
            Some(Conv {
                id,
                tool: "agy",
                title: if title.trim().is_empty() { "沒有標題".into() } else { short(&title, 60) },
                project: project(&cwd),
                cwd,
                account: String::new(),
                machine: machine.to_string(),
                via: if cli { "工作台" } else { "桌面 App" }.into(),
                state: if status.ends_with("_RUNNING") || fresh { "busy" } else { "closed" },
                updated_ms: changed.duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0),
                path: path.to_string_lossy().into_owned(),
            })
        })
        .collect()
}

/// Argument values are stored as text in quotes.
fn plain(v: &Value) -> String {
    let s = v.as_str().map(str::to_string).unwrap_or_else(|| v.to_string());
    serde_json::from_str::<String>(&s).unwrap_or(s)
}

const WRITES: [&str; 4] = ["write_to_file", "write_file", "edit_file", "replace_file_content"];

/// What a tool was asked to do, in one line. For a tool that writes a file that is the file, so the right pane can list it.
fn asked(name: &str, args: &Value) -> String {
    let keys: &[&str] = if WRITES.contains(&name) { &["TargetFile", "AbsolutePath", "Path", "FilePath"] } else { &["toolSummary", "CommandLine", "Path", "AbsolutePath", "Query", "focus", "Description", "Prompt"] };
    for k in keys {
        if !args[*k].is_null() {
            return short(&plain(&args[*k]), 200);
        }
    }
    short(&args.to_string(), 200)
}

pub fn line(l: &str) -> Vec<Msg> {
    let Ok(v) = serde_json::from_str::<Value>(l) else { return vec![] };
    let at = v["created_at"].as_str().unwrap_or("").to_string();
    let msg = |role, kind, text: String, tool: &str| Msg { role, kind, text, tool: tool.to_string(), at: at.clone() };
    let content = v["content"].as_str().unwrap_or("");
    match v["type"].as_str() {
        // what the person typed sits between two marks; the rest is added by the program
        Some("USER_INPUT") => {
            let said = content.split_once("<USER_REQUEST>").map(|x| x.1).and_then(|r| r.split_once("</USER_REQUEST>")).map(|x| x.0).unwrap_or(content).trim();
            if said.is_empty() { vec![] } else { vec![msg("user", "text", said.to_string(), "")] }
        }
        Some("PLANNER_RESPONSE") => {
            let mut out = Vec::new();
            if !content.trim().is_empty() {
                out.push(msg("assistant", "text", content.trim().to_string(), ""));
            }
            for t in v["tool_calls"].as_array().into_iter().flatten() {
                let name = t["name"].as_str().unwrap_or("tool");
                out.push(msg("assistant", "tool", asked(name, &t["args"]), name));
            }
            out
        }
        Some("GENERIC") if !content.trim().is_empty() => vec![msg("user", "result", short(content, 1200), "")],
        _ => vec![],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_becomes_what_was_said() {
        let user = r#"{"type":"USER_INPUT","created_at":"t","content":"<USER_REQUEST>\n實拍照有了嗎\n</USER_REQUEST>\n<ADDITIONAL_METADATA>x</ADDITIONAL_METADATA>"}"#;
        assert_eq!(line(user)[0].text, "實拍照有了嗎");
        let reply = r#"{"type":"PLANNER_RESPONSE","content":"有了","tool_calls":[{"name":"write_to_file","args":{"TargetFile":"\"C:\\\\a\\\\b.html\"","CodeContent":"x"}},{"name":"run_command","args":{"CommandLine":"\"dir\""}}]}"#;
        let got = line(reply);
        assert_eq!(got.iter().map(|m| (m.kind, m.text.as_str(), m.tool.as_str())).collect::<Vec<_>>(), vec![("text", "有了", ""), ("tool", r"C:\a\b.html", "write_to_file"), ("tool", "dir", "run_command")]);
        assert_eq!(line(r#"{"type":"GENERIC","content":"OK"}"#)[0].kind, "result");
        assert!(line(r#"{"type":"SYSTEM_MESSAGE","content":"x"}"#).is_empty());
        assert!(line(r#"{"type":"CHECKPOINT","content":"x"}"#).is_empty());
    }

    #[test]
    fn a_workspace_address_becomes_a_folder() {
        let f = folder(r#"["file:///C:/Users/me/Documents/%E6%97%A5%E5%B8%B8/app"]"#);
        assert_eq!(f.replace('\\', "/"), "C:/Users/me/Documents/日常/app");
        assert_eq!(folder("[]"), "");
    }
}
