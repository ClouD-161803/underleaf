use crate::page::{Glyph, PageText, Rect};

use super::{
    Caret, Command, CommandOutcome, Link, LinkTarget, Mode, PageSource, Place, SearchMatch, Size,
    View, Viewport, caret_at, compute_text_box, selection_rects, selection_text,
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
            &[line(
                105.0,
                160.0,
                &["Third", "paragraph", "after", "break."],
            )],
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
                line(
                    318.0,
                    100.0,
                    &["right", "col", "row", "one", "text", "here"],
                ),
                line(
                    318.0,
                    120.0,
                    &["right", "col", "row", "two", "text", "here"],
                ),
                line(
                    318.0,
                    140.0,
                    &["right", "col", "row", "three", "text", "end"],
                ),
                line(
                    318.0,
                    160.0,
                    &["right", "col", "row", "four", "text", "end"],
                ),
                line(
                    318.0,
                    180.0,
                    &["right", "col", "row", "five", "text", "end"],
                ),
            ],
        ],
    )
}

fn sizes_of(pages: &[PageText]) -> Vec<Size> {
    pages.iter().map(|p| Size::new(p.width, p.height)).collect()
}

fn put_caret(view: &mut View, caret: Caret, source: &impl PageSource) {
    view.set_caret(caret, source);
    let rects = view.caret_rects(source).unwrap();
    view.viewport_mut().reveal(rects.page, rects.caret);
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
    assert_close(
        (vis[0].visible.x1 - vis[0].visible.x0) * vp.scale(),
        800.0,
        1e-2,
    );
    assert_close(
        (vis[0].visible.y1 - vis[0].visible.y0) * vp.scale(),
        600.0,
        1e-2,
    );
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
fn fit_page_fits_page_width_regardless_of_zoom() {
    let mut vp = Viewport::new(vec![
        Size::new(612.0, 792.0),
        Size::new(612.0, 792.0),
        Size::new(612.0, 792.0),
    ]);
    vp.set_window(800.0, 500.0);
    vp.set_mode(Mode::FitPage);
    let expected = (800.0 - 24.0) / 612.0;
    assert_close(vp.scale(), expected, 1e-3);
    let r = vp.page_rect(0).unwrap();
    assert_close(r.x0, 12.0, 1e-2);
    assert_close(r.x1, 800.0 - 12.0, 1e-2);
    assert_close(r.y0, 12.0, 1e-2);

    // Zooming in or out and switching back always refits to page width.
    for factor in [2.5, 0.3] {
        vp.zoom_at(factor, 400.0, 250.0);
        assert_eq!(vp.mode(), Mode::Free);
        vp.set_mode(Mode::FitPage);
        assert_eq!(vp.mode(), Mode::FitPage);
        assert_close(vp.scale(), expected, 1e-3);
        let r = vp.page_rect(0).unwrap();
        assert_close(r.x0, 12.0, 1e-2);
        assert_close(r.x1, 800.0 - 12.0, 1e-2);
    }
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
    view.set_caret(
        Caret {
            page: 0,
            glyph: doc[0].lines[2].start,
        },
        &doc,
    );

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

    view.run(Command::Digit(1), &doc);
    view.run(Command::DocEnd, &doc);
    assert_close(view.viewport().scroll().1, 0.0, 1e-3);

    view.run(Command::Digit(2), &doc);
    view.run(Command::DocEnd, &doc);
    assert!(view.viewport().scroll().1 > 0.0);
    assert_close(view.viewport().page_rect(1).unwrap().y0, 12.0, 1e-2);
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

    put_caret(&mut view, Caret { page: 2, glyph: 3 }, &doc);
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
    let y0_win = view
        .viewport()
        .rect_to_window(0, doc[0].glyphs[caret0.glyph].rect)
        .unwrap()
        .y0;

    view.run(Command::HalfPageDown, &doc);
    let scroll1 = view.viewport().scroll().1;
    let caret1 = view.caret().unwrap();
    let y1_win = view
        .viewport()
        .rect_to_window(0, doc[0].glyphs[caret1.glyph].rect)
        .unwrap()
        .y0;
    assert_close(scroll1 - scroll0, 150.0, 20.0);
    assert!(caret1.glyph > caret0.glyph);
    assert_close(y1_win, y0_win, 25.0);

    view.run(Command::HalfPageUp, &doc);
    let scroll2 = view.viewport().scroll().1;
    let caret2 = view.caret().unwrap();
    assert_close(scroll2, scroll0, 20.0);
    assert_eq!(caret2, caret0);
}

#[test]
fn async_missing_page_preserves_count_until_loaded() {
    let doc = multi_page_doc();
    let mut partial: Vec<Option<PageText>> = vec![Some(doc[0].clone()), None, None];
    let mut view = View::new(sizes_of(&doc));
    view.viewport_mut().set_window(800.0, 600.0);

    view.run(Command::Digit(3), &partial);
    assert_eq!(
        view.run(Command::DocEnd, &partial),
        CommandOutcome::NeedPage(2)
    );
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
    let gap_x =
        (doc[0].glyphs[left_word0.end - 1].rect.x1 + doc[0].glyphs[left_word1.start].rect.x0) * 0.5;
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
    view.set_caret(
        Caret {
            page: 0,
            glyph: last_word_p0,
        },
        &doc,
    );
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

    let mid_glyph = doc[0].lines[20].start;
    view.viewport_mut().reveal(0, doc[0].glyphs[mid_glyph].rect);
    let mid_win = view
        .viewport()
        .rect_to_window(0, doc[0].glyphs[mid_glyph].rect)
        .unwrap();
    assert_close(mid_win.y0, 100.0, 1.0);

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

    view.set_caret(
        Caret {
            page: 0,
            glyph: doc[0].paragraphs[1].start,
        },
        &doc,
    );
    view.run(Command::ToggleVisual, &doc);
    view.run(Command::DocEnd, &doc);
    view.run(Command::LineEnd, &doc);

    let (first, last) = view.selection().unwrap();
    let multi_rects = selection_rects(first, last, &doc).unwrap();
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
    let to = Caret {
        page: 0,
        glyph: doc[0].paragraphs[1].start,
    };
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
    let p1 = build_page(612.0, 792.0, &[&[line(90.0, 100.0, &["page", "figure."])]]);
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
fn motions_after_a_scroll_start_in_the_window() {
    let doc = twenty_page_doc();
    let scrolled = || {
        let mut view = View::new(sizes_of(&doc));
        view.viewport_mut().set_window(800.0, 600.0);
        view.set_caret(Caret { page: 0, glyph: 0 }, &doc);
        view.viewport_mut().scroll_by(0.0, 8000.0);
        view
    };
    let mut view = scrolled();
    let page = view.viewport().place().page;
    assert!(page > 5);
    assert_eq!(view.run(Command::Down, &doc), CommandOutcome::Done);
    assert!(view.caret().unwrap().page >= page);
    assert!(view.viewport().scroll().1 > 7900.0);

    let mut view = scrolled();
    view.run(Command::ToggleVisual, &doc);
    assert!(view.selection().unwrap().0.page >= page);

    let mut view = scrolled();
    view.set_search_matches(vec![match_at(0, 30, vec![]), match_at(12, 4, vec![])]);
    assert_eq!(view.current_match(), Some(1));
    assert_eq!(view.run(Command::NextMatch, &doc), CommandOutcome::Done);
    assert_eq!(view.caret(), Some(Caret { page: 12, glyph: 4 }));

    let mut view = scrolled();
    let outcome = view.run(Command::FollowLink, &doc);
    assert!(
        matches!(outcome, CommandOutcome::NeedLinks(p) if p >= page),
        "{outcome:?}"
    );
}

#[test]
fn first_motion_on_a_page_without_text_starts_after_it() {
    let doc = multi_page_doc();
    let mut view = View::new(sizes_of(&doc));
    view.viewport_mut().set_window(800.0, 600.0);
    view.viewport_mut().scroll_to_page(1);
    view.viewport_mut().scroll_by(0.0, 100.0);
    let shown: Vec<usize> = view.viewport().visible().iter().map(|v| v.page).collect();
    assert_eq!(shown, vec![1]);
    let scroll = view.viewport().scroll().1;
    assert_eq!(view.run(Command::Down, &doc), CommandOutcome::Done);
    assert_eq!(view.caret().unwrap().page, 2);
    assert!(view.viewport().scroll().1 >= scroll);
}

#[test]
fn a_jump_to_a_page_without_text_moves_the_caret_there() {
    let doc = multi_page_doc();
    let on_empty = Some(Caret { page: 1, glyph: 0 });
    let start = || {
        let mut view = View::new(sizes_of(&doc));
        view.viewport_mut().set_window(800.0, 600.0);
        view.run(Command::DocStart, &doc);
        view
    };

    let mut view = start();
    view.run(Command::Digit(2), &doc);
    view.run(Command::DocEnd, &doc);
    assert_eq!(view.caret(), on_empty);
    view.run(Command::Down, &doc);
    assert_eq!(view.caret().unwrap().page, 2);

    let mut view = start();
    view.arrive_from_source(1, Some(3), Rect::default(), true, &doc);
    assert_eq!(view.caret(), on_empty);

    let mut view = start();
    let link = Link {
        rect: doc[0].glyphs[0].rect,
        target: LinkTarget::Page {
            page: 1,
            x: None,
            y: None,
        },
    };
    view.set_page_links(0, vec![link]);
    assert_eq!(view.run(Command::FollowLink, &doc), CommandOutcome::Done);
    assert_eq!(view.caret(), on_empty);
    view.run(Command::JumpBack, &doc);
    assert_eq!(view.caret(), Some(Caret { page: 0, glyph: 0 }));
}

#[test]
fn settle_caret_gives_the_caret_where_a_motion_starts() {
    let doc = twenty_page_doc();
    let mut view = View::new(sizes_of(&doc));
    view.viewport_mut().set_window(800.0, 600.0);
    let inside = Caret { page: 0, glyph: 30 };
    view.set_caret(inside, &doc);
    assert_eq!(view.settle_caret(&doc), Ok(Some(inside)));
    assert_eq!(view.caret(), Some(inside));

    view.viewport_mut().scroll_by(0.0, 8000.0);
    let settled = view.settle_caret(&doc).unwrap().unwrap();
    assert!(settled.page >= view.viewport().place().page);
    assert_eq!(view.caret(), Some(settled));
    let rects = view.caret_rects(&doc).unwrap();
    let win = view
        .viewport()
        .rect_to_window(rects.page, rects.caret)
        .unwrap();
    assert!(win.y1 > 0.0 && win.y0 < 600.0);

    let mut partial: Vec<Option<PageText>> = doc.iter().cloned().map(Some).collect();
    partial[5] = None;
    let mut view = View::new(sizes_of(&doc));
    view.viewport_mut().set_window(800.0, 600.0);
    view.viewport_mut().scroll_to_page(5);
    assert_eq!(view.settle_caret(&partial), Err(5));
    assert_eq!(view.caret(), None);
    partial[5] = Some(doc[5].clone());
    assert_eq!(
        view.settle_caret(&partial),
        Ok(Some(Caret { page: 5, glyph: 0 }))
    );
    assert_eq!(view.caret(), Some(Caret { page: 5, glyph: 0 }));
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
fn fit_page_button_fits_width_and_keeps_scroll_position() {
    let pages = vec![Size::new(612.0, 792.0); 5];
    let mut vp = Viewport::new(pages);
    vp.set_window(1000.0, 700.0);

    let p2_rect = vp.page_rect(2).unwrap();
    let p2_top = p2_rect.y0 + vp.scroll().1;
    let p2_h = p2_rect.y1 - p2_rect.y0;
    vp.scroll_to(0.0, p2_top + p2_h * 0.5);

    vp.set_mode(Mode::FitPage);
    let expected = (1000.0 - 24.0) / 612.0;
    assert_close(vp.scale(), expected, 1e-3);
    let r2 = vp.page_rect(2).unwrap();
    assert_close(r2.x0, 12.0, 1e-2);
    assert_close(r2.x1, 1000.0 - 12.0, 1e-2);
    assert_eq!(vp.place().page, 2);
    assert_close(vp.place().y, 0.5, 1e-2);

    vp.set_mode(Mode::FitText);
    vp.set_window(700.0, 700.0);
    vp.set_mode(Mode::FitPage);
    assert_close(vp.scale(), (700.0 - 24.0) / 612.0, 1e-3);
    assert_eq!(vp.place().page, 2);
    assert_close(vp.place().y, 0.5, 1e-2);
}

#[test]
fn paragraph_motions_skip_page_number_paragraphs_for_continuation() {
    let p0 = build_page(
        612.0,
        792.0,
        &[
            &[line(90.0, 100.0, &["First", "paragraph", "ends", "here."])],
            &[line(300.0, 750.0, &["1"])],
        ],
    );
    let p1 = build_page(
        612.0,
        792.0,
        &[
            &[line(90.0, 100.0, &["Second", "page", "body", "text."])],
            &[line(300.0, 750.0, &["2"])],
        ],
    );
    let doc = vec![p0, p1];
    let mut view = View::new(sizes_of(&doc));
    view.viewport_mut().set_window(800.0, 600.0);

    view.run(Command::DocStart, &doc);
    view.run(Command::ParagraphForward, &doc);
    assert_eq!(view.caret(), Some(Caret { page: 1, glyph: 0 }));
    view.run(Command::ParagraphBackward, &doc);
    assert_eq!(view.caret(), Some(Caret { page: 0, glyph: 0 }));

    put_caret(&mut view, Caret { page: 1, glyph: 5 }, &doc);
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
    put_caret(&mut view2, Caret { page: 1, glyph: 4 }, &cont_doc);
    view2.run(Command::ParagraphBackward, &cont_doc);
    assert_eq!(view2.caret(), Some(Caret { page: 0, glyph: 0 }));
    view2.run(Command::ParagraphForward, &cont_doc);
    let end = cont_doc[1].paragraphs[0].end - 1;
    assert_eq!(
        view2.caret(),
        Some(Caret {
            page: 1,
            glyph: end
        })
    );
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
        assert_eq!(
            view.caret(),
            Some(Caret {
                page: 0,
                glyph: expected
            })
        );
    }
    for expected in [9usize, 7, 4, 3, 0] {
        view.run(Command::WordBackward, &doc);
        assert_eq!(
            view.caret(),
            Some(Caret {
                page: 0,
                glyph: expected
            })
        );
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

#[test]
fn search_next_prev_move_from_caret_and_wrap_around() {
    let doc = multi_page_doc();
    let mut view = View::new(sizes_of(&doc));
    view.viewport_mut().set_window(800.0, 600.0);

    let m0 = SearchMatch {
        page: 0,
        glyphs: 5..9,
        rects: vec![doc[0].glyphs[5].rect],
    };
    let m1 = SearchMatch {
        page: 0,
        glyphs: 20..24,
        rects: vec![doc[0].glyphs[20].rect],
    };
    let m2 = SearchMatch {
        page: 2,
        glyphs: 3..7,
        rects: vec![doc[2].glyphs[3].rect],
    };

    view.set_caret(Caret { page: 0, glyph: 10 }, &doc);
    view.set_search_matches(vec![m2.clone(), m0.clone(), m1.clone()]);
    assert_eq!(view.search_matches().len(), 3);
    assert_eq!(view.current_match(), Some(1));

    assert_eq!(view.jump_to_current_match(&doc), CommandOutcome::Done);
    assert_eq!(view.caret(), Some(Caret { page: 0, glyph: 20 }));

    assert_eq!(view.run(Command::NextMatch, &doc), CommandOutcome::Done);
    assert_eq!(view.current_match(), Some(2));
    assert_eq!(view.caret(), Some(Caret { page: 2, glyph: 3 }));
    assert!(view.viewport().scroll().1 > 0.0);

    assert_eq!(view.run(Command::NextMatch, &doc), CommandOutcome::Done);
    assert_eq!(view.current_match(), Some(0));
    assert_eq!(view.caret(), Some(Caret { page: 0, glyph: 5 }));

    assert_eq!(view.run(Command::PrevMatch, &doc), CommandOutcome::Done);
    assert_eq!(view.current_match(), Some(2));
    assert_eq!(view.caret(), Some(Caret { page: 2, glyph: 3 }));

    put_caret(&mut view, Caret { page: 0, glyph: 12 }, &doc);
    assert_eq!(view.run(Command::PrevMatch, &doc), CommandOutcome::Done);
    assert_eq!(view.current_match(), Some(0));
    assert_eq!(view.caret(), Some(Caret { page: 0, glyph: 5 }));

    view.run(Command::Digit(2), &doc);
    assert_eq!(view.run(Command::NextMatch, &doc), CommandOutcome::Done);
    assert_eq!(view.current_match(), Some(2));
    assert_eq!(view.caret(), Some(Caret { page: 2, glyph: 3 }));

    view.clear_search();
    assert!(view.search_matches().is_empty());
    assert_eq!(view.current_match(), None);
    assert_eq!(view.run(Command::NextMatch, &doc), CommandOutcome::Done);
}

#[test]
fn follow_link_handles_page_target_uri_missing_target_and_need_links() {
    let doc = multi_page_doc();
    let mut partial: Vec<Option<PageText>> = vec![Some(doc[0].clone()), Some(doc[1].clone()), None];
    let mut view = View::new(sizes_of(&doc));
    view.viewport_mut().set_window(800.0, 600.0);

    let g_page = doc[0].glyphs[0].rect;
    let g_uri = doc[0].glyphs[6].rect;
    let g_missing = doc[0].glyphs[12].rect;
    let target_rect = doc[2].glyphs[4].rect;

    view.set_caret(Caret { page: 0, glyph: 0 }, &partial);
    assert_eq!(
        view.run(Command::FollowLink, &partial),
        CommandOutcome::NeedLinks(0)
    );

    view.set_page_links(
        0,
        vec![
            Link {
                rect: g_page,
                target: LinkTarget::Page {
                    page: 2,
                    x: Some((target_rect.x0 + target_rect.x1) * 0.5),
                    y: Some((target_rect.y0 + target_rect.y1) * 0.5),
                },
            },
            Link {
                rect: g_uri,
                target: LinkTarget::Uri("https://example.org/paper".to_string()),
            },
            Link {
                rect: g_missing,
                target: LinkTarget::Page {
                    page: 99,
                    x: None,
                    y: None,
                },
            },
        ],
    );

    assert_eq!(
        view.run(Command::FollowLink, &partial),
        CommandOutcome::NeedPage(2)
    );
    assert_eq!(view.caret(), Some(Caret { page: 0, glyph: 0 }));

    partial[2] = Some(doc[2].clone());
    assert_eq!(
        view.run(Command::FollowLink, &partial),
        CommandOutcome::Done
    );
    assert_eq!(view.caret(), Some(Caret { page: 2, glyph: 4 }));
    assert!(view.viewport().scroll().1 > 1000.0);

    put_caret(&mut view, Caret { page: 0, glyph: 6 }, &partial);
    assert_eq!(
        view.run(Command::FollowLink, &partial),
        CommandOutcome::OpenUri("https://example.org/paper".to_string())
    );
    assert_eq!(view.caret(), Some(Caret { page: 0, glyph: 6 }));

    view.set_caret(Caret { page: 0, glyph: 12 }, &partial);
    assert_eq!(
        view.run(Command::FollowLink, &partial),
        CommandOutcome::Done
    );
    assert_eq!(view.caret(), Some(Caret { page: 0, glyph: 12 }));

    view.set_caret(Caret { page: 0, glyph: 3 }, &partial);
    assert_eq!(
        view.run(Command::FollowLink, &partial),
        CommandOutcome::Done
    );
    assert_eq!(view.caret(), Some(Caret { page: 0, glyph: 3 }));

    view.set_page_links(
        0,
        vec![Link {
            rect: doc[0].glyphs[1].rect,
            target: LinkTarget::Page {
                page: 2,
                x: None,
                y: None,
            },
        }],
    );
    view.set_caret(Caret { page: 0, glyph: 1 }, &partial);
    assert_eq!(
        view.run(Command::FollowLink, &partial),
        CommandOutcome::Done
    );
    assert_eq!(view.caret(), Some(Caret { page: 2, glyph: 0 }));
    assert_close(view.viewport().page_rect(2).unwrap().y0, 12.0, 1e-2);
}

#[test]
fn jump_back_restores_shared_jump_list_across_links_source_and_search() {
    let doc = multi_page_doc();
    let mut view = View::new(sizes_of(&doc));
    view.viewport_mut().set_window(800.0, 600.0);

    view.set_caret(Caret { page: 0, glyph: 0 }, &doc);
    let r2 = doc[2].glyphs[3].rect;
    assert_eq!(
        view.arrive_from_source(2, Some(3), r2, true, &doc),
        CommandOutcome::Done
    );
    assert_eq!(view.caret(), Some(Caret { page: 2, glyph: 3 }));

    let g0_rect = doc[0].glyphs[12].rect;
    view.set_page_links(
        2,
        vec![Link {
            rect: r2,
            target: LinkTarget::Page {
                page: 0,
                x: Some((g0_rect.x0 + g0_rect.x1) * 0.5),
                y: Some((g0_rect.y0 + g0_rect.y1) * 0.5),
            },
        }],
    );
    assert_eq!(view.run(Command::FollowLink, &doc), CommandOutcome::Done);
    assert_eq!(view.caret(), Some(Caret { page: 0, glyph: 12 }));

    view.set_search_matches(vec![SearchMatch {
        page: 2,
        glyphs: 6..10,
        rects: vec![doc[2].glyphs[6].rect],
    }]);
    assert_eq!(view.jump_to_current_match(&doc), CommandOutcome::Done);
    assert_eq!(view.caret(), Some(Caret { page: 2, glyph: 6 }));

    assert_eq!(view.run(Command::JumpBack, &doc), CommandOutcome::Done);
    assert_eq!(view.caret(), Some(Caret { page: 0, glyph: 12 }));

    assert_eq!(view.run(Command::JumpBack, &doc), CommandOutcome::Done);
    assert_eq!(view.caret(), Some(Caret { page: 2, glyph: 3 }));

    assert_eq!(view.run(Command::JumpBack, &doc), CommandOutcome::Done);
    assert_eq!(view.caret(), Some(Caret { page: 0, glyph: 0 }));

    assert_eq!(view.run(Command::JumpBack, &doc), CommandOutcome::Done);
    assert_eq!(view.caret(), Some(Caret { page: 0, glyph: 0 }));
}

#[test]
fn word_motions_with_huge_count_across_many_pages() {
    let sample = build_page(
        612.0,
        792.0,
        &[&[
            line(90.0, 100.0, &["one", "two", "three", "four", "five"]),
            line(90.0, 120.0, &["six", "seven", "eight", "nine", "ten"]),
        ]],
    );
    let doc: Vec<PageText> = vec![sample; 300];
    let mut view = View::new(sizes_of(&doc));
    view.viewport_mut().set_window(800.0, 600.0);

    let last_glyph = doc[299].glyphs.len() - 1;
    put_caret(
        &mut view,
        Caret {
            page: 299,
            glyph: last_glyph,
        },
        &doc,
    );
    for d in [1u8, 0, 0, 0, 0, 0] {
        view.run(Command::Digit(d), &doc);
    }
    assert_eq!(view.run(Command::WordBackward, &doc), CommandOutcome::Done);
    assert_eq!(view.caret(), Some(Caret { page: 0, glyph: 0 }));

    for d in [1u8, 0, 0, 0, 0, 0] {
        view.run(Command::Digit(d), &doc);
    }
    assert_eq!(view.run(Command::WordForward, &doc), CommandOutcome::Done);
    assert_eq!(
        view.caret(),
        Some(Caret {
            page: 299,
            glyph: last_glyph
        })
    );

    put_caret(&mut view, Caret { page: 0, glyph: 0 }, &doc);
    for d in [1u8, 0, 0, 0, 0, 0] {
        view.run(Command::Digit(d), &doc);
    }
    assert_eq!(view.run(Command::WordEnd, &doc), CommandOutcome::Done);
    assert_eq!(
        view.caret(),
        Some(Caret {
            page: 299,
            glyph: last_glyph
        })
    );
}

#[test]
fn goto_page_scrolls_to_top_even_when_first_line_visible() {
    let doc = twenty_page_doc();
    let mut view = View::new(sizes_of(&doc));
    view.viewport_mut().set_window(800.0, 600.0);

    let p11_top = view.viewport().page_rect(11).unwrap().y0 + view.viewport().scroll().1;
    view.viewport_mut().scroll_to(0.0, p11_top - 480.0);
    let before_y0 = view.viewport().page_rect(11).unwrap().y0;
    assert!(before_y0 > 400.0 && before_y0 < 560.0);

    view.run(Command::Digit(1), &doc);
    view.run(Command::Digit(2), &doc);
    assert_eq!(view.run(Command::DocEnd, &doc), CommandOutcome::Done);
    assert_eq!(view.caret(), Some(Caret { page: 11, glyph: 0 }));
    assert_close(view.viewport().page_rect(11).unwrap().y0, 12.0, 1e-2);
}

#[test]
fn document_jumps_are_recorded_and_jump_back_returns_to_caret_and_scroll() {
    let doc = twenty_page_doc();
    let mut view = View::new(sizes_of(&doc));
    view.viewport_mut().set_window(800.0, 600.0);
    let from = Caret {
        page: 7,
        glyph: 130,
    };
    for (digits, command) in [
        (vec![], Command::DocStart),
        (vec![], Command::DocEnd),
        (vec![1, 2], Command::DocEnd),
        (vec![3], Command::DocStart),
    ] {
        view.set_caret(from, &doc);
        view.viewport_mut().reveal(7, doc[7].glyphs[130].rect);
        view.viewport_mut().scroll_by(0.0, 37.0);
        let scroll = view.viewport().scroll().1;
        for d in digits {
            view.run(Command::Digit(d), &doc);
        }
        assert_eq!(view.run(command, &doc), CommandOutcome::Done);
        assert_ne!(view.caret(), Some(from));
        assert_eq!(view.run(Command::JumpBack, &doc), CommandOutcome::Done);
        assert_eq!(view.caret(), Some(from));
        assert_close(view.viewport().scroll().1, scroll, 1.0);
    }
}

#[test]
fn jump_back_takes_a_count_and_ignores_steps_and_jumps_in_place() {
    let doc = twenty_page_doc();
    let mut view = View::new(sizes_of(&doc));
    view.viewport_mut().set_window(800.0, 600.0);
    let from = Caret { page: 4, glyph: 9 };
    view.set_caret(from, &doc);
    view.run(Command::DocStart, &doc);
    view.run(Command::DocStart, &doc);
    view.run(Command::DocStart, &doc);
    view.run(Command::Down, &doc);
    view.run(Command::WordForward, &doc);
    assert_eq!(view.run(Command::JumpBack, &doc), CommandOutcome::Done);
    assert_eq!(view.caret(), Some(from));

    view.run(Command::DocStart, &doc);
    view.run(Command::DocEnd, &doc);
    view.run(Command::Digit(2), &doc);
    view.run(Command::JumpBack, &doc);
    assert_eq!(view.caret(), Some(from));
}

#[test]
fn jump_is_recorded_once_when_target_page_loads_late() {
    let doc = multi_page_doc();
    let mut partial: Vec<Option<PageText>> = vec![Some(doc[0].clone()), Some(doc[1].clone()), None];
    let mut view = View::new(sizes_of(&doc));
    view.viewport_mut().set_window(800.0, 600.0);
    let from = Caret { page: 0, glyph: 8 };
    view.set_caret(from, &partial);
    assert_eq!(
        view.run(Command::DocEnd, &partial),
        CommandOutcome::NeedPage(2)
    );
    assert_eq!(view.run(Command::JumpBack, &partial), CommandOutcome::Done);
    assert_eq!(view.caret(), Some(from));

    partial[2] = Some(doc[2].clone());
    view.run(Command::DocEnd, &partial);
    assert_eq!(view.caret().unwrap().page, 2);
    view.run(Command::JumpBack, &partial);
    assert_eq!(view.caret(), Some(from));
}

fn match_at(page: usize, glyph: usize, rects: Vec<Rect>) -> SearchMatch {
    SearchMatch {
        page,
        glyphs: glyph..glyph + 3,
        rects,
    }
}

#[test]
fn search_without_caret_starts_at_visible_page() {
    let doc = twenty_page_doc();
    let matches: Vec<SearchMatch> = [2, 9, 15].map(|p| match_at(p, 4, vec![])).to_vec();
    let start = |view: &mut View| {
        view.viewport_mut().set_window(800.0, 600.0);
        view.viewport_mut().scroll_to(0.0, 6000.0);
        let page = view.viewport().place().page;
        assert!(page > 2 && page < 9);
        view.set_search_matches(matches.clone());
    };
    let mut view = View::new(sizes_of(&doc));
    start(&mut view);
    assert_eq!(view.current_match(), Some(1));
    view.jump_to_current_match(&doc);
    assert_eq!(view.caret(), Some(Caret { page: 9, glyph: 4 }));

    let mut view = View::new(sizes_of(&doc));
    start(&mut view);
    view.run(Command::NextMatch, &doc);
    assert_eq!(view.caret(), Some(Caret { page: 9, glyph: 4 }));

    let mut view = View::new(sizes_of(&doc));
    start(&mut view);
    view.run(Command::PrevMatch, &doc);
    assert_eq!(view.caret(), Some(Caret { page: 2, glyph: 4 }));
}

#[test]
fn search_jump_leaves_the_match_under_the_caret() {
    let doc = twenty_page_doc();
    let mut view = View::new(sizes_of(&doc));
    view.viewport_mut().set_window(800.0, 600.0);
    put_caret(&mut view, Caret { page: 2, glyph: 4 }, &doc);
    view.set_search_matches(vec![match_at(2, 4, vec![]), match_at(9, 4, vec![])]);
    assert_eq!(view.current_match(), Some(1));
    view.jump_to_current_match(&doc);
    assert_eq!(view.caret(), Some(Caret { page: 9, glyph: 4 }));
    assert_eq!(view.current_match(), Some(1));
    view.run(Command::JumpBack, &doc);
    assert_eq!(view.caret(), Some(Caret { page: 2, glyph: 4 }));
}

#[test]
fn search_asks_for_the_page_of_a_match_and_keeps_the_count() {
    let doc = twenty_page_doc();
    let mut partial: Vec<Option<PageText>> = doc.iter().cloned().map(Some).collect();
    partial[9] = None;
    let mut view = View::new(sizes_of(&doc));
    view.viewport_mut().set_window(800.0, 600.0);
    let from = Caret { page: 0, glyph: 0 };
    view.set_caret(from, &partial);
    let rect = doc[9].glyphs[4].rect;
    view.set_search_matches(vec![match_at(3, 4, vec![]), match_at(9, 4, vec![rect])]);
    view.run(Command::Digit(2), &partial);
    assert_eq!(
        view.run(Command::NextMatch, &partial),
        CommandOutcome::NeedPage(9)
    );
    assert_eq!(view.caret(), Some(from));
    assert_eq!(view.pending_count(), Some(2));
    partial[9] = Some(doc[9].clone());
    assert_eq!(view.run(Command::NextMatch, &partial), CommandOutcome::Done);
    assert_eq!(view.caret(), Some(Caret { page: 9, glyph: 4 }));
    view.run(Command::JumpBack, &partial);
    assert_eq!(view.caret(), Some(from));
}

fn follow_to(doc: &[PageText], x: Option<f32>, y: Option<f32>) -> Option<Caret> {
    let mut view = View::new(sizes_of(doc));
    view.viewport_mut().set_window(800.0, 600.0);
    view.set_caret(Caret { page: 0, glyph: 0 }, &doc);
    let link = Link {
        rect: doc[0].glyphs[0].rect,
        target: LinkTarget::Page { page: 1, x, y },
    };
    view.set_page_links(0, vec![link]);
    assert_eq!(view.run(Command::FollowLink, &doc), CommandOutcome::Done);
    view.caret()
}

#[test]
fn link_target_raised_by_one_line_skip_reaches_its_own_line() {
    let source = build_page(612.0, 792.0, &[&[line(90.0, 100.0, &["see", "one"])]]);
    let target = build_page(
        612.0,
        792.0,
        &[
            &[line(90.0, 100.0, &["first", "entry"])],
            &[line(90.0, 114.0, &["second", "entry"])],
            &[line(90.0, 128.0, &["third", "entry"])],
        ],
    );
    let doc = [source, target];
    let raised = |li: usize| {
        let glyph = &doc[1].glyphs[doc[1].lines[li].start];
        glyph.baseline - 12.0
    };
    for li in 0..3 {
        let expected = Some(Caret {
            page: 1,
            glyph: doc[1].lines[li].start,
        });
        assert_eq!(follow_to(&doc, Some(88.0), Some(raised(li))), expected);
        assert_eq!(follow_to(&doc, None, Some(raised(li))), expected);
    }
    let last = Some(Caret {
        page: 1,
        glyph: doc[1].lines[2].start,
    });
    assert_eq!(follow_to(&doc, Some(88.0), Some(700.0)), last);
}

#[test]
fn link_target_stays_in_the_column_of_its_position() {
    let source = build_page(612.0, 792.0, &[&[line(90.0, 100.0, &["see", "one"])]]);
    let target = build_page(
        612.0,
        792.0,
        &[
            &[
                line(54.0, 100.0, &["left", "column", "words", "here"]),
                line(54.0, 114.0, &["left", "column", "again"]),
            ],
            &[
                line(318.0, 97.0, &["right", "column", "words"]),
                line(318.0, 111.0, &["right", "column", "again"]),
            ],
        ],
    );
    let doc = [source, target];
    let at = |li: usize| {
        Some(Caret {
            page: 1,
            glyph: doc[1].lines[li].start,
        })
    };
    assert_eq!(follow_to(&doc, Some(54.0), Some(95.0)), at(0));
    assert_eq!(follow_to(&doc, Some(54.0), Some(109.0)), at(1));
    assert_eq!(follow_to(&doc, Some(318.0), Some(92.0)), at(2));
    assert_eq!(follow_to(&doc, Some(318.0), Some(105.0)), at(3));
}

#[test]
fn place_after_a_jump_to_a_page_is_the_top_of_that_page() {
    let sizes: Vec<Size> = [792.0, 500.0, 842.0, 792.0, 600.0, 792.0]
        .map(|h| Size::new(612.0, h))
        .to_vec();
    let doc: Vec<PageText> = sizes
        .iter()
        .map(|s| {
            build_page(
                s.width,
                s.height,
                &[&[line(90.0, 100.0, &["some", "words"])]],
            )
        })
        .collect();
    let jumps: [fn(&mut View, &Vec<PageText>); 3] = [
        |view, doc| {
            view.run(Command::Digit(3), doc);
            view.run(Command::DocEnd, doc);
        },
        |view, _| {
            let y = view.viewport().page_rect(2).unwrap().y0;
            view.viewport_mut().scroll_by(0.0, y - 12.0);
            view.viewport_mut().set_mode(Mode::FitPage);
        },
        |view, doc| {
            view.set_caret(Caret { page: 0, glyph: 0 }, doc);
            let link = Link {
                rect: doc[0].glyphs[0].rect,
                target: LinkTarget::Page {
                    page: 2,
                    x: None,
                    y: None,
                },
            };
            view.set_page_links(0, vec![link]);
            view.run(Command::FollowLink, doc);
        },
    ];
    for (i, jump) in jumps.into_iter().enumerate() {
        for mode in [Mode::FitText, Mode::FitPage, Mode::Free] {
            let mut view = View::new(sizes.clone());
            view.viewport_mut().set_window(1000.0, 700.0);
            view.viewport_mut().set_mode(mode);
            jump(&mut view, &doc);
            let place = view.viewport().place();
            assert_eq!((place.page, place.y), (2, 0.0), "jump {i} {mode:?}");
            assert_close(view.viewport().page_rect(2).unwrap().y0, 12.0, 0.1);

            let mut fresh = Viewport::new(sizes.clone());
            fresh.set_window(1000.0, 700.0);
            fresh.restore(place);
            assert_eq!(fresh.place().page, 2);
            assert_close(fresh.page_rect(2).unwrap().y0, 12.0, 0.1);

            view.set_pages(sizes.clone());
            assert_close(view.viewport().page_rect(2).unwrap().y0, 12.0, 0.1);

            if view.viewport().mode() != Mode::Free {
                view.viewport_mut().set_window(900.0, 640.0);
                assert_eq!(view.viewport().place().page, 2);
                assert_close(view.viewport().page_rect(2).unwrap().y0, 12.0, 0.1);
            }
            if view.viewport().mode() == Mode::FitPage {
                assert_close(view.viewport().scale(), (900.0 - 24.0) / 612.0, 1e-3);
            }
        }
    }
}

fn zoomed(doc: &[PageText], zoom: f32, scroll: f32) -> View {
    let mut view = View::new(sizes_of(doc));
    view.viewport_mut().set_window(800.0, 600.0);
    let scale = view.viewport().scale();
    view.viewport_mut().zoom_at(zoom / scale, 0.0, 0.0);
    view.viewport_mut().scroll_to(300.0, scroll);
    view
}

fn body_lines(y0: f32, count: usize) -> Vec<LineSpec<'static>> {
    (0..count)
        .map(|i| {
            line(
                200.0,
                y0 + i as f32 * 14.0,
                &["half", "a", "window", "of", "lines"],
            )
        })
        .collect()
}

fn caret_window_y(view: &View, doc: &[PageText]) -> (f32, f32) {
    let caret = view.caret().unwrap();
    let rect = doc[caret.page].glyphs[caret.glyph].rect;
    let win = view.viewport().rect_to_window(caret.page, rect).unwrap();
    (win.y0, win.y1)
}

#[test]
fn half_pages_pass_a_figure_page_without_a_leap() {
    let doc = vec![
        build_page(612.0, 792.0, &[&body_lines(60.0, 49)]),
        empty_page(612.0, 792.0),
        build_page(612.0, 792.0, &[&body_lines(60.0, 49)]),
    ];
    let mut view = zoomed(&doc, 2.0, 1000.0);
    let last = Caret {
        page: 0,
        glyph: doc[0].lines[48].start,
    };
    view.set_caret(last, &doc);
    let mut scroll = 1000.0;
    for step in 1..=9 {
        assert_eq!(view.run(Command::HalfPageDown, &doc), CommandOutcome::Done);
        scroll += 300.0;
        assert_close(view.viewport().scroll().1, scroll, 0.1);
        if (2..=5).contains(&step) {
            assert_eq!(view.caret().unwrap().page, 0, "step {step}");
        } else {
            let (y0, y1) = caret_window_y(&view, &doc);
            assert!(y0 >= -0.1 && y1 <= 600.1, "step {step}: {y0}..{y1}");
        }
    }
    assert_eq!(view.caret().unwrap().page, 2);
    for step in 1..=9 {
        assert_eq!(view.run(Command::HalfPageUp, &doc), CommandOutcome::Done);
        scroll -= 300.0;
        assert_close(view.viewport().scroll().1, scroll, 0.1);
        assert!(view.caret().is_some(), "step {step}");
    }
    assert_eq!(view.caret().unwrap().page, 0);
}

#[test]
fn half_pages_pass_a_tall_figure_inside_a_page() {
    let mut lines = body_lines(60.0, 5);
    lines.extend(body_lines(620.0, 8));
    let doc = vec![build_page(612.0, 792.0, &[&lines])];
    let mut view = zoomed(&doc, 2.0, 0.0);
    view.set_caret(Caret { page: 0, glyph: 0 }, &doc);
    for scroll in [300.0, 600.0, 900.0, 1008.0] {
        view.run(Command::HalfPageDown, &doc);
        assert_close(view.viewport().scroll().1, scroll, 0.1);
    }
    let (y0, y1) = caret_window_y(&view, &doc);
    assert!(y0 >= 0.0 && y1 <= 600.0);
    for scroll in [708.0, 408.0, 108.0, 0.0] {
        view.run(Command::HalfPageUp, &doc);
        assert_close(view.viewport().scroll().1, scroll, 0.1);
    }
    let (y0, y1) = caret_window_y(&view, &doc);
    assert!(y0 >= 0.0 && y1 <= 600.0);
}

#[test]
fn half_page_waits_for_the_page_that_comes_into_view() {
    let doc = vec![
        build_page(612.0, 792.0, &[&body_lines(60.0, 49)]),
        build_page(612.0, 792.0, &[&body_lines(60.0, 49)]),
    ];
    let mut partial = vec![Some(doc[0].clone()), None];
    let mut view = zoomed(&doc, 2.0, 900.0);
    let from = Caret {
        page: 0,
        glyph: doc[0].lines[40].start,
    };
    view.set_caret(from, &partial);
    view.push_digit(2);
    assert_eq!(
        view.run(Command::HalfPageDown, &partial),
        CommandOutcome::NeedPage(1)
    );
    assert_eq!(view.caret(), Some(from));
    assert_eq!(view.pending_count(), Some(2));
    assert_close(view.viewport().scroll().1, 900.0, 0.1);
    partial[1] = Some(doc[1].clone());
    assert_eq!(
        view.run(Command::HalfPageDown, &partial),
        CommandOutcome::Done
    );
    assert_close(view.viewport().scroll().1, 1500.0, 0.1);
    assert_eq!(view.caret().unwrap().page, 1);
}

#[test]
fn half_page_keeps_the_column_of_the_caret() {
    let column = |x: f32, shift: f32| -> Vec<LineSpec<'static>> {
        (0..50)
            .map(|i| line(x, 60.0 + shift + i as f32 * 14.0, &["column", "of", "text"]))
            .collect()
    };
    let doc = vec![build_page(
        612.0,
        792.0,
        &[&column(54.0, 5.0), &column(318.0, 0.0)],
    )];
    for li in [3, 53] {
        let mut view = zoomed(&doc, 1.0, 0.0);
        view.viewport_mut().set_window(800.0, 400.0);
        view.set_caret(
            Caret {
                page: 0,
                glyph: doc[0].lines[li].start + 4,
            },
            &doc,
        );
        view.run(Command::HalfPageDown, &doc);
        let glyph = view.caret().unwrap().glyph;
        let now = doc[0]
            .lines
            .iter()
            .position(|l| l.contains(&glyph))
            .unwrap();
        assert_eq!(now / 50, li / 50);
        assert!(now > li + 10);
    }
}

fn all_text(doc: &[PageText]) -> String {
    let last = doc.len() - 1;
    selection_text(
        Caret { page: 0, glyph: 0 },
        Caret {
            page: last,
            glyph: doc[last].glyphs.len() - 1,
        },
        &doc,
    )
    .unwrap()
}

fn letter_page(paragraphs: &[&[LineSpec<'_>]]) -> PageText {
    build_page(612.0, 792.0, paragraphs)
}

#[test]
fn yank_across_pages_leaves_out_page_numbers_and_running_heads() {
    let number = |n: &'static [&'static str]| line(300.0, 750.0, n);
    let doc = vec![
        letter_page(&[
            &[line(90.0, 700.0, &["The", "algorithm", "con-"])],
            &[number(&["1"])],
        ]),
        letter_page(&[
            &[line(90.0, 60.0, &["2", "SHORT", "TITLE"])],
            &[
                line(90.0, 100.0, &["verges", "after"]),
                line(90.0, 114.0, &["ten"]),
            ],
            &[line(90.0, 140.0, &["We", "stop", "it", "once"])],
        ]),
        empty_page(612.0, 792.0),
        letter_page(&[&[number(&["4"])]]),
        letter_page(&[
            &[line(90.0, 60.0, &["AN", "AUTHOR"])],
            &[line(500.0, 60.0, &["5"])],
            &[line(90.0, 100.0, &["the", "error", "is", "small."])],
        ]),
    ];
    assert_eq!(
        all_text(&doc[..2]),
        "The algorithm converges after ten\n\nWe stop it once"
    );
    assert_eq!(
        all_text(&doc),
        "The algorithm converges after ten\n\nWe stop it once the error is small."
    );
}

#[test]
fn yank_across_pages_keeps_headings_and_short_first_lines() {
    let first = || letter_page(&[&[line(90.0, 700.0, &["The", "end", "of", "it."])]]);
    let heading = LineSpec {
        size: 14.0,
        ..line(90.0, 60.0, &["2", "Results"])
    };
    let body = || {
        [
            line(90.0, 100.0, &["We", "show", "a"]),
            line(90.0, 114.0, &["table."]),
        ]
    };
    let doc = vec![first(), letter_page(&[&[heading], &body()])];
    assert_eq!(
        all_text(&doc),
        "The end of it.\n\n2 Results\n\nWe show a table."
    );
    let close = line(90.0, 80.0, &["2", "Results"]);
    let doc = vec![first(), letter_page(&[&[close], &body()])];
    assert_eq!(
        all_text(&doc),
        "The end of it.\n\n2 Results\n\nWe show a table."
    );
    let sentence = line(90.0, 60.0, &["This", "holds", "for", "all", "cases."]);
    let doc = vec![first(), letter_page(&[&[sentence], &body()])];
    assert_eq!(
        all_text(&doc),
        "The end of it.\n\nThis holds for all cases.\n\nWe show a table."
    );
}

#[test]
fn yank_joins_a_paragraph_that_goes_on_in_the_next_column() {
    let doc = vec![letter_page(&[
        &[
            line(54.0, 100.0, &["All", "runs", "of", "it"]),
            line(54.0, 700.0, &["con-"]),
        ],
        &[line(318.0, 100.0, &["verge", "in", "the", "end."])],
        &[line(330.0, 130.0, &["A", "new", "one."])],
    ])];
    assert_eq!(
        all_text(&doc),
        "All runs of it converge in the end.\n\nA new one."
    );
    let doc = vec![letter_page(&[
        &[line(54.0, 700.0, &["All", "runs", "stop."])],
        &[line(318.0, 100.0, &["A", "new", "one."])],
    ])];
    assert_eq!(all_text(&doc), "All runs stop.\n\nA new one.");
    let doc = vec![letter_page(&[
        &[line(54.0, 100.0, &["A", "title"])],
        &[line(54.0, 130.0, &["and", "a", "text"])],
    ])];
    assert_eq!(all_text(&doc), "A title\n\nand a text");
}

fn paper_with_heads_and_notes() -> Vec<PageText> {
    let note = |y0: f32, words: &'static [&'static str]| LineSpec {
        size: 8.0,
        ..line(90.0, y0, words)
    };
    vec![
        letter_page(&[
            &[line(90.0, 100.0, &["A", "first", "paragraph", "stops."])],
            &[
                line(105.0, 130.0, &["Then", "a", "longer", "one"]),
                line(90.0, 144.0, &["goes", "on", "and", "on"]),
            ],
            &[note(700.0, &["1", "A", "note."])],
            &[note(712.0, &["2", "Two."])],
            &[line(300.0, 750.0, &["1"])],
        ]),
        empty_page(612.0, 792.0),
        letter_page(&[&[line(300.0, 750.0, &["3"])]]),
        letter_page(&[
            &[line(90.0, 60.0, &["SHORT", "TITLE"])],
            &[
                line(90.0, 100.0, &["until", "the", "next"]),
                line(90.0, 114.0, &["page."]),
            ],
            &[line(105.0, 140.0, &["Here", "is", "a", "last", "one."])],
            &[line(300.0, 750.0, &["4"])],
        ]),
    ]
}

#[test]
fn paragraph_motions_stop_only_on_body_paragraphs() {
    let doc = paper_with_heads_and_notes();
    let start = |page: usize, para: usize| {
        Some(Caret {
            page,
            glyph: doc[page].paragraphs[para].start,
        })
    };
    let mut view = View::new(sizes_of(&doc));
    view.viewport_mut().set_window(800.0, 600.0);
    view.set_caret(Caret { page: 0, glyph: 0 }, &doc);
    for expected in [start(0, 1), start(3, 2)] {
        view.run(Command::ParagraphForward, &doc);
        assert_eq!(view.caret(), expected);
    }
    let end = Some(Caret {
        page: 3,
        glyph: doc[3].paragraphs[2].end - 1,
    });
    for _ in 0..2 {
        view.run(Command::ParagraphForward, &doc);
        assert_eq!(view.caret(), end);
    }
    for expected in [start(3, 2), start(0, 1), start(0, 0), start(0, 0)] {
        view.run(Command::ParagraphBackward, &doc);
        assert_eq!(view.caret(), expected);
    }
    view.run(Command::Digit(2), &doc);
    view.run(Command::ParagraphForward, &doc);
    assert_eq!(view.caret(), start(3, 2));
    view.run(Command::Digit(2), &doc);
    view.run(Command::ParagraphBackward, &doc);
    assert_eq!(view.caret(), start(0, 0));
}

#[test]
fn paragraph_motions_leave_heads_notes_and_page_numbers() {
    let doc = paper_with_heads_and_notes();
    let start = |page: usize, para: usize| Caret {
        page,
        glyph: doc[page].paragraphs[para].start,
    };
    let mut view = View::new(sizes_of(&doc));
    view.viewport_mut().set_window(800.0, 600.0);
    for (from, command, expected) in [
        (start(0, 2), Command::ParagraphForward, start(3, 2)),
        (start(0, 2), Command::ParagraphBackward, start(0, 1)),
        (start(0, 4), Command::ParagraphBackward, start(0, 1)),
        (start(3, 0), Command::ParagraphForward, start(3, 1)),
        (start(3, 0), Command::ParagraphBackward, start(0, 1)),
        (start(3, 3), Command::ParagraphForward, start(3, 3)),
        (start(3, 3), Command::ParagraphBackward, start(3, 2)),
        (start(2, 0), Command::ParagraphBackward, start(0, 1)),
    ] {
        put_caret(&mut view, from, &doc);
        view.run(command, &doc);
        assert_eq!(view.caret(), Some(expected), "{command:?} from {from:?}");
    }
}

#[test]
fn current_match_while_typing_is_the_one_that_enter_reaches() {
    let doc = twenty_page_doc();
    let places = [(2, 4), (2, 30), (9, 4)];
    let matches: Vec<SearchMatch> = places.map(|(p, g)| match_at(p, g, vec![])).to_vec();
    let carets = [
        None,
        Some((0, 0)),
        Some((2, 4)),
        Some((2, 5)),
        Some((2, 30)),
        Some((9, 4)),
        Some((12, 0)),
    ];
    for caret in carets {
        for count in 1..=3 {
            let mut view = View::new(sizes_of(&doc));
            view.viewport_mut().set_window(800.0, 600.0);
            if let Some((page, glyph)) = caret {
                put_caret(&mut view, Caret { page, glyph }, &doc);
            }
            view.set_search_matches(matches[..count].to_vec());
            let shown = view.current_match();
            assert!(shown.is_some());
            view.jump_to_current_match(&doc);
            assert_eq!(view.current_match(), shown, "{caret:?} of {count}");
            let (page, glyph) = places[shown.unwrap()];
            assert_eq!(view.caret(), Some(Caret { page, glyph }));
        }
    }
}

#[test]
fn document_start_shows_the_top_of_the_page() {
    let doc_with_title_at = |y: f32| {
        let mut doc = twenty_page_doc();
        doc[0] = letter_page(&[&[line(200.0, y, &["A", "title"])]]);
        doc
    };
    let doc = doc_with_title_at(120.0);
    let mut view = zoomed(&doc, 2.5, 9000.0);
    view.set_caret(Caret { page: 5, glyph: 0 }, &doc);
    assert_eq!(view.run(Command::DocStart, &doc), CommandOutcome::Done);
    assert_eq!(view.caret(), Some(Caret { page: 0, glyph: 0 }));
    assert_eq!(view.viewport().scroll().1, 0.0);

    view.viewport_mut().scroll_to(300.0, 150.0);
    view.run(Command::DocStart, &doc);
    assert_eq!(view.viewport().scroll().1, 0.0);

    let doc = doc_with_title_at(500.0);
    let mut view = zoomed(&doc, 2.5, 9000.0);
    view.set_caret(Caret { page: 5, glyph: 0 }, &doc);
    view.run(Command::DocStart, &doc);
    let (y0, y1) = caret_window_y(&view, &doc);
    assert!(y0 >= 0.0 && y1 <= 600.0);
}

#[test]
fn caret_stays_on_its_page_when_a_build_makes_the_page_shorter() {
    let long = twenty_page_doc();
    let mut short = long.clone();
    short[1] = letter_page(&[&[line(90.0, 100.0, &["only", "a", "few", "words"])]]);
    let last = short[1].glyphs.len() - 1;
    let rebuilt = || {
        let mut view = View::new(sizes_of(&long));
        view.viewport_mut().set_window(800.0, 600.0);
        put_caret(
            &mut view,
            Caret {
                page: 1,
                glyph: 400,
            },
            &long,
        );
        view.set_pages(sizes_of(&short));
        view
    };
    let end = Some(Caret {
        page: 1,
        glyph: last,
    });

    let mut view = rebuilt();
    view.update_text_box(&short);
    assert_eq!(view.caret(), end);

    let mut view = rebuilt();
    view.set_search_matches(vec![match_at(1, 4, vec![]), match_at(1, last, vec![])]);
    view.run(Command::PrevMatch, &short);
    assert_eq!(view.caret(), Some(Caret { page: 1, glyph: 4 }));
    view.run(Command::JumpBack, &short);
    assert_eq!(view.caret(), end);
}

#[test]
fn link_target_prefers_its_own_column_over_a_nearer_line() {
    let source = letter_page(&[&[line(90.0, 100.0, &["see", "one"])]]);
    let target = letter_page(&[
        &[
            line(54.0, 100.0, &["left", "column", "words"]),
            line(54.0, 114.0, &["left", "again"]),
            line(54.0, 229.0, &["below", "a", "formula"]),
            line(54.0, 689.0, &["last", "left"]),
        ],
        &[
            line(318.0, 100.0, &["right", "column", "words"]),
            line(318.0, 199.0, &["right", "again"]),
            line(318.0, 689.0, &["more", "text"]),
            line(318.0, 704.0, &["last", "right"]),
        ],
    ]);
    let doc = [source, target];
    let at = |li: usize| {
        Some(Caret {
            page: 1,
            glyph: doc[1].lines[li].start,
        })
    };
    assert_eq!(follow_to(&doc, Some(54.0), Some(200.0)), at(2));
    assert_eq!(follow_to(&doc, Some(54.0), Some(700.0)), at(3));
    assert_eq!(follow_to(&doc, Some(318.0), Some(190.0)), at(5));
    assert_eq!(follow_to(&doc, Some(318.0), Some(700.0)), at(7));
}

#[test]
fn link_target_in_one_column_takes_the_first_line_below() {
    let wide: &'static [&'static str] =
        &["wwwwwwwwwwwwwwwwwwww", "wwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwww"];
    let source = letter_page(&[&[line(90.0, 100.0, &["see", "one"])]]);
    let target = letter_page(&[&[
        line(90.0, 100.0, wide),
        line(90.0, 114.0, wide),
        line(90.0, 200.0, &["a", "short", "line"]),
        line(90.0, 212.0, wide),
        line(500.0, 260.0, &["(3)"]),
    ]]);
    let doc = [source, target];
    let caret = follow_to(&doc, Some(300.0), Some(190.0)).unwrap();
    assert!(doc[1].lines[2].contains(&caret.glyph));
}

#[test]
fn pages_that_the_source_does_not_have_are_not_asked_for() {
    let doc = vec![letter_page(&[&[line(90.0, 100.0, &["one", "page"])]])];
    let make = || {
        let mut view = View::new(vec![Size::new(612.0, 792.0); 3]);
        view.viewport_mut().set_window(800.0, 600.0);
        view.viewport_mut().scroll_to(0.0, 1500.0);
        view
    };
    let mut view = make();
    assert_eq!(view.hit_glyph(400.0, 300.0, &doc), Ok(None));
    assert_eq!(
        view.arrive_from_source(2, None, Rect::default(), true, &doc),
        CommandOutcome::Done
    );
    assert_eq!(view.caret(), None);
    view.set_search_matches(vec![match_at(2, 0, vec![])]);
    assert_eq!(view.jump_to_current_match(&doc), CommandOutcome::Done);
    for command in ALL_COMMANDS.iter().copied() {
        let outcome = make().run(command, &doc);
        assert!(
            !matches!(outcome, CommandOutcome::NeedPage(_)),
            "{command:?}"
        );
    }
}

#[test]
fn mode_that_is_set_before_the_pages_arrive_is_kept() {
    let mut vp = Viewport::new(vec![]);
    vp.set_window(800.0, 600.0);
    vp.restore(Place {
        page: 2,
        x: 0.5,
        y: 0.0,
        zoom: 1.5,
        mode: Mode::Free,
    });
    vp.set_mode(Mode::FitPage);
    vp.set_pages(vec![Size::new(612.0, 792.0); 4]);
    assert_eq!(vp.mode(), Mode::FitPage);
    assert_eq!(vp.place().page, 2);
    assert_close(vp.scale(), (800.0 - 24.0) / 612.0, 1e-3);
}

#[test]
fn caret_at_a_point_that_is_not_finite_is_none() {
    let page = two_column_page();
    for (x, y) in [
        (f32::NAN, f32::NAN),
        (f32::NAN, 100.0),
        (60.0, f32::NAN),
        (f32::INFINITY, 100.0),
        (60.0, f32::NEG_INFINITY),
    ] {
        assert_eq!(caret_at(&page, x, y), None);
    }
    assert!(caret_at(&page, -50.0, 5000.0).is_some());
}

#[test]
fn yank_keeps_a_heading_of_the_size_of_the_text_above_a_page_number() {
    let first = letter_page(&[&[line(90.0, 700.0, &["It", "ends."])]]);
    let second = letter_page(&[
        &[line(90.0, 73.0, &["5", "Outlook"])],
        &[
            line(90.0, 100.0, &["We", "go", "on"]),
            line(90.0, 114.0, &["later."]),
        ],
        &[line(300.0, 750.0, &["2"])],
    ]);
    let ticks = letter_page(&[
        &[line(90.0, 73.0, &["150"])],
        &[line(90.0, 105.0, &["of", "400."])],
        &[line(300.0, 750.0, &["3"])],
    ]);
    let last = letter_page(&[&[line(90.0, 100.0, &["Done."])]]);
    assert_eq!(
        all_text(&[first, second, ticks, last]),
        "It ends.\n\n5 Outlook\n\nWe go on later.\n\n150\n\nof 400.\n\nDone."
    );
}

#[test]
fn yank_leaves_out_a_running_head_close_to_the_text() {
    let head = |words: &'static [&'static str]| LineSpec {
        height: 8.0,
        size: 8.0,
        ..line(156.0, 40.0, words)
    };
    let number = |x: f32, words: &'static [&'static str]| LineSpec {
        height: 10.0,
        ..line(x, 38.5, words)
    };
    let body = |words: &'static [&'static str]| line(41.0, 60.4, words);
    let doc = vec![
        letter_page(&[
            &[body(&["All", "of", "it", "is"])],
            &[line(300.0, 750.0, &["SM1"])],
        ]),
        letter_page(&[
            &[number(53.0, &["SM2"])],
            &[head(&["TWO", "AUTHORS"])],
            &[body(&["one", "sentence", "that"])],
        ]),
        letter_page(&[
            &[head(&["A", "TITLE"])],
            &[number(428.0, &["SM3"])],
            &[body(&["goes", "on."])],
        ]),
    ];
    assert_eq!(all_text(&doc), "All of it is one sentence that goes on.");
}

