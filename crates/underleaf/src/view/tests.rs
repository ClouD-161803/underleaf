use crate::page::{Glyph, PageText, Rect};

use super::{
    Caret, Command, CommandOutcome, Mode, PageSource, Place, Size, View, Viewport, caret_at,
    compute_text_box, selection_rects, selection_text,
};

struct LineSpec<'a> {
    x0: f32,
    y0: f32,
    height: f32,
    advance: f32,
    size: f32,
    words: &'a [&'a str],
}

#[allow(clippy::needless_update)]
fn build_page(width: f32, height: f32, paragraphs: &[&[LineSpec<'_>]]) -> PageText {
    let mut glyphs = Vec::new();
    let mut words = Vec::new();
    let mut lines = Vec::new();
    let mut para_ranges = Vec::new();
    let mut order = 0u32;

    for para in paragraphs {
        let p_start = glyphs.len();
        for line in *para {
            let l_start = glyphs.len();
            let mut x = line.x0;
            for (wi, word) in line.words.iter().enumerate() {
                if wi > 0 {
                    x += line.advance;
                }
                let w_start = glyphs.len();
                for token in split_tokens(word) {
                    let w = line.advance * (token.chars().count().max(1) as f32);
                    glyphs.push(Glyph {
                        text: token.to_string(),
                        rect: Rect {
                            x0: x,
                            y0: line.y0,
                            x1: x + w,
                            y1: line.y0 + line.height,
                        },
                        baseline: line.y0 + line.height * 0.8,
                        size: line.size,
                        order,
                        ..Default::default()
                    });
                    order += 1;
                    x += w;
                }
                let w_end = glyphs.len();
                if w_end > w_start {
                    words.push(w_start..w_end);
                }
            }
            let l_end = glyphs.len();
            if l_end > l_start {
                lines.push(l_start..l_end);
            }
        }
        let p_end = glyphs.len();
        if p_end > p_start {
            para_ranges.push(p_start..p_end);
        }
    }

    PageText {
        width,
        height,
        glyphs,
        words,
        lines,
        paragraphs: para_ranges,
        ..Default::default()
    }
}

fn split_tokens(word: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut rest = word;
    while !rest.is_empty() {
        if let Some(after) = rest.strip_prefix("fi") {
            out.push("fi");
            rest = after;
        } else {
            let ch = rest.chars().next().unwrap();
            let len = ch.len_utf8();
            out.push(&rest[..len]);
            rest = &rest[len..];
        }
    }
    out
}

fn line(x0: f32, y0: f32, words: &'static [&'static str]) -> LineSpec<'static> {
    LineSpec {
        x0,
        y0,
        height: 12.0,
        advance: 6.0,
        size: 10.0,
        words,
    }
}

fn empty_page(width: f32, height: f32) -> PageText {
    PageText {
        width,
        height,
        ..Default::default()
    }
}

fn multi_page_doc() -> Vec<PageText> {
    let p0 = build_page(
        612.0,
        792.0,
        &[
            &[
                line(90.0, 100.0, &["alpha", "beta", "gamma", "delta"]),
                line(90.0, 120.0, &["short", "line"]),
                line(90.0, 140.0, &["figure", "finding", "final", "end."]),
            ],
            &[
                line(105.0, 180.0, &["Second", "paragraph", "starts", "here"]),
                line(90.0, 200.0, &["and", "continues", "onto"]),
            ],
        ],
    );
    let p1 = empty_page(612.0, 792.0);
    let p2 = build_page(
        612.0,
        792.0,
        &[
            &[
                line(90.0, 100.0, &["the", "next", "page", "cleanly."]),
                line(90.0, 120.0, &["still", "same", "paragraph."]),
            ],
            &[
                line(105.0, 160.0, &["Third", "paragraph", "after", "break."]),
            ],
        ],
    );
    vec![p0, p1, p2]
}

fn two_column_page() -> PageText {
    build_page(
        612.0,
        792.0,
        &[
            &[
                line(54.0, 100.0, &["left", "col", "row", "one", "text", "here"]),
                line(54.0, 120.0, &["left", "col", "row", "two", "text", "here"]),
                line(54.0, 140.0, &["left", "col", "row", "three", "text", "end"]),
                line(54.0, 160.0, &["left", "col", "row", "four", "text", "end"]),
                line(54.0, 180.0, &["left", "col", "row", "five", "text", "end"]),
            ],
            &[
                line(318.0, 100.0, &["right", "col", "row", "one", "text", "here"]),
                line(318.0, 120.0, &["right", "col", "row", "two", "text", "here"]),
                line(318.0, 140.0, &["right", "col", "row", "three", "text", "end"]),
                line(318.0, 160.0, &["right", "col", "row", "four", "text", "end"]),
                line(318.0, 180.0, &["right", "col", "row", "five", "text", "end"]),
            ],
        ],
    )
}

fn sizes_of(pages: &[PageText]) -> Vec<Size> {
    pages
        .iter()
        .map(|p| Size::new(p.width, p.height))
        .collect()
}

fn assert_close(a: f32, b: f32, eps: f32) {
    assert!(
        (a - b).abs() <= eps,
        "expected {a} to be within {eps} of {b}"
    );
}

#[test]
fn layout_round_trip_and_visible_clip() {
    let mut vp = Viewport::new(vec![Size::new(612.0, 792.0), Size::new(612.0, 792.0)]);
    vp.set_window(800.0, 600.0);
    vp.set_mode(Mode::Free);
    vp.zoom_at(4.0 / vp.scale(), 400.0, 300.0);
    vp.scroll_to(200.0, 300.0);

    let (wx, wy) = vp.to_window(0, 150.0, 200.0).unwrap();
    let hit = vp.hit(wx, wy).unwrap();
    assert_eq!(hit.page, 0);
    assert_close(hit.x, 150.0, 1e-3);
    assert_close(hit.y, 200.0, 1e-3);

    let vis = vp.visible();
    assert_eq!(vis.len(), 1);
    assert_eq!(vis[0].page, 0);
    assert!(vis[0].visible.x0 > 0.0);
    assert!(vis[0].visible.y0 > 0.0);
    assert!(vis[0].visible.x1 < 612.0);
    assert!(vis[0].visible.y1 < 792.0);
    assert_close((vis[0].visible.x1 - vis[0].visible.x0) * vp.scale(), 800.0, 1e-2);
    assert_close((vis[0].visible.y1 - vis[0].visible.y0) * vp.scale(), 600.0, 1e-2);
}

