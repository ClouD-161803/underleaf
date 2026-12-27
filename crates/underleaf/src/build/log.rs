use super::source::{self, Cache, clean, commands, uncomment, utf16};
use super::{Finding, Kind};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

const UNBALANCED: &[&str] = &[
    "Extra }", "Too many }", "Missing } inserted", "Missing { inserted", "Missing $ inserted",
    "Display math should end", "Extra \\right", "Missing \\right", "Missing delimiter",
    "Missing \\endgroup", "Extra \\endgroup", "Paragraph ended before", "File ended while scanning",
    "Bad math environment delimiter", "no legal \\end found", "ended by \\end",
];
pub const REREAD: &[&str] = &["aux", "bcf", "lof", "lot", "nav", "out", "run.xml", "snm", "thm", "toc", "vrb"];
const TEXT: &[&str] = &["tex", "ltx", "sty", "cls", "bib", "tikz"];

pub struct Wrapper {
    pub path: PathBuf,
    pub preamble: u32,
    pub figure: PathBuf,
}

pub struct Place {
    pub root: PathBuf,
    pub folder: PathBuf,
    pub real_folder: PathBuf,
    pub work: PathBuf,
    pub sources: Vec<PathBuf>,
    pub wrapper: Option<Wrapper>,
    pub passed: bool,
}

#[derive(Default)]
pub struct Report {
    pub findings: Vec<Finding>,
    pub errors: usize,
    pub generated: bool,
    pub missing: Vec<String>,
}

struct Raw {
    file: Option<PathBuf>,
    line: u32,
    message: String,
    token: Option<String>,
    before: String,
    start: bool,
    opened: Option<(String, u32)>,
}

impl Place {
    pub fn given(&self, path: &Path) -> PathBuf {
        let path = clean(&self.folder.join(path));
        match path.strip_prefix(&self.real_folder) {
            Ok(rest) => self.folder.join(rest),
            Err(_) => path,
        }
    }

    fn is_generated(&self, path: &Path) -> bool {
        let extension = path.extension().unwrap_or_default().to_string_lossy().to_lowercase();
        (path.starts_with(&self.work) || path.starts_with(&self.folder)) && !TEXT.contains(&extension.as_str())
    }

    fn is_source(&self, path: &Path) -> bool {
        let in_place = self.work == self.folder;
        if in_place && is_reread(path) {
            return false;
        }
        let outside = in_place || !path.starts_with(&self.work);
        self.sources.iter().any(|source| source == path)
            || (path.starts_with(&self.folder) && outside && !self.is_generated(path))
    }

    fn located<'a>(&self, line: &'a str) -> Option<(PathBuf, u32, &'a str)> {
        let mut from = 0;
        while let Some(next) = line[from..].find(':') {
            let at = from + next;
            from = at + 1;
            let digits = line[from..].len() - line[from..].trim_start_matches(|c: char| c.is_ascii_digit()).len();
            if digits == 0 || at == 0 || !line[from + digits..].starts_with(':') {
                continue;
            }
            let path = self.given(Path::new(&line[..at]));
            if path.is_file() {
                let number = line[from..from + digits].parse().unwrap_or(1);
                return Some((path, number, line[from + digits + 1..].trim()));
            }
        }
        None
    }
}

fn is_reread(path: &Path) -> bool {
    REREAD.iter().any(|extension| path.to_string_lossy().ends_with(&format!(".{extension}")))
}

fn quoted(text: &str) -> Option<&str> {
    let start = text.find(['`', '\''])? + 1;
    let rest = &text[start..];
    let end = ["' on page", "' undefined", "' multiply", "' not found"].iter().filter_map(|mark| rest.find(mark)).min();
    end.or_else(|| rest.find('\'')).map(|end| &rest[..end])
}

fn number_after(text: &str, mark: &str) -> Option<u32> {
    let rest = &text[text.find(mark)? + mark.len()..];
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    digits.parse().ok()
}

fn last_token(text: &str) -> Option<String> {
    let at = text.trim_end().rfind('\\')?;
    let word: String = text[at + 1..].chars().take_while(|c| c.is_alphabetic() || *c == '@').collect();
    if word.is_empty() {
        return None;
    }
    Some(format!("\\{word}"))
}

fn find_token(line: &str, token: &str) -> Vec<usize> {
    let mut out = Vec::new();
    let mut from = 0;
    let word = token.ends_with(|c: char| c.is_alphabetic());
    while let Some(next) = line[from..].find(token) {
        let at = from + next;
        from = at + token.len();
        if !(word && token.starts_with('\\') && line[from..].starts_with(|c: char| c.is_alphabetic())) {
            out.push(at);
        }
    }
    out
}

