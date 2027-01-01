// The window. It asks the core which conversations exist and what they say, and it can speak in one:
// a reply starts the tool's own command-line program in the conversation's folder, which writes into the same
// conversation file the middle pane follows. Nothing here edits a file of the AI tools itself.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use serde::Serialize;
use std::collections::{HashMap, VecDeque};
use std::io::{BufRead, BufReader, Write};
use std::sync::OnceLock;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::http::{Response, StatusCode};
use tauri::State;
use workbench_core::{docs, Chunk, Conv};

/// One reply that is being worked on. Its program writes what it prints into a file, not to this window, so it goes on
/// when the window is closed; the window that opens next finds it again by its number.
struct Run {
    pid: u32,
    born: Option<u64>, // when that program was started: a number alone can be handed to another program later
    child: Option<Child>, // None = started before this window was opened
    out: PathBuf,
    host: String, // the computer it runs on, "" = this one
}

/// What was typed while the conversation was still busy; sent when its turn comes.
#[derive(Clone)]
struct Job {
    host: String,
    tool: String,
    id: String,
    cwd: String,
    text: String,
    account: String,
    fork: String, // not empty = continue a copy of that conversation under the new name `id`
}

#[derive(Default)]
struct Runs {
    live: Mutex<HashMap<String, Run>>,
    starting: Mutex<std::collections::HashSet<String>>, // conversations whose program is being started right now
    failed: Mutex<HashMap<String, String>>,
    queue: Mutex<HashMap<String, VecDeque<Job>>>,
}

static RUNS: OnceLock<Runs> = OnceLock::new();
fn runs() -> &'static Runs {
    RUNS.get_or_init(Runs::default)
}

#[derive(Serialize)]
struct Status {
    running: bool,
    queued: usize,
    error: Option<String>,
}

// ---------------------------------------------------------------- other computers
// Each one runs `~/.ai-workbench/node` when asked over ssh (crates/node). It answers only for the owner's own projects.
// The list of every other computer is fetched in the background, so a computer that is off never makes the window wait.
#[derive(Clone)]
struct Remote {
    name: String,
    host: String,  // ssh name
    label: String, // what people see instead of the name; "" = the name
}

#[derive(Default, Clone)]
struct Seen {
    convs: Vec<serde_json::Value>,
    hidden: u64,
    helper: bool, // the program that does replies is running there
    at: Option<Instant>,
    error: Option<String>,
}

struct Remotes {
    list: Mutex<Vec<Remote>>,
    seen: Arc<Mutex<HashMap<String, Seen>>>,
}

/// ~/.ai-workbench/machines.json: [{"name":"studio","host":"studio","label":"Mac mini"}]. Without the file: only this computer.
fn remotes() -> Vec<Remote> {
    let file = workbench_core::home().join(".ai-workbench").join("machines.json");
    let ok = |s: &str| !s.is_empty() && !s.starts_with('-') && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '@'));
    if let Some(v) = std::fs::read_to_string(file).ok().and_then(|t| serde_json::from_str::<Vec<serde_json::Value>>(&t).ok()) {
        return v.iter().filter_map(|m| Some(Remote { name: m["name"].as_str()?.to_string(), host: m["host"].as_str().filter(|h| ok(h))?.to_string(), label: m["label"].as_str().unwrap_or_default().to_string() })).collect();
    }
    Vec::new()
}

/// Runs the node program on another computer and gives back what it printed. Nothing is typed by a person here: no password prompt.
fn ask(host: &str, args: &str) -> Result<String, String> {
    let mut c = Command::new("ssh");
    c.args(["-o", "BatchMode=yes", "-o", "ConnectTimeout=6", "-o", "ServerAliveInterval=5", "-o", "ServerAliveCountMax=2", "--", host, &format!(".ai-workbench/node {args}")]);
    no_window(&mut c);
    let out = c.stdin(Stdio::null()).output().map_err(|e| e.to_string())?;
    if out.status.success() {
        return Ok(String::from_utf8_lossy(&out.stdout).into_owned());
    }
    Err(match out.status.code() {
        Some(255) => "連不到".into(),
        Some(127) => "那台還沒裝工作台的小程式".into(),
        _ => String::from_utf8_lossy(&out.stderr).lines().last().unwrap_or("出錯").to_string(),
    })
}

