//! Claude Code. Open conversations have a small file in ~/.claude/sessions (name, folder, busy or idle);
//! what was said is one .jsonl per conversation in ~/.claude/projects/<folder>/.
use crate::text::{head, short, tail};
use crate::{project, Conv, Msg};
use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use sysinfo::{Pid, ProcessesToUpdate, System};

struct Live {
    name: String,
    cwd: String,
    busy: bool,
    via: &'static str,
}

fn via(entry: &str) -> &'static str {
    match entry {
        "claude-vscode" => "VS Code",
        "claude-desktop" => "桌面 App",
        "cli" => "終端機",
        _ => "其他",
    }
}

fn live(root: &Path) -> HashMap<String, Live> {
    let mut found = Vec::new();
    if let Ok(dir) = std::fs::read_dir(root.join("sessions")) {
        for e in dir.flatten() {
            let Ok(text) = std::fs::read_to_string(e.path()) else { continue };
            let Ok(v) = serde_json::from_str::<Value>(&text) else { continue };
            let (Some(id), Some(pid)) = (v["sessionId"].as_str(), v["pid"].as_u64()) else { continue };
            if v["kind"].as_str() != Some("interactive") {
                continue;
            }
            found.push((pid as u32, id.to_string(), Live { name: v["name"].as_str().unwrap_or("").to_string(), cwd: v["cwd"].as_str().unwrap_or("").to_string(), busy: v["status"].as_str() == Some("busy"), via: via(v["entrypoint"].as_str().unwrap_or("")) }));
        }
    }
    // The file of a conversation that was closed stays behind: only a running program counts.
    let pids: Vec<Pid> = found.iter().map(|f| Pid::from_u32(f.0)).collect();
    let mut sys = System::new();
    sys.refresh_processes(ProcessesToUpdate::Some(&pids), true);
    found.into_iter().filter(|f| sys.process(Pid::from_u32(f.0)).is_some()).map(|f| (f.1, f.2)).collect()
}

/// What a closed conversation's file says about it. Reading it costs two disk reads, so it is kept until the file changes.
#[derive(Clone)]
struct Seen {
    human: bool,
    title: Option<String>,
    cwd: String,
    via: &'static str,
}

/// A turn a person typed is marked in the file. A conversation without one was started by a program
/// (a translation, a review): hundreds a day, and nobody talks to them.
const HUMAN: &str = r#""origin":{"kind":"human""#;

fn seen(path: &Path, len: u64, changed: SystemTime) -> Seen {
    static CACHE: OnceLock<Mutex<HashMap<PathBuf, (u64, SystemTime, Seen)>>> = OnceLock::new();
    let cache = CACHE.get_or_init(Default::default);
    if let Some((l, c, s)) = cache.lock().unwrap().get(path) {
        if *l == len && *c == changed {
            return s.clone();
        }
    }
    let end = tail(path, 256 << 10);
    // the first turn is at the start of the file; in a long conversation the end can be all tool work
    let human = end.contains(HUMAN) || (len > (256 << 10) && head(path, 96 << 10).contains(HUMAN));
    let entry = last_value(&end, "entrypoint").unwrap_or_default();
    let s = Seen {
        human,
        title: last_value(&end, "aiTitle").or_else(|| last_value(&end, "lastPrompt").map(|p| short(&p, 40))),
        cwd: last_value(&end, "cwd").unwrap_or_default(),
        via: via(&entry),
    };
    cache.lock().unwrap().insert(path.to_path_buf(), (len, changed, s.clone()));
    s
}

/// The value of `"key":"..."` at its last place in the text, without parsing every line around it.
fn last_value(text: &str, key: &str) -> Option<String> {
    let mark = format!("\"{key}\":\"");
    let at = text.rfind(&mark)? + mark.len();
    let rest = &text[at..];
    let mut end = 0;
    let bytes = rest.as_bytes();
    while end < bytes.len() && bytes[end] != b'"' {
        end += if bytes[end] == b'\\' { 2 } else { 1 };
    }
    serde_json::from_str::<String>(&format!("\"{}\"", rest.get(..end)?)).ok()
}

pub fn is_live(root: &Path, id: &str) -> bool {
    live(root).contains_key(id)
}

