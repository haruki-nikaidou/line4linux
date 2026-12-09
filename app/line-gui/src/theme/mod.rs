//! The OKLCH theme: compiled-in palettes, the editable `theme.toml` with hot reload, the
//! colour scheme and font size from the daemon's settings, and the projection onto gpui and
//! `gpui_component` (ui-oklch.md §5.4–§5.6, §6).
//!
//! Views read colours only through [`ActiveTokens::tokens`]; nothing else names a colour.

pub mod color;
pub mod load;
pub mod tokens;
mod watch;

use std::path::Path;
use std::sync::Arc;

use gpui::{App, Global, Pixels, SharedString, WindowAppearance, px, rgb_to_hsla};
use gpui_component::{Colorize as _, Theme, ThemeMode, WindowExt as _, notification::Notification};
use line_core::{ColorScheme, DEFAULT_FONT_SIZE};
use tracing::{debug, info, warn};

use crate::strings;
use load::{LoadError, Loaded, ThemeConfig};
pub use tokens::Tokens;

/// The resolved theme in use: a gpui global, main thread only.
pub struct AppTheme {
    /// The gamut-mapped tokens of the active palette.
    pub tokens: Tokens,
    config: ThemeConfig,
    appearance: WindowAppearance,
    scheme: ColorScheme,
    /// The rem size; the kit's `Root` applies it to every window.
    font_size: Pixels,
    font_family: SharedString,
}

impl Global for AppTheme {}

impl AppTheme {
    fn is_dark(&self) -> bool {
        match self.scheme {
            ColorScheme::System => ThemeMode::from(self.appearance).is_dark(),
            ColorScheme::Light => false,
            ColorScheme::Dark => true,
        }
    }
}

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

/// Something about the theme file the user should see, as an in-app toast.
pub struct Notice {
    error: bool,
    message: SharedString,
}

impl Notice {
    fn from_result(result: &Result<Loaded, LoadError>) -> Option<Self> {
        match result {
            Ok(loaded) if loaded.warnings.is_empty() => None,
            Ok(loaded) => Some(Self {
                error: false,
                message: loaded.warnings.join("\n").into(),
            }),
            Err(err) => Some(Self {
                error: true,
                message: format!("{err}\n{}", strings::THEME_KEPT).into(),
            }),
        }
    }

    /// The toast. All theme toasts share one id, so a newer one replaces an older one.
    pub fn notification(&self) -> Notification {
        let notification = if self.error {
            Notification::error(self.message.clone()).title(strings::THEME_ERROR)
        } else {
            Notification::warning(self.message.clone()).title(strings::THEME_WARNING)
        };
        notification.id::<Notice>()
    }
}

/// Loads the theme file, installs the theme for `appearance` and starts the hot reload.
/// Call after `gpui_component::init`. Returns what the first window should show: a load
/// error (the defaults are in use) or the file's warnings.
pub fn init(
    appearance: WindowAppearance,
    font_family: SharedString,
    cx: &mut App,
) -> Option<Notice> {
    let Some(path) = load::path() else {
        warn!("no config directory (XDG_CONFIG_HOME, HOME); using the default theme");
        start(ThemeConfig::default(), appearance, font_family, cx);
        return None;
    };
    let path: Arc<Path> = path.into();
    let stamp = watch::Stamp::of(&path);
    let result = load::load(&path);
    log_result(&path, &result);
    let config = result
        .as_ref()
        .map_or_else(|_| ThemeConfig::default(), |loaded| loaded.config);
    start(config, appearance, font_family, cx);
    watch::spawn(path, stamp, cx);
    Notice::from_result(&result)
}

/// Installs `config` as the theme in use.
fn start(
    config: ThemeConfig,
    appearance: WindowAppearance,
    font_family: SharedString,
    cx: &mut App,
) {
    let theme = AppTheme {
        tokens: config.light,
        config,
        appearance,
        scheme: ColorScheme::default(),
        font_size: px(f32::from(DEFAULT_FONT_SIZE)),
        font_family,
    };
    cx.set_global(theme);
    install(cx);
}