/// One thread per computer keeps its list fresh. It ends when the computer is taken off the list.
fn watch(list: Vec<Remote>, seen: Arc<Mutex<HashMap<String, Seen>>>) {
    for r in list {
        let seen = seen.clone();
        seen.lock().unwrap().entry(r.host.clone()).or_default();
        std::thread::spawn(move || loop {
            if !seen.lock().unwrap().contains_key(&r.host) {
                return;
            }
            let got = ask(&r.host, "list 3").and_then(|t| serde_json::from_str::<serde_json::Value>(&t).map_err(|_| "回報看不懂".to_string()));
            {
                let mut all = seen.lock().unwrap();
                let Some(s) = all.get_mut(&r.host) else { return };
                match got {
                    Ok(v) => {
                        s.convs = v["conversations"].as_array().cloned().unwrap_or_default();
                        for c in s.convs.iter_mut() {
                            c["host"] = r.host.clone().into();
                            c["machine"] = r.name.clone().into(); // the name the owner uses, not the one the computer gives itself
                        }
                        s.hidden = v["hidden"].as_u64().unwrap_or(0);
                        s.helper = v["helper"] == true;
                        s.at = Some(Instant::now());
                        s.error = None;
                    }
                    // the last list stays, with the reason nothing newer came
                    Err(e) => s.error = Some(e),
                }
            }
            std::thread::sleep(Duration::from_secs(20));
        });
    }
}

#[derive(Serialize)]
struct Machine {
    name: String,
    label: String,
    here: bool,
    ok: bool,
    age_secs: Option<u64>,
    hidden: u64,
    helper: bool,
    host: String,
    error: Option<String>,
}

#[tauri::command(async)]
fn machines(remote: State<Remotes>) -> Vec<Machine> {
    let seen = remote.seen.lock().unwrap();
    let mut out = vec![Machine { name: workbench_core::machine(), label: workbench_core::guard::rules().label.unwrap_or_default(), here: true, ok: true, age_secs: Some(0), hidden: 0, helper: true, host: String::new(), error: None }];
    for r in remote.list.lock().unwrap().iter() {
        let s = seen.get(&r.host).cloned().unwrap_or_default();
        out.push(Machine { name: r.name.clone(), label: r.label.clone(), here: false, ok: s.error.is_none() && s.at.is_some(), age_secs: s.at.map(|t| t.elapsed().as_secs()), hidden: s.hidden, helper: s.helper, host: r.host.clone(), error: s.error });
    }
    out
}

#[tauri::command(async)]
fn conversations(days: Option<u64>, remote: State<Remotes>) -> Vec<serde_json::Value> {
    let list = workbench_core::list(days.unwrap_or(3).clamp(1, 30));
    let mut out: Vec<serde_json::Value> = list.iter().map(|c: &Conv| { let mut v = serde_json::to_value(c).unwrap_or_default(); v["host"] = "".into(); v }).collect();
    for s in remote.seen.lock().unwrap().values() {
        out.extend(s.convs.iter().cloned());
    }
    // a reply this window is waiting for makes its conversation busy, on whichever computer it is
    let live = runs().live.lock().unwrap();
    for c in out.iter_mut().filter(|c| c["id"].as_str().map(|i| live.contains_key(i)).unwrap_or(false)) {
        c["state"] = "busy".into();
        c["via"] = "工作台".into();
    }
    out.sort_by_key(|c| std::cmp::Reverse(c["updated_ms"].as_i64().unwrap_or(0)));
    out
}

