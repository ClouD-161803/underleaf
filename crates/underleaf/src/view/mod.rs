mod links;
mod motion;
mod search;
mod selection;
mod viewport;

#[cfg(test)]
mod tests;

use std::collections::HashMap;

use crate::page::{PageText, Rect};

pub use links::{Link, LinkTarget};
pub use motion::caret_at;
pub use search::SearchMatch;
pub use selection::{selection_rects, selection_text};
pub use viewport::{Mode, PagePoint, Place, Size, Viewport, VisiblePage, compute_text_box};

const MAX_COUNT: usize = 100_000;
const MAX_JUMP_LIST: usize = 100;

#[derive(Clone, Copy, Debug, PartialEq)]
struct JumpEntry {
    caret: Option<Caret>,
    place: Place,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Caret {
    pub page: usize,
    pub glyph: usize,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CaretRects {
    pub page: usize,
    pub caret: Rect,
    pub line: Rect,
}

pub trait PageSource {
    fn page_count(&self) -> usize;
    fn page_text(&self, page: usize) -> Option<&PageText>;
}

impl PageSource for [PageText] {
    fn page_count(&self) -> usize {
        self.len()
    }

    fn page_text(&self, page: usize) -> Option<&PageText> {
        self.get(page)
    }
}

impl PageSource for &[PageText] {
    fn page_count(&self) -> usize {
        self.len()
    }

    fn page_text(&self, page: usize) -> Option<&PageText> {
        self.get(page)
    }
}

impl PageSource for Vec<PageText> {
    fn page_count(&self) -> usize {
        self.len()
    }

    fn page_text(&self, page: usize) -> Option<&PageText> {
        self.get(page)
    }
}

impl PageSource for [Option<PageText>] {
    fn page_count(&self) -> usize {
        self.len()
    }

    fn page_text(&self, page: usize) -> Option<&PageText> {
        self.get(page).and_then(|p| p.as_ref())
    }
}

impl PageSource for &[Option<PageText>] {
    fn page_count(&self) -> usize {
        self.len()
    }

    fn page_text(&self, page: usize) -> Option<&PageText> {
        self.get(page).and_then(|p| p.as_ref())
    }
}

impl PageSource for Vec<Option<PageText>> {
    fn page_count(&self) -> usize {
        self.len()
    }

    fn page_text(&self, page: usize) -> Option<&PageText> {
        self.get(page).and_then(|p| p.as_ref())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    Digit(u8),
    Escape,
    Left,
    Right,
    Down,
    Up,
    WordForward,
    WordBackward,
    WordEnd,
    LineStart,
    LineEnd,
    DocStart,
    DocEnd,
    HalfPageDown,
    HalfPageUp,
    ParagraphBackward,
    ParagraphForward,
    ToggleVisual,
    Yank,
    NextMatch,
    PrevMatch,
    FollowLink,
    JumpBack,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CommandOutcome {
    Done,
    Yank(String),
    OpenUri(String),
    NeedPage(usize),
    NeedLinks(usize),
}

#[derive(Clone, Debug)]
pub struct View {
    viewport: Viewport,
    caret: Option<Caret>,
    desired_x: Option<f32>,
    pending_count: Option<usize>,
    selection_anchor: Option<Caret>,
    search_matches: Vec<SearchMatch>,
    current_match: Option<usize>,
    page_links: HashMap<usize, Vec<Link>>,
    follow_cursor: bool,
    jump_list: Vec<JumpEntry>,
}

impl View {
    pub fn new(page_sizes: Vec<Size>) -> Self {
        Self {
            viewport: Viewport::new(page_sizes),
            caret: None,
            desired_x: None,
            pending_count: None,
            selection_anchor: None,
            search_matches: Vec::new(),
            current_match: None,
            page_links: HashMap::new(),
            follow_cursor: false,
            jump_list: Vec::new(),
        }
    }

    pub fn viewport(&self) -> &Viewport {
        &self.viewport
    }

    pub fn viewport_mut(&mut self) -> &mut Viewport {
        &mut self.viewport
    }

    pub fn set_pages(&mut self, sizes: Vec<Size>) {
        let count = sizes.len();
        self.viewport.set_pages(sizes);
        self.selection_anchor = None;
        self.search_matches.clear();
        self.current_match = None;
        self.page_links.clear();
        if count == 0 {
            self.caret = None;
            self.desired_x = None;
        } else if let Some(c) = self.caret
            && c.page >= count
        {
            self.caret = Some(Caret {
                page: count - 1,
                glyph: 0,
            });
            self.desired_x = None;
        }
    }

    pub fn update_text_box(&mut self, source: &impl PageSource) {
        let loaded: Vec<&PageText> = (0..source.page_count())
            .filter_map(|p| source.page_text(p))
            .collect();
        if let Some((x0, x1)) = compute_text_box(loaded) {
            self.viewport.set_text_box(x0, x1);
        }
        self.keep_caret_on_page(source);
    }

    pub fn caret(&self) -> Option<Caret> {
        self.caret
    }

    pub fn set_caret(&mut self, caret: Caret, source: &impl PageSource) {
        if caret.page >= self.viewport.page_count() {
            return;
        }
        if let Some(pt) = source.page_text(caret.page) {
            if pt.glyphs.is_empty() {
                return;
            }
            let glyph = caret.glyph.min(pt.glyphs.len() - 1);
            self.caret = Some(Caret {
                page: caret.page,
                glyph,
            });
            self.desired_x = Some(motion::glyph_center_x(pt, glyph));
        } else {
            self.caret = Some(caret);
            self.desired_x = None;
        }
    }

    pub fn settle_caret(&mut self, source: &impl PageSource) -> Result<Option<Caret>, usize> {
        let caret = motion::ensure_caret(self.caret, &self.viewport, source)?;
        if caret != self.caret {
            self.caret = caret;
            self.desired_x = None;
        }
        Ok(caret)
    }

    pub fn caret_rects(&self, source: &impl PageSource) -> Option<CaretRects> {
        let caret = self.caret?;
        motion::caret_rects_for(caret, source)
    }

    pub fn pending_count(&self) -> Option<usize> {
        self.pending_count
    }

    pub fn push_digit(&mut self, digit: u8) {
        if digit > 9 {
            return;
        }
        if digit == 0 && self.pending_count.is_none() {
            return;
        }
        let next = self
            .pending_count
            .unwrap_or(0)
            .saturating_mul(10)
            .saturating_add(digit as usize)
            .min(MAX_COUNT);
        self.pending_count = Some(next);
    }

    pub fn clear_count(&mut self) {
        self.pending_count = None;
    }

    pub fn run(&mut self, command: Command, source: &impl PageSource) -> CommandOutcome {
        if let Command::Digit(d) = command {
            if d > 9 {
                return CommandOutcome::Done;
            }
            if d == 0 && self.pending_count.is_none() {
                return self.run_with_count(Command::LineStart, None, source);
            }
            self.push_digit(d);
            return CommandOutcome::Done;
        }
        let count = self.pending_count;
        let outcome = self.run_with_count(command, count, source);
        if !matches!(
            outcome,
            CommandOutcome::NeedPage(_) | CommandOutcome::NeedLinks(_)
        ) {
            self.pending_count = None;
        }
        outcome
    }

    pub fn run_with_count(
        &mut self,
        command: Command,
        count: Option<usize>,
        source: &impl PageSource,
    ) -> CommandOutcome {
        let count = count.map(|n| n.min(MAX_COUNT));
        if matches!(command, Command::Escape) {
            self.pending_count = None;
            self.selection_anchor = None;
            return CommandOutcome::Done;
        }
        if let Command::Digit(d) = command {
            if d == 0 && count.is_none() && self.pending_count.is_none() {
                return self.run_with_count(Command::LineStart, None, source);
            }
            self.push_digit(d);
            return CommandOutcome::Done;
        }
        if self.viewport.page_count() == 0 || source.page_count() == 0 {
            return CommandOutcome::Done;
        }

        match command {
            Command::DocStart => return self.run_goto_start(count, source),
            Command::DocEnd => return self.run_goto_end(count, source),
            Command::ToggleVisual => return self.run_toggle_visual(source),
            Command::Yank => return self.run_yank(source),
            Command::NextMatch => {
                return self.run_search_step(true, count.unwrap_or(1), source);
            }
            Command::PrevMatch => {
                return self.run_search_step(false, count.unwrap_or(1), source);
            }
            Command::FollowLink => return self.run_follow_link(source),
            Command::JumpBack => return self.run_jump_back(count.unwrap_or(1), source),
            _ => {}
        }

        if matches!(command, Command::HalfPageDown | Command::HalfPageUp) {
            let down = matches!(command, Command::HalfPageDown);
            let n = count.unwrap_or(1).max(1);
            return self.run_half_page(down, n, source);
        }

        let current = match self.settle_caret(source) {
            Ok(Some(c)) => c,
            Ok(None) => return CommandOutcome::Done,
            Err(missing) => return CommandOutcome::NeedPage(missing),
        };
        let n = count.unwrap_or(1).max(1);

        let moved = match command {
            Command::Left => motion::move_horizontal(current, -(n as isize), source),
            Command::Right => motion::move_horizontal(current, n as isize, source),
            Command::Down => motion::move_vertical(current, n as isize, self.desired_x, source),
            Command::Up => motion::move_vertical(current, -(n as isize), self.desired_x, source),
            Command::WordForward => motion::move_word_forward(current, n, source),
            Command::WordBackward => motion::move_word_backward(current, n, source),
            Command::WordEnd => motion::move_word_end(current, n, source),
            Command::LineStart => motion::move_line_start(current, source),
            Command::LineEnd => motion::move_line_end(current, n, source),
            Command::ParagraphForward => motion::move_paragraph_forward(current, n, source),
            Command::ParagraphBackward => motion::move_paragraph_backward(current, n, source),
            _ => return CommandOutcome::Done,
        };

        match moved {
            Ok(res) => {
                self.caret = Some(res.caret);
                self.desired_x = res.desired_x;
                self.reveal_caret(source);
                CommandOutcome::Done
            }
            Err(missing) => CommandOutcome::NeedPage(missing),
        }
    }

    pub fn hit_glyph(
        &self,
        x: f32,
        y: f32,
        source: &impl PageSource,
    ) -> Result<Option<Caret>, usize> {
        let Some(pt) = self.viewport.hit(x, y) else {
            return Ok(None);
        };
        if pt.page >= source.page_count() {
            return Ok(None);
        }
        let page_text = source.page_text(pt.page).ok_or(pt.page)?;
        Ok(caret_at(page_text, pt.x, pt.y).map(|glyph| Caret {
            page: pt.page,
            glyph,
        }))
    }

    pub fn click(
        &mut self,
        x: f32,
        y: f32,
        source: &impl PageSource,
    ) -> Result<Option<Caret>, usize> {
        let hit = self.hit_glyph(x, y, source)?;
        if let Some(c) = hit {
            self.selection_anchor = None;
            self.set_caret(c, source);
        }
        Ok(hit)
    }

    pub fn is_selecting(&self) -> bool {
        self.selection_anchor.is_some()
    }

    pub fn selection(&self) -> Option<(Caret, Caret)> {
        let anchor = self.selection_anchor?;
        let caret = self.caret?;
        if anchor <= caret {
            Some((anchor, caret))
        } else {
            Some((caret, anchor))
        }
    }

    pub fn selection_rects(&self, source: &impl PageSource) -> Result<Vec<(usize, Rect)>, usize> {
        let Some((from, to)) = self.selection() else {
            return Ok(Vec::new());
        };
        let mut out = Vec::new();
        for visible in self.viewport.visible() {
            selection::push_page_rects(from, to, visible.page, source, &mut out)?;
        }
        Ok(out)
    }

    pub fn selection_text(&self, source: &impl PageSource) -> Result<String, usize> {
        let Some((from, to)) = self.selection() else {
            return Ok(String::new());
        };
        selection_text(from, to, source)
    }

    pub fn set_search_matches(&mut self, mut matches: Vec<SearchMatch>) {
        matches.sort_by_key(|m| (m.page, m.glyphs.start));
        let (origin, skip) = self.search_origin();
        self.current_match = search::step_index(&matches, origin, skip, true, 1);
        self.search_matches = matches;
    }

    pub fn jump_to_current_match(&mut self, source: &impl PageSource) -> CommandOutcome {
        self.run_search_step(true, 1, source)
    }

    pub fn clear_search(&mut self) {
        self.search_matches.clear();
        self.current_match = None;
    }

    pub fn search_matches(&self) -> &[SearchMatch] {
        &self.search_matches
    }

    pub fn current_match(&self) -> Option<usize> {
        self.current_match
    }

    pub fn set_page_links(&mut self, page: usize, links: Vec<Link>) {
        self.page_links.insert(page, links);
    }

    pub fn follow_cursor(&self) -> bool {
        self.follow_cursor
    }

    pub fn set_follow_cursor(&mut self, enabled: bool) {
        self.follow_cursor = enabled;
    }

    pub fn toggle_follow_cursor(&mut self) -> bool {
        self.follow_cursor = !self.follow_cursor;
        self.follow_cursor
    }

    pub fn arrive_from_source(
        &mut self,
        page: usize,
        glyph: Option<usize>,
        rect: Rect,
        record_jump: bool,
        source: &impl PageSource,
    ) -> CommandOutcome {
        if self.viewport.page_count() == 0 {
            return CommandOutcome::Done;
        }
        let target_page = page.min(self.viewport.page_count() - 1);
        if target_page >= source.page_count() {
            return CommandOutcome::Done;
        }
        let page_text = source.page_text(target_page);

        let (new_caret, new_desired_x, reveal_rect) = match (page_text, glyph) {
            (Some(pt), Some(g)) if !pt.glyphs.is_empty() => {
                let idx = g.min(pt.glyphs.len() - 1);
                (
                    Some(Caret {
                        page: target_page,
                        glyph: idx,
                    }),
                    Some(motion::glyph_center_x(pt, idx)),
                    pt.glyphs[idx].rect,
                )
            }
            (Some(pt), None) if !pt.glyphs.is_empty() => {
                let mx = (rect.x0 + rect.x1) * 0.5;
                let my = (rect.y0 + rect.y1) * 0.5;
                match caret_at(pt, mx, my) {
                    Some(idx) => (
                        Some(Caret {
                            page: target_page,
                            glyph: idx,
                        }),
                        Some(motion::glyph_center_x(pt, idx)),
                        pt.glyphs[idx].rect,
                    ),
                    None => (self.caret, self.desired_x, rect),
                }
            }
            (Some(_), _) => (
                Some(Caret {
                    page: target_page,
                    glyph: 0,
                }),
                None,
                rect,
            ),
            (None, Some(g)) => (
                Some(Caret {
                    page: target_page,
                    glyph: g,
                }),
                Some((rect.x0 + rect.x1) * 0.5),
                rect,
            ),
            (None, None) => return CommandOutcome::NeedPage(target_page),
        };

        if record_jump && new_caret != self.caret {
            self.push_jump();
        }
        if record_jump {
            self.selection_anchor = None;
        }
        self.caret = new_caret;
        self.desired_x = new_desired_x;
        self.pending_count = None;
        self.viewport.reveal_if_outside(target_page, reveal_rect);
        CommandOutcome::Done
    }

    pub fn follow_source(
        &mut self,
        page: usize,
        glyph: Option<usize>,
        rect: Rect,
        source: &impl PageSource,
    ) -> CommandOutcome {
        if !self.follow_cursor {
            return CommandOutcome::Done;
        }
        self.arrive_from_source(page, glyph, rect, false, source)
    }

    fn push_jump(&mut self) {
        let entry = JumpEntry {
            caret: self.caret,
            place: self.viewport.place(),
        };
        if let Some(last) = self.jump_list.last()
            && last.caret == entry.caret
            && last.place.page == entry.place.page
            && (last.place.y - entry.place.y).abs() < 1e-3
        {
            return;
        }
        if self.jump_list.len() >= MAX_JUMP_LIST {
            self.jump_list.remove(0);
        }
        self.jump_list.push(entry);
    }

    fn run_half_page(
        &mut self,
        down: bool,
        count: usize,
        source: &impl PageSource,
    ) -> CommandOutcome {
        let before = &self.viewport;
        let mut after = before.clone();
        let delta = motion::half_page_delta(before, down, count);
        after.scroll_by(0.0, delta);

        let caret = self
            .caret
            .filter(|c| c.page < source.page_count())
            .filter(|&c| motion::caret_is_visible(c, before, source));
        let base = match caret {
            Some(c) => Some((c, self.desired_x)),
            None => match motion::visible_caret(before, source) {
                Ok(found) => found.map(|c| (c, None)),
                Err(missing) => return CommandOutcome::NeedPage(missing),
            },
        };
        let moved = match base {
            Some((base, desired_x)) => {
                motion::half_page_caret(base, desired_x, delta, before, &after, source)
            }
            None => motion::visible_caret(&after, source).map(|found| {
                found.map(|caret| motion::MotionResult {
                    caret,
                    desired_x: source
                        .page_text(caret.page)
                        .map(|pt| motion::glyph_center_x(pt, caret.glyph)),
                })
            }),
        };
        match moved {
            Ok(moved) => {
                self.viewport = after;
                if let Some(moved) = moved {
                    self.caret = Some(moved.caret);
                    self.desired_x = moved.desired_x;
                }
                CommandOutcome::Done
            }
            Err(missing) => CommandOutcome::NeedPage(missing),
        }
    }

    fn keep_caret_on_page(&mut self, source: &impl PageSource) {
        if let Some(caret) = &mut self.caret
            && let Some(pt) = source.page_text(caret.page)
        {
            let last = pt.glyphs.len().saturating_sub(1);
            if caret.glyph > last {
                caret.glyph = last;
                self.desired_x = None;
            }
        }
    }

    fn search_origin(&self) -> (Caret, bool) {
        match self.caret.filter(|c| motion::page_in_window(c.page, &self.viewport)) {
            Some(c) => (c, true),
            None => (
                Caret {
                    page: self.viewport.place().page,
                    glyph: 0,
                },
                false,
            ),
        }
    }

    fn run_search_step(
        &mut self,
        forward: bool,
        count: usize,
        source: &impl PageSource,
    ) -> CommandOutcome {
        self.keep_caret_on_page(source);
        let (origin, skip) = self.search_origin();
        let Some(idx) = search::step_index(&self.search_matches, origin, skip, forward, count)
        else {
            return CommandOutcome::Done;
        };
        let found = &self.search_matches[idx];
        let (page, glyph, rect) = (found.page, found.glyphs.start, found.rects.first().copied());
        if page >= self.viewport.page_count() || page >= source.page_count() {
            return CommandOutcome::Done;
        }
        let Some(pt) = source.page_text(page) else {
            return CommandOutcome::NeedPage(page);
        };
        self.current_match = Some(idx);
        if pt.glyphs.is_empty() {
            return CommandOutcome::Done;
        }
        let glyph = glyph.min(pt.glyphs.len() - 1);
        self.jump_caret(Caret { page, glyph }, pt);
        self.viewport
            .reveal(page, rect.unwrap_or(pt.glyphs[glyph].rect));
        CommandOutcome::Done
    }

    fn jump_caret(&mut self, caret: Caret, pt: &PageText) {
        if self.caret != Some(caret) {
            self.push_jump();
        }
        self.caret = Some(caret);
        self.desired_x = Some(motion::glyph_center_x(pt, caret.glyph));
    }

    fn run_follow_link(&mut self, source: &impl PageSource) -> CommandOutcome {
        let caret = match self.settle_caret(source) {
            Ok(Some(c)) => c,
            Ok(None) => return CommandOutcome::Done,
            Err(missing) => return CommandOutcome::NeedPage(missing),
        };
        if caret.page >= self.viewport.page_count() || caret.page >= source.page_count() {
            return CommandOutcome::Done;
        }
        let Some(pt) = source.page_text(caret.page) else {
            return CommandOutcome::NeedPage(caret.page);
        };
        if pt.glyphs.is_empty() {
            return CommandOutcome::Done;
        }
        let Some(page_links) = self.page_links.get(&caret.page) else {
            return CommandOutcome::NeedLinks(caret.page);
        };
        let g_idx = caret.glyph.min(pt.glyphs.len() - 1);
        let glyph_rect = pt.glyphs[g_idx].rect;
        let Some(link) = links::find_link_for_rect(page_links, glyph_rect).cloned() else {
            return CommandOutcome::Done;
        };
        match link.target {
            LinkTarget::Uri(uri) => CommandOutcome::OpenUri(uri),
            LinkTarget::Page { page, x, y } => {
                if page >= self.viewport.page_count() || page >= source.page_count() {
                    return CommandOutcome::Done;
                }
                let Some(target_pt) = source.page_text(page) else {
                    return CommandOutcome::NeedPage(page);
                };
                self.push_jump();
                self.selection_anchor = None;
                if target_pt.glyphs.is_empty() {
                    self.caret = Some(Caret { page, glyph: 0 });
                    self.desired_x = None;
                }
                if let Some(g) = links::target_glyph_for_destination(target_pt, x, y) {
                    self.caret = Some(Caret { page, glyph: g });
                    self.desired_x = Some(motion::glyph_center_x(target_pt, g));
                    if x.is_none() && y.is_none() {
                        self.viewport.scroll_to_page(page);
                    } else {
                        self.viewport.reveal(page, target_pt.glyphs[g].rect);
                    }
                } else if let Some(ty) = y {
                    let tx = x.unwrap_or(0.0);
                    self.viewport.reveal(
                        page,
                        Rect {
                            x0: tx,
                            y0: ty,
                            x1: tx + 1.0,
                            y1: ty + 1.0,
                        },
                    );
                } else {
                    self.viewport.scroll_to_page(page);
                }
                CommandOutcome::Done
            }
        }
    }

    fn run_jump_back(&mut self, count: usize, source: &impl PageSource) -> CommandOutcome {
        let mut popped = None;
        for _ in 0..count.max(1) {
            if let Some(entry) = self.jump_list.pop() {
                popped = Some(entry);
            } else {
                break;
            }
        }
        let Some(entry) = popped else {
            return CommandOutcome::Done;
        };
        self.selection_anchor = None;
        let place = Place {
            mode: self.viewport.mode(),
            zoom: self.viewport.scale(),
            ..entry.place
        };
        self.viewport.restore(place);
        match entry.caret {
            Some(c) if c.page < self.viewport.page_count() => {
                if let Some(pt) = source.page_text(c.page)
                    && !pt.glyphs.is_empty()
                {
                    let g = c.glyph.min(pt.glyphs.len() - 1);
                    self.caret = Some(Caret {
                        page: c.page,
                        glyph: g,
                    });
                    self.desired_x = Some(motion::glyph_center_x(pt, g));
                    self.viewport.reveal_if_outside(c.page, pt.glyphs[g].rect);
                } else {
                    self.caret = Some(c);
                    self.desired_x = None;
                }
            }
            _ => {
                self.caret = None;
                self.desired_x = None;
            }
        }
        CommandOutcome::Done
    }

    fn run_toggle_visual(&mut self, source: &impl PageSource) -> CommandOutcome {
        if self.selection_anchor.is_some() {
            self.selection_anchor = None;
            return CommandOutcome::Done;
        }
        match self.settle_caret(source) {
            Ok(Some(c)) => {
                self.selection_anchor = Some(c);
                CommandOutcome::Done
            }
            Ok(None) => CommandOutcome::Done,
            Err(missing) => CommandOutcome::NeedPage(missing),
        }
    }

    fn run_yank(&mut self, source: &impl PageSource) -> CommandOutcome {
        let Some((from, to)) = self.selection() else {
            return CommandOutcome::Done;
        };
        match selection_text(from, to, source) {
            Ok(text) => {
                self.selection_anchor = None;
                CommandOutcome::Yank(text)
            }
            Err(missing) => CommandOutcome::NeedPage(missing),
        }
    }

    fn run_goto_start(&mut self, count: Option<usize>, source: &impl PageSource) -> CommandOutcome {
        if let Some(page_one_based) = count {
            return self.goto_page_one_based(page_one_based, source);
        }
        match motion::first_text_page(source) {
            Ok(Some(page)) => {
                if let Some(pt) = source.page_text(page) {
                    self.jump_caret(Caret { page, glyph: 0 }, pt);
                    self.viewport.scroll_to_page(page);
                    self.viewport.reveal_if_outside(page, pt.glyphs[0].rect);
                }
                CommandOutcome::Done
            }
            Ok(None) => {
                self.push_jump();
                self.viewport.scroll_to_page(0);
                CommandOutcome::Done
            }
            Err(missing) => CommandOutcome::NeedPage(missing),
        }
    }

    fn run_goto_end(&mut self, count: Option<usize>, source: &impl PageSource) -> CommandOutcome {
        if let Some(page_one_based) = count {
            return self.goto_page_one_based(page_one_based, source);
        }
        match motion::last_text_page(source) {
            Ok(Some(page)) => {
                if let Some(pt) = source.page_text(page) {
                    let lines = motion::page_lines(pt);
                    let glyph = lines.last().map(|l| l.start).unwrap_or(0);
                    self.jump_caret(Caret { page, glyph }, pt);
                    self.reveal_caret(source);
                }
                CommandOutcome::Done
            }
            Ok(None) => {
                let last = self.viewport.page_count().saturating_sub(1);
                self.push_jump();
                self.viewport.scroll_to_page(last);
                CommandOutcome::Done
            }
            Err(missing) => CommandOutcome::NeedPage(missing),
        }
    }

    fn goto_page_one_based(
        &mut self,
        page_one_based: usize,
        source: &impl PageSource,
    ) -> CommandOutcome {
        let target = page_one_based
            .saturating_sub(1)
            .min(self.viewport.page_count().saturating_sub(1))
            .min(source.page_count().saturating_sub(1));
        let Some(pt) = source.page_text(target) else {
            return CommandOutcome::NeedPage(target);
        };
        if pt.glyphs.is_empty() {
            self.push_jump();
            self.caret = Some(Caret {
                page: target,
                glyph: 0,
            });
            self.desired_x = None;
        } else {
            let caret = Caret {
                page: target,
                glyph: 0,
            };
            self.jump_caret(caret, pt);
        }
        self.viewport.scroll_to_page(target);
        CommandOutcome::Done
    }

    fn reveal_caret(&mut self, source: &impl PageSource) {
        if let Some(rects) = self.caret_rects(source) {
            self.viewport.reveal(rects.page, rects.caret);
        }
    }
}
