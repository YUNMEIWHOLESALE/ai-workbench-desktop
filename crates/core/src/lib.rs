//! What the workbench knows about conversations: where they are, what state they are in, what was said.
//! Everything here only reads. Each AI tool has its own module that turns its files into the same two shapes.
pub mod agy;
pub mod claude;
pub mod codex;
pub mod docs;
pub mod guard;
pub mod run;
mod text;

use serde::Serialize;
use std::path::{Path, PathBuf};

/// One conversation in the left pane.
#[derive(Serialize, Clone, Debug)]
pub struct Conv {
    pub id: String,
    pub tool: &'static str, // claude, codex, agy
    pub title: String,
    pub project: String,
    pub cwd: String, // the folder the conversation works in; a reply is started there
    pub account: String, // "" = the sign-in this computer normally uses; else the name of an extra account
    pub machine: String,
    pub via: String,          // VS Code, 終端機, 桌面 App
    pub state: &'static str, // busy = working now, open = open and waiting, closed = not running
    pub updated_ms: i64,
    pub path: String,
}

/// One line in the middle pane.
#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Msg {
    pub role: &'static str, // user, assistant
    pub kind: &'static str, // text, tool, result
    pub text: String,
    pub tool: String, // name of the tool for kind = tool
    pub at: String,
}

/// A piece of a conversation, and where to go on reading from.
#[derive(Serialize, Debug)]
pub struct Chunk {
    pub msgs: Vec<Msg>,
    pub offset: u64,
    pub cut: bool, // true = the conversation has an older part that was not loaded
    pub reset: bool, // true = the file was written anew: what was shown before is replaced by this, not added to
}

pub fn home() -> PathBuf {
    std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")).map(PathBuf::from).unwrap_or_default()
}

/// The name other computers know this one by: the owner's choice (config.json), else the host name.
pub fn machine() -> String {
    if let Some(n) = guard::rules().name {
        return n;
    }
    let asked = || std::process::Command::new("hostname").output().ok().map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).unwrap_or_default();
    let host = std::env::var("COMPUTERNAME").or_else(|_| std::env::var("HOSTNAME")).unwrap_or_else(|_| asked()).to_lowercase();
    // "studio.local" is "studio"
    match host.split('.').next().unwrap_or_default() {
        "" => "local".into(),
        h => h.to_string(),
    }
}

