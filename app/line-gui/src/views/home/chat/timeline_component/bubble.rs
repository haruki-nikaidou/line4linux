//! Our own message bubble (gpui-ce.md §6: not the kit's `bubble`): date header, sender name
//! and avatar in groups, reply quote, selectable text with clickable links, highlighted
//! mentions and inline LINE emoji (see [`super::message_text`]), stickers and media (see
//! [`super::media`]), Flex, rich and HTML messages (see [`super::rich`]), 送信取消 and 編集済み
//! marks, time, 既読, reactions, the context menu and the hover action bar (see
//! [`super::actions`]). Centred rows carry system messages and local notices. Outbox rows
//! show where our unsent message is; a failed one offers 「再送」 and 「削除」 (manual resend
//! only).

use std::{ops::Range, rc::Rc};

use gpui::{
    AnyElement, App, FontWeight, HighlightStyle, InteractiveElement as _, IntoElement,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _, UnderlineStyle,
    div, img, prelude::FluentBuilder as _, px, relative, rgb_to_hsla,
};
use gpui_component::{
    Icon, IconName, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    menu::ContextMenuExt as _,
    v_flex,
};
use line_core::{MediaRequest, MediaSource, MediaVariant};
use line_ipc::Request;

use crate::icons::AppIcon;
use crate::system::media::{self as media_files, Fetch};
use crate::{
    components::avatar,
    strings,
    theme::{ActiveTokens as _, Tokens},
};

use super::actions::{self, Hover, RowContext, Target};
use super::media;
use super::message_text::MessageText;
use super::rich;
use super::rows::{
    Content, MessageRow, OutboxStatus, OutgoingRow, Quote, ReactionChip, Row, RowKind,
};
use super::text::Span;

/// Side of a sender avatar.
const AVATAR: f32 = 32.;

/// Side of an inline LINE emoji.
const EMOJI: f32 = 22.;

/// Renders row `ix`.
pub fn render(ix: usize, row: &Row, context: &RowContext, cx: &mut App) -> AnyElement {
    let t = *cx.tokens();
    let kind = match &row.kind {
        RowKind::Message(message) => message_row(ix, message, context, &t, cx),
        RowKind::System { icon, text, detail } => {
            system_row(*icon, text.clone(), detail.clone(), &t)
        }
        RowKind::Outgoing(outgoing) => outgoing_row(ix, outgoing, &t, cx),
    };
    v_flex()
        .w_full()
        .px_4()
        .py_1()
        .when_some(row.date.clone(), |this, date| {
            this.child(date_header(date, &t))
        })
        .child(kind)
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
    context: &RowContext,
    t: &Tokens,
    cx: &mut App,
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
    let target = Rc::new(Target::of(message));
    let (id, hover) = (message.id, context.clone());
    let show_bar = context.bar == Some(id) && target.has_bar();
    // The column stretches its rows (no `items_end`), so a long bubble wraps inside its width;
    // our own rows are pushed right by `justify_end` instead. The action bar hangs outside
    // the line, so showing it moves nothing.
    let line = h_flex()
        .id(("line", ix))
        .relative()
        .items_end()
        .gap_1()
        .on_hover(move |hovered, _, cx| hover.hover(id, Hover::Line, *hovered, cx))
        .when(message.own, |this| this.justify_end().child(meta()))
        .child(bubble(ix, message, target.clone(), context, t, cx))
        .when(!message.own, |this| this.child(meta()))
        .when(show_bar, |this| {
            this.child(actions::bar(ix, target, context, t))
        });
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
    let sender_avatar = message.in_group.then(|| match &message.sender {
        Some((mid, name)) => {
            let picture = media_files::files(cx)
                .read(cx)
                .path(&MediaRequest {
                    source: MediaSource::Picture(mid.clone()),
                    variant: MediaVariant::Thumbnail,
                })
                .cloned();
            avatar(AVATAR, name.clone(), picture).into_any_element()
        }
        None => div().w(px(AVATAR)).flex_shrink_0().into_any_element(),
    });
    h_flex()
        .w_full()
        .items_start()
        .gap_2()
        .when(message.own, |this| this.justify_end())
        .children(sender_avatar)
        .child(column)
        .into_any_element()
}