/// Installs the kit and the default light theme without touching the theme file, for view
/// tests.
#[cfg(test)]
pub fn init_for_tests(cx: &mut App) {
    gpui_component::init(cx);
    start(
        ThemeConfig::default(),
        WindowAppearance::Light,
        "Noto Sans CJK JP".into(),
        cx,
    );
}

/// Follows the system appearance; only [`ColorScheme::System`] changes palette.
pub fn set_appearance(appearance: WindowAppearance, cx: &mut App) {
    let theme = cx.global_mut::<AppTheme>();
    let was_dark = theme.is_dark();
    theme.appearance = appearance;
    if theme.is_dark() != was_dark {
        install(cx);
    }
}

/// Applies the daemon's `Settings::color_scheme` and `Settings::font_size`; a no-op when
/// neither changed. Until the first snapshot the defaults are in use.
pub fn apply_settings(scheme: ColorScheme, font_size: u8, cx: &mut App) {
    let theme = cx.global_mut::<AppTheme>();
    let font_size = px(f32::from(font_size));
    if (theme.scheme, theme.font_size) == (scheme, font_size) {
        return;
    }
    theme.scheme = scheme;
    theme.font_size = font_size;
    install(cx);
}

/// Applies a theme file reloaded from `path`. On error the theme in use stays. Either way,
/// errors and warnings go to every window as a toast.
fn reloaded(path: &Path, result: Result<Loaded, LoadError>, cx: &mut App) {
    log_result(path, &result);
    if let Ok(loaded) = &result {
        let theme = cx.global_mut::<AppTheme>();
        if theme.config != loaded.config {
            theme.config = loaded.config;
            install(cx);
        }
    }
    if let Some(notice) = Notice::from_result(&result) {
        for window in cx.windows() {
            let pushed = window.update(cx, |_, window, cx| {
                window.push_notification(notice.notification(), cx);
            });
            if let Err(err) = pushed {
                debug!("theme notice not shown in a closing window: {err:#}");
            }
        }
    }
}

fn log_result(path: &Path, result: &Result<Loaded, LoadError>) {
    // The messages are the Japanese user-facing text; the log only says what happened.
    match result {
        Ok(loaded) => info!(
            path = %path.display(),
            warnings = loaded.warnings.len(),
            "theme loaded"
        ),
        Err(err) => warn!(
            path = %path.display(),
            errors = err.0.len(),
            "theme file rejected; keeping the theme in use"
        ),
    }
}