#[test]
fn hit_in_gap_returns_nearest_page() {
    let mut vp = Viewport::new(vec![Size::new(612.0, 792.0), Size::new(612.0, 792.0)]);
    vp.set_window(800.0, 1000.0);
    vp.set_mode(Mode::Free);
    vp.zoom_at(1.0 / vp.scale(), 0.0, 0.0);
    vp.scroll_to(0.0, 0.0);

    let r0 = vp.page_rect(0).unwrap();
    let r1 = vp.page_rect(1).unwrap();
    assert!(r1.y0 > r0.y1);

    let near_p0 = vp.hit(400.0, r0.y1 + 2.0).unwrap();
    assert_eq!(near_p0.page, 0);
    assert_close(near_p0.y, 792.0, 1e-3);

    let near_p1 = vp.hit(400.0, r1.y0 - 2.0).unwrap();
    assert_eq!(near_p1.page, 1);
    assert_close(near_p1.y, 0.0, 1e-3);
}

#[test]
fn zoom_at_pins_point_under_pointer_and_clamps_limits() {
    let mut vp = Viewport::new(vec![Size::new(612.0, 792.0), Size::new(612.0, 792.0)]);
    vp.set_window(800.0, 600.0);
    vp.set_mode(Mode::Free);
    vp.zoom_at(2.0 / vp.scale(), 400.0, 300.0);
    vp.scroll_to(100.0, 200.0);

    let pointer = (310.0, 240.0);
    let before = vp.hit(pointer.0, pointer.1).unwrap();
    for _ in 0..10 {
        vp.zoom_at(1.08, pointer.0, pointer.1);
    }
    let after = vp.hit(pointer.0, pointer.1).unwrap();
    assert_eq!(before.page, after.page);
    assert_close(before.x, after.x, 1e-2);
    assert_close(before.y, after.y, 1e-2);
    assert_eq!(vp.mode(), Mode::Free);

    vp.zoom_at(100.0, pointer.0, pointer.1);
    assert_close(vp.scale(), 8.0, 1e-5);
    vp.zoom_at(0.001, pointer.0, pointer.1);
    assert_close(vp.scale(), 0.25, 1e-5);
}

#[test]
fn fit_text_ignores_page_numbers_margin_notes_and_wide_figure() {
    let mut body_lines = Vec::new();
    for i in 0..12 {
        body_lines.push(LineSpec {
            x0: 90.0,
            y0: 100.0 + (i as f32) * 16.0,
            height: 12.0,
            advance: 12.0,
            size: 10.0,
            words: &["aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"],
        });
    }
    let mut with_noise = body_lines;
    with_noise.push(LineSpec {
        x0: 12.0,
        y0: 200.0,
        height: 10.0,
        advance: 6.0,
        size: 8.0,
        words: &["marginnote"],
    });
    with_noise.push(LineSpec {
        x0: 300.0,
        y0: 760.0,
        height: 10.0,
        advance: 6.0,
        size: 10.0,
        words: &["42"],
    });
    let page0 = build_page(612.0, 792.0, &[&with_noise]);
    let page1 = build_page(
        612.0,
        792.0,
        &[&[LineSpec {
            x0: 20.0,
            y0: 400.0,
            height: 12.0,
            advance: 12.0,
            size: 10.0,
            words: &["wwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwww"],
        }]],
    );

    let (x0, x1) = compute_text_box([&page0, &page1]).unwrap();
    assert_close(x0, 90.0, 1e-3);
    assert_close(x1, 90.0 + 36.0 * 12.0, 1e-3);

    let mut vp = Viewport::new(vec![Size::new(612.0, 792.0), Size::new(612.0, 792.0)]);
    vp.set_window(900.0, 700.0);
    assert_eq!(vp.mode(), Mode::FitText);
    vp.set_text_box(x0, x1);
    let expected_scale = (900.0 - 24.0) / (x1 - x0);
    assert_close(vp.scale(), expected_scale, 1e-3);
    let (left_px, _) = vp.to_window(0, x0, 100.0).unwrap();
    let (right_px, _) = vp.to_window(0, x1, 100.0).unwrap();
    assert_close(left_px, 12.0, 1e-2);
    assert_close(right_px, 900.0 - 12.0, 1e-2);

    vp.set_window(700.0, 700.0);
    assert_close(vp.scale(), (700.0 - 24.0) / (x1 - x0), 1e-3);

    vp.zoom_at(1.2, 350.0, 350.0);
    let manual_scale = vp.scale();
    vp.set_window(1000.0, 700.0);
    assert_close(vp.scale(), manual_scale, 1e-4);
}

#[test]
fn fit_text_handles_two_columns() {
    let page = two_column_page();
    let (x0, x1) = compute_text_box([&page]).unwrap();
    assert_close(x0, 54.0, 1e-3);
    assert!(x1 > 450.0);
}

#[test]
fn fit_page_fits_entire_page_in_window() {
    let mut vp = Viewport::new(vec![Size::new(612.0, 792.0)]);
    vp.set_window(800.0, 500.0);
    vp.set_mode(Mode::FitPage);
    let expected = (500.0 - 24.0) / 792.0;
    assert_close(vp.scale(), expected, 1e-3);
    let r = vp.page_rect(0).unwrap();
    assert!(r.x0 >= 0.0 && r.x1 <= 800.0);
    assert!(r.y0 >= 0.0 && r.y1 <= 500.0 + 1e-2);
}

#[test]
fn set_pages_and_place_restore_preserve_location() {
    let mut vp = Viewport::new(vec![
        Size::new(612.0, 792.0),
        Size::new(612.0, 792.0),
        Size::new(612.0, 792.0),
    ]);
    vp.set_window(800.0, 600.0);
    vp.set_mode(Mode::Free);
    vp.zoom_at(1.5 / vp.scale(), 400.0, 300.0);
    let p1_top = vp.page_rect(1).unwrap().y0 + vp.scroll().1;
    vp.scroll_to(100.0, p1_top + 0.4 * 792.0 * vp.scale());

    let before = vp.place();
    assert_eq!(before.page, 1);
    assert_close(before.y, 0.4, 1e-2);

    vp.set_pages(vec![
        Size::new(612.0, 792.0),
        Size::new(612.0, 842.0),
        Size::new(612.0, 792.0),
        Size::new(612.0, 792.0),
    ]);
    let after = vp.place();
    assert_eq!(after.page, 1);
    assert_close(after.y, 0.4, 1e-2);
    assert_close(after.zoom, before.zoom, 1e-4);

    vp.set_pages(vec![Size::new(612.0, 792.0)]);
    assert_eq!(vp.place().page, 0);

    let mut fresh = Viewport::new(vec![
        Size::new(612.0, 792.0),
        Size::new(612.0, 792.0),
        Size::new(612.0, 792.0),
    ]);
    fresh.restore(before);
    fresh.set_window(800.0, 600.0);
    let restored = fresh.place();
    assert_eq!(restored.page, 1);
    assert_close(restored.y, 0.4, 1e-2);
    assert_close(restored.zoom, before.zoom, 1e-4);
}

