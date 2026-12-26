use std::ops::Range;

use crate::page::Rect;

use super::Caret;

#[derive(Clone, Debug, PartialEq)]
pub struct SearchMatch {
    pub page: usize,
    pub glyphs: Range<usize>,
    pub rects: Vec<Rect>,
}

fn position(m: &SearchMatch) -> (usize, usize) {
    (m.page, m.glyphs.start)
}

pub(crate) fn match_index_from(matches: &[SearchMatch], from: Caret) -> Option<usize> {
    let idx = matches.partition_point(|m| position(m) < (from.page, from.glyph));
    (!matches.is_empty()).then(|| idx % matches.len())
}

pub(crate) fn step_index(
    matches: &[SearchMatch],
    from: Caret,
    skip_from: bool,
    forward: bool,
    count: usize,
) -> Option<usize> {
    let len = matches.len();
    if len == 0 {
        return None;
    }
    let from = (from.page, from.glyph);
    let step = (count.max(1) - 1) % len;
    Some(if forward {
        let next =
            matches.partition_point(|m| position(m) < from || (skip_from && position(m) == from));
        (next + step) % len
    } else {
        let before = matches.partition_point(|m| position(m) < from);
        (before + 2 * len - 1 - step) % len
    })
}
