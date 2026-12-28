pub const ARGUMENT: usize = 1000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Group {
    Literal,
    Text,
    Message(u8),
    List,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Math {
    Dollar,
    Dollars,
    Parenthesis,
    Display,
}

#[derive(Clone, Debug, Default)]
pub struct ScanState {
    verbatim_env: Option<String>,
    group: Option<(Group, usize)>,
    awaiting: Option<Group>,
    awaiting_in: bool,
    math: Option<(Math, usize)>,
    verbatim_names: Vec<String>,
}

impl ScanState {
    pub fn for_text(text: &str) -> Self {
        let bytes = text.as_bytes();
        let mut verbatim_names = Vec::new();
        for (at, _) in text.match_indices('\\') {
            let (name, after) = read_command_name(bytes, at);
            let window = &bytes[..bytes.len().min(after + ARGUMENT)];
            let defined = match name {
                "newminted" => argument(text, window, after, b'[', b']').map(str::to_string).or_else(|| {
                    argument(text, window, skip_options(window, after), b'{', b'}').map(|language| format!("{language}code"))
                }),
                "lstnewenvironment" | "DefineVerbatimEnvironment" | "newtcblisting" | "renewtcblisting" | "NewTCBListing"
                | "RenewTCBListing" | "DeclareTCBListing" | "ProvideTCBListing" => {
                    argument(text, window, skip_options(window, after), b'{', b'}').map(str::to_string)
                }
                _ => None,
            };
            verbatim_names.extend(defined);
        }
        Self { verbatim_names, ..Self::default() }
    }

    fn is_verbatim(&self, env: &str) -> bool {
        let lower = env.to_ascii_lowercase();
        is_verbatim_env(env)
            || ["verbatim", "listing", "code"].into_iter().any(|part| lower.contains(part))
            || self.verbatim_names.iter().any(|name| name == env)
    }
}

fn argument<'a>(text: &'a str, window: &[u8], at: usize, open: u8, close: u8) -> Option<&'a str> {
    let start = skip_ws(window, at);
    let end = skip_group(window, at, open, close)?;
    if window[end - 1] != close {
        return None;
    }
    Some(text[start + 1..end - 1].trim()).filter(|name| !name.is_empty())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ByteRange {
    pub start: usize,
    pub end: usize,
}

#[derive(Clone, Debug, Default)]
pub struct LineScan {
    pub comment_start: Option<usize>,
    pub whole_line_verbatim: bool,
    protected: Vec<ByteRange>,
    math_at_start: bool,
    math_switches: Vec<usize>,
}

impl LineScan {
    pub fn in_math(&self, at: usize) -> bool {
        let switches = self.math_switches.partition_point(|switch| *switch <= at);
        self.math_at_start ^ (switches % 2 == 1)
    }

    pub fn is_protected(&self, start: usize, end: usize) -> bool {
        let at = self.protected.partition_point(|range| range.end <= start);
        self.protected.get(at).is_some_and(|range| range.start < end)
    }

    fn merge(&mut self) {
        self.protected.retain(|range| range.start < range.end);
        self.protected.sort_by_key(|range| range.start);
        self.protected.dedup_by(|next, last| {
            let joined = next.start <= last.end;
            if joined {
                last.end = last.end.max(next.end);
            }
            joined
        });
    }

    fn protect(&mut self, start: usize, end: usize) {
        self.protected.push(ByteRange { start, end });
    }

    fn set_math(&mut self, state: &mut ScanState, at: usize, math: Option<Math>) {
        if state.math.is_some() != math.is_some() {
            self.math_switches.push(at);
        }
        state.math = math.map(|math| (math, 0));
    }
}

pub fn split_lines_with_endings(text: &str) -> Vec<(&str, &str)> {
    text.split_inclusive('\n')
        .map(|line| {
            let body = line.strip_suffix('\n').map_or(line, |body| body.strip_suffix('\r').unwrap_or(body));
            line.split_at(body.len())
        })
        .collect()
}

