use std::ops::Range;

use crate::page::{PageText, Rect};

use super::motion;
use super::{Caret, PageSource};

pub fn selection_rects(
    from: Caret,
    to: Caret,
    source: &impl PageSource,
) -> Result<Vec<(usize, Rect)>, usize> {
    let mut out = Vec::new();
    let last = from
        .page
        .max(to.page)
        .min(source.page_count().saturating_sub(1));
    for page in from.page.min(to.page)..=last {
        push_page_rects(from, to, page, source, &mut out)?;
    }
    Ok(out)
}

pub(crate) fn push_page_rects(
    from: Caret,
    to: Caret,
    page: usize,
    source: &impl PageSource,
    out: &mut Vec<(usize, Rect)>,
) -> Result<(), usize> {
    let (start, end) = if from <= to { (from, to) } else { (to, from) };
    if page < start.page || page > end.page || page >= source.page_count() {
        return Ok(());
    }
    let pt = source.page_text(page).ok_or(page)?;
    let g0 = if page == start.page {
        start.glyph.min(pt.glyphs.len().saturating_sub(1))
    } else {
        0
    };
    let g1 = if page == end.page {
        end.glyph.saturating_add(1)
    } else {
        pt.glyphs.len()
    };
    for line in motion::page_lines(pt) {
        let range = line.start.max(g0)..line.end.min(g1);
        if let Some(rect) = motion::range_rect(pt, &range) {
            out.push((page, rect));
        }
    }
    Ok(())
}

pub fn selection_text(from: Caret, to: Caret, source: &impl PageSource) -> Result<String, usize> {
    if source.page_count() == 0 {
        return Ok(String::new());
    }
    let (start, end) = if from <= to { (from, to) } else { (to, from) };
    let start_page = start.page.min(source.page_count() - 1);
    let end_page = end.page.min(source.page_count() - 1);

    let mut out = String::new();
    let mut prev: Option<(usize, usize)> = None;

    for page in start_page..=end_page {
        let pt = source.page_text(page).ok_or(page)?;
        if pt.glyphs.is_empty() {
            continue;
        }
        let g0 = if page == start.page {
            start.glyph.min(pt.glyphs.len() - 1)
        } else {
            0
        };
        let g1 = if page == end.page {
            end.glyph.min(pt.glyphs.len() - 1)
        } else {
            pt.glyphs.len() - 1
        };
        if g0 > g1 {
            continue;
        }
        let words = motion::page_space_words(pt);
        let lines = motion::page_lines(pt);
        let paras = motion::page_paragraphs(pt);
        let text = motion::text_paragraphs(pt, &paras);

        for line in lines {
            let s = line.start.max(g0);
            let e = line.end.min(g1 + 1);
            if s >= e {
                continue;
            }
            let cur_para = motion::find_range_index(&paras, s).unwrap_or(0);
            if (page > start.page && cur_para < text.start)
                || (page < end.page && cur_para >= text.end)
            {
                continue;
            }
            let line_str = extract_line_text(pt, &words, s..e);
            if line_str.is_empty() {
                continue;
            }
            if out.is_empty() {
                out.push_str(&line_str);
            } else {
                let same_paragraph = match prev {
                    Some((prev_page, prev_para)) if prev_page == page => {
                        prev_para == cur_para
                            || (prev_para + 1 == cur_para
                                && motion::continues_in_next_column(
                                    pt,
                                    &paras[prev_para],
                                    &paras[cur_para],
                                ))
                    }
                    Some((prev_page, prev_para)) => {
                        cur_para == text.start
                            && source.page_text(prev_page).is_some_and(|prev_pt| {
                                let prev_paras = motion::page_paragraphs(prev_pt);
                                motion::text_paragraphs(prev_pt, &prev_paras).end == prev_para + 1
                                    && motion::continues_onto_next_page(prev_pt, pt)
                            })
                    }
                    None => false,
                };
                if !same_paragraph {
                    out.push_str("\n\n");
                } else {
                    match line_break(&out, &line_str) {
                        LineBreak::Joined => {
                            out.pop();
                        }
                        LineBreak::Hyphen => {}
                        LineBreak::Space => out.push(' '),
                    }
                }
                out.push_str(&line_str);
            }
            prev = Some((page, cur_para));
        }
    }
    Ok(out)
}

fn extract_line_text(pt: &PageText, words: &[Range<usize>], range: Range<usize>) -> String {
    let mut out = String::new();
    let mut prev_word: Option<usize> = None;
    for gi in range {
        let word_idx = word_index_of(words, gi);
        let raw = &pt.glyphs[gi].text;
        if raw.is_empty() {
            continue;
        }
        let expanded = expand_ligatures(raw);
        if expanded.chars().all(char::is_whitespace) {
            if !out.is_empty() && !out.ends_with(' ') {
                out.push(' ');
            }
            continue;
        }
        if let (Some(pw), Some(cw)) = (prev_word, word_idx)
            && pw != cw
            && !out.is_empty()
            && !out.ends_with(char::is_whitespace)
            && !expanded.starts_with(char::is_whitespace)
        {
            out.push(' ');
        }
        out.push_str(&expanded);
        if word_idx.is_some() {
            prev_word = word_idx;
        }
    }
    while out.ends_with(' ') {
        out.pop();
    }
    out
}

fn word_index_of(words: &[Range<usize>], glyph: usize) -> Option<usize> {
    let idx = words.partition_point(|w| w.end <= glyph);
    if idx < words.len() && words[idx].contains(&glyph) {
        Some(idx)
    } else {
        None
    }
}

fn expand_ligatures(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '\u{FB00}' => out.push_str("ff"),
            '\u{FB01}' => out.push_str("fi"),
            '\u{FB02}' => out.push_str("fl"),
            '\u{FB03}' => out.push_str("ffi"),
            '\u{FB04}' => out.push_str("ffl"),
            '\u{FB05}' | '\u{FB06}' => out.push_str("st"),
            _ => out.push(ch),
        }
    }
    out
}

enum LineBreak {
    Joined,
    Hyphen,
    Space,
}

fn line_break(prev: &str, next: &str) -> LineBreak {
    let mut ending = prev.chars().rev();
    let hyphen = matches!(ending.next(), Some('-' | '\u{00AD}' | '\u{2010}'));
    let (Some(before), Some(after)) = (ending.next(), next.chars().next()) else {
        return LineBreak::Space;
    };
    if !(hyphen && before.is_alphanumeric() && after.is_alphanumeric()) {
        LineBreak::Space
    } else if before.is_alphabetic() && after.is_lowercase() {
        LineBreak::Joined
    } else {
        LineBreak::Hyphen
    }
}
