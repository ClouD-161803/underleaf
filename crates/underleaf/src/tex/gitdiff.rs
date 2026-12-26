use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::process::Command;

use super::fix::{fix_lines, FixResult};
use super::lexer::split_lines_with_endings;

pub fn diff_changed_lines(base: &str, current: &str) -> BTreeSet<usize> {
    let a_lines: Vec<&str> = split_lines_with_endings(base)
        .into_iter()
        .map(|(body, _)| body)
        .collect();
    let b_lines: Vec<&str> = split_lines_with_endings(current)
        .into_iter()
        .map(|(body, _)| body)
        .collect();

    let mut prefix = 0usize;
    while prefix < a_lines.len() && prefix < b_lines.len() && a_lines[prefix] == b_lines[prefix] {
        prefix += 1;
    }

    let mut suffix = 0usize;
    while prefix + suffix < a_lines.len()
        && prefix + suffix < b_lines.len()
        && a_lines[a_lines.len() - 1 - suffix] == b_lines[b_lines.len() - 1 - suffix]
    {
        suffix += 1;
    }

    let a_end = a_lines.len() - suffix;
    let b_end = b_lines.len() - suffix;

    let mut changed = BTreeSet::new();
    if prefix >= b_end {
        return changed;
    }
    if prefix >= a_end {
        for idx in prefix..b_end {
            changed.insert(idx + 1);
        }
        return changed;
    }

    let mut ids: HashMap<&str, u32> = HashMap::new();
    let mut next_id = 0u32;

    let mut a_ids = Vec::with_capacity(a_end - prefix);
    for &s in &a_lines[prefix..a_end] {
        let id = *ids.entry(s).or_insert_with(|| {
            let v = next_id;
            next_id += 1;
            v
        });
        a_ids.push(id);
    }

    let mut b_ids = Vec::with_capacity(b_end - prefix);
    for &s in &b_lines[prefix..b_end] {
        let id = *ids.entry(s).or_insert_with(|| {
            let v = next_id;
            next_id += 1;
            v
        });
        b_ids.push(id);
    }

    let mut matched_b = vec![false; b_ids.len()];
    myers_lcs(&a_ids, &b_ids, 0, &mut matched_b);

    for (rel_idx, &is_matched) in matched_b.iter().enumerate() {
        if !is_matched {
            changed.insert(prefix + rel_idx + 1);
        }
    }

    changed
}

fn find_middle_snake(a: &[u32], b: &[u32]) -> (usize, usize, usize, usize, usize) {
    let n = a.len() as isize;
    let m = b.len() as isize;
    let delta = n - m;
    let odd = (delta & 1) != 0;
    let max_d = ((n + m + 1) / 2) as usize;
    let size = 2 * max_d + 3;
    let offset = (max_d + 1) as isize;

    let mut vf = vec![0isize; size];
    let mut vb = vec![0isize; size];

    for d in 0..=max_d {
        let di = d as isize;
        let mut k = -di;
        while k <= di {
            let go_down = k == -di
                || (k != di && vf[(offset + k - 1) as usize] < vf[(offset + k + 1) as usize]);
            let x_start = if go_down {
                vf[(offset + k + 1) as usize]
            } else {
                vf[(offset + k - 1) as usize] + 1
            };
            let mut x = x_start;
            let mut y = x - k;
            while x < n && y < m && a[x as usize] == b[y as usize] {
                x += 1;
                y += 1;
            }
            vf[(offset + k) as usize] = x;

            if odd && d > 0 && k >= delta - (di - 1) && k <= delta + (di - 1) {
                let back_k = delta - k;
                let bx = n - vb[(offset + back_k) as usize];
                if x >= bx {
                    let sx = x_start.clamp(0, n) as usize;
                    let sy = (x_start - k).clamp(0, m) as usize;
                    let ex = x.clamp(0, n) as usize;
                    let ey = y.clamp(0, m) as usize;
                    return (sx, sy, ex, ey, 2 * d - 1);
                }
            }
            k += 2;
        }

        let mut k = -di;
        while k <= di {
            let go_up = k == -di
                || (k != di && vb[(offset + k - 1) as usize] < vb[(offset + k + 1) as usize]);
            let px_start = if go_up {
                vb[(offset + k + 1) as usize]
            } else {
                vb[(offset + k - 1) as usize] + 1
            };
            let mut px = px_start;
            let mut py = px - k;
            while px < n && py < m && a[(n - 1 - px) as usize] == b[(m - 1 - py) as usize] {
                px += 1;
                py += 1;
            }
            vb[(offset + k) as usize] = px;

            if !odd && k >= delta - di && k <= delta + di {
                let fwd_k = delta - k;
                let fx = vf[(offset + fwd_k) as usize];
                let bx = n - px;
                if fx >= bx {
                    let sx = (n - px).clamp(0, n) as usize;
                    let sy = (m - py).clamp(0, m) as usize;
                    let ex = (n - px_start).clamp(0, n) as usize;
                    let ey = (m - (px_start - k)).clamp(0, m) as usize;
                    return (sx, sy, ex, ey, 2 * d);
                }
            }
            k += 2;
        }
    }

    (0, 0, 0, 0, (n + m) as usize)
}