fn whole(line: &str) -> (u32, u32) {
    let text = line.trim_end();
    let start = text.len() - text.trim_start().len();
    (utf16(&text[..start]), utf16(text))
}

fn between(line: &str, start: usize, end: usize) -> (u32, u32) {
    (utf16(&line[..start]), utf16(&line[..end]))
}

fn span(line: &str, token: Option<&str>, before: &str) -> (u32, u32) {
    let before = before.trim_start_matches("...").trim();
    let broken = (!before.is_empty()).then(|| line.find(before).map(|at| at + before.len())).flatten();
    if let Some(token) = token {
        let found = find_token(line, token);
        let near = found.iter().rev().find(|at| broken.is_none_or(|end| **at + token.len() <= end));
        if let Some(at) = near.or(found.first()) {
            return between(line, *at, at + token.len());
        }
    }
    whole(line)
}

fn key_at(line: &str, key: &str, open: bool) -> Option<usize> {
    let mut from = 0;
    while let Some(next) = line[from..].find(key) {
        let at = from + next;
        from = at + key.len();
        let before = line[..at].trim_end();
        let left = before.ends_with(['{', '[', ',', '=']) || (open && before.is_empty());
        let right = line[from..].trim_start();
        if left && (right.is_empty() || right.starts_with(['}', ',', ']'])) {
            return Some(at);
        }
    }
    None
}

fn find_key(cache: &mut Cache, place: &Place, key: &str, line: u32) -> Option<(PathBuf, u32, u32, u32)> {
    let mut best: Option<(u32, (PathBuf, u32, u32, u32))> = None;
    for path in place.sources.iter().filter(|path| is_text(path)) {
        let mut open = false;
        for (index, text) in cache.lines(path).iter().enumerate().take(line as usize) {
            let code = uncomment(text);
            let found = key_at(code, key, open);
            if let Some(last) = code.rfind(['{', '}']) {
                open = code[last..].starts_with('{');
            }
            let Some(at) = found else { continue };
            if text[..at].trim_end().ends_with("\\label{") {
                continue;
            }
            let distance = line - 1 - index as u32;
            if best.as_ref().is_none_or(|(least, _)| distance <= *least) {
                let (start, end) = between(text, at, at + key.len());
                best = Some((distance, (path.clone(), index as u32 + 1, start, end)));
            }
        }
    }
    best.map(|(_, found)| found)
}

fn is_text(path: &Path) -> bool {
    path.extension().is_some_and(|extension| extension == "tex" || extension == "ltx" || extension == "tikz")
}

fn labels(cache: &mut Cache, place: &Place, key: &str) -> Vec<(PathBuf, u32, u32, u32)> {
    let mut out = Vec::new();
    for path in place.sources.iter().filter(|path| is_text(path)) {
        let live = cache.live(path);
        let found: Vec<(usize, usize)> = source::labels(live)
            .into_iter()
            .filter(|(_, label)| label == key)
            .map(|(at, _)| (live[..at].matches('\n').count(), at - live[..at].rfind('\n').map_or(0, |end| end + 1)))
            .collect();
        for (index, at) in found {
            let (start, end) = between(&cache.lines(path)[index], at, at + key.len());
            out.push((path.clone(), index as u32 + 1, start, end));
        }
    }
    out
}

fn opener(cache: &mut Cache, place: &Place, first: &Path, number: u32, token: &str, sure: bool) -> Option<PathBuf> {
    let mut files = vec![first.to_path_buf()];
    files.extend(place.sources.iter().filter(|path| is_text(path)).cloned());
    let open = files.iter().find(|path| source::left_open(cache.live(path), token).contains(&number)).cloned();
    if sure {
        return open;
    }
    open.or_else(|| {
        let index = number.max(1) as usize - 1;
        files.into_iter().find(|path| cache.lines(path).get(index).is_some_and(|text| uncomment(text).contains(token)))
    })
}

