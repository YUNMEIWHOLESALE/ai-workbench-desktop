//! Files the right pane may show: pages, documents, pictures. Nothing that looks like a key or a settings file with secrets.
use std::path::Path;

/// What kind of thing a file is for the viewer, by its ending. None = the workbench does not show it.
pub fn kind(path: &Path) -> Option<(&'static str, &'static str)> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    Some(match ext.as_str() {
        "html" | "htm" => ("page", "text/html; charset=utf-8"),
        "md" | "markdown" => ("text", "text/markdown; charset=utf-8"),
        "txt" | "log" | "csv" | "tsv" => ("text", "text/plain; charset=utf-8"),
        "json" => ("text", "application/json; charset=utf-8"),
        "pdf" => ("page", "application/pdf"),
        "png" => ("image", "image/png"),
        "jpg" | "jpeg" => ("image", "image/jpeg"),
        "gif" => ("image", "image/gif"),
        "webp" => ("image", "image/webp"),
        "svg" => ("image", "image/svg+xml"),
        // parts a page loads
        "css" => ("part", "text/css; charset=utf-8"),
        "js" | "mjs" => ("part", "text/javascript; charset=utf-8"),
        "woff2" => ("part", "font/woff2"),
        "woff" => ("part", "font/woff"),
        "ico" => ("part", "image/x-icon"),
        _ => return None,
    })
}

/// May the right pane show this file? Refused: anything on another computer (a network path), anything in a hidden folder
/// (tools keep their sign-ins there), program data, and names that usually hold a secret - whatever the ending.
pub fn allowed(path: &Path) -> bool {
    let p = path.to_string_lossy().replace('\\', "/").to_lowercase();
    if p.starts_with("//") || p.contains("/../") || p.ends_with("/..") || kind(path).is_none() {
        return false;
    }
    // a copy of a project that a tool made for itself sits in a hidden folder of the project; that one is fine
    let p = p.replace("/.claude/worktrees/", "/worktrees/").replace("/.codex/worktrees/", "/worktrees/");
    let mut parts: Vec<&str> = p.split('/').filter(|s| !s.is_empty()).collect();
    let name = parts.pop().unwrap_or("");
    // hidden folders, and hidden files too: a tool's own settings file sits right in the home folder
    if name.starts_with('.') || parts.iter().any(|d| d.starts_with('.') || *d == "secrets") {
        return false;
    }
    // program data is off limits, except the temporary folder where tools put what they make
    if p.contains("/appdata/") && !p.contains("/appdata/local/temp/") || p.contains("/programdata/") || p.contains("/library/") {
        return false;
    }
    const WORDS: [&str; 10] = ["credential", "secret", "token", "password", "passwd", ".env", "id_rsa", "id_ed25519", "apikey", "cookie"];
    !WORDS.iter().any(|w| name.contains(w))
}

/// The same, after following links and short names to the real place: a link inside a project must not lead out to a refused one.
pub fn allowed_real(path: &Path) -> bool {
    allowed(path) && std::fs::canonicalize(path).map(|real| allowed(Path::new(real.to_string_lossy().trim_start_matches(r"\\?\")))).unwrap_or(false)
}

/// May this file be handed to the program the computer opens it with? Only things that are looked at; a script would be run.
pub fn opens(path: &Path) -> bool {
    allowed_real(path) && kind(path).map(|k| k.0 != "part").unwrap_or(false)
}

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Bytes as plain letters, so a file can travel through a line of text.
pub fn pack(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() / 3 * 4 + 4);
    for c in bytes.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for k in 0..4 {
            out.push(if k <= c.len() { B64[(n >> (18 - 6 * k) & 63) as usize] as char } else { '=' });
        }
    }
    out
}

/// The reverse of `pack`. Letters that do not belong are an error, not a guess.
pub fn unpack(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() / 4 * 3);
    let (mut acc, mut bits) = (0u32, 0u8);
    for b in text.bytes().filter(|b| !b.is_ascii_whitespace() && *b != b'=') {
        acc = acc << 6 | B64.iter().position(|x| *x == b)? as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_and_documents_show_and_secrets_do_not() {
        for ok in [r"C:\work\report.html", r"C:\Users\a\Desktop\回顧.md", "/tmp/a/chart.PNG", r"C:\site\style.css"] {
            assert!(allowed(Path::new(ok)), "{ok}");
        }
        for no in [r"C:\Users\a\.ssh\notes.txt", r"C:\work\.credentials\db.json", r"C:\work\credentials.json", r"C:\work\.env", r"C:\work\run.exe", r"C:\work\a\..\..\x.html", r"C:\Users\a\.claude\x.json", r"C:\work\api-token.txt", r"C:\work\noext"] {
            assert!(!allowed(Path::new(no)), "{no}");
        }
        for no in [r"\\evil.example\share\x.png", "//evil.example/share/x.png", r"C:\Users\a\.loa\session.json", r"C:\Users\a\AppData\Local\App\state.json", r"C:\Users\a\AppData\Roaming\x\a.json", "/Users/a/Library/x/a.json", r"C:\work\cookies.txt", r"C:\Users\a\.claude.json", "/Users/a/.zsh_history.txt"] {
            assert!(!allowed(Path::new(no)), "{no}");
        }
        assert!(allowed(Path::new(r"C:\Users\a\AppData\Local\Temp\out\page.html")));
        assert!(allowed(Path::new(r"C:\work\site\.claude\worktrees\brave-fox\index.html")));
        assert!(!opens(Path::new(r"C:\Windows\System32\drivers\etc\x.js")));
        assert_eq!(kind(Path::new("a.HTML")).unwrap().0, "page");
        assert_eq!(kind(Path::new("a.md")).unwrap().0, "text");
    }

    #[test]
    fn a_file_travels_as_letters_and_comes_back_the_same() {
        for bytes in [&b""[..], b"a", b"ab", b"abc", &[0u8, 255, 7, 200, 13][..], "繁體中文\n".as_bytes()] {
            assert_eq!(unpack(&pack(bytes)).as_deref(), Some(bytes));
        }
        assert_eq!(pack(b"hello"), "aGVsbG8=");
        assert_eq!(unpack("not base64 !"), None);
    }
}
