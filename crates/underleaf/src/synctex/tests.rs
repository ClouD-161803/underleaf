use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex, Weak};

use super::*;
use crate::page::Glyph;
use crate::pdf::Document;

struct Paper {
    folder: PathBuf,
    pages: Vec<Arc<PageText>>,
    sync: SyncTex,
}

impl Drop for Paper {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.folder).ok();
    }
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

fn pages(file: &Path) -> Vec<Arc<PageText>> {
    let document = Document::open(file).unwrap();
    (0..document.page_count())
        .map(|page| document.text(page).wait().unwrap())
        .collect()
}

fn paper() -> Arc<Paper> {
    static PAPER: Mutex<Weak<Paper>> = Mutex::new(Weak::new());
    let mut shared = PAPER.lock().unwrap_or_else(|error| error.into_inner());
    if let Some(paper) = shared.upgrade() {
        return paper;
    }
    let folder = std::env::temp_dir().join(format!("underleaf-synctex-{}", std::process::id()));
    copy(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdocs/paper"),
        &folder,
    );
    let run = Command::new("latexmk")
        .args(["-pdf", "-synctex=1", "-interaction=nonstopmode", "main.tex"])
        .current_dir(&folder)
        .output()
        .unwrap();
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stdout)
    );
    let paper = Arc::new(Paper {
        pages: pages(&folder.join("main.pdf")),
        sync: SyncTex::open(folder.join("main.synctex.gz")).unwrap(),
        folder,
    });
    *shared = Arc::downgrade(&paper);
    paper
}

impl Paper {
    fn read(&self, file: &str) -> String {
        std::fs::read_to_string(self.folder.join(file)).unwrap()
    }

    fn source(&self, file: &str, phrase: &str) -> Position {
        place(&self.read(file), phrase)
    }

    fn printed(&self, phrase: &str) -> (usize, usize) {
        let at = phrase.find('|').unwrap();
        let phrase = phrase.replace('|', "");
        let mut found = Vec::new();
        for (page, text) in self.pages.iter().enumerate() {
            let mut joined = String::new();
            let mut glyphs = Vec::new();
            for (index, glyph) in text.glyphs.iter().enumerate() {
                for ch in glyph.text.chars().flat_map(spread) {
                    glyphs.extend(std::iter::repeat_n(index, ch.len_utf8()));
                    joined.push(ch);
                }
            }
            for (start, _) in joined.match_indices(&phrase) {
                found.push((page, glyphs[start + at]));
            }
        }
        assert_eq!(found.len(), 1, "{phrase}");
        found[0]
    }

    fn forward(&self, file: &str, position: Position, text: Option<&str>) -> Spot {
        let path = self.folder.join(file);
        let source = Source {
            path: &path,
            position,
            text,
        };
        self.sync
            .forward(source, None, |page| self.pages.get(page).cloned())
            .unwrap()
    }

    fn inverse(&self, (page, glyph): (usize, usize)) -> (String, Position, Precision) {
        let roots = [self.folder.clone()];
        let origin = self
            .sync
            .inverse(page, &self.pages[page], At::Glyph(glyph), &roots)
            .unwrap();
        let file = origin.path.strip_prefix(&self.folder).unwrap();
        let file = file.to_string_lossy().into_owned();
        (file, origin.position, origin.precision)
    }

    fn check(&self, file: &str, source: &str, printed: &str) {
        let position = self.source(file, source);
        let (page, glyph) = self.printed(printed);
        let spot = self.forward(file, position, None);
        assert_eq!((spot.page, spot.glyph), (page, Some(glyph)), "{source}");
        assert_eq!(spot.precision, Precision::Character, "{source}");
        assert_eq!(spot.rect, self.pages[page].glyphs[glyph].rect, "{source}");
        assert_eq!(
            self.inverse((page, glyph)),
            (file.to_string(), position, Precision::Character),
            "{source}"
        );
    }
}

fn place(text: &str, phrase: &str) -> Position {
    let at = phrase.find('|').unwrap();
    let phrase = phrase.replace('|', "");
    assert_eq!(text.matches(&phrase).count(), 1, "{phrase}");
    let offset = text.find(&phrase).unwrap() + at;
    let start = text[..offset].rfind('\n').map_or(0, |at| at + 1);
    Position {
        line: text[..offset].matches('\n').count() as u32,
        column: (offset - start) as u32,
    }
}

fn spread(ch: char) -> Vec<char> {
    match ch {
        'ﬀ' => vec!['f', 'f'],
        'ﬁ' => vec!['f', 'i'],
        'ﬂ' => vec!['f', 'l'],
        'ﬃ' => vec!['f', 'f', 'i'],
        'ﬄ' => vec!['f', 'f', 'l'],
        ch if ch.is_whitespace() => vec![],
        ch => vec![ch],
    }
}

