//! The theme file `$XDG_CONFIG_HOME/line4linux/theme.toml` (ui-oklch.md §5.4).
//!
//! The compiled-in palettes are the defaults; the file overrides only the tokens it lists.
//! Errors and warnings are Japanese, carry the line number, and are shown in a toast. An
//! error rejects the whole file; an unknown key or a missed contrast target is a warning and
//! the file still applies.

use std::fmt;
use std::io;
use std::path::{Path, PathBuf};

use line_ipc::XDG_SUBDIR;
use toml::de::{DeTable, DeValue};
use tracing::warn;

use super::color;
use super::tokens::{CONTRAST_PAIRS, DARK, LIGHT, Palette, Tokens};
use crate::strings;

/// The theme file's name inside `$XDG_CONFIG_HOME/line4linux/`.
pub const FILE_NAME: &str = "theme.toml";

/// The only `version` this build reads.
const VERSION: i64 = 1;

/// The theme file path, or `None` when neither `$XDG_CONFIG_HOME` nor `$HOME` is set.
pub fn path() -> Option<PathBuf> {
    dirs::config_dir().map(|dir| dir.join(XDG_SUBDIR).join(FILE_NAME))
}

/// Which palette is in use.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    /// Follow the system appearance (the portal's `color-scheme`).
    #[default]
    System,
    /// Always the light palette.
    Light,
    /// Always the dark palette.
    Dark,
}

/// A loaded theme: the mode and both palettes, gamut-mapped.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ThemeConfig {
    /// Which palette is in use.
    pub mode: Mode,
    /// The light palette.
    pub light: Tokens,
    /// The dark palette.
    pub dark: Tokens,
}

impl Default for ThemeConfig {
    fn default() -> Self {
        Self {
            mode: Mode::System,
            light: LIGHT.resolve(),
            dark: DARK.resolve(),
        }
    }
}

/// A theme file that applies, with its warnings (Japanese, one per line).
#[derive(Debug, PartialEq)]
pub struct Loaded {
    /// The resulting theme.
    pub config: ThemeConfig,
    /// Unknown keys and missed contrast targets.
    pub warnings: Vec<String>,
}

/// A theme file that does not apply: its errors (Japanese), in file order.
#[derive(Debug, PartialEq, Eq)]
pub struct LoadError(pub Vec<String>);

impl fmt::Display for LoadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0.join("\n"))
    }
}

/// Reads and parses the theme file at `path`. A missing file is the default theme.
pub fn load(path: &Path) -> Result<Loaded, LoadError> {
    match std::fs::read_to_string(path) {
        Ok(source) => parse(&source),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(Loaded {
            config: ThemeConfig::default(),
            warnings: Vec::new(),
        }),
        Err(err) => {
            warn!(path = %path.display(), "cannot read the theme file: {err}");
            Err(LoadError(vec![strings::THEME_UNREADABLE.to_owned()]))
        }
    }
}

/// Messages tagged with their line, sorted into file order at the end (the parsed table is
/// ordered by key, not by position).
#[derive(Default)]
struct Messages(Vec<(usize, String)>);

impl Messages {
    fn push(&mut self, line: usize, message: String) {
        self.0.push((line, message));
    }

    fn into_sorted(mut self) -> Vec<String> {
        self.0.sort_by_key(|(line, _)| *line);
        self.0.into_iter().map(|(_, message)| message).collect()
    }
}

