use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

use super::{
    changed_lines_since_head, diff_changed_lines, fix_all, fix_buffer_for_file, fix_lines,
    fix_state_path, read_last_fix, run_fix_io,
};

static TMP_COUNTER: AtomicUsize = AtomicUsize::new(0);
static ENV_LOCK: Mutex<()> = Mutex::new(());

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

fn dp_lcs_len(a: &[&str], b: &[&str]) -> usize {
    let n = a.len();
    let m = b.len();
    let mut dp = vec![vec![0usize; m + 1]; n + 1];
    for i in 0..n {
        for j in 0..m {
            dp[i + 1][j + 1] = if a[i] == b[j] {
                dp[i][j] + 1
            } else {
                dp[i + 1][j].max(dp[i][j + 1])
            };
        }
    }
    dp[n][m]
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
        "Code \\verb|Section \\ref{a}, e.g. x, ...| and 50\\% \\dots done.\n",
        "Inline \\texttt{clip(width=...)} and \\lstinline|e.g. a ...| stay.\n",
        "\\begin{minted}{python}\n",
        "x = ... # e.g. a \\ref{b}   \n",
        "\\end{minted}\n",
        "\\foreach \\k in {2,...,7} { \\fill (\\k,1) circle (2pt); }\n",
        "Comma form (e.g., alpha) and already (e.g.\\ beta) and cap E.g.\\ gamma and I.e.\\ delta.\n",
        "Trailing after abbrev e.g.\n",
        "Four dots .... stay, three \\dots change, prefix worde.g. stays.\n",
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
fn diff_changed_lines_matches_exact_lcs_on_randomized_cases() {
    let alphabet = ["a", "b", "c", "d", "e", "f"];
    let mut seed = 0x1234_5678_9abc_def0u64;
    let mut next_rand = || -> usize {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (seed >> 33) as usize
    };

    for _ in 0..500 {
        let len_a = next_rand() % 18;
        let len_b = next_rand() % 18;
        let a_vec: Vec<&str> = (0..len_a).map(|_| alphabet[next_rand() % alphabet.len()]).collect();
        let b_vec: Vec<&str> = (0..len_b).map(|_| alphabet[next_rand() % alphabet.len()]).collect();
        let a_str = a_vec.join("\n");
        let b_str = b_vec.join("\n");

        let changed = diff_changed_lines(&a_str, &b_str);
        let unchanged_count = len_b - changed.len();
        let expected_lcs = dp_lcs_len(&a_vec, &b_vec);
        assert_eq!(
            unchanged_count, expected_lcs,
            "LCS mismatch for a={a_vec:?} b={b_vec:?} changed={changed:?}"
        );
    }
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
        "My new line with Section~\\ref{a}, i.e.\\ test, and \\dots\n",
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

    let staged_new = repo.path().join("new_sec.tex");
    std::fs::write(&staged_new, dirty).unwrap();
    run_git(repo.path(), &["add", "new_sec.tex"]);
    let fixed_new = fix_buffer_for_file(&staged_new, dirty);
    assert_eq!(fixed_new.text, "See Section~\\ref{a} e.g.\\ x \\dots\n");
    assert_eq!(fixed_new.fixes, 3);
}

#[test]
fn cli_io_records_state_and_passes_through_on_failure() {
    let _guard = ENV_LOCK.lock().unwrap();
    let cache = TempDir::new("cache");
    let prev_cache = std::env::var_os("UNDERLEAF_CACHE");
    unsafe {
        std::env::set_var("UNDERLEAF_CACHE", cache.path());
    }

    let repo = TempDir::new("cli-repo");
    run_git(repo.path(), &["init"]);
    let file = repo.path().join("main.tex");
    std::fs::write(&file, "Header\nCoauthor \\ref{a}\n").unwrap();
    run_git(repo.path(), &["add", "main.tex"]);
    run_git(repo.path(), &["commit", "-m", "init"]);

    let input = "Header\nCoauthor \\ref{a}\nNew Section \\ref{a} and ...   \n";
    let mut out = Vec::new();
    let count = run_fix_io(&file, input.as_bytes(), &mut out).unwrap();
    assert_eq!(count, 3);
    assert_eq!(
        String::from_utf8(out).unwrap(),
        "Header\nCoauthor \\ref{a}\nNew Section~\\ref{a} and \\dots\n"
    );
    let state_path = fix_state_path(&file).unwrap();
    assert!(state_path.exists());
    let recorded = read_last_fix(&file).unwrap();
    assert_eq!(recorded.count, 3);
    assert!(recorded.unix_ms > 0);

    let mut out2 = Vec::new();
    let count2 = run_fix_io(&file, "Header\nCoauthor \\ref{a}\nNew Section~\\ref{a} and \\dots\n".as_bytes(), &mut out2).unwrap();
    assert_eq!(count2, 0);
    assert_eq!(read_last_fix(&file).unwrap().count, 0);

    let invalid_utf8: &[u8] = &[0xff, 0xfe, b'a', b'\n'];
    let mut raw_out = Vec::new();
    let count3 = run_fix_io(&file, invalid_utf8, &mut raw_out).unwrap();
    assert_eq!(count3, 0);
    assert_eq!(raw_out, invalid_utf8);

    match prev_cache {
        Some(v) => unsafe { std::env::set_var("UNDERLEAF_CACHE", v) },
        None => unsafe { std::env::remove_var("UNDERLEAF_CACHE") },
    }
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