#[test]
fn body_text_and_math_are_exact() {
    let paper = paper();
    for (file, source, printed) in [
        (
            "main.tex",
            "from the differential gravita|tional acceleration",
            "fromthedifferentialgravita|tional",
        ),
        (
            "sections/introduction.tex",
            "using e|fficient digital",
            "usinge|fficientdigital",
        ),
        (
            "sections/dynamics.tex",
            "free Poinc|ar\u{e9} waves",
            "freePoinc|ar\u{e9}waves",
        ),
        (
            "sections/dynamics.tex",
            "depths $D |\\approx 4",
            "depthsD|\u{2248}4",
        ),
        ("sections/dynamics.tex", "$(\\tau_{b|x}, ", "(\u{3c4}b|x,"),
        (
            "sections/dynamics.tex",
            "|\\omega^2 = f^2",
            "|\u{3c9}2=f2+gD",
        ),
        (
            "sections/harmonics.tex",
            "Principal harmonic constituents of the astronomical tide, their ang|ular",
            "Table1:Principalharmonicconstituentsoftheastronomicaltide,theirang|ular",
        ),
        ("sections/harmonics.tex", "28.98|4104", "28.98|4104"),
        (
            "figures/diagram.tex",
            "Horizontal trac|tive force}",
            "Horizontaltrac|tiveforceMoon",
        ),
        ("figures/diagram.tex", "{(not to sc|ale)}", "(nottosc|ale)"),
        (
            "refs.bib",
            "An Algorithm for the Machine Calc|ulation",
            "algorithmforthemachinecalc|ulation",
        ),
        ("refs.bib", "Bell Syst|em Technical", "BellSyst|emTechnical"),
    ] {
        paper.check(file, source, printed);
    }
}

#[test]
fn a_line_of_a_figure_file_leads_to_its_figure() {
    let paper = paper();
    let (page, caption) = paper.printed("|Equilibriumtidalgeometry");
    assert_eq!(paper.printed("Horizontaltrac|tiveforceMoon").0, page);
    let top = paper.pages[page].glyphs[caption].rect.y0;
    for line in [0, 2, 34] {
        let spot = paper.forward("figures/diagram.tex", Position { line, column: 0 }, None);
        assert_eq!(spot.page, page, "{line}");
        assert!(spot.rect.y1 <= top + 1.0, "{line} {spot:?}");
    }
}

#[test]
fn a_heading_wins_over_its_entry_in_the_contents() {
    let paper = paper();
    paper.check(
        "sections/dynamics.tex",
        "\\section{Rotating Shallow-Water Dyn|amics}",
        "4RotatingShallow-WaterDyn|amicsBecause",
    );
    let (file, position, _) = paper.inverse(paper.printed("4RotatingShallow-WaterDyn|amics5"));
    let place = paper.source(&file, "\\section{Rotating Shallow-Water Dyn|amics}");
    assert_eq!((file.as_str(), position), ("sections/dynamics.tex", place));
}

#[test]
fn a_double_click_in_the_middle_of_a_long_word_keeps_its_letter() {
    let paper = paper();
    let file = "sections/introduction.tex";
    for (before, word, after) in [
        ("an instantaneous ", "equipotential", " ellipsoid"),
        ("instantaneous equipotential ", "ellipsoid", " aligned"),
        ("energy varies ", "unpredictably", " with"),
    ] {
        let tight = |text: &str| text.replace(' ', "");
        for at in 0..word.len() {
            let source = format!("{before}{}|{}{after}", &word[..at], &word[at..]);
            let printed = format!(
                "{}{}|{}{}",
                tight(before),
                &word[..at],
                &word[at..],
                tight(after)
            );
            paper.check(file, &source, &printed);
        }
    }
}

#[test]
fn a_point_finds_the_letter_inside_a_ligature() {
    let paper = paper();
    let file = "sections/introduction.tex";
    let (page, glyph) = paper.printed("usinge|fficientdigital");
    let rect = paper.pages[page].glyphs[glyph].rect;
    let last = paper.printed("usingeff|icientdigital");
    let share = if last == (page, glyph) { 0.9 } else { 0.1 };
    let at = At::Point {
        x: rect.x0 + share * (rect.x1 - rect.x0),
        y: (rect.y0 + rect.y1) / 2.0,
    };
    let origin = paper.sync.inverse(page, &paper.pages[page], at, &[]);
    let phrase = if last == (page, glyph) {
        "using eff|icient digital"
    } else {
        "using e|fficient digital"
    };
    assert_eq!(origin.unwrap().position, paper.source(file, phrase));
}

#[test]
fn a_point_in_the_middle_of_a_long_word_keeps_its_letter() {
    let paper = paper();
    let file = "sections/introduction.tex";
    let (before, word, after) = ("an instantaneous ", "equipotential", " ellipsoid");
    for at in 0..word.len() {
        let (head, tail) = word.split_at(at);
        let (page, glyph) = paper.printed(&format!("aninstantaneous{head}|{tail}ellipsoid"));
        let rect = paper.pages[page].glyphs[glyph].rect;
        let place = paper.source(file, &format!("{before}{head}|{tail}{after}"));
        for (across, down) in [(0.2, 0.5), (0.5, 0.1), (0.5, 0.9), (0.8, 0.5)] {
            let at = At::Point {
                x: rect.x0 + across * (rect.x1 - rect.x0),
                y: rect.y0 + down * (rect.y1 - rect.y0),
            };
            let origin = paper.sync.inverse(page, &paper.pages[page], at, &[]);
            let origin = origin.unwrap();
            assert_eq!(origin.position, place, "{head}|{tail} {across} {down}");
            assert_eq!(origin.precision, Precision::Character);
        }
    }
}

