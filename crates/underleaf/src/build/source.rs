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

const GROUP: usize = 4096;

fn group(text: &str, open: u8, close: u8) -> Option<(String, usize)> {
    let bytes = &text.as_bytes()[..text.len().min(GROUP)];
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

const RAW: &[&str] = &[
    "comment", "verbatim", "verbatim*", "Verbatim", "Verbatim*", "BVerbatim", "LVerbatim", "lstlisting", "minted",
    "filecontents", "filecontents*",
];

fn word(text: &str) -> &str {
    let rest = text.strip_prefix('\\').unwrap_or("");
    &rest[..rest.len() - rest.trim_start_matches(|c: char| c.is_ascii_alphabetic()).len()]
}

pub fn end_of_line(text: &str, at: usize) -> usize {
    text[at..].find('\n').map_or(text.len(), |end| at + end)
}

fn step(text: &str, at: usize) -> usize {
    let mut chars = text[at..].chars();
    let first = chars.next();
    let second = if first == Some('\\') { chars.next() } else { None };
    at + first.map_or(1, char::len_utf8) + second.map_or(0, char::len_utf8)
}

pub const BRACED: &[&str] = &[
    "iff", "ifthenelse", "ifdef", "ifundef", "ifcsdef", "ifcsundef", "ifdefmacro", "ifcsmacro", "ifdefparam",
    "ifcsparam", "ifdefprefix", "ifcsprefix", "ifdefprotected", "ifcsprotected", "ifdefltxprotect", "ifcsltxprotect",
    "ifdefempty", "ifcsempty", "ifdefvoid", "ifcsvoid", "ifdefequal", "ifcsequal", "ifdefstring", "ifcsstring",
    "ifdefstrequal", "ifcsstrequal", "ifdefcounter", "ifcscounter", "ifltxcounter", "ifdeflength", "ifcslength",
    "ifdefdimen", "ifcsdimen", "ifstrequal", "ifstrempty", "ifblank", "ifnumcomp", "ifnumequal", "ifnumgreater",
    "ifnumless", "ifnumodd", "ifdimcomp", "ifdimequal", "ifdimgreater", "ifdimless", "ifbool", "iftoggle",
    "ifboolexpr", "ifboolexpe", "ifinlist", "ifinlistcs", "ifrmnum", "ifpatchable", "iflanguage",
];

pub fn end_of_false(text: &str, start: usize, known: &mut HashMap<usize, Option<usize>>) -> Option<usize> {
    if let Some(end) = known.get(&start) {
        return *end;
    }
    let mut open = vec![Some(start)];
    let mut at = start;
    while at < text.len() {
        if text[at..].starts_with('%') {
            at = end_of_line(text, at);
            continue;
        }
        let word = word(&text[at..]);
        at = if word.is_empty() { step(text, at) } else { at + 1 + word.len() };
        let ended = match word {
            "fi" => open.pop().flatten(),
            "else" => open.last_mut().and_then(Option::take),
            "iffalse" => {
                open.push(Some(at));
                None
            }
            word if word.starts_with("if") && !BRACED.contains(&word) => {
                open.push(None);
                None
            }
            _ => None,
        };
        if let Some(ended) = ended {
            known.insert(ended, Some(at));
            if ended == start {
                return Some(at);
            }
        }
    }
    known.extend(open.into_iter().flatten().map(|open| (open, None)));
    None
}

fn dead(text: &str, at: usize) -> Option<(usize, usize)> {
    let rest = &text[at..];
    if rest.starts_with('%') {
        return Some((at, end_of_line(text, at)));
    }
    if rest.starts_with("\\end{document}") {
        return Some((at + 14, text.len()));
    }
    match word(rest) {
        "iffalse" => Some((at, end_of_false(text, at + 8, &mut HashMap::new()).unwrap_or(text.len()))),
        "verb" => {
            let from = at + 5 + rest[5..].starts_with('*') as usize;
            let mark = text[from..].chars().next()?;
            let line = &text[from + mark.len_utf8()..end_of_line(text, from).max(from + mark.len_utf8())];
            Some((from, from + 2 * mark.len_utf8() + line.find(mark)?))
        }
        "begin" => {
            let (name, len) = group(&rest[6..], b'{', b'}')?;
            let mut from = at + 6 + len;
            if !RAW.contains(&name.as_str()) {
                return None;
            }
            if let Some((_, len)) = group(&text[from..], b'[', b']') {
                from += len;
            }
            Some((from, text[from..].find(&format!("\\end{{{name}}}")).map_or(text.len(), |end| from + end)))
        }
        _ => None,
    }
}

pub fn live(text: &str) -> String {
    strip(text, false)
}

pub fn live_kept(text: &str) -> String {
    strip(text, true)
}

fn strip(text: &str, keep: bool) -> String {
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    while at < text.len() {
        if let Some((from, to)) = dead(text, at) {
            out.push_str(&text[at..from]);
            let (inner, end) = match keep && text[from..].starts_with("\\iffalse") {
                true => {
                    let end = ["\\fi", "\\else"].iter().find(|word| text[..to].ends_with(**word)).map_or(to, |word| to - word.len());
                    (from + 8, end)
                }
                false => (from, to),
            };
            out.push_str(&text[from..inner]);
            out.extend(text[inner..end].bytes().map(|byte| if byte == b'\n' { '\n' } else { ' ' }));
            out.push_str(&text[end..to]);
            at = to.max(at + 1);
            continue;
        }
        let next = step(text, at);
        out.push_str(&text[at..next]);
        at = next;
    }
    out
}

fn option_label(text: &str, base: usize) -> Option<(usize, String)> {
    let mut from = 0;
    while let Some(next) = text[from..].find("label") {
        let at = from + next;
        from = at + 5;
        if text[..at].ends_with(|c: char| c.is_ascii_alphabetic() || c == '\\') {
            continue;
        }
        let Some(value) = text[from..].trim_start().strip_prefix('=') else { continue };
        let value = value.trim_start().trim_start_matches('{').trim_start();
        let key = value[..value.find([',', '}', ']']).unwrap_or(value.len())].trim_end();
        return Some((base + text.len() - value.len(), key.to_string()));
    }
    None
}

pub fn labels(live: &str) -> Vec<(usize, String)> {
    let mut out = Vec::new();
    let mut at = 0;
    while at < live.len() {
        let name = word(&live[at..]);
        if !matches!(name, "label" | "begin" | "lstinputlisting") {
            at = step(live, at);
            continue;
        }
        at += 1 + name.len();
        let mut from = at;
        loop {
            from += live[from..].len() - live[from..].trim_start().len();
            if let Some((text, len)) = group(&live[from..], b'[', b']') {
                out.extend(option_label(&text, from + 1).filter(|_| name != "label"));
                from += len;
            } else if let Some((text, len)) = group(&live[from..], b'{', b'}') {
                if name == "label" {
                    out.push((from + 1 + text.len() - text.trim_start().len(), text.trim().to_string()));
                    break;
                }
                from += len;
            } else {
                break;
            }
        }
    }
    out
}

pub fn left_open(live: &str, open: &str) -> Vec<u32> {
    let close = if open == "{" { "}".to_string() } else { open.replace("\\begin", "\\end") };
    let mut stack = Vec::new();
    let mut line = 1;
    let mut at = 0;
    while at < live.len() {
        let rest = &live[at..];
        if rest.starts_with(&close) && (open != close || !stack.is_empty()) {
            stack.pop();
            at += close.len();
        } else if rest.starts_with(open) {
            stack.push(line);
            at += open.len();
        } else {
            let next = step(live, at);
            line += live[at..next].matches('\n').count() as u32;
            at = next;
        }
    }
    stack
}

#[derive(Default)]
pub struct Cache {
    files: HashMap<PathBuf, Vec<String>>,
    live: HashMap<PathBuf, String>,
}

impl Cache {
    pub fn lines(&mut self, path: &Path) -> &[String] {
        self.files.entry(path.to_path_buf()).or_insert_with(|| {
            read(path).map(|text| text.lines().map(str::to_string).collect()).unwrap_or_default()
        })
    }

    pub fn live(&mut self, path: &Path) -> &str {
        if !self.live.contains_key(path) {
            let text = live(&self.lines(path).join("\n"));
            self.live.insert(path.to_path_buf(), text);
        }
        &self.live[path]
    }
}
