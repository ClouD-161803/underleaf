use super::Match;
use crate::page::{PageText, Rect};
use std::ops::Range;
use unicode_normalization::UnicodeNormalization;
use unicode_normalization::char::is_combining_mark;

struct Letter {
    c: char,
    glyph: usize,
    optional: bool,
}

pub(super) struct Query {
    letters: Vec<char>,
    exact: bool,
}

fn fold(text: &str, exact: bool, mut push: impl FnMut(char)) {
    let bare = text.chars().count() == 1;
    for c in text.nfkd() {
        let c = match c {
            '\u{2018}' | '\u{2019}' | '\u{2032}' => '\'',
            '\u{201c}' | '\u{201d}' => '"',
            '\u{2010}'..='\u{2015}' | '\u{2212}' | '\u{ad}' => '-',
            '\u{3f5}' => '\u{3b5}',
            '\u{3d5}' => '\u{3c6}',
            '\u{131}' => 'i',
            '\u{237}' => 'j',
            c => c,
        };
        if is_combining_mark(c)
            || matches!(c, '\u{b4}' | '\u{a8}' | '\u{2c6}' | '\u{2c7}' | '\u{2dc}' | '\u{af}')
            || (bare && c == '`')
        {
            continue;
        }
        if exact {
            push(c);
        } else {
            c.to_lowercase().for_each(&mut push);
        }
    }
}

impl Query {
    pub fn new(text: &str) -> Option<Self> {
        let exact = text.chars().any(char::is_uppercase);
        let mut letters = Vec::new();
        for word in text.split_whitespace() {
            if !letters.is_empty() {
                letters.push(' ');
            }
            fold(word, exact, |c| {
                if !c.is_whitespace() {
                    letters.push(c);
                }
            });
        }
        (!letters.is_empty()).then_some(Self { letters, exact })
    }

    fn letters(&self, page: &PageText) -> Vec<Letter> {
        let mut out: Vec<Letter> = Vec::with_capacity(page.glyphs.len() * 5 / 4);
        let mut lines = page.lines.iter().peekable();
        for word in &page.words {
            let mut fresh = false;
            while lines.next_if(|line| line.end <= word.start).is_some() {
                fresh = true;
            }
            if let Some(last) = out.last_mut() {
                let broken = fresh && last.c == '-';
                last.optional = broken;
                let glyph = last.glyph;
                out.push(Letter {
                    c: ' ',
                    glyph,
                    optional: broken,
                });
            }
            for glyph in word.clone() {
                fold(&page.glyphs[glyph].text, self.exact, |c| {
                    if !c.is_whitespace() {
                        out.push(Letter {
                            c,
                            glyph,
                            optional: false,
                        });
                    }
                });
            }
        }
        out
    }

    fn at(&self, hay: &[Letter]) -> Option<usize> {
        let mut at = 0;
        for (k, &c) in self.letters.iter().enumerate() {
            while hay.get(at)?.c != c {
                if k == 0 || !hay[at].optional {
                    return None;
                }
                at += 1;
            }
            at += 1;
        }
        Some(at)
    }

    pub fn find(&self, index: usize, page: &PageText) -> Vec<Match> {
        let hay = self.letters(page);
        let mut out = Vec::new();
        let mut start = 0;
        while start < hay.len() {
            let Some(length) = self.at(&hay[start..]) else {
                start += 1;
                continue;
            };
            let glyphs = hay[start].glyph..hay[start + length - 1].glyph + 1;
            out.push(Match {
                page: index,
                rects: rects(page, &glyphs),
                glyphs,
            });
            start += length;
        }
        out
    }
}

fn rects(page: &PageText, glyphs: &Range<usize>) -> Vec<Rect> {
    page.lines
        .iter()
        .filter_map(|line| {
            let shared = line.start.max(glyphs.start)..line.end.min(glyphs.end);
            page.glyphs
                .get(shared)?
                .iter()
                .map(|glyph| glyph.rect)
                .reduce(|a, b| Rect {
                    x0: a.x0.min(b.x0),
                    y0: a.y0.min(b.y0),
                    x1: a.x1.max(b.x1),
                    y1: a.y1.max(b.y1),
                })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::page::Glyph;

    fn page(lines: &[&[&str]]) -> PageText {
        let mut page = PageText::default();
        for (row, words) in lines.iter().enumerate() {
            let start = page.glyphs.len();
            let mut x = 0.0;
            for word in *words {
                let first = page.glyphs.len();
                for c in word.chars() {
                    page.glyphs.push(Glyph {
                        text: c.to_string(),
                        rect: Rect {
                            x0: x,
                            y0: row as f32 * 12.0,
                            x1: x + 5.0,
                            y1: row as f32 * 12.0 + 10.0,
                        },
                        ..Default::default()
                    });
                    x += 5.0;
                }
                page.words.push(first..page.glyphs.len());
                x += 3.0;
            }
            page.lines.push(start..page.glyphs.len());
        }
        page.paragraphs.push(0..page.glyphs.len());
        page
    }

    fn found(query: &str, page: &PageText) -> Vec<String> {
        Query::new(query)
            .map(|q| q.find(0, page))
            .unwrap_or_default()
            .iter()
            .map(|m| {
                page.glyphs[m.glyphs.clone()]
                    .iter()
                    .map(|g| &*g.text)
                    .collect()
            })
            .collect()
    }

    #[test]
    fn case_is_smart() {
        let page = page(&[&["The", "the", "THE"]]);
        assert_eq!(found("the", &page), ["The", "the", "THE"]);
        assert_eq!(found("The", &page), ["The"]);
        assert!(found("  ", &page).is_empty());
    }

    #[test]
    fn lines_and_hyphens_are_crossed() {
        let page = page(&[
            &["a", "conver-"],
            &["gence", "of", "the", "well-"],
            &["known", "sum"],
        ]);
        assert_eq!(found("convergence of", &page), ["conver-genceof"]);
        assert_eq!(found("well-known", &page), ["well-known"]);
        assert_eq!(found("known sum", &page), ["knownsum"]);
        assert!(found("theknown", &page).is_empty());
        let hit = &Query::new("convergence").unwrap().find(0, &page)[0];
        assert_eq!(hit.rects.len(), 2);
        assert_eq!(hit.rects[1].x1, 25.0);
    }

    #[test]
    fn ligatures_math_letters_and_accents_are_plain() {
        let page = page(&[&["\u{fb01}nite", "\u{1d465}=1", "caf\u{e9}"]]);
        assert_eq!(found("finite", &page), ["\u{fb01}nite"]);
        assert_eq!(found("x=1", &page), ["\u{1d465}=1"]);
        assert_eq!(found("cafe", &page), ["caf\u{e9}"]);
        assert_eq!(found("café", &page), ["caf\u{e9}"]);
    }

    #[test]
    fn accents_set_apart_and_dotless_letters_are_plain() {
        let page = page(&[&[
            "citt`a",
            "Lu\u{b4}\u{131}s",
            "Dvo\u{2c7}r\u{b4}ak",
            "\u{2c7}\u{237}",
        ]]);
        assert_eq!(found("città", &page), ["citt`a"]);
        assert_eq!(found("citta", &page), ["citt`a"]);
        assert_eq!(found("Luís", &page), ["Lu\u{b4}\u{131}s"]);
        assert_eq!(found("luis", &page), ["Lu\u{b4}\u{131}s"]);
        assert_eq!(found("Dvořák", &page), ["Dvo\u{2c7}r\u{b4}ak"]);
        assert_eq!(found("\u{1f0}", &page), ["\u{2c7}\u{237}"]);
    }
}
