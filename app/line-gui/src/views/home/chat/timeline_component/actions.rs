//! What the user can do with a message (issue #54): the menu a right click and the action
//! bar's 「…」 open (返信, リアクション, コピー, the link and media actions, 送信取消), the
//! action bar shown while the pointer is over a bubble, the reaction picker, and the requests
//! they send. Nothing here retries: a refused request is a toast.

use std::rc::Rc;

use gpui::{
    Anchor, AnyElement, App, ClipboardItem, Context, InteractiveElement as _, IntoElement,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _, WeakEntity,
    Window, prelude::FluentBuilder as _, relative,
};
use gpui_component::{
    Icon, IconName, Selectable as _, Sizable as _, WindowExt as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    menu::{DropdownMenu as _, PopupMenu, PopupMenuItem},
    notification::Notification,
    popover::Popover,
};
use line_core::{AppError, MessageId, PredefinedReaction, ReactionKind};
use line_ipc::{Request, RequestError};
use tracing::debug;

use crate::icons::AppIcon;
use crate::system::ipc::Daemon;
use crate::{strings, theme::Tokens};

use super::TimelineView;
use super::media;
use super::rows::{Content, Media, MediaKind, MessageRow, REACTIONS, reaction_emoji};

/// Links longer than this are shortened in menu labels.
const MENU_LINK_CHARS: usize = 40;

/// Where the pointer is, for the action bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hover {
    /// Over a bubble's line (the bubble and its time).
    Line,
    /// Over its action bar.
    Bar,
}

/// What a row needs from its timeline: where to send replies and hovers, and which bubble
/// shows its action bar.
#[derive(Clone)]
pub struct RowContext {
    pub view: WeakEntity<TimelineView>,
    /// The bubble whose action bar shows.
    pub bar: Option<MessageId>,
}

impl RowContext {
    fn reply(&self, message: MessageId, cx: &mut App) {
        let _ = self.view.update(cx, |this, cx| this.reply(message, cx));
    }

    /// The pointer entered (`true`) or left a bubble's line or bar.
    pub fn hover(&self, message: MessageId, part: Hover, hovered: bool, cx: &mut App) {
        let _ = self
            .view
            .update(cx, |this, cx| this.set_hover(message, part, hovered, cx));
    }

    /// A picker or menu of the bar opened (`true`, the bar stays) or closed.
    fn pin(&self, message: MessageId, open: bool, cx: &mut App) {
        let _ = self
            .view
            .update(cx, |this, cx| this.set_pinned(message, open, cx));
    }
}

/// A message bubble as its actions see it.
pub struct Target {
    id: MessageId,
    own: bool,
    unsent: bool,
    call: bool,
    copy: Option<SharedString>,
    links: Vec<SharedString>,
    attachment: Option<Media>,
    reaction: Option<PredefinedReaction>,
}

impl Target {
    pub fn of(message: &MessageRow) -> Self {
        Self {
            id: message.id,
            own: message.own,
            unsent: message.unsent,
            call: message.call,
            copy: message
                .content
                .copy_text()
                .map(|text| text.to_owned().into()),
            links: message.content.links(),
            attachment: match &message.content {
                Content::Media(media) => Some(media.clone()),
                _ => None,
            },
            reaction: message.my_reaction,
        }
    }

    /// Replies and reactions: not on unsent messages or call records.
    fn actionable(&self) -> bool {
        !self.unsent && !self.call
    }

    /// Our own sent message that is not unsent yet.
    fn unsendable(&self) -> bool {
        self.own && self.actionable()
    }

    /// The action bar: on every message but call records, and on an unsent one only for
    /// 「コピー」 while it has text.
    pub fn has_bar(&self) -> bool {
        self.actionable() || (!self.call && self.copy.is_some())
    }
}

