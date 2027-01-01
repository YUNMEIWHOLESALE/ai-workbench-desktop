// The part of the workbench that runs on another computer.
//   workbench-node list <days>                    conversations of this computer
//   workbench-node read <tool> <offset|-> <path>  a conversation, from its end ("-") or from a byte offset
//   workbench-node say                            one reply; the request is JSON on standard input
//   workbench-node stop <conversation>            stop the reply that is running in that conversation
//   workbench-node serve                          stays running in the owner's own session and does the replies
// `say` only leaves a note in ~/.ai-workbench/jobs; `serve` picks it up. A program started over ssh cannot use the
// sign-in that is kept in the Mac's keychain, a program of the owner's session can.
// Only what the owner shares is answered for (core::guard, ~/.ai-workbench/config.json): the rest never leaves this computer, it is only counted.
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};
use workbench_core::guard::visible;
use workbench_core::run;

fn fail(msg: &str) -> ! {
    eprintln!("workbench-node: {msg}");
    std::process::exit(2);
}

fn jobs() -> PathBuf {
    let d = workbench_core::home().join(".ai-workbench").join("jobs");
    let _ = std::fs::create_dir_all(&d);
    d
}

fn age(p: &Path) -> Option<Duration> {
    SystemTime::now().duration_since(std::fs::metadata(p).ok()?.modified().ok()?).ok()
}

/// What `say` prints when it ends; the window reads it like the last line of the tools themselves.
fn result(error: Option<&str>) -> String {
    json!({ "type": "result", "is_error": error.is_some(), "result": error.unwrap_or("") }).to_string()
}

fn say() -> ! {
    let mut text = String::new();
    let _ = std::io::stdin().read_to_string(&mut text);
    let Ok(req) = serde_json::from_str::<Value>(&text) else { fail("the request is not JSON") };
    let dir = jobs();
    if age(&dir.join("alive")).map(|a| a > Duration::from_secs(20)).unwrap_or(true) {
        println!("{}", result(Some("那台的常駐程式沒有在跑")));
        std::process::exit(1);
    }
    let name = format!("{}-{}", std::process::id(), SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0));
    let at = |ext: &str| dir.join(format!("{name}.{ext}"));
    if std::fs::write(at("tmp"), req.to_string()).and_then(|_| std::fs::rename(at("tmp"), at("job"))).is_err() {
        fail("the request could not be left for the helper");
    }
    let mut named = false;
    loop {
        std::thread::sleep(Duration::from_millis(300));
        if !named {
            if let Ok(id) = std::fs::read_to_string(at("id")) {
                println!("{}", json!({ "thread_id": id.trim() }));
                let _ = std::io::stdout().flush();
                named = true;
            }
        }
        // the helper went away while this was waiting: say so instead of waiting for ever
        if age(&dir.join("alive")).map(|a| a > Duration::from_secs(30)).unwrap_or(true) {
            println!("{}", result(Some("那台的常駐程式停了，這一句沒有結果")));
            std::process::exit(1);
        }
        if let Ok(done) = std::fs::read_to_string(at("done")) {
            let v: Value = serde_json::from_str(&done).unwrap_or_default();
            println!("{}", result(v["error"].as_str()));
            for ext in ["id", "done"] {
                let _ = std::fs::remove_file(at(ext));
            }
            std::process::exit(if v["error"].is_null() { 0 } else { 1 });
        }
    }
}

/// Conversations with a reply in progress, and the number of the program doing it.
type Running = Arc<Mutex<HashMap<String, u32>>>;

/// One request, from start to end. Returns the reason when it did not work.
fn work(req: &Value, id_file: &Path, running: &Running) -> Result<(), String> {
    let s = |k: &str| req[k].as_str().unwrap_or("").to_string();
    let (tool, mut id, text, account, fork, fresh) = (s("tool"), s("id"), s("text"), s("account"), s("fork"), req["fresh"] == true);
    // the real place of the folder: "project/../elsewhere" must be judged as "elsewhere"
    let Some(cwd) = std::fs::canonicalize(s("cwd")).ok().filter(|p| p.is_dir()).map(|p| p.to_string_lossy().into_owned()) else { return Err("那個資料夾不在了".into()) };
    if text.trim().is_empty() {
        return Err("沒有內容".into());
    }
    if !fresh && running.lock().unwrap().contains_key(&id) {
        return Err("這個對話的上一句還在處理".into());
    }
    if !fork.is_empty() {
        // a copy of a conversation that `list` shows is continued under the new name; the original is not written to
        let known = workbench_core::list(30).into_iter().find(|c| c.id == fork && c.tool == "claude");
        match known {
            Some(c) if tool == "claude" && visible(&c.cwd, &c.title) && std::fs::canonicalize(&c.cwd).map(|p| p.to_string_lossy() == cwd.as_str()).unwrap_or(false) => {}
            _ => return Err("那個對話不在可以從外面接手的名單裡".into()),
        }
    } else if fresh {
        if !visible(&cwd, "") {
            return Err("這個資料夾不在可以從外面開對話的名單裡".into());
        }
    } else {
        // only a conversation that `list` shows may be continued, and in its own folder
        let known = workbench_core::list(30).into_iter().find(|c| c.id == id && c.tool == tool);
        match known {
            Some(c) if visible(&c.cwd, &c.title) && std::fs::canonicalize(&c.cwd).map(|p| p.to_string_lossy() == cwd.as_str()).unwrap_or(false) => {}
            _ => return Err("那個對話不在可以從外面回話的名單裡".into()),
        }
        if workbench_core::open_elsewhere(&tool, &id) {
            return Err("這個對話正開在那台的視窗裡，要在那邊回".into());
        }
    }
    let mut cmd = if fork.is_empty() { run::program(&tool, &id, fresh, text.trim(), &account)? } else { run::fork(&fork, &id, &account)? };
    let mut child = cmd.current_dir(&cwd).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().map_err(|e| format!("啟動不了：{e}"))?;
    if let Some(mut input) = child.stdin.take() {
        if run::takes_input(&tool) {
            let _ = input.write_all(text.trim().as_bytes());
        }
    }
    let mut out = child.stdout.take().map(BufReader::new);
    if fresh && tool != "claude" {
        match out.as_mut().and_then(run::first_id) {
            Some(t) => id = t,
            None => {
                let _ = child.kill();
                return Err("沒有開出新對話".into());
            }
        }
    }
    workbench_core::own(&id);
    let _ = std::fs::write(id_file, &id);
    running.lock().unwrap().insert(id.clone(), child.id());
    use std::io::BufRead;
    let found = out.into_iter().flat_map(|o| o.lines().map_while(Result::ok)).filter_map(|l| run::problem(&l)).last();
    let status = child.wait();
    running.lock().unwrap().remove(&id);
    match (found, status) {
        (Some(p), _) => Err(p),
        (None, Ok(s)) if !s.success() => Err("沒有做完就結束了".into()),
        _ => Ok(()),
    }
}

