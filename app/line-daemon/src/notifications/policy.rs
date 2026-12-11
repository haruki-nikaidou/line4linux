//! When to notify and what a notification says. Pure: the D-Bus side lives in the parent
//! module.
//!
//! The policy follows the chat list. A chat's row (`AppEvent::ChatListUpdated`) whose unread
//! count grew with a new last message from someone else is a new message: it is shown unless
//! notifications are off, the chat is muted, or the GUI shows the chat in its active window.
//! A row without unread messages (read here or on another device), a muted row and a removed
//! chat close the chat's notification. A snapshot replaces the state without notifying
//! anything it brings.

use std::collections::HashMap;

use line_core::{
    AppEvent, ChatId, ChatKind, ChatListEntry, ContentType, DomainEvent, E2eeState, Mid,
    NotificationPreview, SessionState, Settings, Snapshot,
};

use crate::strings;

/// What the notifier should do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    /// Show, or replace, the chat's notification for the row's last message.
    Show(ChatListEntry),
    /// Close the chat's notification, if it has one.
    Close(ChatId),
    /// Close every notification.
    CloseAll,
}

/// The notifier's view of the daemon state.
#[derive(Debug, Default)]
pub struct Policy {
    me: Option<Mid>,
    settings: Settings,
    chats: HashMap<ChatId, ChatListEntry>,
}

impl Policy {
    /// The current settings.
    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    /// Replaces the state with `snapshot` (at start, after a session change or a lag). What
    /// it brings is not new to the user, so nothing is shown; notifications of chats read in
    /// the meantime are closed, and all of them without a session or with notifications off.
    pub fn reset(&mut self, snapshot: Snapshot) -> Vec<Decision> {
        self.me = match snapshot.state.session {
            SessionState::LoggedIn { me } => Some(me.mid),
            _ => None,
        };
        self.settings = snapshot.settings;
        self.chats = snapshot
            .chats
            .into_iter()
            .map(|entry| (entry.chat.clone(), entry))
            .collect();
        if self.me.is_none() || !self.settings.notifications {
            return vec![Decision::CloseAll];
        }
        self.chats
            .values()
            .filter(|entry| entry.unread == 0 || entry.muted)
            .map(|entry| Decision::Close(entry.chat.clone()))
            .collect()
    }

    /// Applies one event; `focused` is the chat the GUI shows in its active window.
    /// `AppEvent::Session` needs a [`reset`](Policy::reset) instead.
    pub fn apply(&mut self, event: &AppEvent, focused: Option<&ChatId>) -> Option<Decision> {
        match event {
            AppEvent::ChatListUpdated(entry) => self.chat_updated(entry, focused),
            AppEvent::Domain(DomainEvent::ChatRemoved { chat }) => {
                self.chats.remove(chat);
                Some(Decision::Close(chat.clone()))
            }
            AppEvent::Settings(settings) => {
                self.settings = settings.clone();
                (!settings.notifications).then_some(Decision::CloseAll)
            }
            _ => None,
        }
    }

    fn chat_updated(
        &mut self,
        entry: &ChatListEntry,
        focused: Option<&ChatId>,
    ) -> Option<Decision> {
        let previous = self.chats.insert(entry.chat.clone(), entry.clone());
        if entry.unread == 0 || entry.muted {
            return Some(Decision::Close(entry.chat.clone()));
        }
        let last = entry.last_message.as_ref()?;
        let previous_unread = previous.as_ref().map_or(0, |p| p.unread);
        let previous_last = previous.as_ref().and_then(|p| p.last_message.as_ref());
        let new_message = entry.unread > previous_unread
            && previous_last.is_none_or(|p| p.id != last.id)
            && !last.unsent
            && self.me.as_ref().is_some_and(|me| *me != last.from);
        (new_message && self.settings.notifications && focused != Some(&entry.chat))
            .then(|| Decision::Show(entry.clone()))
    }
}

/// Whether a chat's notification names the sender in its body (groups and rooms; in a 1:1
/// chat the summary already does).
pub fn names_sender(entry: &ChatListEntry) -> bool {
    entry.chat.kind() != ChatKind::Peer
}

/// Summary and body of a notification.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Content {
    /// Title line.
    pub summary: String,
    /// Body.
    pub body: String,
}

