use std::collections::HashMap;

use super::parse::{Kind, Record};
use super::source::{Atom, GROUP, Source, Style};
use super::symbols::fold;
use crate::page::{PageText, Rect};

const UNKNOWN: char = '\0';
const GRAM: usize = 7;
const CELLS: usize = 12_000_000;
const LOW: i32 = i32::MIN / 4;

#[derive(Clone, Copy, Debug)]
pub(super) struct Hit {
    pub source: u32,
    pub start: u32,
    pub end: u32,
    pub exact: bool,
    pub direct: bool,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Ink {
    ch: char,
    upper: bool,
    gap: bool,
    pub glyph: u32,
    pub hit: Option<Hit>,
    pub loose: bool,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Hint {
    pub file: u32,
    pub low: u32,
    pub high: u32,
    record: u32,
    sure: bool,
    loose: bool,
}

#[derive(Debug)]
pub(super) struct PageMap {
    pub inks: Vec<Ink>,
    pub parts: Vec<(u32, u32)>,
    pub hints: Vec<Option<Hint>>,
    pub places: Vec<(u32, u32, u32, u32)>,
}

pub(super) enum File {
    Source(usize),
    Bibliography(Vec<(usize, u32, u32)>),
    Contents(Vec<(usize, u32, u32)>),
    Derived,
}

pub(super) struct Context<'a> {
    pub sources: &'a [Source],
    pub files: &'a HashMap<u32, File>,
    pub grams: &'a dyn Fn() -> &'a Grams,
}

#[derive(Debug, Default)]
pub(super) struct Grams {
    places: HashMap<u64, Vec<(u32, u32)>>,
    headings: HashMap<String, Vec<(u32, u32)>>,
}

impl Grams {
    pub fn new(sources: &[Source]) -> Self {
        let mut places: HashMap<u64, Vec<(u32, u32)>> = HashMap::new();
        let mut headings: HashMap<String, Vec<(u32, u32)>> = HashMap::new();
        for (index, source) in sources.iter().enumerate() {
            let chars: Vec<char> = source.atoms.iter().map(|atom| atom.ch).collect();
            for (at, gram) in chars.windows(GRAM).enumerate() {
                places
                    .entry(hash(gram))
                    .or_default()
                    .push((index as u32, at as u32));
            }
            for (start, end) in source.headings.iter().copied() {
                let title = chars[start as usize..end as usize].iter().collect();
                headings
                    .entry(title)
                    .or_default()
                    .push((index as u32, start));
            }
        }
        Self { places, headings }
    }
}

fn hash(chars: &[char]) -> u64 {
    chars.iter().fold(0xcbf2_9ce4_8422_2325, |hash, ch| {
        (hash ^ *ch as u64).wrapping_mul(0x0100_0000_01b3)
    })
}

struct Task {
    source: usize,
    inks: Vec<u32>,
    bands: Vec<(u32, u32)>,
    direct: bool,
}

impl PageMap {
    pub fn new(text: &PageText, records: &[Record], context: &Context<'_>) -> Self {
        let mut order: Vec<u32> = (0..text.glyphs.len() as u32).collect();
        order.sort_by_key(|index| text.glyphs[*index as usize].order);
        let mut inks = read_inks(text, &order);
        let mut parts = vec![(0, 0); text.glyphs.len()];
        for (index, ink) in inks.iter().enumerate() {
            let part = &mut parts[ink.glyph as usize];
            if part.1 == 0 {
                part.0 = index as u32;
            }
            part.1 += 1;
        }
        let hints = find_hints(text, &order, records, context);
        for ink in &mut inks {
            ink.loose = hints[ink.glyph as usize].is_some_and(|hint| hint.loose);
        }
        let mut matched: Vec<Option<(u32, u32)>> = vec![None; inks.len()];
        for task in plan(&inks, &hints, context) {
            solve(&task, &mut inks, &mut matched, context.sources);
        }
        entries(&mut inks, &mut matched, &hints, context);
        search(text, &mut inks, &mut matched, &hints, context);
        let mut places: Vec<(u32, u32, u32, u32)> = inks
            .iter()
            .enumerate()
            .filter_map(|(index, ink)| {
                let hit = ink.hit?;
                Some((hit.source, hit.start, hit.end, index as u32))
            })
            .collect();
        places.sort_unstable();
        Self {
            inks,
            parts,
            hints,
            places,
        }
    }

