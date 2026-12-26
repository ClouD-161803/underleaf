use super::color::{PaletteMap, fast_cbrt, rgb_to_oklab};
use super::{Images, Recorder, darken};
use crate::page::Rect;
use crate::pdf::tests::{PAGES, assemble, paper, pdfs, stream};
use crate::pdf::{Bitmap, Document, Figure, FigureKind, Palette, RenderRequest, Theme};
use hayro::hayro_interpret::FillRule;
use hayro::kurbo::{self, Affine, BezPath};
use hayro::vello_cpu::{PixelMetadata, Pixmap};
use std::fmt::Write;
use std::path::{Path, PathBuf};
use std::time::Instant;

const MOCHA_BG: [u8; 3] = [0x1e, 0x1e, 0x2e];
const MOCHA_FG: [u8; 3] = [0xcd, 0xd6, 0xf4];
const PAPER: &str = "q 0.117647 0.117647 0.180392 rg 0 0 400 400 re f Q ";
const PLOT: &str = "0.1 0.4 0.8 rg 120 300 m 200 380 280 380 300 300 c f 0 0 0 RG \
    120 300 m 200 200 280 390 300 300 c S ";

fn recolor_rgb(rgb: [u8; 3], background: [u8; 3], foreground: [u8; 3]) -> [u8; 3] {
    PaletteMap::new(background, foreground).map_rgb(rgb)
}

