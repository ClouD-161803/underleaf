#[derive(Clone, Debug, Default)]
pub struct ScanState {
    pub verbatim_env: Option<String>,
    pub protected_brace_depth: usize,
    pub awaiting_protected_group: bool,
    pub awaiting_foreach_in: bool,
    pub awaiting_foreach_group: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ByteRange {
    pub start: usize,
    pub end: usize,
}

#[derive(Clone, Debug)]
pub struct LineScan {
    pub comment_start: Option<usize>,
    pub protected: Vec<ByteRange>,
    pub whole_line_verbatim: bool,
}

pub fn split_lines_with_endings(text: &str) -> Vec<(&str, &str)> {
    let mut out = Vec::new();
    let bytes = text.as_bytes();
    let mut start = 0;
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\n' {
            if i > start && bytes[i - 1] == b'\r' {
                out.push((&text[start..i - 1], &text[i - 1..=i]));
            } else {
                out.push((&text[start..i], &text[i..=i]));
            }
            start = i + 1;
        }
        i += 1;
    }
    if start < bytes.len() {
        out.push((&text[start..], ""));
    }
    out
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
            | "lstlisting"
            | "minted"
            | "alltt"
            | "comment"
            | "filecontents"
            | "filecontents*"
            | "pycode"
            | "pyverbatim"
    )
}

fn is_protected_single_arg_cmd(name: &str) -> bool {
    matches!(
        name,
        "url"
            | "nolinkurl"
            | "path"
            | "texttt"
            | "includegraphics"
            | "input"
            | "include"
            | "bibliography"
            | "addbibresource"
            | "externaldocument"
            | "lstinputlisting"
            | "href"
    )
}

pub fn is_ascii_alpha(b: u8) -> bool {
    b.is_ascii_alphabetic()
}

pub fn read_command_name(bytes: &[u8], backslash_pos: usize) -> (&str, usize) {
    let start = backslash_pos + 1;
    if start >= bytes.len() {
        return ("", start);
    }
    if is_ascii_alpha(bytes[start]) {
        let mut end = start + 1;
        while end < bytes.len() && is_ascii_alpha(bytes[end]) {
            end += 1;
        }
        let s = std::str::from_utf8(&bytes[start..end]).unwrap_or("");
        (s, end)
    } else {
        let mut end = start + 1;
        while end < bytes.len() && (bytes[end] & 0xC0) == 0x80 {
            end += 1;
        }
        let s = std::str::from_utf8(&bytes[start..end]).unwrap_or("");
        (s, end)
    }
}

fn skip_ws(bytes: &[u8], mut i: usize) -> usize {
    while i < bytes.len() && (bytes[i] == b' ' || bytes[i] == b'\t') {
        i += 1;
    }
    i
}

fn skip_optional_bracket_arg(bytes: &[u8], i: usize) -> usize {
    let mut pos = skip_ws(bytes, i);
    if pos >= bytes.len() || bytes[pos] != b'[' {
        return i;
    }
    let mut depth = 0usize;
    while pos < bytes.len() {
        match bytes[pos] {
            b'\\' => {
                pos += 2;
                continue;
            }
            b'[' => depth += 1,
            b']' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return pos + 1;
                }
            }
            _ => {}
        }
        pos += 1;
    }
    pos
}

fn skip_brace_arg_on_line(bytes: &[u8], i: usize) -> Option<(usize, usize)> {
    let mut pos = skip_ws(bytes, i);
    if pos >= bytes.len() || bytes[pos] != b'{' {
        return None;
    }
    let open = pos;
    let mut depth = 0usize;
    while pos < bytes.len() {
        match bytes[pos] {
            b'\\' => {
                pos += 2;
                continue;
            }
            b'{' => depth += 1,
            b'}' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return Some((open, pos + 1));
                }
            }
            _ => {}
        }
        pos += 1;
    }
    Some((open, bytes.len()))
}

fn parse_env_arg(bytes: &[u8], after_cmd: usize) -> Option<(&str, usize)> {
    let pos = skip_ws(bytes, after_cmd);
    if pos >= bytes.len() || bytes[pos] != b'{' {
        return None;
    }
    let mut end = pos + 1;
    while end < bytes.len() && bytes[end] != b'}' {
        end += 1;
    }
    if end < bytes.len() && bytes[end] == b'}' {
        let name = std::str::from_utf8(&bytes[pos + 1..end]).ok()?;
        Some((name.trim(), end + 1))
    } else {
        None
    }
}

