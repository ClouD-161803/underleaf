use super::*;
use crate::page::Glyph;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, OnceLock};
use std::task::{Context, Poll, Wake, Waker};
use std::thread::Thread;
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

fn folder(name: &str) -> PathBuf {
    let folder = std::env::temp_dir().join(format!("underleaf-pdf-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    folder
}

fn build(name: &str, source: &str) -> Vec<u8> {
    let folder = folder(name);
    std::fs::write(folder.join("main.tex"), source).unwrap();
    latexmk(&folder)
}

fn latexmk(folder: &Path) -> Vec<u8> {
    let run = Command::new("latexmk")
        .args(["-pdf", "-interaction=nonstopmode", "main.tex"])
        .current_dir(folder)
        .output()
        .unwrap();
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stdout)
    );
    let bytes = std::fs::read(folder.join("main.pdf")).unwrap();
    std::fs::remove_dir_all(folder).unwrap();
    bytes
}

fn copy(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.path().is_dir() {
            copy(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).unwrap();
        }
    }
}

pub(crate) fn paper() -> &'static Document {
    static PAPER: OnceLock<Document> = OnceLock::new();
    PAPER.get_or_init(|| {
        let folder = folder("paper");
        copy(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdocs/paper"),
            &folder,
        );
        Document::from_bytes(latexmk(&folder)).unwrap()
    })
}

pub(crate) fn pdfs(folder: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            pdfs(&path, out);
        } else if path.extension().is_some_and(|e| e == "pdf") {
            out.push(path);
        }
    }
}

fn sound(document: &Document, name: &str) {
    let pages = document.page_count();
    assert!(pages > 0, "{name}");
    for page in 0..pages {
        let at = format!("{name} page {}", page + 1);
        let size = document.page_size(page);
        let bitmap = document.render(request(page, 1.0)).wait().unwrap();
        assert_eq!(bitmap.width, size.width.ceil() as u32, "{at}");
        assert!(
            bitmap
                .bgra
                .as_chunks::<4>()
                .0
                .iter()
                .any(|p| p[..3] != [255; 3]),
            "{at}"
        );
        let text = document.text(page).wait().unwrap();
        for spans in [&text.lines, &text.paragraphs] {
            let ends = spans.iter().map(|s| s.end);
            assert!(
                spans
                    .iter()
                    .map(|s| s.start)
                    .eq(std::iter::once(0).chain(ends).take(spans.len())),
                "{at}"
            );
            assert_eq!(spans.last().map_or(0, |s| s.end), text.glyphs.len(), "{at}");
        }
        for word in &text.words {
            assert!(
                text.lines
                    .iter()
                    .any(|l| l.start <= word.start && word.end <= l.end),
                "{at}"
            );
        }
        assert!(
            text.words
                .windows(2)
                .all(|pair| pair[0].end <= pair[1].start),
            "{at}"
        );
        let orders: HashSet<u32> = text.glyphs.iter().map(|g| g.order).collect();
        assert_eq!(orders.len(), text.glyphs.len(), "{at}");
        for figure in document.figures(page).wait().unwrap().iter() {
            let rect = figure.rect;
            assert!(
                rect.x0 >= 0.0 && rect.x1 <= size.width && rect.x1 > rect.x0,
                "{at}"
            );
            assert!(
                rect.y0 >= 0.0 && rect.y1 <= size.height && rect.y1 > rect.y0,
                "{at}"
            );
        }
        for glyph in &text.glyphs {
            let rect = glyph.rect;
            assert!(rect.x1 > rect.x0 && rect.y1 > rect.y0, "{at} {glyph:?}");
        }
        for link in document.links(page).wait().unwrap().iter() {
            if let Target::Page { page, .. } = &link.target {
                assert!(*page < pages, "{at}");
            }
        }
    }
}