    pub fn starts_word(&self, ink: usize) -> bool {
        self.inks[ink].gap
    }
}

fn read_inks(text: &PageText, order: &[u32]) -> Vec<Ink> {
    let mut inks = Vec::with_capacity(order.len());
    let mut last: Option<usize> = None;
    let mut space = true;
    for &index in order {
        let glyph = &text.glyphs[index as usize];
        if !glyph.text.is_empty() && glyph.text.chars().all(char::is_whitespace) {
            space = true;
            continue;
        }
        let mut gap = space;
        if let Some(last) = last {
            let before = &text.glyphs[last];
            let size = glyph.size.max(before.size).max(1.0);
            let step = glyph.rect.x0 - before.rect.x1;
            gap |= step > 0.16 * size
                || step < -1.5 * size
                || (glyph.baseline - before.baseline).abs() > 0.9 * size;
        }
        space = false;
        last = Some(index as usize);
        let known = glyph
            .text
            .chars()
            .any(|ch| !matches!(ch, '\u{e000}'..='\u{f8ff}' | '\u{fffd}' | '\0'..='\u{1f}'));
        if !known {
            inks.push(Ink {
                ch: UNKNOWN,
                upper: false,
                gap,
                glyph: index,
                hit: None,
                loose: false,
            });
            continue;
        }
        for ch in glyph.text.chars() {
            fold(ch, |ch, upper| {
                inks.push(Ink {
                    ch,
                    upper,
                    gap: std::mem::take(&mut gap),
                    glyph: index,
                    hit: None,
                    loose: false,
                });
            });
        }
        space |= gap;
    }
    inks
}

fn find_hints(
    text: &PageText,
    order: &[u32],
    records: &[Record],
    context: &Context<'_>,
) -> Vec<Option<Hint>> {
    let mut strong: Vec<u32> = Vec::new();
    let mut weak: Vec<u32> = Vec::new();
    for (index, record) in records.iter().enumerate() {
        if !context.files.contains_key(&record.input) || record.line == 0 {
            continue;
        }
        match record.kind {
            Kind::Glue | Kind::Kern | Kind::Math => strong.push(index as u32),
            Kind::Current => weak.push(index as u32),
            _ => {}
        }
    }
    let by_place = |a: &u32, b: &u32| {
        let (a, b) = (&records[*a as usize], &records[*b as usize]);
        a.y.total_cmp(&b.y).then(a.x.total_cmp(&b.x))
    };
    strong.sort_by(by_place);
    weak.sort_by(by_place);
    let around = |list: &[u32], x0: f32, x1: f32, y: f32| {
        let start = list.partition_point(|index| records[*index as usize].y < y - 0.4);
        let mut before: Option<(f32, u32)> = None;
        let mut after: Option<(f32, u32)> = None;
        for &index in &list[start..] {
            let record = &records[index as usize];
            if record.y > y + 0.4 {
                break;
            }
            let left = x0 + 0.4 - record.x;
            let right = record.x - x1 + 0.4;
            if left >= 0.0 && before.is_none_or(|(best, _)| left <= best) {
                before = Some((left, index));
            }
            if right >= 0.0 && after.is_none_or(|(best, _)| right < best) {
                after = Some((right, index));
            }
        }
        (before, after)
    };
    let mut hints: Vec<Option<Hint>> = vec![None; text.glyphs.len()];
    let mut last: Option<u32> = None;
    for &index in order {
        let glyph = &text.glyphs[index as usize];
        let (before, after) = around(&strong, glyph.rect.x0, glyph.rect.x1, glyph.baseline);
        let line = |index: u32| {
            (
                records[index as usize].input,
                records[index as usize].line - 1,
            )
        };
        let hint = |a: u32, b: u32, record: u32, sure: bool| {
            let (file, first) = line(a);
            let second = line(b).1;
            Some(Hint {
                file,
                low: first.min(second),
                high: first.max(second),
                record,
                sure,
                loose: false,
            })
        };
        hints[index as usize] = match (before, after) {
            (Some((left, a)), Some((right, b))) => {
                if line(a).0 == line(b).0 && a.abs_diff(b) < 60 {
                    hint(a, b, b, true)
                } else if last.map_or(left < right, |last| a.abs_diff(last) <= b.abs_diff(last)) {
                    hint(a, a, a, false)
                } else {
                    hint(b, b, b, false)
                }
            }
            (Some((left, a)), None) if left < 200.0 => hint(a, a, a, false),
            (None, Some((right, b))) if right < 200.0 => hint(b, b, b, false),
            _ => match around(&weak, glyph.rect.x0, glyph.rect.x1, glyph.baseline) {
                (_, Some((right, b))) if right < 200.0 => hint(b, b, b, false),
                _ => None,
            },
        };
        last = hints[index as usize].map(|hint| hint.record).or(last);
    }
    fill_hints(text, order, records, context, &mut hints);
    hints
}

fn enclosing(rect: &Rect, records: &[Record], context: &Context<'_>) -> Option<Hint> {
    let (x, y) = ((rect.x0 + rect.x1) / 2.0, (rect.y0 + rect.y1) / 2.0);
    let mut best: Option<(f32, usize)> = None;
    for (index, record) in records.iter().enumerate() {
        let inside = matches!(record.kind, Kind::Horizontal | Kind::Vertical)
            && record.line > 0
            && record.x <= x
            && x <= record.x + record.width
            && record.y - record.height <= y
            && y <= record.y + record.depth
            && matches!(context.files.get(&record.input), Some(File::Source(_)));
        let area = record.width * (record.height + record.depth);
        if inside && best.is_none_or(|(other, _)| area < other) {
            best = Some((area, index));
        }
    }
    let (_, index) = best?;
    let line = records[index].line - 1;
    Some(Hint {
        file: records[index].input,
        low: line,
        high: line,
        record: index as u32,
        sure: true,
        loose: true,
    })
}

fn fill_hints(
    text: &PageText,
    order: &[u32],
    records: &[Record],
    context: &Context<'_>,
    hints: &mut [Option<Hint>],
) {
    let mut at = 0;
    let mut before: Option<Hint> = None;
    while at < order.len() {
        if let Some(hint) = hints[order[at] as usize] {
            before = Some(hint);
            at += 1;
            continue;
        }
        let mut end = at;
        while end < order.len() && hints[order[end] as usize].is_none() {
            end += 1;
        }
        let after = order.get(end).and_then(|index| hints[*index as usize]);
        let start = before.map_or(0, |hint| hint.record as usize);
        let stop = after.map_or(records.len(), |hint| hint.record as usize + 1);
        let mut lines: HashMap<u32, (usize, u32, u32)> = HashMap::new();
        for record in records.get(start..stop.max(start)).unwrap_or_default() {
            if record.line > 0 && context.files.contains_key(&record.input) {
                let line = record.line - 1;
                let entry = lines.entry(record.input).or_insert((0, line, line));
                entry.0 += 1;
                entry.1 = entry.1.min(line);
                entry.2 = entry.2.max(line);
            }
        }
        let filled = lines
            .into_iter()
            .max_by_key(|(file, (count, _, _))| (*count, *file))
            .map(|(file, (_, low, high))| Hint {
                file,
                low,
                high,
                record: start as u32,
                sure: false,
                loose: false,
            })
            .or(before)
            .or(after);
        let wide = filled.is_some_and(|hint| hint.high - hint.low > 10);
        for index in &order[at..end] {
            let boxed = (wide || end - at >= 12)
                .then(|| enclosing(&text.glyphs[*index as usize].rect, records, context))
                .flatten();
            hints[*index as usize] = boxed.or(filled);
        }
        at = end;
    }
}

fn bands(hint: &Hint, context: &Context<'_>, reach: usize) -> Option<(usize, (u32, u32), bool)> {
    match context.files.get(&hint.file)? {
        File::Source(index) => {
            let source = &context.sources[*index];
            let slack = if hint.sure { 0 } else { 1 };
            let band = source.band(hint.low as usize, hint.high as usize, slack, reach);
            Some((*index, band, true))
        }
        File::Contents(lines) => {
            let line = lines.get(hint.high as usize)?;
            (line.2 > line.1).then_some((line.0, (line.1, line.2), false))
        }
        File::Bibliography(lines) => {
            let line = lines.get(hint.high as usize).or(lines.last())?;
            (line.2 > line.1).then_some((line.0, (line.1, line.2), true))
        }
        File::Derived => None,
    }
}

impl Task {
    fn reach(&self, ink: usize) -> u32 {
        self.bands[(ink + 1).min(self.bands.len() - 1)].1
    }