/// The text of the notification for `entry`'s last message. `sender` is the sender's name
/// in a group or room (see [`names_sender`]); `markup` escapes the body for servers with the
/// `body-markup` capability.
pub fn content(
    entry: &ChatListEntry,
    sender: Option<&str>,
    preview: NotificationPreview,
    markup: bool,
) -> Content {
    let message = match preview {
        NotificationPreview::Hidden => {
            return Content {
                summary: strings::NOTIFICATION_APP_NAME.to_owned(),
                body: strings::NEW_MESSAGE.to_owned(),
            };
        }
        NotificationPreview::SenderOnly => strings::NEW_MESSAGE.to_owned(),
        NotificationPreview::Full => entry.last_message.as_ref().map_or_else(
            || strings::NEW_MESSAGE.to_owned(),
            |last| {
                let text = last.text.as_ref().map(|text| text.expose().as_str());
                message_text(last.content_type, text, &last.e2ee)
            },
        ),
    };
    let body = match sender {
        Some(sender) => format!("{sender}: {message}"),
        None => message,
    };
    Content {
        summary: entry.name.clone(),
        body: if markup { escape_markup(&body) } else { body },
    }
}

/// The text a message shows in a notification: its text, or what was sent.
fn message_text(content_type: ContentType, text: Option<&str>, e2ee: &E2eeState) -> String {
    if matches!(e2ee, E2eeState::CannotDecrypt { .. }) {
        return strings::UNDECRYPTABLE.to_owned();
    }
    let label = match content_type {
        ContentType::Text => text.unwrap_or(strings::UNDECRYPTABLE),
        ContentType::ChatEvent => text.unwrap_or(strings::SYSTEM_MESSAGE),
        ContentType::Flex | ContentType::Rich | ContentType::Html => {
            text.unwrap_or(strings::NEW_MESSAGE)
        }
        ContentType::Image | ContentType::ExtImage => strings::SENT_IMAGE,
        ContentType::Video => strings::SENT_VIDEO,
        ContentType::Audio => strings::SENT_AUDIO,
        ContentType::Sticker => strings::SENT_STICKER,
        ContentType::File | ContentType::Pdf => strings::SENT_FILE,
        ContentType::Location => strings::SENT_LOCATION,
        ContentType::Contact => strings::SENT_CONTACT,
        ContentType::Call => strings::CALL,
        _ => strings::NEW_MESSAGE,
    };
    label.to_owned()
}

/// Escapes the characters the notification body markup gives a meaning.
fn escape_markup(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            _ => escaped.push(c),
        }
    }
    escaped
}

#[cfg(test)]
mod tests {
    use line_core::{
        ChatEncryption, DaemonState, MessageId, MessagePreview, Profile, Redacted, Timestamp,
    };

    use super::*;

    const ME: &str = "u00000000000000000000000000000001";
    const PEER: &str = "u00000000000000000000000000000002";
    const MEMBER: &str = "u00000000000000000000000000000003";
    const GROUP: &str = "c00000000000000000000000000000004";

    fn mid(value: &str) -> Mid {
        value.parse().unwrap()
    }

    fn chat(value: &str) -> ChatId {
        value.parse().unwrap()
    }

    fn entry(chat_mid: &str, unread: u32, last: Option<(i64, &str)>) -> ChatListEntry {
        ChatListEntry {
            chat: chat(chat_mid),
            name: "名前".to_owned(),
            has_picture: false,
            last_message: last.map(|(id, from)| MessagePreview {
                id: MessageId::new(id).unwrap(),
                from: mid(from),
                at: Timestamp::from_millis(id),
                content_type: ContentType::Text,
                text: Some(Redacted::new("こんにちは".to_owned())),
                e2ee: E2eeState::Plain,
                unsent: false,
            }),
            unread,
            encryption: ChatEncryption::Unknown,
            muted: false,
            favorite: false,
            last_activity: Timestamp::from_millis(1),
        }
    }

    fn logged_in(chats: Vec<ChatListEntry>) -> Snapshot {
        Snapshot {
            state: DaemonState {
                session: SessionState::LoggedIn {
                    me: Profile {
                        mid: mid(ME),
                        display_name: "自分".to_owned(),
                        status_message: None,
                        picture_path: None,
                        region_code: None,
                    },
                },
                ..DaemonState::default()
            },
            chats,
            ..Snapshot::default()
        }
    }

    fn policy(chats: Vec<ChatListEntry>) -> Policy {
        let mut policy = Policy::default();
        policy.reset(logged_in(chats));
        policy
    }

    fn update(policy: &mut Policy, entry: &ChatListEntry) -> Option<Decision> {
        policy.apply(&AppEvent::ChatListUpdated(entry.clone()), None)
    }

    #[test]
    fn a_new_message_from_someone_else_is_shown() {
        let mut policy = policy(vec![entry(PEER, 0, Some((1, PEER)))]);
        let new = entry(PEER, 1, Some((2, PEER)));
        assert_eq!(update(&mut policy, &new), Some(Decision::Show(new)));
        // A second one replaces it.
        let newer = entry(PEER, 2, Some((3, PEER)));
        assert_eq!(update(&mut policy, &newer), Some(Decision::Show(newer)));
    }

