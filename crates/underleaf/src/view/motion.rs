use std::ops::Range;

use crate::page::{Glyph, PageText, Rect};

use super::viewport::Viewport;
use super::{Caret, CaretRects, PageSource};

pub(crate) const ASIDE_WEIGHT: f32 = 0.1;
const NOTE_SCALE: f32 = 0.88;
const COLUMN_RISE: f32 = 3.0;

pub(crate) struct MotionResult {
    pub caret: Caret,
    pub desired_x: Option<f32>,
}

pub fn caret_at(page_text: &PageText, x: f32, y: f32) -> Option<usize> {
    if page_text.glyphs.is_empty() || !(x.is_finite() && y.is_finite()) {
        return None;
    }
    let mut direct: Option<(usize, f32)> = None;
    for (i, g) in page_text.glyphs.iter().enumerate() {
        let r = g.rect;
        if x >= r.x0 && x <= r.x1 && y >= r.y0 && y <= r.y1 {
            let cx = (r.x0 + r.x1) * 0.5;
            let cy = (r.y0 + r.y1) * 0.5;
            let d = (x - cx).hypot(y - cy);
            if direct.is_none_or(|(_, best)| d < best) {
                direct = Some((i, d));
            }
        }
    }
    if let Some((idx, _)) = direct {
        return Some(idx);
    }

    let lines = page_lines(page_text);
    let mut best_line: Option<(Range<usize>, f32)> = None;
    for range in lines {
        let Some(r) = range_rect(page_text, &range) else {
            continue;
        };
        let dx = axis_distance(x, r.x0, r.x1);
        let dy = axis_distance(y, r.y0, r.y1);
        let score = (dy * 2.0).hypot(dx);
        if best_line.as_ref().is_none_or(|(_, best)| score < *best) {
            best_line = Some((range, score));
        }
    }
    let line = best_line.map(|(r, _)| r)?;
    nearest_glyph_in_line(page_text, &line, x, Some(y))
}

pub(crate) fn caret_rects_for(caret: Caret, source: &impl PageSource) -> Option<CaretRects> {
    let pt = source.page_text(caret.page)?;
    if pt.glyphs.is_empty() {
        return None;
    }
    let g_idx = caret.glyph.min(pt.glyphs.len() - 1);
    let caret_rect = range_rect(pt, &(g_idx..g_idx + 1))?;
    let lines = page_lines(pt);
    let line_rect = find_range_index(&lines, g_idx)
        .and_then(|li| range_rect(pt, &lines[li]))
        .unwrap_or(caret_rect);
    Some(CaretRects {
        page: caret.page,
        caret: caret_rect,
        line: line_rect,
    })
}

fn ascending(ranges: &[Range<usize>], n: usize) -> Vec<Range<usize>> {
    let mut from = 0;
    let mut out = Vec::with_capacity(ranges.len());
    for r in ranges {
        let range = r.start.max(from)..r.end.min(n);
        if range.start < range.end {
            from = range.end;
            out.push(range);
        }
    }
    out
}

