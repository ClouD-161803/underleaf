use std::collections::BTreeSet;

use super::lexer::{LineScan, ScanState, read_command_name, scan_line, split_lines_with_endings};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FixResult {
    pub text: String,
    pub fixes: usize,
}

const BLANK: [char; 2] = [' ', '\t'];

fn is_tied(name: &str) -> bool {
    matches!(
        name,
        "ref" | "eqref" | "pageref" | "vref" | "fref" | "cite" | "citep" | "parencite" | "citeyearpar"
    )
}

fn prints_nothing(name: &str) -> bool {
    matches!(
        name,
        "begin"
            | "end"
            | "item"
            | "label"
            | "part"
            | "chapter"
            | "section"
            | "subsection"
            | "subsubsection"
            | "paragraph"
            | "subparagraph"
            | "title"
            | "author"
            | "date"
            | "caption"
            | "input"
            | "include"
            | "index"
            | "hspace"
            | "vspace"
            | "setlength"
            | "addtolength"
            | "setcounter"
            | "addtocounter"
            | "footnotetext"
            | "usepackage"
            | "documentclass"
            | "color"
            | "fontsize"
            | "pagestyle"
            | "thispagestyle"
            | "hypersetup"
    )
}

fn escaped(before: &str) -> bool {
    before.bytes().rev().take_while(|byte| *byte == b'\\').count() % 2 == 1
}

fn last_command(before: &str) -> Option<&str> {
    let letters = before.trim_end_matches(|c: char| c.is_ascii_alphabetic());
    if letters.len() < before.len() {
        return escaped(letters).then(|| &before[letters.len()..]);
    }
    let (at, _) = before.char_indices().next_back()?;
    escaped(&before[..at]).then(|| &before[at..])
}

fn command_of_groups(before: &str) -> Option<&str> {
    let mut rest = before;
    loop {
        let (open, close) = match rest.as_bytes().last()? {
            b'}' => ('{', '}'),
            b']' => ('[', ']'),
            _ => return last_command(rest.strip_suffix('*').unwrap_or(rest)),
        };
        let mut depth = 0usize;
        let start = rest.char_indices().rev().find(|(at, c)| {
            if (*c == open || *c == close) && !escaped(&rest[..*at]) {
                depth = if *c == close { depth + 1 } else { depth.saturating_sub(1) };
                return depth == 0;
            }
            false
        });
        rest = rest[..start?.0].trim_end_matches(BLANK);
    }
}

fn takes_tie(before: &str) -> bool {
    if last_command(before).is_some() {
        return false;
    }
    match before.chars().next_back() {
        None | Some('~' | '(' | '[' | ']' | '{' | '-' | '/' | '&' | '`' | '=' | '\\' | '!' | '?') => false,
        Some('.') => is_short_name(&before[..before.len() - 1]),
        Some('}') => !command_of_groups(before).is_some_and(prints_nothing),
        Some(_) => true,
    }
}

fn is_short_name(before: &str) -> bool {
    let rest = before.trim_end_matches(|c: char| c.is_ascii_alphabetic());
    let word = &before[rest.len()..];
    word.len() <= 4
        && word.starts_with(|c: char| c.is_ascii_uppercase())
        && word[1..].bytes().all(|byte| byte.is_ascii_lowercase())
        && !escaped(rest)
}

fn is_abbreviation(line: &str, i: usize) -> bool {
    let bytes = &line.as_bytes()[i..];
    let known = matches!(
        bytes,
        [b'e' | b'E', b'.', b'g', b'.', b' ' | b'\t', ..] | [b'i' | b'I', b'.', b'e', b'.', b' ' | b'\t', ..]
    );
    known && !line[..i].ends_with(|c: char| c.is_alphanumeric() || c == '\\' || c == '.')
}

fn is_dots(line: &str, i: usize) -> bool {
    let Some(rest) = line[i..].strip_prefix("...") else { return false };
    let before = &line[..i];
    let in_list = before.ends_with(',') && rest.starts_with(',');
    !in_list && !before.ends_with(['.', '=']) && !rest.starts_with(|c: char| c == '.' || c.is_alphanumeric())
}

fn fix_line(line: &str, scan: &LineScan, text_follows: bool) -> (String, usize) {
    if scan.whole_line_verbatim {
        return (line.to_string(), 0);
    }
    let kept = line.trim_end_matches(BLANK);
    let mut fixes = usize::from(kept.len() < line.len());
    let bytes = kept.as_bytes();
    let mut out = String::with_capacity(kept.len() + 16);
    let mut i = 0;

    while let Some(c) = kept[i..].chars().next() {
        let next = i + c.len_utf8();
        if scan.is_protected(i, next) {
            out.push(c);
            i = next;
        } else if scan.in_math(i) {
            let after = if c == '\\' { read_command_name(bytes, i).1 } else { next };
            out.push_str(&kept[i..after]);
            i = after;
        } else if is_abbreviation(kept, i) && !scan.is_protected(i, i + 5) {
            out.push_str(&kept[i..i + 4]);
            out.push_str("\\ ");
            i += 4;
            i += kept[i..].len() - kept[i..].trim_start_matches(BLANK).len();
            fixes += 1;
        } else if is_dots(kept, i) && !scan.is_protected(i, i + 3) {
            i += 3;
            let spaced = if i == kept.len() { text_follows } else { kept[i..].starts_with(BLANK) };
            out.push_str(if spaced { "\\dots{}" } else { "\\dots" });
            fixes += 1;
        } else if c == '\\' {
            let (name, after) = read_command_name(bytes, i);
            let star = after + usize::from(bytes.get(after) == Some(&b'*'));
            if is_tied(name) && matches!(bytes.get(star), Some(b'{' | b'[')) && !scan.is_protected(i, star) {
                let before = out.trim_end_matches(BLANK).len();
                if before < out.len() && takes_tie(&out[..before]) {
                    out.truncate(before);
                    out.push('~');
                    fixes += 1;
                }
            }
            out.push_str(&kept[i..after]);
            i = after;
        } else {
            out.push(c);
            i = next;
        }
    }
    (out, fixes)
}

pub fn fix_lines(text: &str, allowed_lines: &BTreeSet<usize>) -> FixResult {
    let mut result = FixResult { text: String::with_capacity(text.len()), fixes: 0 };
    if allowed_lines.is_empty() {
        result.text.push_str(text);
        return result;
    }
    let lines = split_lines_with_endings(text);
    let mut state = ScanState::for_text(text);
    for (index, (body, ending)) in lines.iter().enumerate() {
        let scan = scan_line(body, &mut state);
        if allowed_lines.contains(&(index + 1)) {
            let text_follows = lines.get(index + 1).is_some_and(|(next, _)| !next.trim().is_empty());
            let (fixed, fixes) = fix_line(body, &scan, text_follows);
            result.text.push_str(&fixed);
            result.fixes += fixes;
        } else {
            result.text.push_str(body);
        }
        result.text.push_str(ending);
    }
    result
}

pub fn fix_all(text: &str) -> FixResult {
    fix_lines(text, &(1..=split_lines_with_endings(text).len()).collect())
}
