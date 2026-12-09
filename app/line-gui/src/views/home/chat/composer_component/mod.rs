//! The composer (issue #21): our own view under the timeline, around the kit's `Textarea`.
//!
//! - **Keys.** The text area grows from one to six rows. Enter sends and Shift+Enter inserts a
//!   newline; with `Settings::enter_key = Newline` Enter inserts a newline and Ctrl+Enter
//!   sends. The composer takes the kit's `Enter` action in the capture phase, so the input
//!   never inserts a newline it did not decide on (gpui-ce.md §5.4).
//! - **IME.** Nothing is sent while a composition is active (the input has marked text). On
//!   Wayland fcitx5 commits Enter as the text `"\n"` instead of a key (gpui-ce.md §4.1); a
//!   change that only inserts `"\n"` is treated like Enter.
//! - **Mentions** (groups and rooms): typing `@` lists members; the choice becomes an atomic
//!   `@name` token, sent as a `MENTION` range in UTF-16 built through `line-core`.
//! - **Stickers and emoji** come from the daemon (`picker`), in one panel with a tab for each;
//!   an emoji is an atomic `$` token.
//! - **Attachments** come from the portal file picker, a drop on the chat, or a paste;
//!   they wait in a tray and are sent with the text, each as its own message.
//! - **Replies** start from a bubble's context menu (`Store::reply`) and show a bar above the
//!   input.
//! - **Plaintext consent.** When a send of the selected chat waits for the user's answer
//!   (`SendState::AwaitingConsent`), a dialog asks once per chat (owner decision, line-api.md
//!   §4.4); the chat keeps the 「暗号化されていません」 badge afterwards.
//!
//! Drafts (text, tokens and attachments) are kept per chat while the GUI runs.

mod attach;
mod consent;
mod draft;
mod mention;
mod picker;
mod reply_bar;
mod token;
mod tray;

use std::{
    collections::{HashMap, HashSet},
    mem,
    path::PathBuf,
};

use gpui::{
    App, AppContext as _, Context, Entity, EntityInputHandler as _, InteractiveElement as _,
    IntoElement, ParentElement as _, Pixels, Rems, Render, Styled as _, Subscription, Window, div,
    px,
};
use gpui_component::{
    Disableable as _, IconName, Selectable as _, Sizable as _, Size, WindowExt as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{
        Enter, Escape, IndentInline, InputContent, InputEvent, MoveDown, MoveUp, Textarea,
        TextareaState,
    },
    menu::{DropdownMenu as _, PopupMenuItem},
    notification::Notification,
    v_flex,
};
use line_core::{ChatId, ClientMsgId, EnterKey, Mid, Outgoing, OutgoingContent, Settings};
use line_ipc::{Request, Response};
use tracing::{debug, warn};

use crate::icons::AppIcon;
use crate::system::ipc::Daemon;
use crate::system::media;
use crate::system::store::{Connection, ReplyRequested, Store};
use crate::{strings, theme::ActiveTokens as _};

use attach::Attachment;
use mention::MentionPick;
use picker::Picker;
use token::token_element;

/// Rows the text area starts with.
const MIN_ROWS: usize = 1;

/// Rows the text area grows to before it scrolls.
const MAX_ROWS: usize = 6;

/// Key context of the composer.
const COMPOSER_CONTEXT: &str = "Composer";

/// Gap between the input and the buttons beside it: half an em of the kit's medium input
/// text (`text_sm`, 0.875rem).
const ROW_GAP: Rems = Rems(0.875 / 2.);

/// Height of the one-row text area, which the buttons beside it match: the kit's medium
/// input has a 1.25rem line, `input_py` above and below, and a 1px border.
fn input_row_height(window: &Window) -> Pixels {
    Rems(1.25).to_pixels(window.rem_size()) + Size::Medium.input_py() * 2. + px(2.)
}

/// A chat's unsent input while another chat is shown.
struct Draft {
    content: InputContent,
    attachments: Vec<Attachment>,
}

/// A pasted image that was sent; removed once its outbox entry is gone.
struct SentPaste {
    path: PathBuf,
    /// Seen in the outbox, so its disappearance means sent or discarded.
    queued: bool,
}

