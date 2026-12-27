use crate::page::{Glyph, PageText, Rect};
use std::ops::Range;

const ASCENT: f32 = 0.75;
const DESCENT: f32 = 0.25;

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Raw {
    pub text: String,
    pub x: f32,
    pub y: f32,
    pub advance: f32,
    pub size: f32,
    pub cos: f32,
    pub sin: f32,
    pub ink: Option<(f32, f32)>,
    pub order: u32,
}

impl Raw {
    fn u0(&self) -> f32 {
        self.x * self.cos + self.y * self.sin
    }

    fn u1(&self) -> f32 {
        self.u0() + self.advance
    }

    fn v(&self) -> f32 {
        self.y * self.cos - self.x * self.sin
    }

    fn blank(&self) -> bool {
        !self.text.is_empty() && self.text.chars().all(char::is_whitespace)
    }

    fn rect(&self, top: f32, bottom: f32) -> Rect {
        let v = self.v();
        let corners = [
            (self.u0(), v - top),
            (self.u1(), v - top),
            (self.u0(), v - bottom),
            (self.u1(), v - bottom),
        ]
        .map(|(u, v)| (u * self.cos - v * self.sin, u * self.sin + v * self.cos));
        let mut rect = Rect {
            x0: f32::MAX,
            y0: f32::MAX,
            x1: f32::MIN,
            y1: f32::MIN,
        };
        for (x, y) in corners {
            rect.x0 = rect.x0.min(x);
            rect.y0 = rect.y0.min(y);
            rect.x1 = rect.x1.max(x);
            rect.y1 = rect.y1.max(y);
        }
        rect
    }
}

#[derive(Clone, Debug)]
struct Segment {
    glyphs: Range<usize>,
    u0: f32,
    u1: f32,
    v: f32,
    size: f32,
    top: f32,
    bottom: f32,
    tall: bool,
    number: bool,
}

impl Segment {
    fn overlap(&self, top: f32, bottom: f32) -> f32 {
        let shared = self.bottom.min(bottom) - self.top.max(top);
        shared / (self.bottom - self.top).min(bottom - top).max(0.1)
    }

    fn beside(&self, other: &Self) -> bool {
        let gap = (self.u0 - other.u1).max(other.u0 - self.u1);
        self.overlap(other.top, other.bottom) > 0.15 && gap < 0.5 * self.size.max(other.size)
    }

    fn stacks(&self, other: &Self) -> bool {
        let em = self.size.max(other.size);
        let gap = (self.top - other.bottom).max(other.top - self.bottom);
        self.tall && (self.u0 - other.u0).abs() < 0.1 * em && gap < 0.2 * em
    }
}

#[derive(Clone, Debug)]
struct Line {
    direction: (f32, f32),
    segments: Vec<Segment>,
    u0: f32,
    u1: f32,
    v: f32,
    size: f32,
    top: f32,
    bottom: f32,
    tall: bool,
}

impl Line {
    fn new(direction: (f32, f32), segment: Segment) -> Self {
        Self {
            direction,
            u0: segment.u0,
            u1: segment.u1,
            v: segment.v,
            size: segment.size,
            top: segment.top,
            bottom: segment.bottom,
            tall: segment.tall,
            segments: vec![segment],
        }
    }

    fn add(&mut self, segment: Segment) {
        self.u0 = self.u0.min(segment.u0);
        self.u1 = self.u1.max(segment.u1);
        if !segment.tall && (self.tall || segment.size > self.size * 1.1) {
            self.v = segment.v;
            self.size = segment.size;
            self.top = segment.top;
            self.bottom = segment.bottom;
            self.tall = false;
        }
        self.segments.push(segment);
    }

    fn level(&self, segment: &Segment) -> bool {
        let em = self.size.max(segment.size);
        !segment.tall && !self.tall && (segment.v - self.v).abs() < 0.15 * em
    }

    fn accepts(&self, segment: &Segment, last: bool) -> bool {
        let em = self.size.max(segment.size);
        let right = segment.u0 - self.u1;
        let left = self.u0 - segment.u1;
        if self.level(segment) {
            let reach = if last { 8.0 } else { 3.0 } * em;
            return (right > -0.5 * em && (right < reach || (last && segment.number)))
                || (left > -0.5 * em && left < reach);
        }
        if segment.u0 < self.u0 - 0.5 * em || right > 1.5 * em {
            return self.limit(segment);
        }
        self.touches(segment) || (last && self.under(segment))
    }

