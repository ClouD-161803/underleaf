use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;

use super::symbols::{environment, fold, hidden, symbol};

const DEPTH: usize = 24;
const ATOMS: usize = 4_000_000;
const STEPS: usize = 32_000_000;
const CALL: usize = 1_000_000;
pub(super) const GROUP: usize = 400;

#[derive(Clone, Copy, Debug)]
pub(super) struct Atom {
    pub ch: char,
    pub upper: bool,
    pub math: bool,
    pub gap: bool,
    pub start: u32,
    pub end: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Style {
    Tex,
    Bib,
}

#[derive(Debug)]
pub(super) struct Source {
    pub path: PathBuf,
    pub style: Style,
    pub text: String,
    pub lines: Vec<u32>,
    pub atoms: Vec<Atom>,
    pub first: Vec<u32>,
    pub last: Vec<u32>,
    pub open: Vec<u32>,
    pub close: Vec<u32>,
    pub entries: HashMap<String, (u32, u32)>,
    pub headings: Vec<(u32, u32)>,
}

impl Source {
    pub fn new(
        path: PathBuf,
        style: Style,
        text: String,
        macros: &Macros,
        labels: &Labels,
    ) -> Self {
        let lines = line_starts(&text);
        let mut scanner = Scanner::new(macros, labels);
        let mut entries = HashMap::new();
        match style {
            Style::Tex => scanner.scan(&Span::file(&text)),
            Style::Bib => scanner.bib(&text, &mut entries),
        }
        let atoms = scanner.atoms;
        let count = lines.len();
        let mut first = vec![u32::MAX; count];
        let mut last = vec![0u32; count];
        for (index, atom) in atoms.iter().enumerate() {
            let line = line_of(&lines, atom.start);
            first[line] = first[line].min(index as u32);
            last[line] = last[line].max(index as u32 + 1);
        }
        let mut next = atoms.len() as u32;
        for line in (0..count).rev() {
            if first[line] == u32::MAX {
                first[line] = next;
                last[line] = next;
            }
            next = next.min(first[line]);
        }
        let (open, close) = match style {
            Style::Tex => groups(&text, count),
            _ => ((0..count as u32).collect(), (0..count as u32).collect()),
        };
        let mut source = Self {
            path,
            style,
            text,
            lines,
            atoms,
            first,
            last,
            open,
            close,
            entries,
            headings: Vec::new(),
        };
        if style == Style::Tex {
            source.find_headings(macros, labels);
        }
        source
    }

    pub fn line_of(&self, offset: u32) -> usize {
        line_of(&self.lines, offset)
    }

    pub fn offset(&self, line: usize, column: usize) -> u32 {
        let Some(&start) = self.lines.get(line) else {
            return self.text.len() as u32;
        };
        let end = self
            .lines
            .get(line + 1)
            .map_or(self.text.len(), |next| *next as usize - 1);
        (start as usize + column).min(end) as u32
    }

    fn find_headings(&mut self, macros: &Macros, labels: &Labels) {
        let text = self.text.clone();
        let span = Span::file(&text);
        let mut scanner = Scanner::new(macros, labels);
        let count = self.atoms.len();
        let mut found = Vec::new();
        let mut i = 0;
        while let Some(at) = find_command(&text, i) {
            let (name, end) = command(&text, at);
            i = end;
            if !matches!(
                name,
                "part" | "chapter" | "section" | "subsection" | "subsubsection" | "paragraph"
            ) {
                continue;
            }
            let mut end = star(&text, end);
            if let Some((next, title)) = option(&span, end) {
                end = next;
                let start = scanner.atoms.len();
                scanner.gap = true;
                scanner.scan(&title);
                if scanner.atoms.len() > start {
                    let place = |at: usize| (count + at) as u32;
                    found.push((place(start), place(scanner.atoms.len())));
                }
            }
            if let Some((_, title)) = argument(&span, end) {
                let (start, end) = title.range(0, title.text.len());
                let atoms = &self.atoms;
                let atom = |offset: u32| atoms.partition_point(|atom| atom.start < offset);
                let (start, end) = (atom(start) as u32, atom(end) as u32);
                if end > start {
                    found.push((start, end));
                }
            }
        }
        self.atoms.append(&mut scanner.atoms);
        self.headings = found;
    }

    pub fn line(&self, line: usize) -> &str {
        let (start, end) = (self.offset(line, 0), self.offset(line, usize::MAX / 2));
        self.text[start as usize..end as usize].trim()
    }

    pub fn prints_bibliography(&self, line: usize) -> bool {
        let command = "\\printbibliography";
        let before = (0..line.min(self.lines.len()))
            .rev()
            .map(|line| self.line(line))
            .find(|line| !line.is_empty() && *line != "\\end{document}");
        self.line(line).contains(command) || before.is_some_and(|line| line.contains(command))
    }

    pub fn band(&self, low: usize, high: usize, slack: usize, reach: usize) -> (u32, u32) {
        let count = self.lines.len();
        let low = low.min(count - 1);
        let high = high.min(count - 1).max(low);
        let mut start = low.saturating_sub(slack);
        for (line, open) in (low..=high.min(low + GROUP)).zip(&self.open[low..]) {
            start = start.min((*open as usize).max(line.saturating_sub(reach)));
        }
        let end = (high + slack).min(count - 1);
        (self.first[start], self.last[end].max(self.first[start]))
    }
}

pub(super) fn line_starts(text: &str) -> Vec<u32> {
    let mut lines = vec![0];
    lines.extend(
        text.bytes()
            .enumerate()
            .filter(|(_, byte)| *byte == b'\n')
            .map(|(index, _)| index as u32 + 1),
    );
    lines
}

pub(super) fn line_of(lines: &[u32], offset: u32) -> usize {
    lines.partition_point(|start| *start <= offset).max(1) - 1
}

fn groups(text: &str, count: usize) -> (Vec<u32>, Vec<u32>) {
    let mut open: Vec<u32> = (0..count as u32).collect();
    let mut close = open.clone();
    let mut braces: Vec<u32> = Vec::new();
    let mut names: Vec<(&str, u32)> = Vec::new();
    let mut join = |from: u32, to: u32| {
        if to > from && ((to - from) as usize) <= GROUP {
            let start = &mut open[to as usize];
            *start = (*start).min(from);
            for line in from..=to {
                let end = &mut close[line as usize];
                *end = (*end).max(to);
            }
        }
    };
    let mut line = 0u32;
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'\n' => {
                line += 1;
                i += 1;
            }
            b'%' => i += text[i..].find('\n').unwrap_or(text.len() - i),
            b'{' => {
                braces.push(line);
                i += 1;
            }
            b'}' => {
                if let Some(from) = braces.pop() {
                    join(from, line);
                }
                i += 1;
            }
            b'\\' => {
                let rest = &text[i + 1..];
                let begin = rest.strip_prefix("begin{");
                let end = rest.strip_prefix("end{");
                if let Some(name) = begin.and_then(|rest| rest.split('}').next()) {
                    names.push((name, line));
                    i += 8 + name.len();
                } else if let Some(name) = end.and_then(|rest| rest.split('}').next()) {
                    if let Some(at) = names.iter().rposition(|(other, _)| *other == name) {
                        let from = names[at].1;
                        names.truncate(at);
                        if name != "document" {
                            join(from, line);
                        }
                    }
                    i += 6 + name.len();
                } else if rest.starts_with(['{', '}', '%', '\\']) {
                    i += 2;
                } else {
                    i += 1;
                }
            }
            _ => i += 1,
        }
    }
    (open, close)
}