/// The composer at the bottom of the chat pane.
pub struct ComposerView {
    store: Entity<Store>,
    input: Entity<TextareaState>,
    /// The input's content after the last change this view saw, to spot a committed `"\n"`.
    seen: InputContent,
    /// The chat whose draft is in the input.
    chat: Option<ChatId>,
    drafts: HashMap<ChatId, Draft>,
    attachments: Vec<Attachment>,
    mention: Option<MentionPick>,
    /// Group and room members, per chat.
    members: HashMap<ChatId, Vec<Mid>>,
    /// Chats whose members were asked for on this connection.
    members_requested: HashSet<ChatId>,
    picker: Picker,
    sent_pastes: HashMap<ClientMsgId, SentPaste>,
    /// Chats whose plaintext question was put on this connection.
    consent_asked: HashSet<ChatId>,
    /// Where pasted images go (`<runtime dir>/outgoing/`); `None` without a runtime dir.
    outgoing_dir: Option<PathBuf>,
    /// Pasted images left by an earlier GUI process were removed.
    orphans_removed: bool,
    connection: Connection,
    _subscriptions: [Subscription; 4],
}

impl ComposerView {
    /// A composer for the chat selected in `store`.
    pub fn new(store: Entity<Store>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self::with_outgoing_dir(store, attach::outgoing_dir(), window, cx)
    }