/// Parses theme-file `source` over the default palettes.
pub fn parse(source: &str) -> Result<Loaded, LoadError> {
    let line = |offset: usize| {
        let end = offset.min(source.len());
        source.as_bytes()[..end]
            .iter()
            .filter(|&&b| b == b'\n')
            .count()
            + 1
    };
    let document = DeTable::parse(source).map_err(|err| {
        let at = err.span().map_or(0, |span| span.start);
        LoadError(vec![strings::theme_syntax(line(at))])
    })?;

    let (mut errors, mut warnings) = (Messages::default(), Messages::default());
    let mut mode = Mode::System;
    let (mut light, mut dark) = (LIGHT, DARK);
    for (key, value) in document.get_ref() {
        let key_line = line(key.span().start);
        let value_line = line(value.span().start);
        match (key.get_ref().as_ref(), value.get_ref()) {
            ("version", DeValue::Integer(v))
                if i64::from_str_radix(v.as_str(), v.radix()) == Ok(VERSION) => {}
            ("version", _) => {
                errors.push(value_line, strings::theme_unsupported_version(value_line))
            }
            ("mode", DeValue::String(s)) => match s.as_ref() {
                "system" => mode = Mode::System,
                "light" => mode = Mode::Light,
                "dark" => mode = Mode::Dark,
                _ => errors.push(value_line, strings::theme_invalid_mode(value_line)),
            },
            ("mode", _) => errors.push(value_line, strings::theme_not_a_string(value_line, "mode")),
            (section @ ("light" | "dark"), DeValue::Table(table)) => {
                let palette = if section == "dark" {
                    &mut dark
                } else {
                    &mut light
                };
                apply_section(section, table, palette, &line, &mut errors, &mut warnings);
            }
            (section @ ("light" | "dark"), _) => {
                errors.push(key_line, strings::theme_not_a_table(key_line, section));
            }
            (other, _) => warnings.push(key_line, strings::theme_unknown_key(key_line, other)),
        }
    }
    if !errors.0.is_empty() {
        return Err(LoadError(errors.into_sorted()));
    }

    let config = ThemeConfig {
        mode,
        light: light.resolve(),
        dark: dark.resolve(),
    };
    let mut warnings = warnings.into_sorted();
    for (is_dark, tokens) in [(false, &config.light), (true, &config.dark)] {
        for pair in &CONTRAST_PAIRS {
            let ratio = pair.ratio(tokens);
            if ratio < pair.target {
                warnings.push(strings::theme_low_contrast(
                    is_dark,
                    pair.fg,
                    pair.bg,
                    ratio,
                    pair.target,
                ));
            }
        }
    }
    Ok(Loaded { config, warnings })
}

