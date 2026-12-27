use gpui::Action;
use schemars::JsonSchema;
use serde::Deserialize;
use underleaf::{page::PageText, view::Command};

#[derive(Clone, Copy, Debug, PartialEq, Deserialize, JsonSchema, Action)]
#[action(namespace = underleaf)]
#[serde(rename_all = "snake_case")]
pub enum Motion {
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
    DocumentStart,
    DocumentEnd,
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

pub const KEYS: &[(&str, Motion)] = &[
    ("0", Motion::Digit(0)),
    ("1", Motion::Digit(1)),
    ("2", Motion::Digit(2)),
    ("3", Motion::Digit(3)),
    ("4", Motion::Digit(4)),
    ("5", Motion::Digit(5)),
    ("6", Motion::Digit(6)),
    ("7", Motion::Digit(7)),
    ("8", Motion::Digit(8)),
    ("9", Motion::Digit(9)),
    ("escape", Motion::Escape),
    ("h", Motion::Left),
    ("l", Motion::Right),
    ("j", Motion::Down),
    ("k", Motion::Up),
    ("left", Motion::Left),
    ("right", Motion::Right),
    ("down", Motion::Down),
    ("up", Motion::Up),
    ("w", Motion::WordForward),
    ("b", Motion::WordBackward),
    ("e", Motion::WordEnd),
    ("$", Motion::LineEnd),
    ("g g", Motion::DocumentStart),
    ("shift-g", Motion::DocumentEnd),
    ("ctrl-d", Motion::HalfPageDown),
    ("ctrl-u", Motion::HalfPageUp),
    ("{", Motion::ParagraphBackward),
    ("}", Motion::ParagraphForward),
    ("v", Motion::ToggleVisual),
    ("y", Motion::Yank),
    ("cmd-c", Motion::Yank),
    ("n", Motion::NextMatch),
    ("shift-n", Motion::PrevMatch),
    ("g d", Motion::FollowLink),
    ("ctrl-o", Motion::JumpBack),
];

pub fn follow(old: &PageText, new: &PageText, glyph: usize) -> usize {
    for (before, after) in [(12, 12), (4, 4), (12, 0), (0, 12)] {
        let start = glyph.saturating_sub(before);
        let end = (glyph + after + 1).min(old.glyphs.len());
        if start >= end {
            return glyph;
        }
        let around = &old.glyphs[start..end];
        let same = new
            .glyphs
            .windows(around.len())
            .enumerate()
            .filter(|(_, there)| there.iter().zip(around).all(|(a, b)| a.text == b.text))
            .map(|(at, _)| at + glyph - start)
            .min_by_key(|at| at.abs_diff(glyph));
        if let Some(same) = same {
            return same;
        }
    }
    glyph
}

impl Motion {
    pub fn command(self) -> Command {
        match self {
            Self::Digit(digit) => Command::Digit(digit),
            Self::Escape => Command::Escape,
            Self::Left => Command::Left,
            Self::Right => Command::Right,
            Self::Down => Command::Down,
            Self::Up => Command::Up,
            Self::WordForward => Command::WordForward,
            Self::WordBackward => Command::WordBackward,
            Self::WordEnd => Command::WordEnd,
            Self::LineStart => Command::LineStart,
            Self::LineEnd => Command::LineEnd,
            Self::DocumentStart => Command::DocStart,
            Self::DocumentEnd => Command::DocEnd,
            Self::HalfPageDown => Command::HalfPageDown,
            Self::HalfPageUp => Command::HalfPageUp,
            Self::ParagraphBackward => Command::ParagraphBackward,
            Self::ParagraphForward => Command::ParagraphForward,
            Self::ToggleVisual => Command::ToggleVisual,
            Self::Yank => Command::Yank,
            Self::NextMatch => Command::NextMatch,
            Self::PrevMatch => Command::PrevMatch,
            Self::FollowLink => Command::FollowLink,
            Self::JumpBack => Command::JumpBack,
        }
    }
}
