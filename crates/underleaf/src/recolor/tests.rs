use super::color::{fast_cbrt, rgb_to_oklab};
use super::{FigureKind, PageFigures, page_figures, recolor_bgra, recolor_rgb};
use crate::page::Rect;
use hayro::hayro_interpret::{InterpreterCache, InterpreterSettings, TransformExt};
use hayro::hayro_syntax::Pdf;
use hayro::kurbo::Affine;
use hayro::vello_cpu::color::palette::css::WHITE;
use hayro::vello_cpu::{
    PixelMetadata, Pixmap, RasterizerSettings, RenderContext, Resources, TargetInit,
};
use hayro::{RenderCache, RenderSettings, render_into};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::Instant;

const MOCHA_BG: [u8; 3] = [0x1e, 0x1e, 0x2e];
const MOCHA_FG: [u8; 3] = [0xcd, 0xd6, 0xf4];

const RENDER_SETTINGS: RenderSettings = RenderSettings {
    force_image_interpolation: false,
    aliasing_threshold: None,
    hinting: false,
    glyph_caching: false,
};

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

fn render_page_bgra(
    pdf: &Pdf,
    page_idx: usize,
    scale: f32,
    clip: Option<Rect>,
) -> (Vec<u8>, u32, u32, Rect) {
    let page = &pdf.pages()[page_idx];
    let (pw, ph) = page.render_dimensions();
    let full_w = ((pw * scale - 0.01).ceil() as u32).max(1);
    let full_h = ((ph * scale - 0.01).ceil() as u32).max(1);
    let (x0, y0, x1, y1) = match clip {
        None => (0, 0, full_w, full_h),
        Some(c) => {
            let lx = (c.x0 * scale + 0.01).floor().max(0.0) as u32;
            let ly = (c.y0 * scale + 0.01).floor().max(0.0) as u32;
            let x0 = lx.min(full_w - 1);
            let y0 = ly.min(full_h - 1);
            let x1 = ((c.x1 * scale - 0.01).ceil().max(0.0) as u32).clamp(x0 + 1, full_w);
            let y1 = ((c.y1 * scale - 0.01).ceil().max(0.0) as u32).clamp(y0 + 1, full_h);
            (x0, y0, x1, y1)
        }
    };
    let width = x1 - x0;
    let height = y1 - y0;
    let cache = RenderCache::new();
    let mut ctx = RenderContext::new(width as u16, height as u16);
    let transform = Affine::translate((-(x0 as f64), -(y0 as f64)))
        * Affine::scale(scale as f64)
        * page.initial_transform(true).to_kurbo();
    render_into(
        page,
        &cache,
        &InterpreterSettings::default(),
        &RENDER_SETTINGS,
        &mut ctx,
        transform,
    );
    ctx.flush();
    let mut pixmap = Pixmap::new(width as u16, height as u16);
    ctx.render_with(
        &mut pixmap,
        &mut Resources::default(),
        RasterizerSettings {
            target_init: TargetInit::Clear(WHITE),
            ..Default::default()
        },
    );
    let mut bgra = pixmap.data_as_u8_slice().to_vec();
    for px in bgra.chunks_exact_mut(4) {
        px.swap(0, 2);
        px[3] = 255;
    }
    let rect = Rect {
        x0: x0 as f32 / scale,
        y0: y0 as f32 / scale,
        x1: x1 as f32 / scale,
        y1: y1 as f32 / scale,
    };
    (bgra, width, height, rect)
}

