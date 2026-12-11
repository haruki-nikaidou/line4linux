//! The rows of a timeline, built from the store without touching gpui: one row per message
//! or local notice, oldest first, each carrying its date header and everything its bubble
//! shows. Keeping date headers and sender names inside the rows (not as rows of their own)
//! makes loading an older page a pure insertion at the top, so `ListState::splice` keeps the
//! visible content in place (gpui-ce.md §5.3).

use std::{fmt, ops::Range, path::Path};

use chrono::NaiveDate;
use gpui::SharedString;
use line_core::{
    ChatKind, ChatListEntry, ClientMsgId, ContentType, DecryptFailure, E2eeState, MediaRequest,
    MediaSource, MediaVariant, MembershipChange, Mention, MentionTarget, Message, MessageId, Mid,
    OutboxEntry, OutgoingContent, PredefinedReaction, ReactionKind, RelationType, SendFailure,
    SendState, Sticker, Sticon,
};

use crate::icons::AppIcon;
use crate::system::store::{Notice, NoticeKind, Store};
use crate::{format, strings};

use super::rich::{self, RichPart};
use super::text::{self, Span};

/// What identifies a row across rebuilds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RowKey {
    /// A message.
    Message(MessageId),
    /// A local notice.
    Notice(u64),
    /// One of our messages that is not sent yet (or failed).
    Outbox(ClientMsgId),
}

/// One timeline row.
/// `Debug` shows the key only: rows carry message bodies and names (hard rule 4).
#[derive(Clone, PartialEq)]
pub struct Row {
    /// Identity across rebuilds.
    pub key: RowKey,
    /// Date header above the row (first row of a day).
    pub date: Option<SharedString>,
    /// What the row shows.
    pub kind: RowKind,
}

/// The shapes of rows.
#[derive(Clone, PartialEq)]
pub enum RowKind {
    /// A message bubble.
    Message(Box<MessageRow>),
    /// A centred line: system messages, missed calls, key changes, membership.
    System {
        /// Leading icon.
        icon: Option<AppIcon>,
        /// The line.
        text: SharedString,
        /// A second, smaller line.
        detail: Option<SharedString>,
    },
    /// Our message in the outbox, below every message.
    Outgoing(Box<OutgoingRow>),
}

/// One of our messages the daemon has not sent yet, or that failed.
#[derive(Clone, PartialEq)]
pub struct OutgoingRow {
    /// The outbox entry.
    pub client_msg_id: ClientMsgId,
    /// When it was queued.
    pub time: SharedString,
    /// The bubble's content.
    pub content: Content,
    /// The quoted message of a reply.
    pub reply: Option<Quote>,
    /// Where it is.
    pub status: OutboxStatus,
}

/// Where an outgoing message is, as the row says it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OutboxStatus {
    /// Waiting in the queue.
    Queued,
    /// Being sent.
    Sending,
    /// Waiting for the plaintext answer.
    AwaitingConsent,
    /// Failed, with why; resent by hand only.
    Failed(SharedString),
}

/// A message bubble.
#[derive(Clone, PartialEq)]
pub struct MessageRow {
    /// The message.
    pub id: MessageId,
    /// Sent by us (right-aligned).
    pub own: bool,
    /// Someone else's message in a group or room: the bubble leaves room for avatars.
    pub in_group: bool,
    /// Sender name and mid above the first bubble of a run in groups.
    pub sender: Option<(Mid, SharedString)>,
    /// `午後 9:18`.
    pub time: SharedString,
    /// 「既読」 or 「既読 3」 under our messages.
    pub read: Option<SharedString>,
    /// The bubble's content.
    pub content: Content,
    /// The quoted message of a reply.
    pub reply: Option<Quote>,
    /// Reactions, one chip per kind.
    pub reactions: Vec<ReactionChip>,
    /// Our own predefined reaction, which choosing again removes.
    pub my_reaction: Option<PredefinedReaction>,
    /// A call record: no action bar, reply, reaction or unsend.
    pub call: bool,
    /// Edited after sending.
    pub edited: bool,
    /// Unsent by its sender (送信取消); the original stays visible, marked.
    pub unsent: bool,
}

/// What a bubble shows.
#[derive(Clone, PartialEq)]
pub enum Content {
    /// Text with its links and mentions (byte ranges, disjoint, sorted) and its inline LINE
    /// emoji (byte ranges of their placeholders, disjoint, sorted, each with its image).
    Text {
        /// The text.
        text: SharedString,
        /// Styled ranges.
        spans: Vec<(Range<usize>, Span)>,
        /// Inline LINE emoji.
        emoji: Vec<(Range<usize>, MediaSource)>,
    },
    /// A sticker, shown without a bubble.
    Sticker {
        /// Its image.
        source: MediaSource,
        /// Its alt text, shown when the image is missing.
        alt: SharedString,
    },
    /// A photo, video, voice message or file of a message.
    Media(Media),
    /// A kind shown as a label: calls, locations, contacts, and the outbox's local files.
    Label {
        /// Leading icon.
        icon: Option<AppIcon>,
        /// The label.
        text: SharedString,
    },
    /// A sealed message that could not be opened, with the reason (e2ee.md §16 D3).
    Undecryptable(SharedString),
    /// A Flex, rich or HTML message drawn from its parsed content (webview.md §1.4), with
    /// its flattened text for 「コピー」 and its links for the menu.
    Rich {
        /// What the bubble draws.
        parts: Vec<RichPart>,
        /// The flattened text.
        text: SharedString,
        /// The distinct `https://` links, in order.
        links: Vec<SharedString>,
    },
    /// A kind this client cannot show (gpui-ce.md §8.3), or a Flex, rich or HTML message
    /// with neither parsed content nor alternative text: 「LINEアプリで確認してください」 under
    /// its `ALT_TEXT` when it has one.
    Unsupported {
        /// `ALT_TEXT`.
        alt: Option<SharedString>,
    },
}