pub fn is_verbatim_env(name: &str) -> bool {
    matches!(
        name,
        "verbatim"
            | "verbatim*"
            | "Verbatim"
            | "Verbatim*"
            | "BVerbatim"
            | "LVerbatim"
            | "SaveVerbatim"
            | "spverbatim"
            | "verbatimtab"
            | "lstlisting"
            | "minted"
            | "tcblisting"
            | "Highlighting"
            | "alltt"
            | "comment"
            | "filecontents"
            | "filecontents*"
            | "pycode"
            | "pyverbatim"
            | "luacode"
            | "luacode*"
    )
}

pub fn is_math_env(name: &str) -> bool {
    matches!(
        name.trim_end_matches('*'),
        "equation"
            | "align"
            | "gather"
            | "multline"
            | "flalign"
            | "alignat"
            | "eqnarray"
            | "IEEEeqnarray"
            | "dmath"
            | "math"
            | "displaymath"
    )
}

fn protected_argument(name: &str) -> Option<Group> {
    match name {
        "url" | "nolinkurl" | "path" | "href" => Some(Group::Literal),
        "texttt" | "includegraphics" | "input" | "include" | "bibliography" | "addbibresource" | "externaldocument"
        | "lstinputlisting" | "ensuremath" => Some(Group::Text),
        "typeout" | "message" | "errmessage" => Some(Group::Message(1)),
        "PackageWarning" | "PackageWarningNoLine" | "PackageInfo" | "ClassWarning" | "ClassWarningNoLine"
        | "ClassInfo" => Some(Group::Message(2)),
        "PackageError" | "ClassError" => Some(Group::Message(3)),
        "pgfplotsinvokeforeach" => Some(Group::List),
        _ => None,
    }
}

pub fn takes_key(name: &str) -> bool {
    match name {
        "label" | "bibitem" => true,
        "hyperref" => false,
        name => name.ends_with("ref") || name.to_ascii_lowercase().contains("cite"),
    }
}

pub fn read_command_name(bytes: &[u8], backslash_pos: usize) -> (&str, usize) {
    let start = backslash_pos + 1;
    if start >= bytes.len() {
        return ("", bytes.len());
    }
    let mut end = start + 1;
    if bytes[start].is_ascii_alphabetic() {
        while end < bytes.len() && bytes[end].is_ascii_alphabetic() {
            end += 1;
        }
    } else {
        while end < bytes.len() && (bytes[end] & 0xC0) == 0x80 {
            end += 1;
        }
    }
    (std::str::from_utf8(&bytes[start..end]).unwrap_or(""), end)
}

pub fn skip_ws(bytes: &[u8], mut i: usize) -> usize {
    while i < bytes.len() && (bytes[i] == b' ' || bytes[i] == b'\t') {
        i += 1;
    }
    i
}

pub fn skip_group(bytes: &[u8], i: usize, open: u8, close: u8) -> Option<usize> {
    group(bytes, i, open, close, true)
}

fn group(bytes: &[u8], i: usize, open: u8, close: u8, escapes: bool) -> Option<usize> {
    let mut pos = skip_ws(bytes, i);
    if bytes.get(pos) != Some(&open) {
        return None;
    }
    let mut depth = 0usize;
    while pos < bytes.len() {
        match bytes[pos] {
            b'\\' if escapes => pos += 1,
            c if c == open => depth += 1,
            c if c == close => {
                depth -= 1;
                if depth == 0 {
                    return Some(pos + 1);
                }
            }
            _ => {}
        }
        pos += 1;
    }
    Some(bytes.len())
}

pub fn skip_options(bytes: &[u8], mut i: usize) -> usize {
    while let Some(end) = skip_group(bytes, i, b'[', b']') {
        i = end;
    }
    i
}

