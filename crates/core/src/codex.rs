//! Codex. Conversations are rows of ~/.codex/state_5.sqlite; what was said is the "rollout" file each row points to.
use crate::text::short;
use crate::{project, Conv, Msg};
use rusqlite::{Connection, OpenFlags};
use serde_json::Value;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

/// Codex has no "busy" flag in its files: something written in the last minutes counts as working.
const BUSY_MS: i64 = 3 * 60 * 1000;

/// `root` is the tool's own folder: ~/.codex, or the folder of an extra account.
pub fn list(root: &Path, account: &str, machine: &str, days: u64) -> Vec<Conv> {
    let db = root.join("state_5.sqlite");
    let Ok(con) = Connection::open_with_flags(&db, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX) else { return vec![] };
    let _ = con.busy_timeout(std::time::Duration::from_millis(1500));
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0);
    // 'exec' and sub-agents are calls another program made; nobody talks to those.
    let sql = "SELECT id, rollout_path, source, cwd, COALESCE(NULLIF(name,''), NULLIF(title,''), ''), COALESCE(updated_at_ms, updated_at*1000) FROM threads
               WHERE archived=0 AND source NOT LIKE '%subagent%' AND COALESCE(updated_at_ms, updated_at*1000) > ?1 ORDER BY 6 DESC LIMIT 2000";
    let mine = crate::owned();
    let Ok(mut q) = con.prepare(sql) else { return vec![] };
    let rows = q.query_map([now - (days as i64) * 86_400_000], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, String>(3)?, r.get::<_, String>(4)?, r.get::<_, i64>(5)?)));
    let Ok(rows) = rows else { return vec![] };
    rows.flatten()
        // a call this workbench started is a conversation; the other 'exec' calls are programs talking to Codex
        .filter(|(id, _, source, ..)| source != "exec" || mine.contains(id))
        .map(|(id, path, source, cwd, title, at)| Conv {
            id,
            tool: "codex",
            title: if title.trim().is_empty() || title.trim_start().starts_with('<') { "沒有標題".into() } else { short(&title, 60) },
            project: project(&cwd),
            cwd: cwd.trim_start_matches(r"\\?\").to_string(),
            account: account.to_string(),
            machine: machine.to_string(),
            via: match source.as_str() {
                "vscode" => "桌面 App",
                "cli" => "終端機",
                "exec" => "工作台",
                _ => "其他",
            }
            .to_string(),
            state: if now - at < BUSY_MS { "busy" } else { "closed" },
            updated_ms: at,
            path: path.trim_start_matches(r"\\?\").to_string(),
        })
        .collect()
}

fn said(content: &Value) -> String {
    content.as_array().map(|a| a.iter().filter_map(|p| p["text"].as_str()).collect::<Vec<_>>().join("\n")).unwrap_or_default()
}

pub fn line(l: &str) -> Vec<Msg> {
    let Ok(v) = serde_json::from_str::<Value>(l) else { return vec![] };
    if v["type"].as_str() != Some("response_item") {
        return vec![];
    }
    let p = &v["payload"];
    let at = v["timestamp"].as_str().unwrap_or("").to_string();
    let msg = |role, kind, text: String, tool: &str| vec![Msg { role, kind, text, tool: tool.to_string(), at: at.clone() }];
    match p["type"].as_str() {
        Some("message") => {
            let text = said(&p["content"]);
            // text in angle brackets at the start is what the program tells the model, not what a person typed
            match p["role"].as_str() {
                Some("user") if !text.trim().is_empty() && !text.trim_start().starts_with('<') => msg("user", "text", text.trim().to_string(), ""),
                Some("assistant") if !text.trim().is_empty() => msg("assistant", "text", text.trim().to_string(), ""),
                _ => vec![],
            }
        }
        Some("function_call") | Some("custom_tool_call") => {
            let input = p["arguments"].as_str().or_else(|| p["input"].as_str()).unwrap_or("");
            msg("assistant", "tool", short(input, 200), p["name"].as_str().unwrap_or("tool"))
        }
        Some("function_call_output") | Some("custom_tool_call_output") => {
            let out = p["output"].as_str().map(str::to_string).unwrap_or_else(|| said(&p["output"]));
            msg("user", "result", short(&out, 1200), "")
        }
        _ => vec![],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_becomes_what_was_said() {
        let user = r#"{"timestamp":"t","type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"檢查訂單"}]}}"#;
        assert_eq!(line(user)[0].text, "檢查訂單");
        let hidden = r#"{"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"<recommended_plugins>x"}]}}"#;
        assert!(line(hidden).is_empty());
        let dev = r#"{"type":"response_item","payload":{"type":"message","role":"developer","content":[{"type":"input_text","text":"rules"}]}}"#;
        assert!(line(dev).is_empty());
        let call = r#"{"type":"response_item","payload":{"type":"function_call","name":"shell","arguments":"{\"cmd\":\"ls\"}"}}"#;
        assert_eq!((line(call)[0].kind, line(call)[0].tool.as_str()), ("tool", "shell"));
        assert!(line(r#"{"type":"event_msg","payload":{"type":"token_count"}}"#).is_empty());
    }
}