/// The kinds of [`Media`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaKind {
    /// A photo: its thumbnail, the original in the viewer.
    Image,
    /// A video: its thumbnail and duration; played by the system application.
    Video,
    /// A voice message or other audio; played by the system application.
    Audio,
    /// Any other file; opened by the system application.
    File,
}

/// A message's attachment: what its bubble shows and where its file comes from.
#[derive(Clone, PartialEq, Eq)]
pub struct Media {
    /// The message.
    pub message: MessageId,
    /// What it is.
    pub kind: MediaKind,
    /// `FILE_NAME`.
    pub name: Option<SharedString>,
    /// `2:05`.
    pub duration: Option<SharedString>,
    /// `3.4 MB`.
    pub size: Option<SharedString>,
}

impl Media {
    /// The request for the file or its thumbnail.
    pub fn request(&self, variant: MediaVariant) -> MediaRequest {
        MediaRequest {
            source: MediaSource::Message(self.message),
            variant,
        }
    }

    /// The name the save dialog suggests: the file's own name, else the kind and the message
    /// id with the extension of the cached file `path`.
    pub fn save_name(&self, path: &Path) -> String {
        if let Some(name) = &self.name {
            return name.to_string();
        }
        let label = match self.kind {
            MediaKind::Image => strings::PREVIEW_IMAGE,
            MediaKind::Video => strings::PREVIEW_VIDEO,
            MediaKind::Audio => strings::PREVIEW_AUDIO,
            MediaKind::File => strings::PREVIEW_FILE,
        };
        match path.extension() {
            Some(ext) => format!("{label}_{}.{}", self.message, ext.to_string_lossy()),
            None => format!("{label}_{}", self.message),
        }
    }
}

impl fmt::Debug for Media {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Media")
            .field("message", &self.message)
            .field("kind", &self.kind)
            .finish_non_exhaustive()
    }
}

impl Content {
    /// The text the 「コピー」 action copies.
    pub fn copy_text(&self) -> Option<&str> {
        match self {
            Content::Text { text, .. } | Content::Rich { text, .. } => Some(text),
            Content::Unsupported { alt } => alt.as_deref(),
            _ => None,
        }
    }

    /// The links of a text or rich message, in order.
    pub fn links(&self) -> Vec<SharedString> {
        match self {
            Content::Text { text, spans, .. } => spans
                .iter()
                .filter(|(_, span)| *span == Span::Link)
                .map(|(range, _)| SharedString::from(text[range.clone()].to_owned()))
                .collect(),
            Content::Rich { links, .. } => links.clone(),
            _ => Vec::new(),
        }
    }

    /// Shown on its own, without the bubble's background: stickers, photos and videos.
    pub fn bare(&self) -> bool {
        match self {
            Content::Sticker { .. } => true,
            Content::Media(media) => matches!(media.kind, MediaKind::Image | MediaKind::Video),
            _ => false,
        }
    }
}

impl fmt::Debug for Content {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Content::Text { spans, emoji, .. } => write!(
                f,
                "Text(<redacted>, {} spans, {} emoji)",
                spans.len(),
                emoji.len()
            ),
            Content::Sticker { .. } => f.write_str("Sticker(<redacted>)"),
            Content::Media(media) => media.fmt(f),
            Content::Label { icon, .. } => write!(f, "Label({icon:?}, <redacted>)"),
            // The reason is one of our own strings.
            Content::Undecryptable(reason) => write!(f, "Undecryptable({reason:?})"),
            Content::Rich { parts, links, .. } => {
                write!(f, "Rich({parts:?}, {} links)", links.len())
            }
            Content::Unsupported { alt } => {
                write!(f, "Unsupported(alt: {})", alt.is_some())
            }
        }
    }
}

impl fmt::Debug for Row {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Row")
            .field("key", &self.key)
            .finish_non_exhaustive()
    }
}

/// The quote above a reply.
#[derive(Clone, PartialEq, Eq)]
pub struct Quote {
    /// Who wrote the quoted message, when it is loaded.
    pub sender: Option<SharedString>,
    /// One line of it.
    pub body: SharedString,
}

impl fmt::Debug for Quote {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Quote(<redacted>)")
    }
}

/// The predefined reactions a user can choose, in the order the picker shows them: the five
/// the official phone app offers (`OMG` is only shown when it arrives; line-api.md §9).
pub const REACTIONS: [PredefinedReaction; 5] = [
    PredefinedReaction::Nice,
    PredefinedReaction::Love,
    PredefinedReaction::Fun,
    PredefinedReaction::Amazing,
    PredefinedReaction::Sad,
];

