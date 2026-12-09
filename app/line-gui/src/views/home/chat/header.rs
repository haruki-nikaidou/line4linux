//! The open chat's header: its name and whether it is end-to-end encrypted.

use gpui::{Div, FontWeight, IntoElement as _, ParentElement as _, Styled as _, div};
use gpui_component::{Icon, Sizable as _, h_flex};
use line_core::{ChatEncryption, ChatListEntry};

use crate::components::not_sealed_badge;
use crate::icons::AppIcon;
use crate::{strings, theme::Tokens};

/// The name of `entry` and its encryption badge.
pub fn header(entry: &ChatListEntry, t: &Tokens) -> Div {
    h_flex()
        .gap_3()
        .px_4()
        .py_3()
        .bg(t.surface)
        .border_b_1()
        .border_color(t.border)
        .child(
            div()
                .min_w_0()
                .truncate()
                .text_lg()
                .font_weight(FontWeight::SEMIBOLD)
                .child(entry.name.clone()),
        )
        .children(encryption_badge(entry.encryption, t))
}

fn encryption_badge(encryption: ChatEncryption, t: &Tokens) -> Option<gpui::AnyElement> {
    match encryption {
        ChatEncryption::Unknown => None,
        ChatEncryption::Sealed => Some(
            h_flex()
                .gap_1()
                .text_xs()
                .text_color(t.text_muted)
                .child(Icon::new(AppIcon::Lock).xsmall())
                .child(strings::ENCRYPTED)
                .into_any_element(),
        ),
        ChatEncryption::NotSealed(_) => Some(not_sealed_badge(t).into_any_element()),
    }
}