struct Made {
    folder: PathBuf,
    path: PathBuf,
    sync: SyncTex,
    page: Arc<PageText>,
}

impl Drop for Made {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.folder).ok();
    }
}

fn made(name: &str, tex: &str, printed: &[(u32, &str)]) -> Made {
    let printed: Vec<_> = printed
        .iter()
        .map(|(line, text)| (1, *line, *text))
        .collect();
    made_of(name, &[("main.tex", tex)], &printed)
}

fn made_of(name: &str, files: &[(&str, &str)], printed: &[(usize, u32, &str)]) -> Made {
    let name = format!("underleaf-synctex-{}-{name}", std::process::id());
    let folder = std::env::temp_dir().join(name);
    std::fs::create_dir_all(&folder).unwrap();
    let mut sync = String::from("SyncTeX Version:1\n");
    for (index, (file, text)) in files.iter().enumerate() {
        let path = folder.join(file);
        std::fs::write(&path, text).unwrap();
        sync += &format!("Input:{}:{}\n", index + 1, path.display());
    }
    sync += "Magnification:1000\nUnit:1\nContent:\n{1\n";
    let mut page = PageText::default();
    for (row, (file, line, text)) in printed.iter().enumerate() {
        let baseline = 100.0 + 14.0 * row as f32;
        let mut x = 72.0;
        let glue = |x: f32| {
            let place = |value: f32| (value * 65781.76) as i64;
            format!("g{file},{line}:{},{}\n", place(x), place(baseline))
        };
        sync += &glue(x);
        for ch in text.chars() {
            let rect = Rect {
                x0: x,
                y0: baseline - 8.0,
                x1: x + 5.0,
                y1: baseline + 2.0,
            };
            page.glyphs.push(Glyph {
                text: ch.to_string(),
                rect,
                baseline,
                size: 10.0,
                order: page.glyphs.len() as u32,
            });
            x += 5.0;
        }
        sync += &glue(x);
    }
    sync += "}1\nPostamble:\n";
    let file = folder.join("main.synctex");
    std::fs::write(&file, sync).unwrap();
    Made {
        sync: SyncTex::open(file).unwrap(),
        path: folder.join(files[0].0),
        folder,
        page: Arc::new(page),
    }
}

impl Made {
    fn forward(&self, line: u32, column: u32, text: Option<&str>) -> Option<Spot> {
        let source = Source {
            path: &self.path,
            position: Position { line, column },
            text,
        };
        let page = |page| (page == 0).then(|| self.page.clone());
        self.sync.forward(source, None, page)
    }
}

const TEX: &str = "Some first words.\nThen \u{1d49c} other words.\n";
const PRINTED: [(u32, &str); 2] = [(1, "Some first words."), (2, "Then \u{1d49c} other words.")];

#[test]
fn a_place_past_the_end_goes_to_the_last_line() {
    let made = made("end", TEX, &PRINTED);
    for line in [2, 3, 1000, u32::MAX - 9, u32::MAX] {
        let spot = made.forward(line, u32::MAX, None).unwrap();
        assert_eq!((spot.page, spot.precision), (0, Precision::Line), "{line}");
        assert!(spot.glyph.unwrap() >= PRINTED[0].1.len(), "{line}");
    }
    let end = Position {
        line: u32::MAX,
        column: 0,
    };
    let paper = paper();
    let spot = paper.forward("main.tex", end, None);
    assert_eq!(spot.page, paper.pages.len() - 1);
    let spot = made.forward(0, u32::MAX, None).unwrap();
    assert_eq!(spot.glyph, Some(PRINTED[0].1.len() - 1));
}

#[test]
fn a_line_that_prints_nothing_looks_at_the_lines_after_it() {
    let tex = "Mud and reeds.\n\\begin{align}\nx = y\n\\end{align}\n";
    let mut made = made("after", tex, &[(1, "Mud and reeds.")]);
    let place = |value: f32| (value * 65781.76) as i64;
    let mut page = PageText::default();
    let mut x = 72.0;
    let mut records = format!("{{2\ng1,3:{},{}\n", place(x), place(100.0));
    for ch in "x=y".chars() {
        page.glyphs.push(Glyph {
            text: ch.to_string(),
            rect: Rect {
                x0: x,
                y0: 92.0,
                x1: x + 5.0,
                y1: 102.0,
            },
            baseline: 100.0,
            size: 10.0,
            order: page.glyphs.len() as u32,
        });
        x += 5.0;
    }
    records += &format!("g1,3:{},{}\n}}2\n", place(x), place(100.0));
    let file = made.folder.join("main.synctex");
    let text = std::fs::read_to_string(&file).unwrap();
    std::fs::write(&file, text.replace("Postamble:", &(records + "Postamble:"))).unwrap();
    made.sync = SyncTex::open(&file).unwrap();
    let pages = [made.page.clone(), Arc::new(page)];
    let source = Source {
        path: &made.path,
        position: Position { line: 1, column: 0 },
        text: None,
    };
    let spot = made.sync.forward(source, None, |page| pages.get(page).cloned());
    assert_eq!(spot.map(|spot| (spot.page, spot.glyph)), Some((1, Some(0))));
}