    fn holds(&self, part: &Line) -> bool {
        let gap = (self.top - part.bottom).max(part.top - self.bottom);
        (part.size < 0.85 * self.size && gap < 0.75 * self.size)
            || part.segments.iter().any(|s| self.touches(s))
    }

    fn touches(&self, segment: &Segment) -> bool {
        let beside = |other: &Segment| {
            other.tall && (segment.overlap(other.top, other.bottom) > 0.15 || segment.stacks(other))
        };
        segment.overlap(self.top, self.bottom) > 0.15
            || self.segments.iter().rev().take(8).any(beside)
            || self.limit(segment)
    }

    fn under(&self, segment: &Segment) -> bool {
        let drop = segment.v - self.v;
        let center = (segment.u0 + segment.u1) / 2.0;
        !segment.tall
            && !self.tall
            && segment.size < 0.78 * self.size
            && drop > 0.4 * self.size
            && drop < 1.05 * self.size
            && self.segments.last().is_some_and(|other| {
                (other.v - self.v).abs() < 0.15 * self.size
                    && center > other.u0.max(other.u1 - 3.0 * self.size)
                    && center < other.u1 + 0.5 * self.size
            })
    }

    fn limit(&self, segment: &Segment) -> bool {
        self.segments.iter().rev().take(3).any(|other| {
            let (tall, small) = match (other.tall, segment.tall) {
                (true, false) => (other, segment),
                (false, true) => (segment, other),
                _ => return false,
            };
            let near = 0.7 * small.size;
            small.size < self.size.max(tall.size) * 0.85
                && small.u1 > tall.u0 - 1.5 * tall.size
                && small.u0 < tall.u1 + 1.5 * tall.size
                && small.bottom > tall.top - near
                && small.top < tall.bottom + near
        })
    }
}

fn segments(raws: &[Raw]) -> Vec<((f32, f32), Segment)> {
    let mut out: Vec<((f32, f32), Segment)> = Vec::new();
    for (index, raw) in raws.iter().enumerate() {
        let (u0, u1, v) = (raw.u0(), raw.u1(), raw.v());
        let (top, bottom) = match raw.ink {
            Some((up, down)) => (v - up, v - down),
            None => (v - 0.7 * raw.size, v + 0.2 * raw.size),
        };
        let tall = raw.ink.is_some();
        if let Some((direction, last)) = out.last_mut() {
            let turn = (direction.0 - raw.cos).abs() + (direction.1 - raw.sin).abs();
            let em = last.size.max(raw.size);
            let gap = u0 - last.u1;
            if turn < 0.01
                && !tall
                && !last.tall
                && (v - last.v).abs() < 0.05 * em
                && (raw.size - last.size).abs() < 0.02 * em
                && gap > -em
                && gap < 2.5 * em
                && u0 > last.u0 - 0.3 * em
            {
                last.glyphs.end = index + 1;
                last.u0 = last.u0.min(u0);
                last.u1 = last.u1.max(u1);
                continue;
            }
        }
        out.push((
            (raw.cos, raw.sin),
            Segment {
                glyphs: index..index + 1,
                u0,
                u1,
                v,
                size: raw.size,
                top,
                bottom,
                tall,
                number: false,
            },
        ));
    }
    for (_, segment) in &mut out {
        let glyphs = &raws[segment.glyphs.clone()];
        segment.number = (3..=8).contains(&glyphs.len())
            && glyphs[0].text == "("
            && glyphs[glyphs.len() - 1].text == ")";
    }
    out
}