/// The folder name is the project name. A worktree or a temporary copy still belongs to the project it was made from.
pub fn project(cwd: &str) -> String {
    let p = cwd.trim_start_matches(r"\\?\").replace('\\', "/");
    let low = p.to_lowercase();
    let h = home().to_string_lossy().replace('\\', "/").to_lowercase();
    if low.trim_end_matches('/') == h || p.is_empty() {
        return "沒有指定專案".into();
    }
    let parts: Vec<&str> = p.split('/').filter(|s| !s.is_empty()).collect();
    // .../<project>/.claude/worktrees/<name> and .../.codex/worktrees/<name>/<project>
    if let Some(i) = parts.iter().position(|s| *s == "worktrees") {
        if i >= 2 && parts[i - 1] == ".claude" {
            return parts[i - 2].to_string();
        }
        if let Some(last) = parts.get(i + 2) {
            return last.to_string();
        }
    }
    parts.last().map(|s| s.to_string()).unwrap_or_default()
}

/// All conversations of this computer that moved in the last `days` days, newest first.
pub fn list(days: u64) -> Vec<Conv> {
    let h = home();
    let m = machine();
    let mut all = claude::list(&h.join(".claude"), "", &m, days);
    all.extend(codex::list(&h.join(".codex"), "", &m, days));
    for a in accounts() {
        match a.tool.as_str() {
            "claude" => all.extend(claude::list(&a.dir, &a.name, &m, days)),
            "codex" => all.extend(codex::list(&a.dir, &a.name, &m, days)),
            _ => {}
        }
    }
    all.extend(agy::list(&h, &m, days));
    all.sort_by(|a, b| b.updated_ms.cmp(&a.updated_ms));
    all
}

/// Only files of the AI tools may be read, whatever the window asks for.
pub fn allowed(path: &Path) -> bool {
    let h = home();
    let p = path.to_string_lossy().trim_start_matches(r"\\?\").replace('\\', "/").to_lowercase();
    // the folder itself, not a neighbour whose name merely begins the same way (".claude/projects-old")
    let ok = |sub: &str| p.starts_with(&format!("{}/", h.join(sub).to_string_lossy().replace('\\', "/").to_lowercase()));
    // a link inside those folders must not lead out of them: the real place of the file is what counts
    let real = std::fs::canonicalize(path).map(|r| r.to_string_lossy().trim_start_matches(r"\\?\").replace('\\', "/").to_lowercase()).unwrap_or_else(|_| p.clone());
    let inside = |q: &str| [".claude/projects", ".ai-workbench/accounts", ".codex/sessions", ".gemini/antigravity/brain", ".gemini/antigravity-cli/brain"].iter().any(|sub| {
        let root = h.join(sub);
        let root = std::fs::canonicalize(&root).unwrap_or(root).to_string_lossy().trim_start_matches(r"\\?\").replace('\\', "/").to_lowercase();
        q.starts_with(&format!("{root}/"))
    });
    if !inside(&real) {
        return false;
    }
    !p.contains("/../") && !p.starts_with("//") && p.ends_with(".jsonl") && (ok(".claude/projects") || ok(".ai-workbench/accounts") || ok(".codex/sessions") || ok(".gemini/antigravity/brain") || ok(".gemini/antigravity-cli/brain"))
}

pub fn read(tool: &str, path: &Path, offset: Option<u64>) -> std::io::Result<Chunk> {
    if !allowed(path) {
        return Err(std::io::Error::new(std::io::ErrorKind::PermissionDenied, "not a conversation file"));
    }
    let parse: fn(&str) -> Vec<Msg> = match tool {
        "codex" => codex::line,
        "agy" => agy::line,
        _ => claude::line,
    };
    text::read(path, offset, parse)
}

/// An extra sign-in of a tool. Each one is a folder of its own that the tool uses instead of its usual one,
/// so its sign-in, its plan and its conversations stay apart: ~/.ai-workbench/accounts/<tool>-<name>.
#[derive(Serialize, Clone, Debug)]
pub struct Account {
    pub tool: String,
    pub name: String,
    #[serde(skip)]
    pub dir: PathBuf,
}

pub fn account_name_ok(name: &str) -> bool {
    !name.is_empty() && name.chars().count() <= 20 && name.chars().all(|c| c.is_alphanumeric() || c == '_')
}

pub fn accounts_dir() -> PathBuf {
    home().join(".ai-workbench").join("accounts")
}

pub fn accounts() -> Vec<Account> {
    let mut out: Vec<Account> = std::fs::read_dir(accounts_dir())
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().is_dir())
        .filter_map(|e| {
            let file = e.file_name().to_string_lossy().into_owned();
            let (tool, name) = file.split_once('-')?;
            (["claude", "codex"].contains(&tool) && account_name_ok(name)).then(|| Account { tool: tool.to_string(), name: name.to_string(), dir: e.path() })
        })
        .collect();
    out.sort_by(|a, b| (&a.tool, &a.name).cmp(&(&b.tool, &b.name)));
    out
}

/// The folder of an account; None for the usual sign-in or an account that does not exist.
pub fn account_dir(tool: &str, name: &str) -> Option<PathBuf> {
    accounts().into_iter().find(|a| a.tool == tool && a.name == name).map(|a| a.dir)
}

/// Is a program with this number still running? Used for replies that were started before the window was last closed.
pub fn alive(pid: u32) -> bool {
    started(pid).is_some()
}

/// When the program with this number was started (seconds), or None when there is none. A number can be given to another
/// program later, so "the same program" means the same number and the same start.
pub fn started(pid: u32) -> Option<u64> {
    use sysinfo::{Pid, ProcessesToUpdate, System};
    let mut sys = System::new();
    sys.refresh_processes(ProcessesToUpdate::Some(&[Pid::from_u32(pid)]), true);
    sys.process(Pid::from_u32(pid)).map(|p| p.start_time())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_copy_of_a_project_keeps_its_name() {
        assert_eq!(project(r"C:\work\Shop"), "Shop");
        assert_eq!(project(r"C:\work\sites\store\.claude\worktrees\brave-fox"), "store");
        assert_eq!(project(r"\\?\C:\Users\me\.codex\worktrees\import-fix\Shop"), "Shop");
        assert_eq!(project(""), "沒有指定專案");
    }

    #[test]
    fn only_conversation_files_may_be_read() {
        let h = home();
        assert!(allowed(&h.join(".claude/projects/x/a.jsonl")));
        assert!(allowed(&h.join(".codex/sessions/2026/12/31/r.jsonl")));
        assert!(!allowed(&h.join(".claude/projects/x/../../../.ssh/id.jsonl")));
        assert!(!allowed(&h.join(".ssh/id_ed25519")));
        assert!(!allowed(&h.join(".claude/.credentials.json")));
    }

    #[test]
    fn a_growing_file_is_read_in_whole_lines() {
        let dir = std::env::temp_dir().join(format!("wb-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("a.jsonl");
        let l = |s: &str| format!("{{\"type\":\"user\",\"message\":{{\"content\":\"{s}\"}}}}\n");
        std::fs::write(&f, format!("{}{}", l("一"), &l("二")[..20])).unwrap();
        let first = text::read(&f, None, claude::line).unwrap();
        assert_eq!(first.msgs.len(), 1, "the half-written line waits");
        std::fs::write(&f, format!("{}{}", l("一"), l("二"))).unwrap();
        let next = text::read(&f, Some(first.offset), claude::line).unwrap();
        assert_eq!(next.msgs[0].text, "二");
        assert!(text::read(&f, Some(next.offset), claude::line).unwrap().msgs.is_empty());
        std::fs::remove_file(&f).unwrap();
        std::fs::remove_dir(&dir).unwrap();
    }
}

/// Conversations this workbench started or continued. They are always listed, also when nothing in their file says a person typed.
pub fn owned() -> std::collections::HashSet<String> {
    std::fs::read_to_string(home().join(".ai-workbench").join("owned.txt")).map(|t| t.lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect()).unwrap_or_default()
}

pub fn own(id: &str) {
    if owned().contains(id) || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        return;
    }
    let dir = home().join(".ai-workbench");
    let _ = std::fs::create_dir_all(&dir);
    use std::io::Write;
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("owned.txt")) {
        let _ = writeln!(f, "{id}");
    }
}

/// True while Claude Code has this conversation open in a window of its own. Two programs must not write one conversation.
pub fn open_elsewhere(tool: &str, id: &str) -> bool {
    tool == "claude" && (claude::is_live(&home().join(".claude"), id) || accounts().iter().any(|a| a.tool == "claude" && claude::is_live(&a.dir, id)))
}
