use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

use super::cli::{pass, read_last_fix_in, write_last_fix};
use super::{
    changed_lines_since_head, check_document, check_file, count_words, count_words_str,
    find_key_column, fix_all, fix_buffer_for_file, fix_lines, FindingKind, FixResult, KeyKind,
};

static TMP_COUNTER: AtomicUsize = AtomicUsize::new(0);

struct TempDir(PathBuf);

impl TempDir {
    fn new(prefix: &str) -> Self {
        let id = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "underleaf-tex-{}-{}-{}",
            prefix,
            std::process::id(),
            id
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn testdocs_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join("testdocs")
}

fn run_git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_AUTHOR_NAME", "Test Coauthor")
        .env("GIT_AUTHOR_EMAIL", "coauthor@example.invalid")
        .env("GIT_COMMITTER_NAME", "Test Coauthor")
        .env("GIT_COMMITTER_EMAIL", "coauthor@example.invalid")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {:?} failed: {}",
        args,
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn fix_testdocs_pairs_and_idempotency() {
    let root = testdocs_root().join("fix");
    let cases = [
        ("spacing", 6usize),
        ("punctuation", 4usize),
        ("unchanged", 0usize),
        ("combined", 6usize),
    ];
    for (name, expected_fixes) in cases {
        let before = std::fs::read_to_string(root.join(name).join("before.tex")).unwrap();
        let after = std::fs::read_to_string(root.join(name).join("after.tex")).unwrap();
        let res = fix_all(&before);
        assert_eq!(res.text, after, "mismatch in testdocs/fix/{name}");
        assert_eq!(res.fixes, expected_fixes, "fix count in testdocs/fix/{name}");

        let second = fix_all(&res.text);
        assert_eq!(second.text, res.text, "not idempotent on {name}");
        assert_eq!(second.fixes, 0, "second pass non-zero fixes on {name}");
    }
}

#[test]
fn fix_respects_allowed_lines_and_multiline_verbatim() {
    let src = concat!(
        "Line 1 trailing   \n",
        "Line 2 Section \\ref{a} and ...\n",
        "\\begin{verbatim}\n",
        "Line 4 Section \\ref{a} and ...   \n",
        "\\end{verbatim}\n",
        "Line 6 e.g. prose   \n",
    );
    let mut allowed = BTreeSet::new();
    allowed.insert(4);
    allowed.insert(6);

    let res = fix_lines(src, &allowed);
    let expected = concat!(
        "Line 1 trailing   \n",
        "Line 2 Section \\ref{a} and ...\n",
        "\\begin{verbatim}\n",
        "Line 4 Section \\ref{a} and ...   \n",
        "\\end{verbatim}\n",
        "Line 6 e.g.\\ prose\n",
    );
    assert_eq!(res.text, expected);
    assert_eq!(res.fixes, 2);
}

#[test]
fn fix_ref_and_cite_variants_and_exclusions() {
    let src = concat!(
        "See Section \\ref{a}, Eq. \\eqref{b}, page \\pageref{c}, and \\cite{d}, \\citep{e}, \\parencite{f}, \\autocite{g}.\n",
        "No tie for \\cref{a}, \\Cref{b}, \\citet{c}, \\autoref{d}, \\href{https://x}{y}, \\label{z}.\n",
        "No tie after (\\ref{a}), Equations~\\eqref{a}--\\eqref{b}, \\,\\eqref{c}, or \\item \\cite{d}.\n",
        "\\cite{start} at start of line.\n",
        "    \\ref{indented} indented.\n",
        "Attached word\\eqref{eq:1} and text\\citep{k2020} and starred Section \\ref*{s1}.\n",
    );
    let expected = concat!(
        "See Section~\\ref{a}, Eq.~\\eqref{b}, page~\\pageref{c}, and~\\cite{d},~\\citep{e},~\\parencite{f},~\\autocite{g}.\n",
        "No tie for \\cref{a}, \\Cref{b}, \\citet{c}, \\autoref{d}, \\href{https://x}{y}, \\label{z}.\n",
        "No tie after (\\ref{a}), Equations~\\eqref{a}--\\eqref{b}, \\,\\eqref{c}, or \\item \\cite{d}.\n",
        "\\cite{start} at start of line.\n",
        "    \\ref{indented} indented.\n",
        "Attached word~\\eqref{eq:1} and text~\\citep{k2020} and starred Section~\\ref*{s1}.\n",
    );
    let res = fix_all(src);
    assert_eq!(res.text, expected);
    assert_eq!(res.fixes, 10);
    assert_eq!(fix_all(&res.text).fixes, 0);
}

#[test]
fn fix_protected_regions_and_edge_cases() {
    let src = concat!(
        "Code \\verb|Section \\ref{a}, e.g. x, ...| and 50\\% ... done.\n",
        "Inline \\texttt{clip(width=...)} and \\lstinline|e.g. a ...| stay.\n",
        "\\begin{minted}{python}\n",
        "x = ... # e.g. a \\ref{b}   \n",
        "\\end{minted}\n",
        "\\foreach \\k in {2,...,7} { \\fill (\\k,1) circle (2pt); }\n",
        "Comma form (e.g., alpha) and already (e.g.\\ beta) and cap E.g. gamma and I.e. delta.\n",
        "Trailing after abbrev e.g.   \n",
        "Four dots .... stay, three ... change, prefix worde.g. stays.\n",
        "Comment % Section \\ref{a} e.g. x ...   \n",
        "Path \\includegraphics[width=1cm]{../figs/.../plot.pdf} and \\href{https://ex.org/...}{Section \\ref{a}}.\n",
    );
    let expected = concat!(
        "Code \\verb|Section \\ref{a}, e.g. x, ...| and 50\\% \\dots{} done.\n",
        "Inline \\texttt{clip(width=...)} and \\lstinline|e.g. a ...| stay.\n",
        "\\begin{minted}{python}\n",
        "x = ... # e.g. a \\ref{b}   \n",
        "\\end{minted}\n",
        "\\foreach \\k in {2,...,7} { \\fill (\\k,1) circle (2pt); }\n",
        "Comma form (e.g., alpha) and already (e.g.\\ beta) and cap E.g.\\ gamma and I.e.\\ delta.\n",
        "Trailing after abbrev e.g.\n",
        "Four dots .... stay, three \\dots{} change, prefix worde.g. stays.\n",
        "Comment % Section \\ref{a} e.g. x ...   \n",
        "Path \\includegraphics[width=1cm]{../figs/.../plot.pdf} and \\href{https://ex.org/...}{Section~\\ref{a}}.\n",
    );
    let res = fix_all(src);
    assert_eq!(res.text, expected);
    assert_eq!(res.fixes, 6);
    assert_eq!(fix_all(&res.text).fixes, 0);
}

#[test]
fn fix_preserves_crlf_and_untouched_bytes() {
    let src = "Line 1   \r\nLine 2 Section \\ref{x}   \r\nLine 3 ...";
    let mut allowed = BTreeSet::new();
    allowed.insert(2);
    let res = fix_lines(src, &allowed);
    assert_eq!(res.text, "Line 1   \r\nLine 2 Section~\\ref{x}\r\nLine 3 ...");
    assert_eq!(res.fixes, 2);
}

#[test]
fn git_diff_rules_coauthor_untracked_no_history_and_symlink() {
    let plain = TempDir::new("nogit");
    let plain_file = plain.path().join("paper.tex");
    let dirty = "See Section \\ref{a} e.g. x ...\n";
    std::fs::write(&plain_file, dirty).unwrap();
    assert!(changed_lines_since_head(&plain_file, dirty).is_empty());
    assert_eq!(fix_buffer_for_file(&plain_file, dirty).fixes, 0);

    let repo = TempDir::new("gitrepo");
    run_git(repo.path(), &["init"]);
    let tracked = repo.path().join("paper.tex");
    std::fs::write(&tracked, dirty).unwrap();
    run_git(repo.path(), &["add", "paper.tex"]);
    assert!(changed_lines_since_head(&tracked, dirty).is_empty());

    let head_content = concat!(
        "\\documentclass{article}\n",
        "\\begin{document}\n",
        "Coauthor line with Section \\ref{a} and e.g. space   \n",
        "Another coauthor line with ...\n",
        "\\end{document}\n",
    );
    std::fs::write(&tracked, head_content).unwrap();
    run_git(repo.path(), &["add", "paper.tex"]);
    run_git(repo.path(), &["commit", "-m", "coauthor initial"]);

    let untracked = repo.path().join("notes.tex");
    std::fs::write(&untracked, dirty).unwrap();
    assert!(changed_lines_since_head(&untracked, dirty).is_empty());
    assert_eq!(fix_buffer_for_file(&untracked, dirty).fixes, 0);

    let edited_buffer = concat!(
        "\\documentclass{article}\n",
        "\\begin{document}\n",
        "Coauthor line with Section \\ref{a} and e.g. space   \n",
        "My new line with Section \\ref{a}, i.e. test, and ...   \n",
        "Another coauthor line with ...\n",
        "\\end{document}\n",
    );
    let changed = changed_lines_since_head(&tracked, edited_buffer);
    assert_eq!(changed, BTreeSet::from([4]));

    let fixed = fix_buffer_for_file(&tracked, edited_buffer);
    let expected = concat!(
        "\\documentclass{article}\n",
        "\\begin{document}\n",
        "Coauthor line with Section \\ref{a} and e.g. space   \n",
        "My new line with Section~\\ref{a}, i.e.\\ test, and \\dots{}\n",
        "Another coauthor line with ...\n",
        "\\end{document}\n",
    );
    assert_eq!(fixed.text, expected);
    assert_eq!(fixed.fixes, 4);

    let link_parent = TempDir::new("symlink");
    let link_dir = link_parent.path().join("linked-repo");
    #[cfg(unix)]
    std::os::unix::fs::symlink(repo.path(), &link_dir).unwrap();
    let linked_file = link_dir.join("paper.tex");
    let fixed_via_link = fix_buffer_for_file(&linked_file, edited_buffer);
    assert_eq!(fixed_via_link.text, expected);
    assert_eq!(fixed_via_link.fixes, 4);
}

#[test]
fn any_failure_writes_the_input_unchanged() {
    let run = |input: &[u8], fix: fn(&str) -> FixResult| {
        let mut out = Vec::new();
        let count = pass(input, &mut out, fix).unwrap();
        (out, count)
    };
    assert_eq!(run(b"Low ..., high   \n", fix_all), (b"Low \\dots, high\n".to_vec(), 2));
    assert_eq!(run(b"\xff\xfe ..., high   \n", fix_all), (b"\xff\xfe ..., high   \n".to_vec(), 0));
    assert_eq!(run(b"Low ..., high   \n", |_| panic!("fix")), (b"Low ..., high   \n".to_vec(), 0));
    assert_eq!(run(b"", fix_all), (Vec::new(), 0));

    struct Broken(bool);
    impl std::io::Read for Broken {
        fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
            if self.0 {
                return Err(std::io::ErrorKind::BrokenPipe.into());
            }
            self.0 = true;
            buffer[0] = b'a';
            Ok(1)
        }
    }
    let mut out = Vec::new();
    assert!(pass(Broken(false), &mut out, fix_all).is_err());
    assert!(out.is_empty());
}