fn collect(lines: &[&str], place: &Place) -> Vec<Raw> {
    let mut raws: Vec<Raw> = Vec::new();
    let mut runaway: Option<String> = None;
    for (index, line) in lines.iter().enumerate() {
        if line.starts_with("Runaway ") {
            runaway = lines.get(index + 1).map(|text| text.trim_start_matches(['{', '[', ' ']).to_string());
            continue;
        }
        let (file, number, message) = if let Some(message) = line.strip_prefix("! ") {
            (None, 0, message.trim())
        } else if let Some(message) = line.strip_prefix("!pdfTeX error:") {
            (None, 0, message.trim())
        } else if let Some((file, number, message)) = place.located(line) {
            (Some(file), number, message)
        } else {
            continue;
        };
        let message = message.trim_start_matches("==> ");
        if message.starts_with("Fatal error occurred") {
            continue;
        }
        let context: Vec<&str> = lines[index + 1..].iter().take(12).copied().collect();
        let mut text = message.strip_suffix(" .").map_or(message.to_string(), |rest| format!("{rest}."));
        if message.starts_with("Emergency stop") {
            let reason = context.iter().find_map(|line| line.strip_prefix("*** ("));
            let lost = reason.is_some_and(|reason| reason.contains("no legal \\end found"));
            if let Some(last) = raws.last_mut()
                && (last.file.is_none() || !lost)
            {
                if last.file.is_none() {
                    last.file = file;
                    last.line = number;
                }
                continue;
            }
            if let Some(reason) = reason {
                text = reason.trim_end_matches(')').to_string();
            }
        }
        let mut raw = Raw { file, line: number, message: text, token: None, before: String::new(), start: false, opened: None };
        if let Some(found) = context.iter().find(|line| line.starts_with("l.")) {
            let rest = found[2..].trim_start_matches(|c: char| c.is_ascii_digit());
            raw.before = rest.trim().to_string();
            let above = &lines[index.saturating_sub(3)..index];
            raw.start = raw.before == "\\begin{document}"
                && above.iter().any(|line| REREAD.iter().any(|extension| line.contains(&format!(".{extension})"))));
            if raw.file.is_none() {
                raw.line = number_after(found, "l.").unwrap_or(0);
            }
        }
        if raw.message.starts_with("Undefined control sequence") {
            raw.token = context.first().and_then(|line| last_token(line));
            if let Some(token) = &raw.token {
                raw.message = format!("Undefined control sequence {token}");
            }
        } else if let Some(at) = raw.message.find("\\begin{") {
            raw.token = raw.message[at..].find('}').map(|end| raw.message[at..=at + end].to_string());
            if let Some(from) = number_after(&raw.message, "on input line ") {
                raw.opened = raw.token.clone().map(|token| (token, from));
                if raw.message.contains("ended by \\end{document}") {
                    raw.line = from;
                } else {
                    raw.token = raw.message.rfind("\\end{").map(|at| raw.message[at..].trim_end_matches('.').to_string());
                }
            }
        } else if let Some(at) = raw.message.find("Environment ").filter(|_| raw.message.contains(" undefined")) {
            let name = raw.message[at + 12..].split(' ').next().unwrap_or("");
            raw.token = Some(format!("\\begin{{{name}}}"));
        } else if let Some(name) = raw.message.contains("' not found").then(|| quoted(&raw.message)).flatten() {
            raw.token = Some(bare(name)).filter(|name| !name.is_empty());
        } else if let Some((_, rest)) = raw.message.split_once("(file ") {
            raw.token = rest.split_once(')').map(|(name, _)| bare(name)).filter(|name| !name.is_empty());
        }
        if let Some(text) = runaway.take()
            && raw.message.contains("ended")
            && !text.is_empty()
        {
            raw.token = None;
            raw.before = format!("\u{0}{text}");
        }
        raws.push(raw);
    }
    raws
}

fn bare(name: &str) -> String {
    let path = Path::new(name).with_extension("");
    path.strip_prefix(".").unwrap_or(&path).to_string_lossy().into_owned()
}

fn runaway(cache: &mut Cache, place: &Place, file: &Path, text: &str) -> Option<(PathBuf, u32)> {
    let words = text.trim_end_matches("ETC.").trim();
    let mut files = vec![file.to_path_buf()];
    files.extend(place.sources.iter().filter(|path| is_text(path)).cloned());
    for length in [40, 20, 10] {
        let probe: String = words.chars().take(length).collect();
        let probe = probe.trim_end();
        if probe.len() < 4 {
            return None;
        }
        for path in &files {
            let lines = cache.lines(path);
            if let Some(index) = lines.iter().position(|line| line.contains(probe)) {
                return Some((path.clone(), index as u32 + 1));
            }
        }
    }
    None
}

fn entry(cache: &mut Cache, place: &Place, file: &Path, line: u32) -> Option<(PathBuf, u32, u32, u32)> {
    let above: Vec<String> = cache.lines(file).iter().take(line as usize).cloned().collect();
    let text = above.join("\n");
    let key = ["\\bibitem", "\\entry"].iter().filter_map(|mark| text.rfind(mark)).max().and_then(|at| {
        let found = commands(&text[at..], &["bibitem", "entry"]);
        found.first().and_then(|command| command.args.first().cloned())
    })?;
    find_entry(cache, place, &key)
}