#[test]
fn caret_horizontal_vertical_and_desired_x_across_short_line_and_empty_page() {
    let doc = multi_page_doc();
    let mut view = View::new(sizes_of(&doc));
    view.viewport_mut().set_window(800.0, 600.0);

    assert_eq!(view.run(Command::DocStart, &doc), CommandOutcome::Done);
    assert_eq!(view.caret(), Some(Caret { page: 0, glyph: 0 }));

    view.run(Command::Digit(1), &doc);
    view.run(Command::Digit(2), &doc);
    assert_eq!(view.pending_count(), Some(12));
    view.run(Command::Right, &doc);
    assert_eq!(view.pending_count(), None);
    let col12 = view.caret().unwrap();
    assert_eq!(col12, Caret { page: 0, glyph: 12 });

    view.run(Command::Down, &doc);
    let on_short = view.caret().unwrap();
    assert_eq!(on_short.page, 0);
    assert_eq!(on_short.glyph, doc[0].lines[1].end - 1);

    view.run(Command::Down, &doc);
    let on_line2 = view.caret().unwrap();
    assert_eq!(on_line2.page, 0);
    assert!(doc[0].lines[2].contains(&on_line2.glyph));
    let x_orig = doc[0].glyphs[col12.glyph].rect.x0;
    let x_now = doc[0].glyphs[on_line2.glyph].rect.x0;
    assert_close(x_orig, x_now, 12.0);

    view.run(Command::Digit(3), &doc);
    view.run(Command::Down, &doc);
    let after_skip = view.caret().unwrap();
    assert_eq!(after_skip.page, 2);
    assert!(doc[2].lines[0].contains(&after_skip.glyph));

    view.run(Command::Up, &doc);
    let back_to_p0 = view.caret().unwrap();
    assert_eq!(back_to_p0.page, 0);
    assert!(doc[0].lines[4].contains(&back_to_p0.glyph));
}

#[test]
fn word_motions_and_ligature_glyph() {
    let doc = multi_page_doc();
    let mut view = View::new(sizes_of(&doc));
    view.viewport_mut().set_window(800.0, 600.0);
    view.set_caret(Caret { page: 0, glyph: doc[0].lines[2].start }, &doc);

    let first_glyph = &doc[0].glyphs[doc[0].lines[2].start];
    assert_eq!(first_glyph.text, "fi");

    view.run(Command::WordForward, &doc);
    let w1 = view.caret().unwrap();
    assert_eq!(doc[0].glyphs[w1.glyph].text, "fi");
    assert_eq!(w1.glyph, doc[0].words[7].start);

    view.run(Command::WordEnd, &doc);
    let e1 = view.caret().unwrap();
    assert_eq!(e1.glyph, doc[0].words[7].end - 1);

    view.run(Command::WordBackward, &doc);
    assert_eq!(view.caret().unwrap().glyph, doc[0].words[7].start);

    view.run(Command::WordBackward, &doc);
    assert_eq!(view.caret().unwrap().glyph, doc[0].words[6].start);
}

#[test]
fn line_bounds_zero_as_motion_vs_count_and_escape() {
    let doc = multi_page_doc();
    let mut view = View::new(sizes_of(&doc));
    view.viewport_mut().set_window(800.0, 600.0);
    view.set_caret(Caret { page: 0, glyph: 0 }, &doc);

    view.run(Command::LineEnd, &doc);
    assert_eq!(view.caret().unwrap().glyph, doc[0].lines[0].end - 1);

    view.run(Command::Digit(0), &doc);
    assert_eq!(view.caret().unwrap().glyph, doc[0].lines[0].start);
    assert_eq!(view.pending_count(), None);

    view.run(Command::Digit(1), &doc);
    view.run(Command::Digit(0), &doc);
    assert_eq!(view.pending_count(), Some(10));
    view.run(Command::Escape, &doc);
    assert_eq!(view.pending_count(), None);

    view.run(Command::Digit(1), &doc);
    view.run(Command::Digit(0), &doc);
    view.run(Command::Right, &doc);
    assert_eq!(view.caret().unwrap().glyph, 10);
}

#[test]
fn goto_page_with_count_and_doc_end() {
    let doc = multi_page_doc();
    let mut view = View::new(sizes_of(&doc));
    view.viewport_mut().set_window(800.0, 600.0);

    view.run(Command::DocEnd, &doc);
    assert_eq!(
        view.caret(),
        Some(Caret {
            page: 2,
            glyph: doc[2].lines.last().unwrap().start
        })
    );

    view.run(Command::Digit(1), &doc);
    view.run(Command::DocEnd, &doc);
    assert_eq!(view.caret(), Some(Caret { page: 0, glyph: 0 }));

    view.run(Command::Digit(3), &doc);
    view.run(Command::DocEnd, &doc);
    assert_eq!(view.caret(), Some(Caret { page: 2, glyph: 0 }));

    view.run(Command::Digit(2), &doc);
    view.run(Command::DocEnd, &doc);
    assert!(view.viewport().scroll().1 > 0.0);
}

#[test]
fn paragraph_motions_respect_cross_page_continuation() {
    let doc = multi_page_doc();
    let mut view = View::new(sizes_of(&doc));
    view.viewport_mut().set_window(800.0, 600.0);

    view.run(Command::DocStart, &doc);
    view.run(Command::ParagraphForward, &doc);
    assert_eq!(
        view.caret(),
        Some(Caret {
            page: 0,
            glyph: doc[0].paragraphs[1].start
        })
    );

    view.run(Command::ParagraphForward, &doc);
    assert_eq!(
        view.caret(),
        Some(Caret {
            page: 2,
            glyph: doc[2].paragraphs[1].start
        })
    );

    view.run(Command::ParagraphBackward, &doc);
    assert_eq!(
        view.caret(),
        Some(Caret {
            page: 0,
            glyph: doc[0].paragraphs[1].start
        })
    );

    view.set_caret(Caret { page: 2, glyph: 3 }, &doc);
    view.run(Command::ParagraphBackward, &doc);
    assert_eq!(
        view.caret(),
        Some(Caret {
            page: 0,
            glyph: doc[0].paragraphs[1].start
        })
    );
}