#[test]
fn yank_does_not_join_cells_of_one_row() {
    let doc = vec![letter_page(&[
        &[line(54.0, 114.0, &["(3)"])],
        &[line(200.0, 108.0, &["x", "y"])],
        &[line(300.0, 102.0, &["z"])],
    ])];
    assert_eq!(all_text(&doc), "(3)\n\nx y\n\nz");
}

#[test]
fn small_text_without_a_mark_at_the_end_of_a_page_is_body() {
    let small = |y0: f32, words: &'static [&'static str]| LineSpec {
        size: 8.0,
        ..line(90.0, y0, words)
    };
    let doc = vec![letter_page(&[
        &body_lines(100.0, 6),
        &[small(300.0, &["import", "sys"])],
        &[small(700.0, &["1", "A", "note."])],
    ])];
    let mut view = View::new(sizes_of(&doc));
    view.viewport_mut().set_window(800.0, 600.0);
    view.set_caret(Caret { page: 0, glyph: 0 }, &doc);
    view.run(Command::ParagraphForward, &doc);
    let start = doc[0].paragraphs[1].start;
    assert_eq!(
        view.caret(),
        Some(Caret {
            page: 0,
            glyph: start
        })
    );
    view.run(Command::ParagraphForward, &doc);
    let end = doc[0].paragraphs[1].end - 1;
    assert_eq!(
        view.caret(),
        Some(Caret {
            page: 0,
            glyph: end
        })
    );
}