pub(crate) fn page_lines(pt: &PageText) -> Vec<Range<usize>> {
    let n = pt.glyphs.len();
    if n == 0 {
        return Vec::new();
    }
    let mut out = ascending(&pt.lines, n);
    if out.is_empty() {
        out.push(0..n);
    }
    out
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CharClass {
    Space,
    Word,
    Punct,
}

fn glyph_class(text: &str) -> CharClass {
    if is_space_glyph(text) {
        return CharClass::Space;
    }
    if text.chars().any(|c| c.is_alphanumeric() || c == '_') {
        CharClass::Word
    } else {
        CharClass::Punct
    }
}

pub(crate) fn page_space_words(pt: &PageText) -> Vec<Range<usize>> {
    let n = pt.glyphs.len();
    if n == 0 {
        return Vec::new();
    }
    let mut out = ascending(&pt.words, n);
    if !out.is_empty() {
        return out;
    }
    let mut i = 0;
    while i < n {
        while i < n && is_space_glyph(&pt.glyphs[i].text) {
            i += 1;
        }
        let start = i;
        while i < n && !is_space_glyph(&pt.glyphs[i].text) {
            i += 1;
        }
        if start < i {
            out.push(start..i);
        }
    }
    if out.is_empty() {
        out.push(0..n);
    }
    out
}

pub(crate) fn page_words(pt: &PageText) -> Vec<Range<usize>> {
    let n = pt.glyphs.len();
    if n == 0 {
        return Vec::new();
    }
    let base = page_space_words(pt);
    let mut out = Vec::with_capacity(base.len());
    for range in base {
        let mut i = range.start;
        while i < range.end {
            let class = glyph_class(&pt.glyphs[i].text);
            if class == CharClass::Space {
                i += 1;
                continue;
            }
            let start = i;
            i += 1;
            while i < range.end && glyph_class(&pt.glyphs[i].text) == class {
                i += 1;
            }
            out.push(start..i);
        }
    }
    if out.is_empty() {
        out.push(0..n);
    }
    out
}

pub(crate) fn page_paragraphs(pt: &PageText) -> Vec<Range<usize>> {
    let n = pt.glyphs.len();
    if n == 0 {
        return Vec::new();
    }
    let mut out = ascending(&pt.paragraphs, n);
    if out.is_empty() {
        out.push(0..n);
    }
    out
}

pub(crate) fn first_text_page(source: &impl PageSource) -> Result<Option<usize>, usize> {
    for p in 0..source.page_count() {
        match source.page_text(p) {
            None => return Err(p),
            Some(pt) if !pt.glyphs.is_empty() => return Ok(Some(p)),
            Some(_) => {}
        }
    }
    Ok(None)
}

pub(crate) fn last_text_page(source: &impl PageSource) -> Result<Option<usize>, usize> {
    for p in (0..source.page_count()).rev() {
        match source.page_text(p) {
            None => return Err(p),
            Some(pt) if !pt.glyphs.is_empty() => return Ok(Some(p)),
            Some(_) => {}
        }
    }
    Ok(None)
}

pub(crate) fn next_text_page(
    from: usize,
    source: &impl PageSource,
) -> Result<Option<usize>, usize> {
    for p in (from + 1)..source.page_count() {
        match source.page_text(p) {
            None => return Err(p),
            Some(pt) if !pt.glyphs.is_empty() => return Ok(Some(p)),
            Some(_) => {}
        }
    }
    Ok(None)
}

pub(crate) fn prev_text_page(
    from: usize,
    source: &impl PageSource,
) -> Result<Option<usize>, usize> {
    for p in (0..from).rev() {
        match source.page_text(p) {
            None => return Err(p),
            Some(pt) if !pt.glyphs.is_empty() => return Ok(Some(p)),
            Some(_) => {}
        }
    }
    Ok(None)
}

pub(crate) fn visible_caret(
    viewport: &Viewport,
    source: &impl PageSource,
) -> Result<Option<Caret>, usize> {
    for vp in viewport.visible() {
        if vp.page >= source.page_count() {
            break;
        }
        let pt = source.page_text(vp.page).ok_or(vp.page)?;
        if pt.glyphs.is_empty() {
            continue;
        }
        if let Some(glyph) = first_visible_glyph(pt, vp.visible) {
            return Ok(Some(Caret {
                page: vp.page,
                glyph,
            }));
        }
    }
    Ok(None)
}

pub(crate) fn caret_is_visible(
    caret: Caret,
    viewport: &Viewport,
    source: &impl PageSource,
) -> bool {
    let win_size = viewport.window_size();
    if win_size.width <= 0.0 || win_size.height <= 0.0 {
        return true;
    }
    let Some(rects) = caret_rects_for(caret, source) else {
        return false;
    };
    let Some(win) = viewport.rect_to_window(rects.page, rects.caret) else {
        return false;
    };
    win.x1 > 0.0 && win.x0 < win_size.width && win.y1 > 0.0 && win.y0 < win_size.height
}

fn first_visible_glyph(pt: &PageText, vis: Rect) -> Option<usize> {
    let lines = page_lines(pt);
    let mut best: Option<(usize, f32, f32)> = None;
    for line in lines {
        let Some(lr) = range_rect(pt, &line) else {
            continue;
        };
        if lr.y1 < vis.y0 || lr.y0 > vis.y1 || lr.x1 < vis.x0 || lr.x0 > vis.x1 {
            continue;
        }
        let dy = (lr.y0 - vis.y0).max(0.0);
        let dx = (lr.x0 - vis.x0).max(0.0);
        let Some(glyph) = nearest_visible_glyph_in_line(pt, &line, vis) else {
            continue;
        };
        let better = match best {
            None => true,
            Some((_, bdy, bdx)) => dy < bdy - 1e-3 || ((dy - bdy).abs() <= 1e-3 && dx < bdx),
        };
        if better {
            best = Some((glyph, dy, dx));
        }
    }
    best.map(|(g, _, _)| g)
}

fn nearest_visible_glyph_in_line(pt: &PageText, line: &Range<usize>, vis: Rect) -> Option<usize> {
    let start = line.start.min(pt.glyphs.len());
    let end = line.end.min(pt.glyphs.len());
    let mut best: Option<(usize, f32)> = None;
    for (offset, g) in pt.glyphs[start..end].iter().enumerate() {
        let r = g.rect;
        if r.x1 < vis.x0 || r.x0 > vis.x1 || r.y1 < vis.y0 || r.y0 > vis.y1 {
            continue;
        }
        let dx = (r.x0 - vis.x0).max(0.0);
        if best.is_none_or(|(_, bdx)| dx < bdx) {
            best = Some((start + offset, dx));
        }
    }
    best.map(|(i, _)| i)
}

pub(crate) fn page_in_window(page: usize, viewport: &Viewport) -> bool {
    let win_size = viewport.window_size();
    win_size.width <= 0.0
        || win_size.height <= 0.0
        || viewport.visible().iter().any(|vp| vp.page == page)
}

fn caret_in_window(caret: Caret, viewport: &Viewport, source: &impl PageSource) -> bool {
    if !page_in_window(caret.page, viewport) {
        return false;
    }
    match source.page_text(caret.page) {
        Some(pt) if !pt.glyphs.is_empty() => caret_is_visible(caret, viewport, source),
        _ => true,
    }
}

fn caret_near(
    page: usize,
    glyph: usize,
    source: &impl PageSource,
) -> Result<Option<Caret>, usize> {
    let pt = source.page_text(page).ok_or(page)?;
    if !pt.glyphs.is_empty() {
        return Ok(Some(Caret {
            page,
            glyph: glyph.min(pt.glyphs.len() - 1),
        }));
    }
    if let Some(next) = next_text_page(page, source)? {
        return Ok(Some(Caret {
            page: next,
            glyph: 0,
        }));
    }
    if let Some(prev) = prev_text_page(page, source)? {
        let prev_pt = source.page_text(prev).ok_or(prev)?;
        return Ok(Some(Caret {
            page: prev,
            glyph: prev_pt.glyphs.len() - 1,
        }));
    }
    Ok(None)
}

pub(crate) fn ensure_caret(
    current: Option<Caret>,
    viewport: &Viewport,
    source: &impl PageSource,
) -> Result<Option<Caret>, usize> {
    if let Some(c) = current
        && c.page < source.page_count()
        && caret_in_window(c, viewport, source)
    {
        return caret_near(c.page, c.glyph, source);
    }
    if let Some(vis) = visible_caret(viewport, source)? {
        return Ok(Some(vis));
    }
    match viewport.visible().first() {
        Some(top) if top.page < source.page_count() => caret_near(top.page, 0, source),
        _ => Ok(first_text_page(source)?.map(|p| Caret { page: p, glyph: 0 })),
    }
}

pub(crate) fn glyph_center_x(pt: &PageText, glyph: usize) -> f32 {
    let r = pt.glyphs[glyph].rect;
    (r.x0 + r.x1) * 0.5
}

pub(crate) fn move_horizontal(
    caret: Caret,
    delta: isize,
    source: &impl PageSource,
) -> Result<MotionResult, usize> {
    let pt = source.page_text(caret.page).ok_or(caret.page)?;
    let lines = page_lines(pt);
    let li = find_range_index(&lines, caret.glyph).unwrap_or(0);
    let line = &lines[li];
    let next = if delta < 0 {
        caret
            .glyph
            .saturating_sub(delta.unsigned_abs())
            .max(line.start)
    } else {
        caret.glyph.saturating_add(delta as usize).min(line.end - 1)
    };
    let desired_x = Some(glyph_center_x(pt, next));
    Ok(MotionResult {
        caret: Caret {
            page: caret.page,
            glyph: next,
        },
        desired_x,
    })
}

pub(crate) fn move_line_start(
    caret: Caret,
    source: &impl PageSource,
) -> Result<MotionResult, usize> {
    let pt = source.page_text(caret.page).ok_or(caret.page)?;
    let lines = page_lines(pt);
    let li = find_range_index(&lines, caret.glyph).unwrap_or(0);
    let glyph = lines[li].start;
    Ok(MotionResult {
        caret: Caret {
            page: caret.page,
            glyph,
        },
        desired_x: Some(glyph_center_x(pt, glyph)),
    })
}

pub(crate) fn move_line_end(
    caret: Caret,
    count: usize,
    source: &impl PageSource,
) -> Result<MotionResult, usize> {
    let base = if count > 1 {
        move_vertical(caret, (count - 1) as isize, Some(f32::INFINITY), source)?.caret
    } else {
        caret
    };
    let pt = source.page_text(base.page).ok_or(base.page)?;
    let lines = page_lines(pt);
    let li = find_range_index(&lines, base.glyph).unwrap_or(0);
    let glyph = lines[li].end - 1;
    Ok(MotionResult {
        caret: Caret {
            page: base.page,
            glyph,
        },
        desired_x: Some(f32::INFINITY),
    })
}

pub(crate) fn move_vertical(
    caret: Caret,
    delta: isize,
    desired_x: Option<f32>,
    source: &impl PageSource,
) -> Result<MotionResult, usize> {
    let cur_pt = source.page_text(caret.page).ok_or(caret.page)?;
    let target_x = desired_x.unwrap_or_else(|| glyph_center_x(cur_pt, caret.glyph));
    let mut page = caret.page;
    let cur_lines = page_lines(cur_pt);
    let mut line_idx = find_range_index(&cur_lines, caret.glyph).unwrap_or(0);
    let mut remaining = delta.unsigned_abs();

    if delta > 0 {
        while remaining > 0 {
            let pt = source.page_text(page).ok_or(page)?;
            let lines = page_lines(pt);
            if line_idx + remaining < lines.len() {
                line_idx += remaining;
                remaining = 0;
            } else {
                let left_on_page = lines.len().saturating_sub(1).saturating_sub(line_idx);
                if let Some(next_p) = next_text_page(page, source)? {
                    remaining -= left_on_page + 1;
                    page = next_p;
                    line_idx = 0;
                } else {
                    line_idx = lines.len() - 1;
                    remaining = 0;
                }
            }
        }
    } else if delta < 0 {
        while remaining > 0 {
            if line_idx >= remaining {
                line_idx -= remaining;
                remaining = 0;
            } else {
                if let Some(prev_p) = prev_text_page(page, source)? {
                    remaining -= line_idx + 1;
                    page = prev_p;
                    let pt = source.page_text(page).ok_or(page)?;
                    line_idx = page_lines(pt).len() - 1;
                } else {
                    line_idx = 0;
                    remaining = 0;
                }
            }
        }
    }

    let dest_pt = source.page_text(page).ok_or(page)?;
    let dest_lines = page_lines(dest_pt);
    let line = &dest_lines[line_idx];
    let glyph = if target_x.is_infinite() && target_x.is_sign_positive() {
        line.end - 1
    } else {
        nearest_glyph_in_line(dest_pt, line, target_x, None).unwrap_or(line.start)
    };
    Ok(MotionResult {
        caret: Caret { page, glyph },
        desired_x: Some(target_x),
    })
}

pub(crate) fn move_word_forward(
    caret: Caret,
    count: usize,
    source: &impl PageSource,
) -> Result<MotionResult, usize> {
    let mut page = caret.page;
    let mut glyph = caret.glyph;
    let mut remaining = count.max(1);
    let mut at_page_start = false;
    while remaining > 0 {
        let pt = source.page_text(page).ok_or(page)?;
        let words = page_words(pt);
        let first_idx = if at_page_start {
            0
        } else {
            words.partition_point(|w| w.start <= glyph)
        };
        let avail = words.len() - first_idx;
        if remaining <= avail {
            glyph = words[first_idx + remaining - 1].start;
            break;
        }
        remaining -= avail;
        if let Some(next_p) = next_text_page(page, source)? {
            page = next_p;
            at_page_start = true;
        } else {
            glyph = words.last().map(|w| w.end - 1).unwrap_or(glyph);
            break;
        }
    }
    let pt = source.page_text(page).ok_or(page)?;
    Ok(MotionResult {
        caret: Caret { page, glyph },
        desired_x: Some(glyph_center_x(pt, glyph)),
    })
}

pub(crate) fn move_word_backward(
    caret: Caret,
    count: usize,
    source: &impl PageSource,
) -> Result<MotionResult, usize> {
    let mut page = caret.page;
    let mut glyph = caret.glyph;
    let mut remaining = count.max(1);
    let mut at_page_end = false;
    while remaining > 0 {
        let pt = source.page_text(page).ok_or(page)?;
        let words = page_words(pt);
        let avail = if at_page_end {
            words.len()
        } else {
            words.partition_point(|w| w.start < glyph)
        };
        if remaining <= avail {
            glyph = words[avail - remaining].start;
            break;
        }
        remaining -= avail;
        if let Some(prev_p) = prev_text_page(page, source)? {
            page = prev_p;
            at_page_end = true;
        } else {
            glyph = words.first().map(|w| w.start).unwrap_or(0);
            break;
        }
    }
    let pt = source.page_text(page).ok_or(page)?;
    Ok(MotionResult {
        caret: Caret { page, glyph },
        desired_x: Some(glyph_center_x(pt, glyph)),
    })
}

pub(crate) fn move_word_end(
    caret: Caret,
    count: usize,
    source: &impl PageSource,
) -> Result<MotionResult, usize> {
    let mut page = caret.page;
    let mut glyph = caret.glyph;
    let mut remaining = count.max(1);
    let mut at_page_start = false;
    while remaining > 0 {
        let pt = source.page_text(page).ok_or(page)?;
        let words = page_words(pt);
        let first_idx = if at_page_start {
            0
        } else {
            words.partition_point(|w| w.end - 1 <= glyph)
        };
        let avail = words.len() - first_idx;
        if remaining <= avail {
            glyph = words[first_idx + remaining - 1].end - 1;
            break;
        }
        remaining -= avail;
        if let Some(next_p) = next_text_page(page, source)? {
            page = next_p;
            at_page_start = true;
        } else {
            glyph = words.last().map(|w| w.end - 1).unwrap_or(glyph);
            break;
        }
    }
    let pt = source.page_text(page).ok_or(page)?;
    Ok(MotionResult {
        caret: Caret { page, glyph },
        desired_x: Some(glyph_center_x(pt, glyph)),
    })
}

struct Flow<'a> {
    page: usize,
    pt: &'a PageText,
    paras: Vec<Range<usize>>,
    body: Range<usize>,
}

