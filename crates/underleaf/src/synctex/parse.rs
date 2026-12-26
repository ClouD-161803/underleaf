use std::collections::HashMap;
use std::io::Read;
use std::path::{Component, Path, PathBuf};

use super::Error;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    Vertical,
    Horizontal,
    VerticalVoid,
    HorizontalVoid,
    Current,
    Kern,
    Glue,
    Math,
    Rule,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Record {
    pub kind: Kind,
    pub input: u32,
    pub line: u32,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub depth: f32,
}

#[derive(Debug, Default)]
pub(super) struct Records {
    pub inputs: HashMap<u32, PathBuf>,
    pub pages: Vec<Vec<Record>>,
}

#[derive(Clone, Copy)]
struct Raw {
    kind: Kind,
    input: u32,
    line: u32,
    point: (i64, i64),
    size: (i64, i64, i64),
}

enum Item {
    Record(Raw),
    Form(u32, (i64, i64)),
}

pub(super) fn read(path: &Path) -> Result<Records, Error> {
    let bytes = std::fs::read(path).map_err(Error::Io)?;
    let mut content = Vec::new();
    if bytes.starts_with(&[0x1f, 0x8b]) {
        flate2::read::MultiGzDecoder::new(&bytes[..])
            .read_to_end(&mut content)
            .map_err(|_| Error::Invalid)?;
    } else {
        content = bytes;
    }
    parse(&content)
}

pub(super) fn parse(content: &[u8]) -> Result<Records, Error> {
    if !content.starts_with(b"SyncTeX Version:") {
        return Err(Error::Invalid);
    }
    let mut inputs = HashMap::new();
    let mut sheets: Vec<(usize, Vec<Item>)> = Vec::new();
    let mut forms: HashMap<u32, Vec<Item>> = HashMap::new();
    let mut open: Vec<(bool, u32, Vec<Item>)> = Vec::new();
    let mut magnification = 1000.0f64;
    let mut unit = 1.0f64;
    let mut offset = (0.0f64, 0.0f64);
    let mut finished = false;
    let mut last = 0i64;
    for line in content.split(|byte| *byte == b'\n') {
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        let Some((&head, rest)) = line.split_first() else {
            continue;
        };
        if let Some(input) = line.strip_prefix(b"Input:") {
            let Some(colon) = input.iter().position(|byte| *byte == b':') else {
                continue;
            };
            if let Some(tag) = number(&input[..colon]) {
                let name = String::from_utf8_lossy(&input[colon + 1..]);
                inputs.insert(tag as u32, normalize(Path::new(name.as_ref())));
            }
            continue;
        }
        if open.is_empty() {
            let text = std::str::from_utf8(line).unwrap_or_default();
            if let Some(value) = text.strip_prefix("Magnification:") {
                magnification = decimal(value).unwrap_or(magnification);
                continue;
            }
            if let Some(value) = text.strip_prefix("Unit:") {
                unit = decimal(value).unwrap_or(unit);
                continue;
            }
            if let Some(value) = text.strip_prefix("X Offset:") {
                offset.0 = decimal(value).unwrap_or(offset.0);
                continue;
            }
            if let Some(value) = text.strip_prefix("Y Offset:") {
                offset.1 = decimal(value).unwrap_or(offset.1);
                continue;
            }
            if text.starts_with("Postamble:") {
                finished = true;
                continue;
            }
        }
        match head {
            b'{' => open.push((true, number(rest).unwrap_or(0) as u32, Vec::new())),
            b'<' => open.push((false, number(rest).unwrap_or(0) as u32, Vec::new())),
            b'}' | b'>' => {
                if let Some((sheet, tag, items)) = open.pop() {
                    if sheet {
                        sheets.push((tag as usize, items));
                    } else {
                        forms.insert(tag, items);
                    }
                }
            }
            b'f' => {
                if let Some((_, _, items)) = open.last_mut() {
                    let mut fields = Fields { rest, last };
                    if let (Some(tag), Some(point)) = (fields.integer(), fields.point()) {
                        items.push(Item::Form(tag as u32, point));
                    }
                    last = fields.last;
                }
            }
            _ => {
                let kind = match head {
                    b'[' => Kind::Vertical,
                    b'(' => Kind::Horizontal,
                    b'v' => Kind::VerticalVoid,
                    b'h' => Kind::HorizontalVoid,
                    b'x' => Kind::Current,
                    b'k' => Kind::Kern,
                    b'g' => Kind::Glue,
                    b'$' => Kind::Math,
                    b'r' => Kind::Rule,
                    _ => continue,
                };
                let Some((_, _, items)) = open.last_mut() else {
                    continue;
                };
                let mut fields = Fields { rest, last };
                if let Some(raw) = fields.record(kind) {
                    items.push(Item::Record(raw));
                }
                last = fields.last;
            }
        }
    }
    if !finished {
        return Err(Error::Invalid);
    }
    let scale = unit * magnification / 1000.0 / 65781.76;
    let shift = (offset.0 * unit / 65781.76, offset.1 * unit / 65781.76);
    let count = sheets.iter().map(|(page, _)| *page).max().unwrap_or(0);
    let mut pages = vec![Vec::new(); count.min(100_000)];
    for (page, items) in &sheets {
        if let Some(records) = page.checked_sub(1).and_then(|page| pages.get_mut(page)) {
            place(items, &forms, (0, 0), scale, shift, 0, records);
        }
    }
    Ok(Records { inputs, pages })
}