fn relative_luminance(rgb: [u8; 3]) -> f64 {
    let ch = |u: u8| {
        let c = u as f64 / 255.0;
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * ch(rgb[0]) + 0.7152 * ch(rgb[1]) + 0.0722 * ch(rgb[2])
}

fn contrast_ratio(a: [u8; 3], b: [u8; 3]) -> f64 {
    let la = relative_luminance(a);
    let lb = relative_luminance(b);
    let (hi, lo) = if la >= lb { (la, lb) } else { (lb, la) };
    (hi + 0.05) / (lo + 0.05)
}

fn hue_deg(rgb: [u8; 3]) -> f32 {
    let [_, a, b] = rgb_to_oklab(rgb);
    b.atan2(a).to_degrees().rem_euclid(360.0)
}

fn hue_diff_deg(a: f32, b: f32) -> f32 {
    let d = (a - b).abs() % 360.0;
    d.min(360.0 - d)
}

#[test]
fn white_maps_to_background_and_black_maps_to_foreground() {
    assert_eq!(recolor_rgb([255, 255, 255], MOCHA_BG, MOCHA_FG), MOCHA_BG);
    assert_eq!(recolor_rgb([0, 0, 0], MOCHA_BG, MOCHA_FG), MOCHA_FG);

    let custom_bg = [16, 24, 32];
    let custom_fg = [240, 236, 220];
    assert_eq!(
        recolor_rgb([255, 255, 255], custom_bg, custom_fg),
        custom_bg
    );
    assert_eq!(recolor_rgb([0, 0, 0], custom_bg, custom_fg), custom_fg);
}

#[test]
fn grayscale_ramp_is_monotonic_and_smooth() {
    let mut prev_l = rgb_to_oklab(recolor_rgb([0, 0, 0], MOCHA_BG, MOCHA_FG))[0];
    for v in 1..=255u8 {
        let out = recolor_rgb([v, v, v], MOCHA_BG, MOCHA_FG);
        let l = rgb_to_oklab(out)[0];
        assert!(
            l <= prev_l + 0.005,
            "non-monotonic at gray {v}: prev_l={prev_l}, l={l}"
        );
        assert!(
            (prev_l - l) < 0.045,
            "step too large at gray {v}: delta={}",
            prev_l - l
        );
        prev_l = l;
    }
}

#[test]
fn colored_antialiased_edge_is_smooth_without_halo() {
    let inks = [[0, 0, 153], [0, 90, 90], [180, 30, 30]];
    for ink in inks {
        let mut prev_l = rgb_to_oklab(recolor_rgb([255, 255, 255], MOCHA_BG, MOCHA_FG))[0];
        for step in 1..=20 {
            let a = step as f32 / 20.0;
            let blended = [
                (255.0 * (1.0 - a) + ink[0] as f32 * a).round() as u8,
                (255.0 * (1.0 - a) + ink[1] as f32 * a).round() as u8,
                (255.0 * (1.0 - a) + ink[2] as f32 * a).round() as u8,
            ];
            let l = rgb_to_oklab(recolor_rgb(blended, MOCHA_BG, MOCHA_FG))[0];
            assert!(
                l >= prev_l - 0.01,
                "halo dip for ink {ink:?} at step {step}: prev_l={prev_l}, l={l}"
            );
            prev_l = l;
        }
    }
}

#[test]
fn hues_are_preserved_and_distinguishable() {
    let samples = [
        ("red", [214, 39, 40]),
        ("orange", [255, 127, 14]),
        ("green", [44, 160, 44]),
        ("teal", [0, 110, 110]),
        ("blue", [31, 119, 180]),
        ("purple", [148, 103, 189]),
    ];
    let mut mapped_labs = Vec::new();
    for (name, rgb) in samples {
        let out = recolor_rgb(rgb, MOCHA_BG, MOCHA_FG);
        let h_in = hue_deg(rgb);
        let h_out = hue_deg(out);
        let dh = hue_diff_deg(h_in, h_out);
        assert!(
            dh <= 8.0,
            "hue shifted too far for {name}: in={h_in:.1}, out={h_out:.1}, diff={dh:.1}"
        );
        let lab = rgb_to_oklab(out);
        let bg_lab = rgb_to_oklab(MOCHA_BG);
        let dist_bg = ((lab[0] - bg_lab[0]).powi(2)
            + (lab[1] - bg_lab[1]).powi(2)
            + (lab[2] - bg_lab[2]).powi(2))
        .sqrt();
        assert!(
            dist_bg >= 0.20,
            "{name} too close to background: dist={dist_bg:.3}, out={out:?}"
        );
        mapped_labs.push((name, lab));
    }
    for i in 0..mapped_labs.len() {
        for j in (i + 1)..mapped_labs.len() {
            let (na, a) = mapped_labs[i];
            let (nb, b) = mapped_labs[j];
            let d = ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt();
            assert!(d >= 0.08, "{na} and {nb} collapsed too close: dist={d:.3}");
        }
    }
}

#[test]
fn text_contrast_ratio_is_preserved() {
    let dark_black_cr = contrast_ratio(recolor_rgb([0, 0, 0], MOCHA_BG, MOCHA_FG), MOCHA_BG);
    assert!(dark_black_cr >= 11.0, "text contrast {dark_black_cr:.2}");

    let link_blue = [0, 0, 153];
    let cite_teal = [0, 90, 90];
    let cr_blue = contrast_ratio(recolor_rgb(link_blue, MOCHA_BG, MOCHA_FG), MOCHA_BG);
    let cr_teal = contrast_ratio(recolor_rgb(cite_teal, MOCHA_BG, MOCHA_FG), MOCHA_BG);
    assert!(cr_blue >= 4.5, "link blue contrast {cr_blue:.2}");
    assert!(cr_teal >= 4.5, "cite teal contrast {cr_teal:.2}");
}

#[test]
fn fast_cbrt_matches_std_cbrt() {
    for i in 0..=10000 {
        let x = i as f32 / 10000.0;
        let err = (fast_cbrt(x) - x.cbrt()).abs();
        assert!(err < 1e-5, "fast_cbrt({x}) err={err}");
    }
    for &x in &[1e-7f32, 1e-5, 0.0003035, 0.0031308] {
        let err = (fast_cbrt(x) - x.cbrt()).abs();
        assert!(err < 1e-5, "fast_cbrt({x}) err={err}");
    }
}

fn image(width: usize, height: usize, extra: &str, data: &[u8]) -> String {
    let space = if data.len() == width * height {
        "/DeviceGray"
    } else {
        "/DeviceRGB"
    };
    let mut hex = String::new();
    for byte in data {
        let _ = write!(hex, "{byte:02x}");
    }
    format!(
        "<< /Type /XObject /Subtype /Image /Width {width} /Height {height} /ColorSpace {space} \
         /BitsPerComponent 8 /Filter /ASCIIHexDecode {extra} /Length {} >>\nstream\n{hex}>\nendstream",
        hex.len() + 1
    )
}

fn photo(extra: &str) -> String {
    let data: Vec<u8> = (0..16u8)
        .flat_map(|i| [20 + 9 * i, 90 - 5 * i, 60 + 3 * i])
        .collect();
    image(4, 4, extra, &data)
}

fn document(content: &str, objects: &[String], extra: &str) -> Document {
    let names: String = (0..objects.len())
        .map(|i| format!("/X{i} {} 0 R ", i + 5))
        .collect();
    let page = format!(
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 400 400] {extra} /Contents 4 0 R \
         /Resources << /XObject << {names}>> /ExtGState << /G0 << /ca 0.4 >> >> >> >>"
    );
    let content = stream(content);
    let mut all = vec!["<< /Type /Catalog /Pages 2 0 R >>", PAGES, &page, &content];
    all.extend(objects.iter().map(String::as_str));
    Document::from_bytes(assemble(&all)).unwrap()
}

