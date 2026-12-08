//! The semantic colour tokens and the compiled-in default palette.
//!
//! Values come from `docs/src/prepare/ui-oklch.md` §5.1/§5.2. Per the owner decision of
//! 2026-12-08 (ui-oklch.md §8 items 1 and 3), `accent*`, `bubble_self` and `unread_badge` are
//! moved away from LINE green `#06C755` (hue 148.63) to hue 155–160 with lower chroma; the
//! contrast targets of §5.3 are re-checked by the tests below.

use gpui::Rgba;

use super::color::{Oklch, oklch, to_rgba};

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
};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::color::contrast_ratio;

    /// ui-oklch.md §5.3: every listed foreground/background pair meets its WCAG 2.2 target.
    fn assert_contrast(name: &str, t: &Tokens) {
        let pairs = [
            ("text/bg", t.text, t.bg, 7.0),
            ("text/surface", t.text, t.surface, 7.0),
            ("text/surface_hover", t.text, t.surface_hover, 7.0),
            ("text_muted/bg", t.text_muted, t.bg, 4.5),
            ("text_muted/surface", t.text_muted, t.surface, 4.5),
            ("border_strong/bg", t.border_strong, t.bg, 3.0),
            ("border_strong/surface", t.border_strong, t.surface, 3.0),
            ("text_on_accent/accent", t.text_on_accent, t.accent, 4.5),
            (
                "on_strong/accent_strong",
                t.accent_text_on_strong,
                t.accent_strong,
                4.5,
            ),
            ("accent_strong/surface", t.accent_strong, t.surface, 3.0),
            ("bubble_self", t.bubble_self_text, t.bubble_self, 7.0),
            ("bubble_other", t.bubble_other_text, t.bubble_other, 7.0),
            ("unread_badge", t.unread_badge_text, t.unread_badge, 4.5),
            ("danger/surface", t.danger, t.surface, 4.5),
            ("on_danger/danger", t.on_danger, t.danger, 4.5),
            ("on_warning/warning", t.on_warning, t.warning, 4.5),
            ("warning_text/surface", t.warning_text, t.surface, 4.5),
            ("success/surface", t.success, t.surface, 4.5),
            ("focus_ring/bg", t.focus_ring, t.bg, 3.0),
            ("focus_ring/surface", t.focus_ring, t.surface, 3.0),
            ("text/selection", t.text, t.selection, 4.5),
            ("link/surface", t.link, t.surface, 4.5),
            ("link/bubble_other", t.link, t.bubble_other, 4.5),
        ];
        for (pair, fg, bg, target) in pairs {
            let ratio = contrast_ratio(fg, bg);
            assert!(ratio >= target, "{name} {pair}: {ratio:.2} < {target}");
        }
    }

    #[test]
    fn light_palette_meets_contrast_targets() {
        assert_contrast("light", &LIGHT.resolve());
    }

    #[test]
    fn dark_palette_meets_contrast_targets() {
        assert_contrast("dark", &DARK.resolve());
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
