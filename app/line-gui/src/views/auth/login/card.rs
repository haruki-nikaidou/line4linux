//! The centred card every login screen is drawn in, and the blocks inside it.

use gpui::{FontWeight, IntoElement, ParentElement as _, SharedString, Styled as _, div, px};
use gpui_component::{h_flex, v_flex};

use crate::theme::Tokens;

/// Width of the centred card.
const CARD_WIDTH: f32 = 480.;

pub fn card(t: &Tokens) -> gpui::Div {
    v_flex()
        .w(px(CARD_WIDTH))
        .max_w_full()
        .gap_4()
        .p_6()
        .rounded_lg()
        .bg(t.surface)
        .border_1()
        .border_color(t.border)
}

pub fn title(text: impl Into<SharedString>) -> impl IntoElement {
    div()
        .text_lg()
        .font_weight(FontWeight::BOLD)
        .text_center()
        .child(text.into())
}

pub fn paragraph(text: impl Into<SharedString>, t: &Tokens) -> impl IntoElement {
    div()
        .text_sm()
        .line_height(gpui::relative(1.6))
        .text_color(t.text_muted)
        .child(text.into())
}

pub fn paragraphs(texts: &[&'static str], t: &Tokens) -> impl IntoElement {
    v_flex()
        .gap_2()
        .children(texts.iter().map(|text| paragraph(*text, t)))
}

pub fn steps(texts: &[&'static str], t: &Tokens) -> impl IntoElement {
    v_flex()
        .gap_1()
        .children(texts.iter().enumerate().map(|(ix, text)| {
            h_flex()
                .gap_2()
                .items_start()
                .text_sm()
                .child(
                    div()
                        .flex_shrink_0()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(t.accent_strong)
                        .child(format!("{}.", ix + 1)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_color(t.text_muted)
                        .child(*text),
                )
        }))
}

pub fn code_block(text: &'static str, t: &Tokens) -> impl IntoElement {
    div()
        .p_3()
        .rounded_md()
        .bg(t.bg)
        .border_1()
        .border_color(t.border)
        .font_family("monospace")
        .text_xs()
        .child(text)
}

pub fn status_icon(icon: impl Into<gpui_component::Icon>, color: gpui::Rgba) -> impl IntoElement {
    h_flex()
        .justify_center()
        .child(icon.into().size_8().text_color(color))
}

pub fn error_box(title: SharedString, hint: &'static str, t: &Tokens) -> impl IntoElement {
    v_flex()
        .gap_1()
        .p_3()
        .rounded_md()
        .border_1()
        .border_color(t.danger)
        .child(
            div()
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(t.danger)
                .child(title),
        )
        .child(div().text_sm().text_color(t.text).child(hint))
}

pub fn warning_box(title: &'static str, detail: &'static str, t: &Tokens) -> impl IntoElement {
    v_flex()
        .gap_1()
        .p_3()
        .rounded_md()
        .bg(t.warning)
        .text_color(t.on_warning)
        .child(div().text_sm().font_weight(FontWeight::BOLD).child(title))
        .child(div().text_sm().child(detail))
}

pub fn actions() -> gpui::Div {
    h_flex().justify_center().gap_2()
}