/// One reaction kind on a message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReactionChip {
    /// The emoji.
    pub emoji: &'static str,
    /// How many reacted with it.
    pub count: usize,
    /// One of them is us.
    pub mine: bool,
}

/// Messages and notices of `entry`'s loaded timeline as rows, oldest first, with date
/// headers relative to `today`. Empty when the history is not loaded.
pub fn build(store: &Store, entry: &ChatListEntry, today: NaiveDate) -> Vec<Row> {
    let Some(timeline) = store.timeline(&entry.chat) else {
        return Vec::new();
    };
    let group = entry.chat.kind() != ChatKind::Peer;
    let notices = store.notices(&entry.chat);
    let (mut messages, mut notices) = (
        timeline.messages().iter().peekable(),
        notices.iter().peekable(),
    );
    let mut rows = Vec::with_capacity(timeline.messages().len() + notices.len());
    let mut last_day = None;
    // The sender of the previous row when it was a message bubble, to group runs.
    let mut previous_sender: Option<&Mid> = None;
    loop {
        let take_message = match (messages.peek(), notices.peek()) {
            (Some(message), Some(notice)) => message.created_at <= notice.at,
            (Some(_), None) => true,
            (None, Some(_)) => false,
            (None, None) => break,
        };
        let at = if take_message {
            messages.peek().map(|m| m.created_at)
        } else {
            notices.peek().map(|n| n.at)
        };
        let day = at.and_then(format::day);
        let date = (day != last_day)
            .then(|| day.map(|day| SharedString::from(format::date_separator(day, today))))
            .flatten();
        if day != last_day {
            previous_sender = None;
        }
        last_day = day;
        let (key, kind) = if take_message {
            let message = messages.next().expect("peeked");
            let kind = message_row(
                store,
                entry,
                timeline.messages(),
                message,
                group,
                previous_sender,
            );
            previous_sender = match &kind {
                RowKind::Message(_) => Some(&message.from),
                RowKind::System { .. } | RowKind::Outgoing(_) => None,
            };
            (RowKey::Message(message.id), kind)
        } else {
            let notice = notices.next().expect("peeked");
            previous_sender = None;
            (RowKey::Notice(notice.id), notice_row(store, entry, notice))
        };
        rows.push(Row { key, date, kind });
    }
    let me = store.me();
    for entry_out in store.outbox(&entry.chat) {
        let Some((row, at)) = outgoing_row(store, entry, timeline.messages(), entry_out, me) else {
            continue;
        };
        let day = format::day(at);
        let date = (day != last_day)
            .then(|| day.map(|day| SharedString::from(format::date_separator(day, today))))
            .flatten();
        last_day = day;
        rows.push(Row {
            key: RowKey::Outbox(row.client_msg_id),
            date,
            kind: RowKind::Outgoing(Box::new(row)),
        });
    }
    rows
}

/// The row of an outbox entry and the time it was queued; `None` once it is sent (its
/// server copy is a message row already).
fn outgoing_row(
    store: &Store,
    entry: &ChatListEntry,
    loaded: &[Message],
    outbox: &OutboxEntry,
    me: Option<&Mid>,
) -> Option<(OutgoingRow, line_core::Timestamp)> {
    let status = match outbox.state {
        SendState::Queued => OutboxStatus::Queued,
        SendState::Sending => OutboxStatus::Sending,
        SendState::AwaitingConsent => OutboxStatus::AwaitingConsent,
        SendState::Sent { .. } => return None,
        SendState::Failed { reason } => OutboxStatus::Failed(send_failure(reason)),
    };
    let label = |text: String| Content::Label {
        icon: None,
        text: text.into(),
    };
    let file_label = |base: &str, path: &Path| match path.file_name() {
        Some(name) => format!("{base}: {}", name.to_string_lossy()),
        None => base.to_owned(),
    };
    let content = match &outbox.outgoing.content {
        OutgoingContent::Text {
            text,
            mentions,
            sticons,
        } => text_content(text.expose(), mentions, sticons, me),
        OutgoingContent::Sticker(sticker) => sticker_content(sticker),
        OutgoingContent::Image { path } => label(file_label(strings::PREVIEW_IMAGE, path)),
        OutgoingContent::Video { path } => label(file_label(strings::PREVIEW_VIDEO, path)),
        OutgoingContent::Audio { path } => label(file_label(strings::PREVIEW_AUDIO, path)),
        OutgoingContent::File { path } => label(file_label(strings::PREVIEW_FILE, path)),
        OutgoingContent::Location(_) => label(strings::PREVIEW_LOCATION.to_owned()),
    };
    let row = OutgoingRow {
        client_msg_id: outbox.outgoing.client_msg_id,
        time: format::clock(outbox.queued_at).into(),
        content,
        reply: outbox
            .outgoing
            .reply_to
            .map(|id| quote(store, entry, loaded, id)),
        status,
    };
    Some((row, outbox.queued_at))
}

/// Why a send failed, one text per case.
fn send_failure(reason: SendFailure) -> SharedString {
    match reason {
        SendFailure::PlaintextRefused => strings::SEND_FAILURE_PLAINTEXT.into(),
        SendFailure::RateLimited => strings::SEND_FAILURE_RATE_LIMITED.into(),
        SendFailure::Network => strings::SEND_FAILURE_NETWORK.into(),
        SendFailure::MediaUnreadable => strings::SEND_FAILURE_MEDIA.into(),
        SendFailure::Rejected { code } => strings::send_rejected(code).into(),
    }
}