#[derive(Debug)]
struct Macro {
    operator: bool,
    args: Vec<Arg>,
    body: String,
}

#[derive(Clone, Debug)]
enum Arg {
    Token(char),
    Optional(String),
    Required,
    Skipped,
}

fn arguments(spec: &str) -> Vec<Arg> {
    let span = Span::file(spec);
    let letter = |at: usize| {
        let at = blank(spec, at);
        let ch = spec[at..].chars().next()?;
        Some((at + ch.len_utf8(), ch))
    };
    let mut args = Vec::new();
    let mut i = 0;
    while let Some((next, ch)) = letter(i) {
        i = next;
        match ch {
            's' => args.push(Arg::Token('*')),
            'm' | 'v' => args.push(Arg::Required),
            'o' => args.push(Arg::Optional(String::new())),
            't' => {
                if let Some((next, ch)) = letter(i) {
                    args.push(Arg::Token(ch));
                    i = next;
                }
            }
            'd' | 'D' | 'r' | 'R' => {
                args.push(Arg::Skipped);
                for _ in 0..2 {
                    i = letter(i).map_or(i, |(next, _)| next);
                }
                if ch.is_ascii_uppercase() {
                    i = hide(&span, i, "h");
                }
            }
            'O' | 'e' | 'E' | '>' => {
                let Some((next, value)) = argument(&span, i) else {
                    break;
                };
                i = next;
                match ch {
                    'O' => args.push(Arg::Optional(value.text.to_string())),
                    '>' => {}
                    _ => args.extend(
                        value
                            .text
                            .chars()
                            .filter(|ch| !ch.is_whitespace())
                            .map(|_| Arg::Skipped),
                    ),
                }
                if ch == 'E' {
                    i = hide(&span, i, "h");
                }
            }
            _ => {}
        }
    }
    args
}

#[derive(Debug, Default)]
pub(super) struct Macros {
    commands: HashMap<String, Macro>,
    titles: HashMap<String, String>,
}

#[derive(Debug, Default)]
pub(super) struct Labels {
    pub references: HashMap<String, Vec<String>>,
    pub citations: HashMap<String, Vec<String>>,
}

impl Macros {
    pub fn gather(&mut self, text: &str) {
        let span = Span::file(text);
        let mut i = 0;
        while let Some(at) = find_command(text, i) {
            let (name, next) = command(text, at);
            i = next;
            let next = star(text, next);
            match name {
                "newcommand" | "renewcommand" | "providecommand" | "DeclareRobustCommand" => {
                    let Some((next, target)) = argument(&span, next) else {
                        continue;
                    };
                    let mut at = next;
                    let mut args = Vec::new();
                    if let Some((next, count)) = option(&span, at) {
                        let count: usize = count.text.trim().parse().unwrap_or(0);
                        args = vec![Arg::Required; count.min(9)];
                        at = next;
                        if let Some((next, value)) = option(&span, at) {
                            if let Some(first) = args.first_mut() {
                                *first = Arg::Optional(value.text.to_string());
                            }
                            at = next;
                        }
                    }
                    if let Some((next, body)) = argument(&span, at) {
                        self.define(target.text, args, body.text);
                        i = next;
                    }
                }
                "NewDocumentCommand" | "RenewDocumentCommand" | "DeclareDocumentCommand" => {
                    let parsed = argument(&span, next).and_then(|(next, target)| {
                        let (next, spec) = argument(&span, next)?;
                        let (next, body) = argument(&span, next)?;
                        Some((next, target, spec, body))
                    });
                    if let Some((next, target, spec, body)) = parsed {
                        self.define(target.text, arguments(spec.text), body.text);
                        i = next;
                    }
                }
                "def" | "gdef" | "edef" | "xdef" => {
                    if !text[next..].starts_with('\\') {
                        continue;
                    }
                    let (target, next) = command(text, next);
                    let Some(brace) = text[next..].find('{') else {
                        continue;
                    };
                    let pattern: Vec<char> = text[next..next + brace].chars().collect();
                    let simple = pattern.len().is_multiple_of(2)
                        && pattern
                            .chunks(2)
                            .all(|pair| pair[0] == '#' && pair[1].is_ascii_digit());
                    if let (true, Some((end, body))) = (simple, argument(&span, next + brace)) {
                        self.define(target, vec![Arg::Required; pattern.len() / 2], body.text);
                        i = end;
                    }
                }
                "DeclareMathOperator" | "DeclarePairedDelimiter" => {
                    let parsed = argument(&span, next).and_then(|(next, target)| {
                        let (next, body) = argument(&span, next)?;
                        Some((next, target, body))
                    });
                    let Some((next, target, body)) = parsed else {
                        continue;
                    };
                    i = next;
                    if name == "DeclareMathOperator" {
                        let starred = text[at..].starts_with("\\DeclareMathOperator*");
                        self.define(target.text, Vec::new(), body.text);
                        let name = target.text.trim().trim_start_matches('\\');
                        if let Some(entry) = self.commands.get_mut(name) {
                            entry.operator |= starred;
                        }
                    } else if let Some((next, right)) = argument(&span, next) {
                        let body = format!("{} #3{}", body.text, right.text);
                        self.define(target.text, arguments("som"), &body);
                        i = next;
                    }
                }
                "newtheorem" => {
                    let Some((next, target)) = argument(&span, next) else {
                        continue;
                    };
                    let next = option(&span, next).map_or(next, |(next, _)| next);
                    if let Some((next, title)) = argument(&span, next) {
                        self.titles
                            .insert(target.text.to_string(), title.text.to_string());
                        i = next;
                    }
                }
                _ => {}
            }
        }
    }

    fn define(&mut self, target: &str, args: Vec<Arg>, body: &str) {
        let name = target.trim().trim_start_matches('\\');
        if name.is_empty() || matches!(name, "begin" | "end" | "document" | "enddocument") {
            return;
        }
        let entry = Macro {
            operator: body.contains("\\operatorname*") || body.contains("\\mathop"),
            args,
            body: body.to_string(),
        };
        self.commands.insert(name.to_string(), entry);
    }
}

pub(super) fn entry_title(line: &str) -> Option<String> {
    let line = line.trim_start().strip_prefix("\\contentsline")?;
    let span = Span::file(line);
    let (next, _) = argument(&span, 0)?;
    let (_, title) = argument(&span, next)?;
    let text = title.text.trim_start();
    Some(match text.strip_prefix("\\numberline") {
        Some(text) => text[hide(&Span::file(text), 0, "h")..].to_string(),
        None => text.to_string(),
    })
}