#[tauri::command(async)]
fn conversation(tool: String, path: String, offset: Option<u64>, host: Option<String>, remote: State<Remotes>) -> Result<serde_json::Value, String> {
    let host = host.unwrap_or_default();
    if host.is_empty() {
        let chunk: Chunk = workbench_core::read(&tool, &PathBuf::from(path), offset).map_err(|e| e.to_string())?;
        return serde_json::to_value(chunk).map_err(|e| e.to_string());
    }
    if !remote.list.lock().unwrap().iter().any(|r| r.host == host) {
        return Err("不認得這台電腦".into());
    }
    // the path goes through a shell on the other side: only a plain path is passed on
    let plain = !path.is_empty() && path.chars().all(|c| c.is_alphanumeric() || matches!(c, '/' | '.' | '-' | '_' | ' ' | ':'));
    if !plain || !["claude", "codex", "agy"].contains(&tool.as_str()) {
        return Err("這個對話的位置不對".into());
    }
    let from = offset.map(|n| n.to_string()).unwrap_or_else(|| "-".into());
    let text = ask(&host, &format!("read {tool} {from} '{path}'"))?;
    serde_json::from_str(&text).map_err(|_| "回報看不懂".to_string())
}

#[tauri::command]
fn machine() -> String {
    workbench_core::machine()
}

use workbench_core::run::{first_id, no_window, plain_id, problem, program, takes_input};

fn runs_dir() -> PathBuf {
    let d = workbench_core::home().join(".ai-workbench").join("runs");
    let _ = std::fs::create_dir_all(&d);
    d
}

/// Ends a program and what it started. On Windows a tool can be a script that starts the real program.
fn kill_tree(pid: u32) {
    let mut c = if cfg!(windows) {
        let mut c = Command::new("taskkill");
        c.args(["/PID", &pid.to_string(), "/T", "/F"]);
        c
    } else {
        let mut c = Command::new("kill");
        c.arg(pid.to_string());
        c
    };
    no_window(&mut c);
    let _ = c.stdout(Stdio::null()).stderr(Stdio::null()).status();
}

/// Starts the program that continues (or starts) a conversation. `host` = "" for this computer; otherwise the helper on
/// that computer is asked over ssh, and its running helper (in the owner's own session there) starts the program.
fn start(job: &Job, fresh: bool) -> Result<String, String> {
    let Job { host, tool, id, cwd, text, account, fork } = job;
    let text = text.trim();
    if text.is_empty() {
        return Err("沒有內容".into());
    }
    let far = !host.is_empty();
    let mut cmd = if far {
        let mut c = Command::new("ssh");
        c.args(["-o", "BatchMode=yes", "-o", "ConnectTimeout=6", "-o", "ServerAliveInterval=15", "--", host, ".ai-workbench/node say"]);
        no_window(&mut c);
        c
    } else {
        if !Path::new(cwd).is_dir() {
            return Err("這個對話的資料夾已經不在了".into());
        }
        if fork.is_empty() && !fresh && workbench_core::open_elsewhere(tool, id) {
            return Err("這個對話正開在別的視窗；用「在這裡接手」會另開一份接續的對話".into());
        }
        let mut c = if fork.is_empty() { program(tool, id, fresh, text, account)? } else { workbench_core::run::fork(fork, id, account)? };
        c.current_dir(cwd);
        c
    };
    let out_path = runs_dir().join(format!("{}.out", uuid::Uuid::new_v4()));
    let out = std::fs::File::create(&out_path).map_err(|e| e.to_string())?;
    let mut child = cmd.stdin(Stdio::piped()).stdout(out).stderr(Stdio::null()).spawn().map_err(|e| format!("啟動不了：{e}"))?;
    if let Some(mut input) = child.stdin.take() {
        let sent = if far { serde_json::json!({ "tool": tool, "id": id, "cwd": cwd, "fresh": fresh, "text": text, "account": account, "fork": fork }).to_string() } else if takes_input(tool) { text.to_string() } else { String::new() };
        input.write_all(sent.as_bytes()).map_err(|e| format!("送不進去：{e}"))?;
    } // dropped here: the program sees the end of the message
    // A new conversation of Codex or Gemini, or one on another computer, is named by whoever starts it: in its first lines.
    let mut id = id.clone();
    if fresh && (far || tool != "claude") {
        let since = Instant::now();
        let named = loop {
            let got = std::fs::File::open(&out_path).ok().and_then(|f| first_id(&mut BufReader::new(f)));
            let ended = child.try_wait().ok().flatten().is_some();
            if got.is_some() || ended || since.elapsed() > Duration::from_secs(40) {
                break got.or_else(|| std::fs::File::open(&out_path).ok().and_then(|f| first_id(&mut BufReader::new(f))));
            }
            std::thread::sleep(Duration::from_millis(250));
        };
        match named {
            Some(t) => id = t,
            None => {
                let why = last_problem(&out_path);
                let _ = child.kill();
                let _ = std::fs::remove_file(&out_path);
                return Err(why.unwrap_or_else(|| if far { "那台沒有開出新對話：不在可以從外面開對話的名單裡，或那台的工具沒有登入".into() } else { "沒有開出新對話".into() }));
            }
        }
    }
    workbench_core::own(&id);
    let pid = child.id();
    let born = workbench_core::started(pid);
    let _ = std::fs::write(runs_dir().join(format!("{id}.json")), serde_json::json!({ "pid": pid, "born": born, "host": host, "out": out_path }).to_string());
    runs().failed.lock().unwrap().remove(&id);
    runs().live.lock().unwrap().insert(id.clone(), Run { pid, born, child: Some(child), out: out_path, host: host.clone() });
    Ok(id)
}

