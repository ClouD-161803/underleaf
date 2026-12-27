mod align;
mod edits;
mod parse;
mod source;
mod symbols;
#[cfg(test)]
mod tests;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use crate::build::Kept;
use crate::page::{PageText, Rect};
use align::{Context, File, Grams, PageMap};
use parse::{Record, Records};
use source::{Labels, Macros, Source as Text, Style};

#[derive(Debug)]
pub enum Error {
    Io(std::io::Error),
    Invalid,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Io(error) => error.fmt(f),
            Error::Invalid => f.write_str("The SyncTeX file could not be parsed."),
        }
    }
}

impl std::error::Error for Error {}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Position {
    pub line: u32,
    pub column: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Precision {
    Character,
    Word,
    Line,
}

#[derive(Clone, Copy, Debug)]
pub struct Source<'a> {
    pub path: &'a Path,
    pub position: Position,
    pub text: Option<&'a str>,
}

#[derive(Clone, Copy, Debug)]
pub enum At {
    Glyph(usize),
    Point { x: f32, y: f32 },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spot {
    pub page: usize,
    pub glyph: Option<usize>,
    pub rect: Rect,
    pub precision: Precision,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Origin {
    pub path: PathBuf,
    pub position: Position,
    pub precision: Precision,
}

pub struct SyncTex {
    records: Records,
    sources: Vec<Text>,
    files: HashMap<u32, File>,
    names: HashMap<PathBuf, usize>,
    maps: Mutex<HashMap<usize, Arc<PageMap>>>,
    grams: OnceLock<Grams>,
}

impl SyncTex {
    pub fn open(path: impl AsRef<Path>) -> Result<Self, Error> {
        let records = parse::read(path.as_ref())?;
        let main = records.inputs.get(&1).cloned().unwrap_or_default();
        let folder = main.parent().map(canonical).unwrap_or_default();
        let output = path.as_ref().parent().map(canonical).unwrap_or_default();
        let mut inputs: Vec<(u32, PathBuf)> = records
            .inputs
            .iter()
            .filter(|(_, path)| !in_tree(path))
            .map(|(tag, path)| (*tag, canonical(path)))
            .collect();
        inputs.sort();

        let kept = Kept::of(path.as_ref());
        let mut macros = Macros::default();
        let mut labels = Labels::default();
        let mut texts: HashMap<PathBuf, String> = HashMap::new();
        for (_, path) in &inputs {
            if !texts.contains_key(path)
                && let Some(text) = read_text(path, kept.as_ref())
            {
                texts.insert(path.clone(), text);
            }
        }
        for (_, path) in &inputs {
            let Some(text) = texts.get(path) else {
                continue;
            };
            match extension(path) {
                "aux" => labels.read_aux(text),
                "bbl" => labels.read_bbl(text),
                "out" | "toc" | "lof" | "lot" => {}
                _ => macros.gather(text),
            }
        }

        let mut sources: Vec<Text> = Vec::new();
        let mut names = HashMap::new();
        let mut files = HashMap::new();
        for (tag, path) in &inputs {
            let own = path.starts_with(&folder) && !path.iter().any(is_minted);
            let derived = matches!(
                extension(path),
                "bbl" | "toc" | "lof" | "lot" | "minted" | "ind" | "gls" | "listing" | "vrb"
            );
            if matches!(
                extension(path),
                "aux" | "out" | "sty" | "cls" | "clo" | "cfg" | "def" | "fd" | "nav" | "snm"
            ) {
                continue;
            }
            if derived || !own && path.starts_with(&output) {
                files.insert(*tag, File::Derived);
                continue;
            }
            if let Some(index) = names.get(path) {
                files.insert(*tag, File::Source(*index));
                continue;
            }
            let Some(text) = texts.get(path) else {
                continue;
            };
            let source = Text::new(path.clone(), Style::Tex, text.clone(), &macros, &labels);
            names.insert(path.clone(), sources.len());
            files.insert(*tag, File::Source(sources.len()));
            sources.push(source);
        }
        for path in bibliographies(&sources, &folder) {
            if names.contains_key(&path) {
                continue;
            }
            if let Some(text) = read_text(&path, kept.as_ref()) {
                let source = Text::new(path.clone(), Style::Bib, text, &macros, &labels);
                names.insert(path, sources.len());
                sources.push(source);
            }
        }
        for (tag, path) in &inputs {
            if let ("toc", Some(text)) = (extension(path), texts.get(path)) {
                let lines = heading_lines(text, &sources, &macros, &labels);
                files.insert(*tag, File::Contents(lines));
            }
        }
        for (tag, path) in &inputs {
            if extension(path) != "bbl" {
                continue;
            }
            let Some(text) = texts.get(path) else {
                continue;
            };
            let lines = entry_lines(text, &sources);
            if lines.iter().any(|(_, start, end)| end > start) {
                files.insert(*tag, File::Bibliography(lines));
            } else if path.starts_with(&folder) && text.contains("\\bibitem") {
                let source = Text::new(path.clone(), Style::Tex, text.clone(), &macros, &labels);
                names.insert(path.clone(), sources.len());
                files.insert(*tag, File::Source(sources.len()));
                sources.push(source);
            }
        }
        Ok(Self {
            records,
            sources,
            files,
            names,
            maps: Mutex::default(),
            grams: OnceLock::new(),
        })
    }

    pub fn inputs(&self) -> Vec<PathBuf> {
        self.sources
            .iter()
            .map(|source| source.path.clone())
            .collect()
    }

    pub fn pages(&self, path: &Path, line: u32) -> Vec<usize> {
        self.find(path)
            .map(|source| self.pages_of(source, line as usize))
            .unwrap_or_default()
    }

    pub fn forward(
        &self,
        at: Source<'_>,
        near: Option<usize>,
        mut text: impl FnMut(usize) -> Option<Arc<PageText>>,
    ) -> Option<Spot> {
        let index = self.find(at.path)?;
        let source = &self.sources[index];
        let mut position = match at.text {
            Some(text) => edits::follow(text, &source.text, at.position),
            None => at.position,
        };
        position.line = position.line.min(source.lines.len() as u32 - 1);
        let offset = source.offset(position.line as usize, position.column as usize);
        let mut pages = self.pages_of(index, position.line as usize);
        if let Some(near) = near {
            pages.sort_by_key(|page| page.abs_diff(near));
        }
        let mut best: Option<Candidate> = None;
        let mut next = 0;
        let mut widened = false;
        loop {
            if next == pages.len() {
                if widened || best.as_ref().is_some_and(|(rank, ..)| rank.kind < 3) {
                    break;
                }
                widened = true;
                pages.extend(self.pages_after(index, position.line, &pages));
                continue;
            }
            let page = pages[next];
            next += 1;
            let Some(text) = text(page) else {
                continue;
            };
            let map = self.map(page, &text);
            if let Some((rank, ink)) = nearest(&map, source, index as u32, offset)
                && best.as_ref().is_none_or(|(other, ..)| rank < *other)
            {
                let exact = rank.kind == 0 && rank.distance == 0;
                best = Some((rank, page, ink, map, text));
                if exact {
                    break;
                }
            }
        }
        if let Some((rank, page, ink, map, text)) = best {
            let ink = map.inks[ink as usize];
            let glyph = ink.glyph as usize;
            let precision = match (rank.kind, ink.hit.is_some_and(|hit| hit.exact)) {
                (0 | 1, true) if rank.distance == 0 => Precision::Character,
                (0..=2, _) => Precision::Word,
                _ => Precision::Line,
            };
            return Some(Spot {
                page,
                glyph: Some(glyph),
                rect: text.glyphs[glyph].rect,
                precision,
            });
        }
        self.line_spot(index, position.line)
    }

    pub fn reaches(&self, at: Source<'_>, pages: usize) -> bool {
        let Some(index) = self.find(at.path) else {
            return false;
        };
        let line = match at.text {
            Some(text) => edits::follow(text, &self.sources[index].text, at.position).line,
            None => at.position.line,
        };
        let mine = |record: &&Record| {
            matches!(self.files.get(&record.input), Some(File::Source(other)) if *other == index)
        };
        let pages = self.records.pages.iter().take(pages);
        pages.flatten().filter(mine).any(|record| record.line > line)
    }

    pub fn inverse(
        &self,
        page: usize,
        text: &PageText,
        at: At,
        roots: &[PathBuf],
    ) -> Option<Origin> {
        let map = self.map(page, text);
        let (glyph, share) = match at {
            At::Glyph(glyph) => (glyph, 0.0),
            At::Point { x, y } => under(text, &map, x, y)?,
        };
        let (first, count) = *map.parts.get(glyph)?;
        let ink = if count > 0 {
            first as usize + ((share * count as f32) as usize).min(count as usize - 1)
        } else {
            let order = |glyph: usize| (text.glyphs[glyph].order, glyph);
            map.inks
                .iter()
                .position(|ink| order(ink.glyph as usize) > order(glyph))
                .unwrap_or(map.inks.len().checked_sub(1)?)
        };
        if let Some(hit) = map.inks[ink].hit {
            let precision = if hit.exact && count > 0 {
                Precision::Character
            } else {
                Precision::Word
            };
            return Some(self.origin(hit.source as usize, hit.start, precision, roots));
        }
        let mut end = ink + 1;
        while end < map.inks.len() && !map.starts_word(end) {
            if let Some(hit) = map.inks[end].hit {
                return Some(self.origin(hit.source as usize, hit.start, Precision::Word, roots));
            }
            end += 1;
        }
        let mut start = ink;
        while start > 0 && !map.starts_word(start) {
            start -= 1;
            if let Some(hit) = map.inks[start].hit {
                return Some(self.origin(hit.source as usize, hit.start, Precision::Word, roots));
            }
        }
        let hint = map.hints[glyph]?;
        match self.files.get(&hint.file)? {
            File::Source(index) => {
                let source = &self.sources[*index];
                let line = (hint.high as usize).min(source.lines.len() - 1);
                let offset = source.offset(line, 0);
                let start = source.text[offset as usize..]
                    .lines()
                    .next()
                    .unwrap_or_default();
                let indent = (start.len() - start.trim_start().len()) as u32;
                Some(self.origin(*index, offset + indent, Precision::Line, roots))
            }
            File::Bibliography(lines) | File::Contents(lines) => {
                let (source, start, end) = *lines.get(hint.high as usize)?;
                let atom = self.sources.get(source)?.atoms.get(start as usize);
                let atom = atom.filter(|_| end > start)?;
                Some(self.origin(source, atom.start, Precision::Line, roots))
            }
            File::Derived => None,
        }
    }

    pub fn track(&self, path: &Path, position: Position, current: &str) -> Position {
        match self.find(path) {
            Some(index) => edits::follow(&self.sources[index].text, current, position),
            None => position,
        }
    }

    fn origin(
        &self,
        source: usize,
        offset: u32,
        precision: Precision,
        roots: &[PathBuf],
    ) -> Origin {
        let source = &self.sources[source];
        let line = source.line_of(offset);
        Origin {
            path: spell(&source.path, roots),
            position: Position {
                line: line as u32,
                column: offset - source.lines[line],
            },
            precision,
        }
    }

    fn find(&self, path: &Path) -> Option<usize> {
        self.names.get(&canonical(path)).copied()
    }

    fn map(&self, page: usize, text: &PageText) -> Arc<PageMap> {
        if let Some(map) = self.lock().get(&page) {
            return map.clone();
        }
        let records = self.records.pages.get(page).map_or(&[][..], Vec::as_slice);
        let context = Context {
            sources: &self.sources,
            files: &self.files,
            grams: &|| self.grams.get_or_init(|| Grams::new(&self.sources)),
        };
        let map = Arc::new(PageMap::new(text, records, &context));
        self.lock().insert(page, map.clone());
        map
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<usize, Arc<PageMap>>> {
        self.maps.lock().unwrap_or_else(|error| error.into_inner())
    }

    fn pages_of(&self, index: usize, line: usize) -> Vec<usize> {
        let source = &self.sources[index];
        let mut lines: Vec<(u32, u32, u32)> = Vec::new();
        if source.style == Style::Bib {
            let line = line.min(source.lines.len() - 1);
            let entry = |line: &usize| source.line(*line).starts_with('@');
            let atom = source.first[(0..=line).rev().find(entry).unwrap_or(line)];
            for (file, kind) in &self.files {
                if let File::Bibliography(entries) = kind {
                    for (at, (other, start, end)) in entries.iter().enumerate() {
                        if *other == index && (*start..*end).contains(&atom) {
                            lines.push((*file, at as u32 + 1, at as u32 + 1));
                        }
                    }
                }
            }
            if lines.is_empty() {
                for (file, kind) in &self.files {
                    if let File::Source(other) = kind {
                        for (at, line) in self.sources[*other].text.lines().enumerate() {
                            if line.contains("\\printbibliography") {
                                lines.push((*file, at as u32 + 1, at as u32 + 4));
                            }
                        }
                    }
                }
            }
        } else {
            let line = line.min(source.lines.len() - 1);
            for (file, kind) in &self.files {
                if matches!(kind, File::Source(other) if *other == index) {
                    lines.push((*file, line as u32 + 1, source.close[line] + 1));
                }
            }
        }
        let mut pages: Vec<usize> = Vec::new();
        for (page, records) in self.records.pages.iter().enumerate() {
            let found = records.iter().any(|record| {
                lines.iter().any(|(file, low, high)| {
                    record.input == *file && record.line >= *low && record.line <= *high
                })
            });
            if found {
                pages.push(page);
            }
        }
        for (page, map) in self.lock().iter() {
            if !pages.contains(page) {
                let start = source.offset(line, 0);
                let end = source.offset(line + 1, 0);
                let from = map
                    .places
                    .partition_point(|place| (place.0, place.1) < (index as u32, start));
                if map
                    .places
                    .get(from)
                    .is_some_and(|place| place.0 == index as u32 && place.1 < end)
                {
                    pages.push(*page);
                }
            }
        }
        if pages.is_empty() {
            pages.extend(self.line_spot(index, line as u32).map(|spot| spot.page));
        }
        pages
    }

    fn pages_after(&self, index: usize, line: u32, seen: &[usize]) -> Vec<usize> {
        let near = |record: &Record| {
            (line.saturating_add(1)..line.saturating_add(11)).contains(&record.line)
                && matches!(self.files.get(&record.input), Some(File::Source(other)) if *other == index)
        };
        (0..self.records.pages.len())
            .filter(|page| !seen.contains(page) && self.records.pages[*page].iter().any(near))
            .collect()
    }

    fn line_spot(&self, index: usize, line: u32) -> Option<Spot> {
        let mut best: Option<(u32, usize, Rect)> = None;
        for (page, records) in self.records.pages.iter().enumerate() {
            for record in records {
                if !matches!(self.files.get(&record.input), Some(File::Source(other)) if *other == index)
                {
                    continue;
                }
                let distance = (record.line.max(1) - 1).abs_diff(line);
                if best.as_ref().is_none_or(|(other, ..)| distance < *other) {
                    let rect = Rect {
                        x0: record.x,
                        y0: record.y - record.height.max(8.0),
                        x1: record.x + record.width.max(1.0),
                        y1: record.y + record.depth,
                    };
                    best = Some((distance, page, rect));
                }
            }
        }
        best.map(|(_, page, rect)| Spot {
            page,
            glyph: None,
            rect,
            precision: Precision::Line,
        })
    }
}

type Candidate = (Rank, usize, u32, Arc<PageMap>, Arc<PageText>);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Rank {
    kind: u8,
    distance: u32,
    alone: bool,
    indirect: bool,
    width: u32,
    ink: u32,
}

fn nearest(map: &PageMap, source: &Text, index: u32, offset: u32) -> Option<(Rank, u32)> {
    let from = map.places.partition_point(|place| place.0 < index);
    let to = map.places.partition_point(|place| place.0 <= index);
    let places = &map.places[from..to];
    let at = places.partition_point(|place| place.1 <= offset);
    let line = source.line_of(offset);
    let start = source.offset(line, 0);
    let end = source.offset(line + 1, 0).max(start + 1);
    let mut best: Option<Rank> = None;
    let candidates = places[..at]
        .iter()
        .rev()
        .take_while(|place| place.1 + 4000 > offset)
        .take(400)
        .chain(places[at..].iter().take(8));
    for &(_, low, high, ink) in candidates {
        let hit = map.inks[ink as usize].hit?;
        let inside = low <= offset && offset < high;
        let distance = if inside {
            0
        } else if offset < low {
            low - offset
        } else {
            offset - high + 1
        };
        let between = if offset < low {
            source.text.get(offset as usize..low as usize)
        } else {
            source
                .text
                .get((high as usize).min(offset as usize)..offset as usize)
        };
        let joined = between.is_some_and(|text| !text.contains(char::is_whitespace));
        let kind = if inside {
            hit.direct as u8 ^ 1
        } else if joined {
            2
        } else if low >= start && low < end {
            3
        } else {
            4
        };
        let rank = Rank {
            kind,
            distance,
            alone: is_alone(map, ink as usize),
            indirect: !hit.direct,
            width: high - low,
            ink,
        };
        if best.is_none_or(|other| rank < other) {
            best = Some(rank);
        }
    }
    best.map(|rank| (rank, rank.ink))
}

fn is_alone(map: &PageMap, ink: usize) -> bool {
    let near = |other: Option<usize>| {
        let other = other.and_then(|other| map.inks.get(other)?.hit);
        map.inks[ink].hit.zip(other).is_some_and(|(hit, other)| {
            hit.source == other.source && hit.start.abs_diff(other.start) < 40
        })
    };
    !near(ink.checked_sub(1)) && !near(Some(ink + 1))
}

fn under(text: &PageText, map: &PageMap, x: f32, y: f32) -> Option<(usize, f32)> {
    let mut best: Option<(f32, usize)> = None;
    for (index, glyph) in text.glyphs.iter().enumerate() {
        let rect = &glyph.rect;
        let dx = (rect.x0 - x).max(x - rect.x1).max(0.0);
        let dy = (rect.y0 - y).max(y - rect.y1).max(0.0);
        let center = (y - (rect.y0 + rect.y1) / 2.0).abs() * 0.001;
        let empty = map.parts.get(index).is_none_or(|part| part.1 == 0);
        let distance = dx + 3.0 * dy + center + if empty { 0.1 } else { 0.0 };
        if best.is_none_or(|(other, _)| distance < other) {
            best = Some((distance, index));
        }
    }
    let (distance, index) = best?;
    if distance > 40.0 {
        return None;
    }
    let rect = &text.glyphs[index].rect;
    let share = (x - rect.x0) / (rect.x1 - rect.x0).max(0.01);
    Some((index, share.clamp(0.0, 0.999)))
}

fn heading_lines(
    text: &str,
    sources: &[Text],
    macros: &Macros,
    labels: &Labels,
) -> Vec<(usize, u32, u32)> {
    let mut headings: Vec<(String, (usize, u32, u32))> = Vec::new();
    for (index, source) in sources.iter().enumerate() {
        for (start, end) in source.headings.iter().copied() {
            let title = source.atoms[start as usize..end as usize].iter();
            headings.push((title.map(|atom| atom.ch).collect(), (index, start, end)));
        }
    }
    text.lines()
        .map(|line| {
            let title = source::entry_title(line)?;
            let title = Text::new(PathBuf::new(), Style::Tex, title, macros, labels);
            let title: String = title.atoms.iter().map(|atom| atom.ch).collect();
            let at = headings.iter().position(|(other, _)| *other == title)?;
            Some(headings.remove(at).1)
        })
        .map(Option::unwrap_or_default)
        .collect()
}

fn spell(path: &Path, roots: &[PathBuf]) -> PathBuf {
    let mut best: Option<(usize, PathBuf)> = None;
    for root in roots {
        let real = canonical(root);
        if let Ok(rest) = path.strip_prefix(&real) {
            let length = real.components().count();
            if best.as_ref().is_none_or(|(other, _)| length > *other) {
                let spelled = if rest.as_os_str().is_empty() {
                    root.clone()
                } else {
                    root.join(rest)
                };
                best = Some((length, spelled));
            }
        }
    }
    best.map_or_else(|| path.to_path_buf(), |(_, path)| path)
}

fn canonical(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| parse::normalize(path))
}

fn in_tree(path: &Path) -> bool {
    path.iter().any(|part| {
        let part = part.to_string_lossy();
        part.starts_with("texmf") || part.starts_with("texlive")
    })
}

fn is_minted(part: &std::ffi::OsStr) -> bool {
    part.to_string_lossy().starts_with("_minted")
}

fn extension(path: &Path) -> &str {
    path.extension()
        .and_then(|text| text.to_str())
        .unwrap_or_default()
}

fn read_text(path: &Path, kept: Option<&Kept>) -> Option<String> {
    let bytes = kept
        .and_then(|kept| kept.read(path))
        .or_else(|| std::fs::read(path).ok())
        .filter(|bytes| bytes.len() < 16 << 20)?;
    Some(match String::from_utf8(bytes) {
        Ok(text) => text,
        Err(error) => error
            .into_bytes()
            .iter()
            .map(|byte| *byte as char)
            .collect(),
    })
}

fn bibliographies(sources: &[Text], folder: &Path) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    let mut seen = HashSet::new();
    for source in sources {
        for command in ["\\bibliography{", "\\addbibresource{"] {
            for (at, _) in source.text.match_indices(command) {
                let line = source.offset(source.line_of(at as u32), 0) as usize;
                if source.text[line..at].contains('%') {
                    continue;
                }
                let names = source.text[at + command.len()..].split('}').next();
                for name in names.unwrap_or_default().split(',') {
                    let mut path = folder.join(name.trim());
                    if extension(&path) != "bib" {
                        path = PathBuf::from(format!("{}.bib", path.display()));
                    }
                    let path = canonical(&path);
                    if path.is_file() && seen.insert(path.clone()) {
                        paths.push(path);
                    }
                }
            }
        }
    }
    paths
}

fn entry_lines(text: &str, sources: &[Text]) -> Vec<(usize, u32, u32)> {
    let mut lines = Vec::new();
    let mut entry = (0, 0, 0);
    let mut starts = Vec::new();
    for (at, _) in text.match_indices("\\bibitem") {
        let rest = &text[at + 8..];
        let rest = if rest.starts_with('[') {
            let mut depth = 0;
            let end = rest.char_indices().find(|(_, ch)| {
                match ch {
                    '{' => depth += 1,
                    '}' => depth -= 1,
                    _ => {}
                }
                *ch == ']' && depth == 0
            });
            end.map_or("", |(end, _)| &rest[end + 1..])
        } else {
            rest
        };
        let rest = rest.trim_start_matches(['%', '\n', ' ', '\r']);
        let key = rest
            .strip_prefix('{')
            .and_then(|rest| rest.split('}').next());
        if let Some(key) = key {
            starts.push((at, key.trim()));
        }
    }
    let mut next = 0;
    let mut offset = 0;
    for line in text.split('\n') {
        offset += line.len() + 1;
        while next < starts.len() && starts[next].0 < offset {
            let key = starts[next].1;
            entry = sources
                .iter()
                .enumerate()
                .find_map(|(index, source)| {
                    let (start, end) = source.entries.get(key)?;
                    Some((index, *start, *end))
                })
                .unwrap_or((0, 0, 0));
            next += 1;
        }
        lines.push(entry);
    }
    lines
}