struct Counted<'a> {
    pages: &'a [PageText],
    calls: std::cell::Cell<usize>,
}

impl PageSource for Counted<'_> {
    fn page_count(&self) -> usize {
        self.pages.len()
    }

    fn page_text(&self, page: usize) -> Option<&PageText> {
        self.calls.set(self.calls.get() + 1);
        self.pages.get(page)
    }
}

#[test]
fn word_motions_read_each_page_a_few_times_whatever_the_count() {
    let page = build_page(
        612.0,
        792.0,
        &[&[line(
            90.0,
            100.0,
            &["one", "two", "three", "four", "five", "six", "seven"],
        )]],
    );
    let pages = vec![page; 300];
    let source = Counted {
        pages: &pages,
        calls: std::cell::Cell::new(0),
    };
    let first = Caret { page: 0, glyph: 0 };
    let last = Caret {
        page: 299,
        glyph: pages[299].glyphs.len() - 1,
    };
    for (command, from, to) in [
        (Command::WordBackward, last, first),
        (Command::WordForward, first, last),
        (Command::WordEnd, first, last),
    ] {
        let mut view = View::new(sizes_of(&pages));
        view.set_caret(from, &source);
        source.calls.set(0);
        view.run_with_count(command, Some(100_000), &source);
        assert_eq!(view.caret(), Some(to));
        assert!(source.calls.get() < 1000, "{}", source.calls.get());
    }
}