fn lines(raws: &[Raw]) -> Vec<Line> {
    let mut lines: Vec<Line> = Vec::new();
    for (direction, segment) in segments(raws) {
        let count = lines.len();
        let turned = |line: &Line| {
            (line.direction.0 - direction.0).abs() + (line.direction.1 - direction.1).abs() > 0.01
        };
        let open = |k: usize| lines[k + 1..].iter().all(|part| lines[k].holds(part));
        let near: Vec<usize> = (count.saturating_sub(6)..count)
            .rev()
            .filter(|&k| {
                !turned(&lines[k]) && lines[k].accepts(&segment, k + 1 == count) && open(k)
            })
            .collect();
        let level = near.iter().find(|&&k| lines[k].level(&segment));
        let found = level.or(near.first()).copied();
        let Some(home) = found else {
            lines.push(Line::new(direction, segment));
            continue;
        };
        lines[home].add(segment.clone());
        for between in (home + 1..count).rev() {
            if turned(&lines[between]) {
                continue;
            }
            let (host, part) = (&lines[home], &lines[between]);
            let em = host.size;
            let inside = part.u0 > host.u0 - 0.5 * em && part.u1 < host.u1 + 0.5 * em;
            let touches = part.segments.iter().any(|s| {
                s.overlap(host.top, host.bottom) > 0.15 || host.segments.iter().any(|o| s.beside(o))
            });
            if inside && touches && part.size <= host.size * 1.05 {
                let part = lines.remove(between);
                for segment in part.segments {
                    lines[home].add(segment);
                }
                lines[home].segments.sort_by_key(|s| s.glyphs.start);
            }
        }
        if home > 0 && !turned(&lines[home - 1]) && lines[home].segments.len() < 4 {
            let (part, host) = (&lines[home - 1], &lines[home]);
            let em = host.size;
            let inside = part.u0 > host.u0 - 0.5 * em && part.u1 < host.u1 + 0.5 * em;
            let close = part.segments.iter().all(|s| {
                (s.overlap(host.top, host.bottom) > 0.15 && part.size < host.size * 0.85)
                    || host.limit(s)
            });
            let bridged = part.v < segment.v
                && segment.v < host.v
                && segment.overlap(part.top, part.bottom) > 0.15;
            if inside && (close || bridged) {
                let mut part = lines.remove(home - 1);
                for piece in lines[home - 1].segments.clone() {
                    part.add(piece);
                }
                if bridged {
                    part.v = segment.v;
                    part.top = segment.top;
                    part.bottom = segment.bottom;
                }
                lines[home - 1] = part;
            }
        }
    }
    for line in &mut lines {
        let main: Vec<f32> = line
            .segments
            .iter()
            .filter(|s| !s.tall && (s.v - line.v).abs() < 0.15 * line.size)
            .map(|s| s.u0)
            .collect();
        if main.windows(2).any(|pair| pair[1] < pair[0]) {
            line.segments.sort_by(|a, b| a.u0.total_cmp(&b.u0));
        }
    }
    lines
}

fn paragraphs(lines: &[Line]) -> Vec<Range<usize>> {
    let mut out: Vec<Range<usize>> = Vec::new();
    for index in 0..lines.len() {
        let joined = out.last().is_some_and(|open| {
            let (before, line) = (&lines[index - 1], &lines[index]);
            let turn = (before.direction.0 - line.direction.0).abs()
                + (before.direction.1 - line.direction.1).abs();
            let em = before.size.max(line.size);
            let step = line.v - before.v;
            let shared = before.u1.min(line.u1) - before.u0.max(line.u0);
            if turn > 0.01
                || step < 0.5 * em
                || shared < 0.3 * (before.u1 - before.u0).min(line.u1 - line.u0)
                || (before.size - line.size).abs() > 0.15 * em
            {
                return false;
            }
            let (mut limit, mut left) = (1.75 * em, line.u0);
            if open.len() > 1 {
                let steps = (lines[index - 1].v - lines[open.start].v) / (open.len() - 1) as f32;
                limit = limit.min(steps * 1.25);
                left = lines[open.start + 1..open.end]
                    .iter()
                    .map(|l| l.u0)
                    .fold(f32::MAX, f32::min);
            }
            let indented = line.u0 > left + 0.8 * em || line.u0 < left - 0.8 * em;
            step < limit && !indented
        });
        match out.last_mut() {
            Some(open) if joined => open.end = index + 1,
            _ => out.push(index..index + 1),
        }
    }
    out
}

