//! Our own message bubble (gpui-ce.md §6: not the kit's `bubble`): date header, sender name
//! and avatar in groups, reply quote, text with clickable links and highlighted mentions,
//! 送信取消 and 編集済み marks, time, 既読, reactions, and a context menu with 「返信」,
//! 「コピー」 and the link actions. Centred rows carry system messages and local notices.
//! Outbox rows show where our unsent message is; a failed one offers 「再送」 and 「削除」
//! (manual resend only).

use std::{collections::HashMap, path::PathBuf, rc::Rc};

use gpui::{
    AnyElement, App, ClipboardItem, FontWeight, HighlightStyle, InteractiveElement as _,
    InteractiveText, IntoElement, ParentElement as _, SharedString, Styled as _, StyledText,
    UnderlineStyle, div, prelude::FluentBuilder as _, px, relative, rgb_to_hsla,
};
use gpui_component::{
    Icon, IconName, Sizable as _, WindowExt as _,
    avatar::Avatar,
    button::{Button, ButtonVariants as _},
    h_flex,
    menu::{ContextMenuExt as _, PopupMenuItem},
    notification::Notification,
    v_flex,
};
use line_core::{MessageId, Mid};
use line_ipc::Request;
use tracing::debug;

use crate::icons::AppIcon;
use crate::system::ipc::Daemon;
use crate::{
    strings,
    theme::{ActiveTokens as _, Tokens},
};

use super::rows::{
    Content, MessageRow, OutboxStatus, OutgoingRow, Quote, ReactionChip, Row, RowKind,
};
use super::text::Span;

/// Side of a sender avatar.
const AVATAR: f32 = 32.;

/// Links longer than this are shortened in menu labels.
const MENU_LINK_CHARS: usize = 40;

/// Starts a reply to a message of the shown chat.
pub type ReplyHandler = Rc<dyn Fn(MessageId, &mut App)>;

/// Renders row `ix`.
pub fn render(
    ix: usize,
    row: &Row,
    pictures: &HashMap<Mid, PathBuf>,
    on_reply: &ReplyHandler,
    cx: &mut App,
) -> AnyElement {
    let t = *cx.tokens();
    v_flex()
        .w_full()
        .px_4()
        .py_1()
        .when_some(row.date.clone(), |this, date| {
            this.child(date_header(date, &t))
        })
        .child(match &row.kind {
            RowKind::Message(message) => message_row(ix, message, pictures, on_reply, &t),
            RowKind::System { icon, text, detail } => {
                system_row(*icon, text.clone(), detail.clone(), &t)
            }
            RowKind::Outgoing(outgoing) => outgoing_row(ix, outgoing, &t),
        })
        .into_any_element()
}

fn date_header(date: SharedString, t: &Tokens) -> impl IntoElement {
    h_flex().justify_center().my_2().child(
        div()
            .px_3()
            .py_0p5()
            .rounded_full()
            .bg(t.surface_hover)
            .text_xs()
            .text_color(t.text_muted)
            .child(date),
    )
}

fn system_row(
    icon: Option<AppIcon>,
    text: SharedString,
    detail: Option<SharedString>,
    t: &Tokens,
) -> AnyElement {
    h_flex()
        .justify_center()
        .my_1()
        .child(
            v_flex()
                .max_w(relative(0.8))
                .items_center()
                .gap_0p5()
                .px_3()
                .py_1()
                .rounded_lg()
                .bg(t.surface_hover)
                .text_xs()
                .text_color(t.text_muted)
                .child(
                    h_flex()
                        .gap_1()
                        .children(icon.map(|icon| Icon::new(icon).xsmall()))
                        .child(div().text_center().child(text)),
                )
                .children(detail.map(|detail| div().text_center().child(detail))),
        )
        .into_any_element()
}

