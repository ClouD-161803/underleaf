use std::collections::HashSet;
use std::path::{Path, PathBuf};

use serde::Serialize;

use super::check::resolve_tex_input;
use crate::build::end_of_false;
use super::lexer::{self, inline_verbatim, is_math_env, is_verbatim_env, read_command_name};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct FileWordCount {
    pub file: PathBuf,
    pub body: usize,
    pub headings: usize,
    pub captions: usize,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct WordCount {
    pub body: usize,
    pub headings: usize,
    pub captions: usize,
    pub files: Vec<FileWordCount>,
}

impl WordCount {
    pub fn total(&self) -> usize {
        self.body + self.headings + self.captions
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Bucket {
    Body,
    Heading,
    Caption,
    Skip,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EnvKind {
    Normal,
    Float,
    Math,
    Skip,
}

fn classify_env(name: &str) -> EnvKind {
    if is_verbatim_env(name)
        || matches!(
            name,
            "tikzpicture"
                | "pgfpicture"
                | "thebibliography"
                | "tabular"
                | "tabular*"
                | "tabularx"
                | "tabulary"
                | "array"
        )
    {
        return EnvKind::Skip;
    }
    if is_math_env(name) {
        return EnvKind::Math;
    }
    if matches!(
        name,
        "figure"
            | "figure*"
            | "subfigure"
            | "table"
            | "table*"
            | "wrapfigure"
            | "wraptable"
            | "algorithm"
            | "algorithm*"
            | "algorithmic"
    ) {
        return EnvKind::Float;
    }
    EnvKind::Normal
}

fn is_heading_cmd(name: &str) -> bool {
    matches!(
        name,
        "title"
            | "part"
            | "chapter"
            | "section"
            | "subsection"
            | "subsubsection"
            | "paragraph"
            | "subparagraph"
    )
}

fn is_caption_cmd(name: &str) -> bool {
    matches!(name, "caption" | "subcaption")
}

fn is_skip_one_arg_cmd(name: &str) -> bool {
    matches!(
        name,
        "label"
            | "ref"
            | "eqref"
            | "cref"
            | "Cref"
            | "pageref"
            | "cpageref"
            | "Cpageref"
            | "vref"
            | "fref"
            | "autoref"
            | "nameref"
            | "subref"
            | "thref"
            | "Ref"
            | "cite"
            | "citep"
            | "citet"
            | "citealp"
            | "citealt"
            | "citeauthor"
            | "citeyear"
            | "citeyearpar"
            | "citenum"
            | "citetext"
            | "parencite"
            | "textcite"
            | "autocite"
            | "footcite"
            | "fullcite"
            | "nocite"
            | "supercite"
            | "smartcite"
            | "Cite"
            | "Citep"
            | "Citet"
            | "Parencite"
            | "Textcite"
            | "Autocite"
            | "citeA"
            | "citeNP"
            | "citeyearNP"
            | "shortcite"
            | "onlinecite"
            | "includegraphics"
            | "bibliographystyle"
            | "bibliography"
            | "addbibresource"
            | "externaldocument"
            | "index"
            | "glossary"
            | "hypersetup"
            | "captionsetup"
            | "vspace"
            | "hspace"
            | "color"
            | "pagecolor"
            | "phantom"
            | "hphantom"
            | "vphantom"
            | "thispagestyle"
            | "pagestyle"
            | "pagenumbering"
            | "counterwithin"
            | "stepcounter"
            | "refstepcounter"
            | "selectlanguage"
            | "hyphenation"
            | "lstinputlisting"
            | "usepackage"
            | "documentclass"
    )
}

fn is_skip_two_args_cmd(name: &str) -> bool {
    matches!(
        name,
        "setlength"
            | "addtolength"
            | "setcounter"
            | "addtocounter"
            | "definecolor"
            | "newtheorem"
            | "crefrange"
            | "Crefrange"
            | "cpagerefrange"
            | "vrefrange"
            | "fontsize"
            | "renewcommand"
            | "newcommand"
            | "providecommand"
            | "DeclareMathOperator"
    )
}

fn is_skip_first_keep_second_cmd(name: &str) -> bool {
    matches!(name, "textcolor" | "colorbox" | "parbox" | "hypertarget" | "scalebox")
}

fn is_skip_two_keep_third_cmd(name: &str) -> bool {
    matches!(name, "multicolumn" | "multirow" | "resizebox")
}

fn takes_accent(name: &str) -> bool {
    matches!(
        name,
        "'" | "`" | "^" | "\"" | "~" | "=" | "." | "c" | "v" | "u" | "H" | "k" | "r" | "b" | "d" | "t"
    )
}

fn is_letter(name: &str) -> bool {
    matches!(
        name,
        "ss" | "SS" | "o" | "O" | "l" | "L" | "ae" | "AE" | "oe" | "OE" | "aa" | "AA" | "i" | "j" | "dh" | "DH" | "th"
            | "TH" | "dj" | "DJ" | "ng" | "NG"
    )
}

fn letter(text: &str, start: usize) -> Option<usize> {
    let bytes = text.as_bytes();
    let (name, after) = read_command_name(bytes, start);
    let base = if name.starts_with(|c: char| c.is_ascii_alphabetic()) { lexer::skip_ws(bytes, after) } else { after };
    if is_letter(name) {
        return Some(base);
    }
    if !takes_accent(name) {
        return None;
    }
    match bytes.get(base)? {
        b'{' => group(bytes, base, b'{', b'}').filter(|end| *end > base + 2),
        b'\\' => {
            let (name, end) = read_command_name(bytes, base);
            is_letter(name).then(|| lexer::skip_ws(bytes, end))
        }
        _ => text[base..].chars().next().filter(|c| c.is_alphabetic()).map(|c| base + c.len_utf8()),
    }
}

fn joins(text: &str, at: usize, ch: char) -> bool {
    let rest = &text[at + ch.len_utf8()..];
    match ch {
        '-' | '\'' | '\u{2019}' => rest.starts_with(|next: char| next.is_alphanumeric() || next == '\\'),
        '.' | ',' => {
            text[..at].ends_with(|last: char| last.is_ascii_digit())
                && rest.starts_with(|next: char| next.is_ascii_digit())
        }
        _ => false,
    }
}

fn braced_letter(text: &str, start: usize) -> Option<usize> {
    let bytes = text.as_bytes();
    let first = start + 1;
    let end = (bytes.get(first) == Some(&b'\\')).then(|| letter(text, first))??;
    (bytes.get(end) == Some(&b'}')).then_some(end + 1)
}

fn skip_ws(bytes: &[u8], mut i: usize) -> usize {
    while i < bytes.len() {
        match bytes[i] {
            b'%' => i = skip_to_eol(bytes, i),
            c if c.is_ascii_whitespace() => i += 1,
            _ => break,
        }
    }
    i
}

fn group(bytes: &[u8], i: usize, open: u8, close: u8) -> Option<usize> {
    let mut pos = skip_ws(bytes, i);
    if bytes.get(pos) != Some(&open) {
        return None;
    }
    let mut depth = 0usize;
    while pos < bytes.len() {
        match bytes[pos] {
            b'%' => {
                pos = skip_to_eol(bytes, pos);
                continue;
            }
            b'\\' => pos += 1,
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
    None
}

fn skip_bracket_group(bytes: &[u8], i: usize) -> usize {
    group(bytes, i, b'[', b']').unwrap_or(i)
}

fn skip_brace_group(bytes: &[u8], i: usize) -> usize {
    group(bytes, i, b'{', b'}').unwrap_or(i)
}

fn skip_brackets(bytes: &[u8], mut i: usize) -> usize {
    while let Some(end) = group(bytes, i, b'[', b']') {
        i = end;
    }
    i
}

fn skip_arguments(bytes: &[u8], mut i: usize, count: usize) -> usize {
    for _ in 0..count {
        let Some(end) = group(bytes, skip_brackets(bytes, i), b'{', b'}') else { break };
        i = end;
    }
    i
}

fn skip_link(bytes: &[u8], i: usize) -> usize {
    lexer::skip_group(bytes, lexer::skip_options(bytes, i), b'{', b'}').unwrap_or(i)
}

fn read_brace_content(text: &str, i: usize) -> Option<(&str, usize)> {
    let end = group(text.as_bytes(), i, b'{', b'}')?;
    Some((&text[skip_ws(text.as_bytes(), i) + 1..end - 1], end))
}

fn skip_to_eol(bytes: &[u8], i: usize) -> usize {
    bytes[i..].iter().position(|byte| *byte == b'\n').map_or(bytes.len(), |end| i + end)
}

fn hidden_arguments(env: &str) -> usize {
    match env {
        "minipage" | "multicols" | "adjustbox" => 1,
        "wrapfigure" | "wraptable" | "list" => 2,
        _ => 0,
    }
}

fn find_begin_document(text: &str) -> Option<usize> {
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' => i = skip_to_eol(bytes, i),
            b'\\' => {
                let (name, after) = read_command_name(bytes, i);
                if name == "begin"
                    && let Some((env, end)) = read_brace_content(text, after)
                {
                    if env.trim() == "document" {
                        return Some(end);
                    }
                    i = end;
                    continue;
                }
                i = after;
            }
            _ => i += 1,
        }
    }
    None
}

fn skip_env_body(text: &str, start: usize, env_name: &str, verbatim: bool) -> usize {
    let needle = format!("\\end{{{env_name}}}");
    if verbatim {
        return text[start..]
            .find(&needle)
            .map(|rel| start + rel + needle.len())
            .unwrap_or(text.len());
    }
    let bytes = text.as_bytes();
    let mut i = start;
    let mut depth = 1usize;
    while i < bytes.len() {
        match bytes[i] {
            b'%' => i = skip_to_eol(bytes, i),
            b'\\' => {
                let (name, after) = read_command_name(bytes, i);
                if name == "begin" {
                    if let Some((env, end)) = read_brace_content(text, after) {
                        if env.trim() == env_name {
                            depth += 1;
                        }
                        i = end;
                        continue;
                    }
                } else if name == "end"
                    && let Some((env, end)) = read_brace_content(text, after)
                {
                    if env.trim() == env_name {
                        depth -= 1;
                        if depth == 0 {
                            return end;
                        }
                    }
                    i = end;
                    continue;
                }
                i = after;
            }
            _ => i += 1,
        }
    }
    text.len()
}

fn skip_dollar_math(bytes: &[u8], start: usize, double: bool) -> usize {
    let mut i = start;
    while i < bytes.len() {
        match bytes[i] {
            b'%' => i = skip_to_eol(bytes, i),
            b'\\' => {
                i = (i + 2).min(bytes.len());
            }
            b'$' => {
                if double {
                    if i + 1 < bytes.len() && bytes[i + 1] == b'$' {
                        return i + 2;
                    }
                    i += 1;
                } else {
                    return i + 1;
                }
            }
            _ => i += 1,
        }
    }
    bytes.len()
}

fn skip_paren_or_bracket_math(bytes: &[u8], start: usize, close: u8) -> usize {
    let mut i = start;
    while i < bytes.len() {
        match bytes[i] {
            b'%' => i = skip_to_eol(bytes, i),
            b'\\' => {
                if i + 1 < bytes.len() && bytes[i + 1] == close {
                    return i + 2;
                }
                i = (i + 2).min(bytes.len());
            }
            _ => i += 1,
        }
    }
    bytes.len()
}

struct SingleFileCount {
    counts: FileWordCount,
    inputs: Vec<String>,
}

fn count_single_text(file: &Path, text: &str, check_preamble: bool) -> SingleFileCount {
    let start_pos = if check_preamble {
        find_begin_document(text).unwrap_or(0)
    } else {
        0
    };

    let bytes = text.as_bytes();
    let mut i = start_pos;
    let mut counts = FileWordCount { file: file.to_path_buf(), ..Default::default() };
    let mut count = |bucket: Bucket, in_word: &mut bool| {
        if !*in_word {
            match bucket {
                Bucket::Body => counts.body += 1,
                Bucket::Heading => counts.headings += 1,
                Bucket::Caption => counts.captions += 1,
                Bucket::Skip => {}
            }
        }
        *in_word = true;
    };
    let mut inputs = Vec::new();

    let mut brace_stack: Vec<Bucket> = Vec::new();
    let mut float_depth = 0usize;
    let mut pending_bucket: Option<Bucket> = None;
    let mut in_word = false;

    while i < bytes.len() {
        let active_bucket = if let Some(&top) = brace_stack.last() {
            top
        } else if float_depth > 0 {
            Bucket::Skip
        } else {
            Bucket::Body
        };

        match bytes[i] {
            b'%' => {
                in_word = false;
                i = skip_to_eol(bytes, i);
                continue;
            }
            b'$' => {
                in_word = false;
                if i + 1 < bytes.len() && bytes[i + 1] == b'$' {
                    i = skip_dollar_math(bytes, i + 2, true);
                } else {
                    i = skip_dollar_math(bytes, i + 1, false);
                }
                continue;
            }
            b'{' => {
                if active_bucket != Bucket::Skip
                    && pending_bucket.is_none()
                    && let Some(end) = braced_letter(text, i)
                {
                    count(active_bucket, &mut in_word);
                    i = end;
                    continue;
                }
                in_word = false;
                let next_bucket = pending_bucket.take().unwrap_or(active_bucket);
                brace_stack.push(next_bucket);
                i += 1;
                continue;
            }
            b'}' => {
                in_word = false;
                brace_stack.pop();
                i += 1;
                continue;
            }
            b'\\' => {
                let (name, mut after) = read_command_name(bytes, i);
                if matches!(name, "-" | "/") {
                    i = after;
                    continue;
                }
                if active_bucket != Bucket::Skip
                    && let Some(end) = letter(text, i)
                {
                    count(active_bucket, &mut in_word);
                    i = end;
                    continue;
                }
                in_word = false;
                if name == "(" {
                    i = skip_paren_or_bracket_math(bytes, after, b')');
                    continue;
                }
                if name == "[" {
                    i = skip_paren_or_bracket_math(bytes, after, b']');
                    continue;
                }
                let line = &text[..skip_to_eol(bytes, after)];
                if let Some(end) = inline_verbatim(line, name, after) {
                    i = end;
                    continue;
                }
                if name == "begin" {
                    if let Some((env, end)) = read_brace_content(text, after) {
                        let env_trimmed = env.trim();
                        let after_opt = match hidden_arguments(env_trimmed) {
                            0 => skip_bracket_group(bytes, end),
                            arguments => skip_arguments(bytes, end, arguments),
                        };
                        match classify_env(env_trimmed) {
                            EnvKind::Skip => {
                                i = skip_env_body(
                                    text,
                                    after_opt,
                                    env_trimmed,
                                    is_verbatim_env(env_trimmed),
                                );
                            }
                            EnvKind::Math => {
                                i = skip_env_body(text, after_opt, env_trimmed, false);
                            }
                            EnvKind::Float => {
                                float_depth += 1;
                                i = after_opt;
                            }
                            EnvKind::Normal => {
                                i = after_opt;
                            }
                        }
                        continue;
                    }
                    i = after;
                    continue;
                }
                if name == "end" {
                    if let Some((env, end)) = read_brace_content(text, after) {
                        let env_trimmed = env.trim();
                        if env_trimmed == "document" {
                            break;
                        }
                        if classify_env(env_trimmed) == EnvKind::Float {
                            float_depth = float_depth.saturating_sub(1);
                        }
                        i = end;
                        continue;
                    }
                    i = after;
                    continue;
                }
                if name == "input" || name == "include" {
                    if let Some((target, end)) = read_brace_content(text, after) {
                        if active_bucket != Bucket::Skip {
                            let t = target.trim();
                            if !t.is_empty() && !t.contains('#') {
                                inputs.push(t.to_string());
                            }
                        }
                        i = end;
                        continue;
                    }
                    i = after;
                    continue;
                }
                if name == "iffalse" {
                    i = end_of_false(text, after).unwrap_or(after);
                    continue;
                }
                if matches!(name, "url" | "nolinkurl" | "path" | "href") {
                    i = skip_link(line.as_bytes(), after + usize::from(bytes.get(after) == Some(&b'*')));
                    continue;
                }
                if name.ends_with("cites") {
                    i = skip_arguments(bytes, after, usize::MAX);
                    continue;
                }
                if is_heading_cmd(name) {
                    if after < bytes.len() && bytes[after] == b'*' {
                        after += 1;
                    }
                    let p = skip_bracket_group(bytes, after);
                    pending_bucket = Some(Bucket::Heading);
                    i = p;
                    continue;
                }
                if is_caption_cmd(name) {
                    if after < bytes.len() && bytes[after] == b'*' {
                        after += 1;
                    }
                    let p = skip_bracket_group(bytes, after);
                    pending_bucket = Some(Bucket::Caption);
                    i = p;
                    continue;
                }
                if is_skip_one_arg_cmd(name) {
                    if after < bytes.len() && bytes[after] == b'*' {
                        after += 1;
                    }
                    i = skip_brace_group(bytes, skip_brackets(bytes, after));
                    continue;
                }
                if is_skip_two_args_cmd(name) {
                    if after < bytes.len() && bytes[after] == b'*' {
                        after += 1;
                    }
                    let p = skip_brace_group(bytes, after);
                    let p = skip_bracket_group(bytes, p);
                    let p = skip_bracket_group(bytes, p);
                    i = skip_brace_group(bytes, p);
                    continue;
                }
                if is_skip_first_keep_second_cmd(name) {
                    let p = skip_bracket_group(bytes, after);
                    i = skip_brace_group(bytes, p);
                    continue;
                }
                if is_skip_two_keep_third_cmd(name) {
                    let p = skip_brace_group(bytes, after);
                    i = skip_brace_group(bytes, p);
                    continue;
                }
                if name == "hyperref" || name == "item" {
                    i = skip_bracket_group(bytes, after);
                    continue;
                }
                i = after;
                continue;
            }
            _ => {
                let ch = text[i..].chars().next().unwrap();
                let next_i = i + ch.len_utf8();
                if active_bucket == Bucket::Skip {
                    in_word = false;
                    i = next_i;
                    continue;
                }
                if ch.is_alphanumeric() {
                    count(active_bucket, &mut in_word);
                } else {
                    in_word = in_word && joins(text, i, ch);
                }
                i = next_i;
            }
        }
    }

    SingleFileCount {
        counts,
        inputs,
    }
}

pub fn count_words_str(text: &str) -> WordCount {
    let res = count_single_text(Path::new(""), text, true);
    WordCount {
        body: res.counts.body,
        headings: res.counts.headings,
        captions: res.counts.captions,
        files: vec![res.counts],
    }
}

pub fn count_words(root: &Path) -> std::io::Result<WordCount> {
    let root_dir = root.parent().unwrap_or_else(|| Path::new("."));
    let mut visited: HashSet<PathBuf> = HashSet::new();
    let mut total = WordCount::default();

    fn walk(
        path: &Path,
        root_dir: &Path,
        is_root: bool,
        visited: &mut HashSet<PathBuf>,
        total: &mut WordCount,
    ) -> std::io::Result<()> {
        let canon = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        if !visited.insert(canon) {
            return Ok(());
        }
        let text = std::fs::read_to_string(path)?;
        let res = count_single_text(path, &text, is_root);
        total.body += res.counts.body;
        total.headings += res.counts.headings;
        total.captions += res.counts.captions;
        total.files.push(res.counts);

        let current_dir = path.parent().unwrap_or(root_dir);
        for spec in res.inputs {
            if let Some(child) = resolve_tex_input(root_dir, current_dir, &spec) {
                let _ = walk(&child, root_dir, false, visited, total);
            }
        }
        Ok(())
    }

    walk(root, root_dir, true, &mut visited, &mut total)?;
    Ok(total)
}
