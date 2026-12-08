//! Letter Sealing key RPCs: [`E2eeKeyApi`].
//!
//! Research: docs/src/prepare/line-api.md §4.6; docs/src/prepare/e2ee.md §4 (what a secondary
//! device must not do). The crypto is `line_protocol::e2ee`; caches and key selection are the
//! engine's.

use std::collections::BTreeMap;

use bytes::Bytes;
use line_core::{ChatId, Mid};
use line_protocol::idl;

use crate::error::ApiError;

/// The E2EE key RPCs on TalkService (`/S4`). There is deliberately no
/// `registerE2EEPublicKey`: this client never registers or rotates identity keys (AGENTS.md
/// hard rule 6).
pub trait E2eeKeyApi: Send + Sync {
    /// `getE2EEPublicKeys`: our own registered public keys, to check the handed-over key.
    fn get_own_public_keys(
        &self,
    ) -> impl Future<Output = Result<Vec<idl::E2EEPublicKey>, ApiError>> + Send;

    /// `getE2EEPublicKey(mid, keyVersion, keyId)`: a peer's key by the id found in chunks.
    fn get_public_key(
        &self,
        mid: &Mid,
        key_version: i32,
        key_id: i32,
    ) -> impl Future<Output = Result<idl::E2EEPublicKey, ApiError>> + Send;

    /// `negotiateE2EEPublicKey(mid)`: a peer's current key and the sealable content types.
    fn negotiate_public_key(
        &self,
        mid: &Mid,
    ) -> impl Future<Output = Result<idl::E2EENegotiationResult, ApiError>> + Send;

    /// `getLastE2EEPublicKeys(chatMid)`: the current key of every member of a group.
    fn get_last_public_keys(
        &self,
        chat: &ChatId,
    ) -> impl Future<Output = Result<BTreeMap<Mid, idl::E2EEPublicKey>, ApiError>> + Send;

    /// `getE2EEGroupSharedKey(keyVersion, chatMid, groupKeyId)`: a group key by id, wrapped
    /// for our key.
    fn get_group_shared_key(
        &self,
        chat: &ChatId,
        key_version: i32,
        group_key_id: i32,
    ) -> impl Future<Output = Result<idl::E2EEGroupSharedKey, ApiError>> + Send;

    /// `getLastE2EEGroupSharedKey(keyVersion, chatMid)`: the current group key.
    fn get_last_group_shared_key(
        &self,
        chat: &ChatId,
        key_version: i32,
    ) -> impl Future<Output = Result<idl::E2EEGroupSharedKey, ApiError>> + Send;

    /// `registerE2EEGroupKey`: creates or rotates a group key (after
    /// `E2EE_RECREATE_GROUP_KEY`, 99).
    fn register_group_key(
        &self,
        registration: GroupKeyRegistration,
    ) -> impl Future<Output = Result<idl::E2EEGroupSharedKey, ApiError>> + Send;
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
