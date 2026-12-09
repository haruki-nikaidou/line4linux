//! A row of the chat list: avatar, name, pin and mute icons, time, last-message preview, the
//! 「暗号化されていません」 badge and the unread pill.

use chrono::Local;
use gpui::{
    AnyElement, App, Context, FontWeight, InteractiveElement as _, IntoElement as _,
    ParentElement as _, StatefulInteractiveElement as _, Styled as _, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::{Icon, Sizable as _, avatar::Avatar, h_flex, v_flex};
use line_core::{ChatEncryption, ChatId, ChatListEntry};

use crate::components::{avatar, not_sealed_badge};
use crate::icons::AppIcon;
use crate::system::media;
use crate::{format, theme::Tokens};

use super::unread_pill::unread_pill;
use super::{ChatListView, picture};

/// Height of a chat row (uniform for `uniform_list`).
const ROW_HEIGHT: f32 = 64.;

/// Side of a chat row's avatar.
const AVATAR: f32 = 44.;

impl ChatListView {
    pub(super) fn avatar(&self, chat: &ChatId, name: &str, cx: &App) -> Avatar {
        let path = media::files(cx).read(cx).path(&picture(chat)).cloned();
        avatar(AVATAR, name, path)
    }

    pub(super) fn row(
        &self,
        ix: usize,
        entry: &ChatListEntry,
        selected: bool,
        t: &Tokens,
        cx: &Context<Self>,
    ) -> AnyElement {
        let chat = entry.chat.clone();
        let preview = entry
            .last_message
            .as_ref()
            .map(format::preview)
            .unwrap_or_default();
        let time = entry
            .last_message
            .as_ref()
            .map(|message| format::time_label(message.at, Local::now()))
            .unwrap_or_default();
        let not_sealed = matches!(entry.encryption, ChatEncryption::NotSealed(_));
        let icon = |icon: AppIcon| {
            Icon::new(icon)
                .xsmall()
                .flex_shrink_0()
                .text_color(t.text_muted)
        };
        h_flex()
            .id(("chat-row", ix))
            .w_full()
            .h(px(ROW_HEIGHT))
            .gap_3()
            .px_3()
            .cursor_pointer()
            .when(selected, |this| this.bg(t.surface_hover))
            .hover(|style| style.bg(t.surface_hover))
            .on_click(cx.listener(move |this, _, window, cx| this.open(chat.clone(), window, cx)))
            .child(self.avatar(&entry.chat, &entry.name, cx))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_0p5()
                    .child(
                        h_flex()
                            .gap_1()
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(entry.name.clone()),
                            )
                            .when(entry.favorite, |this| this.child(icon(AppIcon::Pin)))
                            .when(entry.muted, |this| this.child(icon(AppIcon::BellOff)))
                            .child(div().flex_1())
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .text_xs()
                                    .text_color(t.text_muted)
                                    .child(time),
                            ),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_sm()
                                    .text_color(t.text_muted)
                                    .child(preview),
                            )
                            .when(not_sealed, |this| this.child(not_sealed_badge(t)))
                            .when(entry.unread > 0, |this| {
                                this.child(unread_pill(entry.unread, entry.muted, t))
                            }),
                    ),
            )
            .into_any_element()
    }
}