    #[test]
    fn a_row_that_brings_no_new_message_shows_nothing() {
        let mut policy = policy(vec![entry(PEER, 1, Some((2, PEER)))]);
        // The same row again (an edit, a reaction, a replayed event).
        assert_eq!(update(&mut policy, &entry(PEER, 1, Some((2, PEER)))), None);
        // Our own message from another device.
        assert_eq!(update(&mut policy, &entry(PEER, 1, Some((3, ME)))), None);
        // The last message changed back without a new unread one (ours was unsent).
        assert_eq!(update(&mut policy, &entry(PEER, 1, Some((2, PEER)))), None);
    }

    #[test]
    fn reading_a_chat_closes_its_notification() {
        let mut policy = policy(vec![entry(PEER, 1, Some((2, PEER)))]);
        assert_eq!(
            update(&mut policy, &entry(PEER, 0, Some((2, PEER)))),
            Some(Decision::Close(chat(PEER)))
        );
    }

    #[test]
    fn muted_and_focused_chats_and_notifications_off_show_nothing() {
        let mut policy = policy(vec![entry(PEER, 0, Some((1, PEER)))]);
        let mut muted = entry(PEER, 1, Some((2, PEER)));
        muted.muted = true;
        assert_eq!(
            update(&mut policy, &muted),
            Some(Decision::Close(chat(PEER)))
        );

        let mut policy = policy_with_one_message();
        let new = entry(PEER, 1, Some((2, PEER)));
        assert_eq!(
            policy.apply(&AppEvent::ChatListUpdated(new), Some(&chat(PEER))),
            None
        );
        // Another chat is still shown while this one is focused.
        let group = entry(GROUP, 1, Some((3, MEMBER)));
        assert_eq!(
            policy.apply(&AppEvent::ChatListUpdated(group.clone()), Some(&chat(PEER))),
            Some(Decision::Show(group))
        );

        let mut policy = policy_with_one_message();
        let off = Settings {
            notifications: false,
            ..Settings::default()
        };
        assert_eq!(
            policy.apply(&AppEvent::Settings(off), None),
            Some(Decision::CloseAll)
        );
        assert_eq!(update(&mut policy, &entry(PEER, 1, Some((2, PEER)))), None);
    }

    fn policy_with_one_message() -> Policy {
        policy(vec![entry(PEER, 0, Some((1, PEER)))])
    }

    #[test]
    fn a_snapshot_notifies_nothing_and_closes_what_was_read() {
        let mut policy = Policy::default();
        let decisions = policy.reset(logged_in(vec![
            entry(PEER, 0, Some((1, PEER))),
            entry(GROUP, 3, Some((2, MEMBER))),
        ]));
        assert_eq!(decisions, vec![Decision::Close(chat(PEER))]);
        assert_eq!(policy.reset(Snapshot::default()), vec![Decision::CloseAll]);
        // Without a session nothing is shown.
        assert_eq!(update(&mut policy, &entry(PEER, 1, Some((2, PEER)))), None);
    }

    #[test]
    fn the_preview_setting_decides_what_the_text_reveals() {
        let peer = entry(PEER, 1, Some((2, PEER)));
        let group = entry(GROUP, 1, Some((2, MEMBER)));
        let full = NotificationPreview::Full;
        assert_eq!(
            content(&peer, None, full, false),
            Content {
                summary: "名前".to_owned(),
                body: "こんにちは".to_owned()
            }
        );
        assert_eq!(
            content(&group, Some("メンバー"), full, false).body,
            "メンバー: こんにちは"
        );
        assert_eq!(
            content(
                &group,
                Some("メンバー"),
                NotificationPreview::SenderOnly,
                false
            ),
            Content {
                summary: "名前".to_owned(),
                body: format!("メンバー: {}", strings::NEW_MESSAGE)
            }
        );
        assert_eq!(
            content(&group, Some("メンバー"), NotificationPreview::Hidden, false),
            Content {
                summary: strings::NOTIFICATION_APP_NAME.to_owned(),
                body: strings::NEW_MESSAGE.to_owned()
            }
        );
    }

    #[test]
    fn bodies_name_what_was_sent_and_are_escaped_for_markup() {
        let mut sticker = entry(PEER, 1, Some((2, PEER)));
        let last = sticker.last_message.as_mut().unwrap();
        last.content_type = ContentType::Sticker;
        last.text = None;
        assert_eq!(
            content(&sticker, None, NotificationPreview::Full, false).body,
            strings::SENT_STICKER
        );

        let mut tags = entry(PEER, 1, Some((2, PEER)));
        tags.last_message.as_mut().unwrap().text = Some(Redacted::new("<b>&</b>".to_owned()));
        assert_eq!(
            content(&tags, None, NotificationPreview::Full, true).body,
            "&lt;b&gt;&amp;&lt;/b&gt;"
        );
        assert_eq!(
            content(&tags, None, NotificationPreview::Full, false).body,
            "<b>&</b>"
        );
    }
}