#[test]
fn a_file_made_in_the_cache_is_no_source() {
    let base = std::env::temp_dir().join(format!("underleaf-synctex-{}-made", std::process::id()));
    let (folder, home) = (base.join("paper"), base.join("cache/paper"));
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::create_dir_all(home.join("work")).unwrap();
    let (main, nls) = (folder.join("main.tex"), home.join("work/main.nls"));
    std::fs::write(&main, "Mud.\n\\printnomenclature\n").unwrap();
    std::fs::write(&nls, "\\item Reed.\n").unwrap();
    let sync = format!(
        "SyncTeX Version:1\nInput:1:{}\nInput:2:{}\nContent:\n{{1\ng1,1:0,0\ng2,1:0,0\n}}1\nPostamble:\n",
        main.display(),
        nls.display()
    );
    let file = home.join("main.synctex");
    std::fs::write(&file, sync).unwrap();
    let inputs = SyncTex::open(&file).unwrap().inputs();
    let main = canonical(&main);
    std::fs::remove_dir_all(&base).unwrap();
    assert_eq!(inputs, [main]);
}

#[test]
fn a_page_without_text_has_no_origin() {
    let made = made("empty", TEX, &PRINTED);
    let empty = PageText::default();
    for page in [0, 1, usize::MAX] {
        for at in [At::Glyph(0), At::Point { x: 80.0, y: 95.0 }] {
            assert_eq!(made.sync.inverse(page, &empty, at, &[]), None);
        }
    }
}

#[test]
fn a_space_leads_to_the_word_after_it() {
    for ordered in [true, false] {
        let mut made = made(&format!("order-{ordered}"), TEX, &PRINTED);
        if !ordered {
            for glyph in &mut Arc::make_mut(&mut made.page).glyphs {
                glyph.order = 0;
            }
        }
        let origin = made.sync.inverse(0, &made.page, At::Glyph(4), &[]).unwrap();
        assert_eq!(origin.position, Position { line: 0, column: 5 });
        assert_eq!(origin.precision, Precision::Word);
    }
}

#[test]
fn a_point_on_an_accent_finds_its_letter() {
    let mut made = made("accent", "Some \\'elan here.\n", &[(1, "Some elan here.")]);
    let page = Arc::make_mut(&mut made.page);
    let letter = page.glyphs[5].clone();
    let rect = Rect {
        y1: letter.rect.y0 + 4.0,
        ..letter.rect
    };
    page.glyphs.push(Glyph {
        text: "\u{b4}".into(),
        rect,
        ..letter
    });
    let at = At::Point {
        x: (rect.x0 + rect.x1) / 2.0,
        y: (rect.y0 + rect.y1) / 2.0,
    };
    let origin = made.sync.inverse(0, &made.page, at, &[]).unwrap();
    assert_eq!(origin.position.line, 0);
    assert_eq!(origin.precision, Precision::Character);
    let spot = made.forward(0, origin.position.column, None).unwrap();
    assert_eq!(spot.glyph, Some(5));
}

#[test]
fn a_short_entry_of_the_contents_leads_to_its_heading() {
    let text =
        "\\tableofcontents\n\\section{Mud}\nMud.\n\\section[Reed]{The reed}\n\\section{Mud}\n";
    let entry = |number: u32, title: &str| {
        format!("\\contentsline {{section}}{{\\numberline {{{number}}}{title}}}{{1}}{{}}%\n")
    };
    let contents = entry(1, "Mud") + &entry(2, "Reed") + &entry(3, "Mud");
    let printed = [
        (2, 1, "1 Mud 1"),
        (2, 3, "3 Mud 1"),
        (1, 2, "1 Mud"),
        (1, 3, "Mud."),
        (1, 5, "3 Mud"),
        (2, 2, "2 Reed 1"),
    ];
    let files = [("main.tex", text), ("main.toc", contents.as_str())];
    let made = made_of("contents", &files, &printed);
    for (glyph, line) in [(3, 1), (10, 4)] {
        let origin = made.sync.inverse(0, &made.page, At::Glyph(glyph), &[]);
        let place = Position { line, column: 10 };
        assert_eq!(origin.unwrap().position, place);
    }
    for at in 0..4 {
        let origin = made.sync.inverse(0, &made.page, At::Glyph(30 + at), &[]);
        let origin = origin.unwrap();
        let column = 9 + at as u32;
        assert_eq!(origin.position, Position { line: 3, column });
        assert_eq!(origin.precision, Precision::Character);
    }
    for (line, glyph) in [(1, 17), (4, 26)] {
        assert_eq!(made.forward(line, 10, None).unwrap().glyph, Some(glyph));
    }
}

