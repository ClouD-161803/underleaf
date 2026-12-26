use super::Position;

const SEARCH: usize = 4_000_000;

pub(super) fn follow(from: &str, to: &str, position: Position) -> Position {
    if from == to {
        return position;
    }
    let split = |text| str::split(text, '\n').map(|line| line.strip_suffix('\r').unwrap_or(line));
    let old: Vec<&str> = split(from).collect();
    let new: Vec<&str> = split(to).collect();
    let line = (position.line as usize).min(old.len() - 1);
    let head = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
    if line < head {
        return position;
    }
    let tail = old[head..]
        .iter()
        .rev()
        .zip(new[head..].iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    if line >= old.len() - tail {
        return Position {
            line: (line + new.len() - old.len()) as u32,
            column: position.column,
        };
    }
    let a = &old[head..old.len() - tail];
    let b = &new[head..new.len() - tail];
    if b.is_empty() {
        return Position {
            line: head.min(new.len() - 1) as u32,
            column: 0,
        };
    }
    let target = pair(a, b, line - head);
    match target {
        Ok(at) => Position {
            line: (head + at) as u32,
            column: position.column,
        },
        Err((start, end)) => {
            let candidates = &b[start..end.max(start)];
            let best = candidates.iter().enumerate().max_by_key(|(at, text)| {
                let near = (start + at).abs_diff(line - head);
                (shared(old[line], text), std::cmp::Reverse(near))
            });
            match best {
                Some((at, text)) => Position {
                    line: (head + start + at) as u32,
                    column: column(old[line], text, position.column as usize) as u32,
                },
                None => Position {
                    line: (head + start).min(new.len() - 1) as u32,
                    column: 0,
                },
            }
        }
    }
}

fn pair(a: &[&str], b: &[&str], line: usize) -> Result<usize, (usize, usize)> {
    if a.len() * b.len() > SEARCH {
        let at = line * b.len() / a.len();
        return Err((at.saturating_sub(20), (at + 20).min(b.len())));
    }
    let width = b.len() + 1;
    let mut table = vec![0u32; (a.len() + 1) * width];
    for i in (0..a.len()).rev() {
        for j in (0..b.len()).rev() {
            table[i * width + j] = if a[i] == b[j] && !a[i].trim().is_empty() {
                table[(i + 1) * width + j + 1] + 1
            } else {
                table[(i + 1) * width + j].max(table[i * width + j + 1])
            };
        }
    }
    let (mut i, mut j) = (0, 0);
    let mut start = 0;
    while i < a.len() && j < b.len() {
        if a[i] == b[j] && !a[i].trim().is_empty() {
            if i == line {
                return Ok(j);
            }
            if i > line {
                return Err((start, j));
            }
            i += 1;
            j += 1;
            start = j;
        } else if table[(i + 1) * width + j] >= table[i * width + j + 1] {
            i += 1;
        } else {
            j += 1;
        }
    }
    Err((start, b.len()))
}

fn shared(a: &str, b: &str) -> usize {
    let head = a.bytes().zip(b.bytes()).take_while(|(a, b)| a == b).count();
    let rest = a.len().min(b.len()) - head;
    let tail = a
        .bytes()
        .rev()
        .zip(b.bytes().rev())
        .take(rest)
        .take_while(|(a, b)| a == b)
        .count();
    head + tail
}

fn column(from: &str, to: &str, column: usize) -> usize {
    let head = from
        .bytes()
        .zip(to.bytes())
        .take_while(|(a, b)| a == b)
        .count();
    let at = if column < head || column == from.len() && column == head {
        column
    } else {
        let left = from.len().saturating_sub(column);
        let rest = from.len().min(to.len()) - head;
        let tail = from
            .bytes()
            .rev()
            .zip(to.bytes().rev())
            .take(rest)
            .take_while(|(a, b)| a == b)
            .count();
        if left <= tail { to.len() - left } else { head }
    };
    let mut at = at.min(to.len());
    while !to.is_char_boundary(at) {
        at -= 1;
    }
    at
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(line: u32, column: u32) -> Position {
        Position { line, column }
    }

    #[test]
    fn follows_the_lines_of_an_edited_text() {
        let old = "a\nb\nc one two\nd\ne";
        assert_eq!(
            follow(old, "a\nx\ny\nb\nc one two\nd\ne", at(2, 3)),
            at(4, 3)
        );
        assert_eq!(
            follow(old, "a\nb\nc one more two\nd\ne", at(2, 6)),
            at(2, 11)
        );
        assert_eq!(follow(old, "a\nb\nc one two\nd\ne", at(2, 6)), at(2, 6));
        assert_eq!(follow(old, "a\nd\ne", at(2, 3)), at(1, 0));
        assert_eq!(follow(old, "", at(2, 3)), at(0, 0));
    }

    #[test]
    fn follows_between_two_kinds_of_line_ends() {
        let old = "a\n\nb\n\nc\n\nd";
        let new = "new\na\n\nb\n\nc\n\nd".replace('\n', "\r\n");
        for line in 0..7 {
            assert_eq!(follow(old, &new, at(line, 1)), at(line + 1, 1));
            assert_eq!(follow(&new, old, at(line + 1, 1)), at(line, 1));
        }
    }

    #[test]
    fn takes_the_nearest_of_equal_lines() {
        let old = "a\nkeep\n1\nb";
        let new = "c\nd\ne\nf\nkeep\n2\n3\n4\n5\n6";
        assert_eq!(follow(old, new, at(2, 0)), at(5, 0));
    }

    #[test]
    fn follows_between_two_edits() {
        let old = "a\nb\nkeep\nc\nd";
        assert_eq!(follow(old, "a\nb1\nb2\nkeep\nc1\nd", at(2, 2)), at(3, 2));
    }
}