#[test]
fn selection_rects_need_only_the_visible_pages() {
    let doc = twenty_page_doc();
    let mut view = View::new(sizes_of(&doc));
    view.viewport_mut().set_window(800.0, 600.0);
    view.set_caret(Caret { page: 0, glyph: 40 }, &doc);
    view.run(Command::ToggleVisual, &doc);
    view.run(Command::DocEnd, &doc);

    let visible: Vec<usize> = view.viewport().visible().iter().map(|v| v.page).collect();
    assert!(visible.len() < 4);
    let partial: Vec<Option<PageText>> = doc
        .iter()
        .enumerate()
        .map(|(p, pt)| visible.contains(&p).then(|| pt.clone()))
        .collect();
    let rects = view.selection_rects(&partial).unwrap();
    let mut pages: Vec<usize> = rects.iter().map(|r| r.0).collect();
    pages.dedup();
    assert_eq!(pages, visible);
    let (from, to) = view.selection().unwrap();
    let mut all = selection_rects(from, to, &doc).unwrap();
    all.retain(|r| visible.contains(&r.0));
    assert_eq!(rects, all);

    view.viewport_mut().scroll_to(0.0, 0.0);
    assert_eq!(view.selection_rects(&partial), Err(0));
}

#[test]
fn yank_joins_only_a_word_that_was_broken_at_the_line_end() {
    for (first, second, expected) in [
        ("equi-", "librium", "equilibrium"),
        ("Newton-", "Raphson", "Newton-Raphson"),
        ("10-", "fold", "10-fold"),
        ("5-", "7", "5-7"),
        ("x-", "3", "x-3"),
        ("a -", "b", "a - b"),
        ("(a)-", "stable", "(a)- stable"),
        ("equi\u{AD}", "librium", "equilibrium"),
    ] {
        let first: Vec<&str> = first.split(' ').collect();
        let spec = |y0: f32, words| LineSpec {
            x0: 90.0,
            y0,
            height: 12.0,
            advance: 6.0,
            size: 10.0,
            words,
        };
        let second = [second];
        let doc = vec![build_page(
            612.0,
            792.0,
            &[&[spec(100.0, &first[..]), spec(120.0, &second[..])]],
        )];
        let to = Caret {
            page: 0,
            glyph: doc[0].glyphs.len() - 1,
        };
        let text = selection_text(Caret::default(), to, &doc).unwrap();
        assert_eq!(text, expected);
    }
}

