use std::ops::Range;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Glyph {
    pub text: String,
    pub rect: Rect,
    pub baseline: f32,
    pub size: f32,
    pub order: u32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PageText {
    pub width: f32,
    pub height: f32,
    pub glyphs: Vec<Glyph>,
    pub words: Vec<Range<usize>>,
    pub lines: Vec<Range<usize>>,
    pub paragraphs: Vec<Range<usize>>,
}
