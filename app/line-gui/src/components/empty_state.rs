//! A pane's placeholder: one muted line, centred.

use gpui::{Div, ParentElement as _, Styled as _};
use gpui_component::v_flex;

use crate::theme::Tokens;

/// `text` centred in the space left, in the muted colour.
pub fn empty_state(text: &'static str, t: &Tokens) -> Div {
    v_flex()
        .flex_1()
        .items_center()
        .justify_center()
        .text_color(t.text_muted)
        .child(text)
}