const ALL_COMMANDS: [Command; 21] = [
    Command::Escape,
    Command::Left,
    Command::Right,
    Command::Down,
    Command::Up,
    Command::WordForward,
    Command::WordBackward,
    Command::WordEnd,
    Command::LineStart,
    Command::LineEnd,
    Command::DocStart,
    Command::DocEnd,
    Command::HalfPageDown,
    Command::HalfPageUp,
    Command::ParagraphBackward,
    Command::ParagraphForward,
    Command::ToggleVisual,
    Command::NextMatch,
    Command::PrevMatch,
    Command::FollowLink,
    Command::JumpBack,
];

#[test]
fn counts_above_the_limit_keep_their_direction() {
    let doc = multi_page_doc();
    let half = isize::MAX as usize + 1;
    for count in [half, usize::MAX] {
        let mut view = View::new(sizes_of(&doc));
        view.viewport_mut().set_window(800.0, 600.0);
        view.set_caret(Caret { page: 0, glyph: 4 }, &doc);
        view.run_with_count(Command::Left, Some(count), &doc);
        assert_eq!(view.caret(), Some(Caret { page: 0, glyph: 0 }));
        view.run_with_count(Command::Down, Some(count), &doc);
        assert_eq!(view.caret().unwrap().page, 2);
        view.run_with_count(Command::Up, Some(count), &doc);
        assert_eq!(view.caret().unwrap().page, 0);
        for command in ALL_COMMANDS {
            view.run_with_count(command, Some(count), &doc);
        }
    }
}

