use std::ops::Range;

use crate::page::{PageText, Rect};

use super::motion;
use super::{Caret, PageSource};

pub fn selection_rects(
    from: Caret,
    to: Caret,
    source: &impl PageSource,
) -> Result<Vec<(usize, Rect)>, usize> {
    if source.page_count() == 0 {
        return Ok(Vec::new());
    }
    let (start, end) = if from <= to { (from, to) } else { (to, from) };
    let start_page = start.page.min(source.page_count() - 1);
    let end_page = end.page.min(source.page_count() - 1);
    let mut out = Vec::new();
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
        for line in motion::page_lines(pt) {
            let s = line.start.max(g0);
            let e = line.end.min(g1 + 1);
            if s < e
                && let Some(rect) = motion::range_rect(pt, &(s..e))
            {
                out.push((page, rect));
            }
        }
    }
    Ok(out)
}

pub fn selection_text(
    from: Caret,
    to: Caret,
    source: &impl PageSource,
) -> Result<String, usize> {
    if source.page_count() == 0 {
        return Ok(String::new());
    }
    let (start, end) = if from <= to { (from, to) } else { (to, from) };
    let start_page = start.page.min(source.page_count() - 1);
    let end_page = end.page.min(source.page_count() - 1);

    let mut out = String::new();
    let mut prev_page: Option<usize> = None;
    let mut prev_para: Option<usize> = None;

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

        for line in lines {
            let s = line.start.max(g0);
            let e = line.end.min(g1 + 1);
            if s >= e {
                continue;
            }
            let cur_para = motion::find_range_index(&paras, s).unwrap_or(0);
            let line_str = extract_line_text(pt, &words, s..e);
            if line_str.is_empty() {
                continue;
            }
            if out.is_empty() {
                out.push_str(&line_str);
            } else {
                let same_paragraph = match (prev_page, prev_para) {
                    (Some(pp), Some(p_idx)) if pp == page => p_idx == cur_para,
                    (Some(pp), Some(p_idx)) => {
                        if let Some(prev_pt) = source.page_text(pp) {
                            let prev_paras = motion::page_paragraphs(prev_pt);
                            let last_para = motion::last_body_para_index(prev_pt, &prev_paras);
                            Some(p_idx) == last_para
                                && cur_para == 0
                                && motion::continues_onto_next_page(prev_pt, pt)
                        } else {
                            false
                        }
                    }
                    _ => false,
                };
                if !same_paragraph {
                    out.push_str("\n\n");
                    out.push_str(&line_str);
                } else if should_join_hyphen(&out, &line_str) {
                    out.pop();
                    out.push_str(&line_str);
                } else {
                    if !out.ends_with(' ') {
                        out.push(' ');
                    }
                    out.push_str(&line_str);
                }
            }
            prev_page = Some(page);
            prev_para = Some(cur_para);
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

fn should_join_hyphen(prev: &str, next: &str) -> bool {
    let mut prev_chars = prev.chars().rev();
    let Some(last) = prev_chars.next() else {
        return false;
    };
    if !matches!(last, '-' | '\u{00AD}' | '\u{2010}') {
        return false;
    }
    let Some(before_hyphen) = prev_chars.next() else {
        return false;
    };
    let Some(next_first) = next.chars().next() else {
        return false;
    };
    before_hyphen.is_alphabetic() && next_first.is_alphabetic()
}
