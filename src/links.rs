//! golem: Ctrl+click on a URL or a file system path in the chat pane opens
//! it. URLs and folders go to the shell (browser, Explorer); a file with a
//! line (`C:\x\a.rs:12`, `a.rs:12:5`, `a.rs(12,5)`, `a.rs#L12`) opens in VS
//! Code at that line when `code` is on PATH; other files open in their
//! default app.
//!
//! Detection works on the chat layout snapshot: a link hard-wrapped over
//! several rows (long tokens are cut at the pane width) is joined back first.

use std::path::{Path, PathBuf};

use unicode_width::UnicodeWidthChar;

/// One chat layout row, reduced to its content: `text` starts at display
/// column `start`; `continues` says the content goes on, unbroken, at the
/// start of the next row (a hard wrap).
pub struct Row<'a> {
    pub text: &'a str,
    pub start: usize,
    pub continues: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Target {
    Url(String),
    Path {
        path: PathBuf,
        line: Option<u32>,
        col: Option<u32>,
    },
}

fn cw(ch: char) -> usize {
    ch.width().unwrap_or(0).max(1)
}

/// The raw link texts under display column `col` of row `row`: first with
/// hard-wrapped rows around it joined, then from the row alone (a row that
/// only happens to fill the width is not a wrap).
pub fn link_in_rows(rows: &[Row], row: usize, col: usize) -> Vec<String> {
    let Some(here) = rows.get(row) else { return Vec::new() };
    // Char index of the clicked cell within the row's content.
    let mut w = here.start;
    let mut at = None;
    for (i, ch) in here.text.chars().enumerate() {
        if col < w + cw(ch) && col >= w {
            at = Some(i);
            break;
        }
        w += cw(ch);
    }
    let Some(at) = at else { return Vec::new() };
    let mut first = row;
    while first > 0 && rows[first - 1].continues {
        first -= 1;
    }
    let mut last = row;
    while last + 1 < rows.len() && rows[last].continues {
        last += 1;
    }
    let mut text = String::new();
    let mut offset = 0;
    for (i, r) in rows.iter().enumerate().take(last + 1).skip(first) {
        if i == row {
            offset = text.chars().count();
        }
        text.push_str(r.text);
        if !r.continues && i < last {
            text.push(' ');
        }
    }
    let mut out: Vec<String> = link_at(&text, offset + at).into_iter().collect();
    if let Some(alone) = link_at(here.text, at) {
        if !out.contains(&alone) {
            out.push(alone);
        }
    }
    out
}

const OPENERS: &[char] = &['(', '[', '{', '<', '\'', '"', '`', '*'];
const STOPS: &[char] = &['<', '>', '"', '\'', '`', '|', '*'];

/// The link (URL, absolute path, or path-like word) covering char `at` of
/// `text`, with surrounding punctuation trimmed.
pub fn link_at(text: &str, at: usize) -> Option<String> {
    let chars: Vec<char> = text.chars().collect();
    if chars.get(at).is_none_or(|c| c.is_whitespace()) {
        return None;
    }
    let mut a = at;
    while a > 0 && !chars[a - 1].is_whitespace() {
        a -= 1;
    }
    let mut b = at + 1;
    while b < chars.len() && !chars[b].is_whitespace() {
        b += 1;
    }
    let run = &chars[a..b];
    let rel = at - a;
    let starts_with = |i: usize, p: &str| {
        let p: Vec<char> = p.chars().collect();
        run.len() >= i + p.len()
            && run[i..i + p.len()]
                .iter()
                .zip(&p)
                .all(|(x, y)| x.eq_ignore_ascii_case(y))
    };
    // A URL, or an absolute path (drive or UNC), starting at or before the click.
    let start = (0..=rel)
        .rev()
        .find(|&i| starts_with(i, "https://") || starts_with(i, "http://") || starts_with(i, "file://"))
        .map(|i| (i, true))
        .or_else(|| {
            (0..=rel).rev().find_map(|i| {
                let boundary = i == 0 || !(run[i - 1].is_alphanumeric() || run[i - 1] == '\\');
                let drive = run[i].is_ascii_alphabetic()
                    && run.get(i + 1) == Some(&':')
                    && matches!(run.get(i + 2), Some('\\') | Some('/'));
                let unc = run[i] == '\\'
                    && run.get(i + 1) == Some(&'\\')
                    && run.get(i + 2).is_some_and(|c| c.is_alphanumeric());
                (boundary && (drive || unc)).then_some((i, false))
            })
        });
    let (s, e) = match start {
        Some((s, url)) => {
            let skip = if url { 0 } else { 2 };
            let e = run[s + skip..]
                .iter()
                .position(|c| STOPS.contains(c))
                .map_or(run.len(), |p| s + skip + p);
            (s, e)
        }
        None => {
            // A relative path: the whole run without wrapping punctuation.
            let mut s = 0;
            while s < run.len() && OPENERS.contains(&run[s]) {
                s += 1;
            }
            (s, run.len())
        }
    };
    let e = trim_end(&run[s..e]) + s;
    if rel < s || rel >= e || s >= e {
        return None;
    }
    let link: String = run[s..e].iter().collect();
    if start.is_none() && !looks_like_path(&link) {
        return None;
    }
    Some(link)
}