#[test]
fn the_last_number_of_fixes_is_kept() {
    let cache = TempDir::new("cache");
    let file = cache.path().join("tide.tex");
    assert_eq!(read_last_fix_in(cache.path(), &file), None);
    for count in [3, 0] {
        write_last_fix(cache.path(), &file, count).unwrap();
        let last = read_last_fix_in(cache.path(), &file).unwrap();
        assert!(last.count == count && last.unix_ms > 0);
    }
    let folder = cache.path().join("fixes");
    let written = std::fs::read_dir(&folder).unwrap().next().unwrap().unwrap().path();
    assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 1);
    std::fs::write(written, "x").unwrap();
    assert_eq!(read_last_fix_in(cache.path(), &file), None);
}

#[test]
fn fix_escaped_percent_and_double_backslash_comment() {
    let src = "50\\% Section \\ref{a}\nBreak\\\\% Section \\ref{a} e.g. x ...\n";
    let res = fix_all(src);
    assert_eq!(res.text, "50\\% Section~\\ref{a}\nBreak\\\\% Section \\ref{a} e.g. x ...\n");
    assert_eq!(res.fixes, 1);
    assert_eq!(fix_all(&res.text).fixes, 0);
}

#[test]
fn fix_abbrev_before_cite_is_idempotent() {
    let src = "Methods, e.g. \\cite{a}, work.\n";
    let res = fix_all(src);
    assert_eq!(res.text, "Methods, e.g.\\ \\cite{a}, work.\n");
    assert_eq!(res.fixes, 1);
    assert_eq!(fix_all(&res.text).fixes, 0);
}