    fn cells(&self) -> usize {
        (0..self.bands.len())
            .map(|ink| (self.reach(ink) - self.bands[ink].0) as usize + 1)
            .sum()
    }
}

fn plan(inks: &[Ink], hints: &[Option<Hint>], context: &Context<'_>) -> Vec<Task> {
    for reach in [GROUP, 40] {
        let tasks = tasks(inks, hints, context, reach);
        if tasks.iter().map(Task::cells).sum::<usize>() <= CELLS {
            return tasks;
        }
    }
    tasks(inks, hints, context, 0)
}

fn tasks(inks: &[Ink], hints: &[Option<Hint>], context: &Context<'_>, reach: usize) -> Vec<Task> {
    let mut tasks: Vec<Task> = Vec::new();
    let mut open = false;
    let mut limit = 0u32;
    for (index, ink) in inks.iter().enumerate() {
        let found = hints[ink.glyph as usize].and_then(|hint| bands(&hint, context, reach));
        let Some((source, band, direct)) = found.filter(|(_, band, _)| band.1 > band.0) else {
            continue;
        };
        if let (true, Some(task)) = (open, tasks.last_mut()) {
            let last = task.bands.last().copied().unwrap_or_default();
            if task.source == source && band.1 > last.0 && band.0 < limit {
                limit = limit.max(band.1);
                task.inks.push(index as u32);
                task.bands.push(band);
                continue;
            }
        }
        limit = band.1;
        open = true;
        tasks.push(Task {
            source,
            inks: vec![index as u32],
            bands: vec![band],
            direct,
        });
    }
    for task in &mut tasks {
        let bands = &mut task.bands;
        for i in 1..bands.len() {
            bands[i].1 = bands[i].1.max(bands[i - 1].1);
        }
        for i in (1..bands.len()).rev() {
            bands[i - 1].0 = bands[i - 1].0.min(bands[i].0);
        }
    }
    tasks
}

fn score(ink: &Ink, atom: &Atom) -> i32 {
    if ink.ch == UNKNOWN {
        return if atom.math && !atom.ch.is_alphanumeric() {
            5
        } else {
            LOW
        };
    }
    if ink.ch != atom.ch {
        return LOW;
    }
    let case = if ink.upper == atom.upper { 10 } else { 6 };
    case + match (ink.gap, atom.gap) {
        (true, true) => 4,
        (false, false) => 0,
        _ => -1,
    }
}

fn solve(task: &Task, inks: &mut [Ink], matched: &mut [Option<(u32, u32)>], sources: &[Source]) {
    let count = task.inks.len();
    let atoms = &sources[task.source].atoms;
    let bands = &task.bands;
    let cells = task.cells();
    if cells > CELLS {
        return;
    }
    const RUN: i32 = 7;
    let mut offsets = Vec::with_capacity(count + 1);
    let mut trace: Vec<u8> = Vec::with_capacity(cells);
    let (mut low, high) = bands[0];
    let width = (high - low) as usize + 1;
    let mut run = vec![LOW; width];
    let mut gap = vec![0i32; width];
    for i in 0..count {
        let ink = &inks[task.inks[i] as usize];
        let (next_low, next_high) = bands[i];
        let width = (task.reach(i) - next_low) as usize + 1;
        let mut next_run = vec![LOW; width];
        let mut next_gap = vec![LOW; width];
        offsets.push(trace.len());
        let row = trace.len();
        trace.resize(row + width, 0);
        let row = &mut trace[row..];
        let old = |values: &[i32], j: u32| -> i32 {
            j.checked_sub(low)
                .and_then(|at| values.get(at as usize))
                .copied()
                .unwrap_or(LOW)
        };
        for k in 0..width {
            let j = next_low + k as u32;
            let mut from = 0u8;
            if j > next_low && j <= next_high {
                let points = score(ink, &atoms[j as usize - 1]);
                if points > LOW {
                    let stay = old(&run, j - 1) + RUN;
                    let enter = old(&gap, j - 1);
                    if stay >= enter {
                        from |= 1;
                    }
                    next_run[k] = stay.max(enter).max(LOW) + points;
                }
            }
            let mut best = old(&run, j) - 9;
            let mut kind = 0u8;
            let other = old(&gap, j) - 3;
            if other > best {
                best = other;
                kind = 1;
            }
            if k > 0 {
                let other = next_run[k - 1] - 6;
                if other > best {
                    best = other;
                    kind = 2;
                }
                let other = next_gap[k - 1] - 1;
                if other > best {
                    best = other;
                    kind = 3;
                }
            }
            next_gap[k] = best.max(LOW);
            row[k] = from | (kind << 1);
        }
        run = next_run;
        gap = next_gap;
        low = next_low;
    }
    let best = |values: &[i32]| {
        values
            .iter()
            .enumerate()
            .max_by_key(|(k, value)| (**value, std::cmp::Reverse(*k)))
            .map(|(k, value)| (*value, k))
            .unwrap_or((LOW, 0))
    };
    let (run_best, run_at) = best(&run);
    let (gap_best, gap_at) = best(&gap);
    let mut in_run = run_best >= gap_best;
    let mut j = low + if in_run { run_at } else { gap_at } as u32;
    let mut found: Vec<Option<u32>> = vec![None; count];
    let mut i = count;
    while i > 0 {
        let row = i - 1;
        let Some(k) = j.checked_sub(bands[row].0) else {
            break;
        };
        let cell = trace[offsets[row] + k as usize];
        if in_run {
            found[row] = Some(j - 1);
            in_run = cell & 1 == 1;
            j -= 1;
            i -= 1;
        } else {
            match cell >> 1 {
                0 => {
                    in_run = true;
                    i -= 1;
                }
                1 => i -= 1,
                2 => {
                    in_run = true;
                    j -= 1;
                }
                _ => j -= 1,
            }
        }
    }
    keep(task, inks, &mut found);
    words(task, inks, &mut found, bands, atoms);
    let source = task.source as u32;
    for (i, atom) in found.iter().enumerate() {
        if let Some(atom) = atom {
            let index = task.inks[i] as usize;
            let place = &atoms[*atom as usize];
            matched[index] = Some((source, *atom));
            inks[index].hit = Some(Hit {
                source,
                start: place.start,
                end: place.end,
                exact: true,
                direct: task.direct && !inks[index].loose,
            });
        }
    }
    bridge(task, inks, matched, &found, atoms);
}

fn keep(task: &Task, inks: &[Ink], found: &mut [Option<u32>]) {
    let count = found.len();
    let mut sums = vec![0u32; count + 1];
    for i in 0..count {
        let joined = found[i].is_some_and(|atom| {
            (i > 0 && found[i - 1].is_some_and(|other| atom.abs_diff(other) <= 2))
                || (i + 1 < count && found[i + 1].is_some_and(|other| atom.abs_diff(other) <= 2))
                || !inks[task.inks[i] as usize].ch.is_alphabetic()
        });
        sums[i + 1] = sums[i] + joined as u32;
    }
    let weak: Vec<bool> = (0..count)
        .map(|i| {
            let start = i.saturating_sub(5);
            let end = (i + 6).min(count);
            let share = if inks[task.inks[i] as usize].loose {
                2
            } else {
                1
            };
            ((sums[end] - sums[start]) as usize * 3) < (end - start) * share
        })
        .collect();
    for (atom, weak) in found.iter_mut().zip(weak) {
        if weak {
            *atom = None;
        }
    }
}

fn words(
    task: &Task,
    inks: &[Ink],
    found: &mut [Option<u32>],
    bands: &[(u32, u32)],
    atoms: &[Atom],
) {
    let count = found.len();
    let mut used: Option<Vec<bool>> = None;
    let start = bands[0].0;
    let mut i = 0;
    while i < count {
        let mut end = i + 1;
        while end < count && !inks[task.inks[end] as usize].gap {
            end += 1;
        }
        let missing = (i..end).filter(|at| found[*at].is_none()).count();
        if missing * 2 > end - i && !inks[task.inks[i] as usize].loose {
            let mut a = i;
            let mut b = end;
            let letter = |at: usize| inks[task.inks[at] as usize].ch.is_alphanumeric();
            while a < b && !letter(a) {
                a += 1;
            }
            while b > a && !letter(b - 1) {
                b -= 1;
            }
            let length = b - a;
            if length >= 2 {
                let used = used.get_or_insert_with(|| {
                    let mut used = vec![false; (bands[count - 1].1 - start) as usize];
                    for atom in found.iter().flatten() {
                        used[(atom - start) as usize] = true;
                    }
                    used
                });
                let (low, high) = bands[a];
                let around = found[..a].iter().rev().take(200).flatten().next().copied();
                let around = around.unwrap_or(low);
                let mut best: Option<(u32, u32)> = None;
                for at in low..high.saturating_sub(length as u32 - 1) {
                    let same = (0..length).all(|k| {
                        let atom = at as usize + k;
                        atoms[atom].ch == inks[task.inks[a + k] as usize].ch
                            && !used[atom - start as usize]
                    });
                    let whole = same
                        && atoms[at as usize].gap
                            | (at == 0 || !atoms[at as usize - 1].ch.is_alphanumeric())
                        && atoms
                            .get(at as usize + length)
                            .is_none_or(|next| next.gap || !next.ch.is_alphanumeric());
                    if whole {
                        let distance = at.abs_diff(around);
                        if best.is_none_or(|(other, _)| distance < other) {
                            best = Some((distance, at));
                        }
                    }
                }
                if let Some((_, at)) = best {
                    for k in 0..length {
                        found[a + k] = Some(at + k as u32);
                        used[(at - start) as usize + k] = true;
                    }
                }
            }
        }
        i = end;
    }
}

fn bridge(
    task: &Task,
    inks: &mut [Ink],
    matched: &[Option<(u32, u32)>],
    found: &[Option<u32>],
    atoms: &[Atom],
) {
    let count = found.len();
    let mut i = 1;
    while i < count {
        if found[i].is_some() {
            i += 1;
            continue;
        }
        let mut end = i;
        while end < count && found[end].is_none() {
            end += 1;
        }
        if let (Some(before), Some(after)) = (found[i - 1], found.get(end).copied().flatten()) {
            let missing = end - i;
            if after > before && (after - before - 1) as usize == missing && missing <= 4 {
                for k in 0..missing {
                    let index = task.inks[i + k] as usize;
                    if matched[index].is_none() {
                        let atom = &atoms[before as usize + 1 + k];
                        inks[index].hit = Some(Hit {
                            source: task.source as u32,
                            start: atom.start,
                            end: atom.end,
                            exact: inks[index].ch == UNKNOWN,
                            direct: task.direct && !inks[index].loose,
                        });
                    }
                }
            }
        }
        i = end.max(i + 1);
    }
}

fn search(
    text: &PageText,
    inks: &mut [Ink],
    matched: &mut [Option<(u32, u32)>],
    hints: &[Option<Hint>],
    context: &Context<'_>,
) {
    let count = inks.len();
    let mut i = 0;
    while i < count {
        if inks[i].hit.is_some() {
            i += 1;
            continue;
        }
        let mut end = i + 1;
        let mut last = i;
        while end < count && end - last <= 3 {
            if inks[end].hit.is_none() {
                last = end;
            }
            end += 1;
        }
        let end = last + 1;
        if end - i > GRAM {
            find_run(i, end, inks, matched, hints, context);
        }
        if inks[i..end].iter().all(|ink| ink.hit.is_none()) {
            find_head(text, &mut inks[i..end], hints, context);
        }
        i = end;
    }
}

fn find_head(text: &PageText, inks: &mut [Ink], hints: &[Option<Hint>], context: &Context<'_>) {
    let letter = |ink: &Ink| ink.ch.is_alphabetic();
    let Some(from) = inks.iter().position(letter) else {
        return;
    };
    let to = inks.iter().rposition(letter).map_or(from, |at| at + 1);
    let line = text.glyphs[inks[from].glyph as usize].baseline;
    let mut lines = text.glyphs.iter().map(|glyph| glyph.baseline - line);
    if to - from < 3 || !(lines.clone().all(|y| y > -2.0) || lines.all(|y| y < 2.0)) {
        return;
    }
    let title: String = inks[from..to].iter().map(|ink| ink.ch).collect();
    let Some(places) = (context.grams)().headings.get(&title) else {
        return;
    };
    let anchor = hints[inks[from].glyph as usize].and_then(|hint| bands(&hint, context, 0));
    let before = |place: &&(u32, u32)| {
        anchor.is_some_and(|(home, band, _)| home == place.0 as usize && place.1 <= band.1)
    };
    let (source, start) = *places.iter().rev().find(before).unwrap_or(&places[0]);
    let atoms = &context.sources[source as usize].atoms[start as usize..];
    for (ink, atom) in inks[from..to].iter_mut().zip(atoms) {
        ink.hit = Some(Hit {
            source,
            start: atom.start,
            end: atom.end,
            exact: true,
            direct: false,
        });
    }
}

fn entries(
    inks: &mut [Ink],
    matched: &mut [Option<(u32, u32)>],
    hints: &[Option<Hint>],
    context: &Context<'_>,
) {
    let run: Vec<u32> = (0..inks.len())
        .filter(|index| {
            hints[inks[*index].glyph as usize]
                .is_some_and(|hint| prints_bibliography(&hint, context))
        })
        .map(|index| index as u32)
        .collect();
    if run.len() < GRAM {
        return;
    }
    let mut ranges: Vec<(u32, u32, u32)> = Vec::new();
    for (index, source) in context.sources.iter().enumerate() {
        if source.style == Style::Bib {
            let all = source.entries.values().filter(|(start, end)| end > start);
            ranges.extend(all.map(|(start, end)| (index as u32, *start, *end)));
        }
    }
    ranges.sort_unstable();
    let grams = (context.grams)();
    let chars: Vec<char> = run.iter().map(|index| inks[*index as usize].ch).collect();
    let votes: Vec<Vec<u32>> = chars
        .windows(GRAM)
        .map(|gram| {
            let places = grams.places.get(&hash(gram)).map_or(&[][..], Vec::as_slice);
            let mut found: Vec<u32> = places
                .iter()
                .take(40)
                .filter_map(|(source, atom)| {
                    let at = ranges.partition_point(|range| (range.0, range.1) <= (*source, *atom));
                    let range = ranges.get(at.checked_sub(1)?)?;
                    (range.0 == *source && *atom < range.2).then_some(at as u32 - 1)
                })
                .collect();
            found.sort_unstable();
            found.dedup();
            found
        })
        .collect();
    let mut spans: Vec<(u32, usize, usize)> = Vec::new();
    let mut at = 0;
    while at < votes.len() {
        if let Some(span) = spans.last_mut()
            && votes[at].contains(&span.0)
        {
            span.2 = at + GRAM;
            at += 1;
            continue;
        }
        let mut counts: HashMap<u32, usize> = HashMap::new();
        for found in &votes[at..(at + 40).min(votes.len())] {
            for entry in found {
                *counts.entry(*entry).or_default() += 1;
            }
        }
        let best = votes[at]
            .iter()
            .map(|entry| (counts[entry], std::cmp::Reverse(*entry)))
            .max();
        match best {
            Some((count, entry)) if count >= 5 => spans.push((entry.0, at, at + GRAM)),
            _ => {}
        }
        at += 1;
    }
    let mut start = 0;
    for index in 0..spans.len() {
        let (entry, _, last) = spans[index];
        let end = match spans.get(index + 1) {
            Some((next, first, _)) => {
                let sides = [ranges[entry as usize], ranges[*next as usize]];
                border(&run, last, *first, inks, sides, context.sources)
            }
            None => run.len(),
        };
        let (source, low, high) = ranges[entry as usize];
        if end > start {
            let task = Task {
                source: source as usize,
                inks: run[start..end].to_vec(),
                bands: vec![(low, high); end - start],
                direct: true,
            };
            solve(&task, inks, matched, context.sources);
        }
        start = end.max(start);
    }
}

fn border(
    run: &[u32],
    low: usize,
    high: usize,
    inks: &[Ink],
    sides: [(u32, u32, u32); 2],
    sources: &[Source],
) -> usize {
    let words = sides.map(|(source, start, end)| {
        let mut words: Vec<String> = vec![String::new()];
        for atom in &sources[source as usize].atoms[start as usize..end as usize] {
            if atom.gap || !atom.ch.is_alphanumeric() {
                words.push(String::new());
            }
            if let Some(word) = words.last_mut().filter(|_| atom.ch.is_alphanumeric()) {
                word.push(atom.ch);
            }
        }
        words
    });
    let mut starts: Vec<(usize, i32)> = Vec::new();
    let mut at = low;
    while at < high.min(run.len()) {
        let mut end = at + 1;
        while end < high && !inks[run[end] as usize].gap {
            end += 1;
        }
        let word: String = run[at..end]
            .iter()
            .map(|index| inks[*index as usize].ch)
            .filter(|ch| ch.is_alphanumeric())
            .collect();
        let inside = |side: usize| !word.is_empty() && words[side].contains(&word);
        let lead = inks[run[at] as usize].ch == '[' && end - at <= 5;
        let gain = inside(1) as i32 - inside(0) as i32;
        starts.push((at, gain * 2 + lead as i32 * 5));
        at = end;
    }
    let mut best = (0, high);
    let mut sum = 0;
    for (at, gain) in starts.iter().rev() {
        sum += gain;
        if sum > best.0 {
            best = (sum, *at);
        }
        if inks[run[*at] as usize].ch == '[' {
            sum -= gain.max(&0);
        }
    }
    best.1
}

fn find_run(
    start: usize,
    end: usize,
    inks: &mut [Ink],
    matched: &mut [Option<(u32, u32)>],
    hints: &[Option<Hint>],
    context: &Context<'_>,
) {
    let grams = (context.grams)();
    let chars: Vec<char> = inks[start..end].iter().map(|ink| ink.ch).collect();
    let direct = inks[start..end]
        .iter()
        .find_map(|ink| hints[ink.glyph as usize])
        .is_some_and(|hint| prints_bibliography(&hint, context));
    if direct {
        return;
    }
    let bibliography = inks[start..end]
        .iter()
        .find_map(|ink| hints[ink.glyph as usize])
        .is_some_and(|hint| is_bibliography(&hint, context));
    let mut votes: Vec<(usize, u32, u32)> = Vec::new();
    for (at, gram) in chars.windows(GRAM).enumerate() {
        let Some(places) = grams.places.get(&hash(gram)) else {
            continue;
        };
        if places.len() > 12 {
            continue;
        }
        for (source, atom) in places {
            let bib = context.sources[*source as usize].style == Style::Bib;
            if bib == bibliography {
                votes.push((at, *source, *atom));
            }
        }
    }
    let anchor = inks[start..end]
        .iter()
        .find_map(|ink| hints[ink.glyph as usize])
        .and_then(|hint| bands(&hint, context, GROUP));
    votes.sort_by_cached_key(|(at, index, atom)| {
        let source = &context.sources[*index as usize];
        let line = source.line_of(source.atoms[*atom as usize].start);
        let heading = is_heading(&source.text[source.offset(line, 0) as usize..]);
        let distance = match anchor {
            Some((home, band, _)) if home == *index as usize => atom.abs_diff(band.0),
            _ => u32::MAX,
        };
        (*at, !heading, distance)
    });
    let mut groups: Vec<(usize, usize, u32, u32, u32)> = Vec::new();
    let mut at = 0;
    while at < votes.len() {
        let (ink, source, atom) = votes[at];
        let mut last = (ink, atom);
        let mut size = 1;
        for &(ink, other, atom) in &votes[at + 1..] {
            if ink > last.0 + 60 {
                break;
            }
            if other == source && atom > last.1 && atom - last.1 <= (ink - last.0) as u32 + 80 {
                last = (ink, atom);
                size += 1;
            }
        }
        let rival = |vote: &(usize, u32, u32)| vote.0 == ink && vote.1 != source;
        if size >= 3 || (votes.len() == size && !votes.iter().any(rival)) {
            groups.push((ink, last.0 + GRAM, source, atom, last.1));
            at += votes[at..].partition_point(|vote| vote.0 <= last.0);
        } else {
            at += 1;
        }
    }
    for (index, &(first, last, source, low, high)) in groups.iter().enumerate() {
        let before = index.checked_sub(1).map_or(0, |index| groups[index].1);
        let after = groups.get(index + 1).map_or(end - start, |group| group.0);
        let from = first.saturating_sub(30).max(before.min(first));
        let to = (last + 30).min(after.max(last)).min(end - start);
        let atoms = context.sources[source as usize].atoms.len() as u32;
        let band = (low.saturating_sub(120), (high + 160).min(atoms));
        let free: Vec<u32> = (start + from..start + to)
            .filter(|index| inks[*index].hit.is_none())
            .map(|index| index as u32)
            .collect();
        if !free.is_empty() {
            let task = Task {
                source: source as usize,
                bands: vec![band; free.len()],
                inks: free,
                direct: false,
            };
            solve(&task, inks, matched, context.sources);
        }
    }
}

fn is_heading(line: &str) -> bool {
    let line = line.trim_start();
    [
        "\\sub",
        "\\section",
        "\\chapter",
        "\\part",
        "\\title",
        "\\paragraph",
    ]
    .iter()
    .any(|command| line.starts_with(command))
}

fn is_bibliography(hint: &Hint, context: &Context<'_>) -> bool {
    matches!(context.files.get(&hint.file), Some(File::Bibliography(_)))
}

fn prints_bibliography(hint: &Hint, context: &Context<'_>) -> bool {
    let Some(File::Source(index)) = context.files.get(&hint.file) else {
        return false;
    };
    context.sources[*index].prints_bibliography(hint.high as usize)
}
