use std::ops::Range;

use crate::page::{PageText, Rect};

use super::viewport::Viewport;
use super::{Caret, CaretRects, PageSource};

pub(crate) struct MotionResult {
    pub caret: Caret,
    pub desired_x: Option<f32>,
}

pub fn caret_at(page_text: &PageText, x: f32, y: f32) -> Option<usize> {
    if page_text.glyphs.is_empty() {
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
    let caret_rect = pt.glyphs[g_idx].rect;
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

pub(crate) fn page_lines(pt: &PageText) -> Vec<Range<usize>> {
    let n = pt.glyphs.len();
    if n == 0 {
        return Vec::new();
    }
    let mut out: Vec<Range<usize>> = pt
        .lines
        .iter()
        .filter_map(|r| {
            let s = r.start.min(n);
            let e = r.end.min(n);
            (s < e).then_some(s..e)
        })
        .collect();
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
    let mut out: Vec<Range<usize>> = pt
        .words
        .iter()
        .filter_map(|r| {
            let s = r.start.min(n);
            let e = r.end.min(n);
            (s < e).then_some(s..e)
        })
        .collect();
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

pub(crate) fn page_paragraphs(pt: &PageText) -> Vec<Range<usize>> {
    let n = pt.glyphs.len();
    if n == 0 {
        return Vec::new();
    }
    let mut out: Vec<Range<usize>> = pt
        .paragraphs
        .iter()
        .filter_map(|r| {
            let s = r.start.min(n);
            let e = r.end.min(n);
            (s < e).then_some(s..e)
        })
        .collect();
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

pub(crate) fn ensure_caret(
    current: Option<Caret>,
    source: &impl PageSource,
) -> Result<Option<Caret>, usize> {
    if let Some(c) = current
        && c.page < source.page_count()
    {
        let pt = source.page_text(c.page).ok_or(c.page)?;
        if !pt.glyphs.is_empty() {
            return Ok(Some(Caret {
                page: c.page,
                glyph: c.glyph.min(pt.glyphs.len() - 1),
            }));
        }
        if let Some(next) = next_text_page(c.page, source)? {
            return Ok(Some(Caret {
                page: next,
                glyph: 0,
            }));
        }
        if let Some(prev) = prev_text_page(c.page, source)? {
            let prev_pt = source.page_text(prev).ok_or(prev)?;
            return Ok(Some(Caret {
                page: prev,
                glyph: prev_pt.glyphs.len() - 1,
            }));
        }
        return Ok(None);
    }
    Ok(first_text_page(source)?.map(|p| Caret { page: p, glyph: 0 }))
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
        caret.glyph.saturating_sub(delta.unsigned_abs()).max(line.start)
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
    for _ in 0..count.max(1) {
        let pt = source.page_text(page).ok_or(page)?;
        let words = page_words(pt);
        let next_wi = words.iter().position(|w| w.start > glyph);
        if let Some(wi) = next_wi {
            glyph = words[wi].start;
        } else if let Some(next_p) = next_text_page(page, source)? {
            let next_pt = source.page_text(next_p).ok_or(next_p)?;
            let next_words = page_words(next_pt);
            page = next_p;
            glyph = next_words[0].start;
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
    for _ in 0..count.max(1) {
        let pt = source.page_text(page).ok_or(page)?;
        let words = page_words(pt);
        let prev_wi = words.iter().rposition(|w| w.start < glyph);
        if let Some(wi) = prev_wi {
            glyph = words[wi].start;
        } else if let Some(prev_p) = prev_text_page(page, source)? {
            let prev_pt = source.page_text(prev_p).ok_or(prev_p)?;
            let prev_words = page_words(prev_pt);
            page = prev_p;
            glyph = prev_words.last().map(|w| w.start).unwrap_or(0);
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
    for _ in 0..count.max(1) {
        let pt = source.page_text(page).ok_or(page)?;
        let words = page_words(pt);
        let next_wi = words.iter().position(|w| w.end - 1 > glyph);
        if let Some(wi) = next_wi {
            glyph = words[wi].end - 1;
        } else if let Some(next_p) = next_text_page(page, source)? {
            let next_pt = source.page_text(next_p).ok_or(next_p)?;
            let next_words = page_words(next_pt);
            page = next_p;
            glyph = next_words[0].end - 1;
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

pub(crate) fn move_paragraph_forward(
    caret: Caret,
    count: usize,
    source: &impl PageSource,
) -> Result<MotionResult, usize> {
    let mut page = caret.page;
    let mut glyph = caret.glyph;
    for _ in 0..count.max(1) {
        let pt = source.page_text(page).ok_or(page)?;
        let paras = page_paragraphs(pt);
        let pi = find_range_index(&paras, glyph).unwrap_or(0);
        if pi + 1 < paras.len() {
            glyph = paras[pi + 1].start;
            continue;
        }
        let mut cur_page = page;
        let mut advanced = false;
        while let Some(next_p) = next_text_page(cur_page, source)? {
            let prev_pt = source.page_text(cur_page).ok_or(cur_page)?;
            let next_pt = source.page_text(next_p).ok_or(next_p)?;
            let next_paras = page_paragraphs(next_pt);
            if continues_onto_next_page(prev_pt, next_pt) {
                if next_paras.len() > 1 {
                    page = next_p;
                    glyph = next_paras[1].start;
                    advanced = true;
                    break;
                }
                cur_page = next_p;
            } else {
                page = next_p;
                glyph = next_paras[0].start;
                advanced = true;
                break;
            }
        }
        if !advanced {
            let last_pt = source.page_text(cur_page).ok_or(cur_page)?;
            page = cur_page;
            glyph = last_pt.glyphs.len() - 1;
            break;
        }
    }
    let pt = source.page_text(page).ok_or(page)?;
    Ok(MotionResult {
        caret: Caret { page, glyph },
        desired_x: Some(glyph_center_x(pt, glyph)),
    })
}

pub(crate) fn move_paragraph_backward(
    caret: Caret,
    count: usize,
    source: &impl PageSource,
) -> Result<MotionResult, usize> {
    let mut page = caret.page;
    let mut glyph = caret.glyph;
    for _ in 0..count.max(1) {
        let (start_p, start_g) = logical_paragraph_start(page, glyph, source)?;
        if (start_p, start_g) < (page, glyph) {
            page = start_p;
            glyph = start_g;
            continue;
        }
        let pt = source.page_text(page).ok_or(page)?;
        let paras = page_paragraphs(pt);
        let pi = find_range_index(&paras, glyph).unwrap_or(0);
        if pi > 0 {
            let (p, g) = logical_paragraph_start(page, paras[pi - 1].start, source)?;
            page = p;
            glyph = g;
        } else if let Some(prev_p) = prev_text_page(page, source)? {
            let prev_pt = source.page_text(prev_p).ok_or(prev_p)?;
            let prev_paras = page_paragraphs(prev_pt);
            let last_start = prev_paras.last().map(|r| r.start).unwrap_or(0);
            let (p, g) = logical_paragraph_start(prev_p, last_start, source)?;
            page = p;
            glyph = g;
        } else {
            glyph = 0;
            break;
        }
    }
    let pt = source.page_text(page).ok_or(page)?;
    Ok(MotionResult {
        caret: Caret { page, glyph },
        desired_x: Some(glyph_center_x(pt, glyph)),
    })
}

fn logical_paragraph_start(
    mut page: usize,
    mut glyph: usize,
    source: &impl PageSource,
) -> Result<(usize, usize), usize> {
    loop {
        let pt = source.page_text(page).ok_or(page)?;
        let paras = page_paragraphs(pt);
        let pi = find_range_index(&paras, glyph).unwrap_or(0);
        glyph = paras[pi].start;
        if pi > 0 {
            return Ok((page, glyph));
        }
        let Some(prev_p) = prev_text_page(page, source)? else {
            return Ok((page, glyph));
        };
        let prev_pt = source.page_text(prev_p).ok_or(prev_p)?;
        if !continues_onto_next_page(prev_pt, pt) {
            return Ok((page, glyph));
        }
        let prev_paras = page_paragraphs(prev_pt);
        page = prev_p;
        glyph = prev_paras.last().map(|r| r.start).unwrap_or(0);
    }
}

pub(crate) fn move_half_page(
    caret: Caret,
    down: bool,
    count: usize,
    desired_x: Option<f32>,
    viewport: &Viewport,
    source: &impl PageSource,
) -> Result<(MotionResult, f32), usize> {
    let cur_pt = source.page_text(caret.page).ok_or(caret.page)?;
    let target_x = desired_x.unwrap_or_else(|| glyph_center_x(cur_pt, caret.glyph));
    let cur_lines = page_lines(cur_pt);
    let cur_li = find_range_index(&cur_lines, caret.glyph).unwrap_or(0);
    let cur_doc_y = line_doc_mid_y(viewport, caret.page, cur_pt, &cur_lines[cur_li]);
    let win_h = if viewport.window_size().height > 0.0 {
        viewport.window_size().height
    } else {
        600.0
    };
    let delta = win_h * 0.5 * (count.max(1) as f32);
    let signed_delta = if down { delta } else { -delta };
    let target_doc_y = cur_doc_y + signed_delta;

    let mut page = caret.page;
    let mut li = cur_li;
    let mut best = (page, li, f32::INFINITY);

    if down {
        loop {
            let pt = source.page_text(page).ok_or(page)?;
            let lines = page_lines(pt);
            if li + 1 < lines.len() {
                li += 1;
            } else if let Some(next_p) = next_text_page(page, source)? {
                page = next_p;
                li = 0;
            } else {
                break;
            }
            let pt = source.page_text(page).ok_or(page)?;
            let lines = page_lines(pt);
            let y = line_doc_mid_y(viewport, page, pt, &lines[li]);
            let dist = (y - target_doc_y).abs();
            if dist < best.2 {
                best = (page, li, dist);
            }
            if y >= target_doc_y {
                break;
            }
        }
    } else {
        loop {
            if li > 0 {
                li -= 1;
            } else if let Some(prev_p) = prev_text_page(page, source)? {
                page = prev_p;
                let prev_pt = source.page_text(page).ok_or(page)?;
                li = page_lines(prev_pt).len() - 1;
            } else {
                break;
            }
            let pt = source.page_text(page).ok_or(page)?;
            let lines = page_lines(pt);
            let y = line_doc_mid_y(viewport, page, pt, &lines[li]);
            let dist = (y - target_doc_y).abs();
            if dist < best.2 {
                best = (page, li, dist);
            }
            if y <= target_doc_y {
                break;
            }
        }
    }

    let (dest_page, dest_li, _) = best;
    let dest_pt = source.page_text(dest_page).ok_or(dest_page)?;
    let dest_lines = page_lines(dest_pt);
    let line = &dest_lines[dest_li];
    let glyph = if target_x.is_infinite() && target_x.is_sign_positive() {
        line.end - 1
    } else {
        nearest_glyph_in_line(dest_pt, line, target_x, None).unwrap_or(line.start)
    };
    Ok((
        MotionResult {
            caret: Caret {
                page: dest_page,
                glyph,
            },
            desired_x: Some(target_x),
        },
        signed_delta,
    ))
}

pub(crate) fn continues_onto_next_page(prev_pt: &PageText, next_pt: &PageText) -> bool {
    let prev_paras = page_paragraphs(prev_pt);
    let next_paras = page_paragraphs(next_pt);
    let (Some(last_para), Some(first_para)) = (prev_paras.last(), next_paras.first()) else {
        return false;
    };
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
    Some(Rect { x0, y0, x1, y1 })
}

pub(crate) fn find_range_index(ranges: &[Range<usize>], glyph: usize) -> Option<usize> {
    if ranges.is_empty() {
        return None;
    }
    let idx = ranges.partition_point(|r| r.end <= glyph);
    Some(idx.min(ranges.len() - 1))
}

fn nearest_glyph_in_line(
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

fn axis_distance(v: f32, lo: f32, hi: f32) -> f32 {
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