/// The message menu: a right click on the bubble and the action bar's 「…」.
pub fn menu(
    menu: PopupMenu,
    target: &Target,
    row: &RowContext,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let id = target.id;
    let menu = if target.actionable() {
        let (row, current) = (row.clone(), target.reaction);
        menu.item(
            PopupMenuItem::new(strings::REPLY)
                .icon(AppIcon::Reply)
                .on_click(move |_, _, cx| row.reply(id, cx)),
        )
        .submenu_with_icon(
            Some(Icon::new(AppIcon::React)),
            strings::REACTION,
            window,
            cx,
            move |menu, _, _| {
                REACTIONS.iter().zip(strings::REACTION_NAMES).fold(
                    menu,
                    |menu, (&reaction, name)| {
                        menu.item(
                            PopupMenuItem::new(format!("{} {name}", emoji(reaction)))
                                .checked(current == Some(reaction))
                                .on_click(move |_, window, cx| {
                                    react(id, reaction, current, window, cx)
                                }),
                        )
                    },
                )
            },
        )
    } else {
        menu
    };
    let menu = menu.item(match target.copy.clone() {
        Some(text) => PopupMenuItem::new(strings::COPY)
            .icon(IconName::Copy)
            .on_click(move |_, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(text.to_string()))
            }),
        None => PopupMenuItem::new(strings::COPY)
            .icon(IconName::Copy)
            .disabled(true),
    });
    let several = target.links.len() > 1;
    let menu = target.links.iter().fold(menu, |menu, url| {
        let (open, copy) = (url.clone(), url.clone());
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
    });
    let menu = match target.attachment.clone() {
        Some(attachment) => {
            let open = attachment.clone();
            menu.separator()
                .item(
                    PopupMenuItem::new(strings::OPEN)
                        .icon(match attachment.kind {
                            MediaKind::Image => Icon::new(AppIcon::Image),
                            _ => Icon::new(IconName::ExternalLink),
                        })
                        .on_click(move |_, window, cx| media::open_media(&open, window, cx)),
                )
                .item(
                    PopupMenuItem::new(strings::SAVE_AS)
                        .icon(AppIcon::Save)
                        .on_click(move |_, window, cx| {
                            media::save_media(attachment.clone(), window, cx)
                        }),
                )
        }
        None => menu,
    };
    if target.unsendable() {
        menu.separator().item(
            PopupMenuItem::new(strings::UNSEND)
                .icon(IconName::Undo)
                .on_click(move |_, window, cx| confirm_unsend(id, window, cx)),
        )
    } else {
        menu
    }
}

/// The action bar beside the bubble's line of row `ix`: 返信, リアクション, コピー and 「…」.
/// It sits outside the line, on the side away from the time and read marker, so it neither
/// moves nor covers anything.
pub fn bar(ix: usize, target: Rc<Target>, row: &RowContext, t: &Tokens) -> AnyElement {
    let id = target.id;
    let own = target.own;
    let hover = row.clone();
    let buttons = h_flex()
        .gap_0p5()
        .p_0p5()
        .rounded_lg()
        .bg(t.surface_raised)
        .border_1()
        .border_color(t.border)
        .shadow_sm()
        .when(target.actionable(), |this| {
            let (reply, pin, current) = (row.clone(), row.clone(), target.reaction);
            this.child(
                Button::new(("bar-reply", ix))
                    .ghost()
                    .xsmall()
                    .icon(AppIcon::Reply)
                    .tooltip(strings::REPLY)
                    .on_click(move |_, _, cx| reply.reply(id, cx)),
            )
            .child(
                Popover::new(("reaction-picker", ix))
                    .anchor(if own {
                        Anchor::BottomRight
                    } else {
                        Anchor::BottomLeft
                    })
                    .p_1()
                    .trigger(
                        Button::new(("bar-react", ix))
                            .ghost()
                            .xsmall()
                            .icon(AppIcon::React)
                            .tooltip(strings::REACTION),
                    )
                    .on_open_change(move |open, _, cx| pin.pin(id, *open, cx))
                    .content(move |_, _, cx| reaction_picker(id, current, cx)),
            )
        })
        .when_some(target.copy.clone(), |this, text| {
            this.child(
                Button::new(("bar-copy", ix))
                    .ghost()
                    .xsmall()
                    .icon(IconName::Copy)
                    .tooltip(strings::COPY)
                    .on_click(move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(text.to_string()))
                    }),
            )
        })
        .when(target.actionable(), |this| {
            let (menu_row, pin) = (row.clone(), row.clone());
            let target = target.clone();
            this.child(
                Button::new(("bar-more", ix))
                    .ghost()
                    .xsmall()
                    .icon(IconName::Ellipsis)
                    .tooltip(strings::MORE)
                    .dropdown_menu_with_anchor(
                        if own {
                            Anchor::TopRight
                        } else {
                            Anchor::TopLeft
                        },
                        move |menu, window, cx| self::menu(menu, &target, &menu_row, window, cx),
                    )
                    .on_open_change(move |open, _, cx| pin.pin(id, *open, cx)),
            )
        });
    // The padding between the line and the buttons belongs to the bar, so the pointer
    // crosses no gap on its way.
    h_flex()
        .id(("action-bar", ix))
        .absolute()
        .top_0()
        .map(|this| {
            if own {
                this.right(relative(1.)).pr_1()
            } else {
                this.left(relative(1.)).pl_1()
            }
        })
        .on_hover(move |hovered, _, cx| hover.hover(id, Hover::Bar, *hovered, cx))
        .child(buttons)
        .into_any_element()
}

