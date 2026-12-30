use super::*;
use std::sync::atomic::AtomicU32;
use std::time::{Duration, Instant};

static COUNT: AtomicU32 = AtomicU32::new(0);

struct Folder(PathBuf);

impl Folder {
    fn new() -> Folder {
        let count = COUNT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().canonicalize().unwrap();
        let path = path.join(format!("underleaf-{}-{count}", std::process::id()));
        std::fs::create_dir_all(&path).unwrap();
        Folder(path)
    }

    fn with(files: &[(&str, &str)]) -> Folder {
        let folder = Folder::new();
        for (name, text) in files {
            folder.write(name, text);
        }
        folder
    }

    fn testdoc(name: &str) -> Folder {
        let folder = Folder::new();
        let from = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdocs").join(name);
        copy(&from, &folder.path("paper"));
        folder
    }

    fn path(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }

    fn write(&self, name: &str, text: &str) {
        let path = self.path(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn target(&self, root: &str) -> Target {
        paper(&self.path(root)).within(&self.path("cache"))
    }

    fn root(&self, file: &str) -> Option<String> {
        self.shown(file, None)
    }

    fn shown(&self, file: &str, shown: Option<&str>) -> Option<String> {
        let shown = shown.map(|shown| self.path(shown));
        let root = find_root(&self.path(file), shown.as_deref())?;
        Some(root.strip_prefix(&self.0).unwrap().to_string_lossy().into_owned())
    }

    fn listing(&self, name: &str) -> Vec<PathBuf> {
        let mut out = Vec::new();
        let mut open = vec![self.path(name)];
        while let Some(folder) = open.pop() {
            for entry in std::fs::read_dir(folder).unwrap().flatten() {
                if entry.path().is_dir() {
                    open.push(entry.path());
                }
                out.push(entry.path());
            }
        }
        out.sort();
        out
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn copy(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap().flatten() {
        let path = to.join(entry.file_name());
        if entry.path().is_dir() {
            copy(&entry.path(), &path);
        } else {
            std::fs::copy(entry.path(), path).unwrap();
        }
    }
}

fn run(target: &Target) -> Outcome {
    target.build(&Options::default(), &Cancel::default()).unwrap()
}

fn brief(outcome: &Outcome) -> Vec<(String, u32, Kind)> {
    outcome
        .findings
        .iter()
        .map(|finding| (finding.file.file_name().unwrap().to_string_lossy().into_owned(), finding.line, finding.kind))
        .collect()
}

fn marked(finding: &Finding) -> String {
    let text = std::fs::read_to_string(&finding.file).unwrap();
    let line: Vec<u16> = text.lines().nth(finding.line as usize - 1).unwrap().encode_utf16().collect();
    String::from_utf16(&line[finding.start as usize..finding.end as usize]).unwrap()
}

const NEEDS_ITS_FOLDER: &str = "$pdflatex = 'internal make %O %S';\nsub make { my @a = @_; open(my $f, '>', \"$aux_dir/made.tex\"); print $f 'x'; close $f; return 1 if ($aux_dir ne '.' && $aux_dir ne Cwd::getcwd() && $aux_dir ne ''); return system('pdflatex', @a); }\n";
const PLAIN: &str = "\\documentclass{article}\n\\begin{document}\nhello\n\\end{document}\n";

#[test]
fn root_by_include_graph() {
    let folder = Folder::with(&[
        ("main.tex", "\\documentclass{article}\n\\begin{document}\n\\input{sections/a}\n%\\input{sections/c}\n\\bibliography{refs}\\end{document}"),
        ("other.tex", "\\documentclass{article}\n\\usepackage{own}\\begin{document}\n\\input sections/c \n\\graphicspath{{figures/}}\\includegraphics[width=1cm]{plot}\\includegraphics{figures/map.pdf}\\end{document}"),
        ("figures/map.tex", "\\documentclass{standalone}\n\\begin{document}x\\end{document}"),
        ("figures/map.pdf", ""),
        ("own.sty", ""),
        ("sections/a.tex", "\\input{sections/b.tex}"),
        ("sections/b.tex", "b"),
        ("sections/c.tex", "c"),
        ("sections/d.tex", "d"),
        ("figures/plot.tex", "\\documentclass{standalone}\n\\begin{document}x\\end{document}"),
        ("figures/plot.pdf", ""),
        ("refs.bib", ""),
    ]);
    assert_eq!(folder.root("main.tex").unwrap(), "main.tex");
    assert_eq!(folder.root("sections/a.tex").unwrap(), "main.tex");
    assert_eq!(folder.root("sections/b.tex").unwrap(), "main.tex");
    assert_eq!(folder.root("sections/c.tex").unwrap(), "other.tex");
    assert_eq!(folder.root("sections/d.tex").unwrap(), "main.tex");
    assert_eq!(folder.shown("sections/d.tex", Some("other.tex")).unwrap(), "other.tex");
    assert_eq!(folder.root("figures/plot.tex").unwrap(), "other.tex");
    assert_eq!(folder.root("figures/map.tex").unwrap(), "other.tex");
    assert_eq!(folder.root("refs.bib").unwrap(), "main.tex");
    assert_eq!(folder.root("own.sty").unwrap(), "other.tex");
    assert_eq!(folder.root("").unwrap(), "main.tex");
    assert_eq!(folder.root("sections").unwrap(), "main.tex");
    assert_eq!(folder.shown("", Some("other.tex")).unwrap(), "other.tex");
}

#[test]
fn root_of_shared_file_stays() {
    let folder = Folder::with(&[
        ("article.tex", "\\documentclass{article}\\input{shared}"),
        ("supplement.tex", "\\documentclass{article}\\input{shared}"),
        ("shared.tex", "x"),
    ]);
    assert_eq!(folder.root("shared.tex").unwrap(), "article.tex");
    assert_eq!(folder.shown("shared.tex", Some("supplement.tex")).unwrap(), "supplement.tex");
    assert_eq!(folder.root("supplement.tex").unwrap(), "supplement.tex");
}

#[test]
fn root_by_magic_line_rc_and_subfiles() {
    let folder = Folder::with(&[
        ("book.tex", PLAIN),
        ("main.tex", PLAIN),
        ("parts/one.tex", "% !TEX root = ../book.tex\none"),
        ("parts/two.tex", "\\documentclass[../book.tex]{subfiles}\n\\begin{document}two\\end{document}"),
        ("parts/three.tex", "three"),
        ("latexmkrc", "@default_files = ('book.tex');\n"),
    ]);
    assert_eq!(folder.root("parts/one.tex").unwrap(), "book.tex");
    assert_eq!(folder.root("parts/two.tex").unwrap(), "book.tex");
    assert_eq!(folder.root("parts/three.tex").unwrap(), "book.tex");
    assert_eq!(folder.root("").unwrap(), "book.tex");
}

#[test]
fn root_is_not_above_the_repository() {
    let folder = Folder::with(&[("main.tex", PLAIN), ("inner/.git/HEAD", ""), ("inner/notes.tex", "x")]);
    assert_eq!(folder.root("inner/notes.tex"), None);
}

#[test]
fn folders_of_two_papers_differ() {
    let folder = Folder::with(&[("a/paper/main.tex", PLAIN), ("b/paper/main.tex", PLAIN)]);
    let (a, b) = (folder.target("a/paper/main.tex").folder(), folder.target("b/paper/main.tex").folder());
    assert_ne!(a, b);
    assert!(a.file_name().unwrap().to_string_lossy().starts_with("paper-"));
}

#[test]
fn paper_is_built_in_its_folder_and_gitignored() {
    let folder = Folder::testdoc("paper");
    let git = |args: &[&str]| {
        let out = std::process::Command::new("git")
            .arg("-C")
            .arg(folder.path("paper"))
            .args(args)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_AUTHOR_NAME", "Test")
            .env("GIT_AUTHOR_EMAIL", "test@example.invalid")
            .env("GIT_COMMITTER_NAME", "Test")
            .env("GIT_COMMITTER_EMAIL", "test@example.invalid")
            .output()
            .unwrap();
        assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8(out.stdout).unwrap()
    };
    git(&["init"]);
    git(&["add", "."]);
    git(&["commit", "-m", "initial"]);

    let target = folder.target("paper/main.tex");
    assert!(target.last().is_none());
    assert!(target.stale());
    let outcome = run(&target);
    assert!(outcome.ok, "{outcome:?}");
    assert!(outcome.findings.is_empty(), "{:?}", outcome.findings);
    assert!(outcome.in_place);
    assert!(folder.path("paper/main.pdf").is_file());
    assert!(folder.path("paper/main.log").is_file());
    assert!(folder.path("paper/main.aux").is_file());
    assert_eq!(outcome.log, folder.path("paper/main.log"));
    assert!(!folder.path("paper/.gitignore").exists());
    assert_eq!(git(&["status", "--porcelain"]).trim(), "");
    // Figures PDFs are NOT gitignored by anchored /main.pdf rules.
    folder.write("paper/figures/extra.pdf", "%PDF-1.4\n");
    assert!(git(&["status", "--porcelain"]).contains("figures/extra.pdf"));
    std::fs::remove_file(folder.path("paper/figures/extra.pdf")).unwrap();

    let exclude = std::fs::read_to_string(folder.path("paper/.git/info/exclude")).unwrap();
    let pdf = outcome.pdf.clone().unwrap();
    assert!(std::fs::read(&pdf).unwrap().starts_with(b"%PDF"));
    assert!(outcome.synctex.as_ref().unwrap().is_file());
    assert_eq!(outcome.synctex.as_ref().unwrap().parent(), pdf.parent());
    assert_eq!(target.last().unwrap(), outcome);
    assert!(!target.building());

    assert!(!target.stale());
    for name in ["paper/refs.bib", "paper/sections/introduction.tex"] {
        let text = std::fs::read_to_string(folder.path(name)).unwrap();
        folder.write(name, &format!("{text}\n"));
        assert!(target.stale(), "{name}");
        run(&target);
        assert!(!target.stale(), "{name}");
    }

    let made = std::fs::metadata(&pdf).unwrap().modified().unwrap();
    run(&target);
    assert_eq!(std::fs::metadata(&pdf).unwrap().modified().unwrap(), made);
    // Repeated builds do not duplicate entries in .git/info/exclude.
    assert_eq!(std::fs::read_to_string(folder.path("paper/.git/info/exclude")).unwrap(), exclude);
}

#[test]
fn nested_paper_folder_anchors_git_exclude_to_subfolder() {
    let folder = Folder::with(&[("repo/papers/icml/main.tex", PLAIN)]);
    let git = |args: &[&str]| {
        let out = std::process::Command::new("git")
            .arg("-C")
            .arg(folder.path("repo"))
            .args(args)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_AUTHOR_NAME", "Test")
            .env("GIT_AUTHOR_EMAIL", "test@example.invalid")
            .env("GIT_COMMITTER_NAME", "Test")
            .env("GIT_COMMITTER_EMAIL", "test@example.invalid")
            .output()
            .unwrap();
        assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8(out.stdout).unwrap()
    };
    git(&["init"]);
    git(&["add", "."]);
    git(&["commit", "-m", "init"]);
    let outcome = run(&folder.target("repo/papers/icml/main.tex"));
    assert!(outcome.ok, "{outcome:?}");
    assert_eq!(git(&["status", "--porcelain"]).trim(), "");
    let exclude = std::fs::read_to_string(folder.path("repo/.git/info/exclude")).unwrap();
    assert!(exclude.contains("/papers/icml/main.pdf"), "{exclude}");
    assert!(exclude.contains("/papers/icml/main.log"), "{exclude}");
}

#[test]
fn git_exclude_preserves_non_utf8_escapes_names_keeps_bib_and_detects_missing_pdf() {
    let folder = Folder::with(&[
        ("repo/Paper [v2]/main.tex", "\\documentclass{article}\n\\begin{filecontents}{refs.bib}\n@article{a,title={A}}\n\\end{filecontents}\n\\begin{document}\nHello.\n\\end{document}\n"),
        ("repo/Re\u{0301}sume\u{0301}/main.tex", PLAIN),
    ]);
    let git = |args: &[&str]| {
        let out = std::process::Command::new("git")
            .arg("-C")
            .arg(folder.path("repo"))
            .args(args)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_AUTHOR_NAME", "Test")
            .env("GIT_AUTHOR_EMAIL", "test@example.invalid")
            .env("GIT_COMMITTER_NAME", "Test")
            .env("GIT_COMMITTER_EMAIL", "test@example.invalid")
            .output()
            .unwrap();
        assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8(out.stdout).unwrap()
    };
    git(&["init"]);
    git(&["add", "."]);
    git(&["commit", "-m", "init"]);

    let exclude_path = folder.path("repo/.git/info/exclude");
    let custom = b"caf\xe9-private/\nsecret.key\n";
    std::fs::write(&exclude_path, custom).unwrap();

    let bracket_target = folder.target("repo/Paper [v2]/main.tex");
    let outcome = run(&bracket_target);
    assert!(outcome.ok, "{outcome:?}");

    let nfd_target = folder.target("repo/Re\u{0301}sume\u{0301}/main.tex");
    let nfd_outcome = run(&nfd_target);
    assert!(nfd_outcome.ok, "{nfd_outcome:?}");

    let raw_exclude = std::fs::read(&exclude_path).unwrap();
    assert!(raw_exclude.starts_with(custom), "existing non-UTF-8 bytes were lost");

    let status = git(&["status", "--porcelain"]);
    // Only refs.bib (written by filecontents) should show as untracked; all build artifacts must be ignored.
    assert!(status.contains("refs.bib"), "refs.bib should not be gitignored: {status}");
    for line in status.lines() {
        assert!(line.contains("refs.bib"), "unexpected untracked build file: {status}");
    }

    assert!(!nfd_target.stale());
    std::fs::remove_file(folder.path("repo/Re\u{0301}sume\u{0301}/main.pdf")).unwrap();
    assert!(nfd_target.stale());
}

#[test]
fn hand_written_bbl_and_notes_bib_are_kept_and_stop_at_first_error_recovers_from_stale_toc() {
    let bbl = "\\begin{thebibliography}{1}\n\\bibitem{a} Alpha.\n\\end{thebibliography}\n";
    let folder = Folder::with(&[
        ("bbl_repo/main.tex", "\\documentclass{article}\n\\begin{document}\nSee \\cite{a}.\n\\input{main.bbl}\n\\end{document}\n"),
        ("bbl_repo/main.bbl", bbl),
        ("notes_repo/main.tex", "\\documentclass{article}\n\\begin{document}\nSee \\cite{a}.\n\\bibliographystyle{plain}\n\\bibliography{mainNotes}\n\\end{document}\n"),
        ("notes_repo/mainNotes.bib", "@article{a,title={Alpha},author={A},year={2026}}\n"),
        ("toc/main.tex", "\\documentclass{article}\n\\newcommand{\\sys}{Sys}\n\\begin{document}\n\\tableofcontents\n\\section{The \\protect\\sys{} design}\nBody.\n\\end{document}\n"),
    ]);
    let git = |dir: &str, args: &[&str]| {
        let out = std::process::Command::new("git")
            .arg("-C")
            .arg(folder.path(dir))
            .args(args)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_AUTHOR_NAME", "Test")
            .env("GIT_AUTHOR_EMAIL", "test@example.invalid")
            .env("GIT_COMMITTER_NAME", "Test")
            .env("GIT_COMMITTER_EMAIL", "test@example.invalid")
            .output()
            .unwrap();
        assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8(out.stdout).unwrap()
    };

    // Hand-written main.bbl without \bibliography stays intact, untracked, and tracked as a source.
    git("bbl_repo", &["init"]);
    git("bbl_repo", &["add", "main.tex"]);
    git("bbl_repo", &["commit", "-m", "init"]);
    let bbl_target = folder.target("bbl_repo/main.tex");
    let bbl_outcome = run(&bbl_target);
    assert!(bbl_outcome.ok, "{bbl_outcome:?}");
    assert_eq!(std::fs::read_to_string(folder.path("bbl_repo/main.bbl")).unwrap(), bbl);
    assert!(git("bbl_repo", &["status", "--porcelain"]).contains("main.bbl"));
    assert!(!bbl_target.stale());
    folder.write("bbl_repo/main.bbl", &bbl.replace("Alpha", "Beta"));
    assert!(bbl_target.stale());

    // Hand-written mainNotes.bib stays visible to git and tracked as a source.
    git("notes_repo", &["init"]);
    git("notes_repo", &["add", "main.tex"]);
    git("notes_repo", &["commit", "-m", "init"]);
    let notes_target = folder.target("notes_repo/main.tex");
    let notes_outcome = run(&notes_target);
    assert!(notes_outcome.ok, "{notes_outcome:?}");
    assert!(git("notes_repo", &["status", "--porcelain"]).contains("mainNotes.bib"));
    assert!(!notes_target.stale());
    folder.write("notes_repo/mainNotes.bib", "@article{a,title={Beta},author={A},year={2026}}\n");
    assert!(notes_target.stale());

    // Stop at first error recovers on the first build when renaming a macro cached in main.toc.
    let toc_target = folder.target("toc/main.tex");
    let halt = Options { stop_at_first_error: true };
    assert!(toc_target.build(&halt, &Cancel::default()).unwrap().ok);
    folder.write("toc/main.tex", "\\documentclass{article}\n\\newcommand{\\method}{Method}\n\\begin{document}\n\\tableofcontents\n\\section{The \\protect\\method{} design}\nBody.\n\\end{document}\n");
    let recovered = toc_target.build(&halt, &Cancel::default()).unwrap();
    assert!(recovered.ok, "{recovered:?}");
    assert!(recovered.findings.is_empty(), "{:?}", recovered.findings);
}

#[test]
fn good_pdf_stays_after_a_failure() {
    let folder = Folder::with(&[("p/main.tex", PLAIN)]);
    let target = folder.target("p/main.tex");
    let good = run(&target);
    let bytes = std::fs::read(good.pdf.as_ref().unwrap()).unwrap();
    folder.write("p/main.tex", "\\documentclass{article}\n\\begin{document}\n  a \u{1d4b3}é \\nope b\n\\end{document}\n");
    let bad = run(&target);
    assert!(!bad.ok);
    assert_eq!(bad.pdf, good.pdf);
    assert_eq!(std::fs::read(bad.pdf.as_ref().unwrap()).unwrap(), bytes);
    let last = bad.findings.last().unwrap();
    assert_eq!((last.line, marked(last).as_str(), last.message.as_str()), (3, "\\nope", "Undefined control sequence \\nope"));
    folder.write("p/main.tex", &PLAIN.replace("hello", "goodbye"));
    let again = run(&target);
    assert!(again.ok && again.findings.is_empty());
    assert_ne!(std::fs::read(again.pdf.as_ref().unwrap()).unwrap(), bytes);
}

#[test]
fn broken_pdf_is_shown_when_none_was_good() {
    let folder = Folder::with(&[("p/main.tex", "\\documentclass{article}\\begin{document}a \\nope\\end{document}")]);
    let target = folder.target("p/main.tex");
    let outcome = run(&target);
    assert!(!outcome.ok && outcome.pdf.is_some());
}

#[test]
fn stop_at_first_error() {
    let folder = Folder::with(&[("p/main.tex", "\\documentclass{article}\n\\begin{document}\n\\nope\n\n\\nada\n\\end{document}\n")]);
    let target = folder.target("p/main.tex");
    assert_eq!(run(&target).findings.len(), 2);
    let folder = Folder::with(&[("p/main.tex", "\\documentclass{article}\n\\begin{document}\n\\nope\n\n\\nada\n\\end{document}\n")]);
    let options = Options { stop_at_first_error: true, ..Options::default() };
    let outcome = folder.target("p/main.tex").build(&options, &Cancel::default()).unwrap();
    assert_eq!(brief(&outcome), [("main.tex".into(), 3, Kind::Error)]);
    assert!(outcome.pdf.is_none());
}

#[test]
fn broken_documents() {
    type Case<'a> = (&'a str, bool, &'a [(&'a str, u32, Kind, &'a str)]);
    let cases: &[Case] = &[
        ("undefined-ref", true, &[("main.tex", 7, Kind::Reference, "sec:missing")]),
        ("undefined-cite", true, &[("main.tex", 7, Kind::Citation, "missing2026")]),
        ("duplicate-label", true, &[("main.tex", 5, Kind::Label, "sec:tide"), ("main.tex", 9, Kind::Label, "sec:tide")]),
        ("env-mismatch", false, &[("main.tex", 8, Kind::Unbalanced, "\\end{enumerate}")]),
        ("missing-brace", false, &[("main.tex", 5, Kind::Unbalanced, "The equilibrium tide depends on \\textbf{lunar distance and declination.")]),
        ("undefined-cmd-child", false, &[("child.tex", 3, Kind::Error, "\\tideheight")]),
        ("bad-bib", false, &[("refs.bib", 6, Kind::Error, "address   = {Chichester}")]),
    ];
    let mut wrong = Vec::new();
    for (name, ok, expected) in cases {
        let folder = Folder::testdoc(&format!("broken/{name}"));
        let outcome = run(&folder.target("paper/main.tex"));
        let found: Vec<_> = outcome.findings.iter().map(|finding| {
            (finding.file.file_name().unwrap().to_str().unwrap(), finding.line, finding.kind, marked(finding))
        }).collect();
        let same = found.len() == expected.len()
            && found.iter().zip(*expected).all(|(a, b)| (a.0, a.1, a.2, a.3.as_str()) == *b);
        if outcome.ok != *ok || !same || !outcome.log.is_file() {
            wrong.push(format!("{name}: {} {found:?} {:?} {:?}", outcome.ok, outcome.findings, outcome.log));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn unclosed_environment_group_and_document() {
    let cases = [
        ("\\documentclass{article}\n\\begin{document}\n\\begin{itemize}\n\\item a\n\\end{document}\n", 3),
        ("\\documentclass{article}\n\\begin{document}\na\n{\\bf b\n\\end{document}\n", 4),
        ("\\documentclass{article}\n\\begin{document}\na\n", 2),
        ("\\documentclass{article}\n\\begin{document}\na}\n\\end{document}\n", 3),
        ("\\documentclass{article}\n\\begin{document}\n$a_1\n\nb\n\\end{document}\n", 3),
        ("\\documentclass{article}\n\\begin{document}\n\\nope\na\n", 2),
    ];
    let mut wrong = Vec::new();
    for (text, line) in cases {
        let folder = Folder::with(&[("p/main.tex", text)]);
        let outcome = run(&folder.target("p/main.tex"));
        if !outcome.findings.iter().any(|finding| finding.line == line && finding.kind == Kind::Unbalanced) {
            wrong.push(format!("{line}: {:?}", outcome.findings));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn missing_files() {
    let folder = Folder::with(&[(
        "p/main.tex",
        "\\documentclass{article}\n\\usepackage{graphicx}\n\\begin{document}\n\\includegraphics{plot}\n\\input{part}\n\\end{document}\n",
    )]);
    let target = folder.target("p/main.tex");
    let outcome = run(&target);
    assert!(!outcome.ok);
    assert_eq!(brief(&outcome)[0], ("main.tex".into(), 4, Kind::Error));
    assert_eq!(marked(&outcome.findings[0]), "plot");
    assert!(outcome.findings.iter().any(|finding| finding.line == 5));
    assert!(!target.stale());
    folder.write("p/part.tex", "x");
    assert!(target.stale());

    let folder = Folder::with(&[("p/main.tex", "\\documentclass{article}\n\\usepackage{nosuchpackage}\n\\begin{document}\nx\n\\end{document}\n")]);
    let outcome = run(&folder.target("p/main.tex"));
    assert_eq!(brief(&outcome), [("main.tex".into(), 2, Kind::Error)]);
    assert_eq!(marked(&outcome.findings[0]), "nosuchpackage");
}

#[test]
fn error_in_a_bibliography_entry() {
    let folder = Folder::with(&[
        ("p/main.tex", "\\documentclass{article}\n\\begin{document}\n\\cite{a,b}\n\\bibliographystyle{plain}\n\\bibliography{refs}\n\\end{document}\n"),
        ("p/refs.bib", "@misc{a,\n author = {A},\n title = {One},\n year = 2020\n}\n@misc{b,\n author = {B},\n title = {Two \\nope},\n year = 2021\n}\n"),
    ]);
    let outcome = run(&folder.target("p/main.tex"));
    assert_eq!(brief(&outcome), [("refs.bib".into(), 6, Kind::Error)]);
}

#[test]
fn failure_without_a_line_opens_the_bibliography_log() {
    let folder = Folder::with(&[(
        "p/main.tex",
        "\\documentclass{article}\n\\begin{document}\n\\cite{a}\n\\bibliographystyle{absent}\n\\bibliography{refs}\n\\end{document}\n",
    )]);
    folder.write("p/refs.bib", "@misc{a,\n title = {A}\n}\n");
    let outcome = run(&folder.target("p/main.tex"));
    assert!(!outcome.ok && outcome.findings.is_empty(), "{outcome:?}");
    assert_eq!(outcome.log.extension().unwrap(), "blg");
}

#[test]
fn stale_files_of_an_earlier_build_are_no_failure() {
    let text = "\\documentclass{article}\n\\usepackage{hyperref}\n\\begin{document}\n\\tableofcontents\n\\section{A}\n\\end{document}\n";
    let folder = Folder::with(&[("p/main.tex", text)]);
    let target = folder.target("p/main.tex");
    assert!(run(&target).ok);
    let aux = folder.path("p/main.aux");
    std::fs::write(&aux, "\\relax\n\\newlabel{a}{{1}{1}{\n").unwrap();
    folder.write("p/main.tex", &text.replace("{A}", "{B}"));
    let outcome = run(&target);
    assert!(outcome.ok, "{outcome:?}");
}

#[test]
fn engine_of_the_paper() {
    let folder = Folder::with(&[
        ("a/main.tex", "\\documentclass{article}\n\\usepackage{fontspec}\n\\begin{document}\nx\n\\end{document}\n"),
        ("b/main.tex", "% !TEX program = lualatex\n\\documentclass{article}\n\\begin{document}\n\\directlua{tex.print(1)}\n\\end{document}\n"),
        ("c/main.tex", "\\documentclass{article}\n\\begin{document}\n\\directlua{tex.print(1)}\n\\end{document}\n"),
        ("c/latexmkrc", "$pdf_mode = 4;\n"),
        ("d/main.tex", "\\documentclass{journal}\n\\begin{document}\nx\n\\end{document}\n"),
        ("d/journal.cls", "\\NeedsTeXFormat{LaTeX2e}\n\\ProvidesClass{journal}\n\\LoadClass{article}\n\\RequirePackage{iftex}\n\\ifPDFTeX\\else\\RequirePackage{fontspec}\\fi\n"),
    ]);
    for (name, engine) in [("a", "LuaHBTeX"), ("b", "LuaHBTeX"), ("c", "LuaHBTeX"), ("d", "pdfTeX")] {
        let outcome = run(&folder.target(&format!("{name}/main.tex")));
        assert!(outcome.ok, "{outcome:?}");
        assert!(std::fs::read_to_string(outcome.log).unwrap().starts_with(&format!("This is {engine}")), "{name}");
    }
}

#[test]
fn two_documents_with_labels_of_each_other() {
    let document = |other: &str, name: &str| format!(
        "\\documentclass{{article}}\n\\usepackage{{xr}}\n\\externaldocument{{{other}}}\n\\typeout{{({other}.tex)}}\\IfFileExists{{{other}.aux}}{{}}{{\\typeout{{No file {other}.aux.}}}}\n\\begin{{document}}\n\\section{{X}}\\label{{{name}}}\n\\ref{{{other}}}\n\\end{{document}}\n"
    );
    let folder = Folder::with(&[
        ("p/one.tex", &document("two", "one")),
        ("p/two.tex", &document("one", "two")),
        ("p/latexmkrc", "add_cus_dep('tex', 'aux', 0, 'other');\nsub other { if (!($root_filename eq $_[0])) { system(\"latexmk -pdf \\\"$_[0]\\\"\"); } }\n"),
    ]);
    for name in ["p/one.tex", "p/two.tex", "p/one.tex"] {
        let outcome = run(&folder.target(name));
        assert!(outcome.ok && outcome.findings.is_empty(), "{name} {outcome:?}");
    }
    assert!(folder.path("p/one.pdf").is_file() && folder.path("p/two.pdf").is_file());
}

#[test]
fn paper_that_needs_its_folder() {
    let folder = Folder::with(&[
        ("p/main.tex", "\\documentclass{article}\n\\begin{document}\n\\input{made}\n\\end{document}\n"),
        ("p/latexmkrc", NEEDS_ITS_FOLDER),
    ]);
    let target = folder.target("p/main.tex");
    let outcome = run(&target);
    assert!(outcome.ok && outcome.in_place, "{outcome:?}");
    assert!(folder.path("p/main.log").is_file());
    let again = run(&target);
    assert!(again.ok && again.in_place);
    assert!(!target.stale());
}

#[test]
fn figure_alone() {
    let folder = Folder::testdoc("paper");
    folder.write("paper/figures/own.tex", "\\documentclass{standalone}\n\\begin{document}\nown\n\\end{document}\n");
    folder.write("paper/figures/float.tex", "\\begin{figure}[h]\nin \\ref{sec:absent}\n\\caption{c}\n\\end{figure}\n\\nope\n");
    folder.write("paper/figures/style.tex", "\\def\\a{1}\n");
    let root = folder.path("paper/main.tex");
    let target = |name: &str| figure(&folder.path(name), &root).map(|target| target.within(&folder.path("cache")));
    assert!(target("paper/main.tex").is_none());
    assert!(target("paper/sections/introduction.tex").is_none());
    assert!(target("paper/figures/style.tex").is_none());
    let before = folder.listing("paper");
    for name in ["diagram", "own"] {
        let target = target(&format!("paper/figures/{name}.tex")).unwrap();
        let outcome = run(&target);
        assert!(outcome.ok && outcome.findings.is_empty(), "{outcome:?}");
        assert_eq!(outcome.pdf.unwrap().file_stem().unwrap(), name);
    }
    let outcome = run(&target("paper/figures/float.tex").unwrap());
    assert_eq!(brief(&outcome), [("float.tex".into(), 5, Kind::Error)]);
    assert_eq!(folder.listing("paper"), before);
}

#[test]
fn a_running_build_is_cancelled() {
    let folder = Folder::with(&[("p/main.tex", "\\documentclass{article}\n\\begin{document}\n\\def\\a{\\a}\\a\n\\end{document}\n")]);
    let target = folder.target("p/main.tex");
    let cancel = Cancel::default();
    std::thread::scope(|scope| {
        let running = scope.spawn(|| target.build(&Options::default(), &cancel));
        let begun = Instant::now();
        while !folder.path("p/main.log").exists() && begun.elapsed() < Duration::from_secs(20) {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(target.building());
        folder.write("p/main.tex", PLAIN);
        let next = scope.spawn(|| run(&target));
        std::thread::sleep(Duration::from_millis(200));
        cancel.cancel();
        let asked = Instant::now();
        assert!(matches!(running.join().unwrap(), Err(Error::Cancelled)));
        assert!(asked.elapsed() < Duration::from_secs(2));
        assert!(next.join().unwrap().ok);
    });
}

#[test]
fn labels_are_not_undefined_when_the_build_stops_early() {
    let folder = Folder::with(&[(
        "p/main.tex",
        "\\documentclass{article}\n\\begin{document}\n\\section{A}\\label{a}\n\\ref{a}\n\\ref{b}\n\\nope\n\\end{document}\n",
    )]);
    let outcome = run(&folder.target("p/main.tex"));
    assert_eq!(brief(&outcome), [("main.tex".into(), 6, Kind::Error), ("main.tex".into(), 5, Kind::Reference)]);
}

#[test]
fn paths_stay_under_the_folder_as_given() {
    let folder = Folder::testdoc("broken/undefined-cmd-child");
    std::os::unix::fs::symlink(folder.path("paper"), folder.path("link")).unwrap();
    let (link, real) = (folder.target("link/main.tex"), folder.target("paper/main.tex"));
    assert_eq!(link.folder(), real.folder());
    assert_eq!(run(&link).findings[0].file, folder.path("link/child.tex"));
    assert_eq!(real.last().unwrap().findings[0].file, folder.path("paper/child.tex"));
    assert_eq!(run(&real).findings[0].file, folder.path("paper/child.tex"));
}

#[test]
fn bibliography_that_is_a_source() {
    let folder = Folder::with(&[
        ("p/main.tex", "\\documentclass{article}\n\\begin{document}\n\\cite{a}\n\\bibliographystyle{plain}\n\\bibliography{refs}\n\\end{document}\n"),
        ("p/main.bbl", "\\begin{thebibliography}{1}\n\\bibitem{a} A\n\\end{thebibliography}\n"),
    ]);
    let outcome = run(&folder.target("p/main.tex"));
    assert!(outcome.ok && outcome.findings.is_empty(), "{outcome:?}");
    assert!(folder.path("p/main.bbl").is_file());
}

fn apart(test: &str, vars: &[(&str, &Path)], unset: &[&str]) -> bool {
    let mut command = std::process::Command::new(std::env::current_exe().unwrap());
    command.args(["--exact", &format!("build::tests::{test}"), "--nocapture"]).env("UNDERLEAF_APART", "1");
    unset.iter().for_each(|name| {
        command.env_remove(name);
    });
    command.envs(vars.iter().copied()).status().unwrap().success()
}

fn within_a_minute(target: &Target) -> Outcome {
    let (cancel, done) = (Cancel::default(), AtomicBool::new(false));
    std::thread::scope(|scope| {
        scope.spawn(|| {
            let begun = Instant::now();
            while !done.load(Ordering::Relaxed) && begun.elapsed() < Duration::from_secs(60) {
                std::thread::sleep(Duration::from_millis(50));
            }
            cancel.cancel();
        });
        let result = target.build(&Options::default(), &cancel);
        done.store(true, Ordering::Relaxed);
        result.unwrap()
    })
}

fn group(folder: &Folder) -> i32 {
    std::fs::read_to_string(folder.path("group")).unwrap().trim().parse().unwrap()
}

fn is_gone(group: i32) -> bool {
    let begun = Instant::now();
    while unsafe { libc::kill(-group, 0) } == 0 {
        if begun.elapsed() > Duration::from_secs(2) {
            unsafe { libc::kill(-group, libc::SIGKILL) };
            return false;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    true
}

fn group_rc(folder: &Folder, more: &str) -> String {
    format!("open(my $f, '>', '{}'); print $f getpgrp(); close $f;\n{more}\n", folder.path("group").display())
}

#[test]
fn rc_of_the_user_is_not_read() {
    if std::env::var_os("UNDERLEAF_APART").is_some() {
        let base = PathBuf::from(std::env::var_os("UNDERLEAF_BASE").unwrap());
        for name in ["home/p", "link/p", "home/q/r"] {
            assert!(run(&paper(&base.join(name).join("main.tex")).within(&base.join("cache"))).ok, "{name}");
        }
        assert_eq!(find_root(&base.join("home/other/notes.tex"), None), None);
        assert_eq!(find_root(&base.join("link/other/notes.tex"), None), None);
        return;
    }
    let folder = Folder::with(&[
        ("home/main.tex", PLAIN),
        ("home/other/notes.tex", "x"),
        ("home/p/main.tex", PLAIN),
        ("home/p/latexmkrc", "system('latexmk -pdf main.tex');\n"),
        ("home/q/r/main.tex", PLAIN),
    ]);
    std::os::unix::fs::symlink(folder.path("home"), folder.path("link")).unwrap();
    let marker = format!("open(my $f, '>', '{}'); close $f;\n", folder.path("marker").display());
    folder.write("home/.latexmkrc", &marker);
    folder.write("xdg/latexmk/latexmkrc", &marker);
    let (base, link) = (folder.path(""), folder.path("link"));
    for xdg in ["xdg", "none"] {
        let xdg = folder.path(xdg);
        let vars = [("UNDERLEAF_BASE", base.as_path()), ("HOME", &link), ("XDG_CONFIG_HOME", &xdg)];
        assert!(apart("rc_of_the_user_is_not_read", &vars, &[]));
        assert!(!folder.path("marker").exists(), "{}", xdg.display());
    }
}

#[test]
fn rc_of_the_paper_opens_no_viewer() {
    let folder = Folder::new();
    let mark = format!("touch {}", folder.path("marker").display());
    let rc = format!(
        "$preview_continuous_mode = $preview_mode = $printout_mode = 1;\n$out_dir = $aux_dir = 'here';\n$pdf_update_method = 0;\n$pdf_previewer = $lpr = $lpr_pdf = $lpr_dvi = '{mark}';\n"
    );
    folder.write("a/.git/HEAD", "");
    folder.write("a/latexmkrc", &rc);
    folder.write("a/p/main.tex", PLAIN);
    folder.write("b/latexmkrc", &format!("{rc}system('latexmk -pdf other.tex');\n"));
    folder.write("b/main.tex", PLAIN);
    folder.write("b/other.tex", PLAIN);
    for name in ["a", "b"] {
        let root = if name == "a" { "a/p/main.tex" } else { "b/main.tex" };
        assert!(within_a_minute(&folder.target(root)).ok, "{name}");
        assert!(!folder.path("marker").exists(), "{name}");
    }
}

#[test]
fn rc_of_the_repository_is_read() {
    let folder = Folder::with(&[
        ("a/.git/HEAD", ""),
        ("a/latexmkrc", "$pdf_mode = 4;\n"),
        ("a/p/main.tex", "\\documentclass{article}\n\\begin{document}\n\\directlua{tex.print(1)}\n\\end{document}\n"),
    ]);
    assert!(run(&folder.target("a/p/main.tex")).ok);
}

#[test]
fn cache_is_never_relative() {
    if std::env::var_os("UNDERLEAF_APART").is_some() {
        let base = PathBuf::from(std::env::var_os("UNDERLEAF_BASE").unwrap());
        let target = paper(&base.join("p/main.tex"));
        assert!(target.folder().is_absolute(), "{:?}", target.folder());
        return;
    }
    let folder = Folder::with(&[("p/main.tex", PLAIN), ("a.pdf", "1")]);
    let base = folder.path("");
    let (empty, home) = (Path::new(""), folder.path("home"));
    for (cache, home) in [(empty, home.as_path()), (Path::new("p"), &home), (empty, empty), (empty, Path::new("p"))] {
        let vars = [("UNDERLEAF_BASE", base.as_path()), ("UNDERLEAF_CACHE", cache), ("HOME", home)];
        assert!(apart("cache_is_never_relative", &vars, &[]), "{cache:?} {home:?}");
    }
    let vars = [("UNDERLEAF_BASE", base.as_path())];
    assert!(apart("cache_is_never_relative", &vars, &["HOME", "UNDERLEAF_CACHE"]));

    let target = paper(&folder.path("p/main.tex")).within(Path::new("relative-cache"));
    let result = target.build(&Options::default(), &Cancel::default());
    let made = Path::new("relative-cache").exists();
    let _ = std::fs::remove_dir_all("relative-cache");
    assert!(matches!(result, Err(Error::Io(_))) && !made);
}

#[test]
fn no_process_outlives_a_build() {
    let folder = Folder::with(&[("p/main.tex", PLAIN)]);
    folder.write("p/latexmkrc", &group_rc(&folder, "system('sleep 300 &');"));
    assert!(run(&folder.target("p/main.tex")).ok);
    assert!(is_gone(group(&folder)));

    let folder = Folder::with(&[("p/main.tex", PLAIN)]);
    folder.write("p/latexmkrc", &group_rc(&folder, "$SIG{TERM} = 'IGNORE'; $pdflatex = 'sleep 300; true %O %S';"));
    let cancel = Cancel::default();
    std::thread::scope(|scope| {
        let running = scope.spawn(|| folder.target("p/main.tex").build(&Options::default(), &cancel));
        while !folder.path("group").exists() {
            std::thread::sleep(Duration::from_millis(20));
        }
        std::thread::sleep(Duration::from_millis(300));
        cancel.cancel();
        assert!(matches!(running.join().unwrap(), Err(Error::Cancelled)));
    });
    assert!(is_gone(group(&folder)));
}

#[test]
fn a_build_that_hangs_is_stopped() {
    let folder = Folder::with(&[("p/main.tex", PLAIN)]);
    folder.write("p/latexmkrc", &group_rc(&folder, "$pdflatex = 'sleep 300; true %O %S';"));
    let target = folder.target("p/main.tex");
    let begun = Instant::now();
    let limit = Duration::from_secs(3);
    let outcome = super::run::build_within(&target, &Options::default(), &Cancel::default(), limit).unwrap();
    assert!(begun.elapsed() < Duration::from_secs(8), "{:?}", begun.elapsed());
    assert!(!outcome.ok && outcome.pdf.is_none() && outcome.log.is_file(), "{outcome:?}");
    assert!(is_gone(group(&folder)));
    assert!(!target.building());
    assert!(!target.stale());
    folder.write("p/latexmkrc", "");
    assert!(run(&target).ok);
}

#[test]
fn a_copy_of_the_lock_does_not_outlive_a_build() {
    let folder = Folder::with(&[("p/main.tex", PLAIN)]);
    let target = folder.target("p/main.tex");
    std::fs::create_dir_all(target.folder()).unwrap();
    let held = super::run::lock(&target, &Cancel::default()).unwrap();
    let copy = held.0.try_clone().unwrap();
    assert!(target.building());
    drop(held);
    assert!(!target.building());
    drop(copy);
}

#[test]
fn nothing_is_started_after_a_cancel() {
    let folder = Folder::new();
    let cancel = Cancel::default();
    cancel.cancel();
    let mut command = std::process::Command::new("/usr/bin/touch");
    command.arg(folder.path("marker"));
    let result = super::run::supervise(command, &cancel, Instant::now() + Duration::from_secs(5), None);
    assert!(matches!(result, Err(Error::Cancelled)));
    assert!(!folder.path("marker").exists());
}

#[test]
fn nothing_is_deleted_in_the_folder_of_a_paper() {
    let folder = Folder::with(&[
        ("p/main.tex", "\\documentclass{article}\n\\begin{document}\n\\input{made}\n\\end{document}\n"),
        ("p/latexmkrc", NEEDS_ITS_FOLDER),
    ]);
    let target = folder.target("p/main.tex");
    assert!(run(&target).in_place);
    folder.write("p/main.toc", "mine");
    folder.write("p/main.thm", "mine");
    for text in ["\\nope", "\\input{absent}", "x"] {
        folder.write("p/main.aux", "\\relax\n\\newlabel{a}{{1}{1}{\n");
        folder.write("p/main.tex", &format!("\\documentclass{{article}}\n\\begin{{document}}\n\\input{{made}}{text}\n\\end{{document}}\n"));
        let before = folder.listing("p");
        let outcome = run(&target);
        assert!(outcome.in_place);
        assert_eq!(outcome.ok, text == "x", "{outcome:?}");
        let after = folder.listing("p");
        assert!(before.iter().filter(|path| !path.ends_with("main.synctex.gz")).all(|path| after.contains(path)), "{before:?} {after:?}");
        assert_eq!(std::fs::read(folder.path("p/main.toc")).unwrap(), b"mine");
        assert_eq!(std::fs::read(folder.path("p/main.thm")).unwrap(), b"mine");
    }
}

#[test]
fn a_fault_in_an_included_file_is_put_there() {
    let main = "\\documentclass{article}\n\\usepackage{amsmath}\n\n\\begin{document}\n\\input{child}\n\\end{document}\n";
    let figure = "\\documentclass{article}\n\\begin{document}\n\\begin{center}\n\\input{child}\n\\end{center}\n\\end{document}\n";
    let cases = [
        (main, "a\n\\begin{itemize}\n\\item b\n", 2, "\\begin{itemize}"),
        (main, "a\n{b} c\n{\\bf d\ne\n", 3, "{"),
        (main, "a\n\\end{itemize}\nb\n", 2, "\\end{itemize}"),
        (figure, "a\n\\begin{itemize}\n\\item b\n", 2, "\\begin{itemize}"),
    ];
    let mut wrong = Vec::new();
    for (main, child, line, token) in cases {
        let folder = Folder::with(&[("p/main.tex", main), ("p/child.tex", child)]);
        let outcome = run(&folder.target("p/main.tex"));
        let right = |finding: &Finding| {
            finding.file == folder.path("p/child.tex") && finding.line == line && finding.kind == Kind::Unbalanced
        };
        let named = outcome.findings.iter().any(|finding| right(finding) && marked(finding) == token);
        if !named || !outcome.findings.first().is_some_and(right) {
            wrong.push(format!("{line}: {:?}", outcome.findings));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn an_undefined_reference_is_not_hidden() {
    let text = "\\documentclass{article}
\\usepackage{comment}
\\newcommand{\\axis}[1][]{}\\newenvironment{algorithm}[1][]{}{}
\\begin{document}
\\ref{x} \\ref{dup} \\label{dup} \\ref{lst} \\label
{far} \\ref{far}
\\axis[xlabel={x}, ylabel=x] %\\label{x}
\\begin{comment}
\\label{x}
\\end{comment}
\\begin{verbatim}
\\label{x}
\\end{verbatim}
\\iffalse \\ifnum1=1 \\fi \\label{x} \\fi
\\verb|\\label{x}|
\\begin{algorithm}[caption={c},
  label=lst]
a
\\end{algorithm}
\\nope
\\end{document}
\\label{x}
";
    let folder = Folder::with(&[("p/main.tex", text)]);
    let outcome = run(&folder.target("p/main.tex"));
    assert_eq!(brief(&outcome), [("main.tex".into(), 20, Kind::Error), ("main.tex".into(), 5, Kind::Reference)]);
    assert_eq!(marked(&outcome.findings[1]), "x");
}

#[test]
fn a_label_defined_twice_on_a_line_with_its_reference() {
    let text = "\\documentclass{article}\n\\begin{document}\n\\ref{a} \\label{a}\n\n\\label{a}\n\\begin{verbatim}\n\\label{a}\n\\end{verbatim}\n\\end{document}\n";
    let folder = Folder::with(&[("p/main.tex", text)]);
    let outcome = run(&folder.target("p/main.tex"));
    assert_eq!(brief(&outcome), [("main.tex".into(), 3, Kind::Label), ("main.tex".into(), 5, Kind::Label)]);
}

#[test]
fn trial_in_place_reads_the_rc_above() {
    let folder = Folder::with(&[
        ("r/.git/HEAD", ""),
        ("r/latexmkrc", NEEDS_ITS_FOLDER),
        ("r/p/main.tex", "\\documentclass{article}\n\\begin{document}\n\\input{made}\n\\end{document}\n"),
    ]);
    let outcome = run(&folder.target("r/p/main.tex"));
    assert!(outcome.ok && outcome.in_place, "{outcome:?}");
}

#[test]
fn root_through_links() {
    let folder = Folder::with(&[
        ("p/article.tex", "\\documentclass{article}\\input{shared}"),
        ("p/other.tex", "\\documentclass{article}\\input{shared}\\input{alias/a}"),
        ("p/shared.tex", "x"),
        ("p/sections/a.tex", "a"),
        ("p/sections/b.tex", "b"),
    ]);
    std::os::unix::fs::symlink(folder.path("p"), folder.path("link")).unwrap();
    std::os::unix::fs::symlink("sections", folder.path("p/alias")).unwrap();
    assert_eq!(folder.shown("p/shared.tex", Some("link/other.tex")).unwrap(), "p/other.tex");
    assert_eq!(folder.shown("link/shared.tex", Some("p/other.tex")).unwrap(), "link/other.tex");
    assert_eq!(folder.root("p/sections/a.tex").unwrap(), "p/other.tex");
    assert_eq!(folder.root("link/sections/a.tex").unwrap(), "link/other.tex");
    assert_eq!(folder.shown("p/sections/b.tex", Some("link/other.tex")).unwrap(), "p/other.tex");
    assert_eq!(folder.shown("p", Some("link/other.tex")).unwrap(), "p/other.tex");
}

#[test]
fn generated_files_are_not_sources_in_place() {
    let folder = Folder::with(&[("p/main.tex", PLAIN), ("p/main.aux", "\\relax\n\\nope\n"), ("p/extra.tex", "a\n\\nope\n")]);
    let place = |sources: &[&str]| super::log::Place {
        root: folder.path("p/main.tex"),
        folder: folder.path("p"),
        real_folder: folder.path("p"),
        work: folder.path("p"),
        sources: sources.iter().map(|name| folder.path(name)).collect(),
        wrapper: None,
        passed: false,
    };
    let log = |name: &str| format!("{}:2: Undefined control sequence.\nl.2 \\nope\n", folder.path(name).display());
    let place = place(&["p/main.tex", "p/main.aux"]);
    let found = |name: &str| super::log::read_log(&log(name), &place).findings[0].file.clone();
    assert_eq!(found("p/main.aux"), folder.path("p/main.tex"));
    assert_eq!(found("p/extra.tex"), folder.path("p/extra.tex"));
}

#[test]
fn a_group_entered_at_line_zero_is_skipped() {
    let folder = Folder::with(&[("p/main.tex", PLAIN)]);
    let place = super::log::Place {
        root: folder.path("p/main.tex"),
        folder: folder.path("p"),
        real_folder: folder.path("p"),
        work: folder.path("p/work"),
        sources: vec![folder.path("p/main.tex")],
        wrapper: None,
        passed: false,
    };
    let log = "(\\end occurred inside a group at level 1)\n\n### simple group (level 1) entered at line 0 ({)\n";
    assert!(super::log::read_log(log, &place).findings.is_empty());
}

#[test]
fn a_build_in_place_is_not_stale() {
    let folder = Folder::with(&[
        ("p/main.tex", "\\documentclass{article}\n\\begin{document}\n\\include{sub/a}\n\\end{document}\n"),
        ("p/sub/a.tex", "a\n"),
        ("p/latexmkrc", "$pdflatex = 'internal make %O %S';\nsub make { return 1 if ($aux_dir ne '.' && $aux_dir ne Cwd::getcwd() && $aux_dir ne ''); return system('pdflatex', @_); }\n"),
    ]);
    let target = folder.target("p/main.tex");
    let outcome = run(&target);
    assert!(outcome.ok && outcome.in_place, "{outcome:?}");
    assert!(folder.path("p/sub/a.aux").is_file());
    assert!(!target.stale());
}

#[test]
fn a_key_on_a_line_of_its_own_is_marked() {
    let folder = Folder::with(&[(
        "p/main.tex",
        "\\documentclass{article}\n\\begin{document}\ntide\n\\cite{moon,\n  tide}\n\\end{document}\n",
    )]);
    let outcome = run(&folder.target("p/main.tex"));
    assert_eq!(brief(&outcome), [("main.tex".into(), 4, Kind::Citation), ("main.tex".into(), 5, Kind::Citation)]);
    assert_eq!(outcome.findings.iter().map(marked).collect::<Vec<_>>(), ["moon", "tide"]);
}

#[test]
fn figure_of_a_paper_on_one_line() {
    let folder = Folder::with(&[
        ("p/main.tex", "\\documentclass{article}\\usepackage{tikz}\\begin{document}\\input{figures/a}\\end{document}\n"),
        ("p/figures/a.tex", "\\begin{tikzpicture}\n\\draw (0,0) -- (1,1);\n\\end{tikzpicture}\n"),
    ]);
    let target = figure(&folder.path("p/figures/a.tex"), &folder.path("p/main.tex")).unwrap();
    let outcome = run(&target.within(&folder.path("cache")));
    assert!(outcome.ok && outcome.findings.is_empty(), "{outcome:?}");
}

#[test]
fn the_text_of_a_build_is_kept_with_its_synctex() {
    let folder = Folder::testdoc("paper");
    let target = folder.target("paper/main.tex");
    let main = folder.path("paper/main.tex");
    let built = std::fs::read(&main).unwrap();
    let synctex = run(&target).synctex.unwrap();
    let kept = Kept::of(&synctex).unwrap();
    folder.write("paper/main.tex", &format!("%\n{}", String::from_utf8_lossy(&built)));
    assert_eq!(kept.read(&main), Some(built));
    assert!(kept.read(&folder.path("paper/refs.bib")).is_some());
    assert!(kept.read(&folder.path("paper/main.aux")).is_some());
    let edited = std::fs::read(&main).unwrap();
    assert_eq!(run(&target).synctex, Some(synctex.clone()));
    assert_eq!(Kept::of(&synctex).unwrap().read(&main), Some(edited));
    assert_eq!(std::fs::read_dir(synctex.with_file_name("main.sources")).unwrap().count(), 1);
    let file = std::fs::File::options().write(true).open(&synctex).unwrap();
    file.set_modified(std::time::UNIX_EPOCH + Duration::from_secs(1)).unwrap();
    assert!(Kept::of(&synctex).is_none());
}

#[test]
fn private_papers() {
    let Some(papers) = std::env::var_os("UNDERLEAF_PAPERS").map(PathBuf::from) else { return };
    let folder = Folder::new();
    copy(&papers, &folder.path("papers"));
    let mut roots = Vec::new();
    for entry in std::fs::read_dir(folder.path("papers")).unwrap().flatten().filter(|entry| entry.path().is_dir()) {
        for file in std::fs::read_dir(entry.path()).unwrap().flatten() {
            let path = file.path();
            if path.extension().is_some_and(|extension| extension == "tex") && find_root(&path, None).as_ref() == Some(&path) {
                roots.push(path);
            }
        }
    }
    roots.sort();
    let mut failed = false;
    for root in roots {
        let target = paper(&root).within(&folder.path("cache"));
        let name = root.strip_prefix(folder.path("papers")).unwrap().display().to_string();
        let before = folder.listing("papers");
        let first = run(&target);
        println!("{name} ok={} in_place={} {:.1}s", first.ok, first.in_place, first.seconds);
        for finding in &first.findings {
            println!("  {}:{}:{}-{} {:?} {} [{}]", finding.file.file_name().unwrap().display(), finding.line, finding.start, finding.end, finding.kind, finding.message, marked(finding));
        }
        let idle = run(&target);
        let text = std::fs::read_to_string(&root).unwrap();
        std::fs::write(&root, text.replacen("\\end{document}", "underleaf\n\\end{document}", 1)).unwrap();
        assert!(target.stale());
        let changed = run(&target);
        println!("  idle {:.1}s, one change {:.1}s, stale {}", idle.seconds, changed.seconds, target.stale());
        let same = folder.listing("papers") == before;
        println!("  folder unchanged {same}");
        failed |= !changed.ok || !same;
        for path in before.iter().filter(|path| path.starts_with(root.parent().unwrap())) {
            if find_root(path, None).as_ref() != Some(&root) {
                continue;
            }
            let Some(target) = figure(path, &root) else { continue };
            let outcome = run(&target.within(&folder.path("cache")));
            println!("  figure {} ok={} {:.1}s {:?}", path.file_name().unwrap().display(), outcome.ok, outcome.seconds, outcome.findings);
            if let (Some(to), Some(pdf)) = (std::env::var_os("UNDERLEAF_FIGURES"), &outcome.pdf) {
                std::fs::create_dir_all(&to).unwrap();
                std::fs::copy(pdf, Path::new(&to).join(pdf.file_name().unwrap())).unwrap();
            }
            failed |= !outcome.ok || folder.listing("papers") != before;
        }
    }
    assert!(!failed);
}

fn read_log(folder: &Folder, log: &str) -> super::log::Report {
    let place = super::log::Place {
        root: folder.path("p/main.tex"),
        folder: folder.path("p"),
        real_folder: folder.path("p"),
        work: folder.path("p/work"),
        sources: vec![folder.path("p/main.tex")],
        wrapper: None,
        passed: false,
    };
    super::log::read_log(log, &place)
}

#[test]
fn a_fatal_error_of_pdftex_is_read() {
    let folder = Folder::with(&[(
        "p/main.tex",
        "\\documentclass{article}\n\\usepackage{graphicx}\n\\begin{document}\nhello\n\n\\includegraphics{figs/plot}\n\\end{document}\n",
    )]);
    let log = "!pdfTeX error: pdflatex (file ./figs/plot.pdf): xpdf: reading PDF image failed\n ==> Fatal error occurred, no output PDF file produced!\n";
    let report = read_log(&folder, log);
    assert_eq!(report.errors, 1);
    assert_eq!(report.findings.len(), 1);
    assert_eq!((report.findings[0].line, marked(&report.findings[0]).as_str()), (6, "figs/plot"));
}

#[test]
fn a_paper_that_never_settles_is_shown() {
    let folder = Folder::with(&[("p/main.tex", PLAIN)]);
    let target = folder.target("p/main.tex");
    let good = run(&target);
    let bytes = std::fs::read(good.pdf.as_ref().unwrap()).unwrap();
    folder.write(
        "p/main.tex",
        "\\documentclass{article}\\makeatletter\\providecommand\\n{0}\\AtEndDocument{\\immediate\\write\\@auxout{\\gdef\\string\\n{\\the\\numexpr\\n+1\\relax}}}\\begin{document}\\n\\end{document}\n",
    );
    let outcome = run(&target);
    assert!(outcome.ok && outcome.findings.is_empty(), "{outcome:?}");
    assert_ne!(std::fs::read(outcome.pdf.as_ref().unwrap()).unwrap(), bytes);
}

#[test]
fn a_build_reaches_no_network() {
    let folder = Folder::with(&[("p/main.tex", PLAIN)]);
    let network = folder.path("network");
    folder.write(
        "p/latexmkrc",
        &format!(
            "use IO::Socket::INET;\nmy $s = IO::Socket::INET->new(PeerAddr => '127.0.0.1:1', Proto => 'tcp');\nmy $r = ($s || !$!{{EPERM}}) ? 'reached' : 'denied';\nopen(my $f, '>', '{}'); print $f $r; close $f;\n",
            network.display()
        ),
    );
    assert!(run(&folder.target("p/main.tex")).ok);
    assert_eq!(std::fs::read_to_string(network).unwrap(), "denied");
}

#[test]
fn a_build_of_a_killed_process_is_stopped() {
    if std::env::var_os("UNDERLEAF_APART").is_some() {
        let base = PathBuf::from(std::env::var_os("UNDERLEAF_BASE").unwrap());
        let _ = run(&paper(&base.join("p/main.tex")).within(&base.join("cache")));
        return;
    }
    let folder = Folder::with(&[("p/main.tex", PLAIN), ("p/latexmkrc", "$pdflatex = 'sleep 300; true %O %S';\n")]);
    let mut child = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "build::tests::a_build_of_a_killed_process_is_stopped", "--nocapture"])
        .env("UNDERLEAF_APART", "1")
        .env("UNDERLEAF_BASE", folder.path(""))
        .spawn()
        .unwrap();
    let (target, pid) = (folder.target("p/main.tex"), child.id() as i32);
    let spawned = || -> Option<i32> {
        let text = std::fs::read_to_string(target.folder().join("lock")).ok()?;
        let ids: Vec<i32> = text.split_whitespace().filter_map(|id| id.parse().ok()).collect();
        let &[parent, group] = ids.as_slice() else { return None };
        (parent == pid).then_some(group)
    };
    let group = loop {
        if let Some(group) = spawned() {
            break group;
        }
        assert!(child.try_wait().unwrap().is_none(), "the build ended before latexmk was started");
        std::thread::sleep(Duration::from_millis(20));
    };
    child.kill().unwrap();
    child.wait().unwrap();
    assert!(target.building());
    folder.write("p/latexmkrc", "");
    assert!(run(&target).ok);
    assert!(is_gone(group));
}

#[test]
fn unclosed_groups_are_read_in_linear_time() {
    let body = "\\begin[a \n".repeat(100_000);
    let folder = Folder::with(&[("p/main.tex", &format!("\\documentclass{{article}}\n\\begin{{document}}\n{body}\\end{{document}}\n"))]);
    let path = folder.path("p");
    let (send, receive) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = send.send(find_root(&path, None));
    });
    let root = receive.recv_timeout(Duration::from_secs(20)).expect("the root was not found within 20 s");
    assert_eq!(root, Some(folder.path("p/main.tex")));
}

#[test]
fn a_missing_file_above_the_folder_is_marked() {
    let folder = Folder::with(&[(
        "p/main.tex",
        "\\documentclass{article}\n\\usepackage{graphicx}\n\\begin{document}\nA sentence.\n\\includegraphics{../figs/plot}\n\\end{document}\n",
    )]);
    let log = format!(
        "{}:5: LaTeX Error: File `../figs/plot' not found.\nl.5 \\includegraphics{{../figs/plot}}\n",
        folder.path("p/main.tex").display()
    );
    let report = read_log(&folder, &log);
    assert_eq!((report.findings[0].line, marked(&report.findings[0]).as_str()), (5, "../figs/plot"));
}

#[test]
fn an_undefined_hyper_reference_is_marked() {
    let folder = Folder::with(&[(
        "p/main.tex",
        "\\documentclass{article}\n\\usepackage{hyperref}\n\\begin{document}\nSee \\hyperref[sec:x]{there}.\n\\end{document}\n",
    )]);
    let report = read_log(&folder, "LaTeX Warning: Hyper reference `sec:x' on page 1 undefined on input line 4.\n");
    let found: Vec<_> = report.findings.iter().map(|finding| (finding.line, finding.kind, marked(finding))).collect();
    assert_eq!(found, [(4, Kind::Reference, "sec:x".to_string())]);
}

#[test]
fn a_key_read_again_from_a_list_is_not_put_on_the_first_line() {
    let folder = Folder::with(&[(
        "p/main.tex",
        "\\documentclass{article}\n\\begin{document}\n\\listoffigures\n\\begin{figure}\n\\caption{See \\cite{x}}\n\\end{figure}\n\\end{document}\n",
    )]);
    let log = "LaTeX Warning: Citation `x' on page 1 undefined on input line 3.\nLaTeX Warning: Citation `x' on page 1 undefined on input line 5.\n";
    let found: Vec<_> = read_log(&folder, log).findings.iter().map(|finding| (finding.line, finding.kind)).collect();
    assert_eq!(found, [(5, Kind::Citation)]);
}

#[test]
fn only_an_error_of_a_file_read_again_is_swept() {
    let folder = Folder::with(&[("p/main.tex", "\\documentclass{article}\n\\AtBeginDocument{\\nope}\n\\begin{document}\na\n\\end{document}\n")]);
    let main = folder.path("p/main.tex");
    let main = main.display();
    let hook = format!(
        "(./main.aux)\n\\openout1 = `main.aux'.\n\nLaTeX Font Info: one\nLaTeX Font Info: two\nLaTeX Font Info: three\n\n{main}:3: Undefined control sequence.\n\\__hook_toplevel begindocument ->\\nope \n\nl.3 \\begin{{document}}\n"
    );
    let stale = format!(
        ") (./main.aux)\nRunaway argument?\n{{{{1}}{{1}}{{ \n{main}:3: File ended while scanning use of \\@newl@bel.\n<inserted text> \n\\par \nl.3 \\begin{{document}}\n"
    );
    assert!(!read_log(&folder, &hook).generated);
    assert!(read_log(&folder, &stale).generated);
}

#[test]
fn a_root_named_copy_keeps_its_transcript() {
    let folder = Folder::with(&[("p/copy.tex", PLAIN), ("p/latexmkrc", "$pdflatex = 'false';\n")]);
    let outcome = run(&folder.target("p/copy.tex"));
    assert!(!outcome.ok && outcome.log.is_file(), "{outcome:?}");
}

#[test]
fn a_figure_beside_a_paper_built_in_place_is_a_source() {
    let folder = Folder::with(&[
        ("f/diagram.tex", PLAIN),
        ("p/main.tex", "\\documentclass{article}\n\\usepackage{graphicx}\n\\begin{document}\n\\input{made}\\includegraphics{diagram.pdf}\n\\end{document}\n"),
        ("p/latexmkrc", NEEDS_ITS_FOLDER),
    ]);
    let figure = run(&folder.target("f/diagram.tex")).pdf.unwrap();
    std::fs::copy(&figure, folder.path("p/diagram.pdf")).unwrap();
    let target = folder.target("p/main.tex");
    assert!(run(&target).in_place);
    let outcome = run(&target);
    assert!(outcome.ok && outcome.in_place, "{outcome:?}");
    assert!(!target.stale());
    let mut bytes = std::fs::read(&figure).unwrap();
    bytes.push(b'\n');
    std::fs::write(folder.path("p/diagram.pdf"), bytes).unwrap();
    assert!(target.stale());
}

#[test]
fn no_space_before_the_full_stop_of_a_message() {
    let folder = Folder::with(&[("p/main.tex", PLAIN)]);
    let report = read_log(&folder, "! File ended while scanning use of \\textbf .\n");
    assert_eq!(report.findings[0].message, "File ended while scanning use of \\textbf.");
}

#[test]
fn a_label_twice_in_a_run_that_wrote_nothing_is_dropped() {
    let folder = Folder::with(&[("p/main.tex", "\\documentclass{article}\n\\begin{document}\n\\section{A}\\label{a}\n\\end{document}\n")]);
    let warning = "LaTeX Warning: Label `a' multiply defined.\n";
    assert!(read_log(&folder, warning).findings.is_empty());
    let written = format!("{warning}Output written on main.pdf (1 page, 1000 bytes).\n");
    assert_eq!(read_log(&folder, &written).findings.len(), 1);
}

#[test]
fn a_missing_program_is_put_on_the_first_line() {
    let folder = Folder::with(&[
        ("p/main.tex", "\\documentclass{article}\n\\begin{document}\n\\cite{a}\n\\bibliographystyle{plain}\n\\bibliography{refs}\n\\end{document}\n"),
        ("p/refs.bib", "@misc{a,\n title = {A}\n}\n"),
        ("p/latexmkrc", "$bibtex = 'nobibtex %O %S';\n"),
    ]);
    let outcome = run(&folder.target("p/main.tex"));
    assert!(!outcome.ok);
    assert_eq!(brief(&outcome), [("main.tex".into(), 1, Kind::Error)]);
    assert!(outcome.findings[0].message.contains("nobibtex"), "{outcome:?}");
}

fn paragraphs(count: usize) -> String {
    let words = ["tide", "moon", "shelf", "basin", "wave", "phase", "gauge", "coast", "swell", "orbit", "flood", "ebb"];
    let mut out = String::new();
    for at in 0..count {
        if at % 6 == 0 {
            out.push_str(&format!("\\section{{Part {at}}}\n"));
        }
        for line in 0..7 {
            let text: Vec<&str> = (0..14).map(|word| words[(at * 7 + line * 3 + word * 5) % words.len()]).collect();
            out.push_str(&format!("Mark{at}x{line} {}.\n", text.join(" ")));
        }
        out.push('\n');
    }
    out
}

fn long_paper(count: usize) -> String {
    format!("\\documentclass{{article}}\n\\usepackage{{natbib}}\n\\begin{{document}}\n{}\\end{{document}}\n", paragraphs(count))
}

fn texts(pdf: &Path) -> Vec<String> {
    let document = crate::pdf::Document::open(pdf).unwrap();
    (0..document.page_count())
        .map(|page| document.text(page).wait().unwrap().glyphs.iter().map(|glyph| glyph.text.as_str()).collect())
        .collect()
}

fn swap(folder: &Folder, name: &str, from: &str, to: &str) {
    let text = std::fs::read_to_string(folder.path(name)).unwrap();
    assert!(text.contains(from), "{from}");
    folder.write(name, &text.replacen(from, to, 1));
}

fn ready(target: &Target) -> Standby {
    let mut standby = target.standby(&Options::default()).expect("standby");
    standby.ready();
    standby
}

fn same_as_exact(target: &Target, glimpse: &Glimpse, word: &str) {
    let fast = texts(&glimpse.pdf);
    let exact = run(target);
    assert!(exact.ok);
    let exact = texts(exact.pdf.as_ref().unwrap());
    assert!(glimpse.pages >= 1 && glimpse.pages <= exact.len() && glimpse.pages <= fast.len(), "{} {} {}", glimpse.pages, exact.len(), fast.len());
    assert_eq!(fast[..glimpse.pages], exact[..glimpse.pages]);
    let page = exact.iter().position(|text| text.replace(['-', '\u{2010}'], "").contains(word)).unwrap();
    assert!(page < glimpse.pages, "{word} on page {} of {}", page + 1, glimpse.pages);
    let synctex = std::fs::read_to_string(glimpse.synctex.as_ref().unwrap()).unwrap();
    let inputs: Vec<&str> = synctex.lines().filter(|line| line.starts_with("Input:")).collect();
    assert!(inputs.iter().all(|line| !line.contains("/feed/")), "{inputs:?}");
    assert!(inputs.iter().any(|line| line.ends_with(&*target.root.to_string_lossy())), "{inputs:?}");
    let kept = super::Kept::of(glimpse.synctex.as_ref().unwrap()).unwrap();
    let root = std::fs::canonicalize(&target.root).unwrap();
    assert_eq!(kept.read(&root).unwrap(), std::fs::read(&root).unwrap());
}

#[test]
fn glimpse_after_an_edit_in_the_root() {
    let folder = Folder::with(&[("p/main.tex", &long_paper(40))]);
    let target = folder.target("p/main.tex");
    let pages = texts(run(&target).pdf.as_ref().unwrap()).len();
    assert!(pages >= 8, "{pages}");
    let standby = ready(&target);
    swap(&folder, "p/main.tex", "Mark12x3", "Zebra");
    let glimpse = standby.glimpse(&[folder.path("p/main.tex")], &Cancel::default()).expect("glimpse");
    assert!(glimpse.pages < pages, "{} of {pages}", glimpse.pages);
    same_as_exact(&target, &glimpse, "Zebra");

    let standby = ready(&target);
    assert!(standby.point() > 3);
    swap(&folder, "p/main.tex", "Mark12x5", "Yak");
    let glimpse = standby.glimpse(&[folder.path("p/main.tex")], &Cancel::default()).expect("warm glimpse");
    assert!(glimpse.pages < pages);
    same_as_exact(&target, &glimpse, "Yak");

    let standby = ready(&target);
    swap(&folder, "p/main.tex", "Mark2x1", "Quail");
    let glimpse = standby.glimpse(&[folder.path("p/main.tex")], &Cancel::default()).expect("cold glimpse");
    same_as_exact(&target, &glimpse, "Quail");
}

fn listing(from: &Path, out: &mut Vec<(PathBuf, std::time::SystemTime)>) {
    for entry in std::fs::read_dir(from).unwrap().flatten() {
        if entry.file_type().unwrap().is_dir() {
            listing(&entry.path(), out);
        } else {
            out.push((entry.path(), entry.metadata().unwrap().modified().unwrap()));
        }
    }
    out.sort();
}

#[test]
fn glimpse_of_texts_not_yet_saved() {
    let folder = Folder::testdoc("paper");
    let target = folder.target("paper/main.tex");
    assert!(run(&target).ok);
    let mut before = Vec::new();
    listing(&folder.path("paper"), &mut before);
    let child = "paper/sections/harmonics.tex";
    let word = |name: &str| {
        let text = std::fs::read_to_string(folder.path(name)).unwrap();
        text.split_whitespace().find(|word| word.len() > 7 && word.chars().all(|c| c.is_ascii_lowercase())).unwrap().to_string()
    };
    let (first, last) = (word(child), word("paper/sections/observations.tex"));
    let edits = [
        (child, first.as_str(), "Zebu"),
        (child, "Zebu", "Yakko"),
        ("paper/main.tex", "We present", "Quokka We present"),
        ("paper/sections/observations.tex", last.as_str(), "Wombat"),
    ];
    for (name, from, to) in edits {
        let standby = ready(&target);
        let unsaved = std::fs::read_to_string(folder.path(name)).unwrap().replacen(from, to, 1);
        let glimpse = standby.glimpse_of(&[(folder.path(name), unsaved.clone())], &Cancel::default()).expect(to);
        assert!(glimpse.texts.iter().any(|(path, text)| *path == source::real(&folder.path(name)) && *text == unsaved));
        let mut after = Vec::new();
        listing(&folder.path("paper"), &mut after);
        assert_eq!(after, before);
        folder.write(name, &unsaved);
        same_as_exact(&target, &glimpse, to.split(' ').next().unwrap());
        before.clear();
        listing(&folder.path("paper"), &mut before);
    }
    let standby = ready(&target);
    let nested = folder.path("paper/figures/diagram.tex");
    let text = std::fs::read_to_string(&nested).unwrap() + "%\n";
    assert_eq!(standby.glimpse_of(&[(nested, text)], &Cancel::default()), None);
}

#[test]
fn a_standby_parks_on_texts_not_yet_saved() {
    let folder = Folder::testdoc("paper");
    let target = folder.target("paper/main.tex");
    assert!(run(&target).ok);
    let mut before = Vec::new();
    listing(&folder.path("paper"), &mut before);
    let child = folder.path("paper/sections/harmonics.tex");
    let other = folder.path("paper/sections/observations.tex");
    let text = std::fs::read_to_string(&child).unwrap();
    let word = text.split_whitespace().find(|word| word.len() > 7 && word.chars().all(|c| c.is_ascii_lowercase())).unwrap().to_string();
    let first = vec![(child.clone(), text.replacen(&word, "Zebu", 1))];
    ready(&target).glimpse_of(&first, &Cancel::default()).expect("first");
    let mut standby = target.standby_of(&Options::default(), &first).expect("standby");
    standby.ready();
    let second = vec![(child.clone(), first[0].1.replacen("Separating", "Yakko Separating", 1))];
    standby.glimpse_of(&second, &Cancel::default()).expect("second");
    let mut standby = target.standby_of(&Options::default(), &second).expect("standby");
    standby.ready();
    assert!(standby.child() && standby.point() > 20, "{}", standby.point());
    let third = vec![(child.clone(), second[0].1.replacen("Yakko", "Quail", 1)), (other.clone(), std::fs::read_to_string(&other).unwrap() + "\nWombat\n")];
    super::fast::COLD.with(|cold| cold.set(false));
    let glimpse = standby.glimpse_of(&third, &Cancel::default()).expect("third");
    assert!(!super::fast::COLD.with(|cold| cold.get()));
    let mut after = Vec::new();
    listing(&folder.path("paper"), &mut after);
    assert_eq!(after, before);
    for (path, text) in &third {
        std::fs::write(path, text).unwrap();
    }
    same_as_exact(&target, &glimpse, "Quail");
    let nested = vec![(folder.path("paper/figures/diagram.tex"), "%\n".to_string())];
    assert!(target.standby_of(&Options::default(), &nested).is_none());
}

#[test]
fn glimpse_after_an_edit_in_a_child() {
    let folder = Folder::testdoc("paper");
    let target = folder.target("paper/main.tex");
    assert!(run(&target).ok);
    let child = "paper/sections/harmonics.tex";
    let text = std::fs::read_to_string(folder.path(child)).unwrap();
    let word = text.split_whitespace().find(|word| word.len() > 7 && word.chars().all(|c| c.is_ascii_lowercase())).unwrap().to_string();
    let standby = ready(&target);
    swap(&folder, child, &word, "Zebu");
    let glimpse = standby.glimpse(&[folder.path(child)], &Cancel::default()).expect("glimpse");
    same_as_exact(&target, &glimpse, "Zebu");

    let standby = ready(&target);
    assert!(standby.child());
    swap(&folder, child, "Zebu", "Yakko");
    let glimpse = standby.glimpse(&[folder.path(child)], &Cancel::default()).expect("warm glimpse");
    same_as_exact(&target, &glimpse, "Yakko");

    let standby = ready(&target);
    swap(&folder, "paper/main.tex", "We present", "\\nosuchtide We present");
    assert_eq!(standby.glimpse(&[folder.path("paper/main.tex")], &Cancel::default()), None);
}

#[test]
fn no_glimpse_after_a_change_the_fast_path_cannot_serve() {
    let macros = "\\newcommand\\who{Walrus}\n";
    let main = format!("\\documentclass{{article}}\n\\input{{macros}}\n\\begin{{document}}\n\\who\n\n{}\\end{{document}}\n", paragraphs(12));
    let folder = Folder::with(&[("p/main.tex", &main), ("p/macros.tex", macros)]);
    let target = folder.target("p/main.tex");
    assert!(run(&target).ok);
    let standby = ready(&target);
    std::thread::sleep(Duration::from_millis(20));
    folder.write("p/macros.tex", "\\newcommand\\who{Otter}\n");
    assert_eq!(standby.glimpse(&[folder.path("p/macros.tex")], &Cancel::default()), None);

    folder.write("p/macros.tex", macros);
    assert!(run(&target).ok);
    let standby = ready(&target);
    swap(&folder, "p/main.tex", "Mark5x2", "\\undefinedthing");
    assert_eq!(standby.glimpse(&[folder.path("p/main.tex")], &Cancel::default()), None);

    swap(&folder, "p/main.tex", "\\undefinedthing", "Mark5x2");
    assert!(run(&target).ok);
    let standby = ready(&target);
    swap(&folder, "p/main.tex", "\\documentclass{article}", "\\documentclass[12pt]{article}");
    assert_eq!(standby.glimpse(&[folder.path("p/main.tex")], &Cancel::default()), None);
}

#[test]
fn papers_the_fast_path_does_not_serve() {
    let folder = Folder::with(&[
        ("a/main.tex", &long_paper(3)),
        ("b/main.tex", "% !TEX program = lualatex\n\\documentclass{article}\n\\begin{document}\nx\n\\end{document}\n"),
        ("c/main.tex", "\\documentclass{article}\n\\begin{document}\n\\include{part}\n\\end{document}\n"),
        ("c/part.tex", "x\n"),
        ("d/main.tex", PLAIN),
        ("e/main.tex", &long_paper(3)),
        ("e/latexmkrc", "$ENV{'TEXINPUTS'} = './sty//:';\n"),
        ("f/main.tex", &long_paper(3)),
        ("f/latexmkrc", "ensure_path('TEXINPUTS', './sty//');\n"),
    ]);
    let a = folder.target("a/main.tex");
    assert!(a.standby(&Options::default()).is_none());
    assert!(run(&a).ok);
    for root in ["b/main.tex", "c/main.tex", "e/main.tex", "f/main.tex"] {
        let target = folder.target(root);
        assert!(run(&target).ok, "{root}");
        assert!(target.standby(&Options::default()).is_none(), "{root}");
    }
    folder.write("d/figures/plot.tex", "\\documentclass{standalone}\n\\begin{document}\nx\n\\end{document}\n");
    let figure = figure(&folder.path("d/figures/plot.tex"), &folder.path("d/main.tex")).unwrap().within(&folder.path("cache"));
    assert!(figure.build(&Options::default(), &Cancel::default()).unwrap().ok);
    assert!(figure.standby(&Options::default()).is_none());
}

#[test]
fn a_standby_leaves_no_engine_behind() {
    let folder = Folder::with(&[("p/main.tex", &long_paper(8))]);
    let target = folder.target("p/main.tex");
    assert!(run(&target).ok);
    let standby = ready(&target);
    assert!(!standby.stale());
    let group = standby.group();
    assert!(unsafe { libc::kill(-group, 0) } == 0);
    let listed = std::process::Command::new("/usr/bin/pgrep").arg("-f").arg(folder.path("cache")).output().unwrap();
    assert!(String::from_utf8_lossy(&listed.stdout).contains(&group.to_string()));
    drop(standby);
    assert!(is_gone(group));

    let standby = target.standby(&Options::default()).unwrap();
    let group = standby.group();
    let cancel = Cancel::default();
    cancel.cancel();
    swap(&folder, "p/main.tex", "Mark3x1", "Zebra");
    assert_eq!(standby.glimpse(&[], &cancel), None);
    assert!(is_gone(group));

    let standby = ready(&target);
    let group = standby.group();
    assert!(standby.glimpse(&[], &Cancel::default()).is_some());
    assert!(is_gone(group));
}

#[test]
fn a_standby_is_stale_after_an_exact_build_changes_what_tex_reads_back() {
    let folder = Folder::with(&[("p/main.tex", &long_paper(8))]);
    let target = folder.target("p/main.tex");
    assert!(run(&target).ok);
    let standby = ready(&target);
    assert!(!standby.stale());
    swap(&folder, "p/main.tex", "\\section{Part 6}", "\\section{Part 6}\\label{six}See page \\pageref{six}.");
    assert!(run(&target).ok);
    assert!(standby.stale());
}

#[test]
fn a_standby_stays_after_an_exact_build_that_writes_back_the_same_files() {
    let folder = Folder::with(&[("p/main.tex", &long_paper(8))]);
    let target = folder.target("p/main.tex");
    assert!(run(&target).ok);
    let mut standby = target.standby(&Options::default()).expect("standby");
    swap(&folder, "p/main.tex", "Mark3x1", "Zebra");
    assert!(run(&target).ok);
    standby.ready();
    assert!(!standby.stale());
    swap(&folder, "p/main.tex", "Mark5x1", "Quail");
    let glimpse = standby.glimpse(&[folder.path("p/main.tex")], &Cancel::default()).expect("glimpse");
    same_as_exact(&target, &glimpse, "Quail");
}

#[test]
fn a_cut_never_falls_inside_a_group_or_a_conditional() {
    let depths = |text: &str| super::fast::depths(text, 0);
    let got = depths("\\iffalse\nA\n\n\\else\nB\n\n\\fi\nC\n");
    assert!(got[2] > 0 && got[5] > 0 && got[7] == 0, "{got:?}");
    for (open, close) in [("begingroup", "endgroup"), ("bgroup", "egroup")] {
        let got = depths(&format!("\\{open}\nA\n\nB\n\\{close}\nC\n"));
        assert!(got[2] > 0 && got[5] == 0, "{open} {got:?}");
    }
    let got = depths("\\begin{center}\n\\expandafter\\ifx\\a\\b\nA\n\\fi\n\nB\n\\end{center}\nC\n");
    assert!(got[4] > 0 && got[7] == 0, "{got:?}");
    let got = depths("\\verb{x{ A\n\nB\n");
    assert!(got[1] == 0 && got[2] == 0, "{got:?}");
    let got = depths("\\verb%x%{\nA\n\n}\nB\n");
    assert!(got[2] > 0 && got[4] == 0, "{got:?}");
}

#[test]
fn an_input_in_a_dead_branch_is_not_fed() {
    let main = format!("\\documentclass{{article}}\n\\begin{{document}}\n{}\\iffalse\n\\input{{part}}\n\\fi\n{}\\input{{part}}\n\n{}\\end{{document}}\n", paragraphs(3), paragraphs(2), paragraphs(3));
    let folder = Folder::with(&[("p/main.tex", &main), ("p/part.tex", &paragraphs(8).replace("Mark", "Part"))]);
    let target = folder.target("p/main.tex");
    assert!(run(&target).ok);
    let standby = ready(&target);
    swap(&folder, "p/part.tex", "Part4x2", "Zebra");
    let glimpse = standby.glimpse(&[folder.path("p/part.tex")], &Cancel::default()).expect("glimpse");
    same_as_exact(&target, &glimpse, "Zebra");
    let standby = ready(&target);
    assert!(standby.child());
    swap(&folder, "p/part.tex", "Zebra", "Yak");
    let glimpse = standby.glimpse(&[folder.path("p/part.tex")], &Cancel::default()).expect("warm glimpse");
    same_as_exact(&target, &glimpse, "Yak");
}

#[test]
fn a_child_that_ends_early_is_fed_in_full() {
    let part = format!("{}\\endinput\n{}", paragraphs(10).replace("Mark", "Part"), "% filler\n".repeat(12000));
    let main = format!("\\documentclass{{article}}\n\\begin{{document}}\n{}\\input{{part}}\n\n{}\\end{{document}}\n", paragraphs(3), paragraphs(6));
    let folder = Folder::with(&[("p/main.tex", &main), ("p/part.tex", &part)]);
    let target = folder.target("p/main.tex");
    assert!(run(&target).ok);
    for (from, to) in [("Part9x3", "Zebra"), ("Zebra", "Yak")] {
        let standby = ready(&target);
        swap(&folder, "p/part.tex", from, to);
        let glimpse = standby.glimpse(&[folder.path("p/part.tex")], &Cancel::default()).expect(to);
        same_as_exact(&target, &glimpse, to);
    }
}

#[test]
fn no_glimpse_after_a_save_of_a_file_only_bibtex_reads() {
    let folder = Folder::testdoc("paper");
    let target = folder.target("paper/main.tex");
    assert!(run(&target).ok);
    let bib = folder.path("paper/refs.bib");
    let text = std::fs::read_to_string(&bib).unwrap() + "\n";
    let standby = ready(&target);
    assert_eq!(standby.glimpse_of(&[(bib.clone(), text.clone())], &Cancel::default()), None);
    let standby = ready(&target);
    std::fs::write(&bib, text).unwrap();
    assert_eq!(standby.glimpse(&[bib], &Cancel::default()), None);
}

#[test]
fn a_child_read_with_currfile_is_read_from_its_own_file() {
    let part = format!("File \\currfilename.\n\n{}", paragraphs(10).replace("Mark", "Part"));
    let main = format!("\\documentclass{{article}}\n\\usepackage{{currfile}}\n\\begin{{document}}\n{}\\input{{part}}\n\n{}\\end{{document}}\n", paragraphs(4), paragraphs(4));
    let folder = Folder::with(&[("p/main.tex", &main), ("p/part.tex", &part)]);
    let target = folder.target("p/main.tex");
    assert!(run(&target).ok);
    for (from, to) in [("Part2x3", "Zebra"), ("Zebra", "Yak")] {
        let standby = ready(&target);
        assert!(!standby.child());
        swap(&folder, "p/part.tex", from, to);
        let glimpse = standby.glimpse(&[folder.path("p/part.tex")], &Cancel::default()).expect(to);
        same_as_exact(&target, &glimpse, to);
    }
    let standby = ready(&target);
    swap(&folder, "p/main.tex", "Mark1x2", "Quail");
    let glimpse = standby.glimpse(&[folder.path("p/main.tex")], &Cancel::default()).expect("root");
    same_as_exact(&target, &glimpse, "Quail");
}

#[test]
fn a_glimpse_writes_nothing_in_the_folder_of_a_paper() {
    if !super::fast::confined() {
        return;
    }
    let main = format!("\\documentclass{{article}}\n\\begin{{document}}\n\\immediate\\write18{{touch escaped}}\n{}\\end{{document}}\n", paragraphs(12));
    let folder = Folder::with(&[("p/main.tex", &main), ("p/latexmkrc", "$pdflatex = 'pdflatex -shell-escape %O %S';\n")]);
    let target = folder.target("p/main.tex");
    assert!(run(&target).ok);
    let escaped = folder.path("p/escaped");
    std::fs::remove_file(&escaped).expect("the exact build escapes");
    let standby = ready(&target);
    swap(&folder, "p/main.tex", "Mark6x2", "Zebra");
    assert_eq!(standby.glimpse(&[folder.path("p/main.tex")], &Cancel::default()), None);
    assert!(!escaped.exists());
}

#[test]
fn glimpse_after_an_edit_in_a_child_before_the_one_the_standby_waits_in() {
    let folder = Folder::testdoc("paper");
    let target = folder.target("paper/main.tex");
    assert!(run(&target).ok);
    let word = |name: &str| {
        let text = std::fs::read_to_string(folder.path(name)).unwrap();
        text.split_whitespace().find(|word| word.len() > 7 && word.chars().all(|c| c.is_ascii_lowercase())).unwrap().to_string()
    };
    let (late, early) = ("paper/sections/harmonics.tex", "paper/sections/introduction.tex");
    let standby = ready(&target);
    swap(&folder, late, &word(late), "Zebu");
    standby.glimpse(&[folder.path(late)], &Cancel::default()).expect("late");
    let standby = ready(&target);
    assert!(standby.child());
    swap(&folder, early, &word(early), "Quokka");
    let glimpse = standby.glimpse(&[folder.path(early)], &Cancel::default()).expect("early");
    same_as_exact(&target, &glimpse, "Quokka");
    let standby = ready(&target);
    swap(&folder, early, "Quokka", "Wombat");
    super::fast::COLD.with(|cold| cold.set(false));
    let glimpse = standby.glimpse(&[folder.path(early)], &Cancel::default()).expect("warm");
    assert!(!super::fast::COLD.with(|cold| cold.get()));
    same_as_exact(&target, &glimpse, "Wombat");
}

#[test]
fn two_roots_in_one_folder_keep_their_own_fast_files() {
    let folder = Folder::with(&[("p/a.tex", &long_paper(30)), ("p/b.tex", &long_paper(30).replace("Mark", "Bark"))]);
    let (a, b) = (folder.target("p/a.tex"), folder.target("p/b.tex"));
    assert!(run(&a).ok && run(&b).ok);
    let standby = ready(&a);
    swap(&folder, "p/a.tex", "Mark12x3", "Zebra");
    let first = standby.glimpse(&[folder.path("p/a.tex")], &Cancel::default()).expect("a");
    for (from, to) in [("Bark12x3", "Yak"), ("Yak", "Quail")] {
        let standby = ready(&b);
        swap(&folder, "p/b.tex", from, to);
        standby.glimpse(&[folder.path("p/b.tex")], &Cancel::default()).expect(to);
    }
    let names: Vec<String> = std::fs::read_dir(first.pdf.parent().unwrap()).unwrap().flatten().map(|entry| entry.file_name().to_string_lossy().into_owned()).collect();
    assert!(names.iter().all(|name| !name.starts_with("b.") || name == "b.aux"), "{names:?}");
    same_as_exact(&a, &first, "Zebra");
}

#[test]
fn a_cold_glimpse_of_texts_feeds_the_unsaved_child() {
    let main = format!("\\documentclass{{article}}\n\\begin{{document}}\n{}\\input{{one}}\n\n{}\\end{{document}}\n", paragraphs(1), paragraphs(4));
    let folder = Folder::with(&[("p/main.tex", &main), ("p/one.tex", &paragraphs(10).replace("Mark", "Part"))]);
    let target = folder.target("p/main.tex");
    assert!(run(&target).ok);
    let (root, one) = (folder.path("p/main.tex"), folder.path("p/one.tex"));
    let first = std::fs::read_to_string(&one).unwrap().replacen("Part1x2", "Zebra", 1);
    ready(&target).glimpse_of(&[(one.clone(), first.clone())], &Cancel::default()).expect("first");
    let mut standby = target.standby_of(&Options::default(), &[(one.clone(), first.clone())]).expect("standby");
    standby.ready();
    assert!(standby.child());
    let texts = [(root.clone(), main.replacen("Mark0x2", "Quail", 1)), (one.clone(), first.replacen("Zebra", "Yak", 1))];
    let glimpse = standby.glimpse_of(&texts, &Cancel::default()).expect("cold");
    for (path, text) in &texts {
        std::fs::write(path, text).unwrap();
    }
    same_as_exact(&target, &glimpse, "Yak");
}

#[test]
fn no_glimpse_of_a_text_read_at_more_than_one_place() {
    let main = format!(
        "\\documentclass{{article}}\n\\begin{{document}}\n{}\\input{{part}}\n\n{}\\input{{part}}\n\n{}\\input{{one}}\n\n\\end{{document}}\n",
        paragraphs(3),
        paragraphs(2),
        paragraphs(3)
    );
    let folder = Folder::with(&[("p/main.tex", &main), ("p/part.tex", "Old part.\n"), ("p/one.tex", "\\input{inner}\n"), ("p/inner.tex", "Old inner.\n")]);
    let target = folder.target("p/main.tex");
    assert!(run(&target).ok);
    let standby = ready(&target);
    assert_eq!(standby.glimpse_of(&[(folder.path("p/part.tex"), "New part.\n".into())], &Cancel::default()), None);
    let standby = ready(&target);
    assert_eq!(standby.glimpse_of(&[(folder.path("p/inner.tex"), "New inner.\n".into())], &Cancel::default()), None);
    assert!(target.standby_of(&Options::default(), &[(folder.path("p/part.tex"), "New part.\n".into())]).is_none());
}

fn skipping() -> Folder {
    let main = format!(
        "\\documentclass{{article}}\n\\let\\myend\\endgroup\n\\def\\eat#1\\done{{}}\n\\begin{{document}}\n{}\\iftrue\nKeep\n\\else\n\\input{{extra}}\n\\fi\n\n{}\\eat\n\\input{{other}}\n\\done\n\n{}\\end{{document}}\n",
        paragraphs(3),
        paragraphs(2),
        paragraphs(3)
    );
    Folder::with(&[("p/main.tex", &main), ("p/extra.tex", "Extra.\n"), ("p/other.tex", "Other.\n")])
}

#[test]
fn an_input_tex_skips_is_neither_waited_for_nor_counted() {
    let folder = skipping();
    let target = folder.target("p/main.tex");
    assert!(run(&target).ok);
    let depth = super::fast::root_depths(&std::fs::read_to_string(folder.path("p/main.tex")).unwrap().split_inclusive('\n').map(|line| line.as_bytes().to_vec()).collect::<Vec<_>>());
    assert!(depth[4..].iter().all(|depth| *depth >= 0), "{depth:?}");
    for name in ["p/extra.tex", "p/other.tex"] {
        let standby = ready(&target);
        let begun = Instant::now();
        assert_eq!(standby.glimpse_of(&[(folder.path(name), "Changed.\n".into())], &Cancel::default()), None);
        assert!(begun.elapsed() < Duration::from_secs(10), "{name}");
    }
}

#[test]
fn a_glimpse_of_a_skipped_text_leaves_the_next_standby_working() {
    let folder = skipping();
    let target = folder.target("p/main.tex");
    assert!(run(&target).ok);
    assert_eq!(ready(&target).glimpse_of(&[(folder.path("p/other.tex"), "Changed.\n".into())], &Cancel::default()), None);
    let standby = ready(&target);
    swap(&folder, "p/main.tex", "Mark1x2", "Zebra");
    let glimpse = standby.glimpse(&[folder.path("p/main.tex")], &Cancel::default()).expect("glimpse");
    same_as_exact(&target, &glimpse, "Zebra");
}

#[test]
fn a_standby_that_cannot_be_fed_is_stale_and_ended() {
    let main = format!("\\documentclass{{article}}\n\\begin{{document}}\n{}\\input{{gate}}\n\\input{{other}}\n\n{}\\end{{document}}\n", paragraphs(2), paragraphs(2));
    let folder = Folder::with(&[("p/main.tex", &main), ("p/gate.tex", "Gate.\n"), ("p/other.tex", "Other.\n")]);
    let target = folder.target("p/main.tex");
    assert!(run(&target).ok);
    std::fs::remove_file(folder.path("p/gate.tex")).unwrap();
    let gate = std::ffi::CString::new(std::os::unix::ffi::OsStringExt::into_vec(folder.path("p/gate.tex").into_os_string())).unwrap();
    assert_eq!(unsafe { libc::mkfifo(gate.as_ptr(), 0o644) }, 0);
    let edit = target.folder().join("fast").join("main").join("edit.json");
    std::fs::create_dir_all(edit.parent().unwrap()).unwrap();
    let other = std::fs::canonicalize(folder.path("p/other.tex")).unwrap();
    std::fs::write(&edit, serde_json::json!({ "file": other, "line": 0 }).to_string()).unwrap();
    let standby = target.standby(&Options::default()).expect("standby");
    assert!(standby.child());
    let begun = Instant::now();
    while !standby.stale() {
        assert!(begun.elapsed() < Duration::from_secs(10));
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(!alive(standby.group()));
}

#[test]
fn a_standby_waits_for_an_engine_that_stalls() {
    let folder = Folder::with(&[("p/main.tex", &long_paper(20))]);
    let target = folder.target("p/main.tex");
    assert!(run(&target).ok);
    let mut standby = target.standby(&Options::default()).expect("standby");
    let group = standby.group();
    unsafe { libc::kill(-group, libc::SIGSTOP) };
    std::thread::sleep(Duration::from_secs(1));
    unsafe { libc::kill(-group, libc::SIGCONT) };
    standby.ready();
    assert!(!standby.stale());
    swap(&folder, "p/main.tex", "Mark12x3", "Zebra");
    let glimpse = standby.glimpse(&[folder.path("p/main.tex")], &Cancel::default()).expect("glimpse");
    same_as_exact(&target, &glimpse, "Zebra");
}

#[test]
fn a_glimpse_reads_no_pipe() {
    if !super::fast::confined() {
        return;
    }
    let main = format!("\\documentclass{{article}}\n\\begin{{document}}\n{}\\input{{|\"echo Piped\"}}\n\n{}\\end{{document}}\n", paragraphs(3), paragraphs(6));
    let folder = Folder::with(&[("p/main.tex", &main), ("p/latexmkrc", "$pdflatex = 'pdflatex -shell-escape %O %S';\n")]);
    let target = folder.target("p/main.tex");
    let exact = run(&target);
    assert!(exact.ok);
    let log = std::fs::read_to_string(folder.path("p/main.log")).unwrap();
    assert!(log.contains("(|echo Piped") && !log.contains("runsystem("), "{log}");
    let standby = ready(&target);
    swap(&folder, "p/main.tex", "Mark1x2", "Zebra");
    assert_eq!(standby.glimpse(&[folder.path("p/main.tex")], &Cancel::default()), None);
}

#[test]
fn an_exact_build_with_nothing_to_do_keeps_the_patience() {
    let folder = Folder::with(&[("p/main.tex", &long_paper(20))]);
    let target = folder.target("p/main.tex");
    assert!(run(&target).ok);
    let state = target.folder().join("main.json");
    let mut json: serde_json::Value = serde_json::from_slice(&std::fs::read(&state).unwrap()).unwrap();
    json["outcome"]["seconds"] = serde_json::json!(10.0);
    std::fs::write(&state, json.to_string()).unwrap();
    assert_eq!(target.standby(&Options::default()).expect("before").patience(), Duration::from_secs(20));
    let again = run(&target);
    assert!(again.ok && again.seconds < 1.5, "{}", again.seconds);
    let transcript = std::fs::read_to_string(target.folder().join("main.txt")).unwrap();
    assert!(transcript.contains("up-to-date"), "{transcript}");
    assert_eq!(target.standby(&Options::default()).expect("after").patience(), Duration::from_secs(20));
}

#[test]
fn a_glimpse_runs_no_system_command() {
    if !super::fast::confined() {
        return;
    }
    let main = format!("\\documentclass{{article}}\n\\begin{{document}}\n{}\\immediate\\write18{{echo Generated > gen.tex}}\n\\input{{gen}}\n\n{}\\end{{document}}\n", paragraphs(3), paragraphs(6));
    let folder = Folder::with(&[("p/main.tex", &main), ("p/latexmkrc", "$pdflatex = 'pdflatex -shell-escape %O %S';\n")]);
    let target = folder.target("p/main.tex");
    assert!(run(&target).ok);
    let standby = ready(&target);
    swap(&folder, "p/main.tex", "Mark1x2", "Zebra");
    assert_eq!(standby.glimpse(&[folder.path("p/main.tex")], &Cancel::default()), None);
}

#[test]
fn a_paper_with_a_frozen_minted_cache_is_served() {
    if !super::fast::confined() {
        return;
    }
    let main = format!("\\documentclass{{article}}\n\\usepackage{{minted}}\n\\begin{{document}}\n\\begin{{minted}}{{python}}\nx = 1\n\\end{{minted}}\n\n{}\\end{{document}}\n", paragraphs(12));
    let folder = Folder::with(&[("p/main.tex", &main), ("p/latexmkrc", "$pdflatex = 'pdflatex -shell-escape %O %S';\n")]);
    let target = folder.target("p/main.tex");
    assert!(run(&target).ok);
    let standby = ready(&target);
    swap(&folder, "p/main.tex", "Mark6x2", "Zebra");
    let glimpse = standby.glimpse(&[folder.path("p/main.tex")], &Cancel::default()).expect("glimpse");
    same_as_exact(&target, &glimpse, "Zebra");
}

#[test]
fn without_the_sandbox_a_glimpse_runs_without_shell_escape() {
    super::fast::OPEN.with(|open| open.set(true));
    let folder = Folder::with(&[("a/main.tex", &long_paper(20)), ("b/main.tex", &long_paper(20)), ("b/latexmkrc", "$pdflatex = 'pdflatex -shell-escape %O %S';\n")]);
    let (a, b) = (folder.target("a/main.tex"), folder.target("b/main.tex"));
    assert!(run(&a).ok && run(&b).ok);
    assert!(b.standby(&Options::default()).is_none());
    let standby = ready(&a);
    swap(&folder, "a/main.tex", "Mark12x3", "Zebra");
    let glimpse = standby.glimpse(&[folder.path("a/main.tex")], &Cancel::default()).expect("glimpse");
    let log = std::fs::read_to_string(glimpse.pdf.with_extension("log")).unwrap();
    assert!(log.lines().take(5).all(|line| !line.contains("write18")), "{log}");
    same_as_exact(&a, &glimpse, "Zebra");
}

#[test]
fn a_root_reached_through_a_link_is_cut() {
    let folder = Folder::with(&[("p/main.tex", &long_paper(40))]);
    std::os::unix::fs::symlink(folder.path("p"), folder.path("q")).unwrap();
    let target = folder.target("q/main.tex");
    let pages = texts(run(&target).pdf.as_ref().unwrap()).len();
    let standby = ready(&target);
    swap(&folder, "q/main.tex", "Mark12x3", "Zebra");
    let glimpse = standby.glimpse(&[folder.path("q/main.tex")], &Cancel::default()).expect("glimpse");
    assert!(glimpse.pages < pages, "{} of {pages}", glimpse.pages);
    same_as_exact(&target, &glimpse, "Zebra");
}

#[test]
fn glimpse_of_an_unsaved_child_before_the_one_the_standby_waits_in() {
    let folder = Folder::testdoc("paper");
    let target = folder.target("paper/main.tex");
    assert!(run(&target).ok);
    let word = |name: &str| {
        let text = std::fs::read_to_string(folder.path(name)).unwrap();
        text.split_whitespace().find(|word| word.len() > 7 && word.chars().all(|c| c.is_ascii_lowercase())).unwrap().to_string()
    };
    let (late, early) = ("paper/sections/harmonics.tex", "paper/sections/introduction.tex");
    let standby = ready(&target);
    swap(&folder, late, &word(late), "Zebu");
    standby.glimpse(&[folder.path(late)], &Cancel::default()).expect("late");
    let standby = ready(&target);
    assert!(standby.child());
    let text = std::fs::read_to_string(folder.path(early)).unwrap().replacen(&word(early), "Quokka", 1);
    let glimpse = standby.glimpse_of(&[(folder.path(early), text.clone())], &Cancel::default()).expect("early");
    folder.write(early, &text);
    same_as_exact(&target, &glimpse, "Quokka");
}

#[test]
fn a_root_with_dots_in_its_name_keeps_its_standby() {
    let folder = Folder::with(&[("p/paper.v2.tex", &long_paper(30)), ("p/paper.v3.tex", &long_paper(30).replace("Mark", "Bark"))]);
    let (two, three) = (folder.target("p/paper.v2.tex"), folder.target("p/paper.v3.tex"));
    assert!(run(&two).ok && run(&three).ok);
    let standby = ready(&two);
    assert!(!standby.stale());
    swap(&folder, "p/paper.v2.tex", "Mark12x3", "Zebra");
    let glimpse = standby.glimpse(&[folder.path("p/paper.v2.tex")], &Cancel::default()).expect("glimpse");
    let names: Vec<String> = std::fs::read_dir(glimpse.pdf.parent().unwrap()).unwrap().flatten().map(|entry| entry.file_name().to_string_lossy().into_owned()).collect();
    assert!(names.iter().all(|name| !name.starts_with("paper.v3.") || name == "paper.v3.aux"), "{names:?}");
    same_as_exact(&two, &glimpse, "Zebra");
}

#[test]
fn a_glimpse_outlives_the_launches_of_the_pane() {
    let folder = Folder::with(&[("p/main.tex", &long_paper(30))]);
    let target = folder.target("p/main.tex");
    assert!(run(&target).ok);
    let standby = ready(&target);
    swap(&folder, "p/main.tex", "Mark12x3", "Zebra");
    let shown = standby.glimpse(&[folder.path("p/main.tex")], &Cancel::default()).expect("shown");
    let main = std::fs::read_to_string(folder.path("p/main.tex")).unwrap();
    let texts = [(folder.path("p/main.tex"), main.replacen("Mark2x1", "Yak", 1))];
    super::fast::COLD.with(|cold| cold.set(false));
    let prepared = ready(&target).glimpse_of(&texts, &Cancel::default()).expect("prepared");
    assert!(super::fast::COLD.with(|cold| cold.get()));
    let mut next = target.standby_of(&Options::default(), &texts).expect("next");
    next.ready();
    assert!(shown.pdf.is_file() && prepared.pdf.is_file());
    assert!(shown.synctex.as_ref().unwrap().is_file());
}

#[test]
fn a_glimpse_gives_up_long_before_the_exact_build_would() {
    let folder = Folder::with(&[("p/main.tex", &long_paper(20))]);
    let target = folder.target("p/main.tex");
    assert!(run(&target).ok);
    let standby = ready(&target);
    let group = standby.group();
    swap(&folder, "p/main.tex", "Mark12x3", "\\def\\spin{\\spin}\\spin");
    let begun = Instant::now();
    assert_eq!(standby.glimpse(&[folder.path("p/main.tex")], &Cancel::default()), None);
    assert!(begun.elapsed() < Duration::from_secs(10), "{:?}", begun.elapsed());
    assert!(is_gone(group));
}

fn alive(group: i32) -> bool {
    let mut pids = [0i32; 256];
    let size = std::mem::size_of_val(&pids) as i32;
    let bytes = unsafe { libc::proc_listpids(2, group as u32, pids.as_mut_ptr().cast(), size) };
    pids[..bytes.max(0) as usize / 4].iter().filter(|pid| **pid > 0).any(|pid| {
        let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
        let read = unsafe { libc::proc_pidinfo(*pid, libc::PROC_PIDTBSDINFO, 0, (&mut info as *mut libc::proc_bsdinfo).cast(), std::mem::size_of::<libc::proc_bsdinfo>() as i32) };
        read > 0 && info.pbi_status != 5
    })
}

#[test]
fn halt_ends_every_engine_without_a_drop() {
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "build::tests::halted_engines", "--include-ignored", "--test-threads=1"])
        .env("UNDERLEAF_HALTED", "1")
        .status()
        .unwrap();
    assert!(status.success());
}

#[test]
#[ignore]
fn halted_engines() {
    if std::env::var_os("UNDERLEAF_HALTED").is_none() {
        return;
    }
    let names = ["p0/main.tex", "p1/main.tex", "p2/main.tex"];
    let folder = Folder::with(&names.map(|name| (name, long_paper(30))).iter().map(|(name, text)| (*name, text.as_str())).collect::<Vec<_>>());
    let targets: Vec<Target> = names.iter().map(|name| folder.target(name)).collect();
    for target in &targets {
        assert!(run(target).ok);
    }
    let later = ready(&targets[2]);
    swap(&folder, names[2], "Mark12x3", "Zebra");
    later.glimpse(&[folder.path(names[2])], &Cancel::default()).expect("later");
    let standbys: Vec<Standby> = std::thread::scope(|scope| {
        let threads: Vec<_> = targets.iter().map(|target| scope.spawn(|| ready(target))).collect();
        threads.into_iter().map(|thread| thread.join().unwrap()).collect()
    });
    let mut groups: Vec<i32> = standbys.iter().map(|standby| standby.group()).collect();
    let flight = ready(&targets[0]);
    groups.push(flight.group());
    swap(&folder, names[0], "Mark12x3", "\\def\\spin{\\spin}\\spin");
    let saved = folder.path(names[0]);
    let thread = std::thread::spawn(move || flight.glimpse(&[saved], &Cancel::default()));
    std::thread::sleep(Duration::from_millis(300));
    assert!(groups.iter().all(|group| alive(*group)));
    super::halt();
    super::halt();
    let begun = Instant::now();
    while groups.iter().any(|group| alive(*group)) {
        assert!(begun.elapsed() < Duration::from_secs(1), "{groups:?}");
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(thread.join().unwrap(), None);
    assert!(targets[1].standby(&Options::default()).is_none());
    super::resume();
    assert!(targets[1].standby(&Options::default()).is_some());
    let mut standbys = standbys;
    swap(&folder, names[2], "Mark2x1", "Yak");
    super::fast::COLD.with(|cold| cold.set(false));
    let parked = standbys.remove(2);
    assert!(parked.point() > 3);
    assert_eq!(parked.glimpse(&[folder.path(names[2])], &Cancel::default()), None);
    assert!(!super::fast::COLD.with(|cold| cold.get()));
    drop(standbys);
}

#[test]
fn measure_the_fast_path() {
    let (Some(roots), Some(out)) = (std::env::var_os("UNDERLEAF_FAST_ROOTS"), std::env::var_os("UNDERLEAF_FAST_OUT")) else { return };
    let mut report = String::new();
    let fixed: Vec<usize> = std::env::var("UNDERLEAF_FAST_LINES").unwrap_or_default().split(':').filter_map(|line| line.parse().ok()).collect();
    for (index, root) in std::env::split_paths(&roots).enumerate() {
        let folder = Folder::new();
        copy(root.parent().unwrap(), &folder.path("paper"));
        let name = root.file_name().unwrap().to_string_lossy().into_owned();
        let path = folder.path("paper").join(&name);
        let target = paper(&path).within(&folder.path("cache"));
        let first = run(&target);
        let exact = run(&target);
        report.push_str(&format!("{} ok={} exact warm {:.2}s\n", root.display(), first.ok && exact.ok, exact.seconds));
        let text = std::fs::read_to_string(&path).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        let begin = lines.iter().position(|line| line.contains("\\begin{document}")).unwrap();
        let end = lines.iter().rposition(|line| line.contains("\\end{document}")).unwrap();
        let prose: Vec<usize> = (begin + 1..end)
            .filter(|at| lines[*at].len() > 60 && lines[*at].starts_with(|c: char| c.is_ascii_uppercase()) && lines[*at].contains(' '))
            .collect();
        let places: Vec<(&str, usize)> = match fixed.get(index) {
            Some(line) => vec![("fixed", line - 1)],
            None => [("start", 0.1), ("middle", 0.5), ("end", 0.9)].iter().filter_map(|(place, fraction)| Some((*place, *prose.get((prose.len() as f64 * fraction) as usize)?))).collect(),
        };
        for (place, line) in places {
            for (round, word) in ["Zq", "Zr", "Zs"].iter().enumerate() {
                let mut standby = target.standby(&Options::default());
                let standby_made = standby.is_some();
                let parked = standby.as_mut().map_or(0.0, |standby| standby.ready());
                std::thread::sleep(Duration::from_millis(300));
                let text = std::fs::read_to_string(&path).unwrap();
                let mut all: Vec<String> = text.lines().map(str::to_string).collect();
                let at = all[line].find(' ').unwrap();
                all[line].insert_str(at + 1, &format!("{word} "));
                std::fs::write(&path, all.join("\n") + "\n").unwrap();
                super::fast::COLD.with(|cold| cold.set(false));
                super::fast::PHASES.with(|phases| phases.borrow_mut().clear());
                let begun = Instant::now();
                let glimpse = standby.and_then(|standby| standby.glimpse(std::slice::from_ref(&path), &Cancel::default()));
                let fast = begun.elapsed().as_secs_f32();
                let cold = super::fast::COLD.with(|cold| cold.get());
                let begun = Instant::now();
                let exact = run(&target);
                let slow = begun.elapsed().as_secs_f32();
                let case = match (&glimpse, cold) {
                    (None, _) => "none",
                    (Some(_), true) => "cold",
                    (Some(_), false) => "warm",
                };
                if glimpse.is_none() {
                    let fast = target.folder().join("fast");
                    let newest = std::fs::read_dir(&fast).unwrap().flatten().filter_map(|entry| entry.file_name().to_str()?.parse::<u64>().ok()).max();
                    let log = newest.and_then(|newest| std::fs::read_to_string(fast.join(newest.to_string()).join(name.replace(".tex", ".log"))).ok());
                    let tail: Vec<String> = log.unwrap_or_default().lines().rev().take(6).map(str::to_string).collect();
                    report.push_str(&format!("    standby {} log {:?}\n", if standby_made { "made" } else { "none" }, tail));
                }
                let phases = super::fast::PHASES.with(|phases| phases.borrow().clone());
                if let (Some(logs), Some(glimpse)) = (std::env::var_os("UNDERLEAF_FAST_LOGS"), &glimpse) {
                    let to = PathBuf::from(logs).join(format!("{}-{place}-{}", name.replace(".tex", ""), round + 1));
                    std::fs::create_dir_all(&to).unwrap();
                    for entry in std::fs::read_dir(glimpse.pdf.parent().unwrap()).unwrap().flatten() {
                        if entry.path().is_file() {
                            std::fs::copy(entry.path(), to.join(entry.file_name())).unwrap();
                        }
                    }
                    std::fs::write(to.join("edited.tex"), std::fs::read(&path).unwrap()).unwrap();
                }
                let pages = glimpse.as_ref().map_or(0, |glimpse| glimpse.pages);
                let total = exact.pdf.as_ref().map_or(0, |pdf| texts(pdf).len());
                report.push_str(&format!(
                    "  {place:6} line {:4} round {} {case:4} glimpse {fast:.3}s pages {pages}/{total} exact {slow:.2}s ratio {:.1}% parked {parked:.2}s {phases:?}\n",
                    line + 1,
                    round + 1,
                    100.0 * fast / slow
                ));
            }
        }
    }
    std::fs::write(out, report).unwrap();
}

#[test]
fn a_standby_runs_tex_as_the_exact_build_did() {
    if !super::fast::confined() {
        return;
    }
    let folder = Folder::with(&[("p/main.tex", &long_paper(6)), ("p/latexmkrc", "$pdflatex = 'pdflatex -shell-escape %O %S';\n")]);
    let target = folder.target("p/main.tex");
    assert!(run(&target).ok);
    assert!(run(&target).ok);
    for word in ["Zebra", "Yak"] {
        let standby = ready(&target);
        swap(&folder, "p/main.tex", "Mark3x1", word);
        let glimpse = standby.glimpse(&[folder.path("p/main.tex")], &Cancel::default()).expect("glimpse");
        let log = std::fs::read_to_string(glimpse.pdf.with_extension("log")).unwrap();
        assert!(log.lines().take(5).any(|line| line.trim() == "\\write18 enabled."), "{log}");
        swap(&folder, "p/main.tex", word, "Mark3x1");
        assert!(run(&target).ok);
    }
}

#[test]
fn cancelled_and_failed_glimpses_record_the_edit_place() {
    let folder = Folder::with(&[("p/main.tex", &long_paper(40))]);
    let target = folder.target("p/main.tex");
    assert!(run(&target).ok);
    let edit_path = target.folder().join("fast").join("main").join("edit.json");
    let recorded_line = || -> usize {
        let json: serde_json::Value = serde_json::from_slice(&std::fs::read(&edit_path).unwrap()).unwrap();
        json["line"].as_u64().unwrap() as usize
    };
    let text = std::fs::read_to_string(folder.path("p/main.tex")).unwrap();
    let late_line = text.lines().position(|line| line.contains("Mark35x3")).unwrap();

    // A cancelled glimpse still records the edited body line.
    let standby = ready(&target);
    swap(&folder, "p/main.tex", "Mark35x3", "Zebra");
    let cancel = Cancel::default();
    cancel.cancel();
    assert_eq!(standby.glimpse(&[folder.path("p/main.tex")], &cancel), None);
    assert_eq!(recorded_line(), late_line);

    // A failed glimpse (TeX error) still records the edited body line so the next standby parks there.
    let earlier_line = text.lines().position(|line| line.contains("Mark20x3")).unwrap();
    let standby = ready(&target);
    assert!(standby.point() > 100, "{}", standby.point());
    swap(&folder, "p/main.tex", "Mark20x3", "\\nosuchtide");
    assert_eq!(standby.glimpse(&[folder.path("p/main.tex")], &Cancel::default()), None);
    assert_eq!(recorded_line(), earlier_line);

    // A preamble edit does not overwrite edit.json.
    let standby = ready(&target);
    swap(&folder, "p/main.tex", "\\usepackage{natbib}", "\\usepackage{natbib}\n% note");
    assert_eq!(standby.glimpse(&[folder.path("p/main.tex")], &Cancel::default()), None);
    assert_eq!(recorded_line(), earlier_line);
}

#[test]
fn glimpse_cuts_inside_appendices_and_after_braced_if_macro() {
    let main = format!(
        "\\documentclass{{article}}\n\\usepackage{{appendix}}\n\\newcommand{{\\ifarxiv}}[2]{{#1}}\n\\begin{{document}}\n\\ifarxiv{{Yes}}{{No}}\n\n{}\\begin{{appendices}}\n{}\\end{{appendices}}\n\\end{{document}}\n",
        paragraphs(20),
        paragraphs(24).replace("Mark", "App"),
    );
    let folder = Folder::with(&[("p/main.tex", &main)]);
    let target = folder.target("p/main.tex");
    let pages = texts(run(&target).pdf.as_ref().unwrap()).len();
    let standby = ready(&target);
    swap(&folder, "p/main.tex", "App8x3", "Zebra");
    let glimpse = standby.glimpse(&[folder.path("p/main.tex")], &Cancel::default()).expect("first appendix glimpse");
    assert!(glimpse.pages < pages, "{} of {pages}", glimpse.pages);
    same_as_exact(&target, &glimpse, "Zebra");

    let standby = ready(&target);
    assert!(standby.point() > 150, "expected engine to park inside appendices, got {}", standby.point());
    swap(&folder, "p/main.tex", "App8x5", "Yak");
    super::fast::COLD.with(|cold| cold.set(false));
    let glimpse = standby.glimpse(&[folder.path("p/main.tex")], &Cancel::default()).expect("warm appendix glimpse");
    assert!(!super::fast::COLD.with(|cold| cold.get()));
    assert!(glimpse.pages < pages, "{} of {pages}", glimpse.pages);
    same_as_exact(&target, &glimpse, "Yak");
}

#[test]
fn standby_uses_private_seed_copy_during_build_and_cancel_restores_aux() {
    let folder = Folder::with(&[("p/main.tex", &long_paper(24))]);
    let target = folder.target("p/main.tex");
    assert!(run(&target).ok);
    let aux = folder.path("p/main.aux");
    let orig_aux = std::fs::read(&aux).unwrap();

    // A standby can launch and produce a glimpse while the exact build lock is held.
    let held = super::run::lock(&target, &Cancel::default()).unwrap();
    assert!(target.building());
    let standby = ready(&target);
    swap(&folder, "p/main.tex", "Mark10x3", "Zebra");
    let glimpse = standby.glimpse(&[folder.path("p/main.tex")], &Cancel::default()).expect("glimpse under lock");
    drop(held);
    same_as_exact(&target, &glimpse, "Zebra");
    let orig_aux = std::fs::read(&aux).unwrap_or(orig_aux);

    // Cancelling an exact build after main.aux is truncated restores the last finished .aux files.
    let started = folder.path("started");
    swap(&folder, "p/main.tex", "Zebra", "Yak");
    folder.write(
        "p/latexmkrc",
        &format!(
            "$pdflatex = 'internal slow %O %S';\nsub slow {{ open(my $f, '>', '{}'); print $f 'x'; close $f; open(my $g, '>', '{}'); close $g; exec('sleep', '30'); }}\n",
            aux.display(),
            started.display()
        ),
    );
    let cancel = Cancel::default();
    std::thread::scope(|scope| {
        let building = scope.spawn(|| target.build(&Options::default(), &cancel));
        let begun = Instant::now();
        while !started.exists() && begun.elapsed() < Duration::from_secs(10) {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(started.exists(), "custom pdflatex did not start");
        assert_eq!(std::fs::read(&aux).unwrap(), b"x");
        cancel.cancel();
        assert!(matches!(building.join().unwrap(), Err(Error::Cancelled)));
    });
    assert_eq!(std::fs::read(&aux).unwrap(), orig_aux);

    std::fs::remove_file(folder.path("p/latexmkrc")).unwrap();
    let standby = ready(&target);
    let glimpse = standby.glimpse(&[folder.path("p/main.tex")], &Cancel::default()).expect("glimpse after cancel");
    same_as_exact(&target, &glimpse, "Yak");
}

#[test]
fn standby_advances_forward_without_restarting_and_flags_upward_edits() {
    let folder = Folder::with(&[("p/main.tex", &long_paper(60))]);
    let target = folder.target("p/main.tex");
    assert!(run(&target).ok);
    let edit_path = target.folder().join("fast").join("main").join("edit.json");
    let recorded_line = || -> usize {
        let json: serde_json::Value = serde_json::from_slice(&std::fs::read(&edit_path).unwrap()).unwrap();
        json["line"].as_u64().unwrap() as usize
    };
    let main_path = folder.path("p/main.tex");
    let main = std::fs::read_to_string(&main_path).unwrap();
    let early_line = main.lines().position(|line| line.contains("Mark2x1")).unwrap();
    let late_line = main.lines().position(|line| line.contains("Mark55x3")).unwrap();

    let mut standby = ready(&target);
    assert!(standby.point() < 20, "{}", standby.point());
    let late_texts = [(main_path.clone(), main.replacen("Mark55x3", "Zebra", 1))];
    assert!(standby.advance(&late_texts));
    standby.ready();
    assert!(standby.point() > 300, "{}", standby.point());
    assert_eq!(recorded_line(), late_line);
    super::fast::COLD.with(|cold| cold.set(false));
    let glimpse = standby.glimpse_of(&late_texts, &Cancel::default()).expect("warm advanced glimpse");
    assert!(!super::fast::COLD.with(|cold| cold.get()));
    std::fs::write(&main_path, &late_texts[0].1).unwrap();
    same_as_exact(&target, &glimpse, "Zebra");

    let mut standby = ready(&target);
    assert!(standby.point() > 300, "{}", standby.point());
    let early_texts = [(main_path.clone(), late_texts[0].1.replacen("Mark2x1", "Yak", 1))];
    assert!(!standby.advance(&early_texts));
    assert_eq!(recorded_line(), early_line);
}

#[test]
fn early_edit_restarts_cold_without_waiting_for_late_prefix() {
    let folder = Folder::with(&[("p/main.tex", &long_paper(60))]);
    let target = folder.target("p/main.tex");
    assert!(run(&target).ok);
    let edit_path = target.folder().join("fast").join("main").join("edit.json");
    let recorded_line = || -> usize {
        let json: serde_json::Value = serde_json::from_slice(&std::fs::read(&edit_path).unwrap()).unwrap();
        json["line"].as_u64().unwrap() as usize
    };
    let main_path = folder.path("p/main.tex");
    let main = std::fs::read_to_string(&main_path).unwrap();
    let late_line = main.lines().position(|line| line.contains("Mark55x3")).unwrap();
    let early_line = main.lines().position(|line| line.contains("Mark2x1")).unwrap();
    std::fs::create_dir_all(edit_path.parent().unwrap()).unwrap();
    std::fs::write(&edit_path, serde_json::json!({"file": main_path, "line": late_line}).to_string()).unwrap();

    // A preamble edit while catching up returns None without touching edit.json.
    let standby = target.standby(&Options::default()).expect("standby");
    swap(&folder, "p/main.tex", "\\usepackage{natbib}", "\\usepackage{natbib}\n% note");
    assert_eq!(standby.glimpse(std::slice::from_ref(&main_path), &Cancel::default()), None);
    assert_eq!(recorded_line(), late_line);
    swap(&folder, "p/main.tex", "\\usepackage{natbib}\n% note", "\\usepackage{natbib}");

    // An earlier body edit restarts cold without waiting for the late prefix, and cuts early even after an unbuilt late edit.
    let standby = target.standby(&Options::default()).expect("standby");
    swap(&folder, "p/main.tex", "Mark55x3", "Zebra");
    swap(&folder, "p/main.tex", "Mark2x1", "Yak");
    super::fast::COLD.with(|cold| cold.set(false));
    let glimpse = standby.glimpse(std::slice::from_ref(&main_path), &Cancel::default()).expect("cold early glimpse");
    assert!(super::fast::COLD.with(|cold| cold.get()));
    assert!(glimpse.pages < 5, "expected early cut, got {} pages", glimpse.pages);
    assert_eq!(recorded_line(), early_line);
    same_as_exact(&target, &glimpse, "Yak");
}

const HELD: &str = "$pdflatex = 'internal held %O %S';\nsub held { MADE open(my $f, '>', 'STARTED'); close $f; exec('sleep', '30'); }\n";
const WHOLE: &str = "system('pdflatex', @_);";
const TORN: &str = "open(my $p, '>', \"$aux_dir/$root_filename.pdf\"); print $p '%PDF-1.5'; close $p;";

fn stopped(folder: &Folder, target: &Target, made: &str) {
    let started = folder.path("started");
    let _ = std::fs::remove_file(&started);
    folder.write("p/latexmkrc", &HELD.replace("MADE", made).replace("STARTED", &started.display().to_string()));
    let cancel = Cancel::default();
    std::thread::scope(|scope| {
        let building = scope.spawn(|| target.build(&Options::default(), &cancel));
        let begun = Instant::now();
        while !started.exists() && begun.elapsed() < Duration::from_secs(20) {
            std::thread::sleep(Duration::from_millis(5));
        }
        cancel.cancel();
        assert!(matches!(building.join().unwrap(), Err(Error::Cancelled)));
    });
    assert!(started.exists());
    std::fs::remove_file(folder.path("p/latexmkrc")).unwrap();
}

fn shows(outcome: &Outcome, word: &str) -> bool {
    assert!(outcome.ok, "{outcome:?}");
    texts(outcome.pdf.as_ref().unwrap()).iter().any(|text| text.contains(word))
}

#[test]
fn an_undo_after_a_cancelled_build_shows_the_text_again() {
    for made in [WHOLE, TORN] {
        let folder = Folder::with(&[("p/main.tex", &long_paper(24))]);
        let target = folder.target("p/main.tex");
        let first = run(&target);
        let pdf = first.pdf.clone().unwrap();
        let written = pdf.metadata().unwrap().modified().unwrap();

        swap(&folder, "p/main.tex", "Mark10x3", "Zebra");
        stopped(&folder, &target, made);
        assert!(crate::pdf::Document::open(&folder.path("p/main.pdf")).is_ok(), "{made}");

        swap(&folder, "p/main.tex", "Zebra", "Mark10x3");
        let undone = run(&target);
        assert!(shows(&undone, "Mark10x3") && !shows(&undone, "Zebra"), "{made}");
        assert_eq!(texts(&folder.path("p/main.pdf")), texts(&pdf));
        assert_eq!(undone.findings, first.findings);

        let transcript = std::fs::read_to_string(target.folder().join("main.txt")).unwrap();
        assert!(!transcript.contains("Running 'pdflatex"), "{transcript}");
        assert_eq!(pdf.metadata().unwrap().modified().unwrap(), written);

        swap(&folder, "p/main.tex", "Mark10x3", "Zebra");
        stopped(&folder, &target, made);
        assert!(shows(&run(&target), "Zebra"), "{made}");
    }
}

#[test]
fn an_undo_after_a_cancelled_build_of_a_figure_shows_it_again() {
    let folder = Folder::with(&[
        ("p/main.tex", "\\documentclass{article}\n\\begin{document}\n\\input{figure}\n\\end{document}\n"),
        ("p/figure.tex", "Walrus\n"),
    ]);
    let target = Target { figure: Some(folder.path("p/figure.tex")), ..folder.target("p/main.tex") };
    assert!(shows(&run(&target), "Walrus"));
    folder.write("p/figure.tex", "Zebra\n");
    stopped(&folder, &target, WHOLE);
    folder.write("p/figure.tex", "Walrus\n");
    assert!(shows(&run(&target), "Walrus"));
}

#[test]
fn a_hand_written_bbl_is_not_undone_by_a_cancel() {
    let bbl = "\\begin{thebibliography}{1}\n\\bibitem{a} Walrus\n\\end{thebibliography}\n";
    let folder = Folder::with(&[
        ("p/main.tex", "\\documentclass{article}\n\\begin{document}\n\\cite{a}\n\\input{main.bbl}\n\\end{document}\n"),
        ("p/main.bbl", bbl),
    ]);
    let target = folder.target("p/main.tex");
    assert!(shows(&run(&target), "Walrus"));
    let edited = bbl.replace("Walrus", "Zebra");
    folder.write("p/main.bbl", &edited);
    stopped(&folder, &target, WHOLE);
    assert_eq!(std::fs::read_to_string(folder.path("p/main.bbl")).unwrap(), edited);
    assert!(shows(&run(&target), "Zebra"));
}

#[test]
fn an_undo_after_a_build_that_hangs_shows_the_text_again() {
    let folder = Folder::with(&[("p/main.tex", &PLAIN.replace("hello", "Walrus"))]);
    let target = folder.target("p/main.tex");
    assert!(shows(&run(&target), "Walrus"));
    swap(&folder, "p/main.tex", "Walrus", "Zebra");
    folder.write("p/latexmkrc", &HELD.replace("MADE", WHOLE).replace("STARTED", &folder.path("started").display().to_string()));
    let outcome = super::run::build_within(&target, &Options::default(), &Cancel::default(), Duration::from_secs(5)).unwrap();
    assert!(!outcome.ok && folder.path("started").exists());
    std::fs::remove_file(folder.path("p/latexmkrc")).unwrap();
    swap(&folder, "p/main.tex", "Zebra", "Walrus");
    assert!(shows(&run(&target), "Walrus"));
}

#[test]
fn an_undo_after_a_killed_process_shows_the_text_again() {
    if std::env::var_os("UNDERLEAF_APART").is_some() {
        let base = PathBuf::from(std::env::var_os("UNDERLEAF_BASE").unwrap());
        let _ = run(&paper(&base.join("p/main.tex")).within(&base.join("cache")));
        return;
    }
    let folder = Folder::with(&[("p/main.tex", &PLAIN.replace("hello", "Walrus"))]);
    let target = folder.target("p/main.tex");
    assert!(shows(&run(&target), "Walrus"));
    swap(&folder, "p/main.tex", "Walrus", "Zebra");
    let started = folder.path("started");
    folder.write("p/latexmkrc", &HELD.replace("MADE", WHOLE).replace("STARTED", &started.display().to_string()));
    let mut child = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "build::tests::an_undo_after_a_killed_process_shows_the_text_again", "--nocapture"])
        .env("UNDERLEAF_APART", "1")
        .env("UNDERLEAF_BASE", folder.path(""))
        .spawn()
        .unwrap();
    while !started.exists() {
        assert!(child.try_wait().unwrap().is_none(), "the build ended before it was killed");
        std::thread::sleep(Duration::from_millis(20));
    }
    child.kill().unwrap();
    child.wait().unwrap();
    std::fs::remove_file(folder.path("p/latexmkrc")).unwrap();
    swap(&folder, "p/main.tex", "Zebra", "Walrus");
    assert!(shows(&run(&target), "Walrus"));
}