fn place(
    items: &[Item],
    forms: &HashMap<u32, Vec<Item>>,
    origin: (i64, i64),
    scale: f64,
    shift: (f64, f64),
    depth: usize,
    records: &mut Vec<Record>,
) {
    for item in items {
        match item {
            Item::Record(raw) => {
                let size = |value: i64| (value as f64 * scale) as f32;
                records.push(Record {
                    kind: raw.kind,
                    input: raw.input,
                    line: raw.line,
                    x: (raw.point.0.saturating_add(origin.0) as f64 * scale + shift.0) as f32,
                    y: (raw.point.1.saturating_add(origin.1) as f64 * scale + shift.1) as f32,
                    width: size(raw.size.0),
                    height: size(raw.size.1),
                    depth: size(raw.size.2),
                });
            }
            Item::Form(tag, point) => {
                if let Some(items) = forms.get(tag).filter(|_| depth < 8) {
                    let origin = (
                        origin.0.saturating_add(point.0),
                        origin.1.saturating_add(point.1),
                    );
                    place(items, forms, origin, scale, shift, depth + 1, records);
                }
            }
        }
    }
}

struct Fields<'a> {
    rest: &'a [u8],
    last: i64,
}

impl Fields<'_> {
    fn integer(&mut self) -> Option<i64> {
        let end = self
            .rest
            .iter()
            .position(|byte| *byte == b',' || *byte == b':')
            .unwrap_or(self.rest.len());
        let value = number(&self.rest[..end])?;
        self.rest = &self.rest[end..];
        Some(value)
    }

    fn skip(&mut self, separator: u8) -> bool {
        match self.rest.split_first() {
            Some((byte, rest)) if *byte == separator => {
                self.rest = rest;
                true
            }
            _ => false,
        }
    }

    fn point(&mut self) -> Option<(i64, i64)> {
        self.skip(b':').then_some(())?;
        let x = self.integer()?;
        self.skip(b',').then_some(())?;
        if self.skip(b'=') {
            return Some((x, self.last));
        }
        let y = self.integer()?;
        self.last = y;
        Some((x, y))
    }

    fn record(&mut self, kind: Kind) -> Option<Raw> {
        let input = self.integer()? as u32;
        self.skip(b',').then_some(())?;
        let line = self.integer()? as u32;
        if self.skip(b',') {
            self.integer()?;
        }
        let point = self.point()?;
        let mut size = (0, 0, 0);
        if self.skip(b':') {
            size.0 = self.integer().unwrap_or(0);
            if self.skip(b',') {
                size.1 = self.integer().unwrap_or(0);
            }
            if self.skip(b',') {
                size.2 = self.integer().unwrap_or(0);
            }
        }
        Some(Raw {
            kind,
            input,
            line,
            point,
            size,
        })
    }
}

fn number(bytes: &[u8]) -> Option<i64> {
    std::str::from_utf8(bytes).ok()?.trim().parse().ok()
}

fn decimal(text: &str) -> Option<f64> {
    text.trim().parse().ok()
}

pub(super) fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    out.push("..");
                }
            }
            other => out.push(other),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = "SyncTeX Version:1\nInput:1:/a/b.tex\nOutput:pdf\nMagnification:1000\nUnit:1\nX Offset:0\nY Offset:0\nContent:\n<7\ng1,2:9223372036854775807,9223372036854775807\nf7:9223372036854775807,-9223372036854775808\n>\n{1\n[1,1:0,0:100,200,300\nf7:9223372036854775807,9223372036854775807\nx1,3:5,=\n]\n}1\nPostamble:\n";

    #[test]
    fn extreme_places_stay_finite() {
        let records = parse(FILE.as_bytes()).unwrap();
        assert!(records.pages[0].len() > 2);
        for record in &records.pages[0] {
            assert!(record.x.is_finite() && record.y.is_finite());
        }
    }

    #[test]
    fn a_file_cut_short_is_refused() {
        let end = FILE.find("Postamble:").unwrap();
        for at in 0..end {
            assert!(parse(&FILE.as_bytes()[..at]).is_err(), "{at}");
        }
        for at in 0..end {
            let mut bytes = FILE.as_bytes().to_vec();
            bytes.remove(at);
            parse(&bytes).ok();
        }
    }
}