/// The predefined reactions the official app offers; ours is selected, and choosing it again
/// removes it.
fn reaction_picker(
    id: MessageId,
    current: Option<PredefinedReaction>,
    cx: &mut Context<gpui_component::popover::PopoverState>,
) -> impl IntoElement + use<> {
    let popover = cx.entity().downgrade();
    h_flex().gap_0p5().children(
        REACTIONS
            .iter()
            .zip(strings::REACTION_NAMES)
            .enumerate()
            .map(|(k, (&reaction, name))| {
                let popover = popover.clone();
                Button::new(("reaction", k))
                    .ghost()
                    .label(emoji(reaction))
                    .tooltip(name)
                    .selected(current == Some(reaction))
                    .on_click(move |_, window, cx| {
                        let _ = popover.update(cx, |popover, cx| popover.dismiss(window, cx));
                        react(id, reaction, current, window, cx);
                    })
            }),
    )
}

fn emoji(reaction: PredefinedReaction) -> &'static str {
    reaction_emoji(&ReactionKind::Predefined(reaction))
}

/// Sets `choice` as our reaction, or removes it when it is `current` already.
fn react(
    id: MessageId,
    choice: PredefinedReaction,
    current: Option<PredefinedReaction>,
    window: &mut Window,
    cx: &mut App,
) {
    let request = if current == Some(choice) {
        Request::Unreact { message: id }
    } else {
        Request::React {
            message: id,
            reaction: choice,
        }
    };
    request_or_notify(request, |_| strings::REACT_FAILED, window, cx);
}

/// Asks before unsending: the message goes for everyone, our copy stays marked 送信取消.
fn confirm_unsend(id: MessageId, window: &mut Window, cx: &mut App) {
    // Not from inside the menu's own update: the dialog updates the window's root.
    window.defer(cx, move |window, cx| {
        window.open_alert_dialog(cx, move |alert, _, _| {
            alert
                .confirm()
                .title(strings::UNSEND_TITLE)
                .description(strings::UNSEND_DESCRIPTION)
                .ok_text(strings::UNSEND)
                .cancel_text(strings::CANCEL)
                .on_ok(move |_, window, cx| {
                    request_or_notify(Request::Unsend { message: id }, unsend_failure, window, cx);
                    true
                })
        });
    });
}

/// Why an unsend failed, as the toast says it (line-api.md §6.2 error codes; 71 is the unsend
/// window seen on the Chrome surface, chrome-gateway.md, **[UNVERIFIED]** for this one).
fn unsend_failure(error: &RequestError) -> &'static str {
    match error {
        RequestError::Daemon(AppError::Server { code: 28 }) => strings::UNSEND_NOT_YOURS,
        RequestError::Daemon(AppError::Server { code: 64 } | AppError::NotFound) => {
            strings::UNSEND_NOT_FOUND
        }
        RequestError::Daemon(AppError::Server { code: 71 }) => strings::UNSEND_TOO_OLD,
        _ => strings::UNSEND_FAILED,
    }
}

/// Sends `request`; when the daemon refuses it, a toast says `failure` of the error.
pub fn request_or_notify(
    request: Request,
    failure: fn(&RequestError) -> &'static str,
    window: &mut Window,
    cx: &mut App,
) {
    let reply = cx.global::<Daemon>().request(request);
    window
        .spawn(cx, async move |cx| {
            if let Err(error) = reply.await {
                debug!("message action failed: {error}");
                let _ = cx.update(|window, cx| {
                    window.push_notification(Notification::error(failure(&error)), cx);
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