#[test]
fn half_page_moves_scroll_and_caret_together() {
    let mut lines = Vec::new();
    for i in 0..40 {
        lines.push(LineSpec {
            x0: 90.0,
            y0: 40.0 + (i as f32) * 18.0,
            height: 12.0,
            advance: 6.0,
            size: 10.0,
            words: &["line", "content", "words"],
        });
    }
    let doc = vec![build_page(612.0, 792.0, &[&lines])];
    let mut view = View::new(sizes_of(&doc));
    view.viewport_mut().set_window(800.0, 300.0);
    view.viewport_mut().set_mode(Mode::Free);
    let s = view.viewport().scale();
    view.viewport_mut().zoom_at(1.0 / s, 0.0, 0.0);

    view.run(Command::DocStart, &doc);
    let scroll0 = view.viewport().scroll().1;
    let caret0 = view.caret().unwrap();

    view.run(Command::HalfPageDown, &doc);
    let scroll1 = view.viewport().scroll().1;
    let caret1 = view.caret().unwrap();
    assert!(scroll1 > scroll0 + 100.0);
    assert!(caret1.glyph > caret0.glyph);

    view.run(Command::HalfPageUp, &doc);
    let scroll2 = view.viewport().scroll().1;
    assert!(scroll2 < scroll1 - 100.0);
}

#[test]
fn async_missing_page_preserves_count_until_loaded() {
    let doc = multi_page_doc();
    let mut partial: Vec<Option<PageText>> = vec![Some(doc[0].clone()), None, None];
    let mut view = View::new(sizes_of(&doc));
    view.viewport_mut().set_window(800.0, 600.0);

    view.run(Command::Digit(3), &partial);
    assert_eq!(view.run(Command::DocEnd, &partial), CommandOutcome::NeedPage(2));
    assert_eq!(view.pending_count(), Some(3));

    partial[2] = Some(doc[2].clone());
    assert_eq!(view.run(Command::DocEnd, &partial), CommandOutcome::Done);
    assert_eq!(view.pending_count(), None);
    assert_eq!(view.caret(), Some(Caret { page: 2, glyph: 0 }));
}

#[test]
fn caret_rects_and_click_hit_test_between_glyphs_and_two_columns() {
    let page = two_column_page();
    let doc = vec![page];
    let mut view = View::new(sizes_of(&doc));
    view.viewport_mut().set_window(800.0, 600.0);
    view.viewport_mut().set_mode(Mode::Free);
    let s = view.viewport().scale();
    view.viewport_mut().zoom_at(1.0 / s, 0.0, 0.0);

    let left_word0 = &doc[0].words[0];
    let left_word1 = &doc[0].words[1];
    let gap_x = (doc[0].glyphs[left_word0.end - 1].rect.x1
        + doc[0].glyphs[left_word1.start].rect.x0)
        * 0.5;
    let mid_y = 106.0;
    let near = caret_at(&doc[0], gap_x - 0.5, mid_y).unwrap();
    assert_eq!(near, left_word0.end - 1);
    let near2 = caret_at(&doc[0], gap_x + 0.5, mid_y).unwrap();
    assert_eq!(near2, left_word1.start);

    let right_line0 = &doc[0].lines[5];
    let rg = doc[0].glyphs[right_line0.start + 2].rect;
    let (wx, wy) = view
        .viewport()
        .to_window(0, (rg.x0 + rg.x1) * 0.5, (rg.y0 + rg.y1) * 0.5)
        .unwrap();
    let clicked = view.click(wx, wy, &doc).unwrap().unwrap();
    assert_eq!(
        clicked,
        Caret {
            page: 0,
            glyph: right_line0.start + 2
        }
    );

    let rects = view.caret_rects(&doc).unwrap();
    assert_eq!(rects.page, 0);
    assert_eq!(rects.caret, rg);
    assert_close(rects.line.x0, 318.0, 1e-3);
    assert!(rects.line.x1 > rects.caret.x1);
}

#[test]
fn page_source_trait_covers_slice_vec_and_option() {
    let doc = multi_page_doc();
    let slice: &[PageText] = &doc;
    assert_eq!(slice.page_count(), 3);
    assert!(slice.page_text(1).unwrap().glyphs.is_empty());
}

#[test]
fn empty_document_and_invalid_inputs_are_safe() {
    let empty: Vec<PageText> = Vec::new();
    let mut view = View::new(Vec::new());
    view.viewport_mut().set_window(800.0, 600.0);
    view.viewport_mut().zoom_at(0.0, 100.0, 100.0);
    view.viewport_mut().zoom_at(-2.0, 100.0, 100.0);
    view.viewport_mut().zoom_at(f32::NAN, 100.0, 100.0);
    view.viewport_mut().scroll_by(f32::NAN, 10.0);
    assert!(view.viewport().visible().is_empty());
    assert!(view.viewport().hit(10.0, 10.0).is_none());
    assert!(view.viewport().to_window(0, 0.0, 0.0).is_none());
    assert_eq!(view.run(Command::Down, &empty), CommandOutcome::Done);
    assert_eq!(view.run(Command::DocEnd, &empty), CommandOutcome::Done);
    assert_eq!(view.hit_glyph(10.0, 10.0, &empty), Ok(None));
    assert!(compute_text_box(empty.iter()).is_none());
    assert_eq!(Mode::from_u8(Mode::FitText.to_u8()), Mode::FitText);
    assert_eq!(Mode::from_u8(Mode::FitPage.to_u8()), Mode::FitPage);
    assert_eq!(Mode::from_u8(Mode::Free.to_u8()), Mode::Free);
}

#[test]
fn visible_spans_two_pages_and_centers_narrow_page() {
    let mut vp = Viewport::new(vec![Size::new(400.0, 500.0), Size::new(600.0, 500.0)]);
    vp.set_window(800.0, 400.0);
    vp.set_mode(Mode::Free);
    let s = vp.scale();
    vp.zoom_at(1.0 / s, 0.0, 0.0);
    vp.scroll_to(0.0, 300.0);

    let r0 = vp.page_rect(0).unwrap();
    let r1 = vp.page_rect(1).unwrap();
    assert_close((r0.x0 + r0.x1) * 0.5, (r1.x0 + r1.x1) * 0.5, 1e-3);

    let vis = vp.visible();
    assert_eq!(vis.len(), 2);
    assert_eq!(vis[0].page, 0);
    assert_eq!(vis[1].page, 1);
    assert!(vis[0].visible.y0 > 0.0 && vis[0].visible.y1 == 500.0);
    assert!(vis[1].visible.y0 == 0.0 && vis[1].visible.y1 < 500.0);
}

