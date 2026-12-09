//! The badge of a chat that cannot use Letter Sealing, in the chat list and the chat header.

use gpui::{IntoElement, ParentElement as _, Styled as _, div};

use crate::{strings, theme::Tokens};

/// The persistent 「暗号化されていません」 badge (warning tokens, ui-oklch.md §8 item 6).
pub fn not_sealed_badge(t: &Tokens) -> impl IntoElement {
    div()
        .flex_shrink_0()
        .px_1p5()
        .rounded_sm()
        .text_xs()
        .bg(t.warning)
        .text_color(t.on_warning)
        .child(strings::NOT_ENCRYPTED)
}