fn find_command(text: &str, from: usize) -> Option<usize> {
    let bytes = text.as_bytes();
    let mut i = from;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => return Some(i),
            b'%' => i += text[i..].find('\n')?,
            _ => i += 1,
        }
    }
    None
}

fn command(text: &str, at: usize) -> (&str, usize) {
    let start = at + 1;
    let letters = text[start..]
        .bytes()
        .take_while(|byte| byte.is_ascii_alphabetic() || *byte == b'@')
        .count();
    let end = if letters > 0 {
        start + letters
    } else {
        start + text[start..].chars().next().map_or(0, char::len_utf8)
    };
    (&text[start..end], end)
}

fn star(text: &str, at: usize) -> usize {
    if text[at..].starts_with('*') {
        at + 1
    } else {
        at
    }
}

fn blank(text: &str, at: usize) -> usize {
    let bytes = text.as_bytes();
    let mut i = at;
    let mut breaks = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'\n' => {
                breaks += 1;
                if breaks > 1 {
                    return at;
                }
                i += 1;
            }
            b' ' | b'\t' | b'\r' => i += 1,
            b'%' => {
                i += text[i..].find('\n').map_or(text.len() - i, |end| end + 1);
            }
            _ => break,
        }
    }
    i
}

fn closing(text: &str, at: usize, close: u8) -> Option<usize> {
    let bytes = text.as_bytes();
    let mut depth = 0usize;
    let mut i = at;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i += 1,
            b'%' if text[..i].ends_with(['\n', ' ', '}', '{', ',']) || close == b'}' => {
                i += text[i..].find('\n')?;
            }
            byte if byte == close && depth == 0 => return Some(i),
            b'{' => depth += 1,
            b'}' => depth = depth.checked_sub(1)?,
            _ => {}
        }
        i += 1;
    }
    None
}

#[derive(Clone, Copy, Debug)]
enum Origin {
    File(u32),
    Call(u32, u32),
}

#[derive(Clone)]
struct Span<'a> {
    text: &'a str,
    origin: Origin,
    args: Rc<Vec<Span<'a>>>,
}

impl<'a> Span<'a> {
    fn file(text: &'a str) -> Self {
        Self {
            text,
            origin: Origin::File(0),
            args: Rc::new(Vec::new()),
        }
    }

    fn part(&self, start: usize, end: usize) -> Span<'a> {
        Span {
            text: &self.text[start..end],
            origin: match self.origin {
                Origin::File(base) => Origin::File(base + start as u32),
                call => call,
            },
            args: self.args.clone(),
        }
    }

    fn range(&self, start: usize, end: usize) -> (u32, u32) {
        match self.origin {
            Origin::File(base) => (base + start as u32, base + end as u32),
            Origin::Call(start, end) => (start, end),
        }
    }
}

fn argument<'a>(span: &Span<'a>, at: usize) -> Option<(usize, Span<'a>)> {
    let i = blank(span.text, at);
    let ch = span.text[i..].chars().next()?;
    match ch {
        '{' => {
            let end = closing(span.text, i + 1, b'}')?;
            Some((end + 1, span.part(i + 1, end)))
        }
        '}' => None,
        '\\' => {
            let (_, end) = command(span.text, i);
            Some((end, span.part(i, end)))
        }
        '#' => {
            let digit = span.text.as_bytes().get(i + 1)?.wrapping_sub(b'1') as usize;
            Some((i + 2, span.args.get(digit)?.clone()))
        }
        _ => {
            let end = i + ch.len_utf8();
            Some((end, span.part(i, end)))
        }
    }
}

fn script<'a>(span: &Span<'a>, at: usize) -> Option<(usize, Span<'a>)> {
    let (mut end, part) = argument(span, at)?;
    let start = blank(span.text, at);
    let Some(name) = span.text[start..end].strip_prefix('\\') else {
        return Some((end, part));
    };
    if symbol(name).is_some() || !span.text[end..].starts_with('{') {
        return Some((end, part));
    }
    while span.text[end..].starts_with('{') {
        end = closing(span.text, end + 1, b'}')? + 1;
    }
    Some((end, span.part(start, end)))
}

fn option<'a>(span: &Span<'a>, at: usize) -> Option<(usize, Span<'a>)> {
    let i = blank(span.text, at);
    if !span.text[i..].starts_with('[') {
        return None;
    }
    let end = closing(span.text, i + 1, b']')?;
    Some((end + 1, span.part(i + 1, end)))
}

fn hide(span: &Span<'_>, mut at: usize, spec: &str) -> usize {
    for kind in spec.bytes() {
        match kind {
            b'o' => {
                if let Some((next, _)) = option(span, at) {
                    at = next;
                }
            }
            b'p' => {
                let i = blank(span.text, at);
                if span.text[i..].starts_with('(') {
                    at = closing(span.text, i + 1, b')').map_or(at, |end| end + 1);
                }
            }
            _ => {
                let i = blank(span.text, at);
                if span.text[i..].starts_with(['{', '\\', '#']) {
                    match argument(span, i) {
                        Some((next, _)) => at = next,
                        None => return at,
                    }
                }
            }
        }
    }
    at
}

struct Scanner<'a> {
    macros: &'a Macros,
    labels: &'a Labels,
    atoms: Vec<Atom>,
    gap: bool,
    math: bool,
    display: bool,
    operator: Option<usize>,
    picture: Option<usize>,
    braces: usize,
    depth: usize,
    steps: usize,
    limit: usize,
}

impl<'a> Scanner<'a> {
    fn new(macros: &'a Macros, labels: &'a Labels) -> Self {
        Self {
            macros,
            labels,
            atoms: Vec::new(),
            gap: true,
            math: false,
            display: false,
            operator: None,
            picture: None,
            braces: 0,
            depth: 0,
            steps: 0,
            limit: 0,
        }
    }

    fn push(&mut self, ch: char, range: (u32, u32)) {
        if self
            .picture
            .is_some_and(|base| self.braces <= base && !self.math)
        {
            return;
        }
        if self.atoms.len() >= ATOMS {
            return;
        }
        let (atoms, gap, math) = (&mut self.atoms, &mut self.gap, self.math);
        fold(ch, |ch, upper| {
            atoms.push(Atom {
                ch,
                upper,
                math,
                gap: std::mem::take(gap),
                start: range.0,
                end: range.1,
            });
        });
    }

    fn spend(&mut self, cost: usize) -> bool {
        self.steps = self.steps.saturating_add(cost);
        self.depth == 0 || self.steps <= self.limit
    }

    fn emit(&mut self, text: &str, range: (u32, u32)) {
        if !self.spend(text.len()) {
            return;
        }
        for ch in text.chars() {
            if ch.is_whitespace() || ch == '~' {
                self.gap = true;
            } else {
                self.push(ch, range);
            }
        }
    }

