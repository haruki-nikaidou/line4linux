//! The kit's `Avatar` with its initials fallback centred.
//!
//! At a custom pixel size the kit gives the initials a box half the avatar's side, centred,
//! instead of a font size, and the text starts at that box's top left; one initial (every
//! Japanese name) sat off-centre. Text style cascades into the box, so the avatar sets it:
//! centred alignment fixes the horizontal axis. Vertically, gpui places the baseline
//! half-leading + hhea ascent below the line top and clamps the half-leading at zero, so a
//! zero line height puts it exactly one ascent below the box top. The font size then follows
//! from putting the ink centre on the box centre, a quarter side below the box top.

use std::{path::Path, sync::Arc};

use gpui::{Styled as _, prelude::FluentBuilder as _, px};
use gpui_component::{Sizable as _, avatar::Avatar};

/// hhea ascender of Noto Sans CJK JP (`fonts::PRIMARY_FAMILY`), in em.
const ASCENT: f32 = 1.16;

/// Height of the ink centre above the baseline, in em: kanji, kana and Latin capitals all sit
/// at 0.36–0.39 in Noto Sans CJK JP.
const INK_CENTRE: f32 = 0.38;

/// An avatar `side` pixels wide showing `picture`, or the initials of `name` without one.
pub fn avatar(side: f32, name: impl Into<String>, picture: Option<Arc<Path>>) -> Avatar {
    Avatar::new()
        .with_size(px(side))
        .name(name.into())
        .text_center()
        .whitespace_nowrap()
        .line_height(px(0.))
        .text_size(px(side / 4. / (ASCENT - INK_CENTRE)))
        .when_some(picture, |avatar, path| avatar.src(path))
}