fn sample() -> &'static Document {
    static SAMPLE: OnceLock<Document> = OnceLock::new();
    SAMPLE.get_or_init(|| Document::from_bytes(build("sample", SOURCE)).unwrap())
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
    assert!(matches!(
        Document::from_bytes(Vec::new()),
        Err(Error::Invalid)
    ));
    assert!(matches!(
        Document::from_bytes(b"%PDF-1.5\n1 0 obj".to_vec()),
        Err(Error::Invalid)
    ));
    assert!(matches!(
        Document::open("/nonexistent.pdf"),
        Err(Error::Io(_))
    ));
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
    assert!(bitmap.bgra.as_chunks::<4>().0.iter().all(|p| p[3] == 255));
    assert!(
        bitmap
            .bgra
            .as_chunks::<4>()
            .0
            .iter()
            .any(|p| p[..3] == [0; 3])
    );
    assert!(matches!(
        document.render(request(9, 1.0)).wait(),
        Err(Error::Page)
    ));
    assert!(matches!(
        document.render(request(0, 100.0)).wait(),
        Err(Error::Size)
    ));
    assert!(matches!(
        document.render(request(0, f32::NAN)).wait(),
        Err(Error::Size)
    ));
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
    let (x, y) = (
        (part.rect.x0 * 3.0).round() as usize,
        (part.rect.y0 * 3.0).round() as usize,
    );
    let mut worst = 0;
    for row in 0..part.height as usize {
        let from = ((y + row) * whole.width as usize + x) * 4;
        let a = &whole.bgra[from..from + part.width as usize * 4];
        let b = &part.bgra[row * part.width as usize * 4..][..part.width as usize * 4];
        worst = a
            .iter()
            .zip(b)
            .map(|(a, b)| a.abs_diff(*b))
            .max()
            .unwrap()
            .max(worst);
    }
    assert!(worst <= 8, "{worst}");
    assert!(
        part.bgra
            .as_chunks::<4>()
            .0
            .iter()
            .any(|p| p[..3] == [0; 3])
    );
}

#[test]
fn text_is_in_reading_order() {
    let text = sample().text(0).wait().unwrap();
    let words: Vec<String> = text
        .words
        .iter()
        .map(|w| joined(&text.glyphs[w.clone()]))
        .collect();
    let has = |run: &[&str]| words.windows(run.len()).any(|w| w == run);
    assert!(has(&["1", "First"]), "{words:?}");
    assert!(
        has(&["The", "convergence", "of", "the", "series", "is"]),
        "{words:?}"
    );
    assert!(has(&["See", "equation", "(1)."]), "{words:?}");
    let lines: Vec<String> = text
        .lines
        .iter()
        .map(|l| joined(&text.glyphs[l.clone()]))
        .collect();
    assert!(
        lines
            .iter()
            .any(|l| l.starts_with("y=a+bc+") && l.ends_with("(1)")),
        "{lines:?}"
    );
    let last = words.iter().position(|w| w == "Last").unwrap();
    assert!(last > words.iter().position(|w| w == "series").unwrap());
    for glyph in &text.glyphs {
        assert!(
            glyph.rect.x1 > glyph.rect.x0 && glyph.rect.y1 > glyph.rect.y0,
            "{glyph:?}"
        );
        assert!(glyph.size > 0.0);
    }
    let mut orders: Vec<u32> = text.glyphs.iter().map(|g| g.order).collect();
    orders.sort_unstable();
    orders.dedup();
    assert_eq!(orders.len(), text.glyphs.len());
}