fn scan_inline_delimited(bytes: &[u8], start: usize) -> usize {
    if start >= bytes.len() {
        return start;
    }
    let delim = bytes[start];
    if delim == b'{' {
        if let Some((_, end)) = skip_brace_arg_on_line(bytes, start) {
            return end;
        }
        return bytes.len();
    }
    let mut pos = start + 1;
    while pos < bytes.len() {
        if bytes[pos] == delim {
            return pos + 1;
        }
        pos += 1;
    }
    bytes.len()
}

pub fn scan_line(line: &str, state: &mut ScanState) -> LineScan {
    let bytes = line.as_bytes();
    let mut protected = Vec::new();
    let mut comment_start = None;

    if let Some(ref env_name) = state.verbatim_env {
        let needle = format!("\\end{{{}}}", env_name);
        if let Some(pos) = line.find(&needle) {
            let end_pos = pos + needle.len();
            protected.push(ByteRange { start: 0, end: end_pos });
            state.verbatim_env = None;
            return scan_remainder(line, end_pos, state, protected);
        } else {
            protected.push(ByteRange {
                start: 0,
                end: bytes.len(),
            });
            return LineScan {
                comment_start: None,
                protected,
                whole_line_verbatim: true,
            };
        }
    }

    let res = scan_remainder(line, 0, state, protected);
    if res.comment_start.is_some() {
        comment_start = res.comment_start;
    }
    LineScan {
        comment_start,
        protected: res.protected,
        whole_line_verbatim: res.whole_line_verbatim,
    }
}