#[test]
fn dollar_keeps_end_of_line_sticky_and_count_advances_lines() {
    let doc = multi_page_doc();
    let mut view = View::new(sizes_of(&doc));
    view.viewport_mut().set_window(800.0, 600.0);
    view.set_caret(Caret { page: 0, glyph: 0 }, &doc);

    view.run(Command::LineEnd, &doc);
    assert_eq!(view.caret().unwrap().glyph, doc[0].lines[0].end - 1);

    view.run(Command::Down, &doc);
    assert_eq!(view.caret().unwrap().glyph, doc[0].lines[1].end - 1);

    view.run(Command::Down, &doc);
    assert_eq!(view.caret().unwrap().glyph, doc[0].lines[2].end - 1);

    view.set_caret(Caret { page: 0, glyph: 0 }, &doc);
    view.run(Command::Digit(2), &doc);
    view.run(Command::LineEnd, &doc);
    assert_eq!(view.caret().unwrap().glyph, doc[0].lines[1].end - 1);
}

#[test]
fn word_motions_cross_empty_page_and_respect_counts() {
    let doc = multi_page_doc();
    let mut view = View::new(sizes_of(&doc));
    view.viewport_mut().set_window(800.0, 600.0);

    let last_word_p0 = doc[0].words.last().unwrap().start;
    view.set_caret(Caret { page: 0, glyph: last_word_p0 }, &doc);
    view.run(Command::WordForward, &doc);
    assert_eq!(view.caret(), Some(Caret { page: 2, glyph: 0 }));

    view.run(Command::WordBackward, &doc);
    assert_eq!(
        view.caret(),
        Some(Caret {
            page: 0,
            glyph: last_word_p0
        })
    );

    view.set_caret(Caret { page: 0, glyph: 0 }, &doc);
    view.run(Command::Digit(3), &doc);
    view.run(Command::WordForward, &doc);
    assert_eq!(view.caret().unwrap().glyph, doc[0].words[3].start);

    view.run(Command::Digit(2), &doc);
    view.run(Command::WordBackward, &doc);
    assert_eq!(view.caret().unwrap().glyph, doc[0].words[1].start);
}

#[test]
fn reveal_scrolls_minimally_for_step_and_one_third_for_jump() {
    let mut lines = Vec::new();
    for i in 0..40 {
        lines.push(LineSpec {
            x0: 90.0,
            y0: 20.0 + (i as f32) * 20.0,
            height: 12.0,
            advance: 6.0,
            size: 10.0,
            words: &["alpha", "beta", "gamma"],
        });
    }
    let doc = vec![build_page(612.0, 900.0, &[&lines])];
    let mut view = View::new(sizes_of(&doc));
    view.viewport_mut().set_window(800.0, 300.0);
    view.viewport_mut().set_mode(Mode::Free);
    let s = view.viewport().scale();
    view.viewport_mut().zoom_at(1.0 / s, 0.0, 0.0);

    view.run(Command::DocStart, &doc);
    assert_close(view.viewport().scroll().1, 0.0, 1e-3);

    view.run(Command::DocEnd, &doc);
    let rects = view.caret_rects(&doc).unwrap();
    let win = view
        .viewport()
        .rect_to_window(rects.page, rects.caret)
        .unwrap();
    assert!(win.y0 >= 0.0 && win.y1 <= 300.0);

    view.run(Command::DocStart, &doc);
    view.viewport_mut().scroll_to(0.0, 0.0);
    for _ in 0..14 {
        view.run(Command::Down, &doc);
    }
    let s1 = view.viewport().scroll().1;
    view.run(Command::Down, &doc);
    let s2 = view.viewport().scroll().1;
    assert!(s2 > s1);
    assert!(s2 - s1 < 40.0);
}

#[test]
fn hit_glyph_handles_empty_page_and_unloaded_page() {
    let doc = multi_page_doc();
    let partial: Vec<Option<PageText>> = vec![Some(doc[0].clone()), Some(doc[1].clone()), None];
    let mut view = View::new(sizes_of(&doc));
    view.viewport_mut().set_window(800.0, 600.0);
    view.viewport_mut().set_mode(Mode::Free);
    let s = view.viewport().scale();
    view.viewport_mut().zoom_at(1.0 / s, 0.0, 0.0);

    let (x1, y1) = view.viewport().to_window(1, 200.0, 200.0).unwrap();
    assert_eq!(view.hit_glyph(x1, y1, &partial), Ok(None));

    let (x2, y2) = view.viewport().to_window(2, 200.0, 200.0).unwrap();
    assert_eq!(view.hit_glyph(x2, y2, &partial), Err(2));
}

#[test]
fn update_text_box_refits_from_loaded_pages() {
    let doc = multi_page_doc();
    let mut view = View::new(sizes_of(&doc));
    view.viewport_mut().set_window(800.0, 600.0);
    let fallback_scale = view.viewport().scale();
    view.update_text_box(&doc);
    assert!(view.viewport().text_box().is_some());
    assert!(view.viewport().scale() > fallback_scale);
}

#[test]
fn two_column_vertical_motion_crosses_columns_and_returns() {
    let doc = vec![two_column_page()];
    let mut view = View::new(sizes_of(&doc));
    view.viewport_mut().set_window(800.0, 600.0);

    view.set_caret(Caret { page: 0, glyph: 5 }, &doc);
    let start_x = doc[0].glyphs[5].rect.x0;
    view.run(Command::Digit(5), &doc);
    view.run(Command::Down, &doc);
    let in_right = view.caret().unwrap();
    assert_eq!(in_right.glyph, doc[0].lines[5].start);

    view.run(Command::Up, &doc);
    let back_left = view.caret().unwrap();
    assert!(doc[0].lines[4].contains(&back_left.glyph));
    assert_close(doc[0].glyphs[back_left.glyph].rect.x0, start_x, 12.0);
}

#[test]
fn paragraph_motions_stop_at_distinct_next_page_paragraph() {
    let p0 = build_page(
        612.0,
        792.0,
        &[&[
            line(90.0, 100.0, &["Complete", "sentence", "ends", "here."]),
            line(90.0, 120.0, &["Done."]),
        ]],
    );
    let p1 = build_page(
        612.0,
        792.0,
        &[&[
            line(105.0, 100.0, &["Fresh", "paragraph", "on", "page", "two."]),
            line(90.0, 120.0, &["Second", "line", "here."]),
        ]],
    );
    let doc = vec![p0, p1];
    let mut view = View::new(sizes_of(&doc));
    view.viewport_mut().set_window(800.0, 600.0);

    view.run(Command::DocStart, &doc);
    view.run(Command::ParagraphForward, &doc);
    assert_eq!(view.caret(), Some(Caret { page: 1, glyph: 0 }));

    view.run(Command::ParagraphBackward, &doc);
    assert_eq!(view.caret(), Some(Caret { page: 0, glyph: 0 }));
}