fn collect_tex_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut paths: Vec<PathBuf> = entries.filter_map(|e| e.ok().map(|e| e.path())).collect();
    paths.sort();
    for path in paths {
        if path.is_dir() {
            if path.file_name().and_then(|n| n.to_str()) == Some(".git") {
                continue;
            }
            collect_tex_files(&path, out);
        } else if path.extension().and_then(|e| e.to_str()) == Some("tex") {
            out.push(path);
        }
    }
}

#[test]
fn external_corpus_fix_idempotency_and_git_isolation() {
    let Some(root) = std::env::var_os("UNDERLEAF_PAPERS_DIR") else {
        return;
    };
    let root = PathBuf::from(root);
    let mut files = Vec::new();
    collect_tex_files(&root, &mut files);
    assert!(!files.is_empty());

    for file in &files {
        let Ok(src) = std::fs::read_to_string(file) else {
            continue;
        };
        let first = fix_all(&src);
        let second = fix_all(&first.text);
        assert_eq!(second.fixes, 0, "not idempotent on {}", file.display());
        assert_eq!(second.text, first.text, "second pass changed {}", file.display());

        let git_clean = fix_buffer_for_file(file, &src);
        assert_eq!(git_clean.fixes, 0, "committed file should get 0 fixes: {}", file.display());
        assert_eq!(git_clean.text, src);

        let appended = format!("{src}\nAdded Section \\ref{{x}}, e.g. test, and ...   \n");
        let git_edit = fix_buffer_for_file(file, &appended);
        let expected_appended = format!("{src}\nAdded Section~\\ref{{x}}, e.g.\\ test, and \\dots\n");
        assert_eq!(git_edit.text, expected_appended, "coauthor lines touched in {}", file.display());
        assert_eq!(git_edit.fixes, 4);

        let mixed: String = src
            .split_inclusive('\n')
            .enumerate()
            .map(|(at, line)| if at % 7 == 3 { format!("Tide {at} {line}") } else { line.to_string() })
            .collect();
        let fixed = fix_buffer_for_file(file, &mixed).text;
        assert_eq!(fixed.split('\n').count(), src.split('\n').count());
        for (at, (old, new)) in src.split('\n').zip(fixed.split('\n')).enumerate() {
            assert!(at % 7 == 3 || old == new, "line {} of {}", at + 1, file.display());
        }

        let rel = file.strip_prefix(&root).unwrap_or(file);
        let verbose = std::env::var_os("UNDERLEAF_PAPERS_VERBOSE").is_some();
        let mut changed_lines = 0usize;
        for (idx, (a, b)) in src.lines().zip(first.text.lines()).enumerate() {
            if a != b {
                changed_lines += 1;
                if verbose {
                    eprintln!("  {}:{} - {}", rel.display(), idx + 1, a);
                    eprintln!("  {}:{} + {}", rel.display(), idx + 1, b);
                }
            }
        }
        eprintln!(
            "CORPUS_FIX {} fixes={} changed_lines={}",
            rel.display(),
            first.fixes,
            changed_lines
        );
    }
}

