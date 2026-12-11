//! [`KeyPipeline`]: the receive pipeline that opens sealed messages (`e2ee.md` §18 receive
//! steps 1–7, §7.4 key selection).

use line_api::E2eeKeyApi;
use line_core::objects::content::keys;
use line_core::{
    ChatId, ChatKind, ContentMetadata, DecryptFailure, E2eeState, MessageId, Mid, Redacted,
};
use line_protocol::e2ee::{
    E2eeError, Envelope, Payload, SealVersion, SealedChunks, Secret32, decode_payload,
    detect_version, group_shared_secret, group_shared_secret_unclamped, open_v1, open_v2, x25519,
};
use line_protocol::idl;
use tracing::{debug, warn};

use super::KeyStore;
use super::keystore::{Lookup, now};
use crate::store::{ReplayCheck, Store};
use crate::sync::{Opened, ReceivePipeline, SyncError};

/// Opens sealed messages with the keys of a [`KeyStore`]
/// ([`KeyStore::pipeline`]). Clones share the store.
pub struct KeyPipeline<A, S> {
    pub(super) keys: KeyStore<A, S>,
}

impl<A, S> Clone for KeyPipeline<A, S> {
    fn clone(&self) -> Self {
        KeyPipeline {
            keys: self.keys.clone(),
        }
    }
}

impl<A: E2eeKeyApi, S: Store> ReceivePipeline for KeyPipeline<A, S> {
    async fn open(&mut self, message: &idl::Message) -> Result<Option<Opened>, SyncError> {
        Ok(match self.keys.open(message).await? {
            Ok(opened) => opened,
            Err(reason) => {
                debug!(message = ?message.id, ?reason, "a sealed message cannot be opened");
                Some(Opened {
                    e2ee: E2eeState::CannotDecrypt { reason },
                    text: None,
                    metadata: ContentMetadata::new(),
                })
            }
        })
    }
}

/// The value of a [`Lookup`], or its lasting failure as the result of the enclosing lookup.
macro_rules! found {
    ($lookup:expr) => {
        match $lookup {
            Ok(value) => value,
            Err(failure) => return Ok(Err(failure)),
        }
    };
}

/// The key a peer's message is checked against for TOFU: who, which key id, which key.
type PeerKey = (Mid, line_protocol::e2ee::KeyId, [u8; 32]);