fn find_entry(cache: &mut Cache, place: &Place, key: &str) -> Option<(PathBuf, u32, u32, u32)> {
    for path in place.sources.iter().filter(|path| path.extension().is_some_and(|extension| extension == "bib")) {
        for (index, text) in cache.lines(path).iter().enumerate() {
            let line = text.trim_start();
            if !line.starts_with('@') {
                continue;
            }
            if let Some((_, rest)) = line.split_once('{')
                && rest.trim().trim_end_matches(',').trim() == key
            {
                let (start, end) = whole(text);
                return Some((path.clone(), index as u32 + 1, start, end));
            }
        }
    }
    None
}

fn loader(cache: &mut Cache, place: &Place, file: &Path) -> Option<(PathBuf, u32, u32, u32)> {
    let stem = file.file_stem()?.to_string_lossy().into_owned();
    for path in place.sources.clone() {
        for (index, text) in cache.lines(&path).iter().enumerate() {
            let text = uncomment(text);
            let loads = ["\\usepackage", "\\RequirePackage", "\\documentclass", "\\LoadClass", "\\usetikzlibrary"];
            if !loads.iter().any(|name| text.contains(name)) {
                continue;
            }
            if let Some(at) = key_at(text, &stem, false) {
                let (start, end) = between(text, at, at + stem.len());
                return Some((path, index as u32 + 1, start, end));
            }
        }
    }
    None
}

fn settle(cache: &mut Cache, place: &Place, raw: &Raw) -> (PathBuf, u32, u32, u32) {
    let mut file = raw.file.clone().unwrap_or_else(|| place.root.clone());
    let mut line = raw.line.max(1);
    let mut token = raw.token.as_deref();
    if raw.file.is_none()
        && raw.line == 0
        && let Some(name) = token
        && let Some((path, number)) = runaway(cache, place, &file, name)
            .or_else(|| runaway(cache, place, &file, &name[name.rfind('/').map_or(0, |at| at + 1)..]))
    {
        (file, line) = (path, number);
    }
    if let Some((begin, from)) = &raw.opened {
        let last = raw.message.contains("ended by \\end{document}");
        if let Some(path) = opener(cache, place, &file, *from, begin, !last).filter(|path| last || *path != file) {
            (file, line, token) = (path, *from, Some(begin.as_str()));
        }
    }
    if let Some(wrapper) = place.wrapper.as_ref().filter(|wrapper| wrapper.path == file) {
        if line <= wrapper.preamble {
            file = place.root.clone();
        } else {
            file = wrapper.figure.clone();
            line = 1;
            token = None;
        }
    }
    if let Some(text) = raw.before.strip_prefix('\u{0}')
        && let Some((path, number)) = runaway(cache, place, &file, text)
    {
        file = path;
        line = number;
    }
    if file.extension().is_some_and(|extension| extension == "bbl")
        && let Some(found) = entry(cache, place, &file, line)
    {
        return found;
    }
    if !place.is_source(&file) {
        if let Some(found) = loader(cache, place, &file) {
            return found;
        }
        file = place.root.clone();
        line = 1;
        token = None;
    }
    let lines = cache.lines(&file);
    let line = line.min(lines.len().max(1) as u32);
    let mut index = line as usize - 1;
    if raw.message.contains("no legal \\end") {
        index = lines.iter().position(|text| text.contains("\\begin{document}")).unwrap_or(index);
    }
    if let Some(token) = token {
        let above = lines.iter().take(index + 1).rposition(|text| !find_token(uncomment(text), token).is_empty());
        index = above.unwrap_or(index);
    }
    while index > 0 && lines.get(index).is_some_and(|text| text.trim().is_empty()) {
        index -= 1;
    }
    let (start, end) = lines.get(index).map(|text| span(text, token, &raw.before)).unwrap_or((0, 0));
    (file, index as u32 + 1, start, end)
}