impl<'a> Flow<'a> {
    fn at(page: usize, source: &'a impl PageSource) -> Result<Self, usize> {
        let pt = source.page_text(page).ok_or(page)?;
        let paras = page_paragraphs(pt);
        let body = body_paragraphs(pt, &paras);
        Ok(Self {
            page,
            pt,
            paras,
            body,
        })
    }

    fn next(&self, source: &'a impl PageSource) -> Result<Option<Self>, usize> {
        let mut page = self.page;
        while let Some(next) = next_text_page(page, source)? {
            let flow = Self::at(next, source)?;
            if !flow.body.is_empty() {
                return Ok(Some(flow));
            }
            page = next;
        }
        Ok(None)
    }

    fn prev(&self, source: &'a impl PageSource) -> Result<Option<Self>, usize> {
        let mut page = self.page;
        while let Some(prev) = prev_text_page(page, source)? {
            let flow = Self::at(prev, source)?;
            if !flow.body.is_empty() {
                return Ok(Some(flow));
            }
            page = prev;
        }
        Ok(None)
    }

    fn index(&self, glyph: usize) -> usize {
        find_range_index(&self.paras, glyph).unwrap_or(0)
    }

    fn start(&self, para: usize) -> usize {
        self.paras.get(para).map_or(0, |p| p.start)
    }