fn scan_remainder(
    line: &str,
    start_at: usize,
    state: &mut ScanState,
    mut protected: Vec<ByteRange>,
) -> LineScan {
    let bytes = line.as_bytes();
    let mut i = start_at;
    let mut comment_start = None;

    while i < bytes.len() {
        if state.protected_brace_depth > 0 {
            let seg_start = i;
            while i < bytes.len() && state.protected_brace_depth > 0 {
                match bytes[i] {
                    b'\\' => {
                        i = (i + 2).min(bytes.len());
                        continue;
                    }
                    b'{' => state.protected_brace_depth += 1,
                    b'}' => state.protected_brace_depth -= 1,
                    _ => {}
                }
                i += 1;
            }
            protected.push(ByteRange {
                start: seg_start,
                end: i,
            });
            continue;
        }

        if state.awaiting_protected_group {
            let next = skip_ws(bytes, i);
            if next >= bytes.len() {
                break;
            }
            if bytes[next] == b'[' {
                let end = skip_optional_bracket_arg(bytes, next);
                protected.push(ByteRange { start: next, end });
                i = end;
                continue;
            }
            if bytes[next] == b'{' {
                state.awaiting_protected_group = false;
                state.protected_brace_depth = 1;
                protected.push(ByteRange {
                    start: next,
                    end: next + 1,
                });
                i = next + 1;
                continue;
            }
            state.awaiting_protected_group = false;
        }

        if state.awaiting_foreach_group {
            let next = skip_ws(bytes, i);
            if next < bytes.len() && bytes[next] == b'{' {
                state.awaiting_foreach_group = false;
                state.protected_brace_depth = 1;
                protected.push(ByteRange {
                    start: next,
                    end: next + 1,
                });
                i = next + 1;
                continue;
            }
            if next < bytes.len() {
                state.awaiting_foreach_group = false;
            }
        }

        if state.awaiting_foreach_in {
            if i + 2 <= bytes.len()
                && &bytes[i..i + 2] == b"in"
                && (i == 0 || !bytes[i - 1].is_ascii_alphanumeric())
                && (i + 2 == bytes.len() || !bytes[i + 2].is_ascii_alphanumeric())
            {
                state.awaiting_foreach_in = false;
                state.awaiting_foreach_group = true;
                i += 2;
                continue;
            }
        }

        match bytes[i] {
            b'%' => {
                comment_start = Some(i);
                protected.push(ByteRange {
                    start: i,
                    end: bytes.len(),
                });
                break;
            }
            b'\\' => {
                let (name, mut after) = read_command_name(bytes, i);
                if name == "verb" {
                    if after < bytes.len() && bytes[after] == b'*' {
                        after += 1;
                    }
                    let end = if after < bytes.len() {
                        let delim = bytes[after];
                        let mut pos = after + 1;
                        while pos < bytes.len() && bytes[pos] != delim {
                            pos += 1;
                        }
                        if pos < bytes.len() {
                            pos + 1
                        } else {
                            bytes.len()
                        }
                    } else {
                        bytes.len()
                    };
                    protected.push(ByteRange { start: i, end });
                    i = end;
                    continue;
                }
                if name == "lstinline" {
                    let after_opt = skip_optional_bracket_arg(bytes, after);
                    let pos = skip_ws(bytes, after_opt);
                    let end = scan_inline_delimited(bytes, pos);
                    protected.push(ByteRange { start: i, end });
                    i = end;
                    continue;
                }
                if name == "mintinline" {
                    let after_opt = skip_optional_bracket_arg(bytes, after);
                    let after_lang = if let Some((_, end)) = skip_brace_arg_on_line(bytes, after_opt)
                    {
                        end
                    } else {
                        after_opt
                    };
                    let pos = skip_ws(bytes, after_lang);
                    let end = scan_inline_delimited(bytes, pos);
                    protected.push(ByteRange { start: i, end });
                    i = end;
                    continue;
                }
                if name == "begin" {
                    if let Some((env, end)) = parse_env_arg(bytes, after) {
                        if is_verbatim_env(env) {
                            state.verbatim_env = Some(env.to_string());
                            let needle = format!("\\end{{{}}}", env);
                            if let Some(rel_end) = line[end..].find(&needle) {
                                let close_end = end + rel_end + needle.len();
                                protected.push(ByteRange {
                                    start: i,
                                    end: close_end,
                                });
                                state.verbatim_env = None;
                                i = close_end;
                                continue;
                            } else {
                                protected.push(ByteRange {
                                    start: i,
                                    end: bytes.len(),
                                });
                                break;
                            }
                        }
                        i = end;
                        continue;
                    }
                }
                if name == "foreach" {
                    state.awaiting_foreach_in = true;
                    i = after;
                    continue;
                }
                if is_protected_single_arg_cmd(name) {
                    if after < bytes.len() && bytes[after] == b'*' {
                        after += 1;
                    }
                    let mut pos = after;
                    while skip_ws(bytes, pos) < bytes.len() && bytes[skip_ws(bytes, pos)] == b'[' {
                        pos = skip_optional_bracket_arg(bytes, pos);
                    }
                    let next = skip_ws(bytes, pos);
                    if next < bytes.len() && bytes[next] == b'{' {
                        state.protected_brace_depth = 1;
                        protected.push(ByteRange {
                            start: i,
                            end: next + 1,
                        });
                        i = next + 1;
                        continue;
                    } else if next >= bytes.len() {
                        state.awaiting_protected_group = true;
                        i = bytes.len();
                        continue;
                    }
                    i = after;
                    continue;
                }
                i = after;
            }
            _ => {
                i += 1;
            }
        }
    }

    add_bare_url_and_path_ranges(line, comment_start.unwrap_or(bytes.len()), &mut protected);

    LineScan {
        comment_start,
        protected,
        whole_line_verbatim: false,
    }
}

fn add_bare_url_and_path_ranges(line: &str, limit: usize, protected: &mut Vec<ByteRange>) {
    let bytes = line.as_bytes();
    let mut i = 0;
    while i < limit {
        while i < limit && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let start = i;
        while i < limit && !bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if start < i {
            let tok = &line[start..i];
            if tok.contains("://") || tok.contains('/') {
                protected.push(ByteRange { start, end: i });
            }
        }
    }
    protected.sort_by_key(|r| (r.start, r.end));
}

pub fn is_protected(ranges: &[ByteRange], pos: usize) -> bool {
    ranges.iter().any(|r| pos >= r.start && pos < r.end)
}

pub fn span_is_protected(ranges: &[ByteRange], start: usize, end: usize) -> bool {
    ranges.iter().any(|r| start < r.end && end > r.start)
}
