use std::sync::OnceLock;

const LINEAR_LUT_LEN: usize = 16385;
const LINEAR_LUT_SCALE: f32 = (LINEAR_LUT_LEN - 1) as f32;
const LIGHTNESS_KNEE: f32 = 0.75;
const SEEN: u32 = 12;
const BRIGHT: f32 = 0.44;
const BRIGHT_SLOPE: f32 = 0.16;
const PALE: f32 = 0.08;
const VIVID: f32 = 0.155;
const SPINE_FADE_INV_SQ: f32 = 625.0;

struct Tables {
    srgb_to_linear: [f32; 256],
    linear_to_srgb: Box<[u8; LINEAR_LUT_LEN]>,
}

static TABLES: OnceLock<Tables> = OnceLock::new();

fn tables() -> &'static Tables {
    TABLES.get_or_init(|| {
        let mut srgb_to_linear = [0.0f32; 256];
        for (i, slot) in srgb_to_linear.iter_mut().enumerate() {
            let c = i as f32 / 255.0;
            *slot = if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            };
        }
        let mut linear_to_srgb = Box::new([0u8; LINEAR_LUT_LEN]);
        for (i, slot) in linear_to_srgb.iter_mut().enumerate() {
            let c = i as f32 / LINEAR_LUT_SCALE;
            let s = if c <= 0.0031308 {
                12.92 * c
            } else {
                1.055 * c.powf(1.0 / 2.4) - 0.055
            };
            *slot = (s.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
        }
        Tables {
            srgb_to_linear,
            linear_to_srgb,
        }
    })
}

#[inline(always)]
pub(crate) fn fast_cbrt(x: f32) -> f32 {
    if x <= 0.0 {
        return 0.0;
    }
    let mut y = f32::from_bits(x.to_bits() / 3 + 0x2a55_5556);
    y = (2.0 * y + x / (y * y)) * (1.0 / 3.0);
    y = (2.0 * y + x / (y * y)) * (1.0 / 3.0);
    y
}

#[inline(always)]
pub(crate) fn rgb_to_oklab(rgb: [u8; 3]) -> [f32; 3] {
    let t = tables();
    let r = t.srgb_to_linear[rgb[0] as usize];
    let g = t.srgb_to_linear[rgb[1] as usize];
    let b = t.srgb_to_linear[rgb[2] as usize];
    linear_to_oklab(r, g, b)
}

#[inline(always)]
fn linear_to_oklab(r: f32, g: f32, b: f32) -> [f32; 3] {
    let l = 0.41222147 * r + 0.53633254 * g + 0.051445993 * b;
    let m = 0.2119035 * r + 0.6806995 * g + 0.10739696 * b;
    let s = 0.08830246 * r + 0.28171884 * g + 0.6299787 * b;

    let l_ = fast_cbrt(l);
    let m_ = fast_cbrt(m);
    let s_ = fast_cbrt(s);

    [
        0.21045426 * l_ + 0.7936178 * m_ - 0.004072047 * s_,
        1.9779985 * l_ - 2.4285922 * m_ + 0.4505937 * s_,
        0.025904037 * l_ + 0.78277177 * m_ - 0.80867577 * s_,
    ]
}

#[inline(always)]
fn oklab_to_linear(l: f32, a: f32, b: f32) -> [f32; 3] {
    let l_ = l + 0.39633778 * a + 0.21580376 * b;
    let m_ = l - 0.105561346 * a - 0.06385417 * b;
    let s_ = l - 0.08948418 * a - 1.2914855 * b;

    let l3 = l_ * l_ * l_;
    let m3 = m_ * m_ * m_;
    let s3 = s_ * s_ * s_;

    [
        4.0767417 * l3 - 3.3077116 * m3 + 0.23096993 * s3,
        -1.268438 * l3 + 2.6097574 * m3 - 0.3413194 * s3,
        -0.0041960863 * l3 - 0.7034186 * m3 + 1.7076147 * s3,
    ]
}

#[inline(always)]
fn in_gamut(lin: [f32; 3]) -> bool {
    lin[0] >= 0.0
        && lin[0] <= 1.0
        && lin[1] >= 0.0
        && lin[1] <= 1.0
        && lin[2] >= 0.0
        && lin[2] <= 1.0
}

#[inline(always)]
fn linear_to_rgb(lin: [f32; 3], t: &Tables) -> [u8; 3] {
    let idx = |c: f32| (c.clamp(0.0, 1.0) * LINEAR_LUT_SCALE + 0.5) as usize;
    [
        t.linear_to_srgb[idx(lin[0])],
        t.linear_to_srgb[idx(lin[1])],
        t.linear_to_srgb[idx(lin[2])],
    ]
}

pub(crate) struct PaletteMap {
    bg_lab: [f32; 3],
    fg_lab: [f32; 3],
    invert_curve: bool,
    gray_lut: [[u8; 3]; 256],
    seen: Vec<(u32, [u8; 3])>,
}

