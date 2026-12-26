use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

use super::lexer::{
    inline_verbatim, is_verbatim_env, read_command_name, skip_group, skip_options, skip_ws,
};
use crate::build::{end_of_false, end_of_line};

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
struct Spot {
    line: u32,
    start: u32,
    end: u32,
}

#[derive(Clone, Debug)]
struct Environment {
    name: String,
    begins: bool,
    at: Spot,
}

#[derive(Clone, Debug)]
struct LabelOccurrence {
    file: PathBuf,
    at: Spot,
    key: String,
}

struct FileScan {
    file: PathBuf,
    findings: Vec<Finding>,
    labels: Vec<LabelOccurrence>,
    inputs: Vec<String>,
    environments: Vec<Environment>,
    open_ended: HashSet<String>,
}

pub fn utf16_col(line: &str, byte_idx: usize) -> u32 {
    let clamped = byte_idx.min(line.len());
    line[..clamped].chars().map(|c| c.len_utf16() as u32).sum()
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

fn unbalanced(file: &Path, at: &Spot, message: String) -> Finding {
    let Spot { line, start, end } = *at;
    Finding { file: file.to_path_buf(), line, start, end, kind: FindingKind::Unbalanced, message }
}

struct Definition {
    depth: usize,
    groups: usize,
    environments: Vec<(String, bool)>,
}

impl Definition {
    fn open_ended(&self) -> impl Iterator<Item = &String> {
        let count = move |name: &String, begins| {
            self.environments.iter().filter(|(other, begin)| other == name && *begin == begins).count()
        };
        self.environments.iter().map(|(name, _)| name).filter(move |name| count(name, true) != count(name, false))
    }
}

fn definition(line: &str, name: &str, after: usize) -> Option<(usize, usize)> {
    let groups = match name {
        "newcommand" | "renewcommand" | "providecommand" | "DeclareRobustCommand" | "def" | "gdef" | "edef"
        | "xdef" => 1,
        "NewDocumentCommand" | "RenewDocumentCommand" => 2,
        "newenvironment" | "renewenvironment" => 3,
        "NewDocumentEnvironment" | "RenewDocumentEnvironment" => 4,
        _ => return None,
    };
    let bytes = line.as_bytes();
    let start = skip_ws(bytes, after + usize::from(bytes.get(after) == Some(&b'*')));
    if name.ends_with("nvironment") {
        return Some((groups, start));
    }
    match bytes.get(start) {
        Some(b'\\') => Some((groups, read_command_name(bytes, start).1)),
        Some(b'{') => Some((groups, skip_group(bytes, start, b'{', b'}')?)),
        _ => None,
    }
}

fn scan_file(file: &Path, text: &str) -> FileScan {
    let mut scan = FileScan {
        file: file.to_path_buf(),
        findings: Vec::new(),
        labels: Vec::new(),
        inputs: Vec::new(),
        environments: Vec::new(),
        open_ended: HashSet::new(),
    };
    let starts: Vec<usize> = std::iter::once(0).chain(text.match_indices('\n').map(|(at, _)| at + 1)).collect();
    let spot = |start: usize, end: usize| {
        let line = starts.partition_point(|at| *at <= start);
        let line_text = &text[starts[line - 1]..end];
        let column = |at: usize| utf16_col(line_text, at - starts[line - 1]);
        Spot { line: line as u32, start: column(start), end: column(end) }
    };
    let bytes = text.as_bytes();
    let mut braces: Vec<usize> = Vec::new();
    let mut defined: Option<Definition> = None;
    let mut i = 0;

    while i < bytes.len() {
        match bytes[i] {
            b'%' => i = end_of_line(text, i),
            b'{' => {
                braces.push(i);
                i += 1;
            }
            b'}' => {
                if braces.pop().is_none() {
                    scan.findings.push(unbalanced(file, &spot(i, i + 1), "Unmatched }".to_string()));
                }
                if let Some(definition) = &mut defined
                    && braces.len() <= definition.depth
                {
                    definition.groups -= 1;
                    if definition.groups == 0 || braces.len() < definition.depth {
                        scan.open_ended.extend(definition.open_ended().cloned());
                        defined = None;
                    }
                }
                i += 1;
            }
            b'\\' => {
                let (name, after) = read_command_name(bytes, i);
                let line = &text[..end_of_line(text, after)];
                if let Some(end) = inline_verbatim(line, name, after) {
                    i = end;
                    continue;
                }
                if defined.as_ref().is_some_and(|definition| braces.len() <= definition.depth)
                    && matches!(name, "begin" | "end" | "label")
                {
                    defined = None;
                }
                let argument = |after| parse_simple_brace_arg(line, after);
                i = match name {
                    "iffalse" => end_of_false(text, after).unwrap_or(after),
                    "url" | "nolinkurl" | "path" | "href" => {
                        let star = after + usize::from(bytes.get(after) == Some(&b'*'));
                        argument(skip_options(line.as_bytes(), star)).map_or(star, |(.., end)| end)
                    }
                    "begin" | "end" => {
                        let Some((env, _, _, end)) = argument(after) else {
                            i = after;
                            continue;
                        };
                        let env = env.trim();
                        let begins = name == "begin";
                        if env.contains('#') {
                            i = end;
                            continue;
                        }
                        if let Some(definition) = &mut defined {
                            definition.environments.push((env.to_string(), begins));
                            i = end;
                            continue;
                        }
                        if begins && is_verbatim_env(env) {
                            let close = format!("\\end{{{env}}}");
                            if let Some(at) = text[end..].find(&close) {
                                i = end + at + close.len();
                                continue;
                            }
                        }
                        scan.environments.push(Environment { name: env.to_string(), begins, at: spot(i, end) });
                        if (begins && is_verbatim_env(env)) || (!begins && env == "document") {
                            break;
                        }
                        end
                    }
                    "label" => {
                        let Some((key, start, _, end)) = argument(skip_options(line.as_bytes(), after)) else {
                            i = after;
                            continue;
                        };
                        let from = start + key.len() - key.trim_start().len();
                        let key = key.trim();
                        if defined.is_none() && !key.is_empty() && !key.contains('#') {
                            let at = spot(from, from + key.len());
                            scan.labels.push(LabelOccurrence { file: file.to_path_buf(), at, key: key.to_string() });
                        }
                        end
                    }
                    "input" | "include" => {
                        let Some((target, _, _, end)) = argument(after) else {
                            i = after;
                            continue;
                        };
                        let target = target.trim();
                        if !target.is_empty() && !target.contains('#') {
                            scan.inputs.push(target.to_string());
                        }
                        end
                    }
                    _ => match definition(line, name, after) {
                        Some((groups, end)) if defined.is_none() => {
                            defined = Some(Definition { depth: braces.len(), groups, environments: Vec::new() });
                            end
                        }
                        _ => after,
                    },
                };
            }
            _ => i += 1,
        }
    }

    for open in braces {
        scan.findings.push(unbalanced(file, &spot(open, open + 1), "Unclosed {".to_string()));
    }
    scan
}

fn match_environments(scan: &FileScan, open_ended: &HashSet<String>, findings: &mut Vec<Finding>) {
    let file = &scan.file;
    let checked = || scan.environments.iter().filter(move |environment| !open_ended.contains(&environment.name));
    let mut ends: HashMap<&str, usize> = HashMap::new();
    for environment in checked().filter(|environment| !environment.begins) {
        *ends.entry(&environment.name).or_default() += 1;
    }
    let unclosed = |open: &Environment| unbalanced(file, &open.at, format!("Unclosed \\begin{{{}}}", open.name));
    let mut stack: Vec<&Environment> = Vec::new();
    for environment in checked() {
        let Environment { name, begins, at } = environment;
        if *begins {
            stack.push(environment);
            continue;
        }
        if let Some(left) = ends.get_mut(name.as_str()) {
            *left -= 1;
        }
        let Some(top) = stack.last() else {
            findings.push(unbalanced(file, at, format!("Unmatched \\end{{{name}}}")));
            continue;
        };
        if let Some(open) = stack.iter().rposition(|open| open.name == *name) {
            findings.extend(stack.drain(open + 1..).map(unclosed));
            stack.pop();
        } else {
            let message = format!("\\begin{{{}}} on line {} ended by \\end{{{name}}}", top.name, top.at.line);
            findings.push(unbalanced(file, at, message));
            if ends.get(top.name.as_str()).is_none_or(|left| *left == 0) {
                stack.pop();
            }
        }
    }
    findings.extend(stack.into_iter().map(unclosed));
}

fn findings_of(scans: &[FileScan]) -> Vec<Finding> {
    let open_ended = scans.iter().flat_map(|scan| scan.open_ended.iter().cloned()).collect();
    let mut findings = Vec::new();
    for scan in scans {
        findings.extend(scan.findings.iter().cloned());
        match_environments(scan, &open_ended, &mut findings);
    }
    append_duplicate_labels(scans.iter().flat_map(|scan| &scan.labels), &mut findings);
    sort_findings(&mut findings);
    findings
}

fn append_duplicate_labels<'a>(labels: impl Iterator<Item = &'a LabelOccurrence>, findings: &mut Vec<Finding>) {
    let mut by_key: BTreeMap<&str, Vec<&LabelOccurrence>> = BTreeMap::new();
    for occ in labels {
        by_key.entry(&occ.key).or_default().push(occ);
    }
    for (key, occs) in by_key {
        if occs.len() > 1 {
            for occ in occs {
                findings.push(Finding {
                    file: occ.file.clone(),
                    line: occ.at.line,
                    start: occ.at.start,
                    end: occ.at.end,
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
    findings_of(&[scan_file(file, text)])
}

pub fn resolve_tex_input(root_dir: &Path, current_dir: &Path, spec: &str) -> Option<PathBuf> {
    let with_tex = format!("{spec}.tex");
    let folders = [root_dir, current_dir].into_iter();
    folders.flat_map(|folder| [folder.join(&with_tex), folder.join(spec)]).find(|path| path.is_file())
}

pub fn check_document(root: &Path) -> std::io::Result<Vec<Finding>> {
    fn walk(
        path: &Path,
        root_dir: &Path,
        visited: &mut HashSet<PathBuf>,
        scans: &mut Vec<FileScan>,
    ) -> std::io::Result<()> {
        let canon = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        if !visited.insert(canon) {
            return Ok(());
        }
        let scan = scan_file(path, &std::fs::read_to_string(path)?);
        let inputs = scan.inputs.clone();
        scans.push(scan);
        let current_dir = path.parent().unwrap_or(root_dir);
        for child in inputs.iter().filter_map(|spec| resolve_tex_input(root_dir, current_dir, spec)) {
            let _ = walk(&child, root_dir, visited, scans);
        }
        Ok(())
    }

    let mut scans = Vec::new();
    walk(root, root.parent().unwrap_or_else(|| Path::new(".")), &mut HashSet::new(), &mut scans)?;
    Ok(findings_of(&scans))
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
                | "crefrange"
                | "Crefrange"
                | "cpagerefrange"
                | "vrefrange"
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
                if let Some(end) = inline_verbatim(line, name, after) {
                    i = end;
                    continue;
                }
                if matches_key_command(kind, name) {
                    if after < bytes.len() && bytes[after] == b'*' {
                        after += 1;
                    }
                    if name == "hyperref" {
                        let start = skip_ws(bytes, after);
                        if let Some(end) = skip_group(bytes, start, b'[', b']') {
                            if bytes[end - 1] == b']'
                                && let Some(span) = find_key_in_comma_list(line, start + 1, end - 1, key)
                            {
                                return Some(span);
                            }
                            i = end;
                            continue;
                        }
                    }
                    let groups = match name {
                        name if name.ends_with("cites") => usize::MAX,
                        name if name.ends_with("range") => 2,
                        _ => 1,
                    };
                    for _ in 0..groups {
                        let options = skip_options(bytes, after);
                        let Some((_, start, close, end)) = parse_simple_brace_arg(line, options) else { break };
                        if let Some(span) = find_key_in_comma_list(line, start, close, key) {
                            return Some(span);
                        }
                        after = end;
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
