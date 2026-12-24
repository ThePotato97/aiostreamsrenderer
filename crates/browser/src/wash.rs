//! The AIOStreams art wash, as the app's `lib/artwork/wash.ts` makes it: the art read at a 96 x 54 grid, blurred
//! and toned in linear light. That much is here, on 5,184 cells, as the colours the page takes come from it; the
//! GPU draws the grid out to the wash (`paint`'s `wash`). Values the app keeps in `Float32Array`s are `f32` here,
//! and its arithmetic, in doubles, is `f64`.
use image::RgbaImage;
use paint::{WASH_GRID, WASH_GRID_TEXELS};
use std::sync::LazyLock;

const W: usize = WASH_GRID.0 as usize;
const H: usize = WASH_GRID.1 as usize;
const BOX_RADIUS: usize = 8;
const MEAN: f64 = 0.045;
const MIN_GAIN: f64 = 0.08;
const MAX_GAIN: f64 = 1.2;
const WHITE: f64 = 0.2;
const SATURATION: f64 = 1.5;
const PANEL_LIGHTNESS: f64 = 0.1;
const PANEL_SATURATION: f64 = 0.32;
const LUT: usize = 4096;

static TO_LINEAR: LazyLock<[f32; 256]> = LazyLock::new(|| {
    std::array::from_fn(|i| {
        let c = i as f64 / 255.0;
        (if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }) as f32
    })
});

fn to_srgb(i: usize) -> f64 {
    let c = i as f64 / LUT as f64;
    (255.0
        * if c <= 0.0031308 {
            c * 12.92
        } else {
            1.055 * c.powf(1.0 / 2.4) - 0.055
        }) as f32 as f64
}

pub struct Wash {
    /// The grid as the GPU takes it, [`WASH_GRID_TEXELS`] in size.
    pub grid: Vec<u8>,
    /// The colour along the bottom edge, as `#rrggbb`.
    pub tint: String,
    /// A dark, quiet shade of the whole, for panels over it.
    pub panel: String,
}

/// As the app's `Math.round`.
fn round(v: f64) -> f64 {
    (v + 0.5).floor()
}

fn hex(rgb: [f64; 3]) -> String {
    let [r, g, b] = rgb.map(|v| round(v).clamp(0.0, 255.0) as u8);
    format!("#{r:02x}{g:02x}{b:02x}")
}