#[test]
fn reveal_of_a_rect_that_is_not_finite_keeps_the_scroll() {
    let mut vp = Viewport::new(vec![Size::new(612.0, 792.0); 5]);
    vp.set_window(800.0, 600.0);
    vp.scroll_to(0.0, 900.0);
    let before = vp.scroll();
    let (inf, nan) = (f32::INFINITY, f32::NAN);
    for (x0, y0, x1, y1) in [
        (nan, nan, nan, nan),
        (inf, inf, -inf, -inf),
        (-inf, 10.0, inf, 20.0),
        (10.0, nan, 20.0, 2000.0),
    ] {
        let rect = Rect { x0, y0, x1, y1 };
        vp.reveal(2, rect);
        vp.reveal_if_outside(2, rect);
        assert_eq!(vp.scroll(), before);
    }
    let huge = Rect {
        x0: f32::MAX,
        y0: f32::MAX,
        x1: -f32::MAX,
        y1: -f32::MAX,
    };
    vp.reveal(2, huge);
    assert!(vp.scroll().0.is_finite() && vp.scroll().1.is_finite());
}

#[test]
fn page_sizes_that_are_not_finite_keep_the_layout_finite() {
    for bad in [
        f32::NAN,
        f32::INFINITY,
        f32::NEG_INFINITY,
        -5.0,
        0.0,
        f32::MAX,
    ] {
        for mode in [Mode::FitText, Mode::FitPage, Mode::Free] {
            let sizes = vec![
                Size::new(612.0, 792.0),
                Size::new(bad, 792.0),
                Size::new(612.0, bad),
            ];
            let mut vp = Viewport::new(sizes.clone());
            vp.set_window(800.0, 600.0);
            vp.set_mode(mode);
            vp.scroll_to(50.0, 1200.0);
            vp.zoom_at(1.3, 100.0, 100.0);
            vp.set_mode(mode);
            vp.set_pages(sizes);
            vp.restore(vp.place());
            let (x, y) = vp.scroll();
            assert!(x.is_finite() && y.is_finite());
            let content = vp.content_size();
            assert!(content.width.is_finite() && content.height.is_finite());
            for page in 0..3 {
                let r = vp.page_rect(page).unwrap();
                assert!([r.x0, r.y0, r.x1, r.y1].iter().all(|v| v.is_finite()));
            }
        }
    }
}

