//! Which chats the sidebar shows for a search text, and moving the selection through them.

use line_core::{ChatId, ChatListEntry};

/// The chats whose name contains `query` (case-insensitive), as indices into `chats`.
pub fn filter_chats(chats: &[ChatListEntry], query: &str) -> Vec<usize> {
    let query = query.to_lowercase();
    chats
        .iter()
        .enumerate()
        .filter(|(_, entry)| query.is_empty() || entry.name.to_lowercase().contains(&query))
        .map(|(ix, _)| ix)
        .collect()
}

/// The chat `delta` rows away from `selected` in `order`, clamped to the ends; the first
/// row when nothing (or a chat outside `order`) is selected.
pub fn step(order: &[&ChatId], selected: Option<&ChatId>, delta: isize) -> Option<usize> {
    let last = order.len().checked_sub(1)?;
    let Some(current) = selected.and_then(|s| order.iter().position(|c| *c == s)) else {
        return Some(0);
    };
    Some(current.saturating_add_signed(delta).min(last))
}

#[cfg(test)]
mod tests {
    use line_core::{ChatEncryption, Timestamp};

    use super::*;

    fn entry(n: u8, name: &str) -> ChatListEntry {
        ChatListEntry {
            chat: ChatId::parse(&format!("c{n:032x}")).unwrap(),
            name: name.to_owned(),
            has_picture: false,
            last_message: None,
            unread: 0,
            encryption: ChatEncryption::Sealed,
            muted: false,
            favorite: false,
            last_activity: Timestamp::from_millis(0),
        }
    }

    #[test]
    fn filters_names_case_insensitively() {
        let chats = [
            entry(1, "読書会"),
            entry(2, "Board Games"),
            entry(3, "料理クラブ"),
        ];
        assert_eq!(filter_chats(&chats, ""), [0, 1, 2]);
        assert_eq!(filter_chats(&chats, "board"), [1]);
        assert_eq!(filter_chats(&chats, "クラブ"), [2]);
        assert!(filter_chats(&chats, "ハイキング").is_empty());
    }

    #[test]
    fn steps_clamp_at_the_ends() {
        let chats = [entry(1, "a"), entry(2, "b"), entry(3, "c")];
        let order: Vec<&ChatId> = chats.iter().map(|e| &e.chat).collect();
        assert_eq!(step(&order, None, 1), Some(0));
        assert_eq!(step(&order, Some(&chats[0].chat), 1), Some(1));
        assert_eq!(step(&order, Some(&chats[2].chat), 1), Some(2));
        assert_eq!(step(&order, Some(&chats[0].chat), -1), Some(0));
        // A selection hidden by the filter starts over at the top.
        assert_eq!(step(&order[1..], Some(&chats[0].chat), 1), Some(0));
        assert_eq!(step(&[], None, 1), None);
    }
}
