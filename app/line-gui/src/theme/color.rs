//! OKLCH → sRGB conversion with CSS Color 4 gamut mapping; WCAG contrast for the palette tests.
//!
//! The math follows `docs/src/prepare/ui-oklch.md` §2 (Ottosson's Oklab matrices, the sRGB
//! transfer function) and §3.2 (CSS Color 4 §14.2.2 binary search with local MINDE). gpui's own
//! colour conversions clamp instead of gamut-mapping, so every token goes through [`to_rgba`]
//! before it reaches a gpui setter.

use gpui::Rgba;

/// A colour in OKLCH: lightness 0..=1, chroma ≥ 0, hue in degrees.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Oklch {
    /// Perceived lightness, 0 (black) to 1 (white).
    pub l: f64,
    /// Chroma; about 0..0.37 inside sRGB.
    pub c: f64,
    /// Hue angle in degrees.
    pub h: f64,
}

/// Builds an [`Oklch`] value; usable in `const` palettes.
pub const fn oklch(l: f64, c: f64, h: f64) -> Oklch {
    Oklch { l, c, h }
}

/// Just-noticeable difference in ΔEOK (CSS Color 4 §14.2.2).
const JND: f64 = 0.02;
/// Binary-search resolution on chroma (CSS Color 4 §14.2.2).
const EPS: f64 = 0.0001;

fn oklab_to_linear_srgb([l, a, b]: [f64; 3]) -> [f64; 3] {
    let l_ = l + 0.396_337_777_4 * a + 0.215_803_757_3 * b;
    let m_ = l - 0.105_561_345_8 * a - 0.063_854_172_8 * b;
    let s_ = l - 0.089_484_177_5 * a - 1.291_485_548_0 * b;
    let (l3, m3, s3) = (l_ * l_ * l_, m_ * m_ * m_, s_ * s_ * s_);
    [
        4.076_741_662_1 * l3 - 3.307_711_591_3 * m3 + 0.230_969_929_2 * s3,
        -1.268_438_004_6 * l3 + 2.609_757_401_1 * m3 - 0.341_319_396_5 * s3,
        -0.004_196_086_3 * l3 - 0.703_418_614_7 * m3 + 1.707_614_701_0 * s3,
    ]
}

fn linear_srgb_to_oklab([r, g, b]: [f64; 3]) -> [f64; 3] {
    let l = (0.412_221_470_8 * r + 0.536_332_536_3 * g + 0.051_445_992_9 * b).cbrt();
    let m = (0.211_903_498_2 * r + 0.680_699_545_1 * g + 0.107_396_956_6 * b).cbrt();
    let s = (0.088_302_461_9 * r + 0.281_718_837_6 * g + 0.629_978_700_5 * b).cbrt();
    [
        0.210_454_255_3 * l + 0.793_617_785_0 * m - 0.004_072_046_8 * s,
        1.977_998_495_1 * l - 2.428_592_205_0 * m + 0.450_593_709_9 * s,
        0.025_904_037_1 * l + 0.782_771_766_2 * m - 0.808_675_766_0 * s,
    ]
}

/// sRGB transfer function, sign-preserving (CSS Color 4 §10.2).
fn encode(x: f64) -> f64 {
    if x.abs() <= 0.003_130_8 {
        12.92 * x
    } else {
        x.signum() * (1.055 * x.abs().powf(1.0 / 2.4) - 0.055)
    }
}

/// Inverse sRGB transfer function, sign-preserving (CSS Color 4 §10.2).
fn decode(v: f64) -> f64 {
    if v.abs() <= 0.040_45 {
        v / 12.92
    } else {
        v.signum() * ((v.abs() + 0.055) / 1.055).powf(2.4)
    }
}

/// Gamma-encoded sRGB, not clamped (may lie outside 0..=1).
fn oklch_to_srgb(l: f64, c: f64, h: f64) -> [f64; 3] {
    let (sin, cos) = h.to_radians().sin_cos();
    oklab_to_linear_srgb([l, c * cos, c * sin]).map(encode)
}

fn srgb_to_oklab(rgb: [f64; 3]) -> [f64; 3] {
    linear_srgb_to_oklab(rgb.map(decode))
}

