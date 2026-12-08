//! OKLCH ↔ sRGB conversion with CSS Color 4 gamut mapping, the `oklch()`/`#hex` parser of the
//! theme file, and WCAG 2.2 contrast.
//!
//! The math follows `docs/src/prepare/ui-oklch.md` §2 (Ottosson's Oklab matrices, the sRGB
//! transfer function) and §3.2 (CSS Color 4 §14.2.2 binary search with local MINDE). gpui's own
//! colour conversions clamp instead of gamut-mapping, so every token goes through [`to_rgba`]
//! before it reaches a gpui setter.

use gpui::Rgba;

/// A colour in OKLCH: lightness 0..=1, chroma ≥ 0, hue in degrees, alpha 0..=1.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Oklch {
    /// Perceived lightness, 0 (black) to 1 (white).
    pub l: f64,
    /// Chroma; about 0..0.37 inside sRGB.
    pub c: f64,
    /// Hue angle in degrees.
    pub h: f64,
    /// Opacity, 0 (transparent) to 1 (opaque).
    pub alpha: f64,
}

/// Builds an opaque [`Oklch`] value; usable in `const` palettes.
pub const fn oklch(l: f64, c: f64, h: f64) -> Oklch {
    Oklch {
        l,
        c,
        h,
        alpha: 1.0,
    }
}

/// Just-noticeable difference in ΔEOK (CSS Color 4 §14.2.2).
const JND: f64 = 0.02;
/// Binary-search resolution on chroma (CSS Color 4 §14.2.2).
const EPS: f64 = 0.0001;
/// The chroma that CSS maps to `100%` (CSS Color 4 §9.4).
const CHROMA_PERCENT_REF: f64 = 0.4;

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

/// Converts gamma-encoded sRGB (0..=1 per channel) to OKLCH (ui-oklch.md §2.4).
pub fn from_srgb(rgb: [f64; 3], alpha: f64) -> Oklch {
    let [l, a, b] = srgb_to_oklab(rgb);
    Oklch {
        l,
        c: a.hypot(b),
        h: b.atan2(a).to_degrees().rem_euclid(360.0),
        alpha,
    }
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
    let Oklch { l, c, h, .. } = colour;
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

/// Gamut-maps `colour` and returns a gpui [`Rgba`] with its alpha.
pub fn to_rgba(colour: Oklch) -> Rgba {
    let [r, g, b] = gamut_map_srgb(colour);
    Rgba::new(r as f32, g as f32, b as f32, colour.alpha as f32)
}

/// Parses a theme-file colour (ui-oklch.md §5.4): `oklch(L C H)`, `oklch(L C H / A)`,
/// `#RRGGBB` or `#RRGGBBAA`.
///
/// L, C and A take a number or a percentage (L and A: `100%` = 1; C: `100%` = 0.4), H a number
/// of degrees with an optional `deg` unit. As in CSS, L and A are clamped to 0..=1 and C to
/// ≥ 0; the hue wraps into 0..360. Only the lowercase, space-separated form is accepted: no
/// commas, no `none`, no other functions. Returns `None` for anything else.
pub fn parse(input: &str) -> Option<Oklch> {
    let input = input.trim();
    if let Some(hex) = input.strip_prefix('#') {
        return parse_hex(hex);
    }
    let body = input.strip_prefix("oklch(")?.strip_suffix(')')?;
    let (lch, alpha) = match body.split_once('/') {
        Some((lch, alpha)) => (lch, Some(alpha)),
        None => (body, None),
    };
    let [l, c, h] = exactly(lch)?;
    let alpha = match alpha {
        Some(alpha) => {
            let [alpha] = exactly(alpha)?;
            number_or_percent(alpha, 1.0)?.clamp(0.0, 1.0)
        }
        None => 1.0,
    };
    Some(Oklch {
        l: number_or_percent(l, 1.0)?.clamp(0.0, 1.0),
        c: number_or_percent(c, CHROMA_PERCENT_REF)?.max(0.0),
        h: number(h.strip_suffix("deg").unwrap_or(h))?.rem_euclid(360.0),
        alpha,
    })
}

/// Splits `s` at whitespace into exactly `N` components.
fn exactly<const N: usize>(s: &str) -> Option<[&str; N]> {
    let mut parts = s.split_whitespace();
    let mut out = [""; N];
    for slot in &mut out {
        *slot = parts.next()?;
    }
    parts.next().is_none().then_some(out)
}

fn number(s: &str) -> Option<f64> {
    s.parse::<f64>().ok().filter(|v| v.is_finite())
}

/// A number, or a percentage of `percent_ref`.
fn number_or_percent(s: &str, percent_ref: f64) -> Option<f64> {
    match s.strip_suffix('%') {
        Some(percent) => number(percent).map(|v| v / 100.0 * percent_ref),
        None => number(s),
    }
}

fn parse_hex(hex: &str) -> Option<Oklch> {
    if !matches!(hex.len(), 6 | 8) || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    // All-ASCII, so byte slicing is on char boundaries.
    let byte = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).map(|v| f64::from(v) / 255.0);
    let rgb = [byte(0).ok()?, byte(2).ok()?, byte(4).ok()?];
    let alpha = if hex.len() == 8 { byte(6).ok()? } else { 1.0 };
    Some(from_srgb(rgb, alpha))
}

