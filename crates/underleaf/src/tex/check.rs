use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

use super::lexer::{is_verbatim_env, read_command_name, split_lines_with_endings};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FindingKind {
    Unbalanced,
    DuplicateLabel,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Finding {
    pub file: PathBuf,
    pub line: u32,
    pub start: u32,
    pub end: u32,
    pub kind: FindingKind,
    pub message: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyKind {
    Reference,
    Citation,
    Label,
}

#[derive(Clone, Debug)]
struct OpenBrace {
    line: u32,
    start: u32,
    end: u32,
}

#[derive(Clone, Debug)]
struct OpenEnv {
    name: String,
    line: u32,
    start: u32,
    end: u32,
}

#[derive(Clone, Debug)]
struct LabelOccurrence {
    file: PathBuf,
    line: u32,
    start: u32,
    end: u32,
    key: String,
}

struct FileScanResult {
    findings: Vec<Finding>,
    labels: Vec<LabelOccurrence>,
    inputs: Vec<String>,
}

pub fn utf16_col(line: &str, byte_idx: usize) -> u32 {
    let clamped = byte_idx.min(line.len());
    line[..clamped].chars().map(|c| c.len_utf16() as u32).sum()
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

fn parse_simple_brace_arg(line: &str, after_cmd: usize) -> Option<(&str, usize, usize, usize)> {
    let bytes = line.as_bytes();
    let pos = skip_ws(bytes, after_cmd);
    if pos >= bytes.len() || bytes[pos] != b'{' {
        return None;
    }
    let inner_start = pos + 1;
    let mut i = inner_start;
    let mut depth = 1usize;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => {
                i = (i + 2).min(bytes.len());
                continue;
            }
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    return Some((&line[inner_start..i], inner_start, i, i + 1));
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

fn scan_inline_delimited(bytes: &[u8], start: usize) -> usize {
    if start >= bytes.len() {
        return start;
    }
    let delim = bytes[start];
    if delim == b'{' {
        let mut i = start + 1;
        let mut depth = 1usize;
        while i < bytes.len() {
            match bytes[i] {
                b'\\' => {
                    i = (i + 2).min(bytes.len());
                    continue;
                }
                b'{' => depth += 1,
                b'}' => {
                    depth -= 1;
                    if depth == 0 {
                        return i + 1;
                    }
                }
                _ => {}
            }
            i += 1;
        }
        return bytes.len();
    }
    let mut i = start + 1;
    while i < bytes.len() {
        if bytes[i] == delim {
            return i + 1;
        }
        i += 1;
    }
    bytes.len()
}

fn is_url_like_cmd(name: &str) -> bool {
    matches!(name, "url" | "nolinkurl" | "path" | "href")
}

fn count_remaining_ends(lines: &[(&str, &str)]) -> HashMap<String, usize> {
    let mut counts: HashMap<String, usize> = HashMap::new();
    let mut verbatim_env: Option<String> = None;

    for (line, _) in lines {
        let bytes = line.as_bytes();
        let mut i = 0;
        if let Some(ref env) = verbatim_env {
            let needle = format!("\\end{{{env}}}");
            if let Some(pos) = line.find(&needle) {
                *counts.entry(env.clone()).or_insert(0) += 1;
                i = pos + needle.len();
                verbatim_env = None;
            } else {
                continue;
            }
        }
        while i < bytes.len() {
            match bytes[i] {
                b'%' => break,
                b'\\' => {
                    let (name, mut after) = read_command_name(bytes, i);
                    if name == "verb" {
                        if after < bytes.len() && bytes[after] == b'*' {
                            after += 1;
                        }
                        if after < bytes.len() {
                            let delim = bytes[after];
                            let mut p = after + 1;
                            while p < bytes.len() && bytes[p] != delim {
                                p += 1;
                            }
                            i = if p < bytes.len() { p + 1 } else { bytes.len() };
                        } else {
                            i = bytes.len();
                        }
                        continue;
                    }
                    if name == "lstinline" {
                        let p = skip_ws(bytes, skip_optional_bracket_arg(bytes, after));
                        i = scan_inline_delimited(bytes, p);
                        continue;
                    }
                    if name == "mintinline" {
                        let p = skip_optional_bracket_arg(bytes, after);
                        let p = parse_simple_brace_arg(line, p)
                            .map(|(_, _, _, end)| end)
                            .unwrap_or(p);
                        i = scan_inline_delimited(bytes, skip_ws(bytes, p));
                        continue;
                    }
                    if name == "begin" {
                        if let Some((env, _, _, end)) = parse_simple_brace_arg(line, after) {
                            let env = env.trim();
                            if is_verbatim_env(env) {
                                let needle = format!("\\end{{{env}}}");
                                if let Some(rel) = line[end..].find(&needle) {
                                    *counts.entry(env.to_string()).or_insert(0) += 1;
                                    i = end + rel + needle.len();
                                } else {
                                    verbatim_env = Some(env.to_string());
                                    break;
                                }
                                continue;
                            }
                            i = end;
                            continue;
                        }
                    }
                    if name == "end" {
                        if let Some((env, _, _, end)) = parse_simple_brace_arg(line, after) {
                            *counts.entry(env.trim().to_string()).or_insert(0) += 1;
                            i = end;
                            continue;
                        }
                    }
                    i = after;
                }
                _ => i += 1,
            }
        }
    }
    counts
}

fn scan_file_internal(file: &Path, text: &str) -> FileScanResult {
    let lines = split_lines_with_endings(text);
    let mut remaining_ends = count_remaining_ends(&lines);

    let mut findings = Vec::new();
    let mut labels = Vec::new();
    let mut inputs = Vec::new();
    let mut brace_stack: Vec<OpenBrace> = Vec::new();
    let mut env_stack: Vec<OpenEnv> = Vec::new();
    let mut verbatim_env: Option<String> = None;
    let mut ended_document = false;

    for (idx, (line, _)) in lines.iter().enumerate() {
        if ended_document {
            break;
        }
        let line_no = (idx + 1) as u32;
        let bytes = line.as_bytes();
        let mut i = 0usize;

        if let Some(ref env_name) = verbatim_env {
            let needle = format!("\\end{{{env_name}}}");
            if let Some(pos) = line.find(&needle) {
                let end_pos = pos + needle.len();
                if let Some(c) = remaining_ends.get_mut(env_name) {
                    *c = c.saturating_sub(1);
                }
                if let Some(top) = env_stack.last() {
                    if top.name == *env_name {
                        env_stack.pop();
                    }
                }
                verbatim_env = None;
                i = end_pos;
            } else {
                continue;
            }
        }

        while i < bytes.len() {
            match bytes[i] {
                b'%' => break,
                b'{' => {
                    let col = utf16_col(line, i);
                    brace_stack.push(OpenBrace {
                        line: line_no,
                        start: col,
                        end: col + 1,
                    });
                    i += 1;
                }
                b'}' => {
                    if brace_stack.pop().is_none() {
                        let col = utf16_col(line, i);
                        findings.push(Finding {
                            file: file.to_path_buf(),
                            line: line_no,
                            start: col,
                            end: col + 1,
                            kind: FindingKind::Unbalanced,
                            message: "Unmatched }".to_string(),
                        });
                    }
                    i += 1;
                }
                b'\\' => {
                    let (name, mut after) = read_command_name(bytes, i);
                    if name == "verb" {
                        if after < bytes.len() && bytes[after] == b'*' {
                            after += 1;
                        }
                        if after < bytes.len() {
                            let delim = bytes[after];
                            let mut p = after + 1;
                            while p < bytes.len() && bytes[p] != delim {
                                p += 1;
                            }
                            i = if p < bytes.len() { p + 1 } else { bytes.len() };
                        } else {
                            i = bytes.len();
                        }
                        continue;
                    }
                    if name == "lstinline" {
                        let p = skip_ws(bytes, skip_optional_bracket_arg(bytes, after));
                        i = scan_inline_delimited(bytes, p);
                        continue;
                    }
                    if name == "mintinline" {
                        let p = skip_optional_bracket_arg(bytes, after);
                        let p = parse_simple_brace_arg(line, p)
                            .map(|(_, _, _, end)| end)
                            .unwrap_or(p);
                        i = scan_inline_delimited(bytes, skip_ws(bytes, p));
                        continue;
                    }
                    if is_url_like_cmd(name) {
                        if after < bytes.len() && bytes[after] == b'*' {
                            after += 1;
                        }
                        let p = skip_optional_bracket_arg(bytes, after);
                        if let Some((_, _, _, end)) = parse_simple_brace_arg(line, p) {
                            i = end;
                            continue;
                        }
                        i = after;
                        continue;
                    }
                    if name == "begin" {
                        if let Some((env, _, _, end)) = parse_simple_brace_arg(line, after) {
                            let env_trimmed = env.trim();
                            if !env_trimmed.contains('#') {
                                let start_col = utf16_col(line, i);
                                let end_col = utf16_col(line, end);
                                env_stack.push(OpenEnv {
                                    name: env_trimmed.to_string(),
                                    line: line_no,
                                    start: start_col,
                                    end: end_col,
                                });
                                if is_verbatim_env(env_trimmed) {
                                    let needle = format!("\\end{{{env_trimmed}}}");
                                    if let Some(rel) = line[end..].find(&needle) {
                                        if let Some(c) = remaining_ends.get_mut(env_trimmed) {
                                            *c = c.saturating_sub(1);
                                        }
                                        env_stack.pop();
                                        i = end + rel + needle.len();
                                        continue;
                                    } else {
                                        verbatim_env = Some(env_trimmed.to_string());
                                        break;
                                    }
                                }
                            }
                            i = end;
                            continue;
                        }
                    }
                    if name == "end" {
                        if let Some((env, _, _, end)) = parse_simple_brace_arg(line, after) {
                            let env_trimmed = env.trim();
                            if let Some(c) = remaining_ends.get_mut(env_trimmed) {
                                *c = c.saturating_sub(1);
                            }
                            if !env_trimmed.contains('#') {
                                let start_col = utf16_col(line, i);
                                let end_col = utf16_col(line, end);
                                if let Some(top) = env_stack.last() {
                                    if top.name == env_trimmed {
                                        env_stack.pop();
                                    } else if let Some(pos) =
                                        env_stack.iter().rposition(|e| e.name == env_trimmed)
                                    {
                                        for unclosed in env_stack.drain(pos + 1..) {
                                            findings.push(Finding {
                                                file: file.to_path_buf(),
                                                line: unclosed.line,
                                                start: unclosed.start,
                                                end: unclosed.end,
                                                kind: FindingKind::Unbalanced,
                                                message: format!(
                                                    "Unclosed \\begin{{{}}}",
                                                    unclosed.name
                                                ),
                                            });
                                        }
                                        env_stack.pop();
                                    } else {
                                        let top_name = top.name.clone();
                                        let top_line = top.line;
                                        let top_remaining =
                                            remaining_ends.get(&top_name).copied().unwrap_or(0);
                                        findings.push(Finding {
                                            file: file.to_path_buf(),
                                            line: line_no,
                                            start: start_col,
                                            end: end_col,
                                            kind: FindingKind::Unbalanced,
                                            message: format!(
                                                "\\begin{{{top_name}}} on line {top_line} ended by \\end{{{env_trimmed}}}"
                                            ),
                                        });
                                        if top_remaining == 0 {
                                            env_stack.pop();
                                        }
                                    }
                                } else {
                                    findings.push(Finding {
                                        file: file.to_path_buf(),
                                        line: line_no,
                                        start: start_col,
                                        end: end_col,
                                        kind: FindingKind::Unbalanced,
                                        message: format!("Unmatched \\end{{{env_trimmed}}}"),
                                    });
                                }
                                if env_trimmed == "document" {
                                    ended_document = true;
                                    break;
                                }
                            }
                            i = end;
                            continue;
                        }
                    }
                    if name == "label" {
                        if let Some((key, inner_start, inner_end, end)) =
                            parse_simple_brace_arg(line, after)
                        {
                            let trimmed = key.trim();
                            if !trimmed.is_empty() && !trimmed.contains('#') {
                                let lead = key.len() - key.trim_start().len();
                                let trail = key.len() - key.trim_end().len();
                                let ks = inner_start + lead;
                                let ke = inner_end.saturating_sub(trail);
                                labels.push(LabelOccurrence {
                                    file: file.to_path_buf(),
                                    line: line_no,
                                    start: utf16_col(line, ks),
                                    end: utf16_col(line, ke),
                                    key: trimmed.to_string(),
                                });
                            }
                            i = end;
                            continue;
                        }
                    }
                    if name == "input" || name == "include" {
                        if let Some((arg, _, _, end)) = parse_simple_brace_arg(line, after) {
                            let target = arg.trim();
                            if !target.is_empty() && !target.contains('#') {
                                inputs.push(target.to_string());
                            }
                            i = end;
                            continue;
                        }
                    }
                    i = after;
                }
                _ => {
                    let ch = line[i..].chars().next().unwrap();
                    i += ch.len_utf8();
                }
            }
        }
    }

    for open in brace_stack {
        findings.push(Finding {
            file: file.to_path_buf(),
            line: open.line,
            start: open.start,
            end: open.end,
            kind: FindingKind::Unbalanced,
            message: "Unclosed {".to_string(),
        });
    }

    for open in env_stack {
        findings.push(Finding {
            file: file.to_path_buf(),
            line: open.line,
            start: open.start,
            end: open.end,
            kind: FindingKind::Unbalanced,
            message: format!("Unclosed \\begin{{{}}}", open.name),
        });
    }

    FileScanResult {
        findings,
        labels,
        inputs,
    }
}

fn append_duplicate_labels(labels: &[LabelOccurrence], findings: &mut Vec<Finding>) {
    let mut by_key: BTreeMap<&str, Vec<&LabelOccurrence>> = BTreeMap::new();
    for occ in labels {
        by_key.entry(&occ.key).or_default().push(occ);
    }
    for (key, occs) in by_key {
        if occs.len() > 1 {
            for occ in occs {
                findings.push(Finding {
                    file: occ.file.clone(),
                    line: occ.line,
                    start: occ.start,
                    end: occ.end,
                    kind: FindingKind::DuplicateLabel,
                    message: format!("Label '{key}' multiply defined"),
                });
            }
        }
    }
}

fn sort_findings(findings: &mut [Finding]) {
    findings.sort_by(|a, b| {
        a.file
            .cmp(&b.file)
            .then_with(|| a.line.cmp(&b.line))
            .then_with(|| a.start.cmp(&b.start))
            .then_with(|| a.end.cmp(&b.end))
    });
}

pub fn check_file(file: &Path, text: &str) -> Vec<Finding> {
    let mut res = scan_file_internal(file, text);
    append_duplicate_labels(&res.labels, &mut res.findings);
    sort_findings(&mut res.findings);
    res.findings
}

pub fn resolve_tex_input(root_dir: &Path, current_dir: &Path, spec: &str) -> Option<PathBuf> {
    let candidates = [root_dir.join(spec), current_dir.join(spec)];
    for base in candidates {
        if base.is_file() {
            return Some(base);
        }
        if base.extension().is_none() {
            let with_tex = base.with_extension("tex");
            if with_tex.is_file() {
                return Some(with_tex);
            }
        }
    }
    None
}

pub fn check_document(root: &Path) -> std::io::Result<Vec<Finding>> {
    let root_dir = root.parent().unwrap_or_else(|| Path::new("."));
    let mut visited: HashSet<PathBuf> = HashSet::new();
    let mut all_findings = Vec::new();
    let mut all_labels = Vec::new();

    fn walk(
        path: &Path,
        root_dir: &Path,
        visited: &mut HashSet<PathBuf>,
        all_findings: &mut Vec<Finding>,
        all_labels: &mut Vec<LabelOccurrence>,
    ) -> std::io::Result<()> {
        let canon = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        if !visited.insert(canon) {
            return Ok(());
        }
        let text = std::fs::read_to_string(path)?;
        let res = scan_file_internal(path, &text);
        all_findings.extend(res.findings);
        all_labels.extend(res.labels);
        let current_dir = path.parent().unwrap_or(root_dir);
        for spec in res.inputs {
            if let Some(child) = resolve_tex_input(root_dir, current_dir, &spec) {
                let _ = walk(&child, root_dir, visited, all_findings, all_labels);
            }
        }
        Ok(())
    }

    walk(root, root_dir, &mut visited, &mut all_findings, &mut all_labels)?;
    append_duplicate_labels(&all_labels, &mut all_findings);
    sort_findings(&mut all_findings);
    Ok(all_findings)
}

fn matches_key_command(kind: KeyKind, name: &str) -> bool {
    match kind {
        KeyKind::Reference => matches!(
            name,
            "ref"
                | "eqref"
                | "pageref"
                | "vref"
                | "fref"
                | "cref"
                | "Cref"
                | "cpageref"
                | "Cpageref"
                | "autoref"
                | "nameref"
                | "hyperref"
                | "subref"
                | "thref"
                | "Ref"
        ),
        KeyKind::Citation => matches!(
            name,
            "cite"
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
                | "cites"
                | "parencites"
                | "textcites"
                | "autocites"
        ),
        KeyKind::Label => name == "label",
    }
}

fn find_key_in_comma_list(line: &str, inner_start: usize, inner_end: usize, key: &str) -> Option<(u32, u32)> {
    let slice = &line[inner_start..inner_end];
    let mut offset = 0usize;
    for part in slice.split(',') {
        let trimmed_start = part.len() - part.trim_start().len();
        let trimmed = part.trim();
        if trimmed == key {
            let ks = inner_start + offset + trimmed_start;
            let ke = ks + trimmed.len();
            return Some((utf16_col(line, ks), utf16_col(line, ke)));
        }
        offset += part.len() + 1;
    }
    None
}

pub fn find_key_column(line: &str, kind: KeyKind, key: &str) -> Option<(u32, u32)> {
    if key.is_empty() {
        return None;
    }
    let bytes = line.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        match bytes[i] {
            b'%' => break,
            b'\\' => {
                let (name, mut after) = read_command_name(bytes, i);
                if name == "verb" {
                    if after < bytes.len() && bytes[after] == b'*' {
                        after += 1;
                    }
                    if after < bytes.len() {
                        let delim = bytes[after];
                        let mut p = after + 1;
                        while p < bytes.len() && bytes[p] != delim {
                            p += 1;
                        }
                        i = if p < bytes.len() { p + 1 } else { bytes.len() };
                    } else {
                        i = bytes.len();
                    }
                    continue;
                }
                if name == "lstinline" {
                    let p = skip_ws(bytes, skip_optional_bracket_arg(bytes, after));
                    i = scan_inline_delimited(bytes, p);
                    continue;
                }
                if name == "mintinline" {
                    let p = skip_optional_bracket_arg(bytes, after);
                    let p = parse_simple_brace_arg(line, p)
                        .map(|(_, _, _, end)| end)
                        .unwrap_or(p);
                    i = scan_inline_delimited(bytes, skip_ws(bytes, p));
                    continue;
                }
                if matches_key_command(kind, name) {
                    if after < bytes.len() && bytes[after] == b'*' {
                        after += 1;
                    }
                    if name == "hyperref" {
                        let p = skip_ws(bytes, after);
                        if p < bytes.len() && bytes[p] == b'[' {
                            let end = skip_optional_bracket_arg(bytes, p);
                            if end > p + 1 && bytes[end - 1] == b']' {
                                if let Some(span) = find_key_in_comma_list(line, p + 1, end - 1, key) {
                                    return Some(span);
                                }
                            }
                            i = end;
                            continue;
                        }
                    }
                    let mut p = after;
                    loop {
                        let next = skip_ws(bytes, p);
                        if next < bytes.len() && bytes[next] == b'[' {
                            p = skip_optional_bracket_arg(bytes, next);
                        } else {
                            break;
                        }
                    }
                    if let Some((_, inner_start, inner_end, end)) = parse_simple_brace_arg(line, p) {
                        if let Some(span) = find_key_in_comma_list(line, inner_start, inner_end, key) {
                            return Some(span);
                        }
                        i = end;
                        continue;
                    }
                }
                i = after;
            }
            _ => {
                let ch = line[i..].chars().next().unwrap();
                i += ch.len_utf8();
            }
        }
    }
    None
}