fn bubble(
    ix: usize,
    message: &MessageRow,
    target: Rc<Target>,
    context: &RowContext,
    t: &Tokens,
    cx: &mut App,
) -> impl IntoElement {
    let bare = message.content.bare();
    let (bg, fg) = if bare {
        (None, t.text)
    } else if message.own {
        (Some(t.bubble_self), t.bubble_self_text)
    } else {
        (Some(t.bubble_other), t.bubble_other_text)
    };
    let context = context.clone();
    v_flex()
        .id(("bubble", ix))
        .min_w_0()
        .gap_1()
        .text_color(fg)
        .when_some(bg, |this, bg| {
            this.px_3()
                .py_2()
                .rounded_xl()
                .bg(bg)
                // The other party's bubble is close to the background in the light theme
                // (ui-oklch.md §5.3), so it gets an outline.
                .when(!message.own, |this| this.border_1().border_color(t.border))
        })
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
            cx,
        ))
        .context_menu(move |menu, window, cx| actions::menu(menu, &target, &context, window, cx))
}

/// One of our messages in the outbox: a dimmed own bubble, its state, and for a failed one
/// the resend and discard buttons.
fn outgoing_row(ix: usize, row: &OutgoingRow, t: &Tokens, cx: &mut App) -> AnyElement {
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
    let bare = row.content.bare();
    let bubble = v_flex()
        .min_w_0()
        .gap_1()
        .text_color(if bare { t.text } else { t.bubble_self_text })
        .opacity(0.7)
        .when(!bare, |this| {
            this.px_3().py_2().rounded_xl().bg(t.bubble_self)
        })
        .when(failed, |this| {
            this.rounded_xl().border_1().border_color(t.danger)
        })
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
            cx,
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
    actions::request_or_notify(request, |_| strings::OUTBOX_ACTION_FAILED, window, cx);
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
    cx: &mut App,
) -> AnyElement {
    match content {
        Content::Text { text, spans, emoji } => {
            let link_color = if own { fg } else { t.link };
            let style = |span: &Span| match span {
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
            let highlights = spans
                .iter()
                .map(|(range, span)| (range.clone(), style(span)))
                .collect();
            let links = spans
                .iter()
                .filter(|(_, span)| *span == Span::Link)
                .map(|(range, _)| (range.clone(), text[range.clone()].to_owned()))
                .collect();
            let images = inline_emoji(emoji, cx);
            div()
                .whitespace_normal()
                .line_height(relative(1.5))
                .when(unsent, |this| this.line_through().text_color(t.text_muted))
                .child(
                    MessageText::new(
                        ("message-text", ix),
                        text.clone(),
                        rgb_to_hsla(t.selection),
                        ix as u64,
                    )
                    .highlights(highlights)
                    .links(links)
                    .images(images, px(EMOJI)),
                )
                .into_any_element()
        }
        Content::Sticker { source, alt } => media::sticker(ix, source, alt, cx),
        Content::Media(attachment) => media::attachment(ix, attachment, cx),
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
        Content::Rich { parts, .. } => {
            rich::render(parts, if own { fg } else { t.link }, unsent, t)
        }
        Content::Unsupported { alt } => v_flex()
            .gap_0p5()
            .children(alt.clone().map(|alt| {
                div()
                    .whitespace_normal()
                    .line_height(relative(1.5))
                    .child(alt)
            }))
            .child(
                h_flex()
                    .gap_1()
                    .text_xs()
                    .text_color(t.text_muted)
                    .child(Icon::new(IconName::Info).xsmall())
                    .child(strings::CHECK_IN_LINE_APP),
            )
            .into_any_element(),
    }
}

/// The images of the inline LINE emoji at their placeholder ranges: `None` keeps the room
/// while one loads; one that failed or expired is left out, so its placeholder text shows.
fn inline_emoji(
    emoji: &[(Range<usize>, MediaSource)],
    cx: &mut App,
) -> Vec<(Range<usize>, Option<AnyElement>)> {
    let files = media_files::files(cx);
    emoji
        .iter()
        .filter_map(|(range, source)| {
            let request = MediaRequest {
                source: source.clone(),
                variant: MediaVariant::Thumbnail,
            };
            match files.update(cx, |files, cx| files.fetch(&request, cx)) {
                Fetch::Ready(path) => Some((
                    range.clone(),
                    Some(img(path).size(px(EMOJI)).into_any_element()),
                )),
                Fetch::Pending => Some((range.clone(), None)),
                Fetch::Failed | Fetch::Expired => None,
            }
        })
        .collect()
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