#[test]
fn git_fix_compares_head_with_the_buffer_and_not_with_the_disk() {
    let repo = TempDir::new("unsaved");
    run_git(repo.path(), &["init"]);
    commit(repo.path(), &[("tide.tex", &format!("{TIDE}Two\n"))]);
    let file = repo.path().join("tide.tex");
    std::fs::write(&file, "On disk, e.g. old   \nTwo\n").unwrap();
    let fixed = fix_buffer_for_file(&file, &format!("{TIDE}In the buffer, e.g. new   \n"));
    assert_eq!((fixed.text, fixed.fixes), (format!("{TIDE}In the buffer, e.g.\\ new\n"), 2));
}

#[test]
fn check_testdocs_broken_and_clean_paper() {
    let broken = testdocs_root().join("broken");

    let env_findings = check_document(&broken.join("env-mismatch/main.tex")).unwrap();
    assert_eq!(env_findings.len(), 1);
    assert_eq!(env_findings[0].kind, FindingKind::Unbalanced);
    assert_eq!(env_findings[0].line, 8);
    assert_eq!((env_findings[0].start, env_findings[0].end), (0, 15));

    let brace_findings = check_document(&broken.join("missing-brace/main.tex")).unwrap();
    assert_eq!(brace_findings.len(), 1);
    assert_eq!(brace_findings[0].kind, FindingKind::Unbalanced);
    assert_eq!(brace_findings[0].line, 5);
    assert_eq!((brace_findings[0].start, brace_findings[0].end), (39, 40));

    let dup_findings = check_document(&broken.join("duplicate-label/main.tex")).unwrap();
    assert_eq!(dup_findings.len(), 2);
    assert_eq!(dup_findings[0].kind, FindingKind::DuplicateLabel);
    assert_eq!(dup_findings[0].line, 5);
    assert_eq!((dup_findings[0].start, dup_findings[0].end), (29, 37));
    assert_eq!(dup_findings[1].kind, FindingKind::DuplicateLabel);
    assert_eq!(dup_findings[1].line, 9);
    assert_eq!((dup_findings[1].start, dup_findings[1].end), (27, 35));

    let paper_findings = check_document(&testdocs_root().join("paper/main.tex")).unwrap();
    assert!(
        paper_findings.is_empty(),
        "clean paper had findings: {paper_findings:?}"
    );
}

#[test]
fn check_cross_file_duplicate_labels_and_edge_cases() {
    let dir = TempDir::new("check-doc");
    let main = dir.path().join("main.tex");
    let child = dir.path().join("sec.tex");
    std::fs::write(
        &main,
        concat!(
            "\\documentclass{article}\n",
            "\\begin{document}\n",
            "\\section{One}\\label{sec:dup}\n",
            "\\input{sec}\n",
            "\\end{document}\n",
            "Unclosed { after end document is ignored.\n",
        ),
    )
    .unwrap();
    std::fs::write(
        &child,
        concat!(
            "\\section{Two}\\label{sec:dup}\n",
            "Math $\\left( 0, 1 \\right]$ and $[0, 1)$ and $\\{ x \\}$ are valid.\n",
            "Verbatim \\verb|{| and \\url{https://example.com/%20foo} are valid.\n",
            "% Comment with { and \\begin{foo}\n",
            "\\begin{verbatim}\n",
            "Unbalanced { and \\begin{bar}\n",
            "\\end{verbatim}\n",
        ),
    )
    .unwrap();

    let findings = check_document(&main).unwrap();
    assert_eq!(findings.len(), 2);
    assert!(findings.iter().all(|f| f.kind == FindingKind::DuplicateLabel));
    assert!(findings.iter().any(|f| f.file == main && f.line == 3));
    assert!(findings.iter().any(|f| f.file == child && f.line == 1));
}