    fn raw(&mut self, span: &Span<'a>) {
        if !self.spend(span.text.len()) {
            return;
        }
        for (i, ch) in span.text.char_indices() {
            if ch.is_whitespace() {
                self.gap = true;
            } else {
                self.push(ch, span.range(i, i + ch.len_utf8()));
            }
        }
    }

    fn nested(&mut self, span: &Span<'a>) {
        if self.depth == 0 {
            self.limit = STEPS.min(self.steps.saturating_add(CALL));
        }
        if self.depth < DEPTH {
            self.depth += 1;
            if !self.spend(16 + span.text.len()) {
                self.depth -= 1;
                return;
            }
            let braces = self.braces;
            self.braces += 1;
            self.scan(span);
            self.braces = braces;
            self.depth -= 1;
        }
    }

    fn scan(&mut self, span: &Span<'a>) {
        let text = span.text;
        let bytes = text.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            let ch = text[i..].chars().next().unwrap_or(' ');
            let next = i + ch.len_utf8();
            match ch {
                '\\' => i = self.command(span, i),
                '%' => {
                    i += text[i..].find('\n').map_or(text.len() - i, |end| end + 1);
                    while i < bytes.len() && (bytes[i] == b' ' || bytes[i] == b'\t') {
                        i += 1;
                    }
                }
                '{' => {
                    self.braces += 1;
                    i = next;
                }
                '}' => {
                    self.braces = self.braces.saturating_sub(1);
                    i = next;
                }
                '$' => {
                    let double = text[next..].starts_with('$');
                    self.math = !self.math;
                    self.display = self.math && double;
                    self.operator = None;
                    i = next + double as usize;
                }
                '#' => {
                    let digit = bytes.get(next).map_or(0, |byte| byte.wrapping_sub(b'0'));
                    if (1..=9).contains(&digit) {
                        if let Some(arg) = span.args.get(digit as usize - 1).cloned() {
                            self.nested(&arg);
                        }
                        i = next + 1;
                    } else {
                        i = next;
                    }
                }
                '~' | '&' => {
                    self.gap = true;
                    i = next;
                }
                '^' | '_' if self.math => i = self.scripts(span, i),
                '^' | '_' => i = next,
                '-' if !self.math => {
                    let run = text[i..]
                        .bytes()
                        .take_while(|byte| *byte == b'-')
                        .count()
                        .min(3);
                    self.push('-', span.range(i, i + run));
                    i += run;
                }
                '`' | '\'' if !self.math && text[next..].starts_with(ch) => {
                    self.push('"', span.range(i, next + 1));
                    i = next + 1;
                }
                _ if ch.is_whitespace() => {
                    self.gap = true;
                    i = next;
                }
                _ => {
                    self.push(ch, span.range(i, next));
                    self.operator = None;
                    i = next;
                }
            }
        }
    }

    fn scripts(&mut self, span: &Span<'a>, at: usize) -> usize {
        let text = span.text;
        let operator = self.operator.take().filter(|_| self.display);
        let raised = text[at..].starts_with('^');
        let Some((next, first)) = script(span, at + 1) else {
            return at + 1;
        };
        let other = blank(text, next);
        let second = text[other..]
            .starts_with(if raised { '_' } else { '^' })
            .then(|| script(span, other + 1))
            .flatten();
        let end = second.as_ref().map_or(next, |(next, _)| *next);
        let second = second.map(|(_, span)| span);
        let (above, below) = if raised {
            (Some(first), second)
        } else {
            (second, Some(first))
        };
        let display = std::mem::take(&mut self.display);
        if let Some(above) = above {
            let start = self.atoms.len();
            self.nested(&above);
            if let Some(operator) = operator.filter(|operator| *operator <= start) {
                let count = self.atoms.len() - start;
                self.atoms[operator..].rotate_right(count);
            }
        }
        if let Some(below) = below {
            self.nested(&below);
        }
        self.display = display;
        end
    }

    fn command(&mut self, span: &Span<'a>, at: usize) -> usize {
        let text = span.text;
        let (name, end) = command(text, at);
        let range = span.range(at, end);
        let rest = star(text, end);
        match name {
            "" => return end.max(at + 1),
            " " | "\n" | "," | ";" | ":" | "!" | "/" | "quad" | "qquad" | "enspace" | "hfill"
            | "par" | "newline" | ">" | "thinspace" | "hfil" | "linebreak" | "item" | "\t" => {
                self.gap = true;
                return end;
            }
            "\\" | "tabularnewline" => {
                self.gap = true;
                return option(span, rest).map_or(rest, |(next, _)| next);
            }
            "(" | "[" => {
                self.math = true;
                self.display = name == "[";
                self.operator = None;
                return end;
            }
            ")" | "]" => {
                self.math = false;
                self.operator = None;
                return end;
            }
            "begin" => return self.begin(span, at, end),
            "end" => {
                let Some((next, name)) = argument(span, end) else {
                    return end;
                };
                if is_math(name.text) {
                    self.math = false;
                    self.display = false;
                    self.operator = None;
                }
                if name.text == "tikzpicture" {
                    self.picture = None;
                }
                self.gap = true;
                return next;
            }
            "tikz" => {
                let next = hide(span, end, "o");
                let start = blank(text, next);
                let stop = if text[start..].starts_with('{') {
                    closing(text, start + 1, b'}')
                } else {
                    closing(text, start, b';')
                };
                let Some(stop) = stop else {
                    return next;
                };
                let start = start + text[start..].starts_with('{') as usize;
                let saved = (self.picture, self.braces);
                self.picture = Some(self.braces + 1);
                self.nested(&span.part(start, stop));
                (self.picture, self.braces) = saved;
                return stop + 1;
            }
            "'" | "`" | "^" | "\"" | "~" | "=" | "." | "u" | "v" | "H" | "c" | "d" | "b" | "k"
            | "r" | "t"
                if !self.macros.commands.contains_key(name) =>
            {
                let Some((next, letter)) = argument(span, end) else {
                    return end;
                };
                let first = self.atoms.len();
                self.nested(&letter);
                if let Some(atom) = self.atoms.get_mut(first) {
                    atom.start = atom.start.min(range.0);
                }
                return next;
            }
            "left" | "right" | "middle" | "big" | "Big" | "bigg" | "Bigg" | "bigl" | "bigr"
            | "Bigl" | "Bigr" | "biggl" | "biggr" | "Biggl" | "Biggr" => {
                let i = blank(text, end);
                return if text[i..].starts_with('.') {
                    i + 1
                } else {
                    end
                };
            }
            "displaystyle" => {
                self.display = true;
                return end;
            }
            "frac" | "tfrac" | "binom" => {
                let display = std::mem::take(&mut self.display);
                let mut at = end;
                for _ in 0..2 {
                    let Some((next, part)) = argument(span, at) else {
                        break;
                    };
                    self.nested(&part);
                    at = next;
                }
                self.display = display;
                return at;
            }
            "IfBooleanTF" | "IfBooleanT" | "IfBooleanF" | "IfValueTF" | "IfValueT" | "IfValueF"
            | "IfNoValueTF" | "IfNoValueT" | "IfNoValueF" => {
                let Some((mut at, test)) = argument(span, end) else {
                    return end;
                };
                let set = argument(&test, 0).is_some_and(|(_, value)| !value.text.is_empty());
                let hit = set != name.starts_with("IfNoValue");
                let branches = [(name.contains('T'), hit), (name.ends_with('F'), !hit)];
                for (_, taken) in branches.into_iter().filter(|(present, _)| *present) {
                    let Some((next, part)) = argument(span, at) else {
                        break;
                    };
                    if taken {
                        self.nested(&part);
                    }
                    at = next;
                }
                return at;
            }
            "underset" => {
                let parts = argument(span, end)
                    .and_then(|(next, below)| Some((below, argument(span, next)?)));
                if let Some((below, (next, base))) = parts {
                    self.nested(&base);
                    self.nested(&below);
                    return next;
                }
                return end;
            }
            "text" | "mbox" | "hbox" | "textrm" | "textbf" | "textit" | "textsf" | "texttt"
            | "textsc" | "textnormal" | "intertext" | "shortintertext" | "tag" | "emph" => {
                let Some((next, body)) = argument(span, rest) else {
                    return rest;
                };
                let math = std::mem::take(&mut self.math);
                self.nested(&body);
                self.math = math;
                return next;
            }
            "ensuremath" => {
                let Some((next, body)) = argument(span, end) else {
                    return end;
                };
                let math = std::mem::replace(&mut self.math, true);
                self.nested(&body);
                self.math = math;
                return next;
            }
            "newcommand"
            | "renewcommand"
            | "providecommand"
            | "DeclareRobustCommand"
            | "newenvironment"
            | "renewenvironment" => {
                let next = hide(span, rest, "hooh");
                return if name.ends_with("environment") {
                    hide(span, next, "h")
                } else {
                    next
                };
            }
            "NewDocumentCommand"
            | "RenewDocumentCommand"
            | "DeclareDocumentCommand"
            | "DeclarePairedDelimiter" => return hide(span, rest, "hhh"),
            "DeclareMathOperator" => return hide(span, rest, "hh"),
            "NewDocumentEnvironment" => return hide(span, rest, "hhhh"),
            "def" | "gdef" | "edef" | "xdef" => {
                let next = if text[end..].starts_with('\\') {
                    command(text, end).1
                } else {
                    end
                };
                return match text[next..].find('{') {
                    Some(brace) => hide(span, next + brace, "h"),
                    None => next,
                };
            }
            "let" => {
                let mut next = end;
                for _ in 0..2 {
                    let i = blank(text, next);
                    let i = i + text[i..].starts_with('=') as usize;
                    if text[i..].starts_with('\\') {
                        next = command(text, i).1;
                    }
                }
                return next;
            }
            "iffalse" => {
                return crate::build::end_of_false(text, end, &mut HashMap::new()).unwrap_or(end);
            }
            "verb" => {
                let Some(mark) = text[rest..].chars().next() else {
                    return rest;
                };
                let start = rest + mark.len_utf8();
                let Some(stop) = text[start..].find(mark) else {
                    return start;
                };
                self.raw(&span.part(start, start + stop));
                return start + stop + mark.len_utf8();
            }
            "url" | "path" | "nolinkurl" | "lstinline" | "mintinline" | "code"
                if !self.macros.commands.contains_key(name) =>
            {
                let next = hide(span, end, if name == "mintinline" { "oh" } else { "o" });
                if let Some((next, body)) = argument(span, next) {
                    self.raw(&body);
                    return next;
                }
                return next;
            }
            _ => {}
        }
        if self.depth < DEPTH {
            if name.starts_with("cite") || name.starts_with("Cite") || name.ends_with("cite") {
                return self.cite(span, name, rest, range);
            }
            if matches!(
                name,
                "ref"
                    | "eqref"
                    | "cref"
                    | "Cref"
                    | "autoref"
                    | "pageref"
                    | "nameref"
                    | "subref"
                    | "vref"
                    | "thmref"
                    | "namecref"
                    | "labelcref"
            ) {
                return self.reference(span, name, rest);
            }
            let macros = self.macros;
            if let Some(entry) = macros.commands.get(name) {
                let start = self.atoms.len();
                let next = self.expand(span, entry, end, range);
                self.operator = entry.operator.then_some(start);
                return next;
            }
        }
        if let Some(value) = symbol(name) {
            let start = self.atoms.len();
            self.emit(value, range);
            self.operator = has_limits(name).then_some(start);
            return if name == "sqrt" {
                hide(span, end, "o")
            } else {
                end
            };
        }
        if let Some(spec) = hidden(name) {
            self.gap = true;
            return hide(span, rest, spec);
        }
        rest
    }

    fn expand(
        &mut self,
        span: &Span<'a>,
        entry: &'a Macro,
        end: usize,
        range: (u32, u32),
    ) -> usize {
        let mut at = end;
        let mut args = Vec::with_capacity(entry.args.len());
        for arg in &entry.args {
            let (found, default) = match arg {
                Arg::Token(ch) => {
                    let next = span.text[at..].starts_with(*ch).then(|| at + ch.len_utf8());
                    (next.map(|next| (next, span.part(at, next))), "")
                }
                Arg::Optional(default) => (option(span, at), default.as_str()),
                Arg::Required => match argument(span, at) {
                    Some(found) => (Some(found), ""),
                    None => break,
                },
                Arg::Skipped => (None, ""),
            };
            let (next, value) = found.unwrap_or_else(|| {
                let default = Span {
                    text: default,
                    origin: Origin::Call(range.0, range.1),
                    args: Rc::new(Vec::new()),
                };
                (at, default)
            });
            args.push(value);
            at = next;
        }
        let body = Span {
            text: &entry.body,
            origin: Origin::Call(range.0, range.1),
            args: Rc::new(args),
        };
        let math = self.math;
        self.nested(&body);
        self.math = math;
        at
    }

    fn begin(&mut self, span: &Span<'a>, at: usize, end: usize) -> usize {
        let Some((next, name)) = argument(span, end) else {
            return end;
        };
        let name = name.text;
        self.gap = true;
        let range = span.range(at, next);
        let raw = match name {
            "verbatim" | "Verbatim" | "verbatim*" | "comment" => Some("o"),
            "lstlisting" => Some("o"),
            "minted" => Some("oh"),
            _ => None,
        };
        if let Some(spec) = raw {
            let start = hide(span, next, spec);
            let close = format!("\\end{{{name}}}");
            let stop = span.text[start..]
                .find(&close)
                .map_or(span.text.len(), |stop| start + stop);
            if name != "comment" {
                self.raw(&span.part(start, stop));
            }
            return (stop + close.len()).min(span.text.len());
        }
        if is_math(name) {
            self.math = true;
            self.display = true;
        }
        if name == "tikzpicture" {
            self.picture = Some(self.braces);
        }
        let macros = self.macros;
        if let Some(title) = macros.titles.get(name) {
            self.emit(title, range);
            self.gap = true;
        } else if let Some(title) = match name {
            "proof" => Some("Proof."),
            "abstract" => Some("Abstract"),
            "thebibliography" => Some("References"),
            _ => None,
        } {
            self.emit(title, range);
            self.gap = true;
        }
        hide(span, next, environment(name))
    }

    fn cite(&mut self, span: &Span<'a>, name: &str, at: usize, range: (u32, u32)) -> usize {
        let first = option(span, at);
        let at = first.as_ref().map_or(at, |(next, _)| *next);
        let second = option(span, at);
        let at = second.as_ref().map_or(at, |(next, _)| *next);
        let Some((next, keys)) = argument(span, at) else {
            return at;
        };
        if name == "nocite" {
            return next;
        }
        let (before, after) = match (first, second) {
            (Some(before), Some(after)) => (Some(before.1), Some(after.1)),
            (first, _) => (None, first.map(|first| first.1)),
        };
        self.gap = true;
        self.push('[', range);
        if let Some(before) = before {
            self.nested(&before);
        }
        let labels = self.labels;
        let mut start = 0;
        for key in keys.text.split(',') {
            let trimmed = key.trim();
            let from = start + (key.len() - key.trim_start().len());
            if let Some(texts) = labels.citations.get(trimmed) {
                let range = keys.range(from, from + trimmed.len());
                for text in texts {
                    self.gap = true;
                    self.emit(text, range);
                }
                self.push(',', keys.range(start + key.len(), start + key.len()));
            }
            start += key.len() + 1;
        }
        if let Some(after) = after {
            self.gap = true;
            self.nested(&after);
        }
        self.push(']', range);
        next
    }

    fn reference(&mut self, span: &Span<'a>, name: &str, at: usize) -> usize {
        let at = hide(span, at, "o");
        let Some((next, keys)) = argument(span, at) else {
            return at;
        };
        let labels = self.labels;
        let mut start = 0;
        for key in keys.text.split(',') {
            let trimmed = key.trim();
            let from = start + (key.len() - key.trim_start().len());
            let range = keys.range(from, from + trimmed.len());
            let lookup = |key: &str| labels.references.get(key);
            if (name.to_ascii_lowercase().contains("cref") || name == "autoref")
                && let Some(texts) = lookup(&format!("{trimmed}@cref"))
            {
                self.gap = true;
                self.emit(&texts[0], range);
                self.gap = true;
            }
            if let Some(texts) = lookup(trimmed) {
                let parens = name == "eqref";
                if parens {
                    self.push('(', range);
                }
                let index = match name {
                    "pageref" => 1,
                    "nameref" => 2,
                    _ => 0,
                };
                if let Some(text) = texts.get(index) {
                    let macros = self.macros;
                    let mut scanner = Scanner::new(macros, labels);
                    scanner.depth = DEPTH;
                    scanner.limit = CALL;
                    scanner.scan(&Span::file(text));
                    for atom in scanner.atoms {
                        self.push(atom.ch, range);
                    }
                }
                if parens {
                    self.push(')', range);
                }
            }
            start += key.len() + 1;
        }
        next
    }

    fn bib(&mut self, text: &'a str, entries: &mut HashMap<String, (u32, u32)>) {
        let span = Span::file(text);
        let mut strings: HashMap<String, &'a str> = HashMap::new();
        let mut i = 0;
        while let Some(at) = text[i..].find('@') {
            let start = i + at + 1;
            let Some(brace) = text[start..].find('{') else {
                break;
            };
            let kind = text[start..start + brace].trim().to_ascii_lowercase();
            let open = start + brace + 1;
            if !kind.bytes().all(|byte| byte.is_ascii_alphabetic()) || kind.is_empty() {
                i = start;
                continue;
            }
            let limit = text[open..]
                .find("\n@")
                .map_or(text.len(), |stop| open + stop);
            let end = value_end(&text[..limit], open).unwrap_or(limit);
            i = (end + 1).min(text.len());
            if kind == "comment" || kind == "preamble" {
                continue;
            }
            let first = self.atoms.len() as u32;
            let mut at = open;
            let mut key = "";
            if kind != "string" {
                let comma = text[open..end].find(',').map_or(end, |comma| open + comma);
                key = text[open..comma].trim();
                at = (comma + 1).min(end);
            }
            while let Some(equals) = text[at..end].find('=') {
                let field = text[at..at + equals].trim().trim_start_matches(',').trim();
                let field = field.to_ascii_lowercase();
                let mut value = at + equals + 1;
                loop {
                    value += text[value..end].len() - text[value..end].trim_start().len();
                    let stop = match text.as_bytes().get(value) {
                        Some(b'{') => {
                            value_end(text, value + 1).map(|stop| (value + 1, stop, stop + 1))
                        }
                        Some(b'"') => {
                            closing(text, value + 1, b'"').map(|stop| (value + 1, stop, stop + 1))
                        }
                        _ => {
                            let stop = text[value..end]
                                .find([',', '#', '\n'])
                                .map_or(end, |stop| value + stop);
                            Some((value, stop, stop))
                        }
                    };
                    let Some((from, to, next)) = stop.filter(|(_, to, _)| *to <= end) else {
                        value = end;
                        break;
                    };
                    let body = text[from..to].trim();
                    let bare = from == value;
                    self.gap = true;
                    match field.as_str() {
                        _ if kind == "string" => {
                            strings.insert(field.clone(), &text[from..to]);
                        }
                        "abstract" | "file" | "keywords" | "annote" | "month" | "language"
                        | "timestamp" | "biburl" | "bibsource" | "issn" | "isbn" | "publisher@" => {
                        }
                        "url" | "doi" | "eprint" => self.raw(&span.part(from, to)),
                        _ => {
                            let expansion =
                                strings.get(&body.to_ascii_lowercase()).filter(|_| bare);
                            if let Some(expansion) = expansion {
                                let span = Span {
                                    text: expansion,
                                    origin: Origin::Call(from as u32, to as u32),
                                    args: Rc::new(Vec::new()),
                                };
                                self.math = false;
                                self.nested(&span);
                            } else {
                                self.math = false;
                                self.nested(&span.part(from, to));
                            }
                        }
                    }
                    value = next.min(end);
                    let rest = text[value..end].trim_start();
                    if !rest.starts_with('#') {
                        break;
                    }
                    value += text[value..end].len() - rest.len() + 1;
                }
                at = value.min(end);
            }
            if !key.is_empty() {
                entries.insert(key.to_string(), (first, self.atoms.len() as u32));
            }
        }
    }
}