/// Activates the palette that the scheme and appearance select, and mirrors it into the
/// `gpui_component` theme together with the UI font family and size.
fn install(cx: &mut App) {
    let theme = cx.global_mut::<AppTheme>();
    let dark = theme.is_dark();
    theme.tokens = if dark {
        theme.config.dark
    } else {
        theme.config.light
    };
    let (tokens, font_family, font_size) =
        (theme.tokens, theme.font_family.clone(), theme.font_size);
    // `change` loads the kit's registered theme for the mode; our colours go on top in a second
    // edit, as `Theme::update` documents. Both refresh every window.
    let mode = if dark {
        ThemeMode::Dark
    } else {
        ThemeMode::Light
    };
    Theme::change(mode, None, cx);
    Theme::update(cx, |theme| {
        theme.font_family = font_family;
        // The kit's `Root` sets each window's rem size from this before every frame.
        theme.font_size = font_size;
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
    // Buttons have their own fields, which otherwise keep the kit's defaults (a white primary
    // button in the dark theme).
    c.button_primary = c.primary;
    c.button_primary_hover = c.primary_hover;
    c.button_primary_active = c.primary_active;
    c.button_primary_foreground = c.primary_foreground;
    c.button_secondary = c.secondary;
    c.button_secondary_hover = c.secondary_hover;
    c.button_secondary_active = c.secondary_active;
    c.button_secondary_foreground = c.secondary_foreground;
    c.button_danger = c.danger;
    c.button_danger_hover = c.danger_hover;
    c.button_danger_active = c.danger_active;
    c.button_danger_foreground = c.danger_foreground;
    c.button_warning = c.warning;
    c.button_warning_hover = c.warning_hover;
    c.button_warning_active = c.warning_active;
    c.button_warning_foreground = c.warning_foreground;
    c.button_success = c.success;
    c.button_success_hover = c.success_hover;
    c.button_success_active = c.success_active;
    c.button_success_foreground = c.success_foreground;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::color::{oklch, to_rgba};
    use gpui::TestAppContext;
    use gpui_component::ActiveTheme as _;

    const PATH: &str = "theme.toml";

    fn start_light(config: ThemeConfig, cx: &mut App) {
        gpui_component::init(cx);
        start(
            config,
            WindowAppearance::Light,
            "Noto Sans CJK JP".into(),
            cx,
        );
    }

    #[gpui::test]
    fn system_scheme_follows_the_appearance(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let defaults = ThemeConfig::default();
            start_light(defaults, cx);
            assert_eq!(*cx.tokens(), defaults.light);
            assert!(!cx.theme().mode.is_dark());

            set_appearance(WindowAppearance::Dark, cx);
            assert_eq!(*cx.tokens(), defaults.dark);
            assert!(cx.theme().mode.is_dark());
            assert_eq!(cx.theme().colors.background, rgb_to_hsla(defaults.dark.bg));
            assert_eq!(cx.theme().font_family.as_ref(), "Noto Sans CJK JP");
        });
    }

    #[gpui::test]
    fn pinned_scheme_ignores_the_appearance(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let defaults = ThemeConfig::default();
            start_light(defaults, cx);
            apply_settings(ColorScheme::Dark, DEFAULT_FONT_SIZE, cx);
            assert_eq!(*cx.tokens(), defaults.dark);
            set_appearance(WindowAppearance::Light, cx);
            assert_eq!(*cx.tokens(), defaults.dark);

            apply_settings(ColorScheme::Light, DEFAULT_FONT_SIZE, cx);
            set_appearance(WindowAppearance::Dark, cx);
            assert_eq!(*cx.tokens(), defaults.light);
            assert!(!cx.theme().mode.is_dark());
        });
    }

    /// ui-oklch.md §6: the font size setting is the rem size, which survives a palette switch.
    #[gpui::test]
    fn font_size_sets_the_rem_size_across_scheme_changes(cx: &mut TestAppContext) {
        cx.update(|cx| {
            start_light(ThemeConfig::default(), cx);
            apply_settings(ColorScheme::System, 20, cx);
            assert_eq!(cx.theme().font_size, px(20.));
            apply_settings(ColorScheme::Dark, 20, cx);
            assert_eq!(cx.theme().font_size, px(20.));
        });
    }

    /// ui-oklch.md §5.5: a reload that fails keeps the previous theme; one that parses
    /// replaces it.
    #[gpui::test]
    fn reload_replaces_the_theme_only_when_the_file_parses(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let mut edited = ThemeConfig::default();
            edited.light.accent = to_rgba(oklch(0.6, 0.1, 250.0));
            start_light(edited, cx);

            reloaded(
                Path::new(PATH),
                load::parse("[light]\naccent = \"bad\""),
                cx,
            );
            assert_eq!(*cx.tokens(), edited.light);

            reloaded(
                Path::new(PATH),
                load::parse("[light]\nlink = \"#000000\""),
                cx,
            );
            let expected = Tokens {
                link: to_rgba(oklch(0.0, 0.0, 0.0)),
                ..ThemeConfig::default().light
            };
            assert_eq!(*cx.tokens(), expected);
            assert_eq!(cx.theme().colors.link, rgb_to_hsla(expected.link));
        });
    }
}