fn build_minimal_pdf_with_page_attrs(
    content: &str,
    xobjects: &[(&str, Vec<u8>)],
    extra_page_attrs: &str,
) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(b"%PDF-1.4\n");
    let mut offsets = Vec::new();

    let push_obj = |out: &mut Vec<u8>, offsets: &mut Vec<usize>, id: usize, body: &[u8]| {
        offsets.push(out.len());
        out.extend_from_slice(format!("{id} 0 obj\n").as_bytes());
        out.extend_from_slice(body);
        out.extend_from_slice(b"\nendobj\n");
    };

    push_obj(
        &mut out,
        &mut offsets,
        1,
        b"<< /Type /Catalog /Pages 2 0 R >>",
    );
    push_obj(
        &mut out,
        &mut offsets,
        2,
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
    );

    let mut xobj_entries = String::new();
    for (i, (name, _)) in xobjects.iter().enumerate() {
        let id = 5 + i;
        xobj_entries.push_str(&format!("/{name} {id} 0 R "));
    }
    let resources = if xobjects.is_empty() {
        "<< >>".to_string()
    } else {
        format!("<< /XObject << {xobj_entries}>> >>")
    };
    let page_body = format!(
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 400 400] {extra_page_attrs} /Resources {resources} /Contents 4 0 R >>"
    );
    push_obj(&mut out, &mut offsets, 3, page_body.as_bytes());

    let content_stream = format!(
        "<< /Length {} >>\nstream\n{}\nendstream",
        content.len(),
        content
    );
    push_obj(&mut out, &mut offsets, 4, content_stream.as_bytes());

    for (i, (_, body)) in xobjects.iter().enumerate() {
        push_obj(&mut out, &mut offsets, 5 + i, body);
    }

    let xref_offset = out.len();
    out.extend_from_slice(format!("xref\n0 {}\n", offsets.len() + 1).as_bytes());
    out.extend_from_slice(b"0000000000 65535 f \n");
    for off in &offsets {
        out.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref_offset}\n%%EOF\n",
            offsets.len() + 1
        )
        .as_bytes(),
    );
    out
}

fn build_minimal_pdf(content: &str, xobjects: &[(&str, Vec<u8>)]) -> Vec<u8> {
    build_minimal_pdf_with_page_attrs(content, xobjects, "")
}

fn rgb_image_xobject(width: u32, height: u32, rgb: &[u8]) -> Vec<u8> {
    let mut out = format!(
        "<< /Type /XObject /Subtype /Image /Width {width} /Height {height} /ColorSpace /DeviceRGB /BitsPerComponent 8 /Length {} >>\nstream\n",
        rgb.len()
    )
    .into_bytes();
    out.extend_from_slice(rgb);
    out.extend_from_slice(b"\nendstream");
    out
}

fn stencil_mask_xobject(width: u32, height: u32, bits: &[u8]) -> Vec<u8> {
    let mut out = format!(
        "<< /Type /XObject /Subtype /Image /ImageMask true /Width {width} /Height {height} /BitsPerComponent 1 /Length {} >>\nstream\n",
        bits.len()
    )
    .into_bytes();
    out.extend_from_slice(bits);
    out.extend_from_slice(b"\nendstream");
    out
}

fn save_bgra_png(path: &Path, bgra: &[u8], width: u32, height: u32) {
    let mut rgba = bgra.to_vec();
    for px in rgba.chunks_exact_mut(4) {
        px.swap(0, 2);
    }
    let pixmap = Pixmap::from_parts(
        rgba,
        width as u16,
        height as u16,
        PixelMetadata {
            may_have_transparency: false,
            ..Default::default()
        },
    );
    std::fs::write(path, pixmap.into_png().unwrap()).unwrap();
}

fn pixel_rgb(bgra: &[u8], width: u32, x: u32, y: u32) -> [u8; 3] {
    let i = (y as usize * width as usize + x as usize) * 4;
    [bgra[i + 2], bgra[i + 1], bgra[i]]
}