#[test]
fn check_unmatched_close_brace_and_stray_end_env() {
    let src = concat!(
        "\\begin{document}\n",
        "Extra } brace.\n",
        "\\begin{itemize}\n",
        "\\end{stray}\n",
        "\\end{itemize}\n",
        "\\end{document}\n",
    );
    let findings = check_file(Path::new("a.tex"), src);
    assert_eq!(findings.len(), 2);
    assert_eq!(findings[0].line, 2);
    assert_eq!((findings[0].start, findings[0].end), (6, 7));
    assert_eq!(findings[1].line, 4);
    assert_eq!((findings[1].start, findings[1].end), (0, 11));
}

#[test]
fn find_key_column_handles_refs_cites_labels_utf16_and_comments() {
    let broken = testdocs_root().join("broken");
    let ref_doc = std::fs::read_to_string(broken.join("undefined-ref/main.tex")).unwrap();
    let ref_line = ref_doc.lines().nth(6).unwrap();
    let span = find_key_column(ref_line, KeyKind::Reference, "sec:missing").unwrap();
    assert_eq!(span, (17, 28));
    assert_eq!(&ref_line[17..28], "sec:missing");

    let cite_doc = std::fs::read_to_string(broken.join("undefined-cite/main.tex")).unwrap();
    let cite_line = cite_doc.lines().nth(6).unwrap();
    let span = find_key_column(cite_line, KeyKind::Citation, "missing2026").unwrap();
    assert_eq!(span, (61, 72));
    assert_eq!(&cite_line[61..72], "missing2026");

    let multi = "See \\citep[note,][p.~2]{alpha, beta, gamma} and \\hyperref[sec:r1]{Eq} and \\cref{a,b}.";
    assert_eq!(find_key_column(multi, KeyKind::Citation, "beta"), Some((31, 35)));
    assert_eq!(find_key_column(multi, KeyKind::Reference, "sec:r1"), Some((58, 64)));
    assert_eq!(find_key_column(multi, KeyKind::Reference, "b"), Some((82, 83)));
    assert_eq!(find_key_column(multi, KeyKind::Citation, "sec:r1"), None);

    let utf16_line = "Poincar\u{00e9} \u{1f30a} \\ref{eq:tide} and \\label{lab:1}";
    let ref_span = find_key_column(utf16_line, KeyKind::Reference, "eq:tide").unwrap();
    assert_eq!(ref_span, (17, 24));
    let lab_span = find_key_column(utf16_line, KeyKind::Label, "lab:1").unwrap();
    assert_eq!(lab_span, (37, 42));

    let commented = "% \\ref{sec:missing}\n";
    assert_eq!(find_key_column(commented, KeyKind::Reference, "sec:missing"), None);
    let verbed = "\\verb|\\cite{a}| and \\cite{a}";
    assert_eq!(find_key_column(verbed, KeyKind::Citation, "a"), Some((26, 27)));
}

#[test]
fn external_corpus_source_checks_zero_false_positives() {
    let Some(root) = std::env::var_os("UNDERLEAF_PAPERS_DIR") else {
        return;
    };
    let root = PathBuf::from(root);
    let mut files = Vec::new();
    collect_tex_files(&root, &mut files);
    assert!(!files.is_empty());

    let mut total_findings = 0usize;
    for file in &files {
        let Ok(src) = std::fs::read_to_string(file) else {
            continue;
        };
        let rel = file.strip_prefix(&root).unwrap_or(file);
        let findings = if src.contains("\\documentclass") {
            check_document(file).unwrap()
        } else {
            check_file(file, &src)
        };
        for f in &findings {
            eprintln!(
                "CORPUS_CHECK_FINDING {} -> {}:{}:{}-{} {:?} {}",
                rel.display(),
                f.file.strip_prefix(&root).unwrap_or(&f.file).display(),
                f.line,
                f.start,
                f.end,
                f.kind,
                f.message
            );
        }
        total_findings += findings.len();
    }
    eprintln!("CORPUS_CHECK_TOTAL files={} findings={}", files.len(), total_findings);
    assert_eq!(total_findings, 0, "expected zero false findings on external corpus");
}

#[test]
fn word_count_matches_hand_count_on_testdocs_paper() {
    let root = testdocs_root().join("paper/main.tex");
    let wc = count_words(&root).unwrap();
    assert_eq!(wc.files.len(), 6);
    assert_eq!((wc.files[0].body, wc.files[0].headings, wc.files[0].captions), (73, 0, 0));
    assert_eq!((wc.files[1].body, wc.files[1].headings, wc.files[1].captions), (317, 1, 0));
    assert_eq!((wc.files[2].body, wc.files[2].headings, wc.files[2].captions), (437, 3, 37));
    assert_eq!((wc.files[3].body, wc.files[3].headings, wc.files[3].captions), (374, 5, 23));
    assert_eq!((wc.files[4].body, wc.files[4].headings, wc.files[4].captions), (297, 3, 0));
    assert_eq!((wc.files[5].body, wc.files[5].headings, wc.files[5].captions), (413, 4, 31));
    assert_eq!(wc.body, 1911);
    assert_eq!(wc.headings, 16);
    assert_eq!(wc.captions, 91);
    assert_eq!(wc.total(), 2018);
}