/// Is the program that was started for a reply still the one behind this number?
fn same_program(pid: u32, born: Option<u64>) -> bool {
    match (workbench_core::started(pid), born) {
        (Some(now), Some(then)) => now.abs_diff(then) <= 2,
        (Some(_), None) => true,
        (None, _) => false,
    }
}

/// The reason the program gave for failing, from what it printed.
fn last_problem(out: &Path) -> Option<String> {
    let f = std::fs::File::open(out).ok()?;
    BufReader::new(f).lines().map_while(Result::ok).filter_map(|l| problem(&l)).last()
}

/// Finished programs are taken off the list, with the reason when one failed; then the next thing waiting in line is sent.
fn reap() {
    let r = runs();
    let mut next = Vec::new();
    {
        let mut live = r.live.lock().unwrap();
        let done: Vec<(String, Option<bool>)> = live
            .iter_mut()
            .filter_map(|(id, run)| match run.child.as_mut() {
                Some(c) => c.try_wait().ok().flatten().map(|s| (id.clone(), Some(s.success()))),
                None => (!same_program(run.pid, run.born)).then(|| (id.clone(), None)),
            })
            .collect();
        for (id, ok) in done {
            let Some(run) = live.remove(&id) else { continue };
            let why = last_problem(&run.out).or_else(|| (ok == Some(false)).then(|| "沒有做完就結束了".to_string()));
            let _ = std::fs::remove_file(&run.out);
            let _ = std::fs::remove_file(runs_dir().join(format!("{id}.json")));
            let mut failed = r.failed.lock().unwrap();
            let stopped = failed.contains_key(&id);
            if let Some(w) = why.filter(|_| !stopped) {
                failed.insert(id.clone(), w);
            }
            // after a failure or a stop the line is dropped: what was typed assumed the turn before it had worked
            let mut queue = r.queue.lock().unwrap();
            if failed.contains_key(&id) {
                queue.remove(&id);
            } else if let Some(job) = queue.get_mut(&id).and_then(|q| q.pop_front()) {
                next.push(job);
            }
        }
    }
    for job in next {
        if !r.starting.lock().unwrap().insert(job.id.clone()) {
            r.queue.lock().unwrap().entry(job.id.clone()).or_default().push_front(job); // someone is starting it this moment: next round
            continue;
        }
        let started = start(&job, false);
        r.starting.lock().unwrap().remove(&job.id);
        if let Err(e) = started {
            r.failed.lock().unwrap().insert(job.id.clone(), e);
            r.queue.lock().unwrap().remove(&job.id);
        }
    }
}

/// Replies that were still running when the window was last closed are found again.
fn adopt() {
    for e in std::fs::read_dir(runs_dir()).into_iter().flatten().flatten() {
        let p = e.path();
        if p.extension().and_then(|x| x.to_str()) != Some("json") {
            continue;
        }
        let Some(id) = p.file_stem().and_then(|s| s.to_str()).filter(|i| plain_id(i)).map(str::to_string) else { continue };
        let v: serde_json::Value = std::fs::read_to_string(&p).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        let (Some(pid), Some(out)) = (v["pid"].as_u64(), v["out"].as_str()) else { continue };
        runs().live.lock().unwrap().insert(id, Run { pid: pid as u32, born: v["born"].as_u64(), child: None, out: PathBuf::from(out), host: v["host"].as_str().unwrap_or("").to_string() });
    }
}