#[test]
fn caret_on_glyphs_without_a_finite_box_has_no_rects() {
    let mut page = build_page(612.0, 792.0, &[&[line(90.0, 100.0, &["abc"])]]);
    for g in &mut page.glyphs {
        g.rect = Rect {
            x0: f32::NAN,
            y0: f32::NAN,
            x1: f32::NAN,
            y1: f32::NAN,
        };
    }
    let doc = vec![page];
    let mut view = View::new(sizes_of(&doc));
    view.viewport_mut().set_window(800.0, 600.0);
    view.run(Command::DocStart, &doc);
    assert_eq!(view.caret(), Some(Caret::default()));
    assert_eq!(view.caret_rects(&doc), None);
    view.run(Command::ToggleVisual, &doc);
    assert_eq!(view.selection_rects(&doc), Ok(vec![]));
}

struct Dice(u64);

impl Dice {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n as u64) as usize
    }

    fn number(&mut self) -> f32 {
        const ODD: [f32; 8] = [
            f32::NAN,
            f32::INFINITY,
            f32::NEG_INFINITY,
            f32::MAX,
            f32::MIN,
            0.0,
            -40.0,
            f32::MIN_POSITIVE,
        ];
        if self.below(6) == 0 {
            ODD[self.below(ODD.len())]
        } else {
            self.below(8000) as f32 * 0.1
        }
    }

    fn rect(&mut self) -> Rect {
        Rect {
            x0: self.number(),
            y0: self.number(),
            x1: self.number(),
            y1: self.number(),
        }
    }

    fn ranges(&mut self, n: usize) -> Vec<std::ops::Range<usize>> {
        (0..self.below(5))
            .map(|_| self.below(n + 4)..self.below(n + 4))
            .collect()
    }

    fn page(&mut self) -> PageText {
        const TEXTS: [&str; 12] = [
            "a", "Q", "7", "-", "\u{AD}", " ", "", ".", "\u{FB03}", "é", "𝑥", "e\u{301}",
        ];
        let n = self.below(14);
        PageText {
            width: self.number(),
            height: self.number(),
            glyphs: (0..n)
                .map(|_| Glyph {
                    text: TEXTS[self.below(TEXTS.len())].to_string(),
                    rect: self.rect(),
                    baseline: self.number(),
                    size: self.number(),
                    order: self.below(20) as u32,
                })
                .collect(),
            words: self.ranges(n),
            lines: self.ranges(n),
            paragraphs: self.ranges(n),
        }
    }
}