/// WCAG 2.2 relative luminance of an opaque colour.
fn relative_luminance([r, g, b]: [f64; 3]) -> f64 {
    0.2126 * decode(r) + 0.7152 * decode(g) + 0.0722 * decode(b)
}

/// WCAG 2.2 contrast ratio `(L1 + 0.05) / (L2 + 0.05)` of `fg` drawn on `bg`, always ≥ 1.
///
/// A translucent `fg` is first composited over `bg` (in gamma-encoded sRGB); `bg` is taken as
/// opaque, since what lies beneath it is not known here.
pub fn contrast_ratio(fg: Rgba, bg: Rgba) -> f64 {
    let channels = |c: Rgba| [c.color.red, c.color.green, c.color.blue].map(f64::from);
    let (alpha, bg) = (f64::from(fg.alpha), channels(bg));
    let mut fg = channels(fg);
    for (f, b) in fg.iter_mut().zip(bg) {
        *f = *f * alpha + b * (1.0 - alpha);
    }
    let (la, lb) = (relative_luminance(fg), relative_luminance(bg));
    (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
}

/// The 8-bit `0xRRGGBB` value of an sRGB colour (alpha dropped).
#[cfg(test)]
pub(crate) fn to_hex(colour: Rgba) -> u32 {
    let q = |v: f32| (f64::from(v) * 255.0).round() as u32;
    let c = colour.color;
    (q(c.red) << 16) | (q(c.green) << 8) | q(c.blue)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// ui-oklch.md §2.5: LINE green round-trips exactly. It is the colour our accent must stay
    /// away from, so it stays a fixture of the conversion tests.
    #[test]
    fn line_green_round_trip() {
        assert_eq!(to_hex(to_rgba(oklch(0.7245, 0.2053, 148.63))), 0x06C755);
        let back = parse("#06C755").unwrap();
        assert!((back.l - 0.7245).abs() < 1e-3, "{back:?}");
        assert!((back.c - 0.2053).abs() < 1e-3, "{back:?}");
        assert!((back.h - 148.63).abs() < 0.1, "{back:?}");
    }

    /// ui-oklch.md §3.1: the CSS gamut map keeps L and H, unlike a per-channel clip.
    #[test]
    fn gamut_map_matches_css_example() {
        assert_eq!(to_hex(to_rgba(oklch(0.70, 0.30, 150.0))), 0x00C248);
    }

    #[test]
    fn hex_round_trips_through_oklch() {
        for hex in [
            0x000000, 0xFFFFFF, 0xFF0000, 0x00FF00, 0x0000FF, 0x23BA7D, 0x808080, 0x010203,
        ] {
            let colour = parse(&format!("#{hex:06X}")).unwrap();
            assert_eq!(to_hex(to_rgba(colour)), hex, "{colour:?}");
        }
    }

    #[test]
    fn contrast_of_black_on_white_is_21() {
        let ratio = contrast_ratio(to_rgba(oklch(1.0, 0.0, 0.0)), to_rgba(oklch(0.0, 0.0, 0.0)));
        assert!((ratio - 21.0).abs() < 1e-9);
    }

    #[test]
    fn translucent_foreground_is_composited_over_the_background() {
        let white = to_rgba(oklch(1.0, 0.0, 0.0));
        let clear_black = to_rgba(parse("oklch(0 0 0 / 0)").unwrap());
        assert!((contrast_ratio(clear_black, white) - 1.0).abs() < 1e-9);
    }

    /// ui-oklch.md §5.4 parsing rules: accepted forms.
    #[test]
    fn parser_accepts_the_documented_forms() {
        let cases = [
            ("oklch(0.5 0.1 150)", oklch(0.5, 0.1, 150.0)),
            ("  oklch( 0.5   0.1 150 )  ", oklch(0.5, 0.1, 150.0)),
            ("oklch(50% 25% 150deg)", oklch(0.5, 0.1, 150.0)),
            ("oklch(1.2 -0.1 -30)", oklch(1.0, 0.0, 330.0)),
            ("oklch(0.5 0.1 510)", oklch(0.5, 0.1, 150.0)),
            ("oklch(.5 .1 1.5e2)", oklch(0.5, 0.1, 150.0)),
        ];
        for (input, expected) in cases {
            let parsed = parse(input).unwrap_or_else(|| panic!("{input:?} rejected"));
            assert!(
                (parsed.l - expected.l).abs() < 1e-12
                    && (parsed.c - expected.c).abs() < 1e-12
                    && (parsed.h - expected.h).abs() < 1e-9
                    && parsed.alpha == 1.0,
                "{input:?} → {parsed:?}"
            );
        }
        for (input, alpha) in [
            ("oklch(0.5 0.1 150 / 0.25)", 0.25),
            ("oklch(0.5 0.1 150/40%)", 0.4),
            ("oklch(0.5 0.1 150 / 2)", 1.0),
            ("#11223380", 128.0 / 255.0),
        ] {
            let parsed = parse(input).unwrap_or_else(|| panic!("{input:?} rejected"));
            assert!(
                (parsed.alpha - alpha).abs() < 1e-12,
                "{input:?} → {parsed:?}"
            );
        }
        assert_eq!(to_hex(to_rgba(parse("#a5e9ca").unwrap())), 0xA5E9CA);
    }

    /// ui-oklch.md §5.4 parsing rules: rejected forms.
    #[test]
    fn parser_rejects_everything_else() {
        for input in [
            "",
            "oklch(0.5 0.1)",
            "oklch(0.5 0.1 150 20)",
            "oklch(0.5, 0.1, 150)",
            "oklch(none 0.1 150)",
            "oklch(0.5 0.1 150 /)",
            "oklch(0.5 0.1 150 / 0.5 0.5)",
            "oklch(0.5 0.1 150",
            "OKLCH(0.5 0.1 150)",
            "oklch(0.5 0.1 150rad)",
            "oklch(inf 0.1 150)",
            "oklch(NaN 0.1 150)",
            "oklab(0.5 0.1 0.1)",
            "rgb(0 0 0)",
            "#FFF",
            "#FFFFF",
            "#GGGGGG",
            "#+FFFFFF",
            "#ＦＦＦＦＦＦ",
            "green",
        ] {
            assert_eq!(parse(input), None, "{input:?} accepted");
        }
    }
}