#[test]
fn word_count_str_excludes_preamble_comments_math_commands_and_splits_buckets() {
    let doc = concat!(
        "\\documentclass{article}\n",
        "\\title{Ignored Preamble Title}\n",
        "\\begin{document}\n",
        "\\section[Short]{First Section}\n",
        "Hello world % ignored comment words\n",
        "Inline math $x + y = z$ and display \\[ a + b \\] and \\( c \\).\n",
        "\\begin{equation} E = m c^2 \\end{equation}\n",
        "Earth--Moon self-contained Earth's \\emph{bold} \\href{https://example.org/a/b}{link text}.\n",
        "See Section~\\ref{s1} and \\cite[p.~1]{k1} and \\verb|skip these words|.\n",
        "\\begin{verbatim}\nignored verbatim words\n\\end{verbatim}\n",
        "\\begin{figure}[t]\n",
        "\\includegraphics{fig.pdf}\n",
        "\\caption[Short cap]{Figure caption words here.}\n",
        "\\end{figure}\n",
        "\\end{document}\n",
        "Trailing words after end document.\n",
    );
    let wc = count_words_str(doc);
    assert_eq!(wc.headings, 2);
    assert_eq!(wc.captions, 4);
    assert_eq!(wc.body, 18);
    assert_eq!(wc.total(), 24);
}

fn may_fail(dir: &Path, args: &[&str]) -> bool {
    Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_AUTHOR_NAME", "Test Coauthor")
        .env("GIT_AUTHOR_EMAIL", "coauthor@example.invalid")
        .env("GIT_COMMITTER_NAME", "Test Coauthor")
        .env("GIT_COMMITTER_EMAIL", "coauthor@example.invalid")
        .output()
        .unwrap()
        .status
        .success()
}

fn commit(dir: &Path, files: &[(&str, &str)]) {
    for (name, text) in files {
        std::fs::write(dir.join(name), text).unwrap();
        run_git(dir, &["add", name]);
    }
    run_git(dir, &["commit", "-m", "change"]);
}

fn untouched(file: &Path, buffer: &str) {
    let result = fix_buffer_for_file(file, buffer);
    assert_eq!((result.text.as_str(), result.fixes), (buffer, 0));
}

const TIDE: &str = "Spring tides, e.g. at new moon, see Section \\ref{sec:moon}   \n";

#[test]
fn a_file_that_head_does_not_have_is_left_alone() {
    let repo = TempDir::new("rename");
    run_git(repo.path(), &["init"]);
    commit(repo.path(), &[("tide.tex", TIDE)]);
    run_git(repo.path(), &["mv", "tide.tex", "surge.tex"]);
    untouched(&repo.path().join("surge.tex"), TIDE);
    std::fs::write(repo.path().join("new.tex"), TIDE).unwrap();
    run_git(repo.path(), &["add", "new.tex"]);
    untouched(&repo.path().join("new.tex"), TIDE);
}

#[test]
fn a_file_that_left_the_index_is_left_alone() {
    let repo = TempDir::new("unindexed");
    run_git(repo.path(), &["init"]);
    commit(repo.path(), &[("tide.tex", "One\n")]);
    run_git(repo.path(), &["rm", "--cached", "tide.tex"]);
    untouched(&repo.path().join("tide.tex"), TIDE);
}

#[test]
fn a_blob_that_git_cannot_read_leaves_the_file_alone() {
    let repo = TempDir::new("lost-blob");
    run_git(repo.path(), &["init"]);
    commit(repo.path(), &[("tide.tex", TIDE)]);
    let out = Command::new("git").arg("-C").arg(repo.path()).args(["rev-parse", "HEAD:tide.tex"]).output().unwrap();
    let id = String::from_utf8(out.stdout).unwrap();
    let object = repo.path().join(".git/objects").join(&id[..2]).join(id[2..].trim());
    std::fs::remove_file(object).unwrap();
    untouched(&repo.path().join("tide.tex"), TIDE);
}

