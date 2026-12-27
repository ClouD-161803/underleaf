mod color;
mod images;

use crate::pdf::{Bitmap, Figure, Palette};
use crate::shield;
use color::PaletteMap;
use hayro::kurbo::{Affine, Rect};

pub(crate) use images::{Images, Recorder};

pub(crate) fn darken(
    bitmap: &mut Bitmap,
    place: Affine,
    page: Rect,
    images: &Images,
    figures: &[Figure],
    palette: &Palette,
) {
    let size = (bitmap.width as usize, bitmap.height as usize);
    let bytes = size.0.saturating_mul(size.1).saturating_mul(4);
    if bytes == 0 || bitmap.bgra.len() != bytes {
        return;
    }
    let cover = shield::run(|| images.cover(place, page, size, figures, &palette.switched));
    let Some(Some(cover)) = cover else {
        return;
    };
    let mut map = PaletteMap::new(palette.background, palette.foreground);
    let [r, g, b] = palette.background.map(|c| 255 - c as u32);
    let paper = [b, g, r];
    for (y, row) in bitmap.bgra.chunks_exact_mut(size.0 * 4).enumerate() {
        let (x, line) = cover.line(y);
        let (left, rest) = row.split_at_mut(x * 4);
        let (mut middle, right) = rest.split_at_mut(line.len() * 4);
        map.recolor_slice(left);
        map.recolor_slice(right);
        for run in line.chunk_by(|a, b| a == b) {
            let (pixels, after) = middle.split_at_mut(run.len() * 4);
            middle = after;
            match run[0] {
                0 => map.recolor_slice(pixels),
                255 => {}
                share => {
                    let gone = paper.map(|c| ((c * (255 - share as u32) + 127) / 255) as u8);
                    for pixel in pixels.as_chunks_mut::<4>().0 {
                        for (value, gone) in pixel.iter_mut().zip(gone) {
                            *value = value.saturating_sub(gone);
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests;
