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
//! - **Stickers and emoji** come from the daemon (`picker`); an emoji is an atomic `$` token.
//! - **Attachments** come from the portal file picker, a drop on the timeline, or a paste;
//!   they wait in a tray and are sent with the text, each as its own message.
//! - **Replies** start from a bubble's context menu (`Store::reply`) and show a bar above the
//!   input.
//! - **Plaintext consent.** When a send of the selected chat waits for the user's answer
//!   (`SendState::AwaitingConsent`), a dialog asks once per chat (owner decision, line-api.md
//!   §4.4); the chat keeps the 「暗号化されていません」 badge afterwards.
//!
//! Drafts (text, tokens and attachments) are kept per chat while the GUI runs.

mod attach;
mod draft;
mod picker;

use std::{
    collections::{HashMap, HashSet},
    mem,
    ops::Range,
    path::PathBuf,
};

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, EntityInputHandler as _, FontWeight,
    InteractiveElement as _, IntoElement, ParentElement as _, PathPromptOptions, Pixels, Rems,
    Render, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Window, div,
    img, prelude::FluentBuilder as _, px,
};
use gpui_component::{
    Disableable as _, Icon, IconName, Selectable as _, Sizable as _, Size, WindowExt as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{
        Enter, Escape, IndentInline, InlineTokenContext, InputContent, InputEvent, InputToken,
        MoveDown, MoveUp, Textarea, TextareaState,
    },
    menu::{DropdownMenu as _, PopupMenuItem},
    notification::Notification,
    v_flex,
};
use line_core::{
    ChatId, ChatKind, ClientMsgId, EnterKey, MentionTarget, Mid, Outgoing, OutgoingContent,
    PlaintextConsent, SendState, Settings,
};
use line_ipc::{Request, RequestError, Response};
use tracing::{debug, warn};

use crate::icons::AppIcon;
use crate::system::ipc::Daemon;
use crate::system::store::{Connection, ReplyRequested, Store};
use crate::{
    strings,
    theme::{ActiveTokens as _, Tokens},
    views::format,
};

use attach::{Attachment, Pasted};
use draft::{AttachmentKind, Candidate, TokenRef};
use picker::{Panel, Picker};

/// Rows the text area starts with.
const MIN_ROWS: usize = 1;

/// Rows the text area grows to before it scrolls.
const MAX_ROWS: usize = 6;

/// Mention candidates listed at once.
const MENTION_LIMIT: usize = 8;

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

/// The open mention list.
struct MentionPick {
    /// `@query` in the text (bytes).
    range: Range<usize>,
    /// The text after the `@`.
    query: String,
    /// Highlighted row.
    selected: usize,
}

/// A pasted image that was sent; removed once its outbox entry is gone.
struct SentPaste {
    path: PathBuf,
    /// Seen in the outbox, so its disappearance means sent or discarded.
    queued: bool,
}