fn value_end(text: &str, at: usize) -> Option<usize> {
    let mut depth = 0usize;
    for (i, byte) in text.as_bytes()[at..].iter().enumerate() {
        match byte {
            b'{' => depth += 1,
            b'}' if depth == 0 => return Some(at + i),
            b'}' => depth -= 1,
            _ => {}
        }
    }
    None
}

fn has_limits(name: &str) -> bool {
    matches!(
        name,
        "sum"
            | "prod"
            | "coprod"
            | "bigcup"
            | "bigcap"
            | "bigoplus"
            | "bigotimes"
            | "bigvee"
            | "bigwedge"
            | "bigsqcup"
            | "biguplus"
            | "bigodot"
            | "max"
            | "min"
            | "sup"
            | "inf"
            | "lim"
            | "limsup"
            | "liminf"
            | "det"
            | "gcd"
            | "Pr"
    )
}

fn is_math(name: &str) -> bool {
    matches!(
        name.trim_end_matches('*'),
        "equation"
            | "align"
            | "gather"
            | "multline"
            | "eqnarray"
            | "displaymath"
            | "math"
            | "alignat"
            | "flalign"
            | "dmath"
    )
}

impl Labels {
    pub fn read_aux(&mut self, text: &str) {
        let span = Span::file(text);
        for (at, _) in text.match_indices("\\newlabel{") {
            let Some((next, key)) = argument(&span, at + 9) else {
                continue;
            };
            let Some((_, body)) = argument(&span, next) else {
                continue;
            };
            let mut fields = Vec::new();
            if let Some(rest) = key.text.strip_suffix("@cref") {
                let kind = body.text.trim_start_matches('{').trim_start_matches('[');
                let kind = kind.split(']').next().unwrap_or_default();
                fields.push(kind.to_string());
                self.references.insert(format!("{rest}@cref"), fields);
                continue;
            }
            let mut at = 0;
            while let Some((next, field)) = argument(&body, at) {
                fields.push(field.text.to_string());
                at = next;
                if fields.len() == 3 {
                    break;
                }
            }
            self.references.insert(key.text.to_string(), fields);
        }
        for (at, _) in text.match_indices("\\bibcite{") {
            let parsed = argument(&span, at + 8)
                .and_then(|(next, key)| Some((key, argument(&span, next)?.1)));
            let Some((key, body)) = parsed else {
                continue;
            };
            let mut fields = Vec::new();
            if body.text.starts_with('{') {
                let mut at = 0;
                while let Some((next, field)) = argument(&body, at) {
                    fields.push(field.text.trim_matches(['{', '}']).to_string());
                    at = next;
                }
                fields = match fields.as_slice() {
                    [number, year, short, ..] => vec![number.clone(), short.clone(), year.clone()],
                    _ => fields,
                };
            } else {
                fields.push(body.text.to_string());
            }
            self.citations.insert(key.text.to_string(), fields);
        }
    }

