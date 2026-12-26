use std::collections::HashSet;
use std::path::{Path, PathBuf};

use super::check::resolve_tex_input;
use super::lexer::{is_verbatim_env, read_command_name};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FileWordCount {
    pub file: PathBuf,
    pub body: usize,
    pub headings: usize,
    pub captions: usize,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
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
    if matches!(
        name,
        "equation"
            | "equation*"
            | "align"
            | "align*"
            | "gather"
            | "gather*"
            | "multline"
            | "multline*"
            | "flalign"
            | "flalign*"
            | "alignat"
            | "alignat*"
            | "eqnarray"
            | "eqnarray*"
            | "math"
            | "displaymath"
            | "subequations"
    ) {
        return EnvKind::Math;
    }
    if matches!(
        name,
        "figure"
            | "figure*"
            | "subfigure"
            | "table"
            | "table*"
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
            | "url"
            | "nolinkurl"
            | "path"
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
            | "renewcommand"
            | "newcommand"
            | "providecommand"
            | "DeclareMathOperator"
    )
}

fn is_skip_first_keep_second_cmd(name: &str) -> bool {
    matches!(name, "href" | "textcolor" | "colorbox")
}

fn is_skip_two_keep_third_cmd(name: &str) -> bool {
    matches!(name, "multicolumn" | "multirow")
}

fn skip_ws(bytes: &[u8], mut i: usize) -> usize {
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    i
}

fn skip_bracket_group(bytes: &[u8], i: usize) -> usize {
    let mut pos = skip_ws(bytes, i);
    if pos >= bytes.len() || bytes[pos] != b'[' {
        return i;
    }
    let mut depth = 0usize;
    while pos < bytes.len() {
        match bytes[pos] {
            b'\\' => {
                pos = (pos + 2).min(bytes.len());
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

fn skip_brace_group(bytes: &[u8], i: usize) -> usize {
    let mut pos = skip_ws(bytes, i);
    if pos >= bytes.len() || bytes[pos] != b'{' {
        return i;
    }
    let mut depth = 0usize;
    while pos < bytes.len() {
        match bytes[pos] {
            b'\\' => {
                pos = (pos + 2).min(bytes.len());
                continue;
            }
            b'{' => depth += 1,
            b'}' => {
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

fn read_brace_content(text: &str, i: usize) -> Option<(&str, usize)> {
    let bytes = text.as_bytes();
    let pos = skip_ws(bytes, i);
    if pos >= bytes.len() || bytes[pos] != b'{' {
        return None;
    }
    let start = pos + 1;
    let mut p = start;
    let mut depth = 1usize;
    while p < bytes.len() {
        match bytes[p] {
            b'\\' => {
                p = (p + 2).min(bytes.len());
                continue;
            }
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    return Some((&text[start..p], p + 1));
                }
            }
            _ => {}
        }
        p += 1;
    }
    None
}

fn skip_to_eol(bytes: &[u8], mut i: usize) -> usize {
    while i < bytes.len() && bytes[i] != b'\n' {
        i += 1;
    }
    i
}

fn skip_inline_delimited(bytes: &[u8], start: usize) -> usize {
    if start >= bytes.len() {
        return start;
    }
    let delim = bytes[start];
    if delim == b'{' {
        return skip_brace_group(bytes, start);
    }
    let mut p = start + 1;
    while p < bytes.len() && bytes[p] != delim && bytes[p] != b'\n' {
        p += 1;
    }
    if p < bytes.len() && bytes[p] == delim {
        p + 1
    } else {
        p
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
                if name == "begin" {
                    if let Some((env, end)) = read_brace_content(text, after) {
                        if env.trim() == "document" {
                            return Some(end);
                        }
                        i = end;
                        continue;
                    }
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
                } else if name == "end" {
                    if let Some((env, end)) = read_brace_content(text, after) {
                        if env.trim() == env_name {
                            depth -= 1;
                            if depth == 0 {
                                return end;
                            }
                        }
                        i = end;
                        continue;
                    }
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
    let mut body = 0usize;
    let mut headings = 0usize;
    let mut captions = 0usize;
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
                in_word = false;
                let (name, mut after) = read_command_name(bytes, i);
                if name == "(" {
                    i = skip_paren_or_bracket_math(bytes, after, b')');
                    continue;
                }
                if name == "[" {
                    i = skip_paren_or_bracket_math(bytes, after, b']');
                    continue;
                }
                if name == "verb" {
                    if after < bytes.len() && bytes[after] == b'*' {
                        after += 1;
                    }
                    i = skip_inline_delimited(bytes, after);
                    continue;
                }
                if name == "lstinline" {
                    let p = skip_ws(bytes, skip_bracket_group(bytes, after));
                    i = skip_inline_delimited(bytes, p);
                    continue;
                }
                if name == "mintinline" {
                    let p = skip_bracket_group(bytes, after);
                    let p = skip_brace_group(bytes, p);
                    i = skip_inline_delimited(bytes, skip_ws(bytes, p));
                    continue;
                }
                if name == "begin" {
                    if let Some((env, end)) = read_brace_content(text, after) {
                        let env_trimmed = env.trim();
                        let after_opt = skip_bracket_group(bytes, end);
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
                    let mut p = after;
                    while skip_ws(bytes, p) < bytes.len() && bytes[skip_ws(bytes, p)] == b'[' {
                        p = skip_bracket_group(bytes, p);
                    }
                    i = skip_brace_group(bytes, p);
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
                    if !in_word {
                        match active_bucket {
                            Bucket::Body => body += 1,
                            Bucket::Heading => headings += 1,
                            Bucket::Caption => captions += 1,
                            Bucket::Skip => {}
                        }
                        in_word = true;
                    }
                } else if in_word && (ch == '-' || ch == '\'' || ch == '\u{2019}') {
                    let next_alnum = text[next_i..]
                        .chars()
                        .next()
                        .map(|c| c.is_alphanumeric())
                        .unwrap_or(false);
                    if !next_alnum {
                        in_word = false;
                    }
                } else {
                    in_word = false;
                }
                i = next_i;
            }
        }
    }

    SingleFileCount {
        counts: FileWordCount {
            file: file.to_path_buf(),
            body,
            headings,
            captions,
        },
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