#[test]
fn white_maps_to_background_and_black_maps_to_foreground() {
    assert_eq!(recolor_rgb([255, 255, 255], MOCHA_BG, MOCHA_FG), MOCHA_BG);
    assert_eq!(recolor_rgb([0, 0, 0], MOCHA_BG, MOCHA_FG), MOCHA_FG);

    let custom_bg = [16, 24, 32];
    let custom_fg = [240, 236, 220];
    assert_eq!(recolor_rgb([255, 255, 255], custom_bg, custom_fg), custom_bg);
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
            assert!(
                d >= 0.08,
                "{na} and {nb} collapsed too close: dist={d:.3}"
            );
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
fn recolor_bgra_performance_letter_2x() {
    let width = 1224u32;
    let height = 1584u32;
    let total = (width * height) as usize;
    let mut bgra = vec![255u8; total * 4];
    for i in (0..total).step_by(17) {
        let p = i * 4;
        bgra[p] = 0;
        bgra[p + 1] = 0;
        bgra[p + 2] = 0;
    }
    for i in (0..total).step_by(29) {
        let p = i * 4;
        bgra[p] = 180;
        bgra[p + 1] = 119;
        bgra[p + 2] = 31;
    }
    let rect = Rect {
        x0: 0.0,
        y0: 0.0,
        x1: 612.0,
        y1: 792.0,
    };
    let figures = PageFigures::default();
    let start = Instant::now();
    recolor_bgra(
        &mut bgra,
        width,
        height,
        rect,
        MOCHA_BG,
        MOCHA_FG,
        &figures,
        &[],
    );
    let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
    println!("recolor_bgra letter 2x: {elapsed_ms:.2} ms");
    let limit_ms = if cfg!(debug_assertions) { 1000.0 } else { 30.0 };
    assert!(
        elapsed_ms < limit_ms,
        "recolor_bgra letter 2x took {elapsed_ms:.2} ms (limit {limit_ms:.0} ms)"
    );
}

#[test]
fn raster_image_preserved_exact_and_outside_recolored() {
    let mut rgb = Vec::with_capacity(4 * 4 * 3);
    for y in 0..4u8 {
        for x in 0..4u8 {
            rgb.extend_from_slice(&[40 + x * 50, 80 + y * 40, 200 - x * 30]);
        }
    }
    let img = rgb_image_xobject(4, 4, &rgb);
    let content = "0 0 0 rg 20 20 50 50 re f q 200 0 0 150 100 100 cm /Im0 Do Q";
    let bytes = build_minimal_pdf(content, &[("Im0", img)]);
    let pdf = Pdf::new(Arc::new(bytes)).unwrap();

    let cache = InterpreterCache::new();
    let figures = page_figures(&pdf.pages()[0], &cache);
    assert_eq!(figures.figures().len(), 1);
    assert_eq!(figures.figures()[0].kind, FigureKind::Raster);
    let fig_rect = figures.figures()[0].rect;
    assert!((fig_rect.x0 - 100.0).abs() < 0.5);
    assert!((fig_rect.y0 - 150.0).abs() < 0.5);
    assert!((fig_rect.x1 - 300.0).abs() < 0.5);
    assert!((fig_rect.y1 - 300.0).abs() < 0.5);

    let scale = 2.0;
    let (light, w, h, rect) = render_page_bgra(&pdf, 0, scale, None);
    let mut dark = light.clone();
    recolor_bgra(
        &mut dark,
        w,
        h,
        rect,
        MOCHA_BG,
        MOCHA_FG,
        &figures,
        &[],
    );

    assert_eq!(pixel_rgb(&dark, w, 10, 10), MOCHA_BG);
    assert_eq!(pixel_rgb(&dark, w, 90, 710), MOCHA_FG);

    for y in 302..598 {
        for x in 202..598 {
            assert_eq!(
                pixel_rgb(&dark, w, x, y),
                pixel_rgb(&light, w, x, y),
                "raster pixel changed at ({x}, {y})"
            );
        }
    }
}

#[test]
fn rotated_raster_image_preserves_exact_rotated_quad() {
    let rgb = [220u8, 60, 40].repeat(4 * 4);
    let img = rgb_image_xobject(4, 4, &rgb);
    let s = 100.0 * std::f64::consts::FRAC_1_SQRT_2;
    let content = format!("q {s:.6} {s:.6} -{s:.6} {s:.6} 200 130 cm /Im0 Do Q");
    let bytes = build_minimal_pdf(&content, &[("Im0", img)]);
    let pdf = Pdf::new(Arc::new(bytes)).unwrap();

    let cache = InterpreterCache::new();
    let figures = page_figures(&pdf.pages()[0], &cache);
    assert_eq!(figures.figures().len(), 1);
    assert_eq!(figures.figures()[0].kind, FigureKind::Raster);

    let scale = 2.0;
    let (light, w, h, rect) = render_page_bgra(&pdf, 0, scale, None);
    let mut dark = light.clone();
    recolor_bgra(
        &mut dark,
        w,
        h,
        rect,
        MOCHA_BG,
        MOCHA_FG,
        &figures,
        &[],
    );

    let center_x = 400u32;
    let center_y = ((400.0 - (130.0 + s)) * scale as f64).round() as u32;
    assert_eq!(pixel_rgb(&dark, w, center_x, center_y), [220, 60, 40]);

    let fig = figures.figures()[0].rect;
    let corner_x = (fig.x0 * scale) as u32 + 4;
    let corner_y = (fig.y0 * scale) as u32 + 4;
    assert_eq!(pixel_rgb(&light, w, corner_x, corner_y), [255, 255, 255]);
    assert_eq!(pixel_rgb(&dark, w, corner_x, corner_y), MOCHA_BG);
}

#[test]
fn clipped_raster_image_preserves_only_clipped_region() {
    let rgb = [40u8, 170, 90].repeat(4 * 4);
    let img = rgb_image_xobject(4, 4, &rgb);
    let content = "q 100 100 m 300 100 l 100 300 l h W n 200 0 0 200 100 100 cm /Im0 Do Q";
    let bytes = build_minimal_pdf(content, &[("Im0", img)]);
    let pdf = Pdf::new(Arc::new(bytes)).unwrap();

    let cache = InterpreterCache::new();
    let figures = page_figures(&pdf.pages()[0], &cache);
    assert_eq!(figures.figures().len(), 1);

    let scale = 2.0;
    let (light, w, h, rect) = render_page_bgra(&pdf, 0, scale, None);
    let mut dark = light.clone();
    recolor_bgra(
        &mut dark,
        w,
        h,
        rect,
        MOCHA_BG,
        MOCHA_FG,
        &figures,
        &[],
    );

    let inside_x = 240u32;
    let inside_y = 540u32;
    assert_eq!(pixel_rgb(&light, w, inside_x, inside_y), [40, 170, 90]);
    assert_eq!(pixel_rgb(&dark, w, inside_x, inside_y), [40, 170, 90]);

    let outside_x = 560u32;
    let outside_y = 240u32;
    assert_eq!(pixel_rgb(&light, w, outside_x, outside_y), [255, 255, 255]);
    assert_eq!(pixel_rgb(&dark, w, outside_x, outside_y), MOCHA_BG);
}

#[test]
fn stencil_image_mask_is_recolored_not_listed_as_raster() {
    let mask = stencil_mask_xobject(8, 8, &[0u8; 8]);
    let content = "0 0 0 rg q 120 0 0 120 100 100 cm /Mask0 Do Q";
    let bytes = build_minimal_pdf(content, &[("Mask0", mask)]);
    let pdf = Pdf::new(Arc::new(bytes)).unwrap();

    let cache = InterpreterCache::new();
    let figures = page_figures(&pdf.pages()[0], &cache);
    assert!(figures.figures().is_empty());

    let scale = 2.0;
    let (light, w, h, rect) = render_page_bgra(&pdf, 0, scale, None);
    assert_eq!(pixel_rgb(&light, w, 300, 460), [0, 0, 0]);
    let mut dark = light;
    recolor_bgra(
        &mut dark,
        w,
        h,
        rect,
        MOCHA_BG,
        MOCHA_FG,
        &figures,
        &[],
    );
    assert_eq!(pixel_rgb(&dark, w, 300, 460), MOCHA_FG);
    assert_eq!(pixel_rgb(&dark, w, 10, 10), MOCHA_BG);
}

#[test]
fn switched_raster_figure_gets_recolored() {
    let rgb = [255u8, 255, 255].repeat(4 * 4);
    let mut plot = rgb;
    for p in 0..4 {
        plot[p * 3] = 0;
        plot[p * 3 + 1] = 0;
        plot[p * 3 + 2] = 0;
    }
    let img = rgb_image_xobject(4, 4, &plot);
    let content = "q 200 0 0 200 100 100 cm /Im0 Do Q";
    let bytes = build_minimal_pdf(content, &[("Im0", img)]);
    let pdf = Pdf::new(Arc::new(bytes)).unwrap();

    let cache = InterpreterCache::new();
    let figures = page_figures(&pdf.pages()[0], &cache);
    assert_eq!(figures.figures().len(), 1);

    let scale = 2.0;
    let (light, w, h, rect) = render_page_bgra(&pdf, 0, scale, None);
    let mut dark_default = light.clone();
    recolor_bgra(
        &mut dark_default,
        w,
        h,
        rect,
        MOCHA_BG,
        MOCHA_FG,
        &figures,
        &[99],
    );
    assert_eq!(pixel_rgb(&dark_default, w, 400, 500), [255, 255, 255]);

    let mut dark_switched = light;
    recolor_bgra(
        &mut dark_switched,
        w,
        h,
        rect,
        MOCHA_BG,
        MOCHA_FG,
        &figures,
        &[0],
    );
    assert_eq!(pixel_rgb(&dark_switched, w, 400, 500), MOCHA_BG);
    assert_eq!(pixel_rgb(&dark_switched, w, 400, 220), MOCHA_FG);
}

#[test]
fn clipped_tile_render_matches_full_page() {
    let rgb = [200u8, 80, 120].repeat(4 * 4);
    let img = rgb_image_xobject(4, 4, &rgb);
    let content = "0 0 0 rg 40 40 300 20 re f q 160 0 0 120 120 140 cm /Im0 Do Q";
    let bytes = build_minimal_pdf(content, &[("Im0", img)]);
    let pdf = Pdf::new(Arc::new(bytes)).unwrap();

    let cache = InterpreterCache::new();
    let figures = page_figures(&pdf.pages()[0], &cache);
    let scale = 2.0;
    let (mut full_dark, fw, fh, full_rect) = render_page_bgra(&pdf, 0, scale, None);
    recolor_bgra(
        &mut full_dark,
        fw,
        fh,
        full_rect,
        MOCHA_BG,
        MOCHA_FG,
        &figures,
        &[],
    );

    let clip = Rect {
        x0: 80.0,
        y0: 100.0,
        x1: 320.0,
        y1: 340.0,
    };
    let (mut tile_dark, tw, th, tile_rect) = render_page_bgra(&pdf, 0, scale, Some(clip));
    recolor_bgra(
        &mut tile_dark,
        tw,
        th,
        tile_rect,
        MOCHA_BG,
        MOCHA_FG,
        &figures,
        &[],
    );

    let ox = (tile_rect.x0 * scale).round() as u32;
    let oy = (tile_rect.y0 * scale).round() as u32;
    for y in 0..th {
        for x in 0..tw {
            assert_eq!(
                pixel_rgb(&tile_dark, tw, x, y),
                pixel_rgb(&full_dark, fw, ox + x, oy + y),
                "tile mismatch at ({x}, {y})"
            );
        }
    }
}

struct TempDir(PathBuf);

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn compile_testdocs_paper() -> (TempDir, PathBuf) {
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let paper_dir = manifest
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join("testdocs")
        .join("paper");
    let unique = format!(
        "underleaf-recolor-test-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    );
    let out_dir = std::env::temp_dir().join(unique);
    std::fs::create_dir_all(&out_dir).unwrap();

    let path_env = {
        let home = std::env::var("HOME").unwrap_or_default();
        let tinytex = format!("{home}/Library/TinyTeX/bin/universal-darwin");
        let existing = std::env::var("PATH").unwrap_or_default();
        format!("{tinytex}:/opt/homebrew/bin:{existing}")
    };

    let status = Command::new("latexmk")
        .current_dir(&paper_dir)
        .env("PATH", path_env)
        .args([
            "-pdf",
            "-interaction=nonstopmode",
            "-halt-on-error",
            &format!("-outdir={}", out_dir.display()),
            "main.tex",
        ])
        .output()
        .unwrap();
    assert!(
        status.status.success(),
        "latexmk failed: {}",
        String::from_utf8_lossy(&status.stderr)
    );
    let pdf_path = out_dir.join("main.pdf");
    assert!(Path::new(&pdf_path).exists());
    (TempDir(out_dir), pdf_path)
}

#[test]
fn testdocs_paper_preserves_photo_and_recolors_tikz_and_text() {
    let (_guard, pdf_path) = compile_testdocs_paper();
    let bytes = std::fs::read(&pdf_path).unwrap();
    let pdf = Pdf::new(Arc::new(bytes)).unwrap();
    assert!(pdf.pages().len() >= 2);

    let cache = InterpreterCache::new();
    let mut found_photo = false;
    let mut total_recolor_ms = 0.0;
    let scale = 2.0;

    let dump_dir = std::env::var_os("UNDERLEAF_RECOLOR_DUMP").map(PathBuf::from);
    if let Some(dir) = &dump_dir {
        let _ = std::fs::create_dir_all(dir);
    }

    for idx in 0..pdf.pages().len() {
        let figures = page_figures(&pdf.pages()[idx], &cache);
        let (light, w, h, rect) = render_page_bgra(&pdf, idx, scale, None);
        let mut dark = light.clone();
        let start = Instant::now();
        recolor_bgra(
            &mut dark,
            w,
            h,
            rect,
            MOCHA_BG,
            MOCHA_FG,
            &figures,
            &[],
        );
        let page_ms = start.elapsed().as_secs_f64() * 1000.0;
        total_recolor_ms += page_ms;
        println!(
            "testdocs/paper page {idx}: {w}x{h} figures={} recolor={page_ms:.2} ms",
            figures.figures().len()
        );
        if let Some(dir) = &dump_dir {
            save_bgra_png(&dir.join(format!("paper-p{idx}-light.png")), &light, w, h);
            save_bgra_png(&dir.join(format!("paper-p{idx}-dark.png")), &dark, w, h);
        }

        assert_eq!(pixel_rgb(&dark, w, 4, 4), MOCHA_BG);

        for fig in figures.figures() {
            if fig.kind == FigureKind::Raster {
                found_photo = true;
                let py0 = (fig.rect.y0 * scale).floor() as u32;
                let py1 = (fig.rect.y1 * scale).ceil() as u32;
                let px0 = (fig.rect.x0 * scale).floor() as u32;
                let px1 = (fig.rect.x1 * scale).ceil() as u32;
                let bx0 = px0.saturating_sub(2);
                let by0 = py0.saturating_sub(2);
                let bx1 = (px1 + 2).min(w);
                let by1 = (py1 + 2).min(h);
                let mut border_mismatch = 0usize;
                for y in by0..by1 {
                    for x in bx0..bx1 {
                        let l = pixel_rgb(&light, w, x, y);
                        let d = pixel_rgb(&dark, w, x, y);
                        if l == [255, 255, 255] {
                            if d != MOCHA_BG {
                                border_mismatch += 1;
                            }
                        } else if d != l {
                            border_mismatch += 1;
                        }
                    }
                }
                assert_eq!(
                    border_mismatch, 0,
                    "photo edge mismatch on page {idx}: {border_mismatch} pixels"
                );
                let x0 = (fig.rect.x0 * scale).ceil() as u32 + 2;
                let y0 = (fig.rect.y0 * scale).ceil() as u32 + 2;
                let x1 = ((fig.rect.x1 * scale).floor() as u32).saturating_sub(2);
                let y1 = ((fig.rect.y1 * scale).floor() as u32).saturating_sub(2);
                assert!(x1 > x0 + 20 && y1 > y0 + 20);
                for y in y0..y1 {
                    for x in x0..x1 {
                        assert_eq!(
                            pixel_rgb(&dark, w, x, y),
                            pixel_rgb(&light, w, x, y),
                            "photo pixel changed on page {idx} at ({x}, {y})"
                        );
                    }
                }
            }
        }
    }

    assert!(found_photo, "expected raster photo in testdocs/paper");
    let avg_ms = total_recolor_ms / pdf.pages().len() as f64;
    let limit_ms = if cfg!(debug_assertions) { 1000.0 } else { 30.0 };
    assert!(avg_ms < limit_ms, "average recolor {avg_ms:.2} ms/page");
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

#[test]
fn fractional_raster_boundary_has_no_halo_or_fringe() {
    let color = [180u8, 60, 40];
    for &frac in &[0.0005f64, 0.001, 0.0015, 0.0025, 0.004, 0.13, 0.5, 0.996, 0.9975, 0.999] {
        let img = rgb_image_xobject(4, 4, &color.repeat(16));
        let x0 = 50.0 + frac;
        let y0 = 70.0 + frac;
        let w_pt = 100.0 + frac;
        let h_pt = 80.0 + frac;
        let content = format!("q {w_pt:.6} 0 0 {h_pt:.6} {x0:.6} {y0:.6} cm /Im0 Do Q");
        let bytes = build_minimal_pdf(&content, &[("Im0", img)]);
        let pdf = Pdf::new(Arc::new(bytes)).unwrap();

        let cache = InterpreterCache::new();
        let figures = page_figures(&pdf.pages()[0], &cache);
        assert_eq!(figures.figures().len(), 1);

        let (light, w, h, rect) = render_page_bgra(&pdf, 0, 2.0, None);
        let mut dark = light.clone();
        recolor_bgra(
            &mut dark,
            w,
            h,
            rect,
            MOCHA_BG,
            MOCHA_FG,
            &figures,
            &[],
        );

        let mut white_halo = 0usize;
        let mut inverted_image = 0usize;
        for y in 0..h {
            for x in 0..w {
                let l = pixel_rgb(&light, w, x, y);
                let d = pixel_rgb(&dark, w, x, y);
                if l == [255, 255, 255] && d != MOCHA_BG {
                    white_halo += 1;
                }
                if l == color && d != color {
                    inverted_image += 1;
                }
            }
        }
        assert_eq!(white_halo, 0, "white halo at frac={frac}");
        assert_eq!(inverted_image, 0, "recolored image pixel at frac={frac}");
    }
}

#[test]
fn cropbox_and_rotated_page_preserve_raster_exact() {
    let color = [50u8, 130, 210];
    let img = rgb_image_xobject(4, 4, &color.repeat(16));
    let content = "q 120 0 0 80 100 120 cm /Im0 Do Q";
    let bytes = build_minimal_pdf_with_page_attrs(
        content,
        &[("Im0", img)],
        "/CropBox [40 40 360 360] /Rotate 90",
    );
    let pdf = Pdf::new(Arc::new(bytes)).unwrap();

    let cache = InterpreterCache::new();
    let figures = page_figures(&pdf.pages()[0], &cache);
    assert_eq!(figures.figures().len(), 1);

    let (light, w, h, rect) = render_page_bgra(&pdf, 0, 2.0, None);
    let mut dark = light.clone();
    recolor_bgra(
        &mut dark,
        w,
        h,
        rect,
        MOCHA_BG,
        MOCHA_FG,
        &figures,
        &[],
    );

    let mut image_pixels = 0usize;
    for y in 0..h {
        for x in 0..w {
            let l = pixel_rgb(&light, w, x, y);
            let d = pixel_rgb(&dark, w, x, y);
            if l == color {
                image_pixels += 1;
                assert_eq!(d, color, "rotated/cropped raster pixel changed at ({x}, {y})");
            } else if l == [255, 255, 255] {
                assert_eq!(d, MOCHA_BG, "white paper not recolored at ({x}, {y})");
            }
        }
    }
    assert!(image_pixels > 10000);
}

#[test]
fn empty_and_mismatched_buffers_do_not_panic() {
    let rect = Rect {
        x0: 0.0,
        y0: 0.0,
        x1: 100.0,
        y1: 100.0,
    };
    let figures = PageFigures::default();
    let mut empty = Vec::new();
    recolor_bgra(&mut empty, 0, 0, rect, MOCHA_BG, MOCHA_FG, &figures, &[]);
    let mut short = vec![255u8; 8];
    recolor_bgra(&mut short, 2, 2, rect, MOCHA_BG, MOCHA_FG, &figures, &[]);
    assert_eq!(short, vec![255u8; 8]);
}