/// `root` is the tool's own folder: ~/.claude, or the folder of an extra account.
pub fn list(root: &Path, account: &str, machine: &str, days: u64) -> Vec<Conv> {
    let open = live(root);
    let mine = crate::owned();
    let since = SystemTime::now() - Duration::from_secs(days * 86400);
    let mut out = Vec::new();
    let Ok(folders) = std::fs::read_dir(root.join("projects")) else { return out };
    for folder in folders.flatten() {
        let Ok(files) = std::fs::read_dir(folder.path()) else { continue };
        for f in files.flatten() {
            let path = f.path();
            if path.extension().and_then(|e| e.to_str()) != Some("jsonl") {
                continue;
            }
            let Some(id) = path.file_stem().and_then(|s| s.to_str()).map(str::to_string) else { continue };
            let Ok(meta) = f.metadata() else { continue };
            let changed = meta.modified().unwrap_or(UNIX_EPOCH);
            let now = open.get(&id);
            if now.is_none() && changed < since && !mine.contains(&id) {
                continue;
            }
            let file = seen(&path, meta.len(), changed);
            if now.is_none() && !file.human && !mine.contains(&id) {
                continue;
            }
            let title = now.map(|l| l.name.clone()).filter(|n| !n.is_empty()).or(file.title).unwrap_or_else(|| "沒有標題".into());
            let cwd = now.map(|l| l.cwd.clone()).unwrap_or(file.cwd);
            out.push(Conv {
                id: id.clone(),
                tool: "claude",
                title,
                project: project(&cwd),
                cwd: cwd.clone(),
                account: account.to_string(),
                machine: machine.to_string(),
                // a conversation this workbench speaks in was last written by the workbench, whatever its file calls that
                via: now.map(|l| l.via).unwrap_or(if mine.contains(&id) { "工作台" } else { file.via }).to_string(),
                state: match now {
                    Some(l) if l.busy => "busy",
                    Some(_) => "open",
                    None => "closed",
                },
                updated_ms: changed.duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0),
                path: path.to_string_lossy().into_owned(),
            });
        }
    }
    out
}

/// What a tool was asked to do, in one line.
fn asked(input: &Value) -> String {
    for k in ["description", "command", "file_path", "pattern", "query", "url", "prompt", "skill", "path"] {
        if let Some(s) = input[k].as_str() {
            return short(s, 200);
        }
    }
    short(&input.to_string(), 200)
}

fn result_text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Array(a) => a.iter().filter_map(|x| x["text"].as_str()).collect::<Vec<_>>().join("\n"),
        _ => String::new(),
    }
}

/// Notes the program adds for the model are not something a person said.
fn note(s: &str) -> bool {
    let s = s.trim_start();
    s.starts_with("<system-reminder>") || s.starts_with("<local-command") || s.starts_with("<command-name>") || s.starts_with("<task-notification>") || s.starts_with("Caveat:") || s.starts_with("[Request interrupted")
}

/// One line of the file becomes zero or more lines on screen.
pub fn line(l: &str) -> Vec<Msg> {
    let Ok(v) = serde_json::from_str::<Value>(l) else { return vec![] };
    let role = match v["type"].as_str() {
        Some("user") => "user",
        Some("assistant") => "assistant",
        _ => return vec![],
    };
    if v["isSidechain"].as_bool() == Some(true) || v["isMeta"].as_bool() == Some(true) {
        return vec![];
    }
    let at = v["timestamp"].as_str().unwrap_or("").to_string();
    let msg = |kind, text: String, tool: &str| Msg { role, kind, text, tool: tool.to_string(), at: at.clone() };
    match &v["message"]["content"] {
        Value::String(s) if !note(s) && !s.trim().is_empty() => vec![msg("text", s.trim().to_string(), "")],
        Value::Array(parts) => parts
            .iter()
            .filter_map(|p| match p["type"].as_str()? {
                "text" => p["text"].as_str().filter(|s| !note(s) && !s.trim().is_empty()).map(|s| msg("text", s.trim().to_string(), "")),
                "tool_use" => Some(msg("tool", asked(&p["input"]), p["name"].as_str().unwrap_or("tool"))),
                "tool_result" => Some(msg("result", short(&result_text(&p["content"]), 1200), "")),
                _ => None,
            })
            .collect(),
        _ => vec![],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_becomes_what_was_said() {
        let user = r#"{"type":"user","timestamp":"t","message":{"role":"user","content":[{"type":"text","text":"你好"}]}}"#;
        assert_eq!(line(user), vec![Msg { role: "user", kind: "text", text: "你好".into(), tool: "".into(), at: "t".into() }]);
        let both = r#"{"type":"assistant","message":{"content":[{"type":"thinking","thinking":"x"},{"type":"text","text":"好"},{"type":"tool_use","name":"Bash","input":{"command":"ls","description":"列出檔案"}}]}}"#;
        let got = line(both);
        assert_eq!(got.iter().map(|m| (m.kind, m.text.as_str(), m.tool.as_str())).collect::<Vec<_>>(), vec![("text", "好", ""), ("tool", "列出檔案", "Bash")]);
        let result = r#"{"type":"user","message":{"content":[{"type":"tool_result","content":[{"type":"text","text":"a.txt"}]}]}}"#;
        assert_eq!(line(result)[0].kind, "result");
    }

    #[test]
    fn program_notes_and_side_work_are_left_out() {
        for l in [
            r#"{"type":"user","message":{"content":"<system-reminder>x</system-reminder>"}}"#,
            r#"{"type":"user","isSidechain":true,"message":{"content":"hi"}}"#,
            r#"{"type":"ai-title","aiTitle":"x"}"#,
            "not json",
        ] {
            assert!(line(l).is_empty(), "{l}");
        }
    }

    #[test]
    fn the_last_title_wins_and_escapes_are_read() {
        let t = r#"{"type":"ai-title","aiTitle":"舊"}
{"type":"ai-title","aiTitle":"新的 \"標題\""}"#;
        assert_eq!(last_value(t, "aiTitle").unwrap(), "新的 \"標題\"");
        assert_eq!(last_value(t, "nope"), None);
    }
}
