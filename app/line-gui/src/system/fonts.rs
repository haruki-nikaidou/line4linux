//! UI font selection: the system "Noto Sans CJK JP" as the explicit family, with fallbacks.
//!
//! gpui-ce sets no locale for Parley's script fallback, so Han characters could otherwise come
//! from an SC/TC face. No font is bundled (gpui-ce.md §4.2, §8.4; ui-oklch.md §6).

use gpui::{Font, FontFallbacks, Global, SharedString, font};

/// The family the UI asks for first.
pub const PRIMARY_FAMILY: &str = "Noto Sans CJK JP";

/// `Font::fallbacks`, in lookup order. The emoji face must be CBDT: Swash cannot draw COLRv1.
pub const FALLBACKS: [&str; 3] = [PRIMARY_FAMILY, "Noto Sans JP", "Noto Color Emoji"];

/// gpui's virtual system UI family, the last resort.
const SYSTEM_UI: &str = ".SystemUIFont";

/// The font chosen at startup from the installed families.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UiFont {
    /// The family set on the root element and in the component theme.
    pub family: SharedString,
    /// Whether [`PRIMARY_FAMILY`] is missing, which warrants the one-time notice.
    pub primary_missing: bool,
}

impl Global for UiFont {}

impl UiFont {
    /// Picks [`PRIMARY_FAMILY`] if installed, else the first installed text fallback, else the
    /// system UI family.
    pub fn detect(installed: &[String]) -> Self {
        let has = |family: &str| installed.iter().any(|name| name == family);
        if has(PRIMARY_FAMILY) {
            return Self {
                family: PRIMARY_FAMILY.into(),
                primary_missing: false,
            };
        }
        // The emoji face is no text family, so it never becomes the primary one.
        let family = FALLBACKS[1..FALLBACKS.len() - 1]
            .iter()
            .copied()
            .find(|family| has(family))
            .unwrap_or(SYSTEM_UI);
        Self {
            family: family.into(),
            primary_missing: true,
        }
    }

    /// The root font: the chosen family plus [`FALLBACKS`].
    pub fn font(&self) -> Font {
        let mut font = font(self.family.clone());
        font.fallbacks = Some(FontFallbacks::from_fonts(
            FALLBACKS
                .iter()
                .map(|family| (*family).to_owned())
                .collect(),
        ));
        font
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|name| (*name).to_owned()).collect()
    }

    #[test]
    fn prefers_noto_sans_cjk_jp() {
        let font = UiFont::detect(&names(&["DejaVu Sans", "Noto Sans JP", PRIMARY_FAMILY]));
        assert_eq!(font.family.as_ref(), PRIMARY_FAMILY);
        assert!(!font.primary_missing);
    }

    #[test]
    fn falls_back_to_noto_sans_jp_and_flags_the_notice() {
        let font = UiFont::detect(&names(&["Noto Sans JP", "Noto Color Emoji"]));
        assert_eq!(font.family.as_ref(), "Noto Sans JP");
        assert!(font.primary_missing);
    }

    #[test]
    fn never_picks_the_emoji_face_as_text_family() {
        let font = UiFont::detect(&names(&["Noto Color Emoji"]));
        assert_eq!(font.family.as_ref(), SYSTEM_UI);
        assert!(font.primary_missing);
    }
}