fn mocha(switched: &[usize]) -> Theme {
    Theme::Dark(Palette {
        background: MOCHA_BG,
        foreground: MOCHA_FG,
        switched: switched.to_vec(),
    })
}

fn shot(document: &Document, page: usize, scale: f32, clip: Option<Rect>, theme: Theme) -> Bitmap {
    let request = RenderRequest {
        page,
        scale,
        clip,
        theme,
    };
    document.render(request).wait().unwrap()
}

fn colors(bitmap: &Bitmap) -> Vec<[u8; 3]> {
    let pixels = bitmap.bgra.as_chunks::<4>().0;
    pixels.iter().map(|p| [p[2], p[1], p[0]]).collect()
}

fn recolored(light: &Bitmap) -> Vec<[u8; 3]> {
    let map = PaletteMap::new(MOCHA_BG, MOCHA_FG);
    colors(light).iter().map(|c| map.map_rgb(*c)).collect()
}

fn apart(a: &[[u8; 3]], b: &[[u8; 3]]) -> (u8, usize) {
    assert_eq!(a.len(), b.len());
    a.iter()
        .zip(b)
        .enumerate()
        .map(|(at, (a, b))| ((0..3).map(|k| a[k].abs_diff(b[k])).max().unwrap(), at))
        .max_by_key(|(by, _)| *by)
        .unwrap()
}

fn kinds(document: &Document) -> Vec<FigureKind> {
    let figures = document.figures(0).wait().unwrap();
    figures.iter().map(|figure| figure.kind).collect()
}

fn inside(figure: &Figure, bitmap: &Bitmap, at: usize, margin: f32) -> bool {
    let scale = bitmap.width as f32 / (bitmap.rect.x1 - bitmap.rect.x0);
    let x = (at as u32 % bitmap.width) as f32 + 0.5 + bitmap.rect.x0 * scale;
    let y = (at as u32 / bitmap.width) as f32 + 0.5 + bitmap.rect.y0 * scale;
    let rect = figure.rect;
    x > rect.x0 * scale + margin
        && x < rect.x1 * scale - margin
        && y > rect.y0 * scale + margin
        && y < rect.y1 * scale - margin
}

const CIRCLE: &str = "200 100 m 255.2 100 300 144.8 300 200 c 300 255.2 255.2 300 200 300 c \
    144.8 300 100 255.2 100 200 c 100 144.8 144.8 100 200 100 c h W n ";

