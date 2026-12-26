use std::collections::BTreeSet;

use super::lexer::{
    is_protected, read_command_name, scan_line, span_is_protected, split_lines_with_endings,
    ScanState,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FixResult {
    pub text: String,
    pub fixes: usize,
}

fn is_tied_ref_or_cite(name: &str) -> bool {
    matches!(
        name,
        "ref"
            | "eqref"
            | "pageref"
            | "vref"
            | "fref"
            | "cite"
            | "citep"
            | "parencite"
            | "autocite"
            | "citeyearpar"
            | "footcite"
    )
}

fn preceding_is_control_seq(out: &str) -> bool {
    let bytes = out.as_bytes();
    if bytes.is_empty() {
        return false;
    }
    let last = bytes.len() - 1;
    if bytes[last].is_ascii_alphabetic() {
        let mut p = last;
        while p > 0 && bytes[p - 1].is_ascii_alphabetic() {
            p -= 1;
        }
        if p > 0 && bytes[p - 1] == b'\\' {
            let mut bs = 0;
            let mut q = p - 1;
            loop {
                bs += 1;
                if q == 0 || bytes[q - 1] != b'\\' {
                    break;
                }
                q -= 1;
            }
            return bs % 2 == 1;
        }
        return false;
    }
    if last > 0 && bytes[last - 1] == b'\\' {
        let mut bs = 0;
        let mut q = last - 1;
        loop {
            bs += 1;
            if q == 0 || bytes[q - 1] != b'\\' {
                break;
            }
            q -= 1;
        }
        return bs % 2 == 1;
    }
    false
}

fn should_tie_after_spaces(before_spaces: &str) -> bool {
    if before_spaces.is_empty() {
        return false;
    }
    if preceding_is_control_seq(before_spaces) {
        return false;
    }
    let Some(ch) = before_spaces.chars().last() else {
        return false;
    };
    !matches!(
        ch,
        '~' | '(' | '[' | '{' | '-' | '/' | '&' | '`' | '\\'
    )
}

fn should_insert_tie_without_space(before: &str) -> bool {
    if before.is_empty() || preceding_is_control_seq(before) {
        return false;
    }
    let Some(ch) = before.chars().last() else {
        return false;
    };
    ch.is_alphanumeric()
}

fn match_abbrev(bytes: &[u8], i: usize) -> Option<usize> {
    if i + 5 > bytes.len() {
        return None;
    }
    let first = bytes[i];
    let ok = ((first == b'e' || first == b'E') && &bytes[i + 1..i + 4] == b".g.")
        || ((first == b'i' || first == b'I') && &bytes[i + 1..i + 4] == b".e.");
    if !ok {
        return None;
    }
    if bytes[i + 4] != b' ' {
        return None;
    }
    if i > 0 {
        let prev = bytes[i - 1];
        if prev.is_ascii_alphanumeric() || prev == b'\\' || prev == b'.' {
            return None;
        }
    }
    Some(i + 4)
}

fn fix_single_line(line: &str, scan: &super::lexer::LineScan) -> (String, usize) {
    if scan.whole_line_verbatim {
        return (line.to_string(), 0);
    }

    let mut fixes = 0usize;
    let effective_len = if scan.comment_start.is_none() {
        let trimmed = line.trim_end_matches(|c| c == ' ' || c == '\t');
        if trimmed.len() < line.len() {
            fixes += 1;
        }
        trimmed.len()
    } else {
        line.len()
    };

    let working = &line[..effective_len];
    let bytes = working.as_bytes();
    let mut out = String::with_capacity(working.len() + 16);
    let mut i = 0usize;

    while i < bytes.len() {
        if is_protected(&scan.protected, i) {
            let mut end = i + 1;
            while end < bytes.len() && is_protected(&scan.protected, end) {
                end += 1;
            }
            out.push_str(&working[i..end]);
            i = end;
            continue;
        }

        if let Some(space_pos) = match_abbrev(bytes, i) {
            if !span_is_protected(&scan.protected, i, space_pos + 1) {
                out.push_str(&working[i..space_pos]);
                out.push_str("\\ ");
                fixes += 1;
                i = space_pos + 1;
                while i < bytes.len() && bytes[i] == b' ' {
                    i += 1;
                }
                continue;
            }
        }

        if bytes[i] == b'.'
            && i + 3 <= bytes.len()
            && &bytes[i..i + 3] == b"..."
            && (i == 0 || bytes[i - 1] != b'.')
            && (i + 3 == bytes.len() || (bytes[i + 3] != b'.' && !bytes[i + 3].is_ascii_alphabetic()))
            && !span_is_protected(&scan.protected, i, i + 3)
            && !(i > 0 && bytes[i - 1] == b',' && i + 3 < bytes.len() && bytes[i + 3] == b',')
        {
            out.push_str("\\dots");
            fixes += 1;
            i += 3;
            continue;
        }

        if bytes[i] == b'\\' {
            let (name, after) = read_command_name(bytes, i);
            let mut cmd_end = after;
            if cmd_end < bytes.len() && bytes[cmd_end] == b'*' {
                cmd_end += 1;
            }
            let followed_by_arg = cmd_end < bytes.len()
                && (bytes[cmd_end] == b'{' || bytes[cmd_end] == b'[');
            if is_tied_ref_or_cite(name)
                && followed_by_arg
                && !span_is_protected(&scan.protected, i, cmd_end)
            {
                let trimmed = out.trim_end_matches(|c| c == ' ' || c == '\t');
                let had_spaces = trimmed.len() < out.len();
                if had_spaces {
                    if should_tie_after_spaces(trimmed) {
                        out.truncate(trimmed.len());
                        out.push('~');
                        fixes += 1;
                    }
                } else if should_insert_tie_without_space(&out) {
                    out.push('~');
                    fixes += 1;
                }
                out.push_str(&working[i..cmd_end]);
                i = cmd_end;
                continue;
            }
            out.push_str(&working[i..after]);
            i = after;
            continue;
        }

        let ch = working[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }

    (out, fixes)
}

pub fn fix_lines(text: &str, allowed_lines: &BTreeSet<usize>) -> FixResult {
    let lines = split_lines_with_endings(text);
    let mut state = ScanState::default();
    let mut out = String::with_capacity(text.len());
    let mut total_fixes = 0usize;

    for (idx, (body, eol)) in lines.iter().enumerate() {
        let line_no = idx + 1;
        let scan = scan_line(body, &mut state);
        if allowed_lines.contains(&line_no) {
            let (fixed, count) = fix_single_line(body, &scan);
            out.push_str(&fixed);
            out.push_str(eol);
            total_fixes += count;
        } else {
            out.push_str(body);
            out.push_str(eol);
        }
    }

    FixResult {
        text: out,
        fixes: total_fixes,
    }
}

pub fn fix_all(text: &str) -> FixResult {
    let line_count = split_lines_with_endings(text).len();
    let all: BTreeSet<usize> = (1..=line_count).collect();
    fix_lines(text, &all)
}