/// Only a computer from the list may be named.
fn known(remote: &Remotes, host: Option<String>) -> Result<String, String> {
    let host = host.unwrap_or_default();
    if host.is_empty() || remote.list.lock().unwrap().iter().any(|r| r.host == host) {
        Ok(host)
    } else {
        Err("不認得這台電腦".into())
    }
}

/// "sent", or "queued" when the conversation is still busy: then it goes out as soon as the turn before it has ended.
#[tauri::command(async)]
fn say(tool: String, id: String, cwd: String, text: String, host: Option<String>, account: Option<String>, remote: State<Remotes>) -> Result<&'static str, String> {
    reap();
    let job = Job { host: known(&remote, host)?, tool, id: id.clone(), cwd, text, account: account.unwrap_or_default(), fork: String::new() };
    if !plain_id(&id) || job.text.trim().is_empty() {
        return Err("沒有內容，或對話的編號不對".into());
    }
    // Whoever starts a program for a conversation first writes its name down; a second request in the same moment waits in line.
    let busy = { let live = runs().live.lock().unwrap(); let mut starting = runs().starting.lock().unwrap(); live.contains_key(&id) || !starting.insert(id.clone()) };
    if busy {
        let mut q = runs().queue.lock().unwrap();
        let line = q.entry(id).or_default();
        if line.len() >= 10 {
            return Err("已經排了 10 句，等它消化一些再排".into());
        }
        line.push_back(job);
        return Ok("queued");
    }
    let r = start(&job, false).map(|_| "sent");
    runs().starting.lock().unwrap().remove(&id);
    r
}

#[tauri::command(async)]
fn begin(tool: String, cwd: String, text: String, host: Option<String>, account: Option<String>, remote: State<Remotes>) -> Result<String, String> {
    let job = Job { host: known(&remote, host)?, tool, id: uuid::Uuid::new_v4().to_string(), cwd, text, account: account.unwrap_or_default(), fork: String::new() };
    start(&job, true)
}

/// Replies to a Claude conversation that is open in another window (VS Code, a terminal) without touching it:
/// a copy with everything said so far is continued here, under a new name that is returned.
#[tauri::command(async)]
fn take_over(id: String, cwd: String, text: String, account: Option<String>, host: Option<String>, remote: State<Remotes>) -> Result<String, String> {
    let job = Job { host: known(&remote, host)?, tool: "claude".into(), id: uuid::Uuid::new_v4().to_string(), cwd, text, account: account.unwrap_or_default(), fork: id };
    start(&job, false)
}

#[tauri::command(async)]
fn stop(id: String) -> Result<bool, String> {
    let r = runs();
    r.queue.lock().unwrap().remove(&id);
    let found = r.live.lock().unwrap().get(&id).map(|run| (run.pid, run.born, run.host.clone()));
    let Some((pid, born, host)) = found else { return Ok(false) };
    // on another computer the program itself has to be stopped there; ending the ssh line does not do it
    if !host.is_empty() && plain_id(&id) {
        // without the other computer's answer the program there may still be working: say so instead of pretending
        if let Err(e) = ask(&host, &format!("stop {id}")) {
            return Err(format!("中斷沒有送到那台電腦（{e}），它可能還在做。請再按一次。"));
        }
    }
    r.failed.lock().unwrap().insert(id.clone(), "你按了中斷".into());
    if same_program(pid, born) {
        kill_tree(pid);
    }
    for _ in 0..20 {
        reap();
        if !r.live.lock().unwrap().contains_key(&id) {
            break;
        }
        std::thread::sleep(Duration::from_millis(150));
    }
    Ok(true)
}

#[tauri::command(async)]
fn status(id: String) -> Status {
    reap();
    let r = runs();
    Status { running: r.live.lock().unwrap().contains_key(&id), queued: r.queue.lock().unwrap().get(&id).map(|q| q.len()).unwrap_or(0), error: r.failed.lock().unwrap().get(&id).cloned() }
}

