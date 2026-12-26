use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};

pub fn clean(path: &Path) -> PathBuf {
    let path = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            part => out.push(part),
        }
    }
    out
}

pub fn real(path: &Path) -> PathBuf {
    let path = clean(path);
    if let Ok(path) = path.canonicalize() {
        return path;
    }
    match (path.parent(), path.file_name()) {
        (Some(parent), Some(name)) => real(parent).join(name),
        _ => path,
    }
}

pub fn home() -> Option<PathBuf> {
    std::env::home_dir().filter(|home| home.is_absolute())
}

pub fn read(path: &Path) -> Option<String> {
    let bytes = std::fs::read(path).ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

pub fn uncomment(line: &str) -> &str {
    let mut escaped = false;
    for (at, c) in line.char_indices() {
        match c {
            '\\' => escaped = !escaped,
            '%' if !escaped => return &line[..at],
            _ => escaped = false,
        }
    }
    line
}

pub fn code(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for line in text.lines() {
        out.push_str(uncomment(line));
        out.push('\n');
    }
    out
}

pub struct Command {
    pub name: String,
    pub option: String,
    pub args: Vec<String>,
}

fn group(text: &str, open: u8, close: u8) -> Option<(String, usize)> {
    let bytes = text.as_bytes();
    if bytes.first() != Some(&open) {
        return None;
    }
    let mut depth = 0;
    let mut at = 0;
    while at < bytes.len() {
        let c = bytes[at];
        if c == b'\\' {
            at += 2;
            continue;
        }
        if c == open {
            depth += 1;
        } else if c == close {
            depth -= 1;
            if depth == 0 {
                return Some((text[1..at].to_string(), at + 1));
            }
        }
        at += 1;
    }
    None
}

pub fn commands(code: &str, names: &[&str]) -> Vec<Command> {
    let bytes = code.as_bytes();
    let mut out = Vec::new();
    let mut at = 0;
    while let Some(next) = code[at..].find('\\') {
        let start = at + next;
        let mut end = start + 1;
        while end < bytes.len() && bytes[end].is_ascii_alphabetic() {
            end += 1;
        }
        if end == start + 1 {
            at = (start + 2).min(code.len());
            while !code.is_char_boundary(at) {
                at += 1;
            }
            continue;
        }
        let name = &code[start + 1..end];
        at = end;
        if !names.contains(&name) {
            continue;
        }
        let mut rest = end;
        let mut option = String::new();
        let mut args = Vec::new();
        if bytes.get(rest) == Some(&b'*') {
            rest += 1;
        }
        loop {
            let gap = code[rest..].len() - code[rest..].trim_start().len();
            let from = rest + gap;
            if let Some((text, len)) = group(&code[from..], b'[', b']') {
                if args.is_empty() {
                    option = text;
                }
                rest = from + len;
            } else if let Some((text, len)) = group(&code[from..], b'{', b'}') {
                args.push(text);
                rest = from + len;
                if args.len() == 3 {
                    break;
                }
            } else {
                if args.is_empty() && name == "input" {
                    let word: String =
                        code[from..].chars().take_while(|c| !c.is_whitespace() && *c != '\\').collect();
                    if !word.is_empty() {
                        args.push(word);
                    }
                }
                break;
            }
        }
        out.push(Command { name: name.to_string(), option, args });
    }
    out
}

pub fn utf16(text: &str) -> u32 {
    text.encode_utf16().count() as u32
}

#[derive(Default)]
pub struct Cache {
    files: HashMap<PathBuf, Vec<String>>,
}

impl Cache {
    pub fn lines(&mut self, path: &Path) -> &[String] {
        self.files.entry(path.to_path_buf()).or_insert_with(|| {
            read(path).map(|text| text.lines().map(str::to_string).collect()).unwrap_or_default()
        })
    }
}