fn delimited(line: &str, start: usize) -> usize {
    let Some(delimiter) = line.get(start..).and_then(|rest| rest.chars().next()) else { return line.len() };
    let from = start + delimiter.len_utf8();
    line[from..].find(delimiter).map_or(line.len(), |at| from + at + delimiter.len_utf8())
}

pub fn inline_verbatim(line: &str, name: &str, after: usize) -> Option<usize> {
    let bytes = line.as_bytes();
    let star = after + usize::from(bytes.get(after) == Some(&b'*'));
    let start = match name {
        "verb" => return Some(delimited(line, star)),
        "Verb" => skip_options(bytes, star),
        "lstinline" => skip_ws(bytes, skip_options(bytes, after)),
        "mintinline" | "mint" => {
            let language = skip_options(bytes, after);
            skip_ws(bytes, skip_group(bytes, language, b'{', b'}').unwrap_or(language))
        }
        _ => return None,
    };
    Some(group(bytes, start, b'{', b'}', false).unwrap_or_else(|| delimited(line, start)))
}

pub fn takes_many_keys(name: &str) -> bool {
    matches!(
        name,
        "cites"
            | "parencites"
            | "textcites"
            | "footcites"
            | "footcitetexts"
            | "autocites"
            | "smartcites"
            | "supercites"
            | "Cites"
            | "Parencites"
            | "Textcites"
            | "Autocites"
            | "Smartcites"
    )
}

pub fn environment(line: &str, after: usize) -> Option<(&str, usize)> {
    let start = skip_ws(line.as_bytes(), after);
    let rest = line.get(start..)?.strip_prefix('{')?;
    let end = rest.find('}')?;
    Some((rest[..end].trim(), start + end + 2))
}

pub fn scan_line(line: &str, state: &mut ScanState) -> LineScan {
    let mut scan = LineScan::default();
    let mut start = 0;
    if let Some(name) = &state.verbatim_env {
        let close = format!("\\end{{{name}}}");
        let Some(at) = line.find(&close) else {
            scan.whole_line_verbatim = true;
            return scan;
        };
        start = at + close.len();
        scan.protect(0, start);
        state.verbatim_env = None;
    }
    if line.trim().is_empty() {
        state.math = None;
    }
    scan.math_at_start = state.math.is_some();
    scan_from(line, start, state, &mut scan);
    protect_paths(line, &mut scan);
    scan.merge();
    scan
}

fn scan_from(line: &str, mut i: usize, state: &mut ScanState, scan: &mut LineScan) {
    let bytes = line.as_bytes();
    while i < bytes.len() {
        if let Some((group, mut depth)) = state.group {
            let start = i;
            while i < bytes.len() && depth > 0 {
                match bytes[i] {
                    b'\\' => i += 1,
                    b'{' => depth += 1,
                    b'}' => depth -= 1,
                    b'%' if group != Group::Literal => {
                        scan.comment_start = Some(i);
                        break;
                    }
                    _ => {}
                }
                i += 1;
            }
            state.group = (depth > 0).then_some((group, depth));
            state.awaiting = match group {
                Group::Message(left) if depth == 0 && left > 1 => Some(Group::Message(left - 1)),
                _ => None,
            };
            if scan.comment_start.is_some() {
                scan.protect(start, bytes.len());
                return;
            }
            i = i.min(bytes.len());
            scan.protect(start, i);
            continue;
        }

        if let Some(group) = state.awaiting {
            let next = skip_ws(bytes, i);
            match bytes.get(next) {
                None => return,
                Some(b'%') => i = next,
                Some(b'[') if group != Group::List => {
                    i = skip_options(bytes, next);
                    scan.protect(next, i);
                    continue;
                }
                Some(b'{') => {
                    state.awaiting = None;
                    state.group = Some((group, 1));
                    scan.protect(next, next + 1);
                    i = next + 1;
                    continue;
                }
                _ => state.awaiting = None,
            }
        }

        let word = |word: &str| {
            line[i..].starts_with(word)
                && (i == 0 || !bytes[i - 1].is_ascii_alphanumeric())
                && !bytes.get(i + word.len()).is_some_and(u8::is_ascii_alphanumeric)
        };
        match bytes[i] {
            b'%' => {
                scan.comment_start = Some(i);
                scan.protect(i, bytes.len());
                return;
            }
            b'=' => {
                state.awaiting = Some(Group::List);
                i += 1;
            }
            b'$' => {
                let double = bytes.get(i + 1) == Some(&b'$');
                let (math, length) = match state.math {
                    None if double => (Some(Math::Dollars), 2),
                    None => (Some(Math::Dollar), 1),
                    Some((Math::Dollar, 0)) => (None, 1),
                    Some((Math::Dollars, 0)) if double => (None, 2),
                    _ => {
                        i += 1;
                        continue;
                    }
                };
                scan.set_math(state, i, math);
                i += length;
            }
            b'{' | b'}' => {
                if let Some((_, depth)) = &mut state.math {
                    *depth = if bytes[i] == b'{' { *depth + 1 } else { depth.saturating_sub(1) };
                }
                i += 1;
            }
            b'f' if word("foreach") => {
                state.awaiting_in = true;
                i += 7;
            }
            b'i' if state.awaiting_in && word("in") => {
                state.awaiting_in = false;
                state.awaiting = Some(Group::List);
                i += 2;
            }
            b'\\' => i = scan_command(line, i, state, scan),
            _ => i += line[i..].chars().next().map_or(1, char::len_utf8),
        }
    }
}

