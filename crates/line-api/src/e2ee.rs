//! Letter Sealing key RPCs: [`E2eeKeyApi`].
//!
//! Research: docs/src/prepare/line-api.md §4.6; docs/src/prepare/e2ee.md §4 (what a secondary
//! device must not do). The crypto is `line_protocol::e2ee`; caches and key selection are the
//! engine's.

use std::collections::BTreeMap;
use std::sync::Arc;

use async_trait::async_trait;
use bytes::Bytes;
use line_core::{ChatId, Mid};
use line_protocol::idl;

use crate::error::ApiError;

/// The E2EE key RPCs on TalkService (`/S4`). There is deliberately no
/// `registerE2EEPublicKey`: this client never registers or rotates identity keys (AGENTS.md
/// hard rule 6).
#[async_trait]
pub trait E2eeKeyApi: Send + Sync {
    /// `getE2EEPublicKeys`: our own registered public keys, to check the handed-over key.
    async fn get_own_public_keys(&self) -> Result<Vec<idl::E2EEPublicKey>, ApiError>;

    /// `getE2EEPublicKey(mid, keyVersion, keyId)`: a peer's key by the id found in chunks.
    async fn get_public_key(
        &self,
        mid: &Mid,
        key_version: i32,
        key_id: i32,
    ) -> Result<idl::E2EEPublicKey, ApiError>;

    /// `negotiateE2EEPublicKey(mid)`: a peer's current key and the sealable content types.
    async fn negotiate_public_key(&self, mid: &Mid)
    -> Result<idl::E2EENegotiationResult, ApiError>;

    /// `getLastE2EEPublicKeys(chatMid)`: the current key of every member of a group.
    async fn get_last_public_keys(
        &self,
        chat: &ChatId,
    ) -> Result<BTreeMap<Mid, idl::E2EEPublicKey>, ApiError>;

    /// `getE2EEGroupSharedKey(keyVersion, chatMid, groupKeyId)`: a group key by id, wrapped
    /// for our key.
    async fn get_group_shared_key(
        &self,
        chat: &ChatId,
        key_version: i32,
        group_key_id: i32,
    ) -> Result<idl::E2EEGroupSharedKey, ApiError>;

    /// `getLastE2EEGroupSharedKey(keyVersion, chatMid)`: the current group key.
    async fn get_last_group_shared_key(
        &self,
        chat: &ChatId,
        key_version: i32,
    ) -> Result<idl::E2EEGroupSharedKey, ApiError>;

    /// `registerE2EEGroupKey`: creates or rotates a group key (after
    /// `E2EE_RECREATE_GROUP_KEY`, 99).
    async fn register_group_key(
        &self,
        registration: GroupKeyRegistration,
    ) -> Result<idl::E2EEGroupSharedKey, ApiError>;
}

/// One client shared by several users (the key store, the send queue, the sync decoder).
#[async_trait]
impl<T: E2eeKeyApi + ?Sized> E2eeKeyApi for Arc<T> {
    async fn get_own_public_keys(&self) -> Result<Vec<idl::E2EEPublicKey>, ApiError> {
        (**self).get_own_public_keys().await
    }

    async fn get_public_key(
        &self,
        mid: &Mid,
        key_version: i32,
        key_id: i32,
    ) -> Result<idl::E2EEPublicKey, ApiError> {
        (**self).get_public_key(mid, key_version, key_id).await
    }

    async fn negotiate_public_key(
        &self,
        mid: &Mid,
    ) -> Result<idl::E2EENegotiationResult, ApiError> {
        (**self).negotiate_public_key(mid).await
    }

    async fn get_last_public_keys(
        &self,
        chat: &ChatId,
    ) -> Result<BTreeMap<Mid, idl::E2EEPublicKey>, ApiError> {
        (**self).get_last_public_keys(chat).await
    }

    async fn get_group_shared_key(
        &self,
        chat: &ChatId,
        key_version: i32,
        group_key_id: i32,
    ) -> Result<idl::E2EEGroupSharedKey, ApiError> {
        (**self)
            .get_group_shared_key(chat, key_version, group_key_id)
            .await
    }

    async fn get_last_group_shared_key(
        &self,
        chat: &ChatId,
        key_version: i32,
    ) -> Result<idl::E2EEGroupSharedKey, ApiError> {
        (**self).get_last_group_shared_key(chat, key_version).await
    }

    async fn register_group_key(
        &self,
        registration: GroupKeyRegistration,
    ) -> Result<idl::E2EEGroupSharedKey, ApiError> {
        (**self).register_group_key(registration).await
    }
}

/// Arguments of `registerE2EEGroupKey`: one wrapped copy of the new group key per member key.
/// `members`, `key_ids` and `encrypted_shared_keys` are parallel lists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroupKeyRegistration {
    /// Key version (`keyVersion`).
    pub key_version: i32,
    /// The group.
    pub chat: ChatId,
    /// Member mids.
    pub members: Vec<Mid>,
    /// Each member's key id.
    pub key_ids: Vec<i32>,
    /// The group key wrapped for each member's key.
    pub encrypted_shared_keys: Vec<Bytes>,
}