    fn goes_on_in(&self, next: &Self) -> bool {
        !self.body.is_empty()
            && !next.body.is_empty()
            && continues(
                self.pt,
                &self.paras[self.body.end - 1],
                next.pt,
                &next.paras[next.body.start],
            )
    }
}

pub(crate) fn move_paragraph_forward(
    caret: Caret,
    count: usize,
    source: &impl PageSource,
) -> Result<MotionResult, usize> {
    let mut flow = Flow::at(caret.page, source)?;
    let mut glyph = caret.glyph;
    'steps: for _ in 0..count.max(1) {
        let next = (flow.index(glyph) + 1).max(flow.body.start);
        if next < flow.body.end {
            glyph = flow.start(next);
            continue;
        }
        loop {
            let Some(next) = flow.next(source)? else {
                let end = match flow.body.end.checked_sub(1) {
                    Some(last) if !flow.body.is_empty() => flow.paras[last].end - 1,
                    _ => 0,
                };
                glyph = if flow.page == caret.page {
                    end.max(caret.glyph)
                } else {
                    end
                };
                break 'steps;
            };
            let first = next.body.start + usize::from(flow.goes_on_in(&next));
            flow = next;
            if first < flow.body.end {
                glyph = flow.start(first);
                break;
            }
        }
    }
    Ok(MotionResult {
        caret: Caret {
            page: flow.page,
            glyph,
        },
        desired_x: Some(glyph_center_x(flow.pt, glyph)),
    })
}