#[test]
fn arrive_from_source_keeps_scroll_when_in_view_and_scrolls_when_outside() {
    let doc = multi_page_doc();
    let mut view = View::new(sizes_of(&doc));
    view.viewport_mut().set_window(800.0, 600.0);
    view.viewport_mut().set_mode(Mode::Free);
    let s = view.viewport().scale();
    view.viewport_mut().zoom_at(1.0 / s, 0.0, 0.0);
    view.viewport_mut().scroll_to(0.0, 50.0);

    let g0 = doc[0].glyphs[6].rect;
    assert_eq!(
        view.arrive_from_source(0, Some(6), g0, true, &doc),
        CommandOutcome::Done
    );
    assert_eq!(view.caret(), Some(Caret { page: 0, glyph: 6 }));
    assert_close(view.viewport().scroll().1, 50.0, 1e-4);

    let g2 = doc[2].glyphs[4].rect;
    assert_eq!(
        view.arrive_from_source(2, Some(4), g2, true, &doc),
        CommandOutcome::Done
    );
    assert_eq!(view.caret(), Some(Caret { page: 2, glyph: 4 }));
    assert!(view.viewport().scroll().1 > 1000.0);
    let win = view.viewport().rect_to_window(2, g2).unwrap();
    assert!(win.y0 >= 0.0 && win.y1 <= 600.0);
}

#[test]
fn follow_source_respects_toggle_and_resolves_rect_without_glyph() {
    let doc = multi_page_doc();
    let mut view = View::new(sizes_of(&doc));
    view.viewport_mut().set_window(800.0, 600.0);
    assert!(!view.follow_cursor());

    let target_rect = doc[2].glyphs[3].rect;
    assert_eq!(
        view.follow_source(2, None, target_rect, &doc),
        CommandOutcome::Done
    );
    assert_eq!(view.caret(), None);
    assert_close(view.viewport().scroll().1, 0.0, 1e-4);

    assert!(view.toggle_follow_cursor());
    assert!(view.follow_cursor());
    assert_eq!(
        view.follow_source(2, None, target_rect, &doc),
        CommandOutcome::Done
    );
    assert_eq!(view.caret(), Some(Caret { page: 2, glyph: 3 }));
    assert!(view.viewport().scroll().1 > 0.0);

    let partial: Vec<Option<PageText>> = vec![Some(doc[0].clone()), Some(doc[1].clone()), None];
    assert_eq!(
        view.arrive_from_source(2, None, target_rect, true, &partial),
        CommandOutcome::NeedPage(2)
    );

    view.set_follow_cursor(false);
    assert!(!view.follow_cursor());
}

#[test]
fn visual_selection_rects_and_yank_across_pages_and_paragraphs() {
    let doc = multi_page_doc();
    let mut view = View::new(sizes_of(&doc));
    view.viewport_mut().set_window(800.0, 600.0);

    view.run(Command::DocStart, &doc);
    assert!(!view.is_selecting());
    assert_eq!(view.run(Command::Yank, &doc), CommandOutcome::Done);

    view.run(Command::ToggleVisual, &doc);
    assert!(view.is_selecting());
    view.run(Command::WordEnd, &doc);
    view.run(Command::WordEnd, &doc);
    let rects = view.selection_rects(&doc).unwrap();
    assert_eq!(rects.len(), 1);
    assert_eq!(rects[0].0, 0);
    assert_eq!(
        view.run(Command::Yank, &doc),
        CommandOutcome::Yank("alpha beta".to_string())
    );
    assert!(!view.is_selecting());

    view.set_caret(Caret { page: 0, glyph: doc[0].paragraphs[1].start }, &doc);
    view.run(Command::ToggleVisual, &doc);
    view.run(Command::DocEnd, &doc);
    view.run(Command::LineEnd, &doc);

    let multi_rects = view.selection_rects(&doc).unwrap();
    assert_eq!(multi_rects.len(), 5);
    assert_eq!(multi_rects[0].0, 0);
    assert_eq!(multi_rects[1].0, 0);
    assert_eq!(multi_rects[2].0, 2);
    assert_eq!(multi_rects[3].0, 2);
    assert_eq!(multi_rects[4].0, 2);

    let yanked = view.selection_text(&doc).unwrap();
    assert_eq!(
        yanked,
        "Second paragraph starts here and continues onto the next page cleanly. still same paragraph.\n\nThird paragraph after break."
    );

    let from = Caret { page: 2, glyph: 0 };
    let to = Caret { page: 0, glyph: doc[0].paragraphs[1].start };
    assert_eq!(
        selection_rects(from, to, &doc).unwrap(),
        selection_rects(to, from, &doc).unwrap()
    );
    assert_eq!(
        selection_text(from, to, &doc).unwrap(),
        selection_text(to, from, &doc).unwrap()
    );

    view.run(Command::Escape, &doc);
    assert!(!view.is_selecting());
}

#[test]
fn selection_text_expands_ligatures_and_joins_line_end_hyphens() {
    let p0 = build_page(
        612.0,
        792.0,
        &[&[
            line(90.0, 100.0, &["\u{FB01}rst", "algo-"]),
            line(90.0, 120.0, &["rithm", "and", "\u{FB02}ow", "-"]),
            line(90.0, 140.0, &["next", "cross-"]),
        ]],
    );
    let p1 = build_page(
        612.0,
        792.0,
        &[&[line(90.0, 100.0, &["page", "figure."])]],
    );
    let doc = vec![p0, p1];
    let from = Caret { page: 0, glyph: 0 };
    let to = Caret {
        page: 1,
        glyph: doc[1].glyphs.len() - 1,
    };
    let text = selection_text(from, to, &doc).unwrap();
    assert_eq!(text, "first algorithm and flow - next crosspage figure.");

    let partial: Vec<Option<PageText>> = vec![Some(doc[0].clone()), None];
    assert_eq!(selection_rects(from, to, &partial), Err(1));
    assert_eq!(selection_text(from, to, &partial), Err(1));
}

#[test]
fn restore_before_pages_does_not_panic_or_lose_place() {
    let pages = vec![Size::new(612.0, 792.0); 20];

    let mut vp_free = Viewport::new(vec![]);
    vp_free.restore(Place {
        page: 5,
        x: 0.5,
        y: 0.25,
        zoom: 1.5,
        mode: Mode::Free,
    });
    vp_free.set_window(800.0, 600.0);
    vp_free.set_pages(pages.clone());
    assert_eq!(vp_free.place().page, 5);
    assert_close(vp_free.place().y, 0.25, 1e-2);
    assert_close(vp_free.scale(), 1.5, 1e-4);

    let mut vp_fit = Viewport::new(vec![]);
    vp_fit.restore(Place {
        page: 5,
        x: 0.5,
        y: 0.2,
        zoom: 1.0,
        mode: Mode::FitText,
    });
    vp_fit.set_window(800.0, 600.0);
    vp_fit.set_pages(pages);
    assert_eq!(vp_fit.place().page, 5);
    assert_close(vp_fit.place().y, 0.2, 1e-2);
}