fn message_row(
    ix: usize,
    message: &MessageRow,
    pictures: &HashMap<Mid, PathBuf>,
    on_reply: &ReplyHandler,
    t: &Tokens,
) -> AnyElement {
    let meta = || {
        v_flex()
            .flex_shrink_0()
            .when(message.own, |this| this.items_end())
            .text_xs()
            .text_color(t.text_muted)
            .children(message.read.clone())
            .when(message.edited, |this| this.child(strings::EDITED))
            .child(message.time.clone())
    };
    // The column stretches its rows (no `items_end`), so a long bubble wraps inside its width;
    // our own rows are pushed right by `justify_end` instead.
    let line = h_flex()
        .items_end()
        .gap_1()
        .when(message.own, |this| this.justify_end().child(meta()))
        .child(bubble(ix, message, on_reply, t))
        .when(!message.own, |this| this.child(meta()));
    let column = v_flex()
        .max_w(relative(0.72))
        .min_w_0()
        .gap_0p5()
        .when_some(message.sender.clone(), |this, (_, name)| {
            this.child(
                div()
                    .text_xs()
                    .text_color(t.text_muted)
                    .truncate()
                    .child(name),
            )
        })
        .child(line)
        .when(!message.reactions.is_empty(), |this| {
            this.child(reactions(&message.reactions, message.own, t))
        });
    h_flex()
        .w_full()
        .items_start()
        .gap_2()
        .when(message.own, |this| this.justify_end())
        .when(message.in_group, |this| {
            this.child(match &message.sender {
                Some((mid, name)) => Avatar::new()
                    .with_size(px(AVATAR))
                    .name(name.clone())
                    .when_some(pictures.get(mid), |avatar, path| avatar.src(path.clone()))
                    .into_any_element(),
                None => div().w(px(AVATAR)).flex_shrink_0().into_any_element(),
            })
        })
        .child(column)
        .into_any_element()
}

fn bubble(
    ix: usize,
    message: &MessageRow,
    on_reply: &ReplyHandler,
    t: &Tokens,
) -> impl IntoElement {
    let (bg, fg) = if message.own {
        (t.bubble_self, t.bubble_self_text)
    } else {
        (t.bubble_other, t.bubble_other_text)
    };
    let copy = message.content.copy_text().map(str::to_owned);
    let links = message.content.links();
    let reply = (!message.unsent).then(|| (on_reply.clone(), message.id));
    v_flex()
        .id(("bubble", ix))
        .min_w_0()
        .gap_1()
        .px_3()
        .py_2()
        .rounded_xl()
        .bg(bg)
        .text_color(fg)
        // The other party's bubble is close to the background in the light theme
        // (ui-oklch.md §5.3), so it gets an outline.
        .when(!message.own, |this| this.border_1().border_color(t.border))
        .when(message.unsent, |this| {
            this.child(
                h_flex()
                    .gap_1()
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(t.text_muted)
                    .child(Icon::new(IconName::Undo).xsmall())
                    .child(strings::UNSENT),
            )
        })
        .when_some(message.reply.clone(), |this, quote| {
            this.child(quote_box(quote, fg, t))
        })
        .child(content(
            ix,
            &message.content,
            message.own,
            message.unsent,
            fg,
            t,
        ))
        .context_menu(move |menu, _, _| {
            let menu = match reply.clone() {
                Some((on_reply, id)) => menu.item(
                    PopupMenuItem::new(strings::REPLY)
                        .icon(AppIcon::Reply)
                        .on_click(move |_, _, cx| on_reply(id, cx)),
                ),
                None => menu,
            };
            let menu = menu.item(match copy.clone() {
                Some(text) => PopupMenuItem::new(strings::COPY)
                    .icon(IconName::Copy)
                    .on_click(move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(text.clone()))
                    }),
                None => PopupMenuItem::new(strings::COPY)
                    .icon(IconName::Copy)
                    .disabled(true),
            });
            links.iter().fold(menu, |menu, url| {
                let (open, copy) = (url.clone(), url.clone());
                let several = links.len() > 1;
                menu.separator()
                    .item(
                        PopupMenuItem::new(link_label(strings::OPEN_LINK, url, several))
                            .icon(IconName::ExternalLink)
                            .on_click(move |_, _, cx| cx.open_url(&open)),
                    )
                    .item(
                        PopupMenuItem::new(link_label(strings::COPY_LINK, url, several))
                            .icon(AppIcon::Link)
                            .on_click(move |_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(copy.to_string()))
                            }),
                    )
            })
        })
}