fn scan_command(line: &str, start: usize, state: &mut ScanState, scan: &mut LineScan) -> usize {
    let bytes = line.as_bytes();
    let (name, after) = read_command_name(bytes, start);
    if let Some(end) = inline_verbatim(line, name, after) {
        scan.protect(start, end);
        return end;
    }
    match name {
        "(" if state.math.is_none() => scan.set_math(state, start, Some(Math::Parenthesis)),
        ")" if state.math.is_some_and(|(math, _)| math == Math::Parenthesis) => scan.set_math(state, start, None),
        "[" => scan.set_math(state, start, Some(Math::Display)),
        "]" => scan.set_math(state, start, None),
        "foreach" | "pgfplotsforeachungrouped" => state.awaiting_in = true,
        "def" | "gdef" | "edef" | "xdef" => {
            let (_, defined) = read_command_name(bytes, skip_ws(bytes, after));
            let end = line[defined..].find('{').map_or(line.len(), |at| defined + at);
            scan.protect(start, end);
            return end;
        }
        "begin" | "end" => {
            let Some((env, end)) = environment(line, after) else { return after };
            if name == "begin" && state.is_verbatim(env) {
                let close = format!("\\end{{{env}}}");
                let close_end = line[end..].find(&close).map(|at| end + at + close.len());
                if close_end.is_none() {
                    state.verbatim_env = Some(env.to_string());
                }
                let end = close_end.unwrap_or(bytes.len());
                scan.protect(start, end);
                return end;
            }
            if is_math_env(env) {
                scan.set_math(state, start, (name == "begin").then_some(Math::Display));
            }
            return end;
        }
        _ => {}
    }
    let star = after + usize::from(bytes.get(after) == Some(&b'*'));
    if let Some(group) = protected_argument(name) {
        state.awaiting = Some(group);
        scan.protect(start, star);
        return star;
    }
    if takes_key(name) {
        let open = skip_options(bytes, star);
        if let Some(end) = skip_group(bytes, open, b'{', b'}') {
            scan.protect(open, end);
        }
    }
    after
}

fn protect_paths(line: &str, scan: &mut LineScan) {
    let limit = scan.comment_start.unwrap_or(line.len());
    let mut start = 0;
    for word in line[..limit].split_inclusive(|c: char| c.is_ascii_whitespace()) {
        if word.contains('/') {
            scan.protect(start, start + word.trim_ascii_end().len());
        }
        start += word.len();
    }
}
