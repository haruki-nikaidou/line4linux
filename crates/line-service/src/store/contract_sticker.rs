//! The [`StickerRepo`](super::StickerRepo) contract as tests, run against every
//! [`Store`](super::Store) implementation through [`sticker_contract_tests!`].

use line_core::{
    ChatId, ContentMetadata, ContentType, E2eeState, EmojiPackage, Message, MessageId, Mid,
    Profile, RECENT_STICKERS, Redacted, Sticker, StickerKind, StickerPackage, Timestamp,
};

use super::contract::TestStore;

/// Expands to one `#[tokio::test]` per sticker contract test. `$open` is an async fn
/// returning a guard (kept alive for the whole test) and a fresh, empty store.
macro_rules! sticker_contract_tests {
    ($open:path) => {
        $crate::store::contract_sticker::sticker_contract_tests!(
            @tests $open,
            owned_packages_keep_their_order_expire_and_are_replaced,
            a_reused_sticker_moves_to_the_front_of_recent_used,
            received_stickers_are_others_live_stickers_distinct_newest_first,
            recent_lists_stop_at_their_limit,
        );
    };
    (@tests $open:path, $($name:ident),* $(,)?) => {
        $(
            #[tokio::test]
            async fn $name() {
                let (_guard, store) = $open().await;
                $crate::store::contract_sticker::$name(store.clone()).await;
                $crate::store::contract::TestStore::close(&store).await;
            }
        )*
    };
}
pub(crate) use sticker_contract_tests;

fn at(millis: i64) -> Timestamp {
    Timestamp::from_millis(millis)
}

fn mid(prefix: char, n: u64) -> Mid {
    Mid::parse(&format!("{prefix}{n:032x}")).unwrap()
}

fn package(n: u32) -> StickerPackage {
    StickerPackage {
        package_id: format!("9000000{n}"),
        version: Some("1".into()),
        name: format!("スタンプ{n}"),
        kind: StickerKind::PopupSound,
        hash: Some(format!("hash{n}")),
        stickers: vec![format!("{n}01"), format!("{n}02")],
    }
}

fn emoji(n: u32) -> EmojiPackage {
    EmojiPackage {
        product_id: format!("{n:024x}"),
        version: Some(n),
        name: format!("絵文字{n}"),
        emojis: vec!["001".into(), "002".into()],
    }
}

fn sticker(n: u64) -> Sticker {
    Sticker {
        package_id: "90000001".into(),
        sticker_id: n.to_string(),
        version: Some("1".into()),
        text: None,
        option: Some("A".into()),
        hash: None,
    }
}

/// A message `n` at time `n` from `from` in the 1:1 chat with peer 2.
fn message(n: i64, from: &Mid, content: Option<&Sticker>) -> Message {
    let chat = ChatId::new(mid('u', 2)).unwrap();
    let mut metadata = ContentMetadata::new();
    if let Some(sticker) = content {
        metadata.set_sticker(sticker);
    }
    Message {
        id: MessageId::new(n).unwrap(),
        to: chat.mid().clone(),
        chat,
        from: from.clone(),
        created_at: at(n),
        content_type: if content.is_some() {
            ContentType::Sticker
        } else {
            ContentType::Text
        },
        text: content
            .is_none()
            .then(|| Redacted::new("テキスト".to_owned())),
        metadata,
        rich: None,
        related: None,
        reactions: Vec::new(),
        read_count: None,
        e2ee: E2eeState::Plain,
        unsent: false,
        client_msg_id: None,
    }
}

async fn set_me(store: &impl TestStore) -> Mid {
    let me = mid('u', 1);
    store
        .set_profile(Profile {
            mid: me.clone(),
            display_name: "デモ".into(),
            status_message: None,
            picture_path: None,
            region_code: Some("JP".into()),
        })
        .await
        .unwrap();
    me
}

pub(crate) async fn owned_packages_keep_their_order_expire_and_are_replaced(store: impl TestStore) {
    store
        .replace_sticker_packages(
            vec![
                (package(3), None),
                (package(1), Some(at(100))),
                (package(2), Some(at(300))),
            ],
            at(1),
        )
        .await
        .unwrap();
    store
        .replace_emoji_packages(vec![(emoji(2), Some(at(200))), (emoji(1), None)], at(1))
        .await
        .unwrap();
    let picker = store.picker(at(200)).await.unwrap();
    assert_eq!(picker.stickers, vec![package(3), package(2)]);
    assert_eq!(picker.emojis, vec![emoji(1)]);

    store
        .replace_sticker_packages(vec![(package(2), None)], at(2))
        .await
        .unwrap();
    store
        .replace_emoji_packages(Vec::new(), at(2))
        .await
        .unwrap();
    let picker = store.picker(at(200)).await.unwrap();
    assert_eq!(picker.stickers, vec![package(2)]);
    assert!(picker.emojis.is_empty());
}

pub(crate) async fn a_reused_sticker_moves_to_the_front_of_recent_used(store: impl TestStore) {
    store.record_sticker_use(&sticker(1), at(1)).await.unwrap();
    store.record_sticker_use(&sticker(2), at(2)).await.unwrap();
    store.record_sticker_use(&sticker(1), at(3)).await.unwrap();
    let picker = store.picker(at(10)).await.unwrap();
    assert_eq!(picker.recent_used, vec![sticker(1), sticker(2)]);
}

pub(crate) async fn received_stickers_are_others_live_stickers_distinct_newest_first(
    store: impl TestStore,
) {
    let peer = mid('u', 2);
    let me = mid('u', 1);
    store
        .upsert_message(message(1, &peer, Some(&sticker(1))))
        .await
        .unwrap();
    // Before a profile is stored, nothing counts as "from others".
    assert!(
        store
            .picker(at(10))
            .await
            .unwrap()
            .recent_received
            .is_empty()
    );

    set_me(&store).await;
    for message in [
        message(2, &me, Some(&sticker(2))),
        message(3, &peer, None),
        message(4, &peer, Some(&sticker(4))),
        message(5, &peer, Some(&sticker(1))),
        message(6, &peer, Some(&sticker(6))),
    ] {
        store.upsert_message(message).await.unwrap();
    }
    assert!(store.mark_unsent(MessageId::new(4).unwrap()).await.unwrap());
    let picker = store.picker(at(10)).await.unwrap();
    assert_eq!(picker.recent_received, vec![sticker(6), sticker(1)]);
}

pub(crate) async fn recent_lists_stop_at_their_limit(store: impl TestStore) {
    let peer = mid('u', 2);
    set_me(&store).await;
    let count = RECENT_STICKERS as u64 + 6;
    for n in 1..=count {
        let at_n = i64::try_from(n).unwrap();
        store
            .record_sticker_use(&sticker(n), at(at_n))
            .await
            .unwrap();
        store
            .upsert_message(message(at_n, &peer, Some(&sticker(n))))
            .await
            .unwrap();
    }
    let newest: Vec<Sticker> = (1..=count)
        .rev()
        .take(RECENT_STICKERS)
        .map(sticker)
        .collect();
    let picker = store.picker(at(1_000)).await.unwrap();
    assert_eq!(picker.recent_used, newest);
    assert_eq!(picker.recent_received, newest);
}
