//! Reading the end of a file that another program keeps writing to.
use crate::{Chunk, Msg};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

/// Conversation files grow to gigabytes. Opening one shows its last part; the rest stays on disk.
const TAIL: u64 = 3 << 20;

/// `offset = None` reads the end of the file; `Some(n)` reads what was added after byte n.
/// Only whole lines are returned, so a line that is still being written waits for the next call.
pub fn read(path: &Path, offset: Option<u64>, parse: fn(&str) -> Vec<Msg>) -> std::io::Result<Chunk> {
    let mut f = File::open(path)?;
    let len = f.metadata()?.len();
    // an offset past the end means the file was written anew since: start over from its end
    let reset = matches!(offset, Some(n) if n > len);
    let offset = if reset { None } else { offset };
    let (start, cut) = match offset {
        Some(n) => (n, false),
        None => (len.saturating_sub(TAIL), len > TAIL),
    };
    f.seek(SeekFrom::Start(start))?;
    let mut buf = Vec::with_capacity((len - start) as usize);
    f.take(len - start).read_to_end(&mut buf)?;
    let end = match buf.iter().rposition(|b| *b == b'\n') {
        Some(i) => i + 1,
        None => return Ok(Chunk { msgs: vec![], offset: start, cut, reset }),
    };
    // the first line of a cut file is a piece of a line: skip it
    let first = if cut && offset.is_none() { buf.iter().position(|b| *b == b'\n').map(|i| i + 1).unwrap_or(end) } else { 0 };
    let text = String::from_utf8_lossy(&buf[first.min(end)..end]);
    let msgs = text.lines().filter(|l| !l.trim().is_empty()).flat_map(parse).collect();
    Ok(Chunk { msgs, offset: start + end as u64, cut, reset })
}

/// The last `max` bytes as text, for looking up a title without reading the whole file.
pub fn tail(path: &Path, max: u64) -> String {
    let Ok(mut f) = File::open(path) else { return String::new() };
    let len = f.metadata().map(|m| m.len()).unwrap_or(0);
    let _ = f.seek(SeekFrom::Start(len.saturating_sub(max)));
    let mut buf = Vec::new();
    let _ = f.take(max).read_to_end(&mut buf);
    String::from_utf8_lossy(&buf).into_owned()
}

/// Cut to `max` characters, on a character border.
pub fn short(s: &str, max: usize) -> String {
    let s = s.trim();
    if s.chars().count() <= max {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max).collect();
    out.push('…');
    out
}

/// The first `max` bytes as text.
pub fn head(path: &Path, max: u64) -> String {
    let Ok(f) = File::open(path) else { return String::new() };
    let mut buf = Vec::new();
    let _ = f.take(max).read_to_end(&mut buf);
    String::from_utf8_lossy(&buf).into_owned()
}
