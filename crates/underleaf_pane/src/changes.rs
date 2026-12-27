use std::{
    collections::{BTreeSet, HashMap, HashSet},
    path::{Path, PathBuf},
    process::Command,
};

use underleaf::{
    build::Cancel,
    page::{PageText, Rect},
    synctex::{Position, Source, Spot},
};

use crate::paper::Pdf;

const PULLS: usize = 50;

pub type Bars = HashMap<usize, Vec<Rect>>;

fn git(folder: &Path, args: &[&str]) -> Option<String> {
    let output = Command::new("git")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_ALLOW_PROTOCOL", "none")
        .env("GIT_TERMINAL_PROMPT", "0")
        .arg("-C")
        .arg(folder)
        .args(args)
        .output()
        .ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).into_owned())
}

fn last_pull(folder: &Path) -> Option<(String, String)> {
    let upstream = git(
        folder,
        &["rev-parse", "--symbolic-full-name", "@{upstream}"],
    )?;
    let log = format!("logs/{}", upstream.trim());
    let log = git(
        folder,
        &["rev-parse", "--path-format=absolute", "--git-path", &log],
    )?;
    let log = std::fs::read_to_string(log.trim_end()).ok()?;
    log.lines().rev().take(PULLS).find_map(|line| {
        let (hashes, message) = line.split_once('\t')?;
        let mut hashes = hashes.split(' ');
        let (old, new) = (hashes.next()?, hashes.next()?);
        if message.starts_with("update by push") || old.bytes().all(|digit| digit == b'0') {
            return None;
        }
        git(folder, &["merge-base", "--is-ancestor", new, "HEAD"])?;
        Some((old.to_string(), new.to_string()))
    })
}

fn pulled(folder: &Path, stop: &Cancel) -> Option<Vec<(PathBuf, Vec<u32>)>> {
    let (old, new) = last_pull(folder)?;
    let own = git(folder, &["config", "user.email"])?;
    let commits = git(
        folder,
        &["log", "--format=%H %ae", &format!("{old}..{new}")],
    )?;
    let theirs: HashSet<&str> = commits
        .lines()
        .filter_map(|line| line.split_once(' '))
        .filter(|(_, email)| !email.eq_ignore_ascii_case(own.trim()))
        .map(|(commit, _)| commit)
        .collect();
    if theirs.is_empty() {
        return None;
    }
    let files = git(
        folder,
        &[
            "diff",
            "--relative",
            "--name-only",
            "--diff-filter=d",
            "-z",
            &old,
            &new,
            "--",
            "*.tex",
        ],
    )?;
    let before = format!("^{old}");
    let lines = files
        .split_terminator('\0')
        .take_while(|_| !stop.cancelled())
        .filter_map(|file| {
            let blame = git(folder, &["blame", "--porcelain", &before, "--", file])?;
            let lines = blame
                .lines()
                .filter(|line| !line.starts_with('\t'))
                .filter_map(|line| {
                    let mut words = line.split(' ');
                    theirs.get(words.next()?)?;
                    words.nth(1)?.parse::<u32>().ok()?.checked_sub(1)
                })
                .collect();
            Some((folder.join(file), lines))
        })
        .collect();
    Some(lines)
}

fn lines_of(first: &Spot, last: &Spot, text: &PageText) -> Vec<usize> {
    let (Some(first), Some(last)) = (first.glyph, last.glyph) else {
        return Vec::new();
    };
    let (first, last) = (first.min(last), first.max(last));
    (0..text.lines.len())
        .filter(|line| text.lines[*line].start <= last && first < text.lines[*line].end)
        .collect()
}

fn paragraph(spot: &Spot, text: &PageText) -> Option<(usize, usize)> {
    let glyph = spot.glyph?;
    let paragraph = text.paragraphs.iter().find(|range| range.contains(&glyph))?;
    Some((paragraph.start, paragraph.end - 1))
}