#[test]
fn a_long_environment_that_ends_on_a_dense_page_is_aligned() {
    let mut seed = 7u32;
    let mut word = || {
        seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        let letter = |at: u32| char::from(b'a' + (seed >> (8 + 4 * at)) as u8 % 26);
        (0..2 + seed / 65536 % 4).map(letter).collect::<String>()
    };
    let lines: Vec<String> = (0..380)
        .map(|_| (0..18).map(|_| word()).collect::<Vec<_>>().join(" "))
        .collect();
    let text = format!(
        "\\begin{{enumerate}}\n\\item {}\n\\end{{enumerate}}\n",
        lines.join("\n\\item ")
    );
    let mut printed: Vec<(u32, &str)> = lines
        .iter()
        .enumerate()
        .map(|(line, text)| (line as u32 + 2, text.as_str()))
        .skip(290)
        .collect();
    printed.last_mut().unwrap().0 = 382;
    let mut made = made("dense", &text, &printed);
    for row in made.sync.records.pages[0].chunks_mut(2).take(89) {
        row[1].line += 1;
    }
    let map = made.sync.map(0, &made.page);
    let direct = map
        .inks
        .iter()
        .filter(|ink| ink.hit.is_some_and(|hit| hit.direct));
    assert_eq!(direct.count(), map.inks.len());
    let mut glyph = 0;
    for (row, (_, text)) in printed.iter().enumerate() {
        let origin = made
            .sync
            .inverse(0, &made.page, At::Glyph(glyph), &[])
            .unwrap();
        let line = row as u32 + 291;
        assert_eq!(origin.position, Position { line, column: 6 });
        glyph += text.len();
    }
}

#[test]
fn a_short_running_head_leads_to_its_heading() {
    let filler = "Rain fell over the hills.\n".repeat(200);
    let text = format!("\\section{{Mud}}\n{filler}Sand and stone.\n\\section{{Ash}}\nMore.\n");
    let printed = [
        (202, "2 1 MUD"),
        (202, "Sand and stone."),
        (203, "2 Ash"),
        (204, "More."),
    ];
    let made = made("head", &text, &printed);
    for at in 0..3 {
        let origin = made
            .sync
            .inverse(0, &made.page, At::Glyph(4 + at), &[])
            .unwrap();
        let column = 9 + at as u32;
        assert_eq!(origin.position, Position { line: 0, column });
        assert_eq!(origin.precision, Precision::Character);
    }
    assert_eq!(made.forward(202, 9, None).unwrap().glyph, Some(24));
}

#[test]
fn a_line_of_a_bibliography_leads_to_its_own_entry() {
    let entry = |key: &str, title: &str| {
        format!("@book{{{key},\n  title = {{{title}}},\n  month = may\n}}\n\n")
    };
    let entries = entry("a", "Mud and reeds") + &entry("b", "Sand and stone");
    let item =
        "\\begin{thebibliography}{1}\n\\bibitem{a}\nMud and reeds.\n\\end{thebibliography}\n";
    let files = [("main.tex", "\\bibliography{refs}\n"), ("main.bbl", item)];
    let mut made = made_of("entries", &files, &[(2, 3, "[1] Mud and reeds.")]);
    made.path = made.folder.join("refs.bib");
    std::fs::write(&made.path, entries).unwrap();
    made.sync = SyncTex::open(made.folder.join("main.synctex")).unwrap();
    for line in 0..5 {
        assert_eq!(made.sync.pages(&made.path, line), [0], "{line}");
        assert_eq!(made.forward(line, 0, None).unwrap().page, 0, "{line}");
    }
    for line in 5..10 {
        assert!(made.sync.pages(&made.path, line).is_empty(), "{line}");
        assert_eq!(made.forward(line, 0, None), None, "{line}");
    }
}

#[test]
fn only_a_bibliography_written_by_hand_is_a_source() {
    let text = "\\printbibliography\n";
    for (name, bibliography, count) in [
        (
            "made",
            "\\entry{a}{book}{}\n\\field{title}{Mud}\n\\endentry\n",
            1,
        ),
        ("written", "\\bibitem{a}\nReed. Mud.\n", 2),
    ] {
        let files = [("main.tex", text), ("main.bbl", bibliography)];
        let made = made_of(name, &files, &[(1, 1, "Mud")]);
        assert_eq!(made.sync.inputs().len(), count, "{name}");
    }
}