/// The quote of the message `id` above a reply.
fn quote(store: &Store, entry: &ChatListEntry, loaded: &[Message], id: MessageId) -> Quote {
    match loaded.iter().find(|m| m.id == id) {
        Some(quoted) => Quote {
            sender: Some(name(store, entry, &quoted.from)),
            body: if quoted.unsent {
                strings::UNSENT.into()
            } else if matches!(quoted.e2ee, E2eeState::CannotDecrypt { .. }) {
                strings::UNDECRYPTABLE.into()
            } else {
                format::message_body(quoted).into()
            },
        },
        None => Quote {
            sender: None,
            body: strings::REPLY_NOT_LOADED.into(),
        },
    }
}

/// A text bubble with its links, mentions and inline LINE emoji.
fn text_content(text: &str, mentions: &[Mention], sticons: &[Sticon], me: Option<&Mid>) -> Content {
    let mut spans: Vec<(Range<usize>, Span)> = text::find_links(text)
        .into_iter()
        .map(|range| (range, Span::Link))
        .collect();
    for mention in mentions {
        if let Some(range) = mention.byte_range(text) {
            let of_me = match &mention.target {
                MentionTarget::All => true,
                MentionTarget::User(mid) => Some(mid) == me,
            };
            spans.push((range, Span::Mention { of_me }));
        }
    }
    let emoji = sticons
        .iter()
        .filter_map(|sticon| {
            let source = MediaSource::Sticon {
                product_id: sticon.product_id.clone(),
                sticon_id: sticon.sticon_id.clone(),
            };
            Some((sticon.byte_range(text)?, source))
        })
        .collect();
    Content::Text {
        text: text.to_owned().into(),
        spans: text::disjoint(spans),
        emoji: text::disjoint(emoji),
    }
}

/// A sticker with its alt text.
fn sticker_content(sticker: &Sticker) -> Content {
    Content::Sticker {
        source: MediaSource::Sticker {
            sticker_id: sticker.sticker_id.clone(),
            hash: sticker.hash.clone(),
            image: sticker.kind().image(),
        },
        alt: sticker
            .text
            .as_deref()
            .unwrap_or(strings::PREVIEW_STICKER)
            .to_owned()
            .into(),
    }
}

fn name(store: &Store, entry: &ChatListEntry, mid: &Mid) -> SharedString {
    store
        .name_of(mid, entry)
        .unwrap_or(strings::UNKNOWN_SENDER)
        .to_owned()
        .into()
}

fn message_row(
    store: &Store,
    entry: &ChatListEntry,
    loaded: &[Message],
    message: &Message,
    group: bool,
    previous_sender: Option<&Mid>,
) -> RowKind {
    if message.content_type == ContentType::ChatEvent {
        return RowKind::System {
            icon: None,
            text: message
                .text
                .as_ref()
                .map_or(strings::PREVIEW_SYSTEM.into(), |text| {
                    text.expose().clone().into()
                }),
            detail: None,
        };
    }
    let me = store.me();
    let own = me == Some(&message.from);
    let sender = (group && !own && previous_sender != Some(&message.from))
        .then(|| (message.from.clone(), name(store, entry, &message.from)));
    let read = match message.read_count {
        Some(count) if own && count > 0 => Some(if group {
            strings::read_by(count).into()
        } else {
            strings::READ.into()
        }),
        _ => None,
    };
    let reply = message
        .related
        .filter(|related| related.relation == RelationType::Reply)
        .map(|related| quote(store, entry, loaded, related.id));
    RowKind::Message(Box::new(MessageRow {
        id: message.id,
        own,
        in_group: group && !own,
        sender,
        time: format::clock(message.created_at).into(),
        read,
        content: content(message, me),
        reply,
        reactions: reactions(message, me),
        my_reaction: message
            .reactions
            .iter()
            .find(|reaction| Some(&reaction.from) == me)
            .and_then(|reaction| match reaction.kind {
                ReactionKind::Predefined(kind) => Some(kind),
                ReactionKind::Paid(_) => None,
            }),
        call: message.content_type == ContentType::Call,
        edited: message.metadata.edit().is_ok_and(|edit| edit.edited),
        unsent: message.unsent,
    }))
}