/// One of our messages in the outbox: a dimmed own bubble, its state, and for a failed one
/// the resend and discard buttons.
fn outgoing_row(ix: usize, row: &OutgoingRow, t: &Tokens) -> AnyElement {
    let (status, detail): (&'static str, Option<SharedString>) = match &row.status {
        OutboxStatus::Queued => (strings::OUTBOX_QUEUED, None),
        OutboxStatus::Sending => (strings::OUTBOX_SENDING, None),
        OutboxStatus::AwaitingConsent => (strings::OUTBOX_AWAITING_CONSENT, None),
        OutboxStatus::Failed(reason) => (strings::OUTBOX_FAILED, Some(reason.clone())),
    };
    let failed = matches!(row.status, OutboxStatus::Failed(_));
    let discardable = failed || row.status == OutboxStatus::AwaitingConsent;
    let id = row.client_msg_id;
    let meta = v_flex()
        .flex_shrink_0()
        .items_end()
        .text_xs()
        .text_color(if failed { t.danger } else { t.text_muted })
        .child(status)
        .child(div().text_color(t.text_muted).child(row.time.clone()));
    let bubble = v_flex()
        .min_w_0()
        .gap_1()
        .px_3()
        .py_2()
        .rounded_xl()
        .bg(t.bubble_self)
        .text_color(t.bubble_self_text)
        .opacity(0.7)
        .when(failed, |this| this.border_1().border_color(t.danger))
        .when_some(row.reply.clone(), |this, quote| {
            this.child(quote_box(quote, t.bubble_self_text, t))
        })
        .child(content(
            ix,
            &row.content,
            true,
            false,
            t.bubble_self_text,
            t,
        ));
    let actions = h_flex()
        .justify_end()
        .gap_1()
        .when(failed, |this| {
            this.child(
                Button::new(("resend", ix))
                    .ghost()
                    .xsmall()
                    .icon(IconName::Redo)
                    .label(strings::RESEND)
                    .on_click(move |_, window, cx| {
                        outbox_action(Request::RetrySend { client_msg_id: id }, window, cx)
                    }),
            )
        })
        .when(discardable, |this| {
            this.child(
                Button::new(("discard", ix))
                    .ghost()
                    .xsmall()
                    .icon(IconName::Delete)
                    .label(strings::DISCARD)
                    .on_click(move |_, window, cx| {
                        outbox_action(Request::DiscardSend { client_msg_id: id }, window, cx)
                    }),
            )
        });
    h_flex()
        .w_full()
        .justify_end()
        .child(
            v_flex()
                .max_w(relative(0.72))
                .min_w_0()
                .gap_0p5()
                .child(
                    h_flex()
                        .items_end()
                        .gap_1()
                        .justify_end()
                        .child(meta)
                        .child(bubble),
                )
                .children(detail.map(|detail| {
                    div()
                        .text_xs()
                        .text_color(t.danger)
                        .text_right()
                        .child(detail)
                }))
                .child(actions),
        )
        .into_any_element()
}

/// Sends a resend or discard of an outbox entry; tells the user when the daemon refuses.
fn outbox_action(request: Request, window: &mut gpui::Window, cx: &mut App) {
    let reply = cx.global::<Daemon>().request(request);
    window
        .spawn(cx, async move |cx| {
            if let Err(error) = reply.await {
                debug!("outbox action failed: {error}");
                let _ = cx.update(|window, cx| {
                    window
                        .push_notification(Notification::error(strings::OUTBOX_ACTION_FAILED), cx);
                });
            }
        })
        .detach();
}

/// A link action's label; with several links it names the link.
fn link_label(action: &str, url: &str, several: bool) -> SharedString {
    if !several {
        return action.to_owned().into();
    }
    let mut short: String = url.chars().take(MENU_LINK_CHARS).collect();
    if short.len() < url.len() {
        short.push('…');
    }
    format!("{action}: {short}").into()
}