#[test]
fn a_broken_archive_is_refused() {
    use std::io::Write;
    let folder = std::env::temp_dir().join(format!("underleaf-synctex-{}-cut", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let file = folder.join("main.synctex.gz");
    let content = "SyncTeX Version:1\nInput:1:main.tex\nContent:\n{1\ng1,1:0,0\n}1\nPostamble:\n";
    let mut packed = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    packed.write_all(content.as_bytes()).unwrap();
    let packed = packed.finish().unwrap();
    std::fs::write(&file, &packed).unwrap();
    assert!(SyncTex::open(&file).is_ok());
    for end in 0..packed.len() {
        std::fs::write(&file, &packed[..end]).unwrap();
        assert!(matches!(SyncTex::open(&file), Err(Error::Invalid)), "{end}");
    }
    std::fs::remove_dir_all(&folder).unwrap();
    assert!(matches!(SyncTex::open(&file), Err(Error::Io(_))));
}

#[test]
fn a_source_in_another_encoding_keeps_its_letters() {
    let mut made = made(
        "latin",
        "Some \u{e9}lan here.\n",
        &[(1, "Some \u{e9}lan here.")],
    );
    std::fs::write(&made.path, b"Some \xe9lan here.\n").unwrap();
    made.sync = SyncTex::open(made.folder.join("main.synctex")).unwrap();
    let origin = made.sync.inverse(0, &made.page, At::Glyph(5), &[]).unwrap();
    assert_eq!(
        (origin.position.column, origin.precision),
        (5, Precision::Character)
    );
    for column in 0..20 {
        assert!(made.forward(0, column, None).is_some(), "{column}");
    }
}

#[test]
fn a_running_head_leads_to_the_short_title() {
    let filler = "Rain fell over the hills.\n".repeat(200);
    let text = format!("\\section[Mud]{{The colour of the banks}}\n{filler}Sand and stone.\n");
    let made = made(
        "short",
        &text,
        &[(202, "2 1 MUD"), (202, "Sand and stone.")],
    );
    for at in 0..3 {
        let origin = made.sync.inverse(0, &made.page, At::Glyph(4 + at), &[]);
        let column = 9 + at as u32;
        assert_eq!(origin.unwrap().position, Position { line: 0, column });
    }
}

#[test]
fn a_word_at_the_edge_of_a_column_keeps_its_line() {
    let mut seed = 11u32;
    let mut word = || {
        seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        let letter = |at: u32| char::from(b'a' + (seed >> (8 + 3 * at)) as u8 % 26);
        (0..6).map(letter).collect::<String>()
    };
    let lines: Vec<String> = (0..80)
        .map(|_| (0..5).map(|_| word()).collect::<Vec<_>>().join(" "))
        .collect();
    let mut made = made("columns", &(lines.join("\n") + "\n"), &[]);
    let mut records = String::new();
    let mut glue = |row: usize, x: f32, y: f32| {
        let place = |value: f32| (value * 65781.76) as i64;
        records += &format!("g1,{}:{},{}\n", row + 1, place(x), place(y));
    };
    let mut page = PageText::default();
    for (row, line) in lines.iter().enumerate() {
        let baseline = 100.0 + 12.0 * (row % 40) as f32;
        let mut x = 72.0 + 175.0 * (row / 40) as f32;
        for ch in line.chars() {
            if ch == ' ' {
                glue(row, x, baseline);
            }
            let rect = Rect {
                x0: x,
                y0: baseline - 8.0,
                x1: x + 5.0,
                y1: baseline + 2.0,
            };
            page.glyphs.push(Glyph {
                text: ch.to_string(),
                rect,
                baseline,
                size: 10.0,
                order: page.glyphs.len() as u32,
            });
            x += 5.0;
        }
        glue(row, x, baseline);
    }
    let file = made.folder.join("main.synctex");
    let text = std::fs::read_to_string(&file).unwrap();
    std::fs::write(&file, text.replace('}', &(records + "}"))).unwrap();
    made.sync = SyncTex::open(&file).unwrap();
    let mut glyph = 0;
    for (row, line) in lines.iter().enumerate() {
        for (at, ch) in line.chars().enumerate() {
            let origin = made.sync.inverse(0, &page, At::Glyph(glyph), &[]).unwrap();
            let place = Position {
                line: row as u32,
                column: at as u32,
            };
            assert!(
                ch == ' ' || origin.position == place,
                "{row} {at} {origin:?}"
            );
            glyph += 1;
        }
    }
}

#[test]
fn contents_without_a_source_have_no_origin() {
    let contents = "\\contentsline {section}{\\numberline {1}Mud}{1}{}%\n";
    let files = [("main.tex", "\\section{Mud}\n"), ("main.toc", contents)];
    let mut made = made_of("missing", &files, &[(2, 1, "1 Mud 1")]);
    std::fs::remove_file(&made.path).unwrap();
    made.sync = SyncTex::open(made.folder.join("main.synctex")).unwrap();
    for glyph in 0..made.page.glyphs.len() {
        let origin = made.sync.inverse(0, &made.page, At::Glyph(glyph), &[]);
        assert_eq!(origin, None);
    }
}

#[test]
fn a_letter_beyond_the_basic_plane_is_one_character() {
    let made = made("plane", TEX, &PRINTED);
    let first = PRINTED[0].1.chars().count();
    for (glyph, column) in [(5, 5), (7, 10)] {
        let origin = made
            .sync
            .inverse(0, &made.page, At::Glyph(first + glyph), &[])
            .unwrap();
        assert_eq!(origin.position, Position { line: 1, column });
        let spot = made.forward(1, column, None).unwrap();
        assert_eq!(spot.glyph, Some(first + glyph));
        assert_eq!(spot.precision, Precision::Character);
    }
}

#[test]
fn printed_numbers_lead_to_their_label() {
    let paper = paper();
    let file = "sections/harmonics.tex";
    let (at, position, _) =
        paper.inverse(paper.printed("quantitiesrm,\u{3b4}m,andHminEquation(|3)"));
    assert_eq!(at, file);
    let text = paper.read(file);
    let line = text.lines().nth(position.line as usize).unwrap();
    let rest = &line[position.column as usize..];
    assert!(rest.starts_with("eq:spherical-cosine}"), "{rest:.40}");
    let start = paper.source(
        file,
        "$H_{\\mathrm{m}}$ in Equation~\\eq|ref{eq:spherical-cosine}",
    );
    let spot = paper.forward(file, start, None);
    let (page, glyph) = paper.printed("quantitiesrm,\u{3b4}m,andHminEquation|(3)");
    assert_eq!((spot.page, spot.glyph), (page, Some(glyph)));
}

#[test]
fn a_position_without_print_falls_back_to_its_line() {
    let paper = paper();
    let file = "sections/harmonics.tex";
    let spot = paper.forward(file, paper.source(file, "\\centerin|g"), None);
    assert_ne!(spot.precision, Precision::Character);
    assert_eq!(spot.page, paper.printed("Lunisolardiur|nal15").0);
}

#[test]
fn an_edited_buffer_keeps_its_place() {
    let paper = paper();
    let file = "sections/dynamics.tex";
    let edited = paper
        .read(file)
        .replace(
            "\\label{sec:dynamics}",
            "\\label{sec:dynamics}\n\nNew text.",
        )
        .replace("free Poinc", "nearly free Poinc");
    let phrase = "free Poinc|ar\u{e9} waves";
    let position = place(&edited, phrase);
    let spot = paper.forward(file, position, Some(&edited));
    let printed = paper.printed("freePoinc|ar\u{e9}waves");
    assert_eq!((spot.page, spot.glyph), (printed.0, Some(printed.1)));
    let (_, built, _) = paper.inverse(printed);
    let path = paper.folder.join(file);
    assert_eq!(paper.sync.track(&path, built, &edited), position);
}

#[test]
fn a_paragraph_written_after_the_build_keeps_the_built_place() {
    let folder = std::env::temp_dir().join(format!("underleaf-synctex-{}-kept", std::process::id()));
    copy(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdocs/paper"),
        &folder.join("paper"),
    );
    let target = crate::build::paper(&folder.join("paper/main.tex")).within(&folder.join("cache"));
    let outcome = target
        .build(&Default::default(), &Default::default())
        .unwrap();
    assert!(outcome.ok, "{outcome:?}");
    let file = "paper/sections/introduction.tex";
    let built = std::fs::read_to_string(folder.join(file)).unwrap();
    let line = built.lines().nth(6).unwrap();
    let twin = line.replace("using efficient", "using careful");
    assert_ne!(twin, line);
    let edited = built.replacen(line, &format!("{twin}\n\n{line}"), 1);
    std::fs::write(folder.join(file), &edited).unwrap();
    let paper = Paper {
        pages: pages(outcome.pdf.as_ref().unwrap()),
        sync: SyncTex::open(outcome.synctex.as_ref().unwrap()).unwrap(),
        folder,
    };
    let position = place(&edited, "using e|fficient digital");
    let printed = paper.printed("usinge|fficientdigital");
    let spot = paper.forward(file, position, Some(&edited));
    assert_eq!((spot.page, spot.glyph), (printed.0, Some(printed.1)));
    assert_eq!(spot.precision, Precision::Character);
    let (at, origin, _) = paper.inverse(printed);
    assert_eq!(at, file);
    let path = paper.folder.join(file);
    assert_eq!(paper.sync.track(&path, origin, &edited), position);
    let index = paper.sync.find(&path).unwrap();
    assert_eq!(paper.sync.sources[index].text, built);
}

#[test]
#[cfg(unix)]
fn a_path_is_spelled_as_its_root() {
    let paper = paper();
    let link = paper.folder.with_extension("link");
    std::fs::remove_file(&link).ok();
    std::os::unix::fs::symlink(&paper.folder, &link).unwrap();
    let file = "sections/dynamics.tex";
    let path = link.join("sections/../sections/dynamics.tex");
    let printed = paper.printed("freePoinc|ar\u{e9}waves");
    let source = Source {
        path: &path,
        position: paper.source(file, "free Poinc|ar\u{e9} waves"),
        text: None,
    };
    let spot = paper
        .sync
        .forward(source, None, |page| paper.pages.get(page).cloned());
    let origin = paper.sync.inverse(
        printed.0,
        &paper.pages[printed.0],
        At::Glyph(printed.1),
        std::slice::from_ref(&link),
    );
    std::fs::remove_file(&link).unwrap();
    assert_eq!(spot.unwrap().glyph, Some(printed.1));
    assert_eq!(origin.unwrap().path, link.join(file));
}

fn run(folder: &Path, args: &[&str]) -> Vec<Vec<(String, String)>> {
    let output = Command::new("synctex")
        .args(args)
        .current_dir(folder)
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    let mut found: Vec<Vec<(String, String)>> = Vec::new();
    for line in text.lines() {
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        if key == "Output" {
            found.push(Vec::new());
        }
        if let Some(entry) = found.last_mut() {
            entry.push((key.to_string(), value.to_string()));
        }
    }
    found
}

fn value(entry: &[(String, String)], key: &str) -> String {
    entry
        .iter()
        .find(|(name, _)| name == key)
        .map(|(_, value)| value.clone())
        .unwrap_or_default()
}

fn agrees_with_synctex(pdf: &Path, sync: &SyncTex, step: usize) -> (usize, usize) {
    let folder = pdf.parent().unwrap();
    let name = pdf.file_name().unwrap().to_str().unwrap();
    let mut lines: Vec<(u32, u32)> = sync
        .records
        .pages
        .iter()
        .flatten()
        .filter(|record| matches!(sync.files.get(&record.input), Some(File::Source(_))))
        .map(|record| (record.input, record.line))
        .collect();
    lines.sort_unstable();
    lines.dedup();
    let (mut count, mut same) = (0, 0);
    for (input, line) in lines.into_iter().step_by(step) {
        let path = sync.records.inputs[&input].display().to_string();
        let found = run(
            folder,
            &["view", "-i", &format!("{line}:0:{path}"), "-o", name],
        );
        for entry in found {
            let number = |key: &str| value(&entry, key).parse::<f32>().unwrap();
            let page = number("Page") as usize - 1;
            let (h, v, width) = (number("h"), number("v"), number("W"));
            count += 1;
            same += sync.records.pages[page].iter().any(|record| {
                let (left, right) = (record.x - h, h + width - record.x - record.width);
                left.abs().min(right.abs()) < 0.1 && (record.y + record.depth - v).abs() < 4.0
            }) as usize;
        }
    }
    (count, same)
}

#[test]
fn boxes_agree_with_the_synctex_command() {
    let paper = paper();
    let (count, same) = agrees_with_synctex(&paper.folder.join("main.pdf"), &paper.sync, 5);
    assert!(count > 20);
    assert_eq!(count, same);
}

#[test]
fn lines_agree_with_the_synctex_command() {
    let paper = paper();
    for phrase in [
        "fromthedifferentialgravita|tional",
        "freePoinc|ar\u{e9}waves",
        "energyvaries|unpredictably",
        "peak-to-tr|ough",
    ] {
        let (page, glyph) = paper.printed(phrase);
        let rect = paper.pages[page].glyphs[glyph].rect;
        let point = format!(
            "{}:{}:{}:main.pdf",
            page + 1,
            (rect.x0 + rect.x1) / 2.0,
            (rect.y0 + rect.y1) / 2.0
        );
        let found = run(&paper.folder, &["edit", "-o", &point]);
        let (file, position, _) = paper.inverse((page, glyph));
        assert_eq!(value(&found[0], "Line"), (position.line + 1).to_string());
        assert!(value(&found[0], "Input").ends_with(&file));
    }
}

fn archives(folder: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            archives(&path, out);
        } else if path.to_string_lossy().ends_with(".synctex.gz") {
            out.push(path);
        }
    }
}