pub(super) fn layout(width: f32, height: f32, raws: &[Raw]) -> PageText {
    let lines = lines(raws);
    let mut page = PageText {
        width,
        height,
        glyphs: Vec::with_capacity(raws.len()),
        ..Default::default()
    };
    for line in &lines {
        let start = page.glyphs.len();
        let mut word: Option<usize> = None;
        let mut before: Option<&Raw> = None;
        for segment in &line.segments {
            let main = !segment.tall && (segment.v - line.v).abs() < 0.15 * line.size;
            for raw in &raws[segment.glyphs.clone()] {
                let index = page.glyphs.len();
                let apart = before.is_some_and(|last| {
                    let em = last.size.min(raw.size);
                    raw.u0() - last.u1() > 0.16 * em
                        || raw.u1() < last.u0() - 0.1 * em
                        || (raw.v() - last.v()).abs() > 0.9 * last.size.max(raw.size)
                });
                if (raw.blank() || apart)
                    && let Some(first) = word.take()
                {
                    page.words.push(first..index);
                }
                if !raw.blank() && word.is_none() {
                    word = Some(index);
                }
                let (top, bottom) = match raw.ink {
                    Some(ink) => ink,
                    None if main => {
                        let shift = raw.v() - line.v;
                        (ASCENT * line.size + shift, shift - DESCENT * line.size)
                    }
                    None => (ASCENT * raw.size, -DESCENT * raw.size),
                };
                page.glyphs.push(Glyph {
                    text: raw.text.clone(),
                    rect: raw.rect(top, bottom),
                    baseline: raw.y,
                    size: raw.size,
                    order: raw.order,
                });
                before = Some(raw);
            }
        }
        if let Some(first) = word {
            page.words.push(first..page.glyphs.len());
        }
        page.lines.push(start..page.glyphs.len());
    }
    page.paragraphs = paragraphs(&lines)
        .into_iter()
        .map(|span| page.lines[span.start].start..page.lines[span.end - 1].end)
        .collect();
    page
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(text: &str, x: f32, y: f32, size: f32, order: &mut u32) -> Vec<Raw> {
        let mut at = x;
        let mut out = Vec::new();
        for c in text.chars() {
            if c == ' ' {
                at += 0.33 * size;
                continue;
            }
            out.push(Raw {
                text: c.to_string(),
                x: at,
                y,
                advance: 0.5 * size,
                size,
                cos: 1.0,
                sin: 0.0,
                ink: None,
                order: *order,
            });
            *order += 1;
            at += 0.5 * size;
        }
        out
    }

    fn strings(page: &PageText, spans: &[Range<usize>]) -> Vec<String> {
        spans
            .iter()
            .map(|s| page.glyphs[s.clone()].iter().map(|g| &*g.text).collect())
            .collect()
    }

    fn sound(page: &PageText) {
        let all = |spans: &[Range<usize>]| {
            let mut at = 0;
            for span in spans {
                assert_eq!(span.start, at);
                assert!(span.end > span.start);
                at = span.end;
            }
            assert_eq!(at, page.glyphs.len());
        };
        all(&page.lines);
        all(&page.paragraphs);
        for word in &page.words {
            assert!(
                page.lines
                    .iter()
                    .any(|l| l.start <= word.start && word.end <= l.end)
            );
        }
        for line in &page.lines {
            assert!(
                page.paragraphs
                    .iter()
                    .any(|p| p.start <= line.start && line.end <= p.end)
            );
        }
    }

    #[test]
    fn words_lines_and_paragraphs() {
        let mut n = 0;
        let mut raws = run("the first line", 85.0, 100.0, 10.0, &mut n);
        raws.extend(run("second line of it", 70.0, 112.0, 10.0, &mut n));
        raws.extend(run("third line of it", 70.0, 124.0, 10.0, &mut n));
        raws.extend(run("another paragraph", 85.0, 136.0, 10.0, &mut n));
        raws.extend(run("goes on here", 70.0, 148.0, 10.0, &mut n));
        let page = layout(600.0, 800.0, &raws);
        sound(&page);
        assert_eq!(strings(&page, &page.lines).len(), 5);
        assert_eq!(
            strings(&page, &page.words)[..4],
            ["the", "first", "line", "second"]
        );
        assert_eq!(
            strings(&page, &page.paragraphs),
            [
                "thefirstlinesecondlineofitthirdlineofit",
                "anotherparagraphgoesonhere"
            ]
        );
    }

    #[test]
    fn scripts_stay_in_their_word() {
        let mut n = 0;
        let mut raws = run("let x", 70.0, 100.0, 10.0, &mut n);
        raws.extend(run("i", 93.5, 101.5, 7.0, &mut n));
        raws.extend(run("be", 100.5, 100.0, 10.0, &mut n));
        let page = layout(600.0, 800.0, &raws);
        sound(&page);
        assert_eq!(strings(&page, &page.words), ["let", "xi", "be"]);
    }

    #[test]
    fn a_display_fraction_is_one_line_in_source_order() {
        for lead in ["y =", ""] {
            let mut n = 0;
            let mut raws = run(lead, 200.0, 100.0, 10.0, &mut n);
            raws.extend(run("a", 222.0, 93.3, 10.0, &mut n));
            raws.extend(run("b", 222.0, 106.8, 10.0, &mut n));
            raws.extend(run("+c", 230.0, 100.0, 10.0, &mut n));
            let page = layout(600.0, 800.0, &raws);
            sound(&page);
            let expected = format!("{}ab+c", lead.replace(' ', ""));
            assert_eq!(strings(&page, &page.lines), [expected]);
        }
    }

    #[test]
    fn scripts_in_a_fraction_do_not_split_its_line() {
        let mut n = 0;
        let mut raws = run("y =", 200.0, 100.0, 10.0, &mut n);
        raws.extend(run("a", 222.0, 93.2, 10.0, &mut n));
        raws.extend(run("2", 227.0, 89.6, 7.0, &mut n));
        raws.extend(run("b", 224.0, 106.9, 10.0, &mut n));
        raws.extend(run("+c", 234.0, 100.0, 10.0, &mut n));
        let page = layout(600.0, 800.0, &raws);
        sound(&page);
        assert_eq!(strings(&page, &page.lines), ["y=a2b+c"]);

        let mut n = 0;
        let mut raws = run("y =", 200.0, 100.0, 10.0, &mut n);
        raws.extend(run("a", 224.0, 93.2, 10.0, &mut n));
        raws.extend(run("b", 222.0, 106.9, 10.0, &mut n));
        raws.extend(run("i", 227.0, 108.4, 7.0, &mut n));
        raws.extend(run("+c", 234.0, 100.0, 10.0, &mut n));
        let page = layout(600.0, 800.0, &raws);
        sound(&page);
        assert_eq!(strings(&page, &page.lines), ["y=abi+c"]);
    }

    #[test]
    fn a_nested_fraction_does_not_split_its_line() {
        let mut n = 0;
        let mut raws = run("x =", 200.0, 100.0, 10.0, &mut n);
        raws.extend(run("a", 223.0, 88.7, 7.0, &mut n));
        raws.extend(run("b", 223.0, 96.1, 7.0, &mut n));
        raws.extend(run("c", 222.0, 106.9, 10.0, &mut n));
        raws.extend(run("+d", 230.0, 100.0, 10.0, &mut n));
        let page = layout(600.0, 800.0, &raws);
        sound(&page);
        assert_eq!(strings(&page, &page.lines), ["x=bc+d", "a"]);
    }

    #[test]
    fn the_number_of_a_short_display_is_on_its_line() {
        let mut n = 0;
        let mut raws = run("words before the display", 70.0, 100.0, 10.0, &mut n);
        raws.extend(run("x = y", 180.0, 130.0, 10.0, &mut n));
        raws.extend(run("(1)", 400.0, 130.0, 10.0, &mut n));
        raws.extend(run("words after the display", 70.0, 160.0, 10.0, &mut n));
        let page = layout(600.0, 800.0, &raws);
        sound(&page);
        assert_eq!(
            strings(&page, &page.lines),
            ["wordsbeforethedisplay", "x=y(1)", "wordsafterthedisplay"]
        );
        assert_eq!(strings(&page, &page.paragraphs).len(), 3);
    }

    #[test]
    fn a_column_after_a_footnote_is_not_mixed() {
        let mut n = 0;
        let mut raws = Vec::new();
        for (y, size) in [(100.0, 10.0), (112.0, 10.0), (129.0, 8.0), (138.5, 8.0)] {
            raws.extend(run("some words in columns", 70.0, y, size, &mut n));
        }
        for y in [112.0, 124.0] {
            raws.extend(run("some words in columns", 180.0, y, 10.0, &mut n));
        }
        let page = layout(600.0, 800.0, &raws);
        sound(&page);
        assert_eq!(page.lines.len(), 6);
    }

    #[test]
    fn limits_of_a_sum_are_on_its_line() {
        let mut n = 0;
        let mut raws = run("n", 205.0, 87.0, 7.0, &mut n);
        let mut sum = run("S", 200.0, 90.5, 10.0, &mut n);
        sum[0].advance = 14.0;
        sum[0].ink = Some((0.0, -14.0));
        raws.extend(sum);
        raws.extend(run("i=0", 201.0, 112.0, 7.0, &mut n));
        raws.extend(run("x", 216.0, 100.0, 10.0, &mut n));
        let page = layout(600.0, 800.0, &raws);
        sound(&page);
        assert_eq!(strings(&page, &page.lines), ["nSi=0x"]);
    }

    #[test]
    fn a_limit_under_a_word_is_on_its_line() {
        let mut n = 0;
        let mut raws = run("N = min", 200.0, 100.0, 10.0, &mut n);
        raws.extend(run("iS", 220.0, 107.2, 7.0, &mut n));
        raws.extend(run("x", 236.0, 100.0, 10.0, &mut n));
        let page = layout(600.0, 800.0, &raws);
        sound(&page);
        assert_eq!(strings(&page, &page.lines), ["N=miniSx"]);
    }

    #[test]
    fn stacked_bars_are_on_the_line_of_their_formula() {
        let mut n = 0;
        let mut raws = run("y", 200.0, 100.0, 10.0, &mut n);
        for x in [210.0, 230.0] {
            for row in 0..4 {
                let mut bar = run("|", x, 85.5 + 6.0 * row as f32, 10.0, &mut n);
                bar[0].ink = Some((0.0, -6.0));
                raws.extend(bar);
            }
            if x < 220.0 {
                raws.extend(run("x", 218.0, 100.0, 10.0, &mut n));
            }
        }
        let page = layout(600.0, 800.0, &raws);
        sound(&page);
        assert_eq!(strings(&page, &page.lines), ["y||||x||||"]);
    }

    #[test]
    fn two_columns_are_not_mixed() {
        let mut n = 0;
        let mut raws = Vec::new();
        for x in [70.0, 310.0] {
            for row in 0..12 {
                raws.extend(run(
                    "some words in a column",
                    x,
                    100.0 + 12.0 * row as f32,
                    10.0,
                    &mut n,
                ));
            }
        }
        let page = layout(600.0, 800.0, &raws);
        sound(&page);
        assert_eq!(page.lines.len(), 24);
        assert_eq!(page.paragraphs.len(), 2);
    }

    #[test]
    fn short_columns_are_not_mixed() {
        for shift in [0.0, 3.0] {
            for rows in 2..8 {
                let mut n = 0;
                let mut raws = Vec::new();
                for (x, y) in [(70.0, 100.0), (180.0, 100.0 + shift)] {
                    for row in 0..rows {
                        let y = y + 12.0 * row as f32;
                        raws.extend(run("some words in columns", x, y, 10.0, &mut n));
                    }
                }
                let page = layout(600.0, 800.0, &raws);
                sound(&page);
                assert_eq!(page.lines.len(), 2 * rows, "{shift} {rows}");
            }
        }
    }

    #[test]
    fn turned_text_is_one_line() {
        let raws: Vec<Raw> = "label"
            .chars()
            .enumerate()
            .map(|(i, c)| Raw {
                text: c.to_string(),
                x: 50.0,
                y: 300.0 - 5.0 * i as f32,
                advance: 5.0,
                size: 10.0,
                cos: 0.0,
                sin: -1.0,
                ink: None,
                order: i as u32,
            })
            .collect();
        let page = layout(600.0, 800.0, &raws);
        sound(&page);
        assert_eq!(strings(&page, &page.words), ["label"]);
        let rect = page.glyphs[0].rect;
        assert!((rect.y0 - 295.0).abs() < 0.01 && (rect.y1 - 300.0).abs() < 0.01);
        assert!((rect.x0 - 42.5).abs() < 0.01 && (rect.x1 - 52.5).abs() < 0.01);
    }
}