#[test]
fn random_input_never_panics() {
    for seed in 1..400u64 {
        let mut dice = Dice(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15));
        let mut doc: Vec<Option<PageText>> = (0..dice.below(6))
            .map(|_| (dice.below(5) > 0).then(|| dice.page()))
            .collect();
        let sizes = |doc: &[Option<PageText>], extra: usize| -> Vec<Size> {
            doc.iter()
                .map(|p| {
                    p.as_ref()
                        .map_or(Size::new(612.0, 792.0), |p| (p.width, p.height).into())
                })
                .chain(vec![Size::new(300.0, 0.0); extra])
                .collect()
        };
        let mut view = View::new(sizes(&doc, dice.below(2)));
        for _ in 0..80 {
            let (a, b, page, glyph) = (dice.number(), dice.number(), dice.below(8), dice.below(18));
            match dice.below(24) {
                0 => view.viewport_mut().set_window(a, b),
                1 => view.viewport_mut().scroll_by(a, b),
                2 => view.viewport_mut().scroll_to(a, b),
                3 => view.viewport_mut().zoom_at(a, b, a),
                4 => view.viewport_mut().set_mode(Mode::from_u8(page as u8)),
                5 => view.viewport_mut().set_text_box(a, b),
                6 => view.update_text_box(&doc),
                7 => view.viewport_mut().restore(Place {
                    page,
                    x: a,
                    y: b,
                    zoom: b,
                    mode: Mode::from_u8(glyph as u8),
                }),
                8 => view.set_caret(Caret { page, glyph }, &doc),
                9 => {
                    let _ = view.click(a, b, &doc);
                }
                10 => {
                    let _ = view.arrive_from_source(
                        page,
                        (glyph > 6).then_some(glyph),
                        dice.rect(),
                        glyph % 2 == 0,
                        &doc,
                    );
                }
                11 => {
                    let matches = (0..dice.below(4))
                        .map(|_| match_at(dice.below(8), dice.below(18), vec![dice.rect()]))
                        .collect();
                    view.set_search_matches(matches);
                }
                12 => {
                    let links = (0..dice.below(4))
                        .map(|_| Link {
                            rect: dice.rect(),
                            target: LinkTarget::Page {
                                page: dice.below(8),
                                x: (glyph > 3).then_some(a),
                                y: (glyph < 14).then_some(b),
                            },
                        })
                        .collect();
                    view.set_page_links(page, links);
                }
                13 => {
                    if let Some(slot) = doc.get_mut(page) {
                        *slot = Some(dice.page());
                    }
                }
                14 => {
                    doc.truncate(page);
                    view.set_pages(sizes(&doc, dice.below(2)));
                }
                15 => {
                    let _ = view.jump_to_current_match(&doc);
                }
                16 => {
                    let _ = view.selection_text(&doc);
                }
                17 => {
                    let _ = view.run(Command::Digit(glyph as u8), &doc);
                }
                _ => {
                    let command = ALL_COMMANDS[dice.below(ALL_COMMANDS.len())];
                    let count = [None, Some(0), Some(3), Some(usize::MAX)][dice.below(4)];
                    view.run_with_count(command, count, &doc);
                }
            }
            let _ = view.selection_rects(&doc);
            let _ = view.caret_rects(&doc);
            view.viewport().visible();
            view.viewport().hit(a, b);
            let (x, y) = view.viewport().scroll();
            assert!(x.is_finite() && y.is_finite(), "seed {seed}");
            let scale = view.viewport().scale();
            assert!((0.25..=8.0).contains(&scale), "seed {seed}");
        }
    }
}