pub(crate) fn move_paragraph_backward(
    caret: Caret,
    count: usize,
    source: &impl PageSource,
) -> Result<MotionResult, usize> {
    let mut flow = Flow::at(caret.page, source)?;
    let mut glyph = caret.glyph;
    for _ in 0..count.max(1) {
        let from = (flow.page, glyph);
        let para = flow.index(glyph);
        (flow, glyph) = logical_paragraph_start(flow, para, source)?;
        if (flow.page, glyph) < from {
            continue;
        }
        let end = flow.index(glyph).min(flow.body.end);
        let para = if end > flow.body.start {
            end - 1
        } else if let Some(prev) = flow.prev(source)? {
            flow = prev;
            flow.body.end - 1
        } else {
            glyph = 0;
            break;
        };
        (flow, glyph) = logical_paragraph_start(flow, para, source)?;
    }
    Ok(MotionResult {
        caret: Caret {
            page: flow.page,
            glyph,
        },
        desired_x: Some(glyph_center_x(flow.pt, glyph)),
    })
}

fn logical_paragraph_start<'a>(
    mut flow: Flow<'a>,
    mut para: usize,
    source: &'a impl PageSource,
) -> Result<(Flow<'a>, usize), usize> {
    while para == flow.body.start
        && let Some(prev) = flow.prev(source)?
        && prev.goes_on_in(&flow)
    {
        para = prev.body.end - 1;
        flow = prev;
    }
    let glyph = flow.start(para);
    Ok((flow, glyph))
}