#[test]
fn a_formula_is_not_split_by_its_scripts() {
    let formulas = [
        (r"y = \frac{a^2}{b} + c", "y=a2b+c"),
        (r"y = \frac{a}{b_i} + c", "y=abi+c"),
        (r"x = \frac{\frac{a}{b}}{c} + d", "x=bc+d"),
    ];
    let body: String = formulas
        .iter()
        .map(|(source, _)| format!("Words before.\n\\[{source}\\]\n"))
        .collect();
    let source =
        format!("\\documentclass{{article}}\n\\begin{{document}}\n{body}\\end{{document}}\n");
    let document = Document::from_bytes(build("formulas", &source)).unwrap();
    let text = document.text(0).wait().unwrap();
    let lines: Vec<String> = text
        .lines
        .iter()
        .map(|l| joined(&text.glyphs[l.clone()]))
        .collect();
    for (source, expected) in formulas {
        assert!(lines.iter().any(|l| l == expected), "{source}: {lines:?}");
    }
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
    assert!(
        links
            .iter()
            .any(|l| l.target == Target::Uri("https://example.org/a".into()))
    );
    let text = document.text(0).wait().unwrap();
    let under = |rect: Rect| {
        let inside = |g: &&Glyph| {
            let x = (g.rect.x0 + g.rect.x1) / 2.0;
            x > rect.x0 && x < rect.x1 && g.baseline > rect.y0 && g.baseline < rect.y1 + 1.0
        };
        text.glyphs
            .iter()
            .filter(inside)
            .map(|g| &*g.text)
            .collect::<String>()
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
fn a_joined_document_takes_each_page_from_its_part() {
    let (paper, other) = (paper(), Document::from_bytes(build("joined", SOURCE)).unwrap());
    let joined = other.join(paper, 1);
    assert_eq!(joined.page_count(), paper.page_count());
    assert_eq!(joined.text(0).wait().unwrap(), other.text(0).wait().unwrap());
    assert_eq!(joined.text(1).wait().unwrap(), paper.text(1).wait().unwrap());
    let pages = |found: Vec<Match>| found.iter().map(|found| found.page).collect::<Vec<_>>();
    let mut expected = pages(other.search("the").wait().unwrap());
    expected.retain(|page| *page < 1);
    expected.extend(pages(paper.search("the").wait().unwrap()).into_iter().filter(|page| *page >= 1));
    drop(joined.search("th"));
    assert_eq!(pages(joined.search("the").wait().unwrap()), expected);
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
    let document = Document::from_bytes(build("queue", SOURCE)).unwrap();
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

#[test]
fn a_paper_is_read() {
    let document = paper();
    assert_eq!(document.page_count(), 7);
    sound(document, "paper");
    let links: Vec<Link> = (0..7)
        .flat_map(|p| document.links(p).wait().unwrap().to_vec())
        .collect();
    assert!(
        links
            .iter()
            .any(|l| matches!(l.target, Target::Page { .. }))
    );
    assert!(links.iter().any(|l| matches!(l.target, Target::Uri(_))));
}

#[test]
fn papers_are_read() {
    let Some(folder) = std::env::var_os("UNDERLEAF_PAPERS") else {
        return;
    };
    let mut files = Vec::new();
    pdfs(Path::new(&folder), &mut files);
    for file in files {
        sound(&Document::open(&file).unwrap(), &file.display().to_string());
    }
}

pub(crate) fn assemble(objects: &[&str]) -> Vec<u8> {
    let mut out = b"%PDF-1.5\n".to_vec();
    let mut table = format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1);
    for (index, object) in objects.iter().enumerate() {
        table += &format!("{:010} 00000 n \n", out.len());
        out.extend(format!("{} 0 obj\n{object}\nendobj\n", index + 1).bytes());
    }
    let start = out.len();
    let size = objects.len() + 1;
    out.extend(table.bytes());
    out.extend(
        format!("trailer\n<< /Size {size} /Root 1 0 R >>\nstartxref\n{start}\n%%EOF\n").bytes(),
    );
    out
}

pub(crate) fn stream(content: &str) -> String {
    format!(
        "<< /Length {} >>\nstream\n{content}\nendstream",
        content.len()
    )
}

pub(crate) const PAGES: &str = "<< /Type /Pages /Kids [3 0 R] /Count 1 >>";
const FONT: &str = "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>";

#[test]
fn a_damaged_tree_of_names_ends() {
    let page =
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Annots [null 9 0 R 5 0 R 6 0 R] >>";
    let bytes = assemble(&[
        "<< /Type /Catalog /Pages 2 0 R /Names << /Dests 4 0 R >> >>",
        PAGES,
        page,
        "<< /Names [(lost) 9 0 R (null) null (there) [3 0 R /XYZ null 150 null]] /Kids [4 0 R null 4 0 R] >>",
        "<< /Type /Annot /Subtype /Link /Rect [10 10 20 20] /Dest (there) >>",
        "<< /Type /Annot /Subtype /Link /Rect [30 10 40 20] /A << /S /URI /URI (https://example.org) >> >>",
    ]);
    let links = Document::from_bytes(bytes)
        .unwrap()
        .links(0)
        .wait()
        .unwrap();
    let target = Target::Page {
        page: 0,
        x: None,
        y: Some(50.0),
    };
    assert_eq!(links.len(), 2, "{links:?}");
    assert_eq!(links[0].target, target);
}

#[test]
fn outlined_text_is_read_once() {
    let page = "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R /Resources << /Font << /F 5 0 R >> >> >>";
    let content = stream("BT /F 12 Tf 2 Tr 20 100 Td (both) Tj 1 Tr 0 -20 Td (line) Tj ET");
    let bytes = assemble(&[
        "<< /Type /Catalog /Pages 2 0 R >>",
        PAGES,
        page,
        &content,
        FONT,
    ]);
    let text = Document::from_bytes(bytes).unwrap().text(0).wait().unwrap();
    assert_eq!(joined(&text.glyphs), "bothline");
}

#[test]
fn text_that_a_clip_hides_is_not_read() {
    let page = "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R /Resources << /Font << /F 5 0 R >> >> >>";
    let content = stream(
        "q 0 100 200 100 re W n BT /F 12 Tf 20 150 Td (seen) Tj 0 -100 Td (hidden) Tj ET Q \
         q 100 0 100 100 re W n BT /F 12 Tf 95 20 Td (edge) Tj ET Q",
    );
    let bytes = assemble(&[
        "<< /Type /Catalog /Pages 2 0 R >>",
        PAGES,
        page,
        &content,
        FONT,
    ]);
    let text = Document::from_bytes(bytes).unwrap().text(0).wait().unwrap();
    assert_eq!(joined(&text.glyphs), "seenedge");
}

#[test]
fn a_file_that_is_still_written_is_an_error() {
    let bytes = build("cut", SOURCE);
    assert!(Document::from_bytes(bytes.clone()).is_ok());
    for part in 1..40 {
        let cut = bytes[..bytes.len() * part / 40].to_vec();
        assert!(
            matches!(Document::from_bytes(cut), Err(Error::Invalid)),
            "{part}"
        );
    }
    assert!(matches!(
        Document::from_bytes(bytes[..bytes.len() - 6].to_vec()),
        Err(Error::Invalid)
    ));
}

#[test]
fn a_region_is_rounded_outward_and_bounded() {
    let document = sample();
    let ask = |scale: f32, clip: [f32; 4]| {
        let [x0, y0, x1, y1] = clip;
        let clip = Some(Rect { x0, y0, x1, y1 });
        document
            .render(RenderRequest {
                page: 0,
                scale,
                clip,
                ..Default::default()
            })
            .wait()
    };
    let rect = ask(2.0, [99.996, 0.0, 200.004, 100.0]).unwrap().rect;
    assert!(rect.x0 <= 99.996 && rect.x1 >= 200.004, "{rect:?}");
    assert!(matches!(
        ask(2.0, [f32::NAN, 0.0, 10.0, 10.0]),
        Err(Error::Size)
    ));
    assert!(matches!(
        ask(2.0, [0.0, 0.0, f32::INFINITY, 10.0]),
        Err(Error::Size)
    ));
    assert!(matches!(
        ask(1e8, [100.0, 100.0, 100.00001, 100.00001]),
        Err(Error::Size)
    ));
    assert!(matches!(
        document.render(request(0, 20.0)).wait(),
        Err(Error::Size)
    ));
    let far = ask(20.0, [500.0, 700.0, 510.0, 710.0]).unwrap();
    assert_eq!((far.width, far.height), (200, 200));
}

#[test]
fn figures_are_found_with_their_labels() {
    let document = paper();
    let found: Vec<(usize, Figure)> = (0..7)
        .flat_map(|p| {
            document
                .figures(p)
                .wait()
                .unwrap()
                .iter()
                .map(|f| (p, *f))
                .collect::<Vec<_>>()
        })
        .collect();
    let kinds: Vec<FigureKind> = found.iter().map(|(_, f)| f.kind).collect();
    assert_eq!(kinds, [FigureKind::Vector, FigureKind::Raster], "{found:?}");
    for (page, figure) in found {
        let text = document.text(page).wait().unwrap();
        let caption = text
            .lines
            .iter()
            .find(|l| joined(&text.glyphs[(*l).clone()]).starts_with("Figure"))
            .unwrap();
        assert!(
            figure.rect.y1 <= text.glyphs[caption.start].rect.y0 + 1.0,
            "{figure:?}"
        );
        for glyph in &text.glyphs[..caption.start] {
            let (x, y) = ((glyph.rect.x0 + glyph.rect.x1) / 2.0, glyph.baseline);
            let rect = figure.rect;
            let inside = x > rect.x0 && x < rect.x1 && y > rect.y0 && y < rect.y1;
            assert!(inside || glyph.rect.y1 < rect.y0, "{glyph:?} {rect:?}");
        }
    }
}

#[test]
fn tiles_meet_without_a_seam() {
    let document = sample();
    let whole = document.render(request(0, 2.5)).wait().unwrap();
    let mut left = 0.0;
    let mut covered = 0;
    while covered < whole.width {
        let clip = Rect {
            x0: left,
            y0: 80.0,
            x1: (left + 97.3).min(612.0),
            y1: 200.0,
        };
        let ask = RenderRequest {
            clip: Some(clip),
            ..request(0, 2.5)
        };
        let tile = document.render(ask).wait().unwrap();
        let x = (tile.rect.x0 * 2.5).round() as u32;
        assert!(x <= covered);
        for row in 0..tile.height as usize {
            let from = ((200 + row) * whole.width as usize + x as usize) * 4;
            let part = tile.width as usize * 4;
            let (a, b) = (
                &whole.bgra[from..from + part],
                &tile.bgra[row * part..(row + 1) * part],
            );
            assert!(a.iter().zip(b).all(|(a, b)| a.abs_diff(*b) <= 8));
        }
        covered = x + tile.width;
        left = clip.x1;
    }
}

struct Unpark(Thread);

impl Wake for Unpark {
    fn wake(self: Arc<Self>) {
        self.0.unpark();
    }
}

#[test]
fn a_pending_answer_is_a_future() {
    let document = sample();
    let waker = Waker::from(Arc::new(Unpark(std::thread::current())));
    let mut pending = Box::pin(document.render(request(0, 4.0)));
    let bitmap = loop {
        match pending.as_mut().poll(&mut Context::from_waker(&waker)) {
            Poll::Ready(bitmap) => break bitmap.unwrap(),
            Poll::Pending => std::thread::park_timeout(Duration::from_secs(60)),
        }
    };
    assert_eq!(bitmap.width, 2448);
}

#[test]
fn threads_end_with_the_document() {
    let document = Document::from_bytes(build("end", SOURCE)).unwrap();
    let late = document.text(0);
    let alive = document.0.alive();
    let copy = document.clone();
    drop(document);
    assert!(copy.render(request(0, 1.0)).wait().is_ok());
    drop(copy);
    assert!(late.wait().is_ok());
    for _ in 0..200 {
        if alive.strong_count() == 0 {
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!("{}", alive.strong_count());
}

#[test]
fn an_encrypted_file_is_named_as_such() {
    let page = "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] >>";
    let bytes = assemble(&["<< /Type /Catalog /Pages 2 0 R >>", PAGES, page]);
    let lock =
        "/Encrypt << /Filter /Standard /V 9 /R 9 /Length 128 /P 0 /O () /U () >> /ID [(a) (b)]";
    let text = String::from_utf8(bytes)
        .unwrap()
        .replace("/Root 1 0 R", &format!("/Root 1 0 R {lock}"));
    assert!(matches!(
        Document::from_bytes(text.into_bytes()),
        Err(Error::Encrypted)
    ));
}