impl PaletteMap {
    pub(crate) fn new(background: [u8; 3], foreground: [u8; 3]) -> Self {
        let t = tables();
        let bg_lab = rgb_to_oklab(background);
        let fg_lab = rgb_to_oklab(foreground);
        let invert_curve = fg_lab[0] > bg_lab[0];
        let mut gray_lut = [[0u8; 3]; 256];
        gray_lut[0] = foreground;
        gray_lut[255] = background;
        for v in 1..255usize {
            let lin = t.srgb_to_linear[v];
            let l = fast_cbrt(lin);
            let mapped = Self::map_t(1.0 - l, invert_curve);
            let l_out = bg_lab[0] + mapped * (fg_lab[0] - bg_lab[0]);
            let a_out = bg_lab[1] + mapped * (fg_lab[1] - bg_lab[1]);
            let b_out = bg_lab[2] + mapped * (fg_lab[2] - bg_lab[2]);
            gray_lut[v] = linear_to_rgb(oklab_to_linear(l_out, a_out, b_out), t);
        }
        Self {
            bg_lab,
            fg_lab,
            invert_curve,
            gray_lut,
            seen: vec![(0, [0; 3]); 1 << SEEN],
        }
    }

    #[inline(always)]
    fn map_t(u: f32, invert_curve: bool) -> f32 {
        let u = u.clamp(0.0, 1.0);
        if invert_curve {
            u / (u + LIGHTNESS_KNEE * (1.0 - u))
        } else {
            u
        }
    }

    #[cfg(test)]
    pub(crate) fn map_rgb(&self, rgb: [u8; 3]) -> [u8; 3] {
        self.map_rgb_with(rgb, tables())
    }

    #[inline(always)]
    fn map_rgb_with(&self, rgb: [u8; 3], t: &Tables) -> [u8; 3] {
        if rgb[0] == rgb[1] && rgb[1] == rgb[2] {
            return self.gray_lut[rgb[0] as usize];
        }
        let [l, a, b] = linear_to_oklab(
            t.srgb_to_linear[rgb[0] as usize],
            t.srgb_to_linear[rgb[1] as usize],
            t.srgb_to_linear[rgb[2] as usize],
        );
        let mut mapped = Self::map_t(1.0 - l, self.invert_curve);
        if self.invert_curve {
            let vivid = ((a.hypot(b) - PALE) / (VIVID - PALE)).clamp(0.0, 1.0);
            let vivid = vivid * vivid * (3.0 - 2.0 * vivid);
            mapped = mapped.max(vivid * (BRIGHT + BRIGHT_SLOPE * mapped));
        }
        let l_out = self.bg_lab[0] + mapped * (self.fg_lab[0] - self.bg_lab[0]);
        let a_spine = self.bg_lab[1] + mapped * (self.fg_lab[1] - self.bg_lab[1]);
        let b_spine = self.bg_lab[2] + mapped * (self.fg_lab[2] - self.bg_lab[2]);
        let spine_w = 1.0 / (1.0 + (a * a + b * b) * SPINE_FADE_INV_SQ);
        let a_base = a_spine * spine_w;
        let b_base = b_spine * spine_w;

        let mut lin = oklab_to_linear(l_out, a_base + a, b_base + b);
        if !in_gamut(lin) {
            let mut lo = 0.0f32;
            let mut hi = 1.0f32;
            for _ in 0..8 {
                let mid = 0.5 * (lo + hi);
                let probe = oklab_to_linear(l_out, a_base + mid * a, b_base + mid * b);
                if in_gamut(probe) {
                    lo = mid;
                } else {
                    hi = mid;
                }
            }
            lin = oklab_to_linear(l_out, a_base + lo * a, b_base + lo * b);
        }
        linear_to_rgb(lin, t)
    }

    #[inline(always)]
    fn recolor_pixel(&mut self, pixel: &mut [u8; 4], tables: &Tables) {
        let [b, g, r, _] = *pixel;
        let [r, g, b] = if b == g && g == r {
            self.gray_lut[r as usize]
        } else {
            let key = u32::from_ne_bytes([b, g, r, 255]);
            let slot = (key.wrapping_mul(0x9e37_79b1) >> (32 - SEEN)) as usize;
            if self.seen[slot].0 != key {
                self.seen[slot] = (key, self.map_rgb_with([r, g, b], tables));
            }
            self.seen[slot].1
        };
        *pixel = [b, g, r, 255];
    }

    pub(crate) fn recolor_slice(&mut self, bgra: &mut [u8]) {
        let tables = tables();
        let [r, g, b] = self.gray_lut[255];
        let paper = [[b, g, r, 255]; 8];
        let (groups, rest) = bgra.as_chunks_mut::<4>().0.as_chunks_mut::<8>();
        for group in groups {
            if *group == [[255; 4]; 8] {
                *group = paper;
            } else {
                for pixel in group {
                    self.recolor_pixel(pixel, tables);
                }
            }
        }
        for pixel in rest {
            self.recolor_pixel(pixel, tables);
        }
    }
}