#[test]
fn a_picture_is_kept_as_on_dark_paper() {
    let soft: Vec<u8> = (0..16).map(|i| i * 17).collect();
    let fine: Vec<u8> = (0..64 * 64).map(|i| ((i * i / 7) % 256) as u8).collect();
    let holes: Vec<u8> = (0..64 * 64)
        .map(|i| if (i / 5 + i / 320) % 2 == 0 { 0 } else { 255 })
        .collect();
    let plain = "q 200.4 0 0 150.7 100.3 100.2 cm /X0 Do Q ";
    let small = "q 25 0 0 20 100 100 cm /X0 Do Q ";
    let turned = "q 141.4 141.4 -80.2 80.2 180.3 60.1 cm /X0 Do Q ";
    let round = format!("q {CIRCLE} 200 0 0 200 100 100 cm /X0 Do Q ");
    let trim = "q 110.3 100 150.4 90.6 re W n 200 0 0 200 100 100 cm /X0 Do Q ";
    let faded = "q /G0 gs 200 0 0 200 100 100 cm /X0 Do Q ";
    let cases: [(&str, &str, &[u8], &str, u8); 14] = [
        ("plain", plain, &[], "", 0),
        ("turned", turned, &[], "", 0),
        ("round", &round, &[], "", 2),
        ("trim", trim, &[], "", 2),
        ("faded", faded, &[], "", 2),
        (
            "cropped",
            plain,
            &[],
            "/CropBox [40 40 360 260] /Rotate 90",
            2,
        ),
        ("soft", plain, &soft, "", 2),
        ("soft turned", turned, &soft, "", 2),
        ("soft round", &round, &soft, "", 2),
        ("soft faded", faded, &soft, "", 2),
        ("holes", plain, &holes, "", 2),
        ("small", small, &fine, "", 6),
        ("small holes", small, &holes, "", 6),
        ("fine", plain, &fine, "", 2),
    ];
    let mut wrong = Vec::new();
    for (name, content, alpha, extra, limit) in cases {
        let objects = if alpha.is_empty() {
            vec![photo("")]
        } else {
            let side = alpha.len().isqrt();
            vec![photo("/SMask 6 0 R"), image(side, side, "", alpha)]
        };
        let shown = document(content, &objects, extra);
        assert_eq!(kinds(&shown), [FigureKind::Raster], "{name}");
        let ideal = document(&format!("{PAPER}{content}"), &objects, extra);
        for scale in [1.0, 2.0, 2.7] {
            let dark = shot(&shown, 0, scale, None, mocha(&[]));
            let ideal = shot(&ideal, 0, scale, None, Theme::Light);
            let (by, at) = apart(&colors(&dark), &colors(&ideal));
            let (x, y) = (at as u32 % dark.width, at as u32 / dark.width);
            println!("{name} at {scale}: {by} at ({x}, {y})");
            if by > limit {
                wrong.push(format!("{name} at {scale}: {by} at ({x}, {y})"));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[test]
fn a_stencil_is_ink() {
    let mask = "<< /Type /XObject /Subtype /Image /ImageMask true /Width 8 /Height 8 \
        /BitsPerComponent 1 /Filter /ASCIIHexDecode /Length 17 >>\nstream\n0000000000000000>\nendstream";
    let shown = document("q 120 0 0 120 100 100 cm /X0 Do Q", &[mask.into()], "");
    let light = shot(&shown, 0, 2.0, None, Theme::Light);
    let dark = shot(&shown, 0, 2.0, None, mocha(&[]));
    assert!(colors(&light).contains(&[0; 3]));
    assert_eq!(colors(&dark), recolored(&light));
}

#[test]
fn an_image_in_a_plot_has_the_colors_of_the_plot() {
    let content = format!("{PLOT} q 8 0 0 90 306 290 cm /X0 Do Q");
    let shown = document(&content, &[photo("")], "");
    assert_eq!(kinds(&shown), [FigureKind::Vector]);
    let light = shot(&shown, 0, 2.0, None, Theme::Light);
    let dark = shot(&shown, 0, 2.0, None, mocha(&[]));
    assert_eq!(colors(&dark), recolored(&light));
}

#[test]
fn a_narrow_image_goes_with_the_figure_beside_it() {
    let photo_and_bar = "q 200 0 0 120 60 60 cm /X0 Do Q q 8 0 0 120 280 60 cm /X0 Do Q";
    let plot_and_bar = format!("{PLOT} q 8 0 0 90 325 290 cm /X0 Do Q");
    let bar = "q 8 0 0 90 325 290 cm /X0 Do Q";
    let cases: [(&str, &[FigureKind], &[usize], bool); 4] = [
        (photo_and_bar, &[FigureKind::Raster], &[], true),
        (photo_and_bar, &[FigureKind::Raster], &[0], false),
        (&plot_and_bar, &[FigureKind::Vector], &[], false),
        (bar, &[], &[], true),
    ];
    for (content, found, switched, keep) in cases {
        let shown = document(content, &[photo("")], "");
        assert_eq!(kinds(&shown), found);
        let light = shot(&shown, 0, 2.0, None, Theme::Light);
        let dark = colors(&shot(&shown, 0, 2.0, None, mocha(switched)));
        let (kept, turned) = (colors(&light), recolored(&light));
        for (at, color) in dark.iter().enumerate() {
            let ideal = if keep && kept[at] != [255; 3] {
                kept[at]
            } else {
                turned[at]
            };
            assert_eq!(*color, ideal, "{content} {switched:?} {at}");
        }
    }
}

#[test]
fn a_figure_is_switched_by_its_index() {
    let content = format!("{PLOT} q 200 0 0 120 100 60 cm /X0 Do Q");
    let shown = document(&content, &[photo("")], "");
    assert_eq!(kinds(&shown), [FigureKind::Vector, FigureKind::Raster]);
    let figures = shown.figures(0).wait().unwrap();
    let light = shot(&shown, 0, 2.0, None, Theme::Light);
    let (kept, turned) = (colors(&light), recolored(&light));
    let cases: [(&[usize], bool, bool); 5] = [
        (&[], false, true),
        (&[99], false, true),
        (&[1], false, false),
        (&[0], true, true),
        (&[1, 0], true, false),
    ];
    for (switched, plot, picture) in cases {
        let dark = colors(&shot(&shown, 0, 2.0, None, mocha(switched)));
        for (at, color) in dark.iter().enumerate() {
            let keep = plot && inside(&figures[0], &light, at, -1.0)
                || picture && inside(&figures[1], &light, at, 0.0);
            let edge =
                inside(&figures[0], &light, at, -1.0) != inside(&figures[0], &light, at, 0.0);
            let ideal = if keep { kept[at] } else { turned[at] };
            assert!(*color == ideal || plot && edge, "{switched:?} {at}");
        }
    }
}

#[test]
fn tiles_are_parts_of_the_page() {
    let alpha: Vec<u8> = (0..64 * 64).map(|i| ((i * i / 7) % 256) as u8).collect();
    let content = format!(
        "{PLOT} q 80.3 40.1 -40.1 80.3 90.2 30.7 cm /X0 Do Q \
         q 230.4 60.3 110.7 90.2 re W n 160 0 0 160 200 40 cm /X0 Do Q \
         q 60 0 0 60 20.3 200.9 cm /X1 Do Q"
    );
    let objects = [photo(""), photo("/SMask 7 0 R"), image(64, 64, "", &alpha)];
    let shown = document(&content, &objects, "");
    let figures = shown.figures(0).wait().unwrap();
    assert_eq!(figures.len(), 4, "{figures:?}");
    let plot = figures.iter().position(|f| f.kind == FigureKind::Vector);
    for switched in [vec![], vec![plot.unwrap()], vec![0, 1, 2, 3]] {
        let whole = shot(&shown, 0, 2.5, None, mocha(&switched));
        let page = colors(&whole);
        for side in [400.0, 133.3, 61.7] {
            let steps = (400.0f32 / side).ceil() as usize;
            for tile in 0..steps * steps {
                let (x, y) = ((tile % steps) as f32 * side, (tile / steps) as f32 * side);
                let clip = Rect {
                    x0: x,
                    y0: y,
                    x1: (x + side).min(400.0),
                    y1: (y + side).min(400.0),
                };
                let part = shot(&shown, 0, 2.5, Some(clip), mocha(&switched));
                let (left, top) = (
                    (part.rect.x0 * 2.5).round() as usize,
                    (part.rect.y0 * 2.5).round() as usize,
                );
                let width = part.width as usize;
                let cut: Vec<[u8; 3]> = (0..part.height as usize)
                    .flat_map(|row| {
                        let from = (top + row) * whole.width as usize + left;
                        page[from..from + width].to_vec()
                    })
                    .collect();
                let (by, at) = apart(&colors(&part), &cut);
                assert!(
                    by <= 8,
                    "{by} at ({}, {}) of {clip:?}",
                    at % width,
                    at / width
                );
            }
        }
    }
}

#[test]
fn strange_images_do_not_stop_the_page() {
    let mask = image(2, 2, "", &[0, 80, 160, 255]);
    let objects = [photo("/SMask 6 0 R"), mask, photo("/SMask 99 0 R")];
    for content in [
        "q 0 0 0 0 100 100 cm /X0 Do Q",
        "q 100 0 0 0 100 100 cm /X0 Do Q",
        "q 100 100 100 100 100 100 cm /X0 Do Q",
        "q 1000000000 0 0 1000000000 -500000 -500000 cm /X0 Do Q",
        "q 100 0 0 100 5000 5000 cm /X0 Do Q",
        "q 100 0 0 100 350 350 cm /X0 Do Q",
        "q -100 0 0 -100 200 200 cm /X0 Do Q",
        "q 50 50 m 50 50 l h W n 100 0 0 100 0 0 cm /X0 Do Q",
        "q 100 0 0 100 0 0 cm /X2 Do Q",
        "q q q 0 0 200 200 re W n 100 0 0 100 0 0 cm /X0 Do",
        "Q Q Q q 100 0 0 100 0 0 cm /X0 Do Q Q Q",
    ] {
        let shown = document(content, &objects, "");
        let tile = Rect {
            x0: 10.0,
            y0: 10.0,
            x1: 10.2,
            y1: 390.0,
        };
        for (clip, switched) in [(None, vec![]), (Some(tile), vec![0]), (Some(tile), vec![])] {
            let dark = shot(&shown, 0, 1.5, clip, mocha(&switched));
            let light = shot(&shown, 0, 1.5, clip, Theme::Light);
            assert_eq!((dark.width, dark.height), (light.width, light.height));
        }
    }
}

#[test]
fn a_heavy_clip_is_stored_once() {
    let mut content = String::from("q 100 100 m ");
    for step in 0..20000 {
        let _ = write!(content, "{} {} l ", 100 + step % 200, 100 + step / 100);
    }
    content.push_str("h W n ");
    for step in 0..500 {
        let _ = write!(
            content,
            "q 20 0 0 20 {} {} cm /X0 Do Q ",
            100 + step % 180,
            100 + step / 3
        );
    }
    content.push('Q');
    let shown = document(&content, &[photo("")], "");
    let dark = shot(&shown, 0, 1.0, None, mocha(&[]));
    assert_eq!(colors(&dark)[0], MOCHA_BG);
}

fn zigzag(points: usize) -> BezPath {
    let mut path = BezPath::new();
    path.move_to((0.0, 0.0));
    for at in 1..points {
        path.line_to((at as f64, (at % 2) as f64));
    }
    path
}

#[test]
fn a_page_with_too_many_clips_is_returned_light() {
    let path = zigzag(1 << 17);
    let mut recorder = Recorder::default();
    for _ in 0..100 {
        recorder.clip_path(&path, FillRule::NonZero);
        recorder.fade(0.5);
        recorder.unfade();
        recorder.unclip();
    }
    let light = Bitmap {
        width: 2,
        height: 2,
        bgra: vec![255; 16],
        rect: Rect {
            x0: 0.0,
            y0: 0.0,
            x1: 2.0,
            y1: 2.0,
        },
    };
    let after = |images: &Images, kind: FigureKind| {
        let mut bitmap = light.clone();
        let Theme::Dark(palette) = mocha(&[]) else {
            unreachable!()
        };
        darken(
            &mut bitmap,
            Affine::IDENTITY,
            kurbo::Rect::new(0.0, 0.0, 2.0, 2.0),
            images,
            &[Figure {
                rect: light.rect,
                kind,
            }],
            &palette,
        );
        colors(&bitmap)[0]
    };
    let images = recorder.finish();
    assert_eq!(after(&images, FigureKind::Raster), MOCHA_BG);
    let mut recorder = Recorder::default();
    for _ in 0..9 {
        recorder.clip_path(&path, FillRule::NonZero);
    }
    let images = recorder.finish();
    assert_eq!(after(&images, FigureKind::Raster), [255; 3]);
    assert_eq!(after(&images, FigureKind::Vector), MOCHA_BG);
}

#[test]
fn the_test_paper_is_dark_with_its_photo() {
    let document = paper();
    let mut photos = 0;
    let mut plots = 0;
    for page in 0..document.page_count() {
        let figures = document.figures(page).wait().unwrap();
        let light = shot(document, page, 2.0, None, Theme::Light);
        let dark = colors(&shot(document, page, 2.0, None, mocha(&[])));
        let (kept, turned) = (colors(&light), recolored(&light));
        assert_eq!(dark[0], MOCHA_BG);
        assert!(
            kept.iter()
                .zip(&dark)
                .any(|(l, d)| *l == [0; 3] && *d == MOCHA_FG)
        );
        for (at, color) in dark.iter().enumerate() {
            let photo = figures
                .iter()
                .find(|f| f.kind == FigureKind::Raster && inside(f, &light, at, -1.0));
            match photo {
                None => assert_eq!(*color, turned[at], "page {page} pixel {at}"),
                Some(photo) if inside(photo, &light, at, 1.0) => {
                    assert_eq!(*color, kept[at], "page {page} pixel {at}");
                    photos += 1;
                }
                Some(_) => assert!(
                    *color == kept[at] || kept[at] == [255; 3] && *color == MOCHA_BG,
                    "page {page} pixel {at}"
                ),
            }
        }
        for figure in figures.iter().filter(|f| f.kind == FigureKind::Vector) {
            for (at, color) in kept.iter().enumerate() {
                let [_, a, b] = rgb_to_oklab(*color);
                if a.hypot(b) > 0.1 && inside(figure, &light, at, 0.0) {
                    let turn = hue_diff_deg(hue_deg(*color), hue_deg(dark[at]));
                    assert!(turn < 12.0, "{color:?} {:?}", dark[at]);
                    plots += 1;
                }
            }
        }
    }
    assert!(photos > 10000 && plots > 1000, "{photos} {plots}");
}

#[test]
fn a_pale_fill_is_seen_and_leans_to_the_paper() {
    let pale = recolor_rgb([255, 249, 242], MOCHA_BG, MOCHA_FG);
    assert!(pale != MOCHA_BG && pale[2] > pale[0], "{pale:?}");
    let strong = recolor_rgb([255, 204, 153], MOCHA_BG, MOCHA_FG);
    assert!(strong[0] > strong[2], "{strong:?}");
}

fn png(path: &Path, bitmap: &Bitmap) {
    let mut rgba = bitmap.bgra.clone();
    for pixel in rgba.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    let pixmap = Pixmap::from_parts(
        rgba,
        bitmap.width as u16,
        bitmap.height as u16,
        PixelMetadata {
            may_have_transparency: false,
            ..Default::default()
        },
    );
    std::fs::write(path, pixmap.into_png().unwrap()).unwrap();
}

#[test]
fn papers_are_shown_dark() {
    let (Some(folder), Some(out)) = (
        std::env::var_os("UNDERLEAF_PAPERS"),
        std::env::var_os("UNDERLEAF_SHOTS").map(PathBuf::from),
    ) else {
        return;
    };
    std::fs::create_dir_all(&out).unwrap();
    let mut files = Vec::new();
    pdfs(Path::new(&folder), &mut files);
    for file in files {
        let document = Document::open(&file).unwrap();
        let above = file.parent().and_then(Path::file_name).unwrap();
        let stem = file.file_stem().unwrap();
        let name = format!("{}-{}", above.display(), stem.display());
        for page in 0..document.page_count() {
            let figures = document.figures(page).wait().unwrap();
            if figures.is_empty() {
                continue;
            }
            println!("{name} page {}: {figures:?}", page + 1);
            for (theme, look) in [(Theme::Light, "light"), (mocha(&[]), "dark")] {
                let bitmap = shot(&document, page, 2.0, None, theme);
                png(
                    &out.join(format!("{name}-{}-{look}.png", page + 1)),
                    &bitmap,
                );
            }
        }
    }
}

#[test]
fn a_dark_page_is_measured() {
    let Some(folder) = std::env::var_os("UNDERLEAF_MEASURE") else {
        return;
    };
    let mut files = Vec::new();
    pdfs(Path::new(&folder), &mut files);
    for file in files {
        let bytes = std::fs::read(&file).unwrap();
        let document = Document::from_bytes(bytes.clone()).unwrap();
        let fresh = Document::from_bytes(bytes).unwrap();
        let time = |document: &Document, page: usize, theme: Theme| {
            let start = Instant::now();
            shot(document, page, 2.0, None, theme);
            start.elapsed().as_secs_f64() * 1000.0
        };
        let middle = |mut all: Vec<f64>| {
            all.sort_by(f64::total_cmp);
            all[all.len() / 2]
        };
        let pages = document.page_count();
        for page in 0..pages {
            time(&document, page, Theme::Light);
            time(&document, page, Theme::Light);
            time(&fresh, page, Theme::Light);
            time(&fresh, page, Theme::Light);
        }
        let mut all = [Vec::new(), Vec::new(), Vec::new()];
        for page in 0..pages {
            let first = time(&fresh, page, mocha(&[]));
            time(&document, page, mocha(&[]));
            let mut light = Vec::new();
            let mut dark = Vec::new();
            for _ in 0..9 {
                light.push(time(&document, page, Theme::Light));
                dark.push(time(&document, page, mocha(&[])));
            }
            let (light, dark) = (middle(light), middle(dark));
            println!(
                "{} page {}: light {light:.2} dark {dark:.2} first {first:.2} figures {}",
                file.display(),
                page + 1,
                document.figures(page).wait().unwrap().len()
            );
            for (list, value) in all.iter_mut().zip([light, dark, first]) {
                list.push(value);
            }
        }
        let [light, dark, first] = all.map(middle);
        println!(
            "{} median of {pages}: light {light:.2} dark {dark:.2} first {first:.2}",
            file.display()
        );
    }
}
