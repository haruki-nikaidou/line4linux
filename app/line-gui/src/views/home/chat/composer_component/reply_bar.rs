//! The bar above the input while a reply is written: whom and what it answers, and a button
//! that cancels it.

use gpui::{
    AnyElement, Context, FontWeight, IntoElement as _, ParentElement as _, SharedString,
    Styled as _, div,
};
use gpui_component::{
    Icon, IconName, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex, v_flex,
};

use crate::icons::AppIcon;
use crate::{format, strings, theme::Tokens};

use super::ComposerView;

impl ComposerView {
    pub(super) fn reply_bar(&self, t: &Tokens, cx: &mut Context<Self>) -> Option<AnyElement> {
        let chat = self.chat.as_ref()?;
        let store = self.store.read(cx);
        let target = store.reply_target(chat)?;
        let entry = store.selected()?;
        let message = store.timeline(chat).and_then(|t| t.message(target));
        let name: SharedString = message
            .and_then(|m| store.name_of(&m.from, entry))
            .unwrap_or(strings::UNKNOWN_SENDER)
            .to_owned()
            .into();
        let body: SharedString = match message {
            Some(m) if m.unsent => strings::UNSENT.into(),
            Some(m) => format::body(m.content_type, m.text.as_ref()).into(),
            None => strings::REPLY_NOT_LOADED.into(),
        };
        let chat = chat.clone();
        Some(
            h_flex()
                .gap_2()
                .pl_2()
                .border_l_2()
                .border_color(t.accent_strong)
                .child(Icon::new(AppIcon::Reply).small().text_color(t.text_muted))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .text_xs()
                        .child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .truncate()
                                .child(strings::reply_to(&name)),
                        )
                        .child(div().truncate().text_color(t.text_muted).child(body)),
                )
                .child(
                    Button::new("cancel-reply")
                        .ghost()
                        .xsmall()
                        .icon(IconName::Close)
                        .tooltip(strings::CANCEL_REPLY)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.store
                                .update(cx, |store, cx| store.cancel_reply(&chat, cx));
                        })),
                )
                .into_any_element(),
        )
    }
}
