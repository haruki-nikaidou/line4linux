//! The tray icon: the line4linux logo (`app/line-gui/assets/io.github.haruki_nikaidou.Line4Linux.svg`),
//! a bold "L" of two rectangles, rasterised as ARGB32 pixmaps. No icon theme has the logo until
//! a package installs it, so the tray sends pixels, not an icon name.

use std::sync::LazyLock;

use ksni::Icon;

/// Side of the logo's square canvas.
const CANVAS: f64 = 256.0;

/// The logo's rectangles on the canvas: `(left, top, right, bottom)`.
const STEM: Rect = (68.0, 32.0, 116.0, 224.0);
const FOOT: Rect = (68.0, 176.0, 188.0, 224.0);

/// The logo's colour, the theme accent `oklch(0.7 0.15 160)` (`ui-oklch.md` §5) as sRGB.
const COLOUR: [u8; 3] = [0x23, 0xBA, 0x7D];

/// Pixmap sizes; the tray host scales the closest one.
const SIZES: [u16; 6] = [16, 22, 24, 32, 48, 64];

type Rect = (f64, f64, f64, f64);

/// The logo at every size in [`SIZES`].
pub fn pixmaps() -> Vec<Icon> {
    static PIXMAPS: LazyLock<Vec<Icon>> =
        LazyLock::new(|| SIZES.iter().map(|&size| render(size)).collect());
    PIXMAPS.clone()
}

/// The logo on a `size`×`size` pixmap, anti-aliased by the exact area each pixel covers.
fn render(size: u16) -> Icon {
    let scale = CANVAS / f64::from(size);
    let overlap = intersection(STEM, FOOT);
    let mut data = Vec::with_capacity(usize::from(size) * usize::from(size) * 4);
    for y in 0..size {
        for x in 0..size {
            let (left, top) = (f64::from(x) * scale, f64::from(y) * scale);
            let pixel = (left, top, left + scale, top + scale);
            // The rectangles overlap at the corner, so their union counts it once.
            let covered = area(intersection(pixel, STEM)) + area(intersection(pixel, FOOT))
                - area(intersection(pixel, overlap));
            let alpha = (covered / (scale * scale) * 255.0)
                .round()
                .clamp(0.0, 255.0) as u8;
            // ARGB32 in network byte order, not premultiplied.
            data.extend([alpha, COLOUR[0], COLOUR[1], COLOUR[2]]);
        }
    }
    Icon {
        width: i32::from(size),
        height: i32::from(size),
        data,
    }
}

fn intersection(a: Rect, b: Rect) -> Rect {
    (a.0.max(b.0), a.1.max(b.1), a.2.min(b.2), a.3.min(b.3))
}

/// Area of `rect`; 0 when it is empty.
fn area(rect: Rect) -> f64 {
    (rect.2 - rect.0).max(0.0) * (rect.3 - rect.1).max(0.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The coverage of every pixel adds up to the logo's area: the corner where the
    /// rectangles overlap is not counted twice, and nothing outside them is drawn.
    #[test]
    fn coverage_adds_up_to_the_logos_area() {
        let logo = area(STEM) + area(FOOT) - area(intersection(STEM, FOOT));
        for size in SIZES {
            let icon = render(size);
            let covered: f64 = icon
                .data
                .as_chunks::<4>()
                .0
                .iter()
                .map(|[alpha, ..]| f64::from(*alpha) / 255.0)
                .sum();
            let expected = logo / (CANVAS * CANVAS) * f64::from(size) * f64::from(size);
            // Each pixel's alpha is rounded to 1/255.
            let tolerance = f64::from(size) * f64::from(size) / 510.0;
            assert!(
                (covered - expected).abs() <= tolerance,
                "{size}px: covered {covered}, expected {expected}"
            );
        }
    }
}