// ---------------------------------------------------------------- accounts
#[tauri::command(async)]
fn accounts() -> Vec<workbench_core::Account> {
    workbench_core::accounts()
}

/// Makes the folder of a new account and opens a terminal in which the tool, pointed at that folder, asks the person to sign in.
/// The sign-in itself is done by the person; nothing here sees it.
#[tauri::command(async)]
fn add_account(tool: String, name: String) -> Result<(), String> {
    if !["claude", "codex"].contains(&tool.as_str()) {
        return Err("這一家還不能加帳號".into());
    }
    if !workbench_core::account_name_ok(&name) {
        return Err("名稱只能用文字、數字和底線，最多 20 個字".into());
    }
    let dir = workbench_core::accounts_dir().join(format!("{tool}-{name}"));
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let d = dir.to_string_lossy().into_owned();
    let (var, run) = if tool == "codex" { ("CODEX_HOME", "codex login") } else { ("CLAUDE_CONFIG_DIR", "claude /login") };
    let mut c = if cfg!(windows) {
        let mut c = Command::new("cmd");
        c.args(["/c", "start", "AI 工作台：登入新帳號", "cmd", "/k", &format!("set {var}={d}&& {run}")]);
        c
    } else if cfg!(target_os = "macos") {
        let mut c = Command::new("osascript");
        c.args(["-e", &format!("tell application \"Terminal\" to do script \"{var}='{d}' {run}\"")]);
        c
    } else {
        return Err("這台電腦要自己開終端機登入".into());
    };
    c.spawn().map(|_| ()).map_err(|e| e.to_string())
}

// ---------------------------------------------------------------- adding a computer
fn save_machines(list: &[Remote]) -> Result<(), String> {
    let dir = workbench_core::home().join(".ai-workbench");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let v: Vec<_> = list.iter().map(|r| serde_json::json!({ "name": r.name, "host": r.host, "label": r.label })).collect();
    std::fs::write(dir.join("machines.json"), serde_json::to_string_pretty(&v).unwrap_or_default()).map_err(|e| e.to_string())
}

fn ssh(host: &str, command: &str) -> Result<String, String> {
    let mut c = Command::new("ssh");
    c.args(["-o", "BatchMode=yes", "-o", "ConnectTimeout=8", "--", host, command]);
    no_window(&mut c);
    let out = c.stdin(Stdio::null()).output().map_err(|e| e.to_string())?;
    if out.status.success() { Ok(String::from_utf8_lossy(&out.stdout).trim().to_string()) } else { Err(String::from_utf8_lossy(&out.stderr).lines().last().unwrap_or("連不到").to_string()) }
}

/// Puts the helper on another computer and adds it to the list. The computer must already accept this one's ssh key.
#[tauri::command(async)]
fn add_machine(name: String, host: String, remote: State<Remotes>) -> Result<String, String> {
    let name = name.trim().to_string();
    let plain = |s: &str| !s.is_empty() && s.len() <= 60 && !s.starts_with('-') && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '@'));
    if name.is_empty() || name.chars().count() > 20 || !plain(&host) {
        return Err("名稱最多 20 個字；連線名稱只能是 ssh 用的名字，例如 studio 或 me@192.168.1.20".into());
    }
    if remote.list.lock().unwrap().iter().any(|r| r.host == host || r.name == name) {
        return Err("這台已經在清單裡".into());
    }
    let kind = ssh(&host, "uname -sm").map_err(|e| format!("用 ssh 連不到「{host}」：{e}。要先讓那台接受這台電腦的金鑰。"))?;
    let build = match kind.as_str() {
        "Darwin arm64" => "node-darwin-arm64",
        other => return Err(format!("那台是 {other}，目前只有 Apple 晶片 Mac 用的小程式；其他種類要先編一份放到 ~/.ai-workbench/dist")),
    };
    let dist = workbench_core::home().join(".ai-workbench").join("dist");
    let (bin, plist) = (dist.join(build), dist.join("net.urhand.aiworkbench.plist"));
    if !bin.is_file() || !plist.is_file() {
        return Err("這台電腦的 ~/.ai-workbench/dist 裡沒有要放過去的小程式".into());
    }
    ssh(&host, "mkdir -p ~/.ai-workbench ~/Library/LaunchAgents")?;
    for (from, to) in [(&bin, ".ai-workbench/node.new"), (&plist, "Library/LaunchAgents/net.urhand.aiworkbench.plist")] {
        let mut c = Command::new("scp");
        c.args(["-q", "-o", "BatchMode=yes", "--"]).arg(from).arg(format!("{host}:{to}"));
        no_window(&mut c);
        if !c.status().map(|s| s.success()).unwrap_or(false) {
            return Err("檔案傳不過去".into());
        }
    }
    ssh(&host, "U=$(id -u); launchctl bootout gui/$U/net.urhand.aiworkbench 2>/dev/null; mv ~/.ai-workbench/node.new ~/.ai-workbench/node && chmod 755 ~/.ai-workbench/node && launchctl bootstrap gui/$U ~/Library/LaunchAgents/net.urhand.aiworkbench.plist; ~/.ai-workbench/node list 1 >/dev/null")
        .map_err(|e| format!("小程式放過去了，但啟動不了：{e}"))?;
    let r = Remote { name, host, label: String::new() };
    let mut list = remote.list.lock().unwrap();
    list.push(r.clone());
    save_machines(&list)?;
    watch(vec![r], remote.seen.clone());
    Ok("已加入。那台的對話幾秒後會出現在左邊。".into())
}

