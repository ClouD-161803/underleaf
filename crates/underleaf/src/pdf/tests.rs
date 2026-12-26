use super::*;
use crate::page::Glyph;
use std::path::PathBuf;
use std::process::Command;
use std::sync::OnceLock;
use std::time::Duration;

const SOURCE: &str = r"\documentclass[twocolumn]{article}
\usepackage{amsmath,hyperref}
\begin{document}
\section{First}\label{sec:first}
The convergence of the series is shown in Section~\ref{sec:last} and in
\href{https://example.org/a}{a page}, whose words are broken across the lines of a narrow column
with a characterization of the efficient office.
\begin{equation}\label{eq:one}
y = \frac{a+b}{c} + \sum_{i=1}^{n} x_i^2
\end{equation}
\newpage
\section{Last}\label{sec:last}
See equation~\eqref{eq:one}.
\end{document}
";

pub(super) fn build(name: &str, source: &str) -> PathBuf {
    let folder = std::env::temp_dir().join(format!("underleaf-pdf-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("main.tex"), source).unwrap();
    let run = Command::new("latexmk")
        .args(["-pdf", "-interaction=nonstopmode", "main.tex"])
        .current_dir(&folder)
        .output()
        .unwrap();
    assert!(run.status.success(), "{}", String::from_utf8_lossy(&run.stdout));
    folder.join("main.pdf")
}

fn sample() -> &'static Document {
    static SAMPLE: OnceLock<Document> = OnceLock::new();
    SAMPLE.get_or_init(|| Document::open(build("sample", SOURCE)).unwrap())
}

fn joined(glyphs: &[Glyph]) -> String {
    glyphs.iter().map(|g| &*g.text).collect()
}

fn request(page: usize, scale: f32) -> RenderRequest {
    RenderRequest {
        page,
        scale,
        ..Default::default()
    }
}

#[test]
fn a_document_is_shared_between_threads() {
    fn shared<T: Send + Sync + Clone + 'static>() {}
    fn sent<T: Send + 'static>() {}
    shared::<Document>();
    sent::<Pending<Bitmap>>();
}

#[test]
fn broken_files_are_errors() {
    assert!(matches!(Document::from_bytes(Vec::new()), Err(Error::Invalid)));
    assert!(matches!(Document::from_bytes(b"%PDF-1.5\n1 0 obj".to_vec()), Err(Error::Invalid)));
    assert!(matches!(Document::open("/nonexistent.pdf"), Err(Error::Io(_))));
}

#[test]
fn pages_are_opaque_on_white() {
    let document = sample();
    assert_eq!(document.page_count(), 1);
    let size = document.page_size(0);
    assert_eq!((size.width, size.height), (612.0, 792.0));
    let bitmap = document.render(request(0, 2.0)).wait().unwrap();
    assert_eq!((bitmap.width, bitmap.height), (1224, 1584));
    assert_eq!(bitmap.bgra.len(), 1224 * 1584 * 4);
    assert_eq!(&bitmap.bgra[..4], [255; 4]);
    assert!(bitmap.bgra.chunks_exact(4).all(|p| p[3] == 255));
    assert!(bitmap.bgra.chunks_exact(4).any(|p| p[..3] == [0; 3]));
    assert!(matches!(document.render(request(9, 1.0)).wait(), Err(Error::Page)));
    assert!(matches!(document.render(request(0, 100.0)).wait(), Err(Error::Size)));
    assert!(matches!(document.render(request(0, f32::NAN)).wait(), Err(Error::Size)));
}

#[test]
fn a_clip_has_the_pixels_of_the_page() {
    let document = sample();
    let whole = document.render(request(0, 3.0)).wait().unwrap();
    let clip = Rect {
        x0: 100.3,
        y0: 120.7,
        x1: 260.2,
        y1: 300.1,
    };
    let part = document
        .render(RenderRequest {
            clip: Some(clip),
            ..request(0, 3.0)
        })
        .wait()
        .unwrap();
    assert!(part.rect.x0 <= clip.x0 && part.rect.y0 <= clip.y0);
    assert!(part.rect.x1 >= clip.x1 && part.rect.y1 >= clip.y1);
    let (x, y) = ((part.rect.x0 * 3.0).round() as usize, (part.rect.y0 * 3.0).round() as usize);
    let mut worst = 0;
    for row in 0..part.height as usize {
        let from = ((y + row) * whole.width as usize + x) * 4;
        let a = &whole.bgra[from..from + part.width as usize * 4];
        let b = &part.bgra[row * part.width as usize * 4..][..part.width as usize * 4];
        worst = a.iter().zip(b).map(|(a, b)| a.abs_diff(*b)).max().unwrap().max(worst);
    }
    assert!(worst <= 8, "{worst}");
    assert!(part.bgra.chunks_exact(4).any(|p| p[..3] == [0; 3]));
}

#[test]
fn text_is_in_reading_order() {
    let text = sample().text(0).wait().unwrap();
    let words: Vec<String> = text.words.iter().map(|w| joined(&text.glyphs[w.clone()])).collect();
    let has = |run: &[&str]| words.windows(run.len()).any(|w| w == run);
    assert!(has(&["1", "First"]), "{words:?}");
    assert!(has(&["The", "convergence", "of", "the", "series", "is"]), "{words:?}");
    assert!(has(&["See", "equation", "(1)."]), "{words:?}");
    let lines: Vec<String> = text.lines.iter().map(|l| joined(&text.glyphs[l.clone()])).collect();
    assert!(lines.iter().any(|l| l.starts_with("y=a+bc+") && l.ends_with("(1)")), "{lines:?}");
    let last = words.iter().position(|w| w == "Last").unwrap();
    assert!(last > words.iter().position(|w| w == "series").unwrap());
    for glyph in &text.glyphs {
        assert!(glyph.rect.x1 > glyph.rect.x0 && glyph.rect.y1 > glyph.rect.y0, "{glyph:?}");
        assert!(glyph.size > 0.0);
    }
    let mut orders: Vec<u32> = text.glyphs.iter().map(|g| g.order).collect();
    orders.sort_unstable();
    orders.dedup();
    assert_eq!(orders.len(), text.glyphs.len());
}

#[test]
fn glyph_boxes_are_over_their_ink() {
    let document = sample();
    let text = document.text(0).wait().unwrap();
    let bitmap = document.render(request(0, 4.0)).wait().unwrap();
    let dark = |rect: Rect| {
        let pixel = |v: f32| (v * 4.0) as usize;
        (pixel(rect.y0)..pixel(rect.y1)).any(|y| {
            (pixel(rect.x0)..pixel(rect.x1).max(pixel(rect.x0) + 1))
                .any(|x| bitmap.bgra[(y * bitmap.width as usize + x) * 4 + 1] < 128)
        })
    };
    let missed: Vec<&Glyph> = text.glyphs.iter().filter(|g| !dark(g.rect)).collect();
    assert!(missed.is_empty(), "{missed:?}");
}

#[test]
fn links_are_resolved() {
    let document = sample();
    let links = document.links(0).wait().unwrap();
    assert!(links.iter().any(|l| l.target == Target::Uri("https://example.org/a".into())));
    let text = document.text(0).wait().unwrap();
    let under = |rect: Rect| {
        let inside = |g: &&Glyph| {
            let x = (g.rect.x0 + g.rect.x1) / 2.0;
            x > rect.x0 && x < rect.x1 && g.baseline > rect.y0 && g.baseline < rect.y1 + 1.0
        };
        text.glyphs.iter().filter(inside).map(|g| &*g.text).collect::<String>()
    };
    let last = links.iter().find(|l| under(l.rect) == "2").unwrap();
    let title = document.search("Last").wait().unwrap()[0].rects[0];
    let Target::Page { page, x, y } = last.target.clone() else {
        panic!("{last:?}");
    };
    assert_eq!(page, 0);
    assert!((x.unwrap() - title.x0).abs() < 40.0, "{last:?} {title:?}");
    assert!((y.unwrap() - title.y0).abs() < 20.0, "{last:?} {title:?}");
}

#[test]
fn search_crosses_lines() {
    let document = sample();
    assert_eq!(document.search("first").wait().unwrap().len(), 1);
    assert_eq!(document.search("FIRST").wait().unwrap().len(), 0);
    assert_eq!(document.search("efficient office").wait().unwrap().len(), 1);
    let long = document
        .search("whose words are broken across the lines of a narrow column")
        .wait()
        .unwrap();
    assert_eq!(long.len(), 1);
    assert!(long[0].rects.len() > 1);
}

#[test]
fn dropped_requests_are_skipped() {
    let document = Document::open(build("queue", SOURCE)).unwrap();
    let start = std::time::Instant::now();
    let one = document.render(request(0, 8.0)).wait().unwrap();
    let single = start.elapsed();
    drop(one);
    let first = document.render(request(0, 8.0));
    for _ in 0..40 {
        drop(document.render(request(0, 8.0)));
    }
    let start = std::time::Instant::now();
    first.wait().unwrap();
    document.render(request(0, 1.0)).wait().unwrap();
    assert!(start.elapsed() < single * 12 + Duration::from_millis(200));
}