#[test]
fn set_pages_clears_pending_restore_after_applying() {
    let pages = vec![Size::new(612.0, 792.0); 20];
    let mut vp = Viewport::new(vec![]);
    vp.set_window(800.0, 600.0);
    vp.restore(Place {
        page: 5,
        x: 0.5,
        y: 0.0,
        zoom: 1.0,
        mode: Mode::FitText,
    });
    vp.set_pages(pages.clone());
    assert_eq!(vp.place().page, 5);
    let at_five = vp.scroll().1;

    vp.scroll_by(0.0, 8000.0);
    let scrolled = vp.scroll().1;
    assert!(scrolled > at_five + 7000.0);
    assert!(vp.place().page > 10);

    vp.set_window(800.0, 600.0);
    assert_close(vp.scroll().1, scrolled, 1.0);

    let page_before_rebuild = vp.place().page;
    vp.set_pages(pages);
    assert_eq!(vp.place().page, page_before_rebuild);
}

#[test]
fn set_window_same_size_does_not_stick_scroll_or_reset_horizontal() {
    let pages = vec![Size::new(612.0, 792.0); 3];
    let mut vp = Viewport::new(pages);
    vp.set_window(800.0, 600.0);
    vp.set_text_box(90.0, 522.0);
    assert_eq!(vp.mode(), Mode::FitText);

    let p0_bottom = vp.page_rect(0).unwrap().y1;
    vp.scroll_to(vp.scroll().0, p0_bottom - 40.0);
    for _ in 0..200 {
        vp.scroll_by(0.0, 4.0);
        vp.set_window(800.0, 600.0);
    }
    assert!(vp.scroll().1 > p0_bottom + 200.0);
    assert!(vp.place().page >= 1);

    let p1_top = vp.page_rect(1).unwrap().y0 + vp.scroll().1;
    vp.scroll_to(vp.scroll().0, p1_top + 20.0);
    for _ in 0..40 {
        vp.scroll_by(0.0, -4.0);
        vp.set_window(800.0, 600.0);
    }
    assert!(vp.scroll().1 < p1_top - 40.0);

    let x0 = vp.scroll().0;
    vp.scroll_by(30.0, 0.0);
    let x1 = vp.scroll().0;
    assert_close(x1, x0 + 30.0, 1e-2);
    vp.set_window(800.0, 600.0);
    assert_close(vp.scroll().0, x1, 1e-3);
}

#[test]
fn set_window_zero_size_preserves_place() {
    let pages = vec![Size::new(612.0, 792.0); 20];
    let mut vp = Viewport::new(pages);
    vp.set_window(800.0, 600.0);
    assert_eq!(vp.mode(), Mode::FitText);
    vp.scroll_to(0.0, 5000.0);
    assert_close(vp.scroll().1, 5000.0, 1e-2);

    vp.set_window(0.0, 600.0);
    vp.set_window(800.0, 600.0);
    assert_close(vp.scroll().1, 5000.0, 1e-2);
}

#[test]
fn compute_text_box_skips_nan_page_width() {
    let mut nan_page = build_page(
        612.0,
        792.0,
        &[&[line(90.0, 100.0, &["alpha", "beta", "gamma", "delta"])]],
    );
    nan_page.width = f32::NAN;
    assert!(compute_text_box([&nan_page]).is_none());

    let normal = build_page(
        612.0,
        792.0,
        &[&[
            line(90.0, 100.0, &["alpha", "beta", "gamma", "delta"]),
            line(90.0, 120.0, &["alpha", "beta", "gamma", "delta"]),
        ]],
    );
    let (x0, x1) = compute_text_box([&nan_page, &normal]).unwrap();
    assert_close(x0, 90.0, 1e-3);
    assert!(x1 > x0);
}

fn twenty_page_doc() -> Vec<PageText> {
    (0..20)
        .map(|_| {
            let mut lines = Vec::new();
            for i in 0..30 {
                lines.push(LineSpec {
                    x0: 90.0,
                    y0: 60.0 + (i as f32) * 22.0,
                    height: 12.0,
                    advance: 6.0,
                    size: 10.0,
                    words: &["alpha", "beta", "gamma", "delta", "epsilon"],
                });
            }
            build_page(612.0, 792.0, &[&lines])
        })
        .collect()
}

#[test]
fn first_motion_without_caret_starts_in_visible_region() {
    let doc = twenty_page_doc();
    let mut view = View::new(sizes_of(&doc));
    view.viewport_mut().set_window(800.0, 600.0);
    view.viewport_mut().scroll_to(0.0, 9000.0);
    assert_eq!(view.caret(), None);

    assert_eq!(view.run(Command::Down, &doc), CommandOutcome::Done);
    let c = view.caret().unwrap();
    assert!(c.page >= 6);
    assert!(view.viewport().scroll().1 > 8500.0);

    let mut view2 = View::new(sizes_of(&doc));
    view2.viewport_mut().set_window(800.0, 600.0);
    view2.viewport_mut().scroll_to(0.0, 9000.0);
    assert_eq!(view2.run(Command::HalfPageDown, &doc), CommandOutcome::Done);
    let s = view2.viewport().scroll().1;
    assert!(s > 9200.0 && s < 9400.0);
    assert!(view2.caret().unwrap().page >= 6);

    let sparse = vec![
        build_page(612.0, 792.0, &[&[line(90.0, 100.0, &["first", "page"])]]),
        empty_page(612.0, 792.0),
        empty_page(612.0, 792.0),
    ];
    let mut view3 = View::new(sizes_of(&sparse));
    view3.viewport_mut().set_window(800.0, 400.0);
    view3.viewport_mut().scroll_to(0.0, 2000.0);
    assert_eq!(view3.run(Command::Down, &sparse), CommandOutcome::Done);
    assert_eq!(view3.caret().unwrap().page, 0);
}

