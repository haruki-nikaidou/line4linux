//! The rows of a timeline, built from the store without touching gpui: one row per message
//! or local notice, oldest first, each carrying its date header and everything its bubble
//! shows. Keeping date headers and sender names inside the rows (not as rows of their own)
//! makes loading an older page a pure insertion at the top, so `ListState::splice` keeps the
//! visible content in place (gpui-ce.md §5.3).

use std::{fmt, ops::Range};

use chrono::NaiveDate;
use gpui::SharedString;
use line_core::{
    ChatKind, ChatListEntry, ContentType, DecryptFailure, E2eeState, MembershipChange,
    MentionTarget, Message, MessageId, Mid, PredefinedReaction, ReactionKind, RelationType,
};

use crate::icons::AppIcon;
use crate::system::store::{Notice, NoticeKind, Store};
use crate::{strings, views::format};

use super::text::{self, Span};

/// What identifies a row across rebuilds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RowKey {
    /// A message.
    Message(MessageId),
    /// A local notice.
    Notice(u64),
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

/// The two shapes of rows.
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
    /// Edited after sending.
    pub edited: bool,
    /// Unsent by its sender (送信取消); the original stays visible, marked.
    pub unsent: bool,
}

/// What a bubble shows.
#[derive(Clone, PartialEq)]
pub enum Content {
    /// Text with its links and mentions (byte ranges, disjoint, sorted).
    Text {
        /// The text.
        text: SharedString,
        /// Styled ranges.
        spans: Vec<(Range<usize>, Span)>,
    },
    /// A kind shown as a label until its own rendering lands (media: issue #22).
    Label {
        /// Leading icon.
        icon: Option<AppIcon>,
        /// The label.
        text: SharedString,
    },
    /// A sealed message that could not be opened, with the reason (e2ee.md §16 D3).
    Undecryptable(SharedString),
    /// A kind this client cannot show (gpui-ce.md §8.3).
    Unsupported,
}

impl Content {
    /// The text the 「コピー」 action copies.
    pub fn copy_text(&self) -> Option<&str> {
        match self {
            Content::Text { text, .. } => Some(text),
            _ => None,
        }
    }

    /// The links of a text, in order.
    pub fn links(&self) -> Vec<SharedString> {
        match self {
            Content::Text { text, spans } => spans
                .iter()
                .filter(|(_, span)| *span == Span::Link)
                .map(|(range, _)| SharedString::from(text[range.clone()].to_owned()))
                .collect(),
            _ => Vec::new(),
        }
    }
}

impl fmt::Debug for Content {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Content::Text { spans, .. } => write!(f, "Text(<redacted>, {} spans)", spans.len()),
            Content::Label { icon, .. } => write!(f, "Label({icon:?}, <redacted>)"),
            // The reason is one of our own strings.
            Content::Undecryptable(reason) => write!(f, "Undecryptable({reason:?})"),
            Content::Unsupported => f.write_str("Unsupported"),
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
                RowKind::System { .. } => None,
            };
            (RowKey::Message(message.id), kind)
        } else {
            let notice = notices.next().expect("peeked");
            previous_sender = None;
            (RowKey::Notice(notice.id), notice_row(store, entry, notice))
        };
        rows.push(Row { key, date, kind });
    }
    rows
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
        .map(|related| match loaded.iter().find(|m| m.id == related.id) {
            Some(quoted) => Quote {
                sender: Some(name(store, entry, &quoted.from)),
                body: if quoted.unsent {
                    strings::UNSENT.into()
                } else if matches!(quoted.e2ee, E2eeState::CannotDecrypt { .. }) {
                    strings::UNDECRYPTABLE.into()
                } else {
                    format::body(quoted.content_type, quoted.text.as_ref()).into()
                },
            },
            None => Quote {
                sender: None,
                body: strings::REPLY_NOT_LOADED.into(),
            },
        });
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
    let with_duration = |base: &str| match media.duration_ms {
        Some(ms) => format!("{base} {}", format::duration(ms)),
        None => base.to_owned(),
    };
    match message.content_type {
        ContentType::Text => match &message.text {
            Some(text) => {
                let text = text.expose();
                let mut spans: Vec<(Range<usize>, Span)> = text::find_links(text)
                    .into_iter()
                    .map(|range| (range, Span::Link))
                    .collect();
                for mention in message.metadata.mentions().unwrap_or_default() {
                    if let Some(range) = mention.byte_range(text) {
                        let of_me = match &mention.target {
                            MentionTarget::All => true,
                            MentionTarget::User(mid) => Some(mid) == me,
                        };
                        spans.push((range, Span::Mention { of_me }));
                    }
                }
                Content::Text {
                    text: text.clone().into(),
                    spans: text::disjoint(spans),
                }
            }
            None => Content::Undecryptable(strings::UNDECRYPTABLE.into()),
        },
        ContentType::Sticker => label(
            None,
            message
                .metadata
                .sticker()
                .ok()
                .flatten()
                .and_then(|sticker| sticker.text)
                .unwrap_or_else(|| strings::PREVIEW_STICKER.to_owned()),
        ),
        ContentType::Image | ContentType::ExtImage => label(None, strings::PREVIEW_IMAGE.into()),
        ContentType::Video => label(None, with_duration(strings::PREVIEW_VIDEO)),
        ContentType::Audio => label(None, with_duration(strings::PREVIEW_AUDIO)),
        ContentType::File | ContentType::Pdf => {
            let name = media.file_name.as_deref().unwrap_or(strings::PREVIEW_FILE);
            let text = match media.file_size {
                Some(size) => format!("{name}（{}）", format::file_size(size)),
                None => name.to_owned(),
            };
            label(None, text)
        }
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
        _ => Content::Unsupported,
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

/// The emoji of a reaction (paid emoji reactions show one generic glyph).
pub fn reaction_emoji(kind: &ReactionKind) -> &'static str {
    match kind {
        ReactionKind::Predefined(PredefinedReaction::Nice) => "👍",
        ReactionKind::Predefined(PredefinedReaction::Love) => "❤️",
        ReactionKind::Predefined(PredefinedReaction::Fun) => "😆",
        ReactionKind::Predefined(PredefinedReaction::Amazing) => "😲",
        ReactionKind::Predefined(PredefinedReaction::Sad) => "😢",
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
    /// states, and one date header.
    #[gpui::test]
    fn builds_group_rows(cx: &mut gpui::TestAppContext) {
        use chrono::{Local, TimeZone as _};
        use gpui::AppContext as _;
        use line_core::{
            AppEvent, ChatEncryption, ChatId, ContentMetadata, DaemonState, DomainEvent,
            HistoryPage, Profile, Redacted, RelatedMessage, SessionState, Snapshot, Timestamp,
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
                        },
                    },
                    ..DaemonState::default()
                },
                chats: vec![entry.clone()],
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
            [id(1), id(2), RowKey::Notice(0), id(3), id(4), id(5), id(6)]
        );
        assert_eq!(rows[0].date.as_deref(), Some("今日"));
        assert!(rows[1..].iter().all(|row| row.date.is_none()));
        let bubble = |ix: usize| match &rows[ix].kind {
            RowKind::Message(message) => message.as_ref().clone(),
            RowKind::System { .. } => panic!("row {ix} is not a bubble"),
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
}