/// The composer at the bottom of the timeline pane.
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
    _subscriptions: [Subscription; 3],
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
            picker: Picker::default(),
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

    fn update_mention(&mut self, cx: &mut Context<Self>) {
        let group = self
            .chat
            .as_ref()
            .is_some_and(|chat| chat.kind() != ChatKind::Peer);
        let input = self.input.read(cx);
        let text = input.value();
        let range = group
            .then(|| draft::mention_query(&text, input.cursor(), input.tokens()))
            .flatten();
        self.mention = range.map(|range| {
            let selected = self
                .mention
                .as_ref()
                .filter(|m| m.range.start == range.start)
                .map_or(0, |m| m.selected);
            MentionPick {
                query: text[range.start + 1..range.end].to_owned(),
                range,
                selected,
            }
        });
    }

    /// Everyone this chat can mention, by name: everyone at once first, then members.
    fn people(&self, cx: &App) -> Vec<Candidate> {
        let store = self.store.read(cx);
        let (Some(chat), Some(entry)) = (self.chat.as_ref(), store.selected()) else {
            return Vec::new();
        };
        let me = store.me();
        let mut mids: Vec<&Mid> = self
            .members
            .get(chat)
            .map(|members| members.iter().collect())
            .unwrap_or_default();
        // Rooms and members not loaded yet: whoever wrote in the loaded history.
        if let Some(timeline) = store.timeline(chat) {
            for message in timeline.messages() {
                if !mids.contains(&&message.from) {
                    mids.push(&message.from);
                }
            }
        }
        let mut people: Vec<Candidate> = mids
            .into_iter()
            .filter(|mid| Some(*mid) != me)
            .filter_map(|mid| {
                Some(Candidate {
                    target: MentionTarget::User(mid.clone()),
                    name: store.name_of(mid, entry)?.to_owned(),
                })
            })
            .collect();
        people.sort_by(|a, b| a.name.cmp(&b.name));
        people.insert(
            0,
            Candidate {
                target: MentionTarget::All,
                name: strings::MENTION_ALL.to_owned(),
            },
        );
        people
    }

    /// The listed candidates while the mention list is open and has any.
    fn mention_candidates(&self, cx: &App) -> Option<Vec<Candidate>> {
        let mention = self.mention.as_ref()?;
        let people = self.people(cx);
        let shown: Vec<Candidate> =
            draft::filter_candidates(&people, &mention.query, MENTION_LIMIT)
                .into_iter()
                .cloned()
                .collect();
        (!shown.is_empty()).then_some(shown)
    }

    /// Replaces the `@query` with the highlighted candidate's token and a space.
    fn accept_mention(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(candidates) = self.mention_candidates(cx) else {
            return;
        };
        let Some(mention) = self.mention.take() else {
            return;
        };
        let Some(token) = candidates
            .get(mention.selected)
            .and_then(|c| draft::mention_token(&c.target, &c.name))
        else {
            return;
        };
        self.input.update(cx, |input, cx| {
            match input.replace_range_with_token(mention.range, token, window, cx) {
                Ok(()) => input.insert(" ", window, cx),
                Err(error) => debug!("mention not inserted: {error}"),
            }
            input.focus(window, cx);
        });
        self.seen = self.input.read(cx).content();
        cx.notify();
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
        self.fetch_image(picker::sticon_source(&product.product_id, sticon_id), cx);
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

    /// Adds the files among `paths` (directories are skipped) to the tray.
    pub fn attach_paths(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        if self.chat.is_none() {
            return;
        }
        for path in paths {
            if path.is_file() && !self.attachments.iter().any(|a| a.path == path) {
                self.attachments.push(Attachment::file(path));
            }
        }
        cx.notify();
    }

    /// Takes the files and images of a paste (its text is left to the input).
    fn paste(&mut self, pasted: Vec<Pasted>, window: &mut Window, cx: &mut Context<Self>) {
        for item in pasted {
            match item {
                Pasted::Files(paths) => self.attach_paths(paths, cx),
                Pasted::Image(image) => {
                    let Some(dir) = self.outgoing_dir.clone() else {
                        window.push_notification(Notification::error(strings::PASTE_FAILED), cx);
                        continue;
                    };
                    let written =
                        cx.background_spawn(async move { attach::write_pasted(&dir, &image) });
                    cx.spawn_in(window, async move |this, cx| {
                        let written = written.await;
                        let _ = this.update_in(cx, |this, window, cx| match written {
                            Ok(attachment) if this.chat.is_some() => {
                                this.attachments.push(attachment);
                                cx.notify();
                            }
                            Ok(attachment) => {
                                let _ = std::fs::remove_file(attachment.path);
                            }
                            Err(error) => {
                                warn!("pasted image not saved: {error}");
                                window.push_notification(
                                    Notification::error(strings::PASTE_FAILED),
                                    cx,
                                );
                            }
                        });
                    })
                    .detach();
                }
            }
        }
    }

    fn remove_attachment(&mut self, ix: usize, cx: &mut Context<Self>) {
        if ix < self.attachments.len() {
            let attachment = self.attachments.remove(ix);
            if attachment.pasted {
                let _ = std::fs::remove_file(attachment.path);
            }
            cx.notify();
        }
    }

    fn pick_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some(strings::FILE_PICKER_TITLE.into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let picked = paths.await;
            let _ = this.update_in(cx, |this, window, cx| match picked {
                Ok(Ok(Some(paths))) => this.attach_paths(paths, cx),
                Ok(Ok(None)) | Err(_) => {}
                Ok(Err(error)) => {
                    warn!("file picker failed: {error:#}");
                    window.push_notification(Notification::error(strings::FILE_PICKER_FAILED), cx);
                }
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

    /// Asks for the members of a group or room once per connection, and for the contacts
    /// of members the store cannot name.
    fn request_members(&mut self, chat: &ChatId, cx: &mut Context<Self>) {
        if chat.kind() == ChatKind::Peer
            || !self.online()
            || !self.members_requested.insert(chat.clone())
        {
            return;
        }
        let daemon = cx.global::<Daemon>().clone();
        let chat = chat.clone();
        cx.spawn(async move |this, cx| {
            let members: Vec<Mid> = match daemon
                .request(Request::GetChat { chat: chat.clone() })
                .await
            {
                Ok(Response::Chat(Some(found))) => found
                    .group
                    .map(|group| group.members.into_keys().collect())
                    .unwrap_or_default(),
                Ok(_) => Vec::new(),
                Err(error) => {
                    debug!("GetChat failed: {error}");
                    if matches!(error, RequestError::Disconnected) {
                        let _ = this.update(cx, |this, _| this.members_requested.remove(&chat));
                    }
                    return;
                }
            };
            let Ok(unknown) = this.update(cx, |this, cx| {
                let store = this.store.read(cx);
                let unknown: Vec<Mid> = members
                    .iter()
                    .filter(|mid| store.contact(mid).is_none() && store.me() != Some(*mid))
                    .cloned()
                    .collect();
                this.members.insert(chat.clone(), members);
                cx.notify();
                unknown
            }) else {
                return;
            };
            if unknown.is_empty() {
                return;
            }
            match daemon.request(Request::GetContacts { mids: unknown }).await {
                Ok(Response::Contacts(contacts)) => {
                    let _ = this.update(cx, |this, cx| {
                        this.store
                            .update(cx, |store, cx| store.apply_contacts(contacts, cx));
                    });
                }
                Ok(_) => warn!("the daemon answered a contacts request with another kind"),
                Err(error) => debug!("contacts request failed: {error}"),
            }
        })
        .detach();
    }

    /// Puts the plaintext question once per chat while a send of the shown chat waits for
    /// it (owner decision 2026-12-03).
    fn ask_consent(&mut self, chat: &ChatId, window: &mut Window, cx: &mut Context<Self>) {
        let waiting = self
            .store
            .read(cx)
            .outbox(chat)
            .any(|entry| entry.state == SendState::AwaitingConsent);
        if !waiting || !self.online() || !self.consent_asked.insert(chat.clone()) {
            return;
        }
        let view = cx.entity().downgrade();
        let chat = chat.clone();
        // Not while the store notifies observers: the dialog updates the window's root.
        window.defer(cx, move |window, cx| {
            window.open_alert_dialog(cx, move |alert, _, _| {
                let (granted, refused) = (view.clone(), view.clone());
                let (chat_granted, chat_refused) = (chat.clone(), chat.clone());
                alert
                    .confirm()
                    .keyboard(false)
                    .title(strings::CONSENT_TITLE)
                    .description(strings::CONSENT_BODY)
                    .ok_text(strings::CONSENT_SEND)
                    .cancel_text(strings::CONSENT_REFUSE)
                    .on_ok(move |_, window, cx| {
                        let _ = granted.update(cx, |this, cx| {
                            this.answer_consent(
                                chat_granted.clone(),
                                PlaintextConsent::Granted,
                                window,
                                cx,
                            )
                        });
                        true
                    })
                    .on_cancel(move |_, window, cx| {
                        let _ = refused.update(cx, |this, cx| {
                            this.answer_consent(
                                chat_refused.clone(),
                                PlaintextConsent::Refused,
                                window,
                                cx,
                            )
                        });
                        true
                    })
            });
        });
    }

    fn answer_consent(
        &mut self,
        chat: ChatId,
        consent: PlaintextConsent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let reply = cx.global::<Daemon>().request(Request::SetPlaintextConsent {
            chat: chat.clone(),
            consent,
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Err(error) = reply.await {
                debug!("SetPlaintextConsent failed: {error}");
                let _ = this.update_in(cx, |this, window, cx| {
                    // Ask again at the next store change.
                    this.consent_asked.remove(&chat);
                    window.push_notification(Notification::error(strings::CONSENT_FAILED), cx);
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

    fn reply_bar(&self, t: &Tokens, cx: &mut Context<Self>) -> Option<AnyElement> {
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

    fn mention_list(&self, t: &Tokens, cx: &mut Context<Self>) -> Option<AnyElement> {
        let candidates = self.mention_candidates(cx)?;
        let selected = self.mention.as_ref().map_or(0, |m| m.selected);
        Some(
            v_flex()
                .py_1()
                .rounded_lg()
                .border_1()
                .border_color(t.border)
                .bg(t.surface_raised)
                .children(candidates.into_iter().enumerate().map(|(ix, candidate)| {
                    let label = match &candidate.target {
                        MentionTarget::All => {
                            format!("{} ({})", candidate.name, draft::MENTION_ALL_TEXT)
                        }
                        MentionTarget::User(_) => candidate.name,
                    };
                    h_flex()
                        .id(("mention", ix))
                        .px_3()
                        .py_1()
                        .gap_2()
                        .text_sm()
                        .cursor_pointer()
                        .when(ix == selected, |this| this.bg(t.surface_hover))
                        .hover(|style| style.bg(t.surface_hover))
                        .child(div().text_color(t.text_muted).child("@"))
                        .child(div().truncate().child(label))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if let Some(mention) = &mut this.mention {
                                mention.selected = ix;
                            }
                            this.accept_mention(window, cx);
                        }))
                }))
                .into_any_element(),
        )
    }

    fn tray(&self, t: &Tokens, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.attachments.is_empty() {
            return None;
        }
        Some(
            h_flex()
                .flex_wrap()
                .gap_1()
                .children(self.attachments.iter().enumerate().map(|(ix, attachment)| {
                    let icon: Icon = match attachment.kind {
                        AttachmentKind::Image => Icon::new(AppIcon::Image),
                        AttachmentKind::Video | AttachmentKind::Audio | AttachmentKind::File => {
                            Icon::new(IconName::File)
                        }
                    };
                    h_flex()
                        .gap_1()
                        .pl_2()
                        .rounded_md()
                        .border_1()
                        .border_color(t.border)
                        .bg(t.surface_raised)
                        .text_xs()
                        .child(icon.xsmall().text_color(t.text_muted))
                        .child(div().max_w_48().truncate().child(attachment.name.clone()))
                        .child(
                            Button::new(("remove-attachment", ix))
                                .ghost()
                                .xsmall()
                                .icon(IconName::Close)
                                .tooltip(strings::REMOVE_ATTACHMENT)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.remove_attachment(ix, cx)
                                })),
                        )
                }))
                .into_any_element(),
        )
    }
}

/// An inline token: an emoji as its image once loaded, anything else as the kit's chip.
fn token_element(
    context: &InlineTokenContext,
    images: &HashMap<line_core::MediaSource, PathBuf>,
) -> AnyElement {
    if let Some(TokenRef::Emoji {
        product_id,
        sticon_id,
        ..
    }) = draft::parse_token(context.token().id())
        && let Some(path) = images.get(&picker::sticon_source(&product_id, &sticon_id))
    {
        return img(path.clone())
            .size(context.line_height())
            .into_any_element();
    }
    InputToken::new(context).into_any_element()
}

impl Render for ComposerView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.tokens();
        let control = input_row_height(window);
        let online = self.online();
        let can_send = online
            && (!self.input.read(cx).value().trim().is_empty() || !self.attachments.is_empty());
        let enter_key = self.enter_key(cx);
        let images = self.picker.images.clone();
        let view = cx.entity().downgrade();
        let paste_view = view.clone();
        let input = Textarea::new(&self.input)
            .disabled(!online)
            .token(move |context, _, _| token_element(context, &images))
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
        let panel_button = |id: &'static str, icon: AppIcon, tooltip: &'static str, panel| {
            Button::new(id)
                .ghost()
                .with_size(control)
                .icon(icon)
                .tooltip(tooltip)
                .disabled(!online)
                .selected(self.panel_open(panel))
                .on_click(cx.listener(move |this, _, _, cx| this.toggle_panel(panel, cx)))
        };
        let row = h_flex()
            .items_end()
            .gap(ROW_GAP)
            .child(attach_menu)
            .child(panel_button(
                "stickers",
                AppIcon::Sticker,
                strings::STICKERS,
                Panel::Stickers,
            ))
            .child(panel_button(
                "emoji",
                AppIcon::Emoji,
                strings::EMOJI,
                Panel::Emoji,
            ))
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
            .children(self.panel(&t, cx))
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
        Profile, SessionState, Snapshot, Timestamp, objects::content::utf16_to_byte,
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