fn content(message: &Message, me: Option<&Mid>) -> Content {
    if let E2eeState::CannotDecrypt { reason } = message.e2ee {
        return Content::Undecryptable(decrypt_failure(reason).into());
    }
    let label = |icon, text: String| Content::Label {
        icon,
        text: text.into(),
    };
    let media = message.metadata.media().unwrap_or_default();
    let attachment = |kind| {
        Content::Media(Media {
            message: message.id,
            kind,
            name: media.file_name.clone().map(SharedString::from),
            duration: media.duration_ms.map(|ms| format::duration(ms).into()),
            size: media.file_size.map(|bytes| format::file_size(bytes).into()),
        })
    };
    let alt = message
        .metadata
        .get(line_core::objects::content::keys::ALT_TEXT)
        .map(str::trim)
        .filter(|alt| !alt.is_empty());
    match message.content_type {
        ContentType::Text => match &message.text {
            Some(text) => text_content(
                text.expose(),
                &message.metadata.mentions().unwrap_or_default(),
                &message.metadata.sticons().unwrap_or_default(),
                me,
            ),
            None => Content::Undecryptable(strings::UNDECRYPTABLE.into()),
        },
        ContentType::Sticker => match message.metadata.sticker().ok().flatten() {
            Some(sticker) => sticker_content(&sticker),
            None => label(None, strings::PREVIEW_STICKER.into()),
        },
        ContentType::Image | ContentType::ExtImage => attachment(MediaKind::Image),
        ContentType::Video => attachment(MediaKind::Video),
        ContentType::Audio => attachment(MediaKind::Audio),
        ContentType::File | ContentType::Pdf => attachment(MediaKind::File),
        ContentType::Call => label(
            Some(AppIcon::Phone),
            match media.duration_ms {
                Some(ms) => strings::call_duration(&format::duration(ms)),
                None => strings::PREVIEW_CALL.to_owned(),
            },
        ),
        ContentType::Location => label(None, strings::PREVIEW_LOCATION.into()),
        ContentType::Contact => label(
            None,
            message
                .metadata
                .get(line_core::objects::content::keys::CONTACT_DISPLAY_NAME)
                .map_or_else(
                    || strings::PREVIEW_CONTACT.to_owned(),
                    |name| format!("{}: {name}", strings::PREVIEW_CONTACT),
                ),
        ),
        ContentType::Flex | ContentType::Rich | ContentType::Html => match (&message.rich, alt) {
            (Some(content), _) => {
                let content = content.expose();
                Content::Rich {
                    parts: rich::parts(content),
                    text: content.text().into(),
                    links: content
                        .links()
                        .into_iter()
                        .map(|link| SharedString::from(link.as_str().to_owned()))
                        .collect(),
                }
            }
            // Malformed or over the daemon's limits: the alternative text as a plain text.
            (None, Some(alt)) => text_content(alt, &[], &[], me),
            (None, None) => Content::Unsupported { alt: None },
        },
        _ => Content::Unsupported {
            alt: alt.map(|alt| alt.to_owned().into()),
        },
    }
}

/// Why a sealed message could not be opened, one text per case (e2ee.md §16 D3).
fn decrypt_failure(reason: DecryptFailure) -> &'static str {
    match reason {
        DecryptFailure::UnknownKeyId => strings::DECRYPT_UNKNOWN_KEY,
        DecryptFailure::MissingKey => strings::DECRYPT_MISSING_KEY,
        DecryptFailure::AuthenticationFailed => strings::DECRYPT_TAMPERED,
        DecryptFailure::Malformed => strings::DECRYPT_MALFORMED,
        DecryptFailure::UnsupportedVersion => strings::DECRYPT_UNSUPPORTED,
    }
}

/// The emoji of a reaction (paid emoji reactions show one generic glyph): the Unicode emoji
/// closest to the official icon (line-api.md §9).
pub fn reaction_emoji(kind: &ReactionKind) -> &'static str {
    match kind {
        ReactionKind::Predefined(PredefinedReaction::Nice) => "👍",
        ReactionKind::Predefined(PredefinedReaction::Love) => "😍",
        ReactionKind::Predefined(PredefinedReaction::Fun) => "😆",
        ReactionKind::Predefined(PredefinedReaction::Amazing) => "😲",
        ReactionKind::Predefined(PredefinedReaction::Sad) => "🥹",
        ReactionKind::Predefined(PredefinedReaction::Omg) => "😱",
        ReactionKind::Predefined(PredefinedReaction::Unknown(_)) | ReactionKind::Paid(_) => "✨",
    }
}

fn reactions(message: &Message, me: Option<&Mid>) -> Vec<ReactionChip> {
    let mut chips: Vec<ReactionChip> = Vec::new();
    for reaction in &message.reactions {
        let emoji = reaction_emoji(&reaction.kind);
        let mine = Some(&reaction.from) == me;
        match chips.iter_mut().find(|chip| chip.emoji == emoji) {
            Some(chip) => {
                chip.count += 1;
                chip.mine |= mine;
            }
            None => chips.push(ReactionChip {
                emoji,
                count: 1,
                mine,
            }),
        }
    }
    chips
}

fn notice_row(store: &Store, entry: &ChatListEntry, notice: &Notice) -> RowKind {
    let (icon, text, detail) = match &notice.kind {
        NoticeKind::KeyChanged { mid, fingerprint } => (
            Some(AppIcon::Key),
            strings::key_changed(&name(store, entry, mid)),
            fingerprint
                .as_ref()
                .map(|f| SharedString::from(strings::fingerprint(&f.0))),
        ),
        NoticeKind::MissedCall { caller } => (
            Some(AppIcon::PhoneMissed),
            strings::missed_call(&name(store, entry, caller), &format::clock(notice.at)),
            None,
        ),
        NoticeKind::Membership { member, change } => {
            let member = name(store, entry, member);
            let text = match change {
                MembershipChange::Joined => strings::member_joined(&member),
                MembershipChange::Left => strings::member_left(&member),
                MembershipChange::Invited => strings::member_invited(&member),
                MembershipChange::InvitationCancelled => strings::invitation_cancelled(&member),
                MembershipChange::InvitationRejected => strings::invitation_rejected(&member),
                MembershipChange::Removed { by: Some(by) } => {
                    strings::member_removed_by(&member, &name(store, entry, by))
                }
                MembershipChange::Removed { by: None } => strings::member_removed(&member),
            };
            (None, text, None)
        }
    };
    RowKind::System {
        icon,
        text: text.into(),
        detail,
    }
}

