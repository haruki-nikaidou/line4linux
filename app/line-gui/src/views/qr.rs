//! The login QR code: the `qrcode` crate builds the module matrix, a canvas paints it with the
//! `qr_dark` / `qr_light` tokens (black on white in both themes, ui-oklch.md §5).

use std::rc::Rc;

use gpui::{Bounds, IntoElement, PaintQuad, Pixels, Styled as _, canvas, point, size};
use qrcode::{Color, EcLevel, QrCode};

use crate::theme::Tokens;

/// Modules of quiet zone on every side (ISO/IEC 18004 asks for four).
const QUIET_ZONE: usize = 4;

/// A QR code's modules, row by row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QrMatrix {
    width: usize,
    dark: Vec<bool>,
}

impl QrMatrix {
    /// Encodes `data` with error correction level M; `None` if it does not fit in a QR code.
    pub fn encode(data: &str) -> Option<Self> {
        let code = QrCode::with_error_correction_level(data, EcLevel::M).ok()?;
        Some(Self {
            width: code.width(),
            dark: code
                .into_colors()
                .into_iter()
                .map(|c| c == Color::Dark)
                .collect(),
        })
    }

    /// Modules per side, without the quiet zone.
    pub fn width(&self) -> usize {
        self.width
    }

    /// Runs of dark modules as `(row, first column, length)`, so a row paints in few quads.
    fn dark_runs(&self) -> impl Iterator<Item = (usize, usize, usize)> + '_ {
        self.dark
            .chunks(self.width)
            .enumerate()
            .flat_map(|(y, row)| {
                let mut runs = Vec::new();
                let mut x = 0;
                while x < row.len() {
                    if row[x] {
                        let start = x;
                        while x < row.len() && row[x] {
                            x += 1;
                        }
                        runs.push((y, start, x - start));
                    } else {
                        x += 1;
                    }
                }
                runs
            })
    }
}

/// `matrix` drawn as a `side`-sized square including the quiet zone.
pub fn qr_code(matrix: Rc<QrMatrix>, side: Pixels, t: &Tokens) -> impl IntoElement {
    let (dark, light) = (t.qr_dark, t.qr_light);
    canvas(
        |_, _, _| (),
        move |bounds: Bounds<Pixels>, (), window, _| {
            window.paint_quad(PaintQuad::new(bounds).background(light));
            let cell = bounds.size.width * (1.0 / (matrix.width() + 2 * QUIET_ZONE) as f32);
            for (y, x, len) in matrix.dark_runs() {
                let origin = point(
                    bounds.origin.x + cell * (x + QUIET_ZONE),
                    bounds.origin.y + cell * (y + QUIET_ZONE),
                );
                window.paint_quad(
                    PaintQuad::new(Bounds::new(origin, size(cell * len, cell))).background(dark),
                );
            }
        },
    )
    .size(side)
    .flex_shrink_0()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_a_login_url_and_merges_runs() {
        let matrix =
            QrMatrix::encode("https://line4linux.invalid/demo/login/0123456789abcdef").unwrap();
        // 21 + 4k modules per side.
        assert_eq!((matrix.width() - 21) % 4, 0);
        let painted: usize = matrix.dark_runs().map(|(_, _, len)| len).sum();
        assert_eq!(painted, matrix.dark.iter().filter(|d| **d).count());
        // The top-left finder pattern starts with a run of seven dark modules.
        assert_eq!(matrix.dark_runs().next(), Some((0, 0, 7)));
    }
}