    pub fn read_bbl(&mut self, text: &str) {
        for (index, (at, _)) in text.match_indices("\\entry{").enumerate() {
            let Some(key) = text[at + 7..].split('}').next() else {
                continue;
            };
            let entry = text[at..].split("\\endentry").next().unwrap_or_default();
            self.citations
                .entry(key.to_string())
                .or_insert_with(|| vec![printed_key(entry).unwrap_or((index + 1).to_string())]);
        }
    }
}

fn field<'a>(entry: &'a str, name: &str) -> Option<&'a str> {
    let (_, rest) = entry.split_once(&format!("\\field{{{name}}}{{"))?;
    rest.split('}').next()
}

fn printed_key(entry: &str) -> Option<String> {
    if let Some(label) = field(entry, "labelalpha") {
        return Some(label.to_string());
    }
    field(entry, "labeldatesource")?;
    let year = field(entry, "labelyear").or(field(entry, "year"))?;
    let extra = field(entry, "extradate")
        .and_then(|value| value.parse::<u8>().ok())
        .filter(|value| (1..=26).contains(value))
        .map_or(String::new(), |value| {
            char::from(b'a' + value - 1).to_string()
        });
    let source = field(entry, "labelnamesource").unwrap_or("author");
    let (_, names) = entry.split_once(&format!("\\name{{{source}}}{{"))?;
    let names = names.split("\\name{").next()?.split("\\strng{").next()?;
    let names: Vec<String> = names
        .match_indices("family={")
        .filter_map(|(at, start)| {
            let start = at + start.len();
            Some(names[start..closing(names, start, b'}')?].replace(['{', '}'], ""))
        })
        .collect();
    let names = match names.as_slice() {
        [] => return None,
        [name] => name.clone(),
        [first, second] => format!("{first} and {second}"),
        [first, second, third] => format!("{first}, {second}, and {third}"),
        [first, ..] => format!("{first} et al."),
    };
    Some(format!("{names} {year}{extra}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scan(text: &str) -> (Source, String) {
        let mut macros = Macros::default();
        macros.gather(text);
        let mut labels = Labels::default();
        labels.read_aux("\\newlabel{eq:a}{{3}{2}{}{}{}}\\bibcite{k1}{7}\\bibcite{k2}{12}");
        let source = Source::new(
            "a.tex".into(),
            Style::Tex,
            text.to_string(),
            &macros,
            &labels,
        );
        let out = source.atoms.iter().map(|atom| atom.ch).collect();
        (source, out)
    }

    #[test]
    fn prints_what_tex_prints() {
        assert_eq!(scan("An \\emph{A}bc % no\n d").1, "anabcd");
        assert_eq!(scan("Erd\\H{o}s and \\'etude \\\"{u}").1, "erdosandetudeu");
        assert_eq!(scan("``x'' --- y").1, "\"x\"-y");
        assert_eq!(scan("$\\alpha_{i}^2 \\le \\frac{a}{b}$").1, "α2i≤ab");
        assert_eq!(
            scan("see \\eqref{eq:a}, \\cite{k1, k2}").1,
            "see(3),[7,12,]"
        );
        assert_eq!(scan("\\label{x}\\textcolor{red}{a}\\hspace{1em}b").1, "ab");
    }

    #[test]
    fn math_starts_and_ends_where_tex_does() {
        assert_eq!(scan("\\ensuremath{x_i^2} a_b").1, "x2iab");
        let text = "\\begin{subequations}Let $x_i^2$ be.\\begin{equation}y_i^2\\end{equation}\\end{subequations}";
        let source = scan(text).0;
        let set = |math: bool| {
            let atoms = source.atoms.iter().filter(|atom| atom.math == math);
            atoms.map(|atom| atom.ch).collect::<String>()
        };
        assert_eq!(
            (set(false).as_str(), set(true).as_str()),
            ("letbe.", "x2iy2i")
        );
    }

    #[test]
    fn a_macro_that_grows_without_end_is_cut() {
        let names: Vec<String> = ('a'..='n').map(|name| format!("z{name}")).collect();
        let mut text: String = names
            .windows(2)
            .map(|pair| {
                let next = &pair[1];
                format!(
                    "\\newcommand{{\\{}}}{{\\{next}\\{next}\\{next}}}\n",
                    pair[0]
                )
            })
            .collect();
        text += "\\newcommand{\\zn}{x}\n\\za \\emph{after}";
        let out = scan(&text).1;
        assert!(out.len() < 100_000, "{}", out.len());
        assert!(out.ends_with("xafter"));
    }

    #[test]
    fn a_citation_prints_its_authors_and_year() {
        let entry = |key: &str, names: &[&str], fields: &str| {
            let names: Vec<String> = names
                .iter()
                .map(|name| {
                    format!("{{{{hash=x}}{{%\n family={{{name}}},\n familyi={{x}},\n}}}}%\n")
                })
                .collect();
            let names = names.concat();
            format!(
                "\\entry{{{key}}}{{article}}{{}}{{}}\n\\name{{author}}{{9}}{{}}{{%\n{names}}}\n\\strng{{namehash}}{{x}}\n\\field{{labelnamesource}}{{author}}\n{fields}\\name{{editor}}{{1}}{{}}{{family={{No}},}}\n\\endentry\n"
            )
        };
        let year = "\\field{labeldatesource}{}\n\\field{year}{2005}\n";
        let text = [
            entry(
                "a",
                &["Reed"],
                &format!("\\field{{extradate}}{{2}}\n{year}"),
            ),
            entry("b", &["Reed", "{Ash}"], year),
            entry("c", &["Reed", "Ash", "Fern"], year),
            entry("d", &["Reed", "Ash", "Fern", "Moss"], year),
            entry("e", &["Reed"], "\\field{labelalpha}{Ree05}\n"),
            entry("f", &["Reed"], "\\field{year}{2005}\n"),
        ];
        let mut labels = Labels::default();
        labels.read_bbl(&text.concat());
        for (key, printed) in [
            ("a", "Reed 2005b"),
            ("b", "Reed and Ash 2005"),
            ("c", "Reed, Ash, and Fern 2005"),
            ("d", "Reed et al. 2005"),
            ("e", "Ree05"),
            ("f", "6"),
        ] {
            assert_eq!(labels.citations[key], [printed]);
        }
    }

    #[test]
    fn a_starred_delimiter_encloses_its_argument() {
        let text = "\\DeclarePairedDelimiter{\\pair}{(}{)}$\\pair*{x}+\\pair[\\big]{y}+\\pair{z}$";
        assert_eq!(scan(text).1, "(x)+(y)+(z)");
    }

    #[test]
    fn a_document_command_reads_its_specification() {
        let text = "\\NewDocumentCommand{\\both}{s O{max} +m}{#2(\\IfBooleanTF{#1}{u}{v}#3)}\\both{a}!\\both*[b]{c}!";
        assert_eq!(scan(text).1, "max(va)!b(uc)!");
        let text = "\\NewDocumentCommand{\\both}{t+ d<> e{^_} o m}{#6\\IfNoValueTF{#5}{u}{v}}\\both+{a}!\\both[b]{c}!";
        assert_eq!(scan(text).1, "a u!cv!".replace(' ', ""));
    }

    #[test]
    fn a_condition_with_one_branch_prints_only_a_true_one() {
        let text = "\\NewDocumentCommand{\\one}{s o}{\\IfBooleanT{#1}{a}\\IfBooleanF{#1}{b}\\IfValueT{#2}{c}\\IfValueF{#2}{d}\\IfNoValueT{#2}{e}\\IfNoValueF{#2}{f}}\\one!\\one*[x]!";
        assert_eq!(scan(text).1, "bde!acf!");
    }

    #[test]
    fn both_kinds_of_line_ends_print_the_same() {
        let text = "a % no\nb\n\n\\emph{c\nd}\\\\\n$x$ e";
        assert_eq!(scan(text).1, scan(&text.replace('\n', "\r\n")).1);
    }

    #[test]
    fn the_bibliography_is_printed_by_its_own_line_or_the_next() {
        let text = "a\n\\printbibliography\n\n\\appendix\nb\n\\end{document}\n";
        let source = scan(text).0;
        let found: Vec<bool> = (0..9)
            .map(|line| source.prints_bibliography(line))
            .collect();
        let (yes, no) = (true, false);
        assert_eq!(found, [no, yes, yes, yes, no, no, no, no, no]);
    }

    #[test]
    fn a_macro_takes_at_most_nine_arguments() {
        let text = "\\newcommand{\\foo}[99999999999999999]{x}a \\foo";
        assert_eq!(scan(text).1, "ax");
    }

    #[test]
    fn orders_scripts_as_tex_sets_them() {
        assert_eq!(scan("$x_a^b + y^c_d$").1, "xba+ycd");
        assert_eq!(scan("$\\sum_{i}^n x$").1, "σnix");
        assert_eq!(scan("\\[\\sum_{i}^n x_a^b \\min_x\\]").1, "nσixbaminx");
        assert_eq!(scan("$$\\frac{\\sum_i^n}{2}$$").1, "σni2");
        assert_eq!(scan("$L_\\text{ab}^\\text{cd}x$").1, "lcdabx");
    }

    #[test]
    fn a_false_branch_ends_at_its_own_fi() {
        let text = "a \\iffalse b \\figref{x} \\fixme{c} \\ifx\\y\\z d \\fi e \\fi f";
        assert_eq!(scan(text).1, "af");
        assert_eq!(scan("a \\iffalse b % \\fi\n c \\fi d").1, "ad");
        assert_eq!(scan("a \\iffalse b \\else c \\fi d").1, "acd");
    }

    #[test]
    fn an_operator_takes_only_the_scripts_right_after_it() {
        assert_eq!(scan("\\[\\max(a,b)^2\\]").1, "max(a,b)2");
        assert_eq!(scan("\\[\\min f(x)=x^2\\]").1, "minf(x)=x2");
        let text = "\\begin{equation}\\det(A)=0\\end{equation}\nSome prose.\n\\begin{equation}y^2\\end{equation}";
        assert_eq!(scan(text).1, "det(a)=0someprose.y2");
        assert_eq!(scan("\\[\\sum\\]\\[{}^2\\]").1, "σ2");
        assert_eq!(scan("$$\\sum$$ $${}^2$$").1, "σ2");
    }

    #[test]
    fn expands_the_macros_of_the_paper() {
        let text = "\\newcommand{\\n}[1]{\\left\\| #1 \\right\\|_2}\n$\\n{x}$";
        let (source, out) = scan(text);
        assert_eq!(out, "‖x‖2");
        let at = text.rfind('x').unwrap() as u32;
        assert_eq!(source.atoms[1].start, at);
        assert_eq!(source.atoms[0].start, at - 3);
    }

    #[test]
    fn keeps_the_place_of_an_accented_letter() {
        let (source, _) = scan("a\\'{e}b");
        assert_eq!((source.atoms[1].start, source.atoms[1].end), (1, 5));
    }

    #[test]
    fn reads_the_fields_of_a_bib_entry() {
        let text = "@misc{open, title={No End},\n@article{key,\n author = {Ann Bo},\n title = \"A {T}itle\",\n abstract={no},\n year = 2020}\n";
        let source = Source::new(
            "a.bib".into(),
            Style::Bib,
            text.to_string(),
            &Macros::default(),
            &Labels::default(),
        );
        let out: String = source.atoms.iter().map(|atom| atom.ch).collect();
        assert_eq!(out, "noendannboatitle2020");
        assert_eq!(source.entries["key"], (5, 20));
    }
}