impl<A: E2eeKeyApi, S: Store> KeyStore<A, S> {
    /// Opens `wire`: `Ok(Ok(None))` drops a possible replay, `Ok(Err(_))` is a message that
    /// cannot be opened.
    async fn open(&self, wire: &idl::Message) -> Lookup<Option<Opened>> {
        use DecryptFailure::{AuthenticationFailed, Malformed, UnsupportedVersion};

        // Step 1: the chunks and the version.
        let wire_chunks: Vec<Vec<u8>> = wire
            .chunks
            .iter()
            .flatten()
            .take(5)
            .map(|chunk| chunk.to_vec())
            .collect();
        let sealed = found!(SealedChunks::from_wire(&wire_chunks).map_err(|_| Malformed));
        let e2ee_version = wire
            .content_metadata
            .as_ref()
            .and_then(|metadata| metadata.get(keys::E2EE_VERSION))
            .map(String::as_str);
        let version = found!(detect_version(e2ee_version, &sealed).map_err(|_| UnsupportedVersion));
        let (sender_key_id, receiver_key_id) = found!(sealed.key_ids().map_err(|_| Malformed));

        let me = &self.inner.me;
        // The server may leave `from` out of our own messages.
        let from = match wire.from.as_deref() {
            None => me.clone(),
            Some(from) => found!(Mid::parse(from).map_err(|_| Malformed)),
        };
        let to = found!(
            wire.to
                .as_deref()
                .and_then(|to| Mid::parse(to).ok())
                .ok_or(Malformed)
        );
        let id = found!(
            wire.id
                .as_deref()
                .and_then(|id| id.parse::<MessageId>().ok())
                .ok_or(Malformed)
        );
        let chat = found!(ChatId::for_message(&from, &to, me).map_err(|_| Malformed));
        let content_type = wire.content_type.map_or(0, |ty| ty.0);

        // Steps 2–3: the keys.
        let (secrets, peer) = found!(
            self.secrets(&chat, &from, &to, sender_key_id, receiver_key_id)
                .await?
        );

        // Steps 4–5: open, then parse the payload.
        let envelope = Envelope {
            to: to.as_str(),
            from: from.as_str(),
            sender_key_id,
            receiver_key_id,
            content_type,
        };
        let mut failure = AuthenticationFailed;
        let mut plaintext = None;
        for secret in &secrets {
            let opened = match version {
                SealVersion::V2 => open_v2(secret, &envelope, &sealed),
                SealVersion::V1 => open_v1(secret, &sealed),
            };
            match opened {
                Ok(opened) => {
                    plaintext = Some(opened);
                    break;
                }
                Err(E2eeError::AuthenticationFailed) => {}
                Err(_) => failure = Malformed,
            }
        }
        let plaintext = found!(plaintext.ok_or(failure));
        let payload = found!(decode_payload(content_type, &plaintext).map_err(|_| Malformed));
        drop(plaintext);

        // Step 6: replay, only for a message that opened.
        let store = &self.inner.store;
        let salt = &wire_chunks[0];
        if store.check_replay(&chat, &from, salt, id, now()).await? == ReplayCheck::Replay {
            warn!(chat = %chat, message = %id, "dropping a possible replay");
            return Ok(Ok(None));
        }

        let mut metadata = ContentMetadata::new();
        let text = match payload {
            Payload::Text { text, replace } => {
                if let Some(replace) = replace {
                    metadata.insert(keys::REPLACE, replace.to_string());
                }
                Some(Redacted::new(text))
            }
            // A plain location travels in `Message.location`, which the domain message does
            // not keep; the sealed one gets the same: its content type only.
            Payload::Location(_) => None,
            Payload::Media {
                key_material,
                file_name,
            } => {
                store.put_media_key(id, &key_material).await?;
                if let Some(name) = file_name {
                    metadata.insert(keys::FILE_NAME, name);
                }
                None
            }
        };

        // Step 7: TOFU on the peer's key.
        if let Some((peer, key_id, public)) = peer {
            self.observe_key(&peer, key_id, &public).await?;
        }

        Ok(Ok(Some(Opened {
            e2ee: E2eeState::Sealed(match version {
                SealVersion::V1 => line_core::SealVersion::V1,
                SealVersion::V2 => line_core::SealVersion::V2,
            }),
            text,
            metadata,
        })))
    }