#[test]
fn lines_of_a_coauthor_in_an_unfinished_merge_are_left_alone() {
    let repo = TempDir::new("merge");
    run_git(repo.path(), &["init"]);
    let lines = |second: &str, last: &str| format!("One\n{second}Three\nFour\nFive\n{last}");
    commit(repo.path(), &[("tide.tex", &lines("Two\n", "Six\n"))]);
    run_git(repo.path(), &["branch", "mine"]);
    commit(repo.path(), &[("tide.tex", &lines(TIDE, "Six, his\n")), ("new.tex", TIDE)]);
    run_git(repo.path(), &["branch", "his"]);
    run_git(repo.path(), &["checkout", "mine"]);
    commit(repo.path(), &[("tide.tex", &lines("Two\n", "Six, mine\n"))]);
    let file = repo.path().join("tide.tex");
    for command in [vec!["merge", "his"], vec!["cherry-pick", "his"], vec!["rebase", "his"], vec!["merge", "--squash", "his"]] {
        assert!(!may_fail(repo.path(), &command));
        let merged = std::fs::read_to_string(&file).unwrap();
        assert!(merged.contains(TIDE) && merged.contains("<<<<<<<"), "{command:?}");
        untouched(&file, &merged);
        untouched(&file, &lines(TIDE, "Six, both\n"));
        untouched(&repo.path().join("new.tex"), TIDE);
        if command[0] == "rebase" {
            run_git(repo.path(), &["rebase", "--abort"]);
        } else {
            run_git(repo.path(), &["reset", "--hard"]);
        }
    }
}

#[test]
fn a_line_that_was_moved_or_copied_is_left_alone() {
    let repo = TempDir::new("move");
    run_git(repo.path(), &["init"]);
    commit(repo.path(), &[("tide.tex", &format!("One\n{TIDE}Three\nFour\n"))]);
    let file = repo.path().join("tide.tex");
    untouched(&file, &format!("One\nThree\nFour\n{TIDE}"));
    untouched(&file, &format!("One\n{TIDE}Three\n{TIDE}Four\n"));
}

#[test]
fn dots_in_a_list_after_an_equals_sign_stay() {
    let text = concat!(
        "\\begin{axis}[xtick={0, 1, ..., 5}, ytick = {0, 2, ..., 8},\n",
        "  extra x ticks={\n",
        "    0, 3, % hours {\n",
        "    ..., 12},\n",
        "  xticklabels=\n",
        "    {a, ..., c}, title={Tide}]\n",
        "\\addplot[domain=0:1, samples at={0, 0.1, ..., 1}] {x};\n",
        "\\path[steps/.list={1, 2, ..., 9}] node foreach \\k in {1, ..., 4} {};\n",
        "\\pgfplotsinvokeforeach{1, 2, ..., 5}{}\n",
    );
    assert_eq!(fix_all(text).text, text);
    assert_eq!(fix_all("Waves $a = {b}$ and ..., more\n").text, "Waves $a = {b}$ and \\dots, more\n");
}

#[test]
fn a_tie_without_a_space_needs_a_word_before_it() {
    let text = "Assumption A\\ref{as:1}, Fig.~S\\ref{fig:s1}, 3\\ref{sub:a}, and claim\\footcite{k} or claim \\footcite{k}.\n";
    assert_eq!(fix_all(text).text, text);
    assert_eq!(fix_all("Section\\ref{a}\n").text, "Section~\\ref{a}\n");
}

#[test]
fn a_tie_is_not_put_where_it_prints_a_space() {
    let text = concat!(
        "\\item[(a)] \\ref{a} rises\\\\[2pt] \\ref{b}\n",
        "\\begin{proof} \\ref{a} \\end{proof}\n",
        "\\begin{lemma}[Tide] \\cite{a}\n",
        "\\paragraph{Surge} \\cite{a} \\label{b} \\ref{c}\n",
        "\\section[S]{Surge {in} town} \\cite{a}\n",
    );
    assert_eq!(fix_all(text).text, text);
    assert_eq!(fix_all("\\emph{Surge} \\cite{a} or $x$ \\ref{b}\n").text, "\\emph{Surge}~\\cite{a} or $x$~\\ref{b}\n");
}

#[test]
fn delimiters_outside_ascii_do_not_panic() {
    let text = "\\verb§e.g. a§ and \\verb*éxé, \\lstinline§x ...§, \\mintinline{c}«x« e.g. b\n";
    let fixed = "\\verb§e.g. a§ and \\verb*éxé, \\lstinline§x ...§, \\mintinline{c}«x« e.g.\\ b\n";
    assert_eq!(fix_all(text).text, fixed);
    assert!(check_file(Path::new("a.tex"), text).is_empty());
    assert_eq!(count_words_str(text).body, 4);
    assert_eq!(find_key_column("\\verb§\\ref{a}§ \\ref{a}", KeyKind::Reference, "a"), Some((20, 21)));
}