pub(crate) fn half_page_caret(
    base: Caret,
    desired_x: Option<f32>,
    delta: f32,
    before: &Viewport,
    after: &Viewport,
    source: &impl PageSource,
) -> Result<Option<MotionResult>, usize> {
    let base_pt = source.page_text(base.page).ok_or(base.page)?;
    let Some(last) = base_pt.glyphs.len().checked_sub(1) else {
        return Ok(None);
    };
    let base_glyph = base.glyph.min(last);
    let base_x = glyph_center_x(base_pt, base_glyph);
    let target_x = desired_x.unwrap_or(base_x);
    let column_x = if target_x.is_finite() {
        target_x
    } else {
        base_x
    };
    let lines = page_lines(base_pt);
    let Some(line) = find_range_index(&lines, base_glyph).map(|i| &lines[i]) else {
        return Ok(None);
    };
    let target_y = line_doc_mid_y(before, base.page, base_pt, line) + delta;
    let top = after.scroll().1;
    let bottom = top + after.window_size().height;

    let mut best: Option<(Caret, bool, f32)> = None;
    for visible in after.visible() {
        let page = visible.page;
        if page >= source.page_count() {
            break;
        }
        let pt = source.page_text(page).ok_or(page)?;
        let page_top = after.page_doc_top(page).unwrap_or(0.0);
        for line in page_lines(pt) {
            let Some(r) = range_rect(pt, &line) else {
                continue;
            };
            let y0 = page_top + r.y0 * after.scale();
            let y1 = page_top + r.y1 * after.scale();
            if y1 <= top || y0 >= bottom {
                continue;
            }
            let cut = y0 < top || y1 > bottom;
            let aside = axis_distance(column_x, r.x0, r.x1) * after.scale();
            let distance = ((y0 + y1) * 0.5 - target_y).abs() + aside * ASIDE_WEIGHT;
            let better = best.is_none_or(|(_, best_cut, best_distance)| {
                (cut, distance) < (best_cut, best_distance)
            });
            if better {
                let glyph = if target_x == f32::INFINITY {
                    line.end - 1
                } else {
                    nearest_glyph_in_line(pt, &line, target_x, None).unwrap_or(line.start)
                };
                best = Some((Caret { page, glyph }, cut, distance));
            }
        }
    }
    Ok(best.map(|(caret, _, _)| MotionResult {
        caret,
        desired_x: Some(target_x),
    }))
}

pub(crate) fn half_page_delta(viewport: &Viewport, down: bool, count: usize) -> f32 {
    let win_h = if viewport.window_size().height > 0.0 {
        viewport.window_size().height
    } else {
        600.0
    };
    let delta = win_h * 0.5 * (count.max(1) as f32);
    if down { delta } else { -delta }
}

fn paragraph_words(pt: &PageText, para: &Range<usize>) -> Vec<String> {
    page_space_words(pt)
        .into_iter()
        .filter(|w| w.start >= para.start && w.end <= para.end)
        .map(|w| pt.glyphs[w].iter().map(|g| g.text.trim()).collect())
        .collect()
}

fn is_folio(word: &str) -> bool {
    let digits = word.trim_start_matches(|c: char| c.is_ascii_uppercase());
    word.len() - digits.len() <= 2
        && !digits.is_empty()
        && digits.chars().all(|c| c.is_ascii_digit())
}

pub(crate) fn is_page_number_paragraph(pt: &PageText, para: &Range<usize>) -> bool {
    let words = paragraph_words(pt, para);
    words.len() == 1 && is_folio(&words[0])
}

fn is_single_line(pt: &PageText, para: &Range<usize>) -> bool {
    page_lines(pt)
        .iter()
        .filter(|l| l.start < para.end && l.end > para.start)
        .count()
        == 1
}

fn ends_a_sentence(pt: &PageText, para: &Range<usize>) -> bool {
    pt.glyphs[para.clone()]
        .iter()
        .rev()
        .find_map(|g| g.text.trim_end().chars().next_back())
        .is_some_and(|c| matches!(c, '.' | ',' | ':' | ';' | '!' | '?'))
}

