//! The [`MediaRepo`](super::MediaRepo) contract as tests, run against every
//! [`Store`](super::Store) implementation through [`media_contract_tests!`].

use line_core::{
    ChatId, ContentMetadata, ContentType, E2eeState, Message, MessageId, Mid, Redacted, Timestamp,
};

use super::contract::TestStore;
use super::{AttachmentKind, AttachmentRecord, CacheKind, StoreError};

/// Expands to one `#[tokio::test]` per media contract test. `$open` is an async fn returning
/// a guard (kept alive for the whole test) and a fresh, empty store.
macro_rules! media_contract_tests {
    ($open:path) => {
        $crate::store::contract_media::media_contract_tests!(
            @tests $open,
            attachments_need_their_message_replace_and_go_with_the_chat,
            cache_index_totals_and_orders_by_last_access,
            removing_a_cache_entry_clears_the_attachment_paths_on_it,
        );
    };
    (@tests $open:path, $($name:ident),* $(,)?) => {
        $(
            #[tokio::test]
            async fn $name() {
                let (_guard, store) = $open().await;
                $crate::store::contract_media::$name(store.clone()).await;
                $crate::store::contract::TestStore::close(&store).await;
            }
        )*
    };
}
pub(crate) use media_contract_tests;

fn chat() -> ChatId {
    ChatId::new(Mid::parse(&format!("c{:032x}", 1)).unwrap()).unwrap()
}

fn id(n: i64) -> MessageId {
    MessageId::new(n).unwrap()
}

fn image_message(n: i64) -> Message {
    let peer = Mid::parse(&format!("u{:032x}", 2)).unwrap();
    Message {
        id: id(n),
        chat: chat(),
        from: peer,
        to: chat().mid().clone(),
        created_at: Timestamp::from_millis(n),
        content_type: ContentType::Image,
        text: None,
        metadata: ContentMetadata::new(),
        rich: None,
        related: None,
        reactions: Vec::new(),
        read_count: None,
        e2ee: E2eeState::Plain,
        unsent: false,
        client_msg_id: None,
    }
}

fn record(n: i64, local: Option<&str>, thumb: Option<&str>) -> AttachmentRecord {
    AttachmentRecord {
        message: id(n),
        kind: AttachmentKind::Image,
        obs_oid: Some(n.to_string()),
        obs_service: Some("m".to_owned()),
        size: Some(1234),
        file_name: Some(Redacted::new("写真.jpg".to_owned())),
        local_path: local.map(str::to_owned),
        thumb_path: thumb.map(str::to_owned),
    }
}

pub(crate) async fn attachments_need_their_message_replace_and_go_with_the_chat(
    store: impl TestStore,
) {
    assert_eq!(
        store.upsert_attachment(record(1, None, None)).await,
        Err(StoreError::NotFound)
    );
    store.upsert_message(image_message(1)).await.unwrap();
    store
        .upsert_attachment(record(1, None, Some("thumbs/a.jpg")))
        .await
        .unwrap();
    assert_eq!(
        store.attachment(id(1)).await.unwrap(),
        Some(record(1, None, Some("thumbs/a.jpg")))
    );

    let mut replaced = record(1, Some("media/b.jpg"), None);
    replaced.kind = AttachmentKind::Video;
    replaced.size = None;
    replaced.file_name = None;
    store.upsert_attachment(replaced.clone()).await.unwrap();
    assert_eq!(store.attachment(id(1)).await.unwrap(), Some(replaced));
    assert_eq!(store.attachment(id(2)).await.unwrap(), None);

    // A message upsert keeps the attachment; removing the chat drops it with the message.
    store.upsert_message(image_message(1)).await.unwrap();
    assert!(store.attachment(id(1)).await.unwrap().is_some());
    store.remove_chat(&chat()).await.unwrap();
    assert_eq!(store.attachment(id(1)).await.unwrap(), None);
}

pub(crate) async fn cache_index_totals_and_orders_by_last_access(store: impl TestStore) {
    let at = Timestamp::from_millis;
    assert_eq!(store.cache_total().await.unwrap(), 0);
    assert_eq!(store.oldest_cache_entry().await.unwrap(), None);

    store
        .touch_cache("media/a.jpg", CacheKind::Media, 10, at(1))
        .await
        .unwrap();
    store
        .touch_cache("stickers/b.png", CacheKind::Sticker, 20, at(2))
        .await
        .unwrap();
    store
        .touch_cache("avatars/c.jpg", CacheKind::Avatar, 30, at(3))
        .await
        .unwrap();
    assert_eq!(store.cache_total().await.unwrap(), 60);
    assert_eq!(
        store.oldest_cache_entry().await.unwrap(),
        Some(("media/a.jpg".to_owned(), 10))
    );

    // A touch moves the entry to the back and replaces its size.
    store
        .touch_cache("media/a.jpg", CacheKind::Media, 15, at(4))
        .await
        .unwrap();
    assert_eq!(store.cache_total().await.unwrap(), 65);
    assert_eq!(
        store.oldest_cache_entry().await.unwrap(),
        Some(("stickers/b.png".to_owned(), 20))
    );

    store.remove_cache_entry("stickers/b.png").await.unwrap();
    assert_eq!(store.cache_total().await.unwrap(), 45);
    assert_eq!(
        store.oldest_cache_entry().await.unwrap(),
        Some(("avatars/c.jpg".to_owned(), 30))
    );
}

pub(crate) async fn removing_a_cache_entry_clears_the_attachment_paths_on_it(
    store: impl TestStore,
) {
    let at = Timestamp::from_millis;
    store.upsert_message(image_message(1)).await.unwrap();
    store.upsert_message(image_message(2)).await.unwrap();
    store
        .upsert_attachment(record(1, Some("media/a.jpg"), Some("thumbs/a.jpg")))
        .await
        .unwrap();
    store
        .upsert_attachment(record(2, Some("media/b.jpg"), None))
        .await
        .unwrap();
    for (path, kind) in [
        ("media/a.jpg", CacheKind::Media),
        ("thumbs/a.jpg", CacheKind::Thumb),
        ("media/b.jpg", CacheKind::Media),
    ] {
        store.touch_cache(path, kind, 1, at(1)).await.unwrap();
    }

    store.remove_cache_entry("media/a.jpg").await.unwrap();
    assert_eq!(
        store.attachment(id(1)).await.unwrap(),
        Some(record(1, None, Some("thumbs/a.jpg")))
    );
    store.remove_cache_entry("thumbs/a.jpg").await.unwrap();
    assert_eq!(
        store.attachment(id(1)).await.unwrap(),
        Some(record(1, None, None))
    );
    // Other attachments keep their paths.
    assert_eq!(
        store.attachment(id(2)).await.unwrap(),
        Some(record(2, Some("media/b.jpg"), None))
    );
    assert_eq!(store.cache_total().await.unwrap(), 1);
}