pub fn read_log(text: &str, place: &Place) -> Report {
    let lines: Vec<&str> = text.lines().collect();
    let mut cache = Cache::default();
    let mut report = Report::default();
    let mut seen = HashSet::new();
    let mut push = |report: &mut Report, found: (PathBuf, u32, u32, u32), kind: Kind, message: &str| {
        let (file, line, start, end) = found;
        let finding = Finding { file, line, start, end, kind, message: message.to_string() };
        if seen.insert((finding.file.clone(), finding.line, finding.start, finding.message.clone())) {
            report.findings.push(finding);
        }
    };
    for raw in collect(&lines, place) {
        report.errors += 1;
        report.generated |= raw.file.as_ref().is_some_and(|file| place.is_generated(file) && is_reread(file));
        report.generated |= raw.start;
        if raw.message.contains("not found") || raw.message.contains("find file") {
            report.missing.extend(quoted(&raw.message).map(str::to_string));
        }
        let kind = if UNBALANCED.iter().any(|mark| raw.message.contains(mark)) { Kind::Unbalanced } else { Kind::Error };
        let found = settle(&mut cache, place, &raw);
        push(&mut report, found, kind, &raw.message);
    }
    let written = lines.iter().any(|line| line.starts_with("Output written on "));
    for (index, line) in lines.iter().enumerate() {
        if let Some(rest) = line.strip_prefix("### ") {
            let Some(number) = number_after(rest, "entered at line ") else { continue };
            let open = rest.rsplit_once('(').map(|(_, open)| open.trim_end_matches(')')).unwrap_or("{");
            let token = if open == "\\begingroup" { "\\begin{" } else { open };
            let Some(file) = opener(&mut cache, place, &place.root, number, token, false) else { continue };
            let Some(text) = (number as usize).checked_sub(1).and_then(|index| cache.lines(&file).get(index).cloned()) else { continue };
            let (start, end) = span(&text, Some(token), "");
            let message = lines[..index].iter().rev().find(|line| line.contains("occurred")).unwrap_or(line);
            let message = message.trim().trim_start_matches("### ").trim_start_matches('(').trim_end_matches(')');
            push(&mut report, (file, number, start, end), Kind::Unbalanced, message);
            continue;
        }
        if !line.contains("Warning: ") {
            continue;
        }
        let body = line.split_once("Warning: ").map(|(_, body)| body).unwrap_or("");
        if body.starts_with("Label ") && body.contains("multiply defined") {
            let Some(key) = quoted(body).filter(|_| written) else { continue };
            for found in labels(&mut cache, place, key) {
                push(&mut report, found, Kind::Label, &format!("Label '{key}' is defined more than once"));
            }
            continue;
        }
        let Some(number) = number_after(body, "undefined on input line ") else { continue };
        let kind = match body.split(' ').next() {
            Some("Citation") => Kind::Citation,
            Some("Reference") | Some("Hyper") => Kind::Reference,
            _ => continue,
        };
        if place.wrapper.is_some() {
            continue;
        }
        let Some(key) = quoted(body) else { continue };
        if report.errors > 0 || !place.passed {
            let known = match kind {
                Kind::Citation => find_entry(&mut cache, place, key).is_some(),
                _ => !labels(&mut cache, place, key).is_empty(),
            };
            if known {
                continue;
            }
        }
        let word = if kind == Kind::Citation { "Citation" } else { "Reference" };
        let Some(found) = find_key(&mut cache, place, key, number)
            .or_else(|| find_key(&mut cache, place, key, u32::MAX).is_none().then(|| (place.root.clone(), 1, 0, 0)))
        else {
            continue;
        };
        push(&mut report, found, kind, &format!("{word} '{key}' is undefined"));
    }
    report
}

pub fn read_blg(text: &str, place: &Place) -> Report {
    let mut cache = Cache::default();
    let mut report = Report::default();
    let mut last = "";
    for line in text.lines() {
        let (message, number, file) = if let Some((message, place)) = line.split_once("---line ") {
            let Some((number, file)) = place.split_once(" of file ") else { continue };
            (if message.trim().is_empty() { last } else { message }, number.trim().parse().ok(), file.trim().to_string())
        } else if let Some((_, message)) = line.split_once("ERROR - ") {
            let file = message.split_inclusive(".bib").next().unwrap_or("");
            let file = file.rsplit(['/', '\'', ' ']).next().unwrap_or("");
            (message, number_after(message, "line "), file.to_string())
        } else {
            last = line;
            continue;
        };
        report.errors += 1;
        let name = Path::new(&file).file_name().map(|name| name.to_os_string()).unwrap_or_default();
        let source = place.sources.iter().find(|path| {
            path.extension().is_some_and(|extension| extension == "bib") && path.file_name() == Some(name.as_os_str())
        });
        let (Some(number), Some(source)) = (number, source.cloned()) else { continue };
        let message = message.split_once(&format!("line {number}, ")).map_or(message, |(_, rest)| rest);
        let (start, end) = cache.lines(&source).get((number as usize).max(1) - 1).map(|text| whole(text)).unwrap_or((0, 0));
        report.findings.push(Finding { file: source, line: number, start, end, kind: Kind::Error, message: message.trim().to_string() });
    }
    report
}
