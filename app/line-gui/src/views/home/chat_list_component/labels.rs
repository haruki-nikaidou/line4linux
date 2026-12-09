//! Short text lines of the sidebar: section headings and muted notes.

use gpui::{FontWeight, IntoElement, ParentElement as _, Styled as _, div};

use crate::theme::Tokens;

pub fn section(title: &'static str, t: &Tokens) -> impl IntoElement {
    div()
        .px_4()
        .pt_3()
        .pb_1()
        .text_xs()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(t.text_muted)
        .child(title)
}

pub fn muted_line(text: &'static str, t: &Tokens) -> impl IntoElement {
    div()
        .px_4()
        .py_2()
        .text_sm()
        .text_color(t.text_muted)
        .child(text)
}
