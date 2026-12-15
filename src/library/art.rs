//! Cover colours. Every book gets a colour that lights up the window while it plays:
//! taken from the cover art when there is one, otherwise from a fixed palette.

use std::path::Path;

pub type Rgb = (u8, u8, u8);

/// Colours for a typographic cover: background, motif, text, glow.
#[derive(Clone, Copy, Debug)]
pub struct Swatch {
    pub tint: (u8, u8, u8),
    pub shape: (u8, u8, u8),
    pub ink: (u8, u8, u8),
    pub glow: (u8, u8, u8),
    pub pattern: i32,
}

const fn rgb(v: u32) -> (u8, u8, u8) {
    ((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

const SWATCHES: [Swatch; 8] = [
    Swatch { tint: rgb(0xE8C9A0), shape: rgb(0xC4572E), ink: rgb(0x2A1A0E), glow: rgb(0xC4572E), pattern: 0 },
    Swatch { tint: rgb(0x2F5D57), shape: rgb(0x9FD3C0), ink: rgb(0xEAF4EE), glow: rgb(0x1F7A6A), pattern: 1 },
    Swatch { tint: rgb(0x1E2A5A), shape: rgb(0xF2B84B), ink: rgb(0xF4EBDD), glow: rgb(0x3B4CCA), pattern: 2 },
    Swatch { tint: rgb(0x3B1F2B), shape: rgb(0xD9577E), ink: rgb(0xF6DCE6), glow: rgb(0xD9577E), pattern: 3 },
    Swatch { tint: rgb(0xF2EFE8), shape: rgb(0x7A9A5B), ink: rgb(0x1B1B1B), glow: rgb(0x5E8A3C), pattern: 4 },
    Swatch { tint: rgb(0x101418), shape: rgb(0x59C3FF), ink: rgb(0xE6EDF5), glow: rgb(0x2A7FC4), pattern: 2 },
    Swatch { tint: rgb(0x2B3A55), shape: rgb(0xF2B84B), ink: rgb(0xF4EBDD), glow: rgb(0x3B4CCA), pattern: 0 },
    Swatch { tint: rgb(0x5E7C8A), shape: rgb(0x2E4550), ink: rgb(0xF1F5F7), glow: rgb(0x3F7C92), pattern: 1 },
];

pub fn swatch_for(title: &str) -> Swatch {
    SWATCHES[(crate::util::stable_hash(title) % SWATCHES.len() as u64) as usize]
}

/// Collection swatch colours, in the order new collections take them.
pub const COLLECTION_COLOURS: [&str; 6] = ["#FFB46B", "#8FA8FF", "#6FD3B4", "#F28DB2", "#F2D16B", "#B58CFF"];

fn to_hsv(r: f32, g: f32, b: f32) -> (f32, f32, f32) {
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let d = max - min;
    let h = if d == 0.0 {
        0.0
    } else if max == r {
        60.0 * (((g - b) / d) % 6.0)
    } else if max == g {
        60.0 * ((b - r) / d + 2.0)
    } else {
        60.0 * ((r - g) / d + 4.0)
    };
    let h = if h < 0.0 { h + 360.0 } else { h };
    let s = if max == 0.0 { 0.0 } else { d / max };
    (h, s, max)
}

fn from_hsv(h: f32, s: f32, v: f32) -> (u8, u8, u8) {
    let c = v * s;
    let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
    let m = v - c;
    let (r, g, b) = match h as u32 {
        0..=59 => (c, x, 0.0),
        60..=119 => (x, c, 0.0),
        120..=179 => (0.0, c, x),
        180..=239 => (0.0, x, c),
        240..=299 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    (((r + m) * 255.0) as u8, ((g + m) * 255.0) as u8, ((b + m) * 255.0) as u8)
}

/// Pick the most prominent vivid colour on a cover and tune it to work as a glow on a dark window.
/// Returns (glow, average) colours.
pub fn cover_colours(path: &Path) -> Option<(Rgb, Rgb)> {
    let img = image::open(path).ok()?.thumbnail(32, 32).to_rgb8();
    let mut bins = [(0.0f32, 0.0f32, 0.0f32, 0.0f32); 12];
    let (mut ar, mut ag, mut ab, mut n) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
    for p in img.pixels() {
        let (r, g, b) = (p[0] as f32 / 255.0, p[1] as f32 / 255.0, p[2] as f32 / 255.0);
        ar += r;
        ag += g;
        ab += b;
        n += 1.0;
        let (h, s, v) = to_hsv(r, g, b);
        let w = s * s * v;
        let bin = ((h / 30.0) as usize).min(11);
        bins[bin].0 += r * w;
        bins[bin].1 += g * w;
        bins[bin].2 += b * w;
        bins[bin].3 += w;
    }
    if n == 0.0 {
        return None;
    }
    let avg = ((ar / n * 255.0) as u8, (ag / n * 255.0) as u8, (ab / n * 255.0) as u8);
    let best = bins.iter().max_by(|a, b| a.3.total_cmp(&b.3))?;
    if best.3 < 0.5 {
        // A black-and-white cover: use a calm blue.
        return Some(((0x3B, 0x4C, 0xCA), avg));
    }
    let (h, s, _) = to_hsv(best.0 / best.3, best.1 / best.3, best.2 / best.3);
    Some((from_hsv(h, s.clamp(0.55, 0.85), 0.78), avg))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hsv_round_trip() {
        let (h, s, v) = to_hsv(0.77, 0.34, 0.18);
        let back = from_hsv(h, s, v);
        assert!((back.0 as i32 - 196).abs() <= 2, "{back:?}");
        assert!((back.1 as i32 - 87).abs() <= 2, "{back:?}");
    }

    #[test]
    fn swatch_is_stable() {
        assert_eq!(swatch_for("Fjordlight").pattern, swatch_for("Fjordlight").pattern);
    }
}