/// Takes a computer off the list. The helper stays on it; how to remove that is written in the file that was installed there.
#[tauri::command(async)]
fn remove_machine(host: String, remote: State<Remotes>) -> Result<(), String> {
    let mut list = remote.list.lock().unwrap();
    list.retain(|r| r.host != host);
    remote.seen.lock().unwrap().remove(&host); // its thread sees this and ends
    save_machines(&list)
}

#[derive(Serialize)]
struct Doc {
    kind: &'static str, // page, image, text
    text: Option<String>,
    size: u64,
}

/// What the right pane needs to show a file: its kind, and for a document its text.
#[tauri::command(async)]
fn doc(path: String) -> Result<Doc, String> {
    let p = PathBuf::from(&path);
    if !docs::allowed_real(&p) {
        return Err("這種檔案不在工作台裡顯示".into());
    }
    let size = std::fs::metadata(&p).map_err(|_| "檔案不在了".to_string())?.len();
    let kind = docs::kind(&p).map(|k| k.0).unwrap_or("text");
    let text = if kind == "text" {
        if size > 2 << 20 {
            return Err("檔案超過 2 MB，請用外面的程式開".into());
        }
        Some(String::from_utf8_lossy(&std::fs::read(&p).map_err(|e| e.to_string())?).into_owned())
    } else {
        None
    };
    Ok(Doc { kind, text, size })
}

/// Brings one file a conversation made on another computer to this one, so the right pane can show it.
/// The other computer decides whether the file may leave; the copy lands in the temporary folder.
#[tauri::command(async)]
fn far_doc(host: String, path: String, remote: State<Remotes>) -> Result<String, String> {
    let host = known(&remote, Some(host))?;
    if host.is_empty() || path.is_empty() || !path.chars().all(|c| c.is_alphanumeric() || matches!(c, '/' | '.' | '-' | '_' | ' ' | ':')) {
        return Err("這個路徑不能拿".into());
    }
    let bytes = docs::unpack(&ask(&host, &format!("doc '{path}'"))?).ok_or("那台回的內容看不懂")?;
    let name = Path::new(&path.replace('\\', "/")).file_name().map(|n| n.to_string_lossy().into_owned()).ok_or("沒有檔名")?;
    let mut tag = 0u64;
    for b in format!("{host}:{path}").bytes() {
        tag = tag.wrapping_mul(1099511628211).wrapping_add(b as u64);
    }
    let dir = std::env::temp_dir().join("ai-workbench-far").join(format!("{tag:016x}"));
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let to = dir.join(name);
    std::fs::write(&to, bytes).map_err(|e| e.to_string())?;
    Ok(to.to_string_lossy().into_owned())
}