/// How to turn the rows `old` into `new` with one `ListState::splice`: the old range to
/// replace and the number of new rows in its place, plus the indices (in `new`) of kept rows
/// whose content changed and need remeasuring. Rows are matched by key from both ends, so a
/// page loaded above or a message appended below is a pure insertion.
pub fn diff(old: &[Row], new: &[Row]) -> (Range<usize>, usize, Vec<usize>) {
    let prefix = old
        .iter()
        .zip(new)
        .take_while(|(a, b)| a.key == b.key)
        .count();
    let max_suffix = old.len().min(new.len()) - prefix;
    let suffix = old
        .iter()
        .rev()
        .zip(new.iter().rev())
        .take(max_suffix)
        .take_while(|(a, b)| a.key == b.key)
        .count();
    let mut changed: Vec<usize> = (0..prefix).filter(|&ix| old[ix] != new[ix]).collect();
    let (old_tail, new_tail) = (old.len() - suffix, new.len() - suffix);
    changed.extend(
        (0..suffix)
            .filter(|&k| old[old_tail + k] != new[new_tail + k])
            .map(|k| new_tail + k),
    );
    (prefix..old_tail, new_tail - prefix, changed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(key: u64, text: &str) -> Row {
        Row {
            key: RowKey::Notice(key),
            date: None,
            kind: RowKind::System {
                icon: None,
                text: text.to_owned().into(),
                detail: None,
            },
        }
    }

    /// A group timeline: sender names only on the first bubble of a run, a notice merged by
    /// time, a read count under our message, a reply quote, the unsent and undecryptable
    /// states, one date header, and our failed send last (the one already sent is not
    /// shown twice).
    #[gpui::test]
    fn builds_group_rows(cx: &mut gpui::TestAppContext) {
        use chrono::{Local, TimeZone as _};
        use gpui::AppContext as _;
        use line_core::{
            AppEvent, ChatEncryption, ChatId, ClientMsgId, ContentMetadata, DaemonState,
            DomainEvent, HistoryPage, Outgoing, Profile, Redacted, RelatedMessage, SessionState,
            Snapshot, Timestamp,
        };

        use crate::system::store::StoreEvent;

        let mid = |n: u8| Mid::parse(&format!("u{n:032x}")).unwrap();
        let chat = ChatId::parse(&format!("c{:032x}", 1)).unwrap();
        let noon = Local
            .with_ymd_and_hms(2026, 12, 1, 12, 0, 0)
            .unwrap()
            .timestamp_millis();
        let at = |minute: i64| Timestamp::from_millis(noon + minute * 60_000);
        let message = |id: i64, from: u8, minute: i64, text: &str| Message {
            id: MessageId::new(id).unwrap(),
            chat: chat.clone(),
            from: mid(from),
            to: chat.mid().clone(),
            created_at: at(minute),
            content_type: ContentType::Text,
            text: Some(Redacted::new(text.to_owned())),
            metadata: ContentMetadata::default(),
            rich: None,
            related: None,
            reactions: Vec::new(),
            read_count: None,
            e2ee: E2eeState::Plain,
            unsent: false,
            client_msg_id: None,
        };
        let entry = ChatListEntry {
            chat: chat.clone(),
            name: "グループ".into(),
            has_picture: false,
            last_message: None,
            unread: 0,
            encryption: ChatEncryption::Sealed,
            muted: false,
            favorite: false,
            last_activity: at(10),
        };
        let mut own = message(3, 9, 3, "了解");
        own.read_count = Some(2);
        let mut reply = message(4, 2, 4, "返信");
        reply.related = Some(RelatedMessage {
            id: MessageId::new(1).unwrap(),
            relation: RelationType::Reply,
        });
        let mut unsent = message(5, 2, 5, "取り消し");
        unsent.unsent = true;
        let mut sealed = message(6, 2, 6, "");
        sealed.text = None;
        sealed.e2ee = E2eeState::CannotDecrypt {
            reason: DecryptFailure::UnknownKeyId,
        };
        let outbox_entry = |minute: i64, state| OutboxEntry {
            outgoing: Outgoing {
                client_msg_id: ClientMsgId::new_random(),
                chat: chat.clone(),
                content: OutgoingContent::Text {
                    text: Redacted::new("再送して".into()),
                    mentions: Vec::new(),
                    sticons: Vec::new(),
                },
                reply_to: Some(MessageId::new(2).unwrap()),
            },
            queued_at: at(minute),
            state,
        };
        let failed = outbox_entry(
            7,
            SendState::Failed {
                reason: SendFailure::Network,
            },
        );
        let sent = outbox_entry(
            8,
            SendState::Sent {
                id: MessageId::new(99).unwrap(),
            },
        );

        let store = cx.new(|_| Store::default());
        store.update(cx, |store, cx| {
            let snapshot = Snapshot {
                state: DaemonState {
                    session: SessionState::LoggedIn {
                        me: Profile {
                            mid: mid(9),
                            display_name: "自分".into(),
                            status_message: None,
                            picture_path: None,
                            region_code: None,
                        },
                    },
                    ..DaemonState::default()
                },
                chats: vec![entry.clone()],
                outbox: vec![failed.clone(), sent],
                ..Snapshot::default()
            };
            store.apply_batch(
                [
                    StoreEvent::Snapshot(Box::new(snapshot)),
                    StoreEvent::App(Box::new(AppEvent::Domain(DomainEvent::MissedCall {
                        chat: chat.clone(),
                        caller: mid(1),
                        at: Timestamp::from_millis(noon + 150_000),
                    }))),
                ],
                cx,
            );
            store.apply_history(
                HistoryPage {
                    chat: chat.clone(),
                    messages: vec![
                        message(1, 1, 1, "一"),
                        message(2, 1, 2, "二"),
                        own,
                        reply,
                        unsent,
                        sealed,
                    ],
                    older: None,
                },
                None,
                cx,
            );
        });
        let today = Local
            .with_ymd_and_hms(2026, 12, 1, 18, 0, 0)
            .unwrap()
            .date_naive();
        let rows = store.read_with(cx, |store, _| build(store, &entry, today));

        let keys: Vec<RowKey> = rows.iter().map(|row| row.key).collect();
        let id = |n| RowKey::Message(MessageId::new(n).unwrap());
        assert_eq!(
            keys,
            [
                id(1),
                id(2),
                RowKey::Notice(0),
                id(3),
                id(4),
                id(5),
                id(6),
                RowKey::Outbox(failed.outgoing.client_msg_id)
            ]
        );
        assert_eq!(rows[0].date.as_deref(), Some("今日"));
        assert!(rows[1..].iter().all(|row| row.date.is_none()));
        let bubble = |ix: usize| match &rows[ix].kind {
            RowKind::Message(message) => message.as_ref().clone(),
            _ => panic!("row {ix} is not a bubble"),
        };
        // Unknown senders are named as such until their contact arrives.
        assert_eq!(
            bubble(0).sender.map(|(_, name)| name),
            Some(strings::UNKNOWN_SENDER.into())
        );
        assert_eq!(bubble(1).sender, None, "same sender, same run");
        assert!(matches!(
            &rows[2].kind,
            RowKind::System {
                icon: Some(AppIcon::PhoneMissed),
                ..
            }
        ));
        let own = bubble(3);
        assert!(own.own && !own.in_group && own.sender.is_none());
        assert_eq!(own.read.as_deref(), Some("既読 2"));
        let reply = bubble(4);
        assert!(reply.sender.is_some(), "a new run after our message");
        assert_eq!(reply.reply.map(|quote| quote.body), Some("一".into()));
        assert!(bubble(5).unsent);
        assert_eq!(
            bubble(6).content,
            Content::Undecryptable(strings::DECRYPT_UNKNOWN_KEY.into())
        );
        let RowKind::Outgoing(outgoing) = &rows[7].kind else {
            panic!("the last row is not the outbox entry");
        };
        assert_eq!(
            outgoing.status,
            OutboxStatus::Failed(strings::SEND_FAILURE_NETWORK.into())
        );
        assert_eq!(
            outgoing.reply.as_ref().map(|quote| quote.body.clone()),
            Some("二".into())
        );
    }

    #[test]
    fn prepends_and_appends_are_pure_insertions() {
        let old = [row(3, "c"), row(4, "d")];
        let prepended = [row(1, "a"), row(2, "b"), row(3, "c"), row(4, "d")];
        assert_eq!(diff(&old, &prepended), (0..0, 2, vec![]));
        let appended = [row(3, "c"), row(4, "d"), row(5, "e")];
        assert_eq!(diff(&old, &appended), (2..2, 1, vec![]));
        assert_eq!(diff(&[], &old), (0..0, 2, vec![]));
        assert_eq!(diff(&old, &[]), (0..2, 0, vec![]));
    }

    #[test]
    fn changed_rows_are_remeasured_in_place() {
        let old = [row(1, "a"), row(2, "b"), row(3, "c")];
        // The first row lost its date header after a prepend, the last one was edited.
        let mut new = vec![row(0, "z"), row(1, "a"), row(2, "b"), row(3, "C")];
        new[1].date = Some("今日".into());
        assert_eq!(diff(&old, &new), (0..0, 1, vec![1, 3]));
        // A row removed in the middle.
        let removed = [row(1, "a"), row(3, "c")];
        assert_eq!(diff(&old, &removed), (1..2, 0, vec![]));
    }

    /// Inline emoji keep their placeholders' byte ranges next to links; stickers, photos and
    /// files get their own contents with what their bubbles show.
    #[test]
    fn media_and_emoji_contents() {
        use line_core::{ChatId, ContentMetadata, Redacted, Timestamp, objects::content::keys};

        let message = |id: i64, content_type, metadata, text: Option<&str>| Message {
            id: MessageId::new(id).unwrap(),
            chat: ChatId::parse(&format!("u{:032x}", 1)).unwrap(),
            from: Mid::parse(&format!("u{:032x}", 1)).unwrap(),
            to: Mid::parse(&format!("u{:032x}", 9)).unwrap(),
            created_at: Timestamp::from_millis(0),
            content_type,
            text: text.map(|text| Redacted::new(text.to_owned())),
            metadata,
            rich: None,
            related: None,
            reactions: Vec::new(),
            read_count: None,
            e2ee: E2eeState::Plain,
            unsent: false,
            client_msg_id: None,
        };
        let sticon = |start, sticon_id: &str| Sticon {
            start,
            end: start + 1,
            product_id: "p".into(),
            sticon_id: sticon_id.into(),
            version: None,
            resource_type: None,
        };

        let text = "ありがとう$ https://example.com $";
        let mut metadata = ContentMetadata::new();
        metadata.set_sticons(&[sticon(27, "002"), sticon(5, "001")]);
        let Content::Text { spans, emoji, .. } =
            content(&message(1, ContentType::Text, metadata, Some(text)), None)
        else {
            panic!("not a text");
        };
        let emoji_source = |id: &str| MediaSource::Sticon {
            product_id: "p".into(),
            sticon_id: id.into(),
        };
        assert_eq!(
            emoji,
            [(15..16, emoji_source("001")), (37..38, emoji_source("002"))]
        );
        assert_eq!(spans, [(17..36, Span::Link)]);

        let mut metadata = ContentMetadata::new();
        metadata.set_sticker(&Sticker {
            package_id: "1".into(),
            sticker_id: "2".into(),
            version: None,
            text: None,
            option: Some("PS".into()),
            hash: Some("h1".into()),
        });
        assert_eq!(
            content(&message(2, ContentType::Sticker, metadata, None), None),
            Content::Sticker {
                source: MediaSource::Sticker {
                    sticker_id: "2".into(),
                    hash: Some("h1".into()),
                    image: line_core::StickerImage::Popup,
                },
                alt: strings::PREVIEW_STICKER.into(),
            }
        );

        let mut metadata = ContentMetadata::new();
        metadata.insert(keys::FILE_NAME, "資料.pdf");
        metadata.insert(keys::FILE_SIZE, "1536");
        let Content::Media(file) = content(&message(3, ContentType::File, metadata, None), None)
        else {
            panic!("not a file");
        };
        assert_eq!(file.kind, MediaKind::File);
        assert_eq!(file.size.as_deref(), Some("1.5 KB"));
        assert_eq!(file.save_name(Path::new("/cache/x.txt")), "資料.pdf");
        let Content::Media(photo) = content(
            &message(4, ContentType::Image, ContentMetadata::new(), None),
            None,
        ) else {
            panic!("not a photo");
        };
        assert!(Content::Media(photo.clone()).bare());
        assert_eq!(photo.save_name(Path::new("/cache/x.png")), "写真_4.png");
    }

    /// Flex, rich and HTML messages draw their parsed content; without it they fall back to
    /// `ALT_TEXT` as a plain text, and kinds this client cannot show point to the LINE app.
    #[test]
    fn rich_contents_fall_back_to_alt_text() {
        use line_core::{
            ChatId, ContentMetadata, Redacted, RichContent, RichNode, Timestamp, WebLink,
            objects::content::keys,
        };

        let message = |content_type, alt: Option<&str>, rich: Option<RichContent>| {
            let mut metadata = ContentMetadata::new();
            if let Some(alt) = alt {
                metadata.insert(keys::ALT_TEXT, alt);
            }
            Message {
                id: MessageId::new(1).unwrap(),
                chat: ChatId::parse(&format!("u{:032x}", 1)).unwrap(),
                from: Mid::parse(&format!("u{:032x}", 1)).unwrap(),
                to: Mid::parse(&format!("u{:032x}", 9)).unwrap(),
                created_at: Timestamp::from_millis(0),
                content_type,
                text: None,
                metadata,
                rich: rich.map(Redacted::new),
                related: None,
                reactions: Vec::new(),
                read_count: None,
                e2ee: E2eeState::Plain,
                unsent: false,
                client_msg_id: None,
            }
        };
        let link = "https://example.com/a";
        let tree = RichContent {
            blocks: vec![
                RichNode::Text {
                    text: "見出し".into(),
                    bold: true,
                    link: None,
                },
                RichNode::Button {
                    label: String::new(),
                    link: Some(WebLink::parse(link).unwrap()),
                },
            ],
        };
        let alt = "代替テキスト https://example.com/b";

        assert_eq!(
            content(&message(ContentType::Flex, Some(alt), Some(tree)), None),
            Content::Rich {
                parts: vec![
                    RichPart::Text {
                        text: "見出し".into(),
                        bold: true,
                        link: None,
                    },
                    RichPart::Button {
                        label: strings::OPEN_LINK.into(),
                        link: Some(link.into()),
                    },
                ],
                text: "見出し".into(),
                links: vec![link.into()],
            }
        );
        let Content::Text { text, spans, .. } =
            content(&message(ContentType::Html, Some(alt), None), None)
        else {
            panic!("not the alternative text");
        };
        assert_eq!(text.as_ref(), alt);
        assert_eq!(spans, [(19..40, Span::Link)]);
        assert_eq!(
            content(&message(ContentType::Rich, None, None), None),
            Content::Unsupported { alt: None }
        );
        let unknown = content(&message(ContentType::Payment, Some(alt), None), None);
        assert_eq!(
            unknown,
            Content::Unsupported {
                alt: Some(alt.into())
            }
        );
        assert_eq!(unknown.copy_text(), Some(alt));
    }
}