/// Length of `s` without trailing punctuation and unbalanced closers.
fn trim_end(s: &[char]) -> usize {
    let mut e = s.len();
    loop {
        let Some(&c) = s[..e].last() else { return 0 };
        let count = |ch: char| s[..e].iter().filter(|&&x| x == ch).count();
        let drop = match c {
            '.' | ',' | ';' | ':' | '!' | '?' | '\'' | '"' | '`' | '*' => true,
            ')' => count('(') < count(')'),
            ']' => count('[') < count(']'),
            '}' => count('{') < count('}'),
            '>' => true,
            _ => false,
        };
        if !drop {
            return e;
        }
        e -= 1;
    }
}

/// A word worth checking on disk: it has a separator or a file extension.
fn looks_like_path(s: &str) -> bool {
    s.contains('/')
        || s.contains('\\')
        || s.rsplit_once('.').is_some_and(|(stem, ext)| {
            !stem.is_empty() && ext.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
        })
}

/// Turn raw link text into a target: URLs as they are, paths split from a
/// line suffix and resolved against `cwd`. A relative path must exist.
pub fn resolve(raw: &str, cwd: &Path, exists: impl Fn(&Path) -> bool) -> Option<Target> {
    let lower = raw.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") {
        return Some(Target::Url(raw.to_string()));
    }
    let raw = if lower.starts_with("file://") {
        let rest = &raw["file://".len()..];
        let rest = rest.strip_prefix("localhost").unwrap_or(rest);
        // file:///C:/x -> C:/x; file://server/share -> \\server\share
        match rest.strip_prefix('/') {
            Some(p) if p.as_bytes().get(1) == Some(&b':') => percent_decode(p),
            Some(p) => format!("/{}", percent_decode(p)),
            None => format!("\\\\{}", percent_decode(rest)),
        }
    } else {
        raw.to_string()
    };
    let (path, line, col) = split_position(&raw);
    let path = path.strip_prefix("./").unwrap_or(path);
    let p = PathBuf::from(path);
    let absolute = p.is_absolute() || path.starts_with("\\\\");
    if absolute {
        return Some(Target::Path { path: p, line, col });
    }
    let joined = cwd.join(&p);
    if exists(&joined) {
        return Some(Target::Path {
            path: joined,
            line,
            col,
        });
    }
    // The whole word may be a name that ends in digits after a colon.
    let whole = cwd.join(&raw);
    exists(&whole).then_some(Target::Path {
        path: whole,
        line: None,
        col: None,
    })
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("");
            if let Ok(v) = u8::from_str_radix(hex, 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Split `path:12`, `path:12:5`, `path:12-20`, `path(12)`, `path(12,5)` and
/// `path#L12` into the path, line and column.
pub fn split_position(s: &str) -> (&str, Option<u32>, Option<u32>) {
    let num = |t: &str| (!t.is_empty() && t.bytes().all(|b| b.is_ascii_digit())).then(|| t.parse::<u32>().ok()).flatten();
    if let Some((p, l)) = s.rsplit_once("#L") {
        let l = l.split('-').next().unwrap_or("");
        if let Some(n) = num(l) {
            return (p, Some(n), None);
        }
    }
    if let Some(inner) = s.strip_suffix(')') {
        if let Some((p, pos)) = inner.rsplit_once('(') {
            let mut parts = pos.split(',');
            if let Some(l) = parts.next().and_then(|t| num(t.trim())) {
                let c = parts.next().and_then(|t| num(t.trim()));
                return (p, Some(l), c);
            }
        }
    }
    // Colon suffixes; a drive letter colon (index 1) is never one.
    let mut path = s;
    let mut nums = Vec::new();
    while nums.len() < 2 {
        let Some(i) = path.rfind(':') else { break };
        if i <= 1 {
            break;
        }
        let tail = &path[i + 1..];
        let tail = if nums.is_empty() { tail.split('-').next().unwrap_or("") } else { tail };
        let Some(n) = num(tail) else { break };
        nums.push(n);
        path = &path[..i];
    }
    match nums.as_slice() {
        [l] => (path, Some(*l), None),
        [c, l] => (path, Some(*l), Some(*c)),
        _ => (s, None, None),
    }
}

/// The candidate to open: the first URL or existing path, else the first.
pub fn pick(targets: Vec<Target>, exists: impl Fn(&Path) -> bool) -> Option<Target> {
    let i = targets
        .iter()
        .position(|t| match t {
            Target::Url(_) => true,
            Target::Path { path, .. } => exists(path),
        })
        .unwrap_or(0);
    targets.into_iter().nth(i)
}

/// Open a target. Returns a short note for the status line.
pub fn open(target: &Target) -> Result<String, String> {
    match target {
        Target::Url(url) => shell_open(url).map(|_| format!("opened {url}")),
        Target::Path { path, line, col } => {
            if !path.exists() {
                return Err(format!("not found: {}", path.display()));
            }
            if let (Some(line), true) = (line, path.is_file()) {
                if let Some(code) = find_on_path(&["code.cmd", "code.exe", "code"]) {
                    let goto = match col {
                        Some(c) => format!("{}:{line}:{c}", path.display()),
                        None => format!("{}:{line}", path.display()),
                    };
                    return spawn_editor(&code, &goto).map(|_| format!("opened {goto} in VS Code"));
                }
            }
            shell_open(&path.to_string_lossy()).map(|_| format!("opened {}", path.display()))
        }
    }
}

fn find_on_path(names: &[&str]) -> Option<PathBuf> {
    let paths = std::env::var_os("PATH")?;
    std::env::split_paths(&paths)
        .flat_map(|dir| names.iter().map(move |n| dir.join(n)))
        .find(|p| p.is_file())
}

#[cfg(windows)]
fn spawn_editor(code: &Path, goto: &str) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let is_cmd = code
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("cmd") || e.eq_ignore_ascii_case("bat"));
    let mut cmd = if is_cmd {
        // A batch file runs through cmd; quote both so spaces survive.
        let mut c = std::process::Command::new("cmd.exe");
        c.raw_arg(format!("/d /s /c \"\"{}\" -g \"{}\"\"", code.display(), goto));
        c
    } else {
        let mut c = std::process::Command::new(code);
        c.args(["-g", goto]);
        c
    };
    cmd.creation_flags(CREATE_NO_WINDOW)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("VS Code failed: {e}"))
}

#[cfg(not(windows))]
fn spawn_editor(code: &Path, goto: &str) -> Result<(), String> {
    std::process::Command::new(code)
        .args(["-g", goto])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("VS Code failed: {e}"))
}

#[cfg(windows)]
fn shell_open(target: &str) -> Result<(), String> {
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    let wide = |s: &str| s.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
    let verb = wide("open");
    let file = wide(target);
    // SAFETY: both strings are NUL-terminated and outlive the call.
    let r = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            verb.as_ptr(),
            file.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        )
    };
    // Values above 32 mean success.
    if r as isize > 32 {
        Ok(())
    } else {
        Err(format!("could not open {target} (error {})", r as isize))
    }
}

#[cfg(not(windows))]
fn shell_open(target: &str) -> Result<(), String> {
    let tool = if cfg!(target_os = "macos") { "open" } else { "xdg-open" };
    std::process::Command::new(tool)
        .arg(target)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("{tool} failed: {e}"))
}

#[cfg(test)]
#[path = "../tests/unit/links__tests.rs"]
mod tests;
