//! What the tray and the badge show, followed from the Backend's events. Pure: the D-Bus side
//! lives in the parent module.

use std::collections::HashMap;

use line_core::{AppEvent, ChatId, ChatListEntry, DomainEvent, Snapshot};

/// What the tray shows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct View {
    /// Unread messages in chats that are not muted.
    pub unread: u64,
    /// Notifications are off (`Settings::notifications`), shown as 「通知を一時停止」.
    pub paused: bool,
}

/// The chat list's unread counts and the notification setting.
#[derive(Debug, Default)]
pub struct State {
    /// Unread messages per chat that is not muted; a muted chat demands no attention.
    unread: HashMap<ChatId, u32>,
    paused: bool,
}

impl State {
    /// The state `snapshot` describes (at start, after a session change or a lag). Without a
    /// session its chat list is empty.
    pub fn new(snapshot: &Snapshot) -> Self {
        State {
            unread: snapshot.chats.iter().filter_map(counted).collect(),
            paused: !snapshot.settings.notifications,
        }
    }

    /// Applies one event. `AppEvent::Session` replaces the chat list wholesale and needs a
    /// new snapshot instead.
    pub fn apply(&mut self, event: &AppEvent) {
        match event {
            AppEvent::ChatListUpdated(entry) => match counted(entry) {
                Some((chat, unread)) => {
                    self.unread.insert(chat, unread);
                }
                None => {
                    self.unread.remove(&entry.chat);
                }
            },
            AppEvent::Domain(DomainEvent::ChatRemoved { chat }) => {
                self.unread.remove(chat);
            }
            AppEvent::Settings(settings) => self.paused = !settings.notifications,
            _ => {}
        }
    }

    /// What the tray shows now.
    pub fn view(&self) -> View {
        View {
            unread: self.unread.values().map(|&count| u64::from(count)).sum(),
            paused: self.paused,
        }
    }
}

/// The row's unread count, if it has unread messages and is not muted.
fn counted(entry: &ChatListEntry) -> Option<(ChatId, u32)> {
    (entry.unread > 0 && !entry.muted).then(|| (entry.chat.clone(), entry.unread))
}

#[cfg(test)]
mod tests {
    use line_core::{ChatEncryption, Timestamp};

    use super::*;

    const PEER: &str = "u00000000000000000000000000000002";
    const GROUP: &str = "c00000000000000000000000000000004";

    fn entry(chat: &str, unread: u32, muted: bool) -> ChatListEntry {
        ChatListEntry {
            chat: chat.parse().unwrap(),
            name: "名前".to_owned(),
            has_picture: false,
            last_message: None,
            unread,
            encryption: ChatEncryption::Unknown,
            muted,
            favorite: false,
            last_activity: Timestamp::from_millis(1),
        }
    }

    fn unread(state: &State) -> u64 {
        state.view().unread
    }

    #[test]
    fn unread_total_counts_rows_that_are_not_muted() {
        let mut state = State::new(&Snapshot {
            chats: vec![entry(PEER, 2, false), entry(GROUP, 5, true)],
            ..Snapshot::default()
        });
        assert_eq!(unread(&state), 2);

        // Unmuting a chat brings its unread messages back into the total.
        state.apply(&AppEvent::ChatListUpdated(entry(GROUP, 6, false)));
        assert_eq!(unread(&state), 8);
        // Reading a chat (here or on another device) drops its count.
        state.apply(&AppEvent::ChatListUpdated(entry(PEER, 0, false)));
        assert_eq!(unread(&state), 6);
        state.apply(&AppEvent::ChatListUpdated(entry(GROUP, 6, true)));
        assert_eq!(unread(&state), 0);

        state.apply(&AppEvent::ChatListUpdated(entry(GROUP, 1, false)));
        state.apply(&AppEvent::Domain(DomainEvent::ChatRemoved {
            chat: GROUP.parse().unwrap(),
        }));
        assert_eq!(unread(&state), 0);
    }
}
