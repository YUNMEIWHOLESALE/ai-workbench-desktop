# AI Workbench

One window for every AI coding conversation you have, on every computer you own — and you can answer them from it.

繁體中文說明：[README.zh-TW.md](README.zh-TW.md)

- **Left:** all recent conversations of Claude Code, Codex and Antigravity (Gemini), grouped by project or by computer, with their state: working, waiting for you, closed.
- **Middle:** the conversation itself. One pane, two side by side, two stacked, or four. Drag a conversation into a pane, drag a pane onto another to swap them, drag any bar to resize.
- **Right:** what the conversation made — pages, documents and pictures shown in place — plus the files it changed and the commands it ran.

It reads the files the tools themselves write, so conversations started anywhere (a terminal, the VS Code panel, a desktop app) show up without being started from here. Replies go through each tool's own command-line program.

The window speaks 繁體中文, English and 日本語, and follows the system's light or dark setting.

## What you can do

| The conversation is | Read | Reply |
|---|---|---|
| started from the workbench, or closed (Claude, Codex, Gemini) | yes | yes |
| Claude, open in VS Code or a terminal | live | yes — "take over here" continues a copy with the whole history; the original is left alone |
| Codex panel or Antigravity desktop, still open | live | yes — "take over with its content" starts a new conversation with the last 30 messages |
| on another computer | yes | yes, when that computer's helper is running |

Also:

- **A line of sentences.** Write the next one while it is still working; up to 10 wait their turn.
- **Replies outlive the window.** Close it, open it again later, the running reply is picked up.
- **More than one account.** Each extra sign-in of Claude or Codex is a folder of its own (`~/.ai-workbench/accounts/<tool>-<name>`); you sign in yourself in a terminal the workbench opens.
- **Other computers.** "+ Computer" puts a small helper on a Mac you can already reach with an ssh key.

## Build and run

You need [Rust](https://rustup.rs) and the tools you want to see: `claude`, `codex`, `agy` — any of them.

```
cargo run -p ai-workbench               # the window
cargo build --release -p ai-workbench   # a single program in target/release
cargo test --workspace                  # tests
node ui/i18n-check.mjs                  # every sentence has its translations
```

| System | Window | Helper for other computers |
|---|---|---|
| Windows 10/11 (WebView2) | yes, tested daily | not yet |
| macOS, Apple silicon | builds; little tested | yes |
| Linux | not tried | builds; not deployed anywhere yet |

The window has no build step of its own: `ui/` is plain HTML, CSS and JavaScript, packed into the program when it is compiled.

## Your settings

Nothing about your computers or projects is in the code. It is in two small files in `~/.ai-workbench/` (examples in [`deploy/`](deploy)):

**`config.json`** — on each computer, all of it optional:

```json
{
  "name": "studio",
  "label": "Mac mini",
  "shared_projects": ["my-app", "notes"],
  "hidden_words": ["acme corp"],
  "hidden_exact_words": ["ACME"]
}
```

- `name`: what other computers call this one (default: its host name). `label`: what people see instead.
- `shared_projects`: when present, only conversations in a folder whose name begins with one of these are sent to another computer. Everything else is counted, never named. Use it on a computer that also holds work that must stay there.
- `hidden_words`, `hidden_exact_words`: a folder or title holding one of these is never sent.
- No file: everything is shown. A file that cannot be read as JSON: nothing is sent.

**`machines.json`** — on the computer with the window; "+ Computer" writes it for you:

```json
[{ "name": "studio", "host": "studio", "label": "Mac mini" }]
```

`host` is whatever `ssh <host>` accepts without asking for a password.

## How it is put together

| Place | What it holds |
|---|---|
| `crates/core` | Reads each tool's conversation files into one shape: `Conv` (a conversation) and `Msg` (one message). One module per tool: `claude.rs`, `codex.rs`, `agy.rs`. `run.rs` starts a tool's program for a reply, `docs.rs` decides which files may be shown, `guard.rs` decides what may leave a computer |
| `crates/node` | The helper for another computer: `list`, `read`, `say`, `stop`, `file`, and `serve`, which stays running in the owner's own session (a program started over ssh cannot use the sign-in kept in the Mac keychain) |
| `app` | The Tauri 2 window and its commands |
| `ui` | The window's page. `i18n.js` holds the translations: each sentence is written once, in Traditional Chinese, and looked up by that sentence |
| `deploy` | The macOS login item for the helper, and example settings |

Rules the code keeps to:

1. It never reads a screen. State and content come from the tools' own files or their official command-line programs.
2. The window knows only `Conv` and `Msg`; no tool's format reaches it.
3. Reading is one path and it only reads. Replying is another.
4. What may be shown is decided on the computer that holds it, not by the window that asks.

## Safety

- A previewed page can run its own scripts but cannot reach the network.
- Files that look like keys, passwords or settings with secrets are never shown or sent, whoever asks.
- The window can open documents, not programs.
- A conversation that is open somewhere else is never written to; taking over makes a copy.

## Not there yet

Approving a tool's request from the window (today such a request is refused), speaking in the middle of a reply, full-text search, a before/after view of changes, choosing the model, usage, an installer with a signature, the helper for Windows and Linux.

## Adding a language

Add one table to `ui/i18n.js` and one line to `LANGS`; `node ui/i18n-check.mjs` lists what is missing.

## License

[MIT](LICENSE)
