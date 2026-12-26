use std::sync::OnceLock;

const LINEAR_LUT_LEN: usize = 16385;
const LINEAR_LUT_SCALE: f32 = (LINEAR_LUT_LEN - 1) as f32;
const LIGHTNESS_KNEE: f32 = 0.75;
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
    let l = 0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b;
    let m = 0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b;
    let s = 0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b;

    let l_ = fast_cbrt(l);
    let m_ = fast_cbrt(m);
    let s_ = fast_cbrt(s);

    [
        0.2104542553 * l_ + 0.7936177850 * m_ - 0.0040720468 * s_,
        1.9779984951 * l_ - 2.4285922050 * m_ + 0.4505937099 * s_,
        0.0259040371 * l_ + 0.7827717662 * m_ - 0.8086757660 * s_,
    ]
}

#[inline(always)]
fn oklab_to_linear(l: f32, a: f32, b: f32) -> [f32; 3] {
    let l_ = l + 0.3963377774 * a + 0.2158037573 * b;
    let m_ = l - 0.1055613458 * a - 0.0638541728 * b;
    let s_ = l - 0.0894841775 * a - 1.2914855480 * b;

    let l3 = l_ * l_ * l_;
    let m3 = m_ * m_ * m_;
    let s3 = s_ * s_ * s_;

    [
        4.0767416621 * l3 - 3.3077115913 * m3 + 0.2309699292 * s3,
        -1.2684380046 * l3 + 2.6097574011 * m3 - 0.3413193965 * s3,
        -0.0041960863 * l3 - 0.7034186147 * m3 + 1.7076147010 * s3,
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

    #[inline(always)]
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
        let mapped = Self::map_t(1.0 - l, self.invert_curve);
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
    pub(crate) fn recolor_slice(&self, bgra: &mut [u8]) {
        let t = tables();
        let bg_px = [self.gray_lut[255][2], self.gray_lut[255][1], self.gray_lut[255][0], 255];
        let mut last_in = [0u8; 3];
        let mut last_out = [self.gray_lut[0][2], self.gray_lut[0][1], self.gray_lut[0][0]];
        for px in bgra.chunks_exact_mut(4) {
            let b = px[0];
            let g = px[1];
            let r = px[2];
            if b == g && g == r {
                if r == 255 {
                    px.copy_from_slice(&bg_px);
                } else {
                    let out = self.gray_lut[r as usize];
                    px[0] = out[2];
                    px[1] = out[1];
                    px[2] = out[0];
                    px[3] = 255;
                }
            } else if [b, g, r] == last_in {
                px[0] = last_out[0];
                px[1] = last_out[1];
                px[2] = last_out[2];
                px[3] = 255;
            } else {
                let out = self.map_rgb_with([r, g, b], t);
                last_in = [b, g, r];
                last_out = [out[2], out[1], out[0]];
                px[0] = last_out[0];
                px[1] = last_out[1];
                px[2] = last_out[2];
                px[3] = 255;
            }
        }
    }
}