#[test]
fn half_page_after_scroll_starts_from_visible_region() {
    let doc = twenty_page_doc();
    let mut view = View::new(sizes_of(&doc));
    view.viewport_mut().set_window(800.0, 600.0);
    view.set_caret(Caret { page: 0, glyph: 0 }, &doc);
    view.viewport_mut().scroll_to(0.0, 9000.0);

    assert_eq!(view.run(Command::HalfPageDown, &doc), CommandOutcome::Done);
    let s_down = view.viewport().scroll().1;
    assert!(s_down > 9200.0 && s_down < 9400.0);
    assert!(view.caret().unwrap().page >= 6);

    view.set_caret(Caret { page: 0, glyph: 0 }, &doc);
    view.viewport_mut().scroll_to(0.0, 9000.0);
    assert_eq!(view.run(Command::HalfPageUp, &doc), CommandOutcome::Done);
    let s_up = view.viewport().scroll().1;
    assert!(s_up > 8600.0 && s_up < 8800.0);
    assert!(view.caret().unwrap().page >= 6);
}

#[test]
fn fit_text_reveal_does_not_shift_sideways_on_line_ends() {
    let mut lines = Vec::new();
    for i in 0..10 {
        lines.push(LineSpec {
            x0: 90.0,
            y0: 100.0 + (i as f32) * 18.0,
            height: 12.0,
            advance: 12.0,
            size: 10.0,
            words: &["aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"],
        });
    }
    let doc = vec![build_page(612.0, 792.0, &[&lines])];
    let mut view = View::new(sizes_of(&doc));
    view.viewport_mut().set_window(800.0, 600.0);
    view.update_text_box(&doc);
    assert_eq!(view.viewport().mode(), Mode::FitText);
    let x_fit = view.viewport().scroll().0;

    view.run(Command::DocStart, &doc);
    assert_close(view.viewport().scroll().0, x_fit, 1e-3);
    assert_eq!(view.viewport().mode(), Mode::FitText);

    view.run(Command::LineEnd, &doc);
    assert_close(view.viewport().scroll().0, x_fit, 1e-3);

    view.run(Command::Digit(0), &doc);
    assert_close(view.viewport().scroll().0, x_fit, 1e-3);
}

#[test]
fn fit_page_button_shows_single_middle_page_from_top() {
    let pages = vec![Size::new(612.0, 792.0); 5];
    let mut vp = Viewport::new(pages);
    vp.set_window(1000.0, 700.0);

    let p2_rect = vp.page_rect(2).unwrap();
    let p2_top = p2_rect.y0 + vp.scroll().1;
    let p2_h = p2_rect.y1 - p2_rect.y0;
    vp.scroll_to(0.0, p2_top + p2_h * 0.5);

    vp.set_mode(Mode::FitPage);
    let r2 = vp.page_rect(2).unwrap();
    assert_close(r2.y0, 12.0, 1e-2);
    assert!(r2.y1 <= 700.0 + 1e-2);
    let vis = vp.visible();
    assert_eq!(vis.len(), 1);
    assert_eq!(vis[0].page, 2);

    vp.set_mode(Mode::FitText);
    let p1_rect = vp.page_rect(1).unwrap();
    let p1_bottom = p1_rect.y1 + vp.scroll().1;
    vp.scroll_to(0.0, p1_bottom - 30.0);
    vp.set_mode(Mode::FitPage);
    let vis2 = vp.visible();
    assert_eq!(vis2.len(), 1);
    assert_eq!(vis2[0].page, 2);
    assert_close(vp.page_rect(2).unwrap().y0, 12.0, 1e-2);
}

#[test]
fn paragraph_motions_skip_page_number_paragraphs_for_continuation() {
    let p0 = build_page(
        612.0,
        792.0,
        &[
            &[
                line(90.0, 100.0, &["First", "paragraph", "ends", "here."]),
            ],
            &[line(300.0, 750.0, &["1"])],
        ],
    );
    let p1 = build_page(
        612.0,
        792.0,
        &[
            &[
                line(90.0, 100.0, &["Second", "page", "body", "text."]),
            ],
            &[line(300.0, 750.0, &["2"])],
        ],
    );
    let doc = vec![p0, p1];
    let mut view = View::new(sizes_of(&doc));
    view.viewport_mut().set_window(800.0, 600.0);

    view.run(Command::DocStart, &doc);
    view.run(Command::ParagraphForward, &doc);
    assert_eq!(
        view.caret(),
        Some(Caret {
            page: 0,
            glyph: doc[0].paragraphs[1].start
        })
    );
    view.run(Command::ParagraphForward, &doc);
    assert_eq!(view.caret(), Some(Caret { page: 1, glyph: 0 }));

    view.set_caret(Caret { page: 1, glyph: 5 }, &doc);
    view.run(Command::ParagraphBackward, &doc);
    assert_eq!(view.caret(), Some(Caret { page: 1, glyph: 0 }));

    let c0 = build_page(
        612.0,
        792.0,
        &[
            &[line(90.0, 100.0, &["Paragraph", "continues", "onto"])],
            &[line(300.0, 750.0, &["1"])],
        ],
    );
    let c1 = build_page(
        612.0,
        792.0,
        &[
            &[line(90.0, 100.0, &["the", "next", "page."])],
            &[line(300.0, 750.0, &["2"])],
        ],
    );
    let cont_doc = vec![c0, c1];
    let mut view2 = View::new(sizes_of(&cont_doc));
    view2.viewport_mut().set_window(800.0, 600.0);
    view2.set_caret(Caret { page: 1, glyph: 4 }, &cont_doc);
    view2.run(Command::ParagraphBackward, &cont_doc);
    assert_eq!(view2.caret(), Some(Caret { page: 0, glyph: 0 }));
}

#[test]
fn word_motions_stop_at_punctuation_like_vim() {
    let p0 = build_page(
        612.0,
        792.0,
        &[&[line(90.0, 100.0, &["foo(bar),", "baz."])]],
    );
    let doc = vec![p0];
    let mut view = View::new(sizes_of(&doc));
    view.viewport_mut().set_window(800.0, 600.0);

    view.set_caret(Caret { page: 0, glyph: 0 }, &doc);
    view.run(Command::WordEnd, &doc);
    assert_eq!(view.caret(), Some(Caret { page: 0, glyph: 2 }));

    view.set_caret(Caret { page: 0, glyph: 0 }, &doc);
    for expected in [3usize, 4, 7, 9, 12] {
        view.run(Command::WordForward, &doc);
        assert_eq!(view.caret(), Some(Caret { page: 0, glyph: expected }));
    }
    for expected in [9usize, 7, 4, 3, 0] {
        view.run(Command::WordBackward, &doc);
        assert_eq!(view.caret(), Some(Caret { page: 0, glyph: expected }));
    }

    let full = selection_text(
        Caret { page: 0, glyph: 0 },
        Caret {
            page: 0,
            glyph: doc[0].glyphs.len() - 1,
        },
        &doc,
    )
    .unwrap();
    assert_eq!(full, "foo(bar), baz.");
}
