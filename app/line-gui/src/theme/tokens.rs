//! The semantic colour tokens, the compiled-in default palettes and the contrast pairs they
//! must meet.
//!
//! Values are `docs/src/prepare/ui-oklch.md` §5.1/§5.2. Per the owner decision of 2026-12-08
//! (ui-oklch.md §8 items 1 and 3), `accent*`, `bubble_self` and `unread_badge` sit at hue
//! 160–165 with lower chroma, away from LINE green `#06C755` (hue 148.63). The tests below keep
//! the hex values of §5.1/§5.2 and the contrast targets of §5.3 as regression checks.

use gpui::Rgba;

use super::color::{Oklch, contrast_ratio, oklch, to_rgba};

macro_rules! tokens {
    ($($(#[doc = $doc:literal])+ $name:ident,)+) => {
        /// A palette as authored: every token in OKLCH.
        #[derive(Clone, Copy, Debug, PartialEq)]
        pub struct Palette {
            $($(#[doc = $doc])+ pub $name: Oklch,)+
        }

        /// A gamut-mapped palette, ready for gpui. Views read colours only from here.
        #[derive(Clone, Copy, Debug, PartialEq)]
        pub struct Tokens {
            $($(#[doc = $doc])+ pub $name: Rgba,)+
        }

        impl Palette {
            /// Gamut-maps every token to sRGB (CSS Color 4) for gpui.
            pub fn resolve(&self) -> Tokens {
                Tokens { $($name: to_rgba(self.$name),)+ }
            }

            /// The token named `name` as written in the theme file, if there is one.
            pub fn token_mut(&mut self, name: &str) -> Option<&mut Oklch> {
                match name {
                    $(stringify!($name) => Some(&mut self.$name),)+
                    _ => None,
                }
            }
        }

        #[cfg(test)]
        impl Tokens {
            /// Every token with its theme-file name, in declaration order.
            pub fn iter(&self) -> impl Iterator<Item = (&'static str, Rgba)> {
                [$((stringify!($name), self.$name),)+].into_iter()
            }
        }
    };
}

tokens! {
    /// App and timeline background.
    bg,
    /// Sidebar, panels, composer.
    surface,
    /// Popovers, dialogs, menus.
    surface_raised,
    /// Hovered or selected row.
    surface_hover,
    /// Hairlines and dividers (decorative).
    border,
    /// Input outlines and focusable control edges.
    border_strong,
    /// Primary text.
    text,
    /// Secondary text, timestamps, 既読.
    text_muted,
    /// Label on an `accent` fill.
    text_on_accent,
    /// Brand fill: icons, large buttons.
    accent,
    /// Accent for small text and icons; primary button fill.
    accent_strong,
    /// Label on an `accent_strong` fill.
    accent_text_on_strong,
    /// Own message bubble.
    bubble_self,
    /// Text in the own bubble.
    bubble_self_text,
    /// Other party's bubble.
    bubble_other,
    /// Text in the other party's bubble.
    bubble_other_text,
    /// Unread count pill.
    unread_badge,
    /// Digits in the unread pill.
    unread_badge_text,
    /// Errors and destructive actions (text and fill).
    danger,
    /// Label on a `danger` fill.
    on_danger,
    /// Warning fill.
    warning,
    /// Label on a `warning` fill.
    on_warning,
    /// Warning text on a surface.
    warning_text,
    /// Success text and icons.
    success,
    /// Keyboard focus ring.
    focus_ring,
    /// Text selection background.
    selection,
    /// Hyperlinks.
    link,
    /// Dark modules of the login QR code.
    qr_dark,
    /// Light modules and quiet zone of the login QR code.
    qr_light,
}

/// The default light palette.
pub const LIGHT: Palette = Palette {
    bg: oklch(0.975, 0.004, 150.0),
    surface: oklch(0.995, 0.002, 150.0),
    surface_raised: oklch(1.0, 0.0, 0.0),
    surface_hover: oklch(0.945, 0.006, 150.0),
    border: oklch(0.9, 0.006, 150.0),
    border_strong: oklch(0.64, 0.01, 150.0),
    text: oklch(0.25, 0.01, 150.0),
    text_muted: oklch(0.5, 0.012, 150.0),
    text_on_accent: oklch(0.2, 0.03, 150.0),
    accent: oklch(0.70, 0.15, 160.0),
    accent_strong: oklch(0.52, 0.12, 160.0),
    accent_text_on_strong: oklch(1.0, 0.0, 0.0),
    bubble_self: oklch(0.88, 0.08, 165.0),
    bubble_self_text: oklch(0.22, 0.03, 150.0),
    bubble_other: oklch(1.0, 0.0, 0.0),
    bubble_other_text: oklch(0.25, 0.01, 150.0),
    unread_badge: oklch(0.52, 0.12, 160.0),
    unread_badge_text: oklch(1.0, 0.0, 0.0),
    danger: oklch(0.54, 0.2, 25.0),
    on_danger: oklch(1.0, 0.0, 0.0),
    warning: oklch(0.8, 0.15, 80.0),
    on_warning: oklch(0.22, 0.03, 70.0),
    warning_text: oklch(0.52, 0.11, 70.0),
    success: oklch(0.54, 0.14, 150.0),
    focus_ring: oklch(0.56, 0.18, 255.0),
    selection: oklch(0.87, 0.07, 250.0),
    link: oklch(0.5, 0.16, 255.0),
    qr_dark: oklch(0.0, 0.0, 0.0),
    qr_light: oklch(1.0, 0.0, 0.0),
};

/// The default dark palette.
pub const DARK: Palette = Palette {
    bg: oklch(0.18, 0.006, 150.0),
    surface: oklch(0.215, 0.007, 150.0),
    surface_raised: oklch(0.255, 0.008, 150.0),
    surface_hover: oklch(0.285, 0.009, 150.0),
    border: oklch(0.33, 0.01, 150.0),
    border_strong: oklch(0.56, 0.012, 150.0),
    text: oklch(0.93, 0.006, 150.0),
    text_muted: oklch(0.76, 0.01, 150.0),
    text_on_accent: oklch(0.2, 0.03, 150.0),
    accent: oklch(0.70, 0.15, 160.0),
    accent_strong: oklch(0.78, 0.14, 160.0),
    accent_text_on_strong: oklch(0.2, 0.03, 150.0),
    bubble_self: oklch(0.42, 0.08, 165.0),
    bubble_self_text: oklch(0.97, 0.01, 150.0),
    bubble_other: oklch(0.27, 0.008, 150.0),
    bubble_other_text: oklch(0.93, 0.006, 150.0),
    unread_badge: oklch(0.70, 0.15, 160.0),
    unread_badge_text: oklch(0.18, 0.03, 150.0),
    danger: oklch(0.72, 0.16, 25.0),
    on_danger: oklch(0.18, 0.02, 25.0),
    warning: oklch(0.8, 0.15, 80.0),
    on_warning: oklch(0.22, 0.03, 70.0),
    warning_text: oklch(0.82, 0.14, 80.0),
    success: oklch(0.75, 0.17, 150.0),
    focus_ring: oklch(0.72, 0.14, 255.0),
    selection: oklch(0.4, 0.09, 255.0),
    link: oklch(0.75, 0.12, 255.0),
    // Dark on light in both themes: phone scanners expect it.
    qr_dark: oklch(0.0, 0.0, 0.0),
    qr_light: oklch(1.0, 0.0, 0.0),
};

/// A foreground/background pair and its WCAG 2.2 target (ui-oklch.md §5.3).
pub struct ContrastPair {
    /// Foreground token name.
    pub fg: &'static str,
    /// Background token name.
    pub bg: &'static str,
    /// Minimum contrast ratio.
    pub target: f64,
    colours: fn(&Tokens) -> (Rgba, Rgba),
}

impl ContrastPair {
    /// The pair's contrast ratio in `tokens`.
    pub fn ratio(&self, tokens: &Tokens) -> f64 {
        let (fg, bg) = (self.colours)(tokens);
        contrast_ratio(fg, bg)
    }
}

macro_rules! pairs {
    ($(($fg:ident, $bg:ident, $target:expr),)+) => {
        [$(ContrastPair {
            fg: stringify!($fg),
            bg: stringify!($bg),
            target: $target,
            colours: |t| (t.$fg, t.$bg),
        },)+]
    };
}

/// Every pair of ui-oklch.md §5.3: 7:1 for body and message text (SC 1.4.6), 4.5:1 for other
/// text (SC 1.4.3), 3:1 for control edges, icons and focus rings (SC 1.4.11). The defaults meet
/// all of them (tested); a theme file that breaks one gets a warning, not an error.
pub const CONTRAST_PAIRS: [ContrastPair; 24] = pairs![
    (text, bg, 7.0),
    (text, surface, 7.0),
    (text, surface_hover, 7.0),
    (text_muted, bg, 4.5),
    (text_muted, surface, 4.5),
    (border_strong, bg, 3.0),
    (border_strong, surface, 3.0),
    (text_on_accent, accent, 4.5),
    (accent_text_on_strong, accent_strong, 4.5),
    (accent_strong, surface, 3.0),
    (bubble_self_text, bubble_self, 7.0),
    (bubble_other_text, bubble_other, 7.0),
    (unread_badge_text, unread_badge, 4.5),
    (danger, surface, 4.5),
    (on_danger, danger, 4.5),
    (on_warning, warning, 4.5),
    (warning_text, surface, 4.5),
    (success, surface, 4.5),
    (focus_ring, bg, 3.0),
    (focus_ring, surface, 3.0),
    (text, selection, 4.5),
    (link, surface, 4.5),
    (link, bubble_other, 4.5),
    (qr_dark, qr_light, 7.0),
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::color::to_hex;

    fn hex_values(p: &Palette) -> Vec<(&'static str, u32)> {
        p.resolve()
            .iter()
            .map(|(name, c)| (name, to_hex(c)))
            .collect()
    }

    /// ui-oklch.md §5.1: every light token after gamut mapping and 8-bit rounding.
    #[test]
    fn light_hex_values() {
        assert_eq!(
            hex_values(&LIGHT),
            [
                ("bg", 0xF5F7F5),
                ("surface", 0xFCFEFD),
                ("surface_raised", 0xFFFFFF),
                ("surface_hover", 0xEAEEEB),
                ("border", 0xDBDFDC),
                ("border_strong", 0x888E89),
                ("text", 0x1E231F),
                ("text_muted", 0x5F6560),
                ("text_on_accent", 0x0C1A0F),
                ("accent", 0x23BA7D),
                ("accent_strong", 0x007D50),
                ("accent_text_on_strong", 0xFFFFFF),
                ("bubble_self", 0xA5E9CA),
                ("bubble_self_text", 0x101F13),
                ("bubble_other", 0xFFFFFF),
                ("bubble_other_text", 0x1E231F),
                ("unread_badge", 0x007D50),
                ("unread_badge_text", 0xFFFFFF),
                ("danger", 0xC9222B),
                ("on_danger", 0xFFFFFF),
                ("warning", 0xF0B135),
                ("on_warning", 0x24180A),
                ("warning_text", 0x915C08),
                ("success", 0x17843F),
                ("focus_ring", 0x0A72DA),
                ("selection", 0xB2D9FF),
                ("link", 0x0961BB),
                ("qr_dark", 0x000000),
                ("qr_light", 0xFFFFFF),
            ]
        );
    }

    /// ui-oklch.md §5.2: every dark token after gamut mapping and 8-bit rounding.
    #[test]
    fn dark_hex_values() {
        assert_eq!(
            hex_values(&DARK),
            [
                ("bg", 0x101210),
                ("surface", 0x171A18),
                ("surface_raised", 0x202421),
                ("surface_hover", 0x272B28),
                ("border", 0x323733),
                ("border_strong", 0x707771),
                ("text", 0xE5E9E6),
                ("text_muted", 0xADB3AE),
                ("text_on_accent", 0x0C1A0F),
                ("accent", 0x23BA7D),
                ("accent_strong", 0x56D298),
                ("accent_text_on_strong", 0x0C1A0F),
                ("bubble_self", 0x135B42),
                ("bubble_self_text", 0xF1F7F2),
                ("bubble_other", 0x242824),
                ("bubble_other_text", 0xE5E9E6),
                ("unread_badge", 0x23BA7D),
                ("unread_badge_text", 0x07150A),
                ("danger", 0xF97770),
                ("on_danger", 0x1A0E0D),
                ("warning", 0xF0B135),
                ("on_warning", 0x24180A),
                ("warning_text", 0xF3B94C),
                ("success", 0x4BCB71),
                ("focus_ring", 0x65A7FA),
                ("selection", 0x234877),
                ("link", 0x79B1F9),
                ("qr_dark", 0x000000),
                ("qr_light", 0xFFFFFF),
            ]
        );
    }

    /// ui-oklch.md §5.3: every listed foreground/background pair meets its WCAG 2.2 target.
    #[test]
    fn default_palettes_meet_every_contrast_target() {
        for (name, palette) in [("light", LIGHT), ("dark", DARK)] {
            let tokens = palette.resolve();
            for pair in &CONTRAST_PAIRS {
                let ratio = pair.ratio(&tokens);
                assert!(
                    ratio >= pair.target,
                    "{name} {} on {}: {ratio:.2} < {}",
                    pair.fg,
                    pair.bg,
                    pair.target
                );
            }
        }
    }

    /// Owner decision 2026-12-08: the brand tokens keep a visible hue distance from LINE green
    /// `#06C755` = `oklch(0.7245 0.2053 148.63)` (ui-oklch.md §2.5).
    #[test]
    fn brand_tokens_are_shifted_away_from_line_green() {
        for p in [LIGHT, DARK] {
            for token in [p.accent, p.accent_strong, p.bubble_self, p.unread_badge] {
                assert!((token.h - 148.63).abs() >= 10.0, "{token:?}");
            }
        }
    }
}