    /// The secrets to try for a message of `chat` (§7.4), and the peer key it was sealed
    /// with or for, when that is not ours.
    async fn secrets(
        &self,
        chat: &ChatId,
        from: &Mid,
        to: &Mid,
        sender_key_id: line_protocol::e2ee::KeyId,
        receiver_key_id: line_protocol::e2ee::KeyId,
    ) -> Lookup<(Vec<Secret32>, Option<PeerKey>)> {
        let malformed = |_| DecryptFailure::Malformed;
        let me = &self.inner.me;
        if chat.kind() == ChatKind::Peer {
            // Received: our key `receiverKeyId` and the sender's `senderKeyId`; our own
            // (another device, history): our `senderKeyId` and the peer's `receiverKeyId`.
            let (own_id, peer, peer_id) = if from == me {
                (sender_key_id, to, receiver_key_id)
            } else {
                (receiver_key_id, from, sender_key_id)
            };
            let private = found!(self.own_key(own_id));
            let public = found!(self.public_key(peer, peer_id).await?);
            let secret = found!(x25519(&private.private, &public).map_err(malformed));
            return Ok(Ok((vec![secret], Some((peer.clone(), peer_id, public)))));
        }
        let group_key = found!(self.group_key(chat, receiver_key_id).await?);
        let sender = found!(self.public_key(from, sender_key_id).await?);
        // Legacy unclamped group keys first, then the standard secret (e2ee.md §4.5).
        let mut secrets = Vec::with_capacity(2);
        if let Some(secret) =
            found!(group_shared_secret_unclamped(&group_key, &sender).map_err(malformed))
        {
            secrets.push(secret);
        }
        secrets.push(found!(
            group_shared_secret(&group_key, &sender).map_err(malformed)
        ));
        let peer = (from != me).then(|| (from.clone(), sender_key_id, sender));
        Ok(Ok((secrets, peer)))
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use bytes::Bytes;
    use line_api::ApiError;
    use line_api::fake::ApiCall;
    use line_core::{DomainEvent, Timestamp};
    use line_protocol::e2ee::{KeyId, KeyPair, generate_group_key};

    use super::*;
    use crate::e2ee::keystore::testing::*;
    use crate::e2ee::{SealKey, fingerprint, seal};
    use crate::store::{E2eeRepo as _, MediaKeyRepo as _};

    const AT: i64 = 1_700_000_000_000;

    fn text(text: &str) -> Payload {
        Payload::Text {
            text: text.into(),
            replace: None,
        }
    }

    fn not_found() -> ApiError {
        ApiError::NotFound {
            code: idl::ErrorCode::NOT_FOUND,
        }
    }

    /// `payload` sealed by `from` for `to` with `secret` and key ids `(sender, receiver)`.
    #[allow(clippy::too_many_arguments)]
    fn sealed(
        id: i64,
        from: &Mid,
        to: &Mid,
        version: SealVersion,
        secret: Secret32,
        (sender_key_id, receiver_key_id): (KeyId, KeyId),
        content_type: i32,
        payload: &Payload,
    ) -> idl::Message {
        let key = SealKey {
            version,
            secret,
            sender_key_id,
            receiver_key_id,
            allowed_types: Default::default(),
        };
        let chunks = seal(&key, 1, to.as_str(), from.as_str(), content_type, payload).unwrap();
        let e2ee_version = match version {
            SealVersion::V1 => "1",
            SealVersion::V2 => "2",
        };
        idl::Message {
            from: Some(from.to_string()),
            to: Some(to.to_string()),
            id: Some(id.to_string()),
            created_time: Some(AT),
            content_type: Some(idl::ContentType(content_type)),
            content_metadata: Some(BTreeMap::from([
                ("e2eeVersion".to_owned(), e2ee_version.to_owned()),
                ("contentType".to_owned(), content_type.to_string()),
            ])),
            chunks: Some(chunks.into_iter().map(Bytes::from).collect()),
            ..idl::Message::default()
        }
    }

    /// A v2 message from `peer` (its key `peer_key`) to us, sealed for our key `ours`.
    fn from_peer(
        id: i64,
        peer: &Mid,
        peer_key: &KeyPair,
        ours: KeyId,
        payload: &Payload,
    ) -> idl::Message {
        let secret = x25519(&peer_key.private, &our_key(ours).public).unwrap();
        let ids = (peer_key.key_id, ours);
        sealed(id, peer, &me(), SealVersion::V2, secret, ids, 0, payload)
    }

    async fn open(h: &Harness, message: &idl::Message) -> Option<Opened> {
        h.keys.pipeline().open(message).await.unwrap()
    }

    async fn failure(h: &Harness, message: &idl::Message) -> DecryptFailure {
        match open(h, message).await.unwrap().e2ee {
            E2eeState::CannotDecrypt { reason } => reason,
            other => panic!("opened: {other:?}"),
        }
    }

    fn text_of(opened: &Opened) -> &str {
        opened.text.as_ref().unwrap().expose()
    }

    /// Peer keys are fetched by exact `(mid, keyId)` and cached per mid: a second message
    /// needs no fetch, another peer's key 5 is not the first peer's key 5 (linejs
    /// `publickey_cache.test.ts`).
    #[tokio::test]
    async fn peer_sealed_text_opens_with_keys_cached_by_mid_and_key_id() {
        let h = Harness::new(Some(our_keys()));
        let (a, b) = ((user(1), pair(5, 0x21)), (user(2), pair(5, 0x22)));
        h.api.script(|s| {
            s.get_public_key.extend([Ok(wire(&a.1)), Ok(wire(&b.1))]);
        });
        let replace = serde_json::json!({"sticon": {"resources": []}});
        let payload = Payload::Text {
            text: "やあ".into(),
            replace: Some(replace.clone()),
        };

        let opened = open(&h, &from_peer(10, &a.0, &a.1, 2, &payload))
            .await
            .unwrap();
        assert_eq!(opened.e2ee, E2eeState::Sealed(line_core::SealVersion::V2));
        assert_eq!(text_of(&opened), "やあ");
        let stored_replace = opened.metadata.get(keys::REPLACE).unwrap();
        assert_eq!(stored_replace, replace.to_string());

        let again = open(&h, &from_peer(11, &a.0, &a.1, 2, &text("二通目"))).await;
        assert_eq!(text_of(&again.unwrap()), "二通目");
        let other = open(&h, &from_peer(12, &b.0, &b.1, 2, &text("別の人"))).await;
        assert_eq!(text_of(&other.unwrap()), "別の人");

        let fetch = |mid: &Mid| ApiCall::GetPublicKey {
            mid: mid.clone(),
            key_version: 1,
            key_id: 5,
        };
        assert_eq!(h.api.take_calls(), [fetch(&a.0), fetch(&b.0)]);
    }

    /// Our own message from another device opens with our key `senderKeyId` (an older
    /// generation here) and the peer's `receiverKeyId` (linejs #88), here as v1.
    #[tokio::test]
    async fn own_message_opens_with_our_sender_key_and_the_peer_receiver_key() {
        let h = Harness::new(Some(our_keys()));
        let (peer, peer_key) = (user(1), pair(5, 0x21));
        h.api
            .script(|s| s.get_public_key.push_back(Ok(wire(&peer_key))));
        let secret = x25519(&our_key(1).private, &peer_key.public).unwrap();
        let message = sealed(
            10,
            &me(),
            &peer,
            SealVersion::V1,
            secret,
            (1, 5),
            0,
            &text("送信済み"),
        );

        let opened = open(&h, &message).await.unwrap();
        assert_eq!(opened.e2ee, E2eeState::Sealed(line_core::SealVersion::V1));
        assert_eq!(text_of(&opened), "送信済み");
        assert_eq!(h.calls(), ["get_public_key"]);
    }

    /// Group keys are cached per generation: generation 3 does not answer for 4, and each
    /// is fetched by its id once (linejs `group_key_selection.test.ts`).
    #[tokio::test]
    async fn group_messages_open_with_the_generation_they_name() {
        let h = Harness::new(Some(our_keys()));
        let (creator, creator_key) = (user(1), pair(5, 0x21));
        let (three, four) = (generate_group_key().unwrap(), generate_group_key().unwrap());
        h.api.script(|s| {
            s.get_group_shared_key.extend([
                Ok(shared_key(3, &three, (&creator, &creator_key), &our_key(2))),
                Ok(shared_key(4, &four, (&creator, &creator_key), &our_key(2))),
            ]);
            s.get_public_key.push_back(Ok(wire(&creator_key)));
        });
        let message = |id: i64, generation: KeyId, key: &Secret32| {
            let secret = group_shared_secret(key, &creator_key.public).unwrap();
            let ids = (creator_key.key_id, generation);
            let to = group().mid().clone();
            sealed(
                id,
                &creator,
                &to,
                SealVersion::V2,
                secret,
                ids,
                0,
                &text("グループ"),
            )
        };

        for (id, generation, key) in [(10, 3, &three), (11, 4, &four), (12, 3, &three)] {
            let opened = open(&h, &message(id, generation, key)).await.unwrap();
            assert_eq!(text_of(&opened), "グループ");
        }
        let fetch = |group_key_id| ApiCall::GetGroupSharedKey {
            chat: group(),
            key_version: 2,
            group_key_id,
        };
        let calls = h.api.take_calls();
        assert_eq!(calls.len(), 3);
        assert_eq!((&calls[0], &calls[2]), (&fetch(3), &fetch(4)));
    }

    #[tokio::test]
    async fn each_failure_is_its_own_state() {
        let h = Harness::new(Some(our_keys()));
        let (peer, peer_key) = (user(1), pair(5, 0x21));
        let at = Timestamp::from_millis(AT);
        h.store
            .put_peer_key(&peer, 5, &peer_key.public, at)
            .await
            .unwrap();
        let any_secret = || Secret32::from_bytes([1; 32]);

        let mut tampered = from_peer(10, &peer, &peer_key, 2, &text("改ざん"));
        let chunks = tampered.chunks.as_mut().unwrap();
        let mut tag = chunks[1].to_vec();
        *tag.last_mut().unwrap() ^= 1;
        chunks[1] = tag.into();
        assert_eq!(
            failure(&h, &tampered).await,
            DecryptFailure::AuthenticationFailed
        );

        // A key id we never had and that is not newer than ours: no "latest key" fallback.
        let unknown_ours = sealed(
            11,
            &peer,
            &me(),
            SealVersion::V2,
            any_secret(),
            (5, 0),
            0,
            &text("x"),
        );
        assert_eq!(
            failure(&h, &unknown_ours).await,
            DecryptFailure::UnknownKeyId
        );

        h.api.script(|s| {
            s.get_public_key.push_back(Err(not_found()));
            s.get_group_shared_key.push_back(Err(not_found()));
        });
        let unknown_peer = sealed(
            12,
            &peer,
            &me(),
            SealVersion::V2,
            any_secret(),
            (9, 2),
            0,
            &text("x"),
        );
        assert_eq!(failure(&h, &unknown_peer).await, DecryptFailure::MissingKey);
        let to = group().mid().clone();
        let no_group_key = sealed(
            13,
            &peer,
            &to,
            SealVersion::V2,
            any_secret(),
            (5, 8),
            0,
            &text("x"),
        );
        assert_eq!(failure(&h, &no_group_key).await, DecryptFailure::MissingKey);

        let mut future_version = from_peer(14, &peer, &peer_key, 2, &text("x"));
        let metadata = future_version.content_metadata.as_mut().unwrap();
        metadata.insert("e2eeVersion".into(), "3".into());
        assert_eq!(
            failure(&h, &future_version).await,
            DecryptFailure::UnsupportedVersion
        );

        // v1 does not authenticate the content type: a text payload under FILE (14).
        let secret = x25519(&peer_key.private, &our_key(2).public).unwrap();
        let wrong_payload = sealed(
            15,
            &peer,
            &me(),
            SealVersion::V1,
            secret,
            (5, 2),
            14,
            &text("x"),
        );
        assert_eq!(failure(&h, &wrong_payload).await, DecryptFailure::Malformed);

        let mut no_key_ids = from_peer(16, &peer, &peer_key, 2, &text("x"));
        no_key_ids.chunks.as_mut().unwrap()[3] = Bytes::new();
        assert_eq!(failure(&h, &no_key_ids).await, DecryptFailure::Malformed);

        let without_keychain = Harness::new(None);
        let message = from_peer(17, &peer, &peer_key, 2, &text("x"));
        assert_eq!(
            failure(&without_keychain, &message).await,
            DecryptFailure::MissingKey
        );
    }

    /// A message for a key of ours newer than the handed-over one means the phone replaced
    /// it: re-login notice, once.
    #[tokio::test]
    async fn a_newer_own_key_is_reported_once() {
        let mut h = Harness::new(Some(our_keys()));
        let peer = user(1);
        let secret = Secret32::from_bytes([1; 32]);
        for id in [10, 11] {
            let message = sealed(
                id,
                &peer,
                &me(),
                SealVersion::V2,
                secret.clone(),
                (5, 3),
                0,
                &text("x"),
            );
            assert_eq!(failure(&h, &message).await, DecryptFailure::UnknownKeyId);
        }
        assert_eq!(h.events(), [DomainEvent::OwnKeyChanged]);
    }

    /// A salt seen with another message is dropped as a possible replay, so it is never
    /// stored; the same message fetched again is not a replay.
    #[tokio::test]
    async fn replayed_salt_is_dropped_but_a_refetch_is_not() {
        let h = Harness::new(Some(our_keys()));
        let (peer, peer_key) = (user(1), pair(5, 0x21));
        let at = Timestamp::from_millis(AT);
        h.store
            .put_peer_key(&peer, 5, &peer_key.public, at)
            .await
            .unwrap();

        let message = from_peer(10, &peer, &peer_key, 2, &text("一度だけ"));
        assert!(open(&h, &message).await.is_some());
        assert!(open(&h, &message).await.is_some());

        let mut replayed = message.clone();
        replayed.id = Some("11".into());
        let (me, mut pipeline) = (me(), h.keys.pipeline());
        let stored = crate::sync::decode::wire_message(&me, &mut pipeline, replayed, false, at);
        assert_eq!(stored.await.unwrap(), None);
    }

    /// TOFU: the first key is trusted silently; a newer key id emits exactly one
    /// `KeyChanged` with its fingerprint; older messages change nothing.
    #[tokio::test]
    async fn rotated_peer_key_emits_one_key_changed() {
        let mut h = Harness::new(Some(our_keys()));
        let (peer, old, new) = (user(1), pair(5, 0x21), pair(6, 0x23));
        let at = Timestamp::from_millis(AT);
        for key in [&old, &new] {
            h.store
                .put_peer_key(&peer, key.key_id, &key.public, at)
                .await
                .unwrap();
        }

        open(&h, &from_peer(10, &peer, &old, 2, &text("1")))
            .await
            .unwrap();
        assert!(h.events().is_empty());
        for (id, key) in [(11, &new), (12, &new), (13, &old)] {
            open(&h, &from_peer(id, &peer, key, 2, &text("x")))
                .await
                .unwrap();
        }
        let events = h.events();
        let [
            DomainEvent::KeyChanged {
                mid,
                fingerprint: Some(shown),
            },
        ] = events.as_slice()
        else {
            panic!("expected one KeyChanged: {events:?}");
        };
        assert_eq!((mid, shown), (&peer, &fingerprint(&new.public)));
        let groups: Vec<&str> = shown.0.split(' ').collect();
        assert_eq!(groups.len(), 16);
        assert!(groups.iter().all(|g| {
            g.len() == 4
                && g.bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        }));
    }

    #[tokio::test]
    async fn sealed_media_stores_its_key_material_and_file_name() {
        let h = Harness::new(Some(our_keys()));
        let (peer, peer_key) = (user(1), pair(5, 0x21));
        let at = Timestamp::from_millis(AT);
        h.store
            .put_peer_key(&peer, 5, &peer_key.public, at)
            .await
            .unwrap();
        let payload = Payload::Media {
            key_material: Secret32::from_bytes([9; 32]),
            file_name: Some("議事録.pdf".into()),
        };
        let secret = x25519(&peer_key.private, &our_key(2).public).unwrap();
        let message = sealed(
            10,
            &peer,
            &me(),
            SealVersion::V2,
            secret,
            (5, 2),
            14,
            &payload,
        );

        let opened = open(&h, &message).await.unwrap();
        assert_eq!(opened.text, None);
        assert_eq!(opened.metadata.get(keys::FILE_NAME), Some("議事録.pdf"));
        assert!(opened.metadata.get("keyMaterial").is_none());
        let id = MessageId::new(10).unwrap();
        let key_material = h.store.media_key(id).await.unwrap().unwrap();
        assert_eq!(key_material.expose(), &[9; 32]);
    }
}
