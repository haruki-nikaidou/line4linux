//! The unread count of a chat row.

use gpui::{FontWeight, IntoElement, ParentElement as _, Styled as _, div, px};

use crate::{strings, theme::Tokens};

/// Unread counts above this show as `999+`.
const MAX_UNREAD: u32 = 999;

/// The unread pill; muted chats get a quieter one.
pub fn unread_pill(unread: u32, muted: bool, t: &Tokens) -> impl IntoElement {
    let label = if unread > MAX_UNREAD {
        format!("{MAX_UNREAD}{}", strings::UNREAD_OVERFLOW)
    } else {
        unread.to_string()
    };
    let (bg, fg) = if muted {
        (t.surface_hover, t.text_muted)
    } else {
        (t.unread_badge, t.unread_badge_text)
    };
    div()
        .flex_shrink_0()
        .min_w(px(20.))
        .px_1p5()
        .rounded_full()
        .bg(bg)
        .text_color(fg)
        .text_xs()
        .font_weight(FontWeight::SEMIBOLD)
        .text_center()
        .child(label)
}