/// `rgb` (0-255) with its lightness set and saturation capped, as HSL does it.
fn shade(rgb: [f64; 3], lightness: f64, saturation: f64) -> String {
    let [r, g, b] = rgb.map(|v| v / 255.0);
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let d = max - min;
    let l = (max + min) / 2.0;
    let s = if d != 0.0 {
        saturation.min(d / (1.0 - (2.0 * l - 1.0).abs()))
    } else {
        0.0
    };
    let h = if d == 0.0 {
        0.0
    } else if max == r {
        ((g - b) / d + 6.0) % 6.0
    } else if max == g {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    let a = s * lightness.min(1.0 - lightness);
    let f = |n: f64| {
        let k = (n + h * 2.0) % 12.0;
        255.0 * (lightness - a * (-1f64).max((k - 3.0).min(9.0 - k).min(1.0)))
    };
    hex([f(0.0), f(8.0), f(4.0)])
}

/// One box pass along rows (`step` 1) or columns (`step` W), edges held.
fn box_pass(
    src: &[f32],
    dst: &mut [f32],
    lines: usize,
    length: usize,
    line_step: usize,
    step: usize,
) {
    let r = BOX_RADIUS;
    let scale = 1.0 / (2 * r + 1) as f64;
    for line in 0..lines {
        let base = line * line_step;
        let last = base + (length - 1) * step;
        let mut sum = src[base] as f64 * (r + 1) as f64;
        for i in 1..=r {
            sum += src[base + i.min(length - 1) * step] as f64;
        }
        for i in 0..length {
            dst[base + i * step] = (sum * scale) as f32;
            let add = i + r + 1;
            let drop = i as isize - r as isize;
            let added = src[if add < length {
                base + add * step
            } else {
                last
            }] as f64;
            let dropped = src[if drop > 0 {
                base + drop as usize * step
            } else {
                base
            }] as f64;
            sum += added - dropped;
        }
    }
}

fn smoothstep(a: f64, b: f64, x: f64) -> f64 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// The middle of `bitmap` at the grid's shape, read as the app's canvas reads it here.
pub fn grid_of(bitmap: &RgbaImage) -> RgbaImage {
    let (w, h) = (bitmap.width() as f64, bitmap.height() as f64);
    let scale = (W as f64 / w).max(H as f64 / h);
    let (sw, sh) = (W as f64 / scale, H as f64 / scale);
    let [x, y, pw, ph] =
        [(w - sw) / 2.0, (h - sh) / 2.0, sw, sh].map(|v| v.max(0.0).round() as u32);
    let part = image::imageops::crop_imm(bitmap, x, y, pw.max(1), ph.max(1));
    image::imageops::thumbnail(&*part, W as u32, H as u32)
}

/// The wash of `art`, the art drawn at the grid's size.
pub fn wash(art: &RgbaImage) -> Wash {
    let n = W * H;
    let px = art.as_raw();
    let mut channels: [Vec<f32>; 3] =
        std::array::from_fn(|c| (0..n).map(|i| TO_LINEAR[px[i * 4 + c] as usize]).collect());
    let mut scratch = vec![0f32; n];
    for channel in &mut channels {
        for _ in 0..3 {
            box_pass(channel, &mut scratch, H, W, W, 1);
            box_pass(&scratch, channel, W, H, 1, W);
        }
    }
    let [r, g, b] = &channels;
    let mut mean = 0.0;
    for i in 0..n {
        mean += 0.2126 * r[i] as f64 + 0.7152 * g[i] as f64 + 0.0722 * b[i] as f64;
    }
    mean /= n as f64;
    let gain = MAX_GAIN.min(MIN_GAIN.max(MEAN / if mean != 0.0 { mean } else { 1e-4 }));

    let (gw, gh) = WASH_GRID_TEXELS;
    let mut grid = vec![0u8; (gw * gh * 4) as usize];
    let mut edge = [0f64; 3];
    let mut whole = [0f64; 3];
    let edge_from = H - 4;
    for y in 0..H {
        let v = y as f64 / (H - 1) as f64;
        // Darker towards the bottom, where rows and text sit, and a little at the sides.
        let fall = 1.0 - 0.3 * smoothstep(0.3, 1.0, v);
        for x in 0..W {
            let i = y * W + x;
            let u = (2 * x) as f64 / (W - 1) as f64 - 1.0;
            let shade = fall * (1.0 - 0.12 * u * u);
            let c = [r[i], g[i], b[i]].map(|c| c as f64 * gain);
            let lum = 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
            let c = c.map(|c| (lum + (c - lum) * SATURATION).max(0.0));
            let toned = 1.0 / (1.0 + lum / WHITE);
            let mut bits = [0u16; 3];
            for k in 0..3 {
                whole[k] += c[k] * toned;
                if y >= edge_from {
                    edge[k] += c[k] * toned;
                }
                let value = (c[k] * toned * shade) as f32 as f64;
                bits[k] = (value.min(1.0) * 65535.0).round() as u16;
            }
            let o = i * 8;
            let [r, g, b] = bits.map(u16::to_be_bytes);
            grid[o..o + 8].copy_from_slice(&[r[0], r[1], g[0], g[1], b[0], b[1], 0, 255]);
        }
    }
    // Before the vignette, which would leave it all but black.
    let srgb = |sum: [f64; 3], cells: usize| {
        sum.map(|v| to_srgb(LUT.min(((v / cells as f64) * LUT as f64) as usize)))
    };
    Wash {
        grid,
        tint: hex(srgb(edge, (H - edge_from) * W)),
        panel: shade(srgb(whole, n), PANEL_LIGHTNESS, PANEL_SATURATION),
    }
}