fn quote_box(quote: Quote, fg: gpui::Rgba, t: &Tokens) -> impl IntoElement {
    v_flex()
        .pl_2()
        .border_l_2()
        .border_color(t.border_strong)
        .text_xs()
        .text_color(fg)
        .children(quote.sender.map(|sender| {
            div()
                .font_weight(FontWeight::SEMIBOLD)
                .truncate()
                .child(sender)
        }))
        .child(div().truncate().child(quote.body))
}

fn content(
    ix: usize,
    content: &Content,
    own: bool,
    unsent: bool,
    fg: gpui::Rgba,
    t: &Tokens,
) -> AnyElement {
    match content {
        Content::Text { text, spans } => {
            let link_color = if own { fg } else { t.link };
            let highlights: Vec<_> = spans
                .iter()
                .map(|(range, span)| {
                    let style = match span {
                        Span::Link => HighlightStyle {
                            color: Some(rgb_to_hsla(link_color)),
                            underline: Some(UnderlineStyle {
                                thickness: px(1.),
                                ..UnderlineStyle::default()
                            }),
                            ..HighlightStyle::default()
                        },
                        // A mention of us sits on `selection`, with `text` (a checked pair,
                        // ui-oklch.md §5.3); other mentions read like links.
                        Span::Mention { of_me: true } => HighlightStyle {
                            color: Some(rgb_to_hsla(t.text)),
                            font_weight: Some(FontWeight::BOLD),
                            background_color: Some(rgb_to_hsla(t.selection)),
                            ..HighlightStyle::default()
                        },
                        Span::Mention { of_me: false } => HighlightStyle {
                            color: Some(rgb_to_hsla(link_color)),
                            font_weight: Some(FontWeight::BOLD),
                            ..HighlightStyle::default()
                        },
                    };
                    (range.clone(), style)
                })
                .collect();
            let links: Vec<_> = spans
                .iter()
                .filter(|(_, span)| *span == Span::Link)
                .map(|(range, _)| range.clone())
                .collect();
            let urls: Vec<String> = links
                .iter()
                .map(|range| text[range.clone()].to_owned())
                .collect();
            div()
                .whitespace_normal()
                .line_height(relative(1.5))
                .when(unsent, |this| this.line_through().text_color(t.text_muted))
                .child(
                    InteractiveText::new(
                        ("message-text", ix),
                        StyledText::new(text.clone()).with_highlights(highlights),
                    )
                    .on_click(links, move |link, _, cx| cx.open_url(&urls[link])),
                )
                .into_any_element()
        }
        Content::Label { icon, text } => h_flex()
            .gap_1()
            .when(unsent, |this| this.line_through().text_color(t.text_muted))
            .children(icon.map(|icon| Icon::new(icon).small()))
            .child(text.clone())
            .into_any_element(),
        Content::Undecryptable(reason) => v_flex()
            .gap_0p5()
            .child(
                h_flex()
                    .gap_1()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(Icon::new(AppIcon::Lock).small())
                    .child(strings::UNDECRYPTABLE),
            )
            .child(div().text_xs().child(reason.clone()))
            .into_any_element(),
        Content::Unsupported => div()
            .text_color(t.text_muted)
            .child(strings::PREVIEW_OTHER)
            .into_any_element(),
    }
}

fn reactions(chips: &[ReactionChip], own: bool, t: &Tokens) -> impl IntoElement {
    h_flex()
        .gap_1()
        .flex_wrap()
        .when(own, |this| this.justify_end())
        .children(chips.iter().map(|chip| {
            h_flex()
                .gap_0p5()
                .px_1p5()
                .rounded_full()
                .bg(t.surface)
                .border_1()
                .border_color(if chip.mine { t.accent_strong } else { t.border })
                .text_xs()
                .child(chip.emoji)
                .when(chip.count > 1, |this| {
                    this.child(div().text_color(t.text_muted).child(chip.count.to_string()))
                })
        }))
}
