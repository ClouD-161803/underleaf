use std::path::Path;

use serde::{Deserialize, Serialize};
use underleaf::{
    page::{PageText, Rect},
    synctex::At,
};

use crate::paper::Pdf;

const CAPTION: f32 = 60.0;
const LINE: f32 = 4.0;
const INCLUDE: &str = "\\includegraphics";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Switch {
    pub name: Option<String>,
    pub part: usize,
    pub page: usize,
    pub rect: [f32; 4],
}

impl Switch {
    pub fn contains(&self, x: f32, y: f32) -> bool {
        let [x0, y0, x1, y1] = self.rect;
        (x0..=x1).contains(&x) && (y0..=y1).contains(&y)
    }

    pub fn area(&self) -> f32 {
        let [x0, y0, x1, y1] = self.rect;
        (x1 - x0) * (y1 - y0)
    }

    fn overlap(&self, other: &Self) -> f32 {
        let ([a0, b0, a1, b1], [c0, d0, c1, d1]) = (self.rect, other.rect);
        (a1.min(c1) - a0.max(c0)).max(0.0) * (b1.min(d1) - b0.max(d0)).max(0.0)
    }

    fn is(&self, other: &Self) -> bool {
        self.name == other.name
            && if self.name.is_some() {
                self.part == other.part
            } else {
                self.page == other.page && self.overlap(other) > 0.0
            }
    }
}

pub fn toggle(switches: &mut Vec<Switch>, figure: Switch) {
    let known = switches.len();
    switches.retain(|switch| !switch.is(&figure));
    if switches.len() == known {
        switches.push(figure);
    }
}

pub fn indices(figures: &[Switch], switches: &[Switch]) -> Vec<usize> {
    let mut found: Vec<usize> = switches
        .iter()
        .filter_map(|switch| {
            let here = figures.iter().enumerate();
            here.filter(|(_, figure)| figure.is(switch))
                .max_by(|a, b| a.1.overlap(switch).total_cmp(&b.1.overlap(switch)))
        })
        .map(|(index, _)| index)
        .collect();
    found.sort_unstable();
    found.dedup();
    found
}

pub fn on_page(pdf: &Pdf, file: Option<&Path>, page: usize) -> Option<Vec<Switch>> {
    let figures = pdf.document.figures(page).wait().ok()?;
    let text = pdf.document.text(page).wait().ok();
    let mut found: Vec<Switch> = Vec::new();
    for figure in figures.iter() {
        let name = match file {
            Some(file) => stem(&file.to_string_lossy()),
            None => text
                .as_ref()
                .and_then(|text| origin(pdf, page, text, figure.rect)),
        };
        let same = |other: &&Switch| other.name == name;
        let part = found.iter().filter(same).count();
        let Rect { x0, y0, x1, y1 } = figure.rect;
        found.push(Switch {
            name,
            part,
            page,
            rect: [x0, y0, x1, y1],
        });
    }
    Some(found)
}

fn origin(pdf: &Pdf, page: usize, text: &PageText, figure: Rect) -> Option<String> {
    [true, false].into_iter().find_map(|below| {
        let glyph = caption(text, figure, below)?;
        let origin = pdf
            .sync
            .as_ref()?
            .inverse(page, text, At::Glyph(glyph), &[])?;
        let source = std::fs::read(&origin.path).ok()?;
        name(
            &String::from_utf8_lossy(&source),
            origin.position.line as usize,
        )
    })
}

fn caption(text: &PageText, figure: Rect, below: bool) -> Option<usize> {
    let side = |rect: &Rect| {
        let middle = (rect.y0 + rect.y1) / 2.0;
        let gap = if below {
            middle - figure.y1
        } else {
            figure.y0 - middle
        };
        (rect.x1 > figure.x0 && rect.x0 < figure.x1 && gap > 0.0).then_some(gap)
    };
    let places = text.glyphs.iter().filter_map(|glyph| side(&glyph.rect));
    let first = places.min_by(f32::total_cmp)?;
    if first > CAPTION {
        return None;
    }
    let mut line: Vec<usize> = (0..text.glyphs.len())
        .filter(|glyph| side(&text.glyphs[*glyph].rect).is_some_and(|gap| gap - first < LINE))
        .collect();
    line.sort_by(|a, b| {
        let start = |glyph: usize| text.glyphs[glyph].rect.x0;
        start(*a).total_cmp(&start(*b))
    });
    line.get(line.len() / 2).copied()
}

pub fn name(source: &str, line: usize) -> Option<String> {
    let lines: Vec<&str> = source
        .lines()
        .map(uncommented)
        .collect();
    let here = lines.get(line)?;
    let start = lines[..=line]
        .iter()
        .rposition(|line| line.contains("\\begin{figure"));
    let ended = |start: usize| {
        lines[start..line]
            .iter()
            .any(|line| line.contains("\\end{figure"))
    };
    let Some(start) = start.filter(|start| !ended(*start)) else {
        return only(files(here));
    };
    let end = lines[line..]
        .iter()
        .position(|line| line.contains("\\end{figure"))
        .map_or(lines.len(), |end| line + end + 1);
    let float = lines[start..end].join("\n");
    only(files(&float)).or_else(|| {
        let label = float.split("\\label").skip(1).find_map(argument)?;
        Some(label.to_string())
    })
}

fn uncommented(line: &str) -> &str {
    let mut escaped = false;
    let comment = line.char_indices().find(|(_, letter)| {
        let found = *letter == '%' && !escaped;
        escaped = *letter == '\\' && !escaped;
        found
    });
    &line[..comment.map_or(line.len(), |(at, _)| at)]
}

fn only(mut files: Vec<String>) -> Option<String> {
    files.pop().filter(|_| files.is_empty())
}

fn files(text: &str) -> Vec<String> {
    text.split(INCLUDE)
        .skip(1)
        .filter_map(|rest| {
            let rest = rest.trim_start_matches('*').trim_start();
            let rest = match rest.strip_prefix('[') {
                Some(options) => options.split_once(']')?.1,
                None => rest,
            };
            stem(argument(rest)?)
        })
        .collect()
}

fn argument(text: &str) -> Option<&str> {
    let (argument, _) = text.trim_start().strip_prefix('{')?.split_once('}')?;
    Some(argument.trim())
}

fn stem(file: &str) -> Option<String> {
    let file = file.strip_prefix("./").unwrap_or(file);
    Path::new(file).file_stem()?;
    Some(Path::new(file).with_extension("").to_string_lossy().into_owned())
}
