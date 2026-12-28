use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::{Path, PathBuf};

use serde::Serialize;

use super::accents;
use super::check::resolve_tex_input;
use crate::build::end_of_false;
use super::lexer::{self, inline_verbatim, is_math_env, is_verbatim_env, read_command_name, takes_many_keys};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct FileWordCount {
    pub file: PathBuf,
    pub body: usize,
    pub appendix: usize,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct WordCount {
    pub body: usize,
    pub appendix: usize,
    pub files: Vec<FileWordCount>,
}

impl WordCount {
    pub fn total(&self) -> usize {
        self.body + self.appendix
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Bucket {
    Count,
    Skip,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EnvKind {
    Normal,
    Float,
    Appendices,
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
    if matches!(name, "appendix" | "appendices" | "subappendices") {
        return EnvKind::Appendices;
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

fn is_unspelled_cmd(name: &str) -> bool {
    lexer::takes_key(name)
        || matches!(
            name,
            "texttt"
                | "ttt"
                | "code"
                | "thanks"
                | "email"
                | "ead"
                | "orcid"
                | "gls"
                | "Gls"
                | "glspl"
                | "Glspl"
                | "ac"
                | "acp"
                | "acs"
                | "acl"
                | "acf"
                | "acrshort"
                | "acrlong"
                | "acrfull"
                | "hyperlink"
                | "addcontentsline"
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

const PREAMBLE: &[&str] = &["\\documentclass", "\\usepackage", "\\RequirePackage"];

struct Source<'a> {
    text: &'a str,
    bytes: &'a [u8],
    ends: RefCell<HashMap<usize, Option<usize>>>,
}

fn letter(source: &Source, start: usize) -> Option<usize> {
    let bytes = source.bytes;
    let skip_empty = |end: usize| end + if bytes[end..].starts_with(b"{}") { 2 } else { 0 };
    let (name, after) = read_command_name(bytes, start);
    let base = if name.starts_with(|c: char| c.is_ascii_alphabetic()) { lexer::skip_ws(bytes, after) } else { after };
    if accents::letter(name).is_some() {
        return Some(skip_empty(base));
    }
    accents::accent(name)?;
    match bytes.get(base)? {
        b'{' => group(source, base, b'{', b'}').filter(|end| *end > base + 2),
        b'\\' => {
            let (name, end) = read_command_name(bytes, base);
            accents::letter(name).map(|_| skip_empty(lexer::skip_ws(bytes, end)))
        }
        _ => source.text[base..].chars().next().filter(|c| c.is_alphabetic()).map(|c| base + c.len_utf8()),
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

fn braced_letter(source: &Source, start: usize) -> Option<usize> {
    let bytes = source.bytes;
    let first = start + 1;
    let end = (bytes.get(first) == Some(&b'\\')).then(|| letter(source, first))??;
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

fn group(source: &Source, i: usize, open: u8, close: u8) -> Option<usize> {
    let bytes = source.bytes;
    let start = skip_ws(bytes, i);
    if bytes.get(start) != Some(&open) {
        return None;
    }
    let mut ends = source.ends.borrow_mut();
    if let Some(end) = ends.get(&start) {
        return *end;
    }
    let mut opened = Vec::new();
    let mut pos = start;
    while pos < bytes.len() {
        match bytes[pos] {
            b'%' => {
                pos = skip_to_eol(bytes, pos);
                continue;
            }
            b'\\' => pos += 1,
            c if c == open => opened.push(pos),
            c if c == close => {
                ends.extend(opened.pop().map(|at| (at, Some(pos + 1))));
                if opened.is_empty() {
                    return Some(pos + 1);
                }
            }
            _ => {}
        }
        pos += 1;
    }
    ends.extend(opened.into_iter().map(|at| (at, None)));
    None
}

fn skip_bracket_group(source: &Source, i: usize) -> usize {
    group(source, i, b'[', b']').unwrap_or(i)
}

fn skip_brace_group(source: &Source, i: usize) -> usize {
    group(source, i, b'{', b'}').unwrap_or(i)
}

fn skip_brackets(source: &Source, mut i: usize) -> usize {
    while let Some(end) = group(source, i, b'[', b']') {
        i = end;
    }
    i
}

fn skip_arguments(source: &Source, mut i: usize, count: usize) -> usize {
    for _ in 0..count {
        let Some(end) = group(source, skip_brackets(source, i), b'{', b'}') else { break };
        i = end;
    }
    i
}

fn skip_link(bytes: &[u8], i: usize) -> usize {
    let end = lexer::skip_group(bytes, lexer::skip_options(bytes, i), b'{', b'}');
    end.filter(|end| bytes[end - 1] == b'}').unwrap_or(i)
}

fn read_brace_content<'a>(source: &Source<'a>, i: usize) -> Option<(&'a str, usize)> {
    let end = group(source, i, b'{', b'}')?;
    Some((&source.text[skip_ws(source.bytes, i) + 1..end - 1], end))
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

fn find_begin_document(source: &Source) -> Option<usize> {
    let bytes = source.bytes;
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' => i = skip_to_eol(bytes, i),
            b'\\' => {
                let (name, after) = read_command_name(bytes, i);
                if name == "begin"
                    && let Some((env, end)) = read_brace_content(source, after)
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

fn skip_env_body(source: &Source, start: usize, env_name: &str, verbatim: bool) -> usize {
    let Source { text, bytes, .. } = *source;
    let needle = format!("\\end{{{env_name}}}");
    if verbatim {
        return text[start..]
            .find(&needle)
            .map(|rel| start + rel + needle.len())
            .unwrap_or(text.len());
    }
    let mut i = start;
    let mut depth = 1usize;
    while i < bytes.len() {
        match bytes[i] {
            b'%' => i = skip_to_eol(bytes, i),
            b'\\' => {
                let (name, after) = read_command_name(bytes, i);
                if name == "begin" {
                    if let Some((env, end)) = read_brace_content(source, after) {
                        if env.trim() == env_name {
                            depth += 1;
                        }
                        i = end;
                        continue;
                    }
                } else if name == "end"
                    && let Some((env, end)) = read_brace_content(source, after)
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

fn count_single_text(
    file: &Path,
    text: &str,
    check_preamble: bool,
    in_appendix: &mut bool,
    in_appendices_env: bool,
    on_input: &mut impl FnMut(&str, &mut bool, bool),
    mut places: Option<&mut Vec<Range<usize>>>,
) -> FileWordCount {
    let source = &Source { text, bytes: text.as_bytes(), ends: RefCell::default() };
    let start_pos = if check_preamble {
        find_begin_document(source).unwrap_or(0)
    } else {
        0
    };

    let bytes = text.as_bytes();
    let mut i = start_pos;
    let mut counts = FileWordCount { file: file.to_path_buf(), ..Default::default() };
    let spelling = places.is_some();
    let mut count = |in_word: &mut bool, in_appendix: bool, place: Range<usize>| {
        if let Some(places) = &mut places {
            match places.last_mut() {
                Some(word) if *in_word => word.end = place.end,
                _ => places.push(place),
            }
        }
        if !*in_word {
            if in_appendix {
                counts.appendix += 1;
            } else {
                counts.body += 1;
            }
        }
        *in_word = true;
    };
    let mut line_end = skip_to_eol(bytes, start_pos);
    let mut switches = HashMap::new();

    let mut brace_stack: Vec<Bucket> = Vec::new();
    let mut float_depth = 0usize;
    let mut appendices_depth = usize::from(in_appendices_env);
    let mut pending_bucket: Option<Bucket> = None;
    let mut in_word = false;

    while i < bytes.len() {
        let active_bucket = if let Some(&top) = brace_stack.last() {
            top
        } else if float_depth > 0 {
            Bucket::Skip
        } else {
            Bucket::Count
        };
        let appendix_here = *in_appendix || appendices_depth > 0;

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
                    && let Some(end) = braced_letter(source, i)
                {
                    count(&mut in_word, appendix_here, i..end);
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
                    && let Some(end) = letter(source, i)
                {
                    count(&mut in_word, appendix_here, i..end);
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
                if after > line_end {
                    line_end = skip_to_eol(bytes, after);
                }
                if let Some(end) = inline_verbatim(&text[..line_end], name, after) {
                    i = end;
                    continue;
                }
                if matches!(name, "appendix" | "appendices") {
                    if active_bucket != Bucket::Skip {
                        *in_appendix = true;
                    }
                    i = after;
                    continue;
                }
                if name == "begin" {
                    if let Some((env, end)) = read_brace_content(source, after) {
                        let env_trimmed = env.trim();
                        let after_opt = match hidden_arguments(env_trimmed) {
                            0 => skip_bracket_group(source, end),
                            arguments => skip_arguments(source, end, arguments),
                        };
                        match classify_env(env_trimmed) {
                            EnvKind::Skip => {
                                i = skip_env_body(
                                    source,
                                    after_opt,
                                    env_trimmed,
                                    is_verbatim_env(env_trimmed),
                                );
                            }
                            EnvKind::Math => {
                                i = skip_env_body(source, after_opt, env_trimmed, false);
                            }
                            EnvKind::Float => {
                                float_depth += 1;
                                i = after_opt;
                            }
                            EnvKind::Appendices => {
                                appendices_depth += 1;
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
                    if let Some((env, end)) = read_brace_content(source, after) {
                        let env_trimmed = env.trim();
                        if env_trimmed == "document" {
                            break;
                        }
                        match classify_env(env_trimmed) {
                            EnvKind::Float => {
                                float_depth = float_depth.saturating_sub(1);
                            }
                            EnvKind::Appendices => {
                                appendices_depth = appendices_depth.saturating_sub(1);
                            }
                            _ => {}
                        }
                        i = end;
                        continue;
                    }
                    i = after;
                    continue;
                }
                if matches!(name, "input" | "include" | "subfile" | "import" | "subimport") {
                    let found = match read_brace_content(source, after) {
                        Some((folder, end)) if name.ends_with("import") => read_brace_content(source, end)
                            .map(|(file, end)| (Path::new(folder.trim()).join(file.trim()).to_string_lossy().into_owned(), end)),
                        Some((target, end)) => Some((target.trim().to_string(), end)),
                        None if name == "input" => {
                            let from = skip_ws(bytes, after);
                            let word = text[from..].split(|c: char| c.is_whitespace() || "\\{}%".contains(c)).next();
                            word.filter(|word| !word.is_empty()).map(|word| (word.to_string(), from + word.len()))
                        }
                        None => None,
                    };
                    let Some((target, end)) = found else {
                        i = after;
                        continue;
                    };
                    if active_bucket != Bucket::Skip && !target.is_empty() && !target.contains('#') {
                        on_input(&target, in_appendix, appendices_depth > 0);
                    }
                    i = end;
                    continue;
                }
                if name == "iffalse" {
                    i = end_of_false(text, after, &mut switches).unwrap_or(after);
                    continue;
                }
                if matches!(name, "url" | "nolinkurl" | "path" | "href") {
                    let line = &bytes[..line_end.min(after + lexer::ARGUMENT)];
                    i = skip_link(line, after + usize::from(bytes.get(after) == Some(&b'*')));
                    continue;
                }
                if takes_many_keys(name) {
                    let star = after + usize::from(bytes.get(after) == Some(&b'*'));
                    i = skip_arguments(source, star, usize::MAX);
                    continue;
                }
                if spelling && is_unspelled_cmd(name) {
                    let star = after + usize::from(bytes.get(after) == Some(&b'*'));
                    i = skip_arguments(source, star, 1);
                    continue;
                }
                if is_heading_cmd(name) || is_caption_cmd(name) {
                    if after < bytes.len() && bytes[after] == b'*' {
                        after += 1;
                    }
                    let p = skip_bracket_group(source, after);
                    pending_bucket = Some(Bucket::Count);
                    i = p;
                    continue;
                }
                if is_skip_one_arg_cmd(name) {
                    if after < bytes.len() && bytes[after] == b'*' {
                        after += 1;
                    }
                    i = skip_brace_group(source, skip_brackets(source, after));
                    continue;
                }
                if is_skip_two_args_cmd(name) {
                    if after < bytes.len() && bytes[after] == b'*' {
                        after += 1;
                    }
                    let p = skip_brace_group(source, after);
                    let p = skip_bracket_group(source, p);
                    let p = skip_bracket_group(source, p);
                    i = skip_brace_group(source, p);
                    continue;
                }
                if is_skip_first_keep_second_cmd(name) {
                    let p = skip_bracket_group(source, after);
                    i = skip_brace_group(source, p);
                    continue;
                }
                if is_skip_two_keep_third_cmd(name) {
                    let p = skip_brace_group(source, after);
                    i = skip_brace_group(source, p);
                    continue;
                }
                if matches!(name, "hyperref" | "item" | "\\") {
                    i = skip_bracket_group(source, after + usize::from(bytes.get(after) == Some(&b'*')));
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
                    count(&mut in_word, appendix_here, i..next_i);
                } else {
                    in_word = in_word && joins(text, i, ch) && !(spelling && ch == '-');
                }
                i = next_i;
            }
        }
    }

    counts
}

pub fn count_words_str(text: &str) -> WordCount {
    let mut in_appendix = false;
    let counts = count_single_text(Path::new(""), text, true, &mut in_appendix, false, &mut |_, _, _| {}, None);
    WordCount {
        body: counts.body,
        appendix: counts.appendix,
        files: vec![counts],
    }
}

pub fn prose(text: &str) -> Vec<Range<usize>> {
    let source = &Source { text, bytes: text.as_bytes(), ends: RefCell::default() };
    let is_setup = |line: &str| PREAMBLE.iter().any(|command| line.trim_start().starts_with(command));
    if find_begin_document(source).is_none() && text.lines().any(is_setup) {
        return Vec::new();
    }
    let mut places = Vec::new();
    count_single_text(Path::new(""), text, true, &mut false, false, &mut |_, _, _| {}, Some(&mut places));
    places
}

pub fn with_accents(text: &str) -> String {
    let source = &Source { text, bytes: text.as_bytes(), ends: RefCell::default() };
    let (mut read, mut copied, mut i) = (String::new(), 0, 0);
    while let Some(next) = text[i..].find(['{', '\\']) {
        i += next;
        let end = if source.bytes[i] == b'{' { braced_letter(source, i) } else { letter(source, i) };
        if let Some(end) = end {
            read.push_str(&text[copied..i]);
            read.push_str(&accents::decode(&text[i..end]));
            (copied, i) = (end, end);
        } else {
            i = if source.bytes[i] == b'{' { i + 1 } else { read_command_name(source.bytes, i).1 };
        }
    }
    read + &text[copied..]
}

pub fn count_words(root: &Path) -> std::io::Result<WordCount> {
    let root_dir = root.parent().unwrap_or_else(|| Path::new("."));
    let mut visited: HashSet<PathBuf> = HashSet::new();
    let mut total = WordCount::default();
    let mut in_appendix = false;

    fn walk(
        path: &Path,
        root_dir: &Path,
        is_root: bool,
        in_appendix: &mut bool,
        in_appendices_env: bool,
        visited: &mut HashSet<PathBuf>,
        total: &mut WordCount,
    ) -> std::io::Result<()> {
        let canon = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        if !visited.insert(canon) {
            return Ok(());
        }
        let text = std::fs::read_to_string(path)?;
        let slot = total.files.len();
        total.files.push(FileWordCount { file: path.to_path_buf(), ..Default::default() });
        let current_dir = path.parent().unwrap_or(root_dir);
        let counts = count_single_text(
            path,
            &text,
            is_root,
            in_appendix,
            in_appendices_env,
            &mut |spec, in_appendix, in_appendices_env| {
                if let Some(child) = resolve_tex_input(root_dir, current_dir, spec) {
                    let _ = walk(&child, root_dir, false, in_appendix, in_appendices_env, visited, total);
                }
            },
            None,
        );
        total.body += counts.body;
        total.appendix += counts.appendix;
        total.files[slot] = counts;
        Ok(())
    }

    walk(root, root_dir, true, &mut in_appendix, false, &mut visited, &mut total)?;
    Ok(total)
}