fn running_head_len(pt: &PageText, paras: &[Range<usize>], has_foot: bool) -> usize {
    let Some(mut row) = paras.first().and_then(|p| range_rect(pt, p)) else {
        return 0;
    };
    let mut size = 0.0f32;
    let mut numbered = false;
    let mut lone_number = false;
    let mut sentence = false;
    let mut letters = false;
    let mut len = 0;
    for para in paras {
        let Some(r) = range_rect(pt, para) else {
            return 0;
        };
        if r.y0 >= row.y1 || r.y1 <= row.y0 || !is_single_line(pt, para) {
            break;
        }
        row.y1 = row.y1.max(r.y1);
        size = size.max(middle_size(&pt.glyphs[para.clone()]));
        let words = paragraph_words(pt, para);
        numbered |= [words.first(), words.last()]
            .into_iter()
            .flatten()
            .any(|w| is_folio(w));
        lone_number |= is_page_number_paragraph(pt, para);
        sentence |= ends_a_sentence(pt, para);
        letters |= words.iter().any(|w| w.chars().any(char::is_alphabetic));
        len += 1;
    }
    let Some(below) = paras.get(len).and_then(|p| range_rect(pt, p)) else {
        return 0;
    };
    let room = if numbered {
        match (has_foot, lone_number) {
            (true, _) => return 0,
            (false, true) => 1.0,
            (false, false) => 1.4,
        }
    } else if letters && !sentence {
        2.0
    } else {
        return 0;
    };
    let is_head = size > 0.0
        && size <= 1.05 * middle_size(&pt.glyphs)
        && row.y1 <= 0.2 * pt.height
        && below.y0 - row.y1 >= room * size;
    if is_head { len } else { 0 }
}

pub(crate) fn text_paragraphs(pt: &PageText, paras: &[Range<usize>]) -> Range<usize> {
    let end = match paras.last() {
        Some(last) if is_page_number_paragraph(pt, last) => paras.len() - 1,
        _ => paras.len(),
    };
    running_head_len(pt, &paras[..end], end < paras.len())..end
}

fn middle_size(glyphs: &[Glyph]) -> f32 {
    let mut sizes: Vec<f32> = glyphs.iter().map(|g| g.size).collect();
    sizes.sort_by(f32::total_cmp);
    sizes.get(sizes.len() / 2).copied().unwrap_or(0.0)
}

pub(crate) fn body_paragraphs(pt: &PageText, paras: &[Range<usize>]) -> Range<usize> {
    let text = text_paragraphs(pt, paras);
    let note_size = NOTE_SCALE * middle_size(&pt.glyphs);
    let small = paras[text.clone()]
        .iter()
        .rev()
        .take_while(|p| middle_size(&pt.glyphs[(*p).clone()]) < note_size)
        .count();
    let end = (text.end - small..text.end)
        .find(|&i| starts_with_a_mark(pt, &paras[i]))
        .unwrap_or(text.end);
    if end > text.start {
        text.start..end
    } else {
        text
    }
}

fn starts_with_a_mark(pt: &PageText, para: &Range<usize>) -> bool {
    pt.glyphs[para.clone()]
        .iter()
        .find_map(|g| g.text.trim_start().chars().next())
        .is_some_and(|c| c.is_ascii_digit() || "*\u{2217}\u{2020}\u{2021}\u{a7}\u{b6}".contains(c))
}

pub(crate) fn continues_onto_next_page(prev_pt: &PageText, next_pt: &PageText) -> bool {
    let prev_paras = page_paragraphs(prev_pt);
    let next_paras = page_paragraphs(next_pt);
    let prev_text = text_paragraphs(prev_pt, &prev_paras);
    let next_text = text_paragraphs(next_pt, &next_paras);
    if prev_text.is_empty() || next_text.is_empty() {
        return false;
    }
    continues(
        prev_pt,
        &prev_paras[prev_text.end - 1],
        next_pt,
        &next_paras[next_text.start],
    )
}

pub(crate) fn continues_in_next_column(
    pt: &PageText,
    last_para: &Range<usize>,
    first_para: &Range<usize>,
) -> bool {
    let (Some(last), Some(first)) = (range_rect(pt, last_para), range_rect(pt, first_para)) else {
        return false;
    };
    let last_line = page_lines(pt)
        .into_iter()
        .rfind(|l| l.start < last_para.end)
        .and_then(|l| range_rect(pt, &l));
    let rise = COLUMN_RISE * middle_size(&pt.glyphs[last_para.clone()]);
    last_line.is_some_and(|l| l.y0 - first.y0 > rise)
        && first.x0 >= last.x1
        && continues(pt, last_para, pt, first_para)
}