    /// [`new`](Self::new) with pasted images going to `outgoing_dir`.
    fn with_outgoing_dir(
        store: Entity<Store>,
        outgoing_dir: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(MIN_ROWS, MAX_ROWS)
                .placeholder(strings::COMPOSER_PLACEHOLDER)
        });
        let _subscriptions = [
            cx.observe_in(&store, window, |this, _, window, cx| {
                this.store_changed(window, cx)
            }),
            cx.subscribe_in(
                &store,
                window,
                |this, _, event: &ReplyRequested, window, cx| {
                    if this.chat.as_ref() == Some(&event.chat) {
                        this.focus(window, cx);
                    }
                },
            ),
            cx.subscribe_in(&input, window, |this, _, event: &InputEvent, window, cx| {
                if let InputEvent::Change = event {
                    this.input_changed(window, cx);
                }
            }),
            cx.observe(&media::files(cx), |_, _, cx| cx.notify()),
        ];
        let mut this = Self {
            store,
            input,
            seen: InputContent::new(""),
            chat: None,
            drafts: HashMap::new(),
            attachments: Vec::new(),
            mention: None,
            members: HashMap::new(),
            members_requested: HashSet::new(),
            picker: Picker::new(cx.entity().downgrade()),
            sent_pastes: HashMap::new(),
            consent_asked: HashSet::new(),
            outgoing_dir,
            orphans_removed: false,
            connection: Connection::default(),
            _subscriptions,
        };
        this.store_changed(window, cx);
        this
    }

    /// Moves the keyboard focus into the text area.
    pub fn focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |input, cx| input.focus(window, cx));
    }

    fn online(&self) -> bool {
        self.connection == Connection::Online
    }

    fn enter_key(&self, cx: &App) -> EnterKey {
        self.store.read(cx).settings().enter_key
    }

    fn composing(&self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.input.update(cx, |input, cx| {
            input.marked_text_range(window, cx).is_some()
        })
    }

    fn store_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let connection = self.store.read(cx).connection();
        if connection != self.connection {
            self.connection = connection;
            if connection == Connection::Online {
                self.members_requested.clear();
                self.consent_asked.clear();
                self.picker.reconnected();
            }
        }
        let selected = self
            .store
            .read(cx)
            .selected()
            .map(|entry| entry.chat.clone());
        if selected != self.chat {
            self.switch_chat(selected, window, cx);
        }
        // Drafts and members belong to the session that ended.
        if self.store.read(cx).daemon().is_some() && !self.store.read(cx).logged_in() {
            self.forget_session();
        }
        if let Some(chat) = self.chat.clone() {
            self.request_members(&chat, cx);
            self.ask_consent(&chat, window, cx);
        }
        self.clean_pastes(cx);
        cx.notify();
    }

    /// Drops the drafts (and their pasted images) and the member lists of a session.
    fn forget_session(&mut self) {
        for draft in mem::take(&mut self.drafts).into_values() {
            for attachment in draft.attachments.into_iter().filter(|a| a.pasted) {
                let _ = std::fs::remove_file(attachment.path);
            }
        }
        self.members.clear();
    }

    /// Keeps the shown chat's input as its draft and shows `chat`'s.
    fn switch_chat(&mut self, chat: Option<ChatId>, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(old) = self.chat.take() {
            let content = self.input.read(cx).content();
            let attachments = mem::take(&mut self.attachments);
            if content.text().is_empty() && attachments.is_empty() {
                self.drafts.remove(&old);
            } else {
                self.drafts.insert(
                    old,
                    Draft {
                        content,
                        attachments,
                    },
                );
            }
        }
        let draft = chat.as_ref().and_then(|chat| self.drafts.remove(chat));
        let (content, attachments) = draft.map_or_else(
            || (InputContent::new(""), Vec::new()),
            |draft| (draft.content, draft.attachments),
        );
        let end = content.text().len();
        self.input.update(cx, |input, cx| {
            input.set_value(content.clone(), window, cx);
            input.set_selected_range(end..end, cx);
        });
        self.seen = content;
        self.attachments = attachments;
        self.mention = None;
        self.chat = chat;
    }

    /// Reacts to an edit: a committed `"\n"` is Enter; otherwise the mention list follows
    /// the caret.
    fn input_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let content = self.input.read(cx).content();
        if let Some(at) = draft::inserted_newline(self.seen.text(), content.text())
            && !self.composing(window, cx)
        {
            if self.mention_candidates(cx).is_some() {
                self.remove_newline(at, window, cx);
                self.accept_mention(window, cx);
                return;
            }
            if draft::enter_sends(self.enter_key(cx), false, false) {
                self.remove_newline(at, window, cx);
                self.send(window, cx);
                return;
            }
        }
        self.seen = content;
        self.update_mention(cx);
        cx.notify();
    }

    /// Takes back the `"\n"` the input method committed at byte `at`.
    fn remove_newline(&mut self, at: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |input, cx| {
            let start = input.value()[..at].encode_utf16().count();
            input.replace_text_in_range(Some(start..start + 1), "", window, cx);
        });
        self.seen = self.input.read(cx).content();
    }

    /// The kit's Enter, in the capture phase: the input never handles it.
    fn on_enter(&mut self, action: &Enter, window: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        // The input method owns Enter while it composes.
        if self.composing(window, cx) {
            return;
        }
        if !action.shift && self.mention_candidates(cx).is_some() {
            self.accept_mention(window, cx);
        } else if draft::enter_sends(self.enter_key(cx), action.shift, action.secondary) {
            self.send(window, cx);
        } else {
            self.input.update(cx, |input, cx| {
                input.replace_text_in_range(None, "\n", window, cx);
            });
            self.seen = self.input.read(cx).content();
            self.mention = None;
        }
    }

    fn on_move(&mut self, delta: isize, cx: &mut Context<Self>) {
        let Some(count) = self.mention_candidates(cx).map(|c| c.len()) else {
            return;
        };
        cx.stop_propagation();
        if let Some(mention) = &mut self.mention {
            mention.selected = mention
                .selected
                .saturating_add_signed(delta)
                .min(count.saturating_sub(1));
        }
        cx.notify();
    }

    fn on_escape(&mut self, cx: &mut Context<Self>) {
        if self.mention.take().is_some() || self.close_panel(cx) {
            cx.stop_propagation();
            cx.notify();
        } else if let Some(chat) = &self.chat
            && self.store.read(cx).reply_target(chat).is_some()
        {
            cx.stop_propagation();
            let chat = chat.clone();
            self.store
                .update(cx, |store, cx| store.cancel_reply(&chat, cx));
        }
    }

    /// Puts emoji `sticon_id` of emoji product `package` at the caret.
    fn insert_emoji(
        &mut self,
        package: usize,
        sticon_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(product) = self
            .picker
            .catalog()
            .and_then(|catalog| catalog.emojis.get(package))
        else {
            return;
        };
        let token = draft::emoji_token(product, sticon_id, strings::EMOJI);
        self.input.update(cx, |input, cx| {
            if let Err(error) = input.replace_with_token(token, window, cx) {
                debug!("emoji not inserted: {error}");
            }
            input.focus(window, cx);
        });
        self.seen = self.input.read(cx).content();
        cx.notify();
    }

    /// Sends the text and the attachments, each as its own message, in this order.
    fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(chat) = self.chat.clone().filter(|_| self.online()) else {
            return;
        };
        if self.composing(window, cx) {
            return;
        }
        let content = self.input.read(cx).content();
        let text = draft::outgoing_text(&content);
        if text.is_none() && self.attachments.is_empty() {
            return;
        }
        let mut reply_to = self.store.read(cx).reply_target(&chat);
        let restore = text.is_some().then(|| content.clone());
        let mut batch: Vec<(ClientMsgId, OutgoingContent)> = text
            .map(|text| (ClientMsgId::new_random(), text))
            .into_iter()
            .collect();
        for attachment in mem::take(&mut self.attachments) {
            let id = ClientMsgId::new_random();
            if attachment.pasted {
                self.sent_pastes.insert(
                    id,
                    SentPaste {
                        path: attachment.path.clone(),
                        queued: false,
                    },
                );
            }
            batch.push((id, attachment.kind.content(attachment.path)));
        }
        let batch: Vec<Outgoing> = batch
            .into_iter()
            .map(|(client_msg_id, content)| Outgoing {
                client_msg_id,
                chat: chat.clone(),
                content,
                // A reply is the first message.
                reply_to: reply_to.take(),
            })
            .collect();
        self.input
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.seen = InputContent::new("");
        self.mention = None;
        self.store
            .update(cx, |store, cx| store.cancel_reply(&chat, cx));
        self.dispatch(chat, batch, restore, window, cx);
        cx.notify();
    }

    /// Sends a sticker of sticker package `package` at once.
    fn send_sticker(
        &mut self,
        package: usize,
        sticker_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(chat) = self.chat.clone().filter(|_| self.online()) else {
            return;
        };
        let Some(sticker) = self
            .picker
            .catalog()
            .and_then(|catalog| catalog.stickers.get(package))
            .map(|package| package.sticker(sticker_id))
        else {
            return;
        };
        let reply_to = self.store.read(cx).reply_target(&chat);
        let outgoing = Outgoing {
            client_msg_id: ClientMsgId::new_random(),
            chat: chat.clone(),
            content: OutgoingContent::Sticker(sticker),
            reply_to,
        };
        self.store
            .update(cx, |store, cx| store.cancel_reply(&chat, cx));
        self.dispatch(chat, vec![outgoing], None, window, cx);
    }

    /// Queues `batch` one request after the other (the daemon serves the requests of a
    /// connection concurrently, so they must not overlap to keep their order). On a failure
    /// the rest is dropped, the user is told, and `restore` goes back into an empty input.
    fn dispatch(
        &mut self,
        chat: ChatId,
        batch: Vec<Outgoing>,
        restore: Option<InputContent>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let daemon = cx.global::<Daemon>().clone();
        cx.spawn_in(window, async move |this, cx| {
            let mut failed = Vec::new();
            let mut sent_any = false;
            for outgoing in batch {
                let id = outgoing.client_msg_id;
                if !failed.is_empty() {
                    failed.push(id);
                    continue;
                }
                match daemon.request(Request::Send(outgoing)).await {
                    Ok(Response::Done) => sent_any = true,
                    Ok(_) => {
                        warn!("the daemon answered Send with another kind");
                        failed.push(id);
                    }
                    Err(error) => {
                        debug!("Send failed: {error}");
                        failed.push(id);
                    }
                }
            }
            if failed.is_empty() {
                return;
            }
            let _ = this.update_in(cx, |this, window, cx| {
                for id in &failed {
                    if let Some(paste) = this.sent_pastes.remove(id) {
                        let _ = std::fs::remove_file(paste.path);
                    }
                }
                if !sent_any
                    && let Some(content) = restore
                    && this.chat.as_ref() == Some(&chat)
                    && this.input.read(cx).value().is_empty()
                {
                    this.input
                        .update(cx, |input, cx| input.set_value(content.clone(), window, cx));
                    this.seen = content;
                }
                window.push_notification(Notification::error(strings::SEND_FAILED), cx);
            });
        })
        .detach();
    }

    fn set_enter_key(&mut self, enter_key: EnterKey, window: &mut Window, cx: &mut Context<Self>) {
        let settings = Settings {
            enter_key,
            ..self.store.read(cx).settings().clone()
        };
        let reply = cx
            .global::<Daemon>()
            .request(Request::SetSettings(settings));
        cx.spawn_in(window, async move |_, cx| {
            if let Err(error) = reply.await {
                debug!("SetSettings failed: {error}");
                let _ = cx.update(|window, cx| {
                    window.push_notification(Notification::error(strings::SETTINGS_FAILED), cx);
                });
            }
        })
        .detach();
    }

    /// Removes sent pasted images once their outbox entry is gone, and once per process the
    /// ones an earlier GUI left behind.
    fn clean_pastes(&mut self, cx: &mut Context<Self>) {
        let store = self.store.read(cx);
        let queued: HashSet<ClientMsgId> = store
            .outbox_entries()
            .iter()
            .map(|entry| entry.outgoing.client_msg_id)
            .collect();
        let mut done = Vec::new();
        self.sent_pastes.retain(|id, paste| {
            if queued.contains(id) {
                paste.queued = true;
                true
            } else if paste.queued {
                done.push(mem::take(&mut paste.path));
                false
            } else {
                true
            }
        });
        if !self.orphans_removed && self.online() && store.logged_in() {
            self.orphans_removed = true;
            if let Some(dir) = self.outgoing_dir.clone() {
                let keep: HashSet<PathBuf> = store
                    .outbox_entries()
                    .iter()
                    .filter_map(|entry| match &entry.outgoing.content {
                        OutgoingContent::Image { path }
                        | OutgoingContent::Video { path }
                        | OutgoingContent::Audio { path }
                        | OutgoingContent::File { path } => Some(path.clone()),
                        _ => None,
                    })
                    .collect();
                cx.background_spawn(async move { attach::remove_orphans(&dir, &keep) })
                    .detach();
            }
        }
        if !done.is_empty() {
            cx.background_spawn(async move {
                for path in done {
                    let _ = std::fs::remove_file(path);
                }
            })
            .detach();
        }
    }
}

