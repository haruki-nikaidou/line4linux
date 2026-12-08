//! The compiled-in OKLCH palette and its projection onto gpui and `gpui_component`.
//!
//! Views read colours only through [`ActiveTokens::tokens`]; nothing else names a colour. The
//! editable theme file and hot reload are a later milestone (ui-oklch.md §5.4, §5.5).

pub mod color;
pub mod tokens;

use gpui::{App, Global, SharedString, WindowAppearance, rgb_to_hsla};
use gpui_component::{Colorize as _, Theme, ThemeMode};

pub use tokens::{DARK, LIGHT, Tokens};

/// The resolved theme in use: a gpui global, main thread only.
pub struct AppTheme {
    /// The gamut-mapped tokens of the active palette (light or dark, per system appearance).
    pub tokens: Tokens,
}

impl Global for AppTheme {}

/// Read access to the active tokens from any context that derefs to [`App`].
pub trait ActiveTokens {
    /// The tokens of the active palette.
    fn tokens(&self) -> &Tokens;
}

impl ActiveTokens for App {
    fn tokens(&self) -> &Tokens {
        &self.global::<AppTheme>().tokens
    }
}

/// Resolves the palette for `appearance`, installs it as [`AppTheme`] and mirrors it into the
/// `gpui_component` theme together with the UI font family. Call after `gpui_component::init`.
pub fn apply(appearance: WindowAppearance, font_family: SharedString, cx: &mut App) {
    let mode = ThemeMode::from(appearance);
    let tokens = if mode.is_dark() { DARK } else { LIGHT }.resolve();
    cx.set_global(AppTheme { tokens });
    // `change` loads the kit's registered theme for the mode; our colours go on top in a second
    // edit, as `Theme::update` documents.
    Theme::change(mode, None, cx);
    Theme::update(cx, |theme| {
        theme.font_family = font_family;
        mirror(&tokens, theme);
    });
}

/// Maps our tokens onto the kit's colour fields (ui-oklch.md §5.6). Hover and active states
/// are mixed from the token they modify, in Oklab.
fn mirror(t: &Tokens, theme: &mut Theme) {
    let h = rgb_to_hsla;
    let c = &mut theme.colors;
    let (bg, fg, hover) = (h(t.bg), h(t.text), h(t.surface_hover));
    let hovered = |base: gpui::Hsla| base.mix_oklab(fg, 0.92);
    let active = |base: gpui::Hsla| base.mix_oklab(fg, 0.85);

    c.background = bg;
    c.foreground = fg;
    c.border = h(t.border);
    c.input = h(t.border_strong);
    c.ring = h(t.focus_ring);
    c.caret = fg;
    c.selection = h(t.selection);
    c.muted = hover;
    c.muted_foreground = h(t.text_muted);
    c.accent = hover;
    c.accent_foreground = fg;
    c.secondary = hover;
    c.secondary_hover = hovered(hover);
    c.secondary_active = active(hover);
    c.secondary_foreground = fg;
    c.primary = h(t.accent_strong);
    c.primary_hover = hovered(c.primary);
    c.primary_active = active(c.primary);
    c.primary_foreground = h(t.accent_text_on_strong);
    c.popover = h(t.surface_raised);
    c.popover_foreground = fg;
    c.sidebar = h(t.surface);
    c.sidebar_foreground = fg;
    c.sidebar_border = h(t.border);
    c.sidebar_accent = hover;
    c.sidebar_accent_foreground = fg;
    c.sidebar_primary = h(t.accent_strong);
    c.sidebar_primary_foreground = h(t.accent_text_on_strong);
    c.list = bg;
    c.list_hover = hover;
    c.list_active = hover;
    c.list_active_border = h(t.focus_ring);
    c.title_bar = h(t.surface);
    c.title_bar_border = h(t.border);
    c.window_border = h(t.border);
    c.link = h(t.link);
    c.link_hover = hovered(c.link);
    c.link_active = active(c.link);
    c.info = h(t.link);
    c.info_foreground = h(t.surface);
    c.danger = h(t.danger);
    c.danger_hover = hovered(c.danger);
    c.danger_active = active(c.danger);
    c.danger_foreground = h(t.on_danger);
    c.warning = h(t.warning);
    c.warning_hover = hovered(c.warning);
    c.warning_active = active(c.warning);
    c.warning_foreground = h(t.on_warning);
    c.success = h(t.success);
    c.success_hover = hovered(c.success);
    c.success_active = active(c.success);
    c.success_foreground = h(t.surface);
}
