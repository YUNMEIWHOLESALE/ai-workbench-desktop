//! Starting a tool's own command-line program so that it continues or starts a conversation, and reading how that ended.
//! Used by the window on this computer and by the helper on another computer (crates/node).
use serde_json::Value;
use std::io::BufRead;
use std::path::PathBuf;
use std::process::Command;

pub fn no_window(c: &mut Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW: no black window flashes
    }
    let _ = c;
}

pub fn plain_id(id: &str) -> bool {
    // never starts with '-': it is handed to programs as an argument and must not read as an option
    !id.is_empty() && id.len() < 80 && !id.starts_with('-') && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

/// Where a tool is installed. A program started by the system at sign-in has a short search path, so the usual places are looked at first.
fn find(name: &str) -> PathBuf {
    let home = crate::home();
    let exe = if cfg!(windows) { format!("{name}.exe") } else { name.to_string() };
    let mut places = vec![home.join(".local").join("bin").join(&exe)];
    if cfg!(windows) {
        if let Some(d) = std::env::var_os("LOCALAPPDATA") {
            places.push(PathBuf::from(d).join(name).join("bin").join(&exe));
        }
    } else {
        places.push(PathBuf::from("/opt/homebrew/bin").join(name));
        places.push(PathBuf::from("/usr/local/bin").join(name));
    }
    places.into_iter().find(|p| p.exists()).unwrap_or_else(|| PathBuf::from(name))
}

/// The command that continues (or starts) a conversation. For Claude and Codex the words come in on standard input.
/// `account` = "" for the usual sign-in; else the tool is pointed at that account's own folder.
pub fn program(tool: &str, id: &str, fresh: bool, text: &str, account: &str) -> Result<Command, String> {
    if !plain_id(id) {
        return Err("這個對話的編號不對".into());
    }
    let dir = if account.is_empty() { None } else { Some(crate::account_dir(tool, account).ok_or("找不到這個帳號")?) };
    let mut c = match tool {
        "claude" => {
            let mut c = Command::new(find("claude"));
            c.args(["-p", "--output-format", "stream-json", "--verbose", if fresh { "--session-id" } else { "--resume" }, id]);
            c
        }
        "codex" => {
            // installed as a script on Windows, so it is started through the command interpreter
            let mut c = if cfg!(windows) {
                let mut c = Command::new("cmd");
                c.args(["/c", "codex"]);
                c
            } else {
                Command::new(find("codex"))
            };
            if fresh {
                c.args(["exec", "--json", "--skip-git-repo-check", "-"]); // Codex names the new conversation itself, in its first line
            } else {
                c.args(["exec", "--json", "resume", id, "-"]);
            }
            c
        }
        "agy" => {
            let mut c = Command::new(find("agy"));
            c.args(["--output-format", "stream-json"]);
            if !fresh {
                c.args(["--conversation", id]);
            }
            c.arg(format!("-p={text}")); // this tool takes the words attached to the flag, not on its input
            c
        }
        _ => return Err("這種對話還不能從工作台開始".into()),
    };
    if let Some(d) = dir {
        c.env(if tool == "codex" { "CODEX_HOME" } else { "CLAUDE_CONFIG_DIR" }, d);
    }
    no_window(&mut c);
    Ok(c)
}

/// Continues a copy of a Claude conversation under a new name. The copy holds everything said so far; the original, which
/// may be open in a window of its own, is not written to. This is the way the tool itself offers for two places at once.
pub fn fork(from: &str, id: &str, account: &str) -> Result<Command, String> {
    if !plain_id(from) || !plain_id(id) {
        return Err("這個對話的編號不對".into());
    }
    let dir = if account.is_empty() { None } else { Some(crate::account_dir("claude", account).ok_or("找不到這個帳號")?) };
    let mut c = Command::new(find("claude"));
    c.args(["-p", "--output-format", "stream-json", "--verbose", "--resume", from, "--fork-session", "--session-id", id]);
    if let Some(d) = dir {
        c.env("CLAUDE_CONFIG_DIR", d);
    }
    no_window(&mut c);
    Ok(c)
}

/// True when the words go in on standard input.
pub fn takes_input(tool: &str) -> bool {
    tool != "agy"
}

/// A new conversation of Codex or Gemini is named by the tool: one of the first lines it prints carries the name.
pub fn first_id(out: &mut impl BufRead) -> Option<String> {
    for _ in 0..40 {
        let mut line = String::new();
        if out.read_line(&mut line).unwrap_or(0) == 0 {
            return None;
        }
        if let Some(t) = serde_json::from_str::<Value>(&line).ok().and_then(|v| v["thread_id"].as_str().or(v["conversation_id"].as_str()).map(str::to_string)) {
            return Some(t).filter(|t| plain_id(t));
        }
    }
    None
}

/// The reason a turn failed, when this line of the program's output says so. Each tool says it in its own shape.
pub fn problem(line: &str) -> Option<String> {
    let v = serde_json::from_str::<Value>(line).ok()?;
    let short = |s: &str| {
        // some tools wrap the reason in one more layer of JSON
        let inner = serde_json::from_str::<Value>(s).ok().and_then(|j| j["detail"].as_str().or(j["error"]["message"].as_str()).map(str::to_string));
        inner.unwrap_or_else(|| s.to_string()).chars().take(300).collect::<String>()
    };
    if v["type"] == "result" && v["is_error"] == true {
        return Some(short(v["result"].as_str().unwrap_or("沒有完成")));
    }
    if v["event"] == "result" && v["result"]["status"] != "SUCCESS" {
        return Some(short(v["result"]["status"].as_str().unwrap_or("沒有完成")));
    }
    if v["type"] == "turn.failed" {
        return Some(short(v["error"]["message"].as_str().unwrap_or("沒有完成")));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_tool_says_failure_in_its_own_way() {
        assert_eq!(problem(r#"{"type":"result","is_error":true,"result":"Not logged in"}"#).unwrap(), "Not logged in");
        assert_eq!(problem(r#"{"type":"result","is_error":false,"result":"ok"}"#), None);
        assert_eq!(problem(r#"{"event":"result","result":{"status":"ERROR"}}"#).unwrap(), "ERROR");
        assert_eq!(problem(r#"{"event":"result","result":{"status":"SUCCESS"}}"#), None);
        assert_eq!(problem(r#"{"type":"turn.failed","error":{"message":"{\"detail\":\"model not supported\"}"}}"#).unwrap(), "model not supported");
        assert_eq!(problem(r#"{"type":"item.completed","item":{"type":"error","message":"a warning"}}"#), None, "a warning is not a failure");
        assert_eq!(problem("not json"), None);
    }

    #[test]
    fn a_new_conversation_is_named_in_the_first_lines() {
        let mut codex = std::io::Cursor::new("{\"type\":\"thread.started\",\"thread_id\":\"01a2-ab\"}\n{}\n");
        assert_eq!(first_id(&mut codex).unwrap(), "01a2-ab");
        let mut agy = std::io::Cursor::new("noise\n{\"event\":\"init\",\"conversation_id\":\"3c59\"}\n");
        assert_eq!(first_id(&mut agy).unwrap(), "3c59");
        let mut bad = std::io::Cursor::new("{\"thread_id\":\"a; rm -rf\"}\n");
        assert_eq!(first_id(&mut bad), None);
        assert!(program("claude", "a;b", false, "x", "").is_err());
        assert!(program("nope", "abc", false, "x", "").is_err());
        assert!(program("claude", "abc", false, "x", "no-such-account").is_err());
    }
}
