mod color;
mod regions;

use crate::page::Rect;
use color::PaletteMap;
use regions::PreserveMask;

pub use regions::{PageFigures, page_figures};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FigureKind {
    Vector,
    Raster,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Figure {
    pub rect: Rect,
    pub kind: FigureKind,
}

pub fn recolor_rgb(rgb: [u8; 3], background: [u8; 3], foreground: [u8; 3]) -> [u8; 3] {
    PaletteMap::new(background, foreground).map_rgb(rgb)
}

pub fn recolor_bgra(
    bgra: &mut [u8],
    width: u32,
    height: u32,
    rect: Rect,
    background: [u8; 3],
    foreground: [u8; 3],
    figures: &PageFigures,
    switched: &[usize],
) {
    let expected = (width as usize).saturating_mul(height as usize).saturating_mul(4);
    if expected == 0 || bgra.len() != expected {
        return;
    }
    let map = PaletteMap::new(background, foreground);
    let Some(mask) = PreserveMask::build(width, height, rect, figures, switched) else {
        map.recolor_slice(bgra);
        return;
    };
    let stride = width as usize * 4;
    for y in 0..mask.height() {
        let row_mask = mask.row(y);
        let row_px = &mut bgra[y * stride..(y + 1) * stride];
        let mut x = 0usize;
        let w = row_mask.len();
        while x < w {
            while x < w && row_mask[x] != 0 {
                x += 1;
            }
            let start = x;
            while x < w && row_mask[x] == 0 {
                x += 1;
            }
            if start < x {
                map.recolor_slice(&mut row_px[start * 4..x * 4]);
            }
        }
    }
}

#[cfg(test)]
mod tests;