fn myers_lcs(a: &[u32], b: &[u32], b_offset: usize, matched_b: &mut [bool]) {
    if a.is_empty() || b.is_empty() {
        return;
    }

    let mut pre = 0usize;
    while pre < a.len() && pre < b.len() && a[pre] == b[pre] {
        matched_b[b_offset + pre] = true;
        pre += 1;
    }
    let mut suf = 0usize;
    while pre + suf < a.len()
        && pre + suf < b.len()
        && a[a.len() - 1 - suf] == b[b.len() - 1 - suf]
    {
        matched_b[b_offset + b.len() - 1 - suf] = true;
        suf += 1;
    }

    let a_sub = &a[pre..a.len() - suf];
    let b_sub = &b[pre..b.len() - suf];
    let sub_b_off = b_offset + pre;

    if a_sub.is_empty() || b_sub.is_empty() {
        return;
    }

    let (x, y, u, v, d) = find_middle_snake(a_sub, b_sub);
    if d == 0 {
        for idx in 0..b_sub.len() {
            matched_b[sub_b_off + idx] = true;
        }
        return;
    }

    let diag_len = (u.saturating_sub(x)).min(v.saturating_sub(y));
    for k in 0..diag_len {
        if y + k < b_sub.len() && x + k < a_sub.len() && a_sub[x + k] == b_sub[y + k] {
            matched_b[sub_b_off + y + k] = true;
        }
    }

    let left_shrink = x < a_sub.len() || y < b_sub.len();
    if x > 0 && y > 0 && left_shrink {
        myers_lcs(&a_sub[..x], &b_sub[..y], sub_b_off, matched_b);
    }
    let right_shrink = u > 0 || v > 0;
    if u < a_sub.len() && v < b_sub.len() && right_shrink {
        myers_lcs(&a_sub[u..], &b_sub[v..], sub_b_off + v, matched_b);
    }
}

fn git_cmd(dir: &Path) -> Command {
    let mut cmd = Command::new("git");
    cmd.arg("-C")
        .arg(dir)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null");
    cmd
}

fn canonical_file_path(file: &Path) -> Option<PathBuf> {
    if let Ok(canon) = std::fs::canonicalize(file) {
        return Some(canon);
    }
    let parent = file.parent()?;
    let name = file.file_name()?;
    let canon_parent = std::fs::canonicalize(parent).ok()?;
    Some(canon_parent.join(name))
}

fn rel_path_unix(path: &Path) -> String {
    path.components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join("/")
}

pub fn changed_lines_since_head(file: &Path, buffer: &str) -> BTreeSet<usize> {
    let Some(canon_file) = canonical_file_path(file) else {
        return BTreeSet::new();
    };
    let Some(canon_parent) = canon_file.parent() else {
        return BTreeSet::new();
    };

    let Ok(top_out) = git_cmd(canon_parent)
        .args(["rev-parse", "--show-toplevel"])
        .output()
    else {
        return BTreeSet::new();
    };
    if !top_out.status.success() {
        return BTreeSet::new();
    }
    let top_str = String::from_utf8_lossy(&top_out.stdout).trim().to_string();
    let Ok(canon_top) = std::fs::canonicalize(&top_str) else {
        return BTreeSet::new();
    };
    let Ok(rel) = canon_file.strip_prefix(&canon_top) else {
        return BTreeSet::new();
    };
    let rel_git = rel_path_unix(rel);

    let Ok(head_check) = git_cmd(&canon_top)
        .args(["rev-parse", "--verify", "HEAD"])
        .output()
    else {
        return BTreeSet::new();
    };
    if !head_check.status.success() {
        return BTreeSet::new();
    }

    let spec = format!("HEAD:{}", rel_git);
    let Ok(show_out) = git_cmd(&canon_top).args(["show", &spec]).output() else {
        return BTreeSet::new();
    };

    if show_out.status.success() {
        let Ok(head_text) = String::from_utf8(show_out.stdout) else {
            return BTreeSet::new();
        };
        return diff_changed_lines(&head_text, buffer);
    }

    let Ok(ls_out) = git_cmd(&canon_top)
        .args(["ls-files", "--error-unmatch", "--", &rel_git])
        .output()
    else {
        return BTreeSet::new();
    };
    if ls_out.status.success() {
        let count = split_lines_with_endings(buffer).len();
        return (1..=count).collect();
    }

    BTreeSet::new()
}

pub fn fix_buffer_for_file(file: &Path, buffer: &str) -> FixResult {
    let changed = changed_lines_since_head(file, buffer);
    if changed.is_empty() {
        return FixResult {
            text: buffer.to_string(),
            fixes: 0,
        };
    }
    fix_lines(buffer, &changed)
}