/// Applies the `[light]` or `[dark]` table onto `palette`.
fn apply_section(
    section: &str,
    table: &DeTable<'_>,
    palette: &mut Palette,
    line: &impl Fn(usize) -> usize,
    errors: &mut Messages,
    warnings: &mut Messages,
) {
    for (key, value) in table {
        let name = key.get_ref().as_ref();
        let key_line = line(key.span().start);
        let value_line = line(value.span().start);
        let Some(slot) = palette.token_mut(name) else {
            let qualified = format!("{section}.{name}");
            warnings.push(key_line, strings::theme_unknown_key(key_line, &qualified));
            continue;
        };
        match value.get_ref() {
            DeValue::String(text) => match color::parse(text) {
                Some(colour) => *slot = colour,
                None => errors.push(value_line, strings::theme_invalid_colour(value_line, text)),
            },
            _ => errors.push(value_line, strings::theme_not_a_string(value_line, name)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::color::{oklch, to_hex, to_rgba};

    fn errors(source: &str) -> Vec<String> {
        parse(source).expect_err("the file should be rejected").0
    }

    #[test]
    fn empty_file_is_the_default_theme() {
        let loaded = parse("").unwrap();
        assert_eq!(loaded.config, ThemeConfig::default());
        assert!(loaded.warnings.is_empty());
    }

    #[test]
    fn missing_file_is_the_default_theme() {
        let dir = tempfile::tempdir().unwrap();
        let loaded = load(&dir.path().join(FILE_NAME)).unwrap();
        assert_eq!(loaded.config, ThemeConfig::default());
    }

    /// ui-oklch.md §5.4: the file overrides only the tokens it lists.
    #[test]
    fn partial_override_keeps_every_other_default() {
        let loaded = parse(
            r##"
version = 1
mode = "dark"

[dark]
accent = "oklch(0.7 0.12 250)"
link   = "#79B1F9"
"##,
        )
        .unwrap();
        let defaults = ThemeConfig::default();
        assert_eq!(loaded.config.mode, Mode::Dark);
        assert_eq!(loaded.config.light, defaults.light);
        let expected = Tokens {
            accent: to_rgba(oklch(0.7, 0.12, 250.0)),
            link: to_rgba(color::parse("#79B1F9").unwrap()),
            ..defaults.dark
        };
        assert_eq!(loaded.config.dark, expected);
        assert!(loaded.warnings.is_empty(), "{:?}", loaded.warnings);
    }

    #[test]
    fn every_mode_parses() {
        for (text, mode) in [
            ("system", Mode::System),
            ("light", Mode::Light),
            ("dark", Mode::Dark),
        ] {
            let loaded = parse(&format!("mode = \"{text}\"")).unwrap();
            assert_eq!(loaded.config.mode, mode);
        }
    }

    /// ui-oklch.md §5.4: errors are Japanese and carry the line number.
    #[test]
    fn invalid_colour_reports_its_line_and_value() {
        assert_eq!(
            errors("version = 1\n\n[light]\nbg = \"oklch(0.5 0.1)\"\n"),
            ["theme.toml 4行目: \"oklch(0.5 0.1)\" の形式が不正です"]
        );
    }

    #[test]
    fn every_error_is_reported_in_file_order() {
        assert_eq!(
            errors("version = 2\nmode = \"auto\"\n[light]\ntext = 3\nbg = \"red\"\n"),
            [
                "theme.toml 1行目: この version には対応していません（対応: 1）",
                "theme.toml 2行目: mode は \"system\"、\"light\"、\"dark\" のいずれかです",
                "theme.toml 4行目: text は文字列で指定してください",
                "theme.toml 5行目: \"red\" の形式が不正です",
            ]
        );
    }

    #[test]
    fn section_must_be_a_table() {
        assert_eq!(
            errors("dark = \"oklch(0 0 0)\""),
            ["theme.toml 1行目: [dark] はテーブルで指定してください"]
        );
    }

    #[test]
    fn toml_syntax_error_reports_its_line() {
        assert_eq!(
            errors("mode = \"dark\"\n[light\n"),
            ["theme.toml 2行目: TOML の書式が正しくありません"]
        );
    }

    /// ui-oklch.md §5.4: unknown keys are warnings, and the rest of the file still applies.
    #[test]
    fn unknown_keys_warn_and_the_file_applies() {
        let loaded =
            parse("colour = 1\n[light]\naccnet = \"#000000\"\nbg = \"#FFFFFF\"\n").unwrap();
        assert_eq!(
            loaded.warnings,
            [
                "theme.toml 1行目: 不明なキー \"colour\" を無視しました",
                "theme.toml 3行目: 不明なキー \"light.accnet\" を無視しました",
            ]
        );
        assert_eq!(to_hex(loaded.config.light.bg), 0xFFFFFF);
    }

    /// ui-oklch.md §5.5: a missed contrast target warns but does not block the theme.
    #[test]
    fn low_contrast_warns_but_applies() {
        let loaded = parse("[light]\ntext_muted = \"oklch(0.8 0 0)\"\n").unwrap();
        assert_eq!(loaded.warnings.len(), 2, "{:?}", loaded.warnings);
        assert!(
            loaded.warnings[0].starts_with("ライト: text_muted と bg のコントラスト比 "),
            "{:?}",
            loaded.warnings
        );
        assert!(loaded.warnings[0].ends_with("が目標の 4.5:1 を下回っています"));
        assert_eq!(
            loaded.config.light.text_muted,
            to_rgba(oklch(0.8, 0.0, 0.0))
        );
    }
}