impl Render for ComposerView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.tokens();
        let control = input_row_height(window);
        let online = self.online();
        let can_send = online
            && (!self.input.read(cx).value().trim().is_empty() || !self.attachments.is_empty());
        let enter_key = self.enter_key(cx);
        let view = cx.entity().downgrade();
        let paste_view = view.clone();
        let input = Textarea::new(&self.input)
            .disabled(!online)
            .token(|context, _, cx| token_element(context, cx))
            .on_paste(move |item, window, cx| {
                let pasted = attach::pasted(item);
                if pasted.is_empty() {
                    return false;
                }
                paste_view
                    .update(cx, |this, cx| this.paste(pasted, window, cx))
                    .is_ok()
            });
        let attach_menu = Button::new("attach")
            .ghost()
            .with_size(control)
            .icon(AppIcon::Attachment)
            .tooltip(strings::ATTACH)
            .disabled(!online)
            .dropdown_menu(move |menu, _, _| {
                let (pick, toggle) = (view.clone(), view.clone());
                menu.item(
                    PopupMenuItem::new(strings::ATTACH_FILE)
                        .icon(IconName::File)
                        .on_click(move |_, window, cx| {
                            let _ = pick.update(cx, |this, cx| this.pick_files(window, cx));
                        }),
                )
                .separator()
                .item(
                    PopupMenuItem::new(strings::ENTER_SENDS)
                        .checked(enter_key == EnterKey::Send)
                        .on_click(move |_, window, cx| {
                            let next = match enter_key {
                                EnterKey::Send => EnterKey::Newline,
                                EnterKey::Newline => EnterKey::Send,
                            };
                            let _ =
                                toggle.update(cx, |this, cx| this.set_enter_key(next, window, cx));
                        }),
                )
            });
        let row = h_flex()
            .items_end()
            .gap(ROW_GAP)
            .child(attach_menu)
            .child(
                Button::new("picker")
                    .ghost()
                    .with_size(control)
                    .icon(AppIcon::Emoji)
                    .tooltip(strings::PICKER)
                    .disabled(!online)
                    .selected(self.picker.open)
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_panel(cx))),
            )
            .child(div().flex_1().min_w_0().child(input))
            .child(
                Button::new("send")
                    .primary()
                    .with_size(control)
                    .icon(AppIcon::Send)
                    .tooltip(strings::SEND)
                    .disabled(!can_send)
                    .on_click(cx.listener(|this, _, window, cx| this.send(window, cx))),
            );
        v_flex()
            .id("composer")
            .key_context(COMPOSER_CONTEXT)
            .capture_action(cx.listener(Self::on_enter))
            .capture_action(cx.listener(|this, _: &MoveUp, _, cx| this.on_move(-1, cx)))
            .capture_action(cx.listener(|this, _: &MoveDown, _, cx| this.on_move(1, cx)))
            .capture_action(cx.listener(|this, _: &IndentInline, window, cx| {
                if this.mention_candidates(cx).is_some() {
                    cx.stop_propagation();
                    this.accept_mention(window, cx);
                }
            }))
            .capture_action(cx.listener(|this, _: &Escape, _, cx| this.on_escape(cx)))
            .gap_2()
            .px_3()
            .py_2()
            .bg(t.surface)
            .border_t_1()
            .border_color(t.border)
            .children(self.reply_bar(&t, cx))
            .children(self.mention_list(&t, cx))
            .children(self.panel(&t, window, cx))
            .children(self.tray(&t, cx))
            .child(row)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use gpui::{TestAppContext, VisualTestContext};
    use line_core::{
        Chat, ChatEncryption, ChatListEntry, Contact, ContactStatus, DaemonState, GroupExtra,
        MentionTarget, Profile, SessionState, Snapshot, Timestamp, objects::content::utf16_to_byte,
    };
    use tokio::sync::mpsc::UnboundedReceiver;

    use super::*;
    use crate::system::ipc::DaemonCommand;
    use crate::system::store::StoreEvent;
    use crate::theme;

    fn mid(n: u8) -> Mid {
        Mid::parse(&format!("u{n:032x}")).unwrap()
    }

    fn group() -> ChatId {
        ChatId::parse(&format!("c{:032x}", 1)).unwrap()
    }

    /// A logged-in store showing one sealed group, and a composer on it in a test window.
    fn setup(
        cx: &mut TestAppContext,
    ) -> (
        Entity<ComposerView>,
        &mut VisualTestContext,
        UnboundedReceiver<DaemonCommand>,
        tempfile::TempDir,
    ) {
        let (daemon, requests) = Daemon::fake();
        cx.update(|cx| {
            theme::init_for_tests(cx);
            cx.set_global(daemon);
        });
        let store = cx.new(|_| Store::default());
        cx.update(|cx| media::init(&store, cx));
        let dir = tempfile::tempdir().unwrap();
        let outgoing = dir.path().join("outgoing");
        let (composer, cx) = cx.add_window_view(|window, cx| {
            ComposerView::with_outgoing_dir(store.clone(), Some(outgoing), window, cx)
        });
        store.update(cx, |store, cx| {
            let mut snapshot = Snapshot {
                chats: vec![ChatListEntry {
                    chat: group(),
                    name: "グループ".into(),
                    has_picture: false,
                    last_message: None,
                    unread: 0,
                    encryption: ChatEncryption::Sealed,
                    muted: false,
                    favorite: false,
                    last_activity: Timestamp::from_millis(1),
                }],
                ..Snapshot::default()
            };
            snapshot.state = DaemonState {
                session: SessionState::LoggedIn {
                    me: Profile {
                        mid: mid(9),
                        display_name: "自分".into(),
                        status_message: None,
                        picture_path: None,
                    },
                },
                ..DaemonState::default()
            };
            store.apply_batch(
                [
                    StoreEvent::Connection(Connection::Online),
                    StoreEvent::Snapshot(Box::new(snapshot)),
                ],
                cx,
            );
            store.select(group(), cx);
        });
        composer.update_in(cx, |this, window, cx| this.focus(window, cx));
        cx.run_until_parked();
        (composer, cx, requests, dir)
    }

    /// Answers the member lookups the way a daemon would (one member, 「たろう」) and returns
    /// the next send, or `None` when nothing else was asked.
    fn next_send(
        requests: &mut UnboundedReceiver<DaemonCommand>,
        cx: &mut VisualTestContext,
    ) -> Option<Outgoing> {
        loop {
            let (request, reply) = requests.try_recv().ok()?.into_parts();
            let response = match request {
                Request::Send(outgoing) => {
                    let _ = reply.send(Ok(Response::Done));
                    cx.run_until_parked();
                    return Some(outgoing);
                }
                Request::GetChat { chat } => Response::Chat(Some(Chat {
                    id: chat,
                    name: "グループ".into(),
                    picture_path: None,
                    created_at: None,
                    notifications_disabled: false,
                    favorite_at: None,
                    group: Some(GroupExtra {
                        members: BTreeMap::from([
                            (mid(1), Timestamp::from_millis(1)),
                            (mid(9), Timestamp::from_millis(1)),
                        ]),
                        ..GroupExtra::default()
                    }),
                })),
                Request::GetContacts { mids } => Response::Contacts(
                    mids.into_iter()
                        .map(|mid| Contact {
                            mid,
                            display_name: "たろう".into(),
                            display_name_override: None,
                            status_message: None,
                            picture_path: None,
                            status: ContactStatus::Friend,
                            relation: None,
                            favorite: false,
                        })
                        .collect(),
                ),
                other => panic!("unexpected request {other:?}"),
            };
            let _ = reply.send(Ok(response));
            cx.run_until_parked();
        }
    }

    fn text_of(outgoing: &Outgoing) -> &str {
        match &outgoing.content {
            OutgoingContent::Text { text, .. } => text.expose(),
            other => panic!("not a text: {other:?}"),
        }
    }

    fn ime(
        composer: &Entity<ComposerView>,
        cx: &mut VisualTestContext,
        edit: impl FnOnce(&mut TextareaState, &mut Window, &mut Context<TextareaState>),
    ) {
        composer.update_in(cx, |this, window, cx| {
            this.input.update(cx, |input, cx| edit(input, window, cx))
        });
        cx.run_until_parked();
    }

    /// Issue #21 acceptance, simulated through the input-method entry points: Enter during a
    /// composition sends nothing; the `"\n"` fcitx5 commits for Enter sends exactly the
    /// committed text; Shift+Enter inserts a newline and Enter sends both lines.
    #[gpui::test]
    fn sends_exactly_the_committed_text(cx: &mut TestAppContext) {
        let (composer, cx, mut requests, _dir) = setup(cx);
        assert_eq!(next_send(&mut requests, cx), None);

        ime(&composer, cx, |input, window, cx| {
            input.replace_and_mark_text_in_range(None, "にほんご", None, window, cx)
        });
        cx.simulate_keystrokes("enter");
        assert_eq!(next_send(&mut requests, cx), None, "composing");
        ime(&composer, cx, |input, window, cx| {
            input.replace_text_in_range(None, "日本語", window, cx)
        });
        assert_eq!(next_send(&mut requests, cx), None, "a commit is not a send");
        ime(&composer, cx, |input, window, cx| {
            input.replace_text_in_range(None, "\n", window, cx)
        });
        let sent = next_send(&mut requests, cx).expect("the committed newline sends");
        assert_eq!(text_of(&sent), "日本語");
        assert_eq!(sent.chat, group());
        composer.read_with(cx, |this, cx| assert_eq!(this.input.read(cx).value(), ""));

        cx.simulate_input("a");
        cx.simulate_keystrokes("shift-enter");
        cx.simulate_input("b");
        assert_eq!(next_send(&mut requests, cx), None);
        cx.simulate_keystrokes("enter");
        let sent = next_send(&mut requests, cx).expect("Enter sends");
        assert_eq!(text_of(&sent), "a\nb");
    }

    /// Typing `@` in a group lists its members; Enter takes the highlighted one as a token,
    /// sent as a mention whose UTF-16 range covers `@たろう`.
    #[gpui::test]
    fn mentions_a_member_from_the_list(cx: &mut TestAppContext) {
        let (_composer, cx, mut requests, _dir) = setup(cx);
        assert_eq!(next_send(&mut requests, cx), None);
        cx.simulate_input("😀@た");
        // The first row is everyone at once; the query narrows it to the member.
        cx.simulate_keystrokes("enter");
        cx.simulate_input("さん");
        cx.simulate_keystrokes("enter");
        let sent = next_send(&mut requests, cx).expect("a send");
        let OutgoingContent::Text { text, mentions, .. } = &sent.content else {
            panic!("not a text");
        };
        let text = text.expose();
        assert_eq!(text, "😀@たろう さん");
        assert_eq!(mentions.len(), 1);
        assert_eq!(mentions[0].target, MentionTarget::User(mid(1)));
        assert_eq!((mentions[0].start, mentions[0].end), (2, 6));
        let range = utf16_to_byte(text, mentions[0].start).unwrap()
            ..utf16_to_byte(text, mentions[0].end).unwrap();
        assert_eq!(&text[range], "@たろう");
    }
}