fn serve() -> ! {
    let dir = jobs();
    let running: Running = Default::default();
    loop {
        let _ = std::fs::write(dir.join("alive"), "");
        for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let p = e.path();
            match p.extension().and_then(|x| x.to_str()) {
                Some("job") => {
                    let taken = p.with_extension("run");
                    if std::fs::rename(&p, &taken).is_err() {
                        continue;
                    }
                    let running = running.clone();
                    std::thread::spawn(move || {
                        let req = std::fs::read_to_string(&taken).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()).unwrap_or_default();
                        let _ = std::fs::remove_file(&taken); // the words are not kept on disk longer than needed
                        let r = work(&req, &taken.with_extension("id"), &running);
                        let _ = std::fs::write(taken.with_extension("done"), json!({ "error": r.err() }).to_string());
                    });
                }
                Some("stop") => {
                    // by its number: the thread that waits for the program holds the program itself
                    if let Some(pid) = p.file_stem().and_then(|s| s.to_str()).and_then(|id| running.lock().unwrap().get(id).copied()) {
                        let _ = std::process::Command::new("kill").arg(pid.to_string()).status();
                    }
                    let _ = std::fs::remove_file(&p);
                }
                // what a `say` that went away left behind
                Some("id") | Some("done") | Some("tmp") if age(&p).map(|a| a > Duration::from_secs(3600)).unwrap_or(false) => {
                    let _ = std::fs::remove_file(&p);
                }
                _ => {}
            }
        }
        std::thread::sleep(Duration::from_millis(400));
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("list") => {
            let days = args.get(1).and_then(|d| d.parse().ok()).unwrap_or(3u64).clamp(1, 30);
            let (shown, hidden): (Vec<_>, Vec<_>) = workbench_core::list(days).into_iter().partition(|c| visible(&c.cwd, &c.title));
            let helper = age(&jobs().join("alive")).map(|a| a < Duration::from_secs(20)).unwrap_or(false);
            println!("{}", json!({ "machine": workbench_core::machine(), "conversations": shown, "hidden": hidden.len(), "helper": helper }));
        }
        Some("read") => {
            let (Some(tool), Some(from), Some(path)) = (args.get(1), args.get(2), args.get(3)) else { fail("use: read <tool> <offset|-> <path>") };
            // the path must be one of the conversations `list` would name
            // the recent ones first: reading thirty days of conversations for every look at one of them was the slow part
            let named = |days| workbench_core::list(days).iter().any(|c| c.path == *path && c.tool == tool && visible(&c.cwd, &c.title));
            let ok = named(3) || named(30);
            if !ok {
                fail("that conversation is not shown outside this computer");
            }
            match workbench_core::read(tool, &PathBuf::from(path), from.parse().ok()) {
                Ok(chunk) => println!("{}", serde_json::to_string(&chunk).unwrap()),
                Err(e) => fail(&e.to_string()),
            }
        }
        Some("doc") => {
            // a file a conversation made, for the right pane of the window on the other computer:
            // only a kind that is shown, only inside a project that may be named, and not a large one
            let Some(path) = args.get(1) else { fail("use: doc <path>") };
            let p = PathBuf::from(path);
            if !workbench_core::docs::allowed_real(&p) || !visible(&p.parent().map(|d| d.to_string_lossy().into_owned()).unwrap_or_default(), "") {
                fail("這種檔案不離開這台電腦");
            }
            match std::fs::metadata(&p) {
                Ok(m) if m.is_file() && m.len() <= 12 << 20 => println!("{}", workbench_core::docs::pack(&std::fs::read(&p).unwrap_or_else(|e| fail(&e.to_string())))),
                Ok(m) if m.is_file() => fail("檔案超過 12 MB，請到那台電腦上開"),
                _ => fail("檔案不在了"),
            }
        }
        Some("say") => say(),
        Some("stop") => match args.get(1).filter(|i| run::plain_id(i)) {
            Some(id) => {
                let _ = std::fs::write(jobs().join(format!("{id}.stop")), "");
            }
            None => fail("use: stop <conversation>"),
        },
        Some("serve") => serve(),
        _ => fail("use: list <days> | read <tool> <offset|-> <path> | say | stop <conversation> | serve"),
    }
}