fn delta_eok(x: [f64; 3], y: [f64; 3]) -> f64 {
    let (a, b) = (srgb_to_oklab(x), srgb_to_oklab(y));
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

fn in_gamut(rgb: [f64; 3]) -> bool {
    rgb.iter().all(|v| (-1e-6..=1.0 + 1e-6).contains(v))
}

fn clip(rgb: [f64; 3]) -> [f64; 3] {
    rgb.map(|v| v.clamp(0.0, 1.0))
}

/// Maps `colour` into sRGB with the CSS Color 4 algorithm (§14.2.2): keep L and H, reduce C
/// until the clipped result is within one JND. Returns gamma-encoded sRGB in 0..=1.
pub fn gamut_map_srgb(colour: Oklch) -> [f64; 3] {
    let Oklch { l, c, h } = colour;
    if l >= 1.0 {
        return [1.0; 3];
    }
    if l <= 0.0 {
        return [0.0; 3];
    }
    let mut current = oklch_to_srgb(l, c, h);
    if in_gamut(current) {
        return clip(current);
    }
    let mut clipped = clip(current);
    if delta_eok(clipped, current) < JND {
        return clipped;
    }
    let (mut min, mut max, mut min_in_gamut) = (0.0, c, true);
    while max - min > EPS {
        let chroma = (min + max) / 2.0;
        current = oklch_to_srgb(l, chroma, h);
        if min_in_gamut && in_gamut(current) {
            min = chroma;
            continue;
        }
        clipped = clip(current);
        let e = delta_eok(clipped, current);
        if e < JND {
            if JND - e < EPS {
                return clipped;
            }
            min_in_gamut = false;
            min = chroma;
        } else {
            max = chroma;
        }
    }
    clipped
}

/// Gamut-maps `colour` and returns an opaque gpui [`Rgba`].
pub fn to_rgba(colour: Oklch) -> Rgba {
    let [r, g, b] = gamut_map_srgb(colour);
    Rgba::new(r as f32, g as f32, b as f32, 1.0)
}

/// WCAG 2.2 relative luminance of an opaque colour.
#[cfg(test)]
fn relative_luminance(colour: Rgba) -> f64 {
    let lin = |v: f32| decode(f64::from(v));
    let c = colour.color;
    0.2126 * lin(c.red) + 0.7152 * lin(c.green) + 0.0722 * lin(c.blue)
}

/// WCAG 2.2 contrast ratio `(L1 + 0.05) / (L2 + 0.05)`, always ≥ 1. The palette tests use it
/// to keep ui-oklch.md §5.3 as a regression check.
#[cfg(test)]
pub(crate) fn contrast_ratio(a: Rgba, b: Rgba) -> f64 {
    let (la, lb) = (relative_luminance(a), relative_luminance(b));
    (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
}

#[cfg(test)]
fn to_hex(colour: Rgba) -> u32 {
    let q = |v: f32| (f64::from(v) * 255.0).round() as u32;
    let c = colour.color;
    (q(c.red) << 16) | (q(c.green) << 8) | q(c.blue)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// ui-oklch.md §2.5: LINE green round-trips exactly.
    #[test]
    fn line_green_round_trip() {
        assert_eq!(to_hex(to_rgba(oklch(0.7245, 0.2053, 148.63))), 0x06C755);
        let [l, a, b] = srgb_to_oklab([6.0 / 255.0, 199.0 / 255.0, 85.0 / 255.0]);
        assert!((l - 0.7245).abs() < 1e-3);
        assert!((a.hypot(b) - 0.2053).abs() < 1e-3);
        assert!((b.atan2(a).to_degrees() - 148.63).abs() < 0.1);
    }

    /// ui-oklch.md §3.1: the CSS gamut map keeps L and H, unlike a per-channel clip.
    #[test]
    fn gamut_map_matches_css_example() {
        assert_eq!(to_hex(to_rgba(oklch(0.70, 0.30, 150.0))), 0x00C248);
    }

    /// ui-oklch.md §5.1/§5.2 neutrals that the accent shift does not touch.
    #[test]
    fn neutral_hex_values() {
        for (colour, hex) in [
            (oklch(0.975, 0.004, 150.0), 0xF5F7F5),
            (oklch(0.25, 0.01, 150.0), 0x1E231F),
            (oklch(0.18, 0.006, 150.0), 0x101210),
            (oklch(0.87, 0.07, 250.0), 0xB2D9FF),
            (oklch(1.0, 0.0, 0.0), 0xFFFFFF),
        ] {
            assert_eq!(to_hex(to_rgba(colour)), hex, "{colour:?}");
        }
    }

    #[test]
    fn contrast_of_black_on_white_is_21() {
        let ratio = contrast_ratio(to_rgba(oklch(1.0, 0.0, 0.0)), to_rgba(oklch(0.0, 0.0, 0.0)));
        assert!((ratio - 21.0).abs() < 1e-9);
    }
}