fn continues(
    prev_pt: &PageText,
    last_para: &Range<usize>,
    next_pt: &PageText,
    first_para: &Range<usize>,
) -> bool {
    let prev_last = prev_pt.glyphs[last_para.clone()]
        .iter()
        .rev()
        .find(|g| !is_space_glyph(&g.text));
    let next_first = next_pt.glyphs[first_para.clone()]
        .iter()
        .find(|g| !is_space_glyph(&g.text));
    let (Some(prev_g), Some(next_g)) = (prev_last, next_first) else {
        return false;
    };
    if prev_g.size > 0.0 && next_g.size > 0.0 {
        let max_s = prev_g.size.max(next_g.size);
        if (prev_g.size - next_g.size).abs() > max_s * 0.2 {
            return false;
        }
    }
    let last_ch = prev_g.text.trim_end().chars().last();
    match last_ch {
        Some('-' | '\u{00AD}' | '\u{2010}') => true,
        Some('.' | '!' | '?') => {
            let next_lines: Vec<Range<usize>> = page_lines(next_pt)
                .into_iter()
                .filter(|l| l.start >= first_para.start && l.end <= first_para.end)
                .collect();
            if next_lines.len() < 2 {
                return false;
            }
            let (Some(r0), Some(r1)) = (
                range_rect(next_pt, &next_lines[0]),
                range_rect(next_pt, &next_lines[1]),
            ) else {
                return false;
            };
            if r0.x0 > r1.x0 + 3.0 {
                return false;
            }
            let prev_lines: Vec<Range<usize>> = page_lines(prev_pt)
                .into_iter()
                .filter(|l| l.start >= last_para.start && l.end <= last_para.end)
                .collect();
            if prev_lines.len() < 2 {
                return false;
            }
            let max_w = prev_lines
                .iter()
                .filter_map(|l| range_rect(prev_pt, l))
                .map(|r| r.x1 - r.x0)
                .fold(0.0f32, f32::max);
            let last_w = prev_lines
                .last()
                .and_then(|l| range_rect(prev_pt, l))
                .map(|r| r.x1 - r.x0)
                .unwrap_or(0.0);
            max_w > 0.0 && last_w >= max_w * 0.85
        }
        Some(_) => true,
        None => false,
    }
}

fn line_doc_mid_y(viewport: &Viewport, page: usize, pt: &PageText, line: &Range<usize>) -> f32 {
    let page_top = viewport.page_doc_top(page).unwrap_or(0.0);
    let r = range_rect(pt, line).unwrap_or_default();
    page_top + ((r.y0 + r.y1) * 0.5) * viewport.scale()
}

pub(crate) fn range_rect(pt: &PageText, range: &Range<usize>) -> Option<Rect> {
    let start = range.start.min(pt.glyphs.len());
    let end = range.end.min(pt.glyphs.len());
    if start >= end {
        return None;
    }
    let mut x0 = f32::INFINITY;
    let mut y0 = f32::INFINITY;
    let mut x1 = f32::NEG_INFINITY;
    let mut y1 = f32::NEG_INFINITY;
    for g in &pt.glyphs[start..end] {
        x0 = x0.min(g.rect.x0);
        y0 = y0.min(g.rect.y0);
        x1 = x1.max(g.rect.x1);
        y1 = y1.max(g.rect.y1);
    }
    let finite = [x0, y0, x1, y1].iter().all(|v| v.is_finite());
    finite.then_some(Rect { x0, y0, x1, y1 })
}

pub(crate) fn find_range_index(ranges: &[Range<usize>], glyph: usize) -> Option<usize> {
    if ranges.is_empty() {
        return None;
    }
    let idx = ranges.partition_point(|r| r.end <= glyph);
    Some(idx.min(ranges.len() - 1))
}

pub(crate) fn nearest_glyph_in_line(
    pt: &PageText,
    line: &Range<usize>,
    x: f32,
    y: Option<f32>,
) -> Option<usize> {
    let start = line.start.min(pt.glyphs.len());
    let end = line.end.min(pt.glyphs.len());
    if start >= end {
        return None;
    }
    let mut best: Option<(usize, f32, f32, f32)> = None;
    for (offset, glyph) in pt.glyphs[start..end].iter().enumerate() {
        let i = start + offset;
        let r = glyph.rect;
        let dx = axis_distance(x, r.x0, r.x1);
        let cx = ((r.x0 + r.x1) * 0.5 - x).abs();
        let dy = y.map_or(0.0, |yy| axis_distance(yy, r.y0, r.y1));
        let better = match best {
            None => true,
            Some((_, bdx, bcx, bdy)) => {
                dx < bdx - 1e-4
                    || ((dx - bdx).abs() <= 1e-4
                        && (cx < bcx - 1e-4 || ((cx - bcx).abs() <= 1e-4 && dy < bdy)))
            }
        };
        if better {
            best = Some((i, dx, cx, dy));
        }
    }
    best.map(|(i, _, _, _)| i)
}

pub(crate) fn axis_distance(v: f32, lo: f32, hi: f32) -> f32 {
    if v < lo {
        lo - v
    } else if v > hi {
        v - hi
    } else {
        0.0
    }
}

fn is_space_glyph(text: &str) -> bool {
    !text.is_empty() && text.chars().all(char::is_whitespace)
}