#[test]
fn dots_keep_the_space_after_them() {
    let cases = [
        ("...\u{e9}t\u{e9} and ...tide\n", "...\u{e9}t\u{e9} and ...tide\n"),
        ("wait ... then\n", "wait \\dots{} then\n"),
        ("wait ...\nthen\n", "wait \\dots{}\nthen\n"),
        ("wait ...\n\nThen\n", "wait \\dots\n\nThen\n"),
        ("wait ..., then ...; so\n", "wait \\dots, then \\dots; so\n"),
        ("$a + ... + b$ or ... so\n", "$a + \\dots + b$ or \\dots{} so\n"),
        ("\\[ a + ... + b\n + ... \\] ... c\n", "\\[ a + \\dots + b\n + \\dots \\] \\dots{} c\n"),
        ("\\begin{align}\na ... b\n\\end{align}\nc ... d\n", "\\begin{align}\na \\dots b\n\\end{align}\nc \\dots{} d\n"),
        ("so on ... \\ref{a}\n", "so on \\dots{}~\\ref{a}\n"),
        ("key=... \\label{a...b} \\cite{a...b}\n", "key=... \\label{a...b} \\cite{a...b}\n"),
    ];
    for (text, fixed) in cases {
        assert_eq!(fix_all(text).text, fixed);
        assert_eq!(fix_all(fixed).fixes, 0);
    }
}

#[test]
fn a_missing_blob_is_not_fetched() {
    let full = TempDir::new("full");
    run_git(full.path(), &["init"]);
    run_git(full.path(), &["config", "uploadpack.allowFilter", "true"]);
    run_git(full.path(), &["config", "uploadpack.allowAnySHA1InWant", "true"]);
    commit(full.path(), &[("tide.tex", "One\n")]);
    let partial = TempDir::new("partial");
    let from = format!("file://{}", full.path().display());
    run_git(partial.path(), &["clone", "--filter=blob:none", &from, "copy"]);
    let copy = partial.path().join("copy");
    commit(full.path(), &[("tide.tex", "One\nTwo\n")]);
    run_git(&copy, &["fetch"]);
    run_git(&copy, &["update-ref", "HEAD", "FETCH_HEAD"]);
    assert!(!may_fail(&copy, &["cat-file", "-e", "HEAD:tide.tex"]));
    untouched(&copy.join("tide.tex"), TIDE);
    assert!(!may_fail(&copy, &["cat-file", "-e", "HEAD:tide.tex"]));
}

#[test]
fn lines_that_a_reset_took_out_of_head_are_left_alone() {
    let repo = TempDir::new("reset");
    run_git(repo.path(), &["init"]);
    commit(repo.path(), &[("tide.tex", "One\n")]);
    commit(repo.path(), &[("tide.tex", &format!("One\n{TIDE}"))]);
    run_git(repo.path(), &["reset", "HEAD~1"]);
    untouched(&repo.path().join("tide.tex"), &format!("One\n{TIDE}"));
}

#[test]
fn text_of_another_encoding_in_head_leaves_the_file_alone() {
    let repo = TempDir::new("encoding");
    run_git(repo.path(), &["init"]);
    let file = repo.path().join("tide.tex");
    let wide: Vec<u8> = TIDE.encode_utf16().flat_map(u16::to_le_bytes).collect();
    for bytes in [wide, b"Mar\xe9e\n".to_vec()] {
        std::fs::write(&file, bytes).unwrap();
        run_git(repo.path(), &["add", "tide.tex"]);
        run_git(repo.path(), &["commit", "-m", "change"]);
        untouched(&file, TIDE);
    }
    commit(repo.path(), &[("tide.tex", &format!("One\r{TIDE}"))]);
    untouched(&file, &format!("One\n{TIDE}"));
}

#[test]
fn random_text_never_panics_and_is_fixed_once() {
    let parts = [
        "e.g. ", "i.e. ", "...", " ", "\t", "\\ref{a}", "\\cite[b]{c}", "\\verb§", "§", "\\verb|", "|", "\\lstinline",
        "\\mintinline{c}", "{", "}", "[", "]", "$", "%", "\\", "\u{e9}", "=", "\\url", "\\foreach \\k", " in ", "\n",
        "\r\n", "ab", "a", "/", ",", "\\begin{verbatim}", "\\end{verbatim}", "\\dots", "\\(", "\\]", "\\label", "\u{1f30a}",
    ];
    let mut seed = 0x9e37_79b9_7f4a_7c15u64;
    let mut next = |limit: usize| {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (seed >> 33) as usize % limit
    };
    for _ in 0..20000 {
        let text: String = (0..next(16) + 1).map(|_| parts[next(parts.len())]).collect();
        let first = fix_all(&text);
        let second = fix_all(&first.text);
        assert_eq!((&second.text, second.fixes), (&first.text, 0), "{text:?}");
        assert_eq!(fix_lines(&text, &BTreeSet::new()).text, text);
        let line = next(3) + 1;
        let one = fix_lines(&text, &BTreeSet::from([line])).text;
        assert_eq!(one.split('\n').count(), text.split('\n').count());
        for (index, (old, new)) in text.split('\n').zip(one.split('\n')).enumerate() {
            assert!(index + 1 == line || old == new, "{text:?}");
        }
        check_file(Path::new("a.tex"), &text);
        count_words_str(&text);
        find_key_column(&text, KeyKind::Citation, "c");
    }
}