fn join(text: &PageText, lines: &BTreeSet<usize>) -> Vec<Rect> {
    let mut bars: Vec<Rect> = Vec::new();
    for line in lines {
        let glyphs = &text.glyphs[text.lines[*line].clone()];
        let Some(rect) = glyphs.iter().map(|glyph| glyph.rect).reduce(union) else {
            continue;
        };
        match bars.last_mut() {
            Some(bar)
                if rect.y1 > bar.y1
                    && rect.y0 - bar.y1 < rect.y1 - rect.y0
                    && rect.x0 < bar.x1
                    && bar.x0 < rect.x1 =>
            {
                *bar = union(*bar, rect)
            }
            _ => bars.push(rect),
        }
    }
    bars
}

fn union(a: Rect, b: Rect) -> Rect {
    Rect {
        x0: a.x0.min(b.x0),
        y0: a.y0.min(b.y0),
        x1: a.x1.max(b.x1),
        y1: a.y1.max(b.y1),
    }
}

fn printed(content: &str) -> &str {
    let mut escaped = false;
    let comment = content.char_indices().find(|(_, letter)| {
        let found = *letter == '%' && !escaped;
        escaped = *letter == '\\' && !escaped;
        found
    });
    let mut printed = content[..comment.map_or(content.len(), |(at, _)| at)].trim_end();
    while let Some(inner) = printed.strip_suffix('}')
        && let Some(at) = inner.rfind("\\label{")
        && !inner[at..].contains('}')
    {
        printed = printed[..at].trim_end();
    }
    printed
}

pub fn bars(folder: &Path, pdf: &Pdf, stop: &Cancel) -> Option<Bars> {
    let sync = pdf.sync.as_ref()?;
    let page_text = |page| pdf.document.text(page).wait().ok();
    let mut lines: HashMap<usize, BTreeSet<usize>> = HashMap::new();
    let mut bars = Bars::new();
    for (path, changed) in pulled(folder, stop)? {
        let Ok(source) = std::fs::read_to_string(&path) else {
            continue;
        };
        let source: Vec<&str> = source.lines().collect();
        for line in changed {
            if stop.cancelled() {
                return None;
            }
            let Some(content) = source.get(line as usize) else {
                continue;
            };
            let start = content.len() - content.trim_start().len();
            let content = printed(content.trim_start());
            if content.is_empty() || sync.pages(&path, line).is_empty() {
                continue;
            }
            let last = content
                .char_indices()
                .filter(|(_, letter)| letter.is_alphanumeric())
                .last()
                .map_or(0, |(at, _)| at);
            let find = |column: usize| {
                let position = Position {
                    line,
                    column: column as u32,
                };
                let at = Source {
                    path: &path,
                    position,
                    text: None,
                };
                sync.forward(at, None, page_text)
            };
            let Some(first) = find(start) else {
                continue;
            };
            let last = find(start + last)
                .filter(|last| last.glyph.is_some())
                .unwrap_or(first);
            if first.glyph.is_none() {
                bars.entry(first.page).or_default().push(first.rect);
            }
            if first.page == last.page {
                let Some(text) = page_text(first.page) else {
                    continue;
                };
                let found = lines_of(&first, &last, &text);
                lines.entry(first.page).or_default().extend(found);
                continue;
            }
            for (spot, begins) in [(first, true), (last, false)] {
                let Some(text) = page_text(spot.page) else {
                    continue;
                };
                let Some((start, end)) = paragraph(&spot, &text) else {
                    continue;
                };
                let other = Spot {
                    glyph: Some(if begins { end } else { start }),
                    ..spot
                };
                let found = lines_of(&spot, &other, &text);
                lines.entry(spot.page).or_default().extend(found);
            }
        }
    }
    for (page, lines) in lines {
        let Some(text) = page_text(page) else {
            continue;
        };
        bars.entry(page).or_default().extend(join(&text, &lines));
    }
    Some(bars)
}