#[test]
fn papers_return_to_the_same_letter() {
    let Some(folder) = std::env::var_os("UNDERLEAF_PAPERS") else {
        return;
    };
    let mut files = Vec::new();
    archives(Path::new(&folder), &mut files);
    for file in files {
        let sync = SyncTex::open(&file).unwrap();
        let name = file.display().to_string();
        let pdf = PathBuf::from(name.replace(".synctex.gz", ".pdf"));
        let (count, same) = agrees_with_synctex(&pdf, &sync, 40);
        assert_eq!(count, same, "{name}");
        let pages = pages(&pdf);
        let (mut exact, mut back) = (0, 0);
        for (page, text) in pages.iter().enumerate() {
            for glyph in (0..text.glyphs.len()).step_by(7) {
                let Some(origin) = sync.inverse(page, text, At::Glyph(glyph), &[]) else {
                    continue;
                };
                if origin.precision != Precision::Character {
                    continue;
                }
                let source = Source {
                    path: &origin.path,
                    position: origin.position,
                    text: None,
                };
                let spot = sync.forward(source, Some(page), |page| pages.get(page).cloned());
                exact += 1;
                let again = spot.and_then(|spot| {
                    let at = At::Glyph(spot.glyph?);
                    sync.inverse(spot.page, pages.get(spot.page)?, at, &[])
                });
                back += (again.as_ref() == Some(&origin)) as usize;
            }
        }
        assert!(back * 100 >= exact * 99, "{name}: {back} of {exact}");
    }
}
