use std::ops::Range;

use crate::page::{PageText, Rect};

use super::motion::{self, ASIDE_WEIGHT};

#[derive(Clone, Debug, PartialEq)]
pub struct Link {
    pub rect: Rect,
    pub target: LinkTarget,
}

#[derive(Clone, Debug, PartialEq)]
pub enum LinkTarget {
    Page {
        page: usize,
        x: Option<f32>,
        y: Option<f32>,
    },
    Uri(String),
}

pub(crate) fn find_link_for_rect(links: &[Link], caret: Rect) -> Option<&Link> {
    let cx = (caret.x0 + caret.x1) * 0.5;
    let cy = (caret.y0 + caret.y1) * 0.5;
    let mut best: Option<(&Link, f32, f32)> = None;
    for link in links {
        let r = link.rect;
        let ox = (caret.x1.min(r.x1) - caret.x0.max(r.x0)).max(0.0);
        let oy = (caret.y1.min(r.y1) - caret.y0.max(r.y0)).max(0.0);
        let overlap = ox * oy;
        let contains_center = cx >= r.x0 && cx <= r.x1 && cy >= r.y0 && cy <= r.y1;
        if overlap <= 0.0 && !contains_center {
            continue;
        }
        let area = ((r.x1 - r.x0).max(0.0)) * ((r.y1 - r.y0).max(0.0));
        let better = match best {
            None => true,
            Some((_, best_overlap, best_area)) => {
                overlap > best_overlap + 1e-4
                    || ((overlap - best_overlap).abs() <= 1e-4 && area < best_area)
            }
        };
        if better {
            best = Some((link, overlap, area));
        }
    }
    best.map(|(link, _, _)| link)
}

pub(crate) fn target_glyph_for_destination(
    pt: &PageText,
    x: Option<f32>,
    y: Option<f32>,
) -> Option<usize> {
    if x.is_none() && y.is_none() {
        return (!pt.glyphs.is_empty()).then_some(0);
    }
    let top = y.unwrap_or(0.0);
    let lines: Vec<(Range<usize>, Rect)> = motion::page_lines(pt)
        .into_iter()
        .filter_map(|line| motion::range_rect(pt, &line).map(|r| (line, r)))
        .collect();
    let column = x.and_then(|x| column_at(pt.width * 0.5, x, &lines));
    let mut below: Option<(Range<usize>, f32)> = None;
    let mut nearest: Option<(Range<usize>, f32)> = None;
    for (line, r) in lines {
        if column.is_some_and(|(x0, x1)| r.x1 <= x0 || r.x0 >= x1) {
            continue;
        }
        let dy = (r.y0 + r.y1) * 0.5 - top;
        let dx = x.map_or(0.0, |x| motion::axis_distance(x, r.x0, r.x1));
        let score = dy.abs() + (dx * ASIDE_WEIGHT).min((r.y1 - r.y0) * 0.5);
        let slot = if dy >= 0.0 { &mut below } else { &mut nearest };
        if slot.as_ref().is_none_or(|(_, best)| score < *best) {
            *slot = Some((line, score));
        }
    }
    let (line, _) = below.or(nearest)?;
    match x {
        Some(x) => motion::nearest_glyph_in_line(pt, &line, x, None),
        None => Some(line.start),
    }
}

fn column_at(middle: f32, x: f32, lines: &[(Range<usize>, Rect)]) -> Option<(f32, f32)> {
    let left = lines.iter().filter(|(_, r)| r.x1 <= middle).count();
    let right = lines.iter().filter(|(_, r)| r.x0 >= middle).count();
    let across = lines.len().saturating_sub(left + right);
    let column = if x < middle {
        (f32::NEG_INFINITY, middle)
    } else {
        (middle, f32::INFINITY)
    };
    (3 * left.min(right) > across).then_some(column)
}