/// Opens a file or a web address with the program the computer uses for it (the default browser for a page).
#[tauri::command(async)]
fn open_outside(target: String) -> Result<(), String> {
    let web = (target.starts_with("https://") || target.starts_with("http://")) && !target.chars().any(|c| c.is_whitespace() || c == '"' || c == '\'');
    if !web && !(docs::opens(Path::new(&target)) && Path::new(&target).is_file()) {
        return Err("這個不能從工作台開".into());
    }
    let mut c = if cfg!(windows) { let mut c = Command::new("explorer.exe"); c.arg(&target); c } else if cfg!(target_os = "macos") { let mut c = Command::new("open"); c.arg(&target); c } else { let mut c = Command::new("xdg-open"); c.arg(&target); c };
    c.spawn().map(|_| ()).map_err(|e| e.to_string())
}

/// A conversation that is open in a VS Code panel belongs to that panel: no program can type into it.
/// VS Code does accept a link that opens the conversation with words already in its box; the person presses Enter there.
#[tauri::command(async)]
fn hand_to_vscode(id: String, text: String) -> Result<(), String> {
    if id.is_empty() || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        return Err("這個對話的編號不對".into());
    }
    let enc = |s: &str| percent_encoding::utf8_percent_encode(s, percent_encoding::NON_ALPHANUMERIC).to_string();
    let link = format!("vscode://anthropic.claude-code/open?session={}&prompt={}", enc(&id), enc(text.trim()));
    if link.len() > 6000 {
        return Err("這段話太長，連結帶不過去；請直接在 VS Code 貼上".into());
    }
    let mut c = if cfg!(windows) { let mut c = Command::new("rundll32.exe"); c.args(["url.dll,FileProtocolHandler", &link]); c } else if cfg!(target_os = "macos") { let mut c = Command::new("open"); c.arg(&link); c } else { let mut c = Command::new("xdg-open"); c.arg(&link); c };
    no_window(&mut c);
    c.spawn().map(|_| ()).map_err(|e| e.to_string())
}

/// preview://<absolute path>: a page from disk with the files next to it, shown in the right pane.
/// A previewed page may run its own scripts but cannot reach the network, the workbench, or any file that `docs::allowed` refuses.
fn preview(uri: &str) -> Response<Vec<u8>> {
    let refuse = |code: StatusCode| Response::builder().status(code).body(Vec::new()).unwrap();
    let raw = uri.split_once("://").map(|x| x.1).and_then(|r| r.split_once('/')).map(|x| x.1).unwrap_or("");
    let raw = raw.split(['?', '#']).next().unwrap_or("");
    let path = PathBuf::from(percent_encoding::percent_decode_str(raw).decode_utf8_lossy().into_owned());
    if !path.is_absolute() || !docs::allowed_real(&path) {
        return refuse(StatusCode::FORBIDDEN);
    }
    let Some((_, mime)) = docs::kind(&path) else { return refuse(StatusCode::FORBIDDEN) };
    match std::fs::read(&path) {
        Ok(body) => Response::builder()
            .header("content-type", mime)
            .header("cache-control", "no-store")
            .header("content-security-policy", "default-src 'self' 'unsafe-inline' data: blob:; connect-src 'none'; form-action 'none'")
            .body(body)
            .unwrap(),
        Err(_) => refuse(StatusCode::NOT_FOUND),
    }
}

fn main() {
    let others = remotes();
    let seen = Arc::new(Mutex::new(HashMap::new()));
    watch(others.clone(), seen.clone());
    adopt();
    // runs go on, end and hand over to the next in line whether or not a window is asking
    std::thread::spawn(|| loop {
        std::thread::sleep(Duration::from_secs(1));
        reap();
    });
    tauri::Builder::default()
        .manage(Remotes { list: Mutex::new(others), seen })
        .register_uri_scheme_protocol("preview", |_ctx, request| preview(&request.uri().to_string()))
        .invoke_handler(tauri::generate_handler![conversations, conversation, machine, machines, say, begin, stop, status, doc, open_outside, hand_to_vscode, take_over, accounts, add_account, add_machine, remove_machine, far_doc])
        .run(tauri::generate_context!())
        .expect("the window could not be opened");
}
