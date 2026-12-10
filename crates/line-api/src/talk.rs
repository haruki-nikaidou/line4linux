//! Messaging RPCs: [`TalkApi`].
//!
//! Research: docs/src/prepare/line-api.md §4.1–§4.5 and §4.7 (RPC catalogue), §5 (data
//! model), §8.3 (behavioural defaults); docs/src/prepare/line-protocol.md §5 (sync and
//! revisions).

use std::sync::Arc;

use async_trait::async_trait;
use line_core::{Chat, ChatId, Contact, MessageId, Mid, PredefinedReaction, Profile, Timestamp};
use line_protocol::idl;

use crate::error::ApiError;
use crate::req_seq::ReqSeq;

/// TalkService (`/S4`) and SyncService (`/SYNC4`) calls the engine needs. Implementations use
/// the session's current access token, classify failures with [`crate::classify`], refresh and
/// replay once on 119, and never retry otherwise.
///
/// Entities that map without engine state are returned as `line-core` types; messages,
/// message boxes, read ranges, media flows and sync operations stay generated
/// [`line_protocol::idl`] types, because turning them into `line-core` values needs the
/// engine's keys (sealed `chunks`) or our own mid (the chat-id rule).
#[async_trait]
pub trait TalkApi: Send + Sync {
    /// `getProfile`: our own profile; also validates the token.
    async fn get_profile(&self) -> Result<Profile, ApiError>;

    /// `getAllContactIds`: the friend list.
    async fn get_all_contact_ids(&self) -> Result<Vec<Mid>, ApiError>;

    /// `getContactsV2` (chunked at 100 mids): the given contacts. Unknown mids are left out.
    async fn get_contacts(&self, mids: &[Mid]) -> Result<Vec<Contact>, ApiError>;

    /// `getAllChatMids`: groups and rooms we are in or invited to.
    async fn get_all_chat_mids(&self) -> Result<ChatMids, ApiError>;

    /// `getChats` (chunked at 100, with members and invitees): the given groups and rooms.
    async fn get_chats(&self, chats: &[ChatId]) -> Result<Vec<Chat>, ApiError>;

    /// `getMessageBoxes`: the chat list with unread counts and last messages. The engine pages
    /// with `minChatId` / `hasNext`.
    async fn get_message_boxes(
        &self,
        request: idl::MessageBoxListRequest,
    ) -> Result<idl::MessageBoxList, ApiError>;

    /// `getRecentMessagesV2`: the newest `count` messages of `chat`.
    async fn get_recent_messages(
        &self,
        chat: &ChatId,
        count: u16,
    ) -> Result<Vec<idl::Message>, ApiError>;

    /// `getPreviousMessagesV2WithRequest`: up to `count` messages of `chat` older than
    /// `before`.
    async fn get_previous_messages(
        &self,
        chat: &ChatId,
        before: MessageAnchor,
        count: u16,
    ) -> Result<Vec<idl::Message>, ApiError>;

    /// `sendMessage(seq, message)`: returns the server copy (id, `createdTime`). The engine
    /// builds `message`, sealed or plain (§4.4).
    async fn send_message(
        &self,
        seq: ReqSeq,
        message: idl::Message,
    ) -> Result<idl::Message, ApiError>;

    /// `unsendMessage(seq, messageId)`: own messages only.
    async fn unsend_message(&self, seq: ReqSeq, message: MessageId) -> Result<(), ApiError>;

    /// `react`: sets our reaction on `message`.
    async fn react(
        &self,
        seq: ReqSeq,
        message: MessageId,
        reaction: PredefinedReaction,
    ) -> Result<(), ApiError>;

    /// `cancelReaction`: removes our reaction from `message`.
    async fn cancel_reaction(&self, seq: ReqSeq, message: MessageId) -> Result<(), ApiError>;

    /// `sendChatChecked`: read receipt for everything in `chat` up to `last`. `chat` is the
    /// group mid, or the peer's mid in a 1:1 chat.
    async fn send_chat_checked(
        &self,
        seq: ReqSeq,
        chat: &ChatId,
        last: MessageId,
    ) -> Result<(), ApiError>;

    /// `getMessageReadRange`: who read up to where in each chat.
    async fn get_read_ranges(
        &self,
        chats: &[ChatId],
    ) -> Result<Vec<idl::TMessageReadRange>, ApiError>;

    /// `determineMediaMessageFlow`: plain or E2EE media per content type for `chat`.
    async fn determine_media_flow(
        &self,
        chat: &ChatId,
    ) -> Result<idl::DetermineMediaMessageFlowResponse, ApiError>;

    /// `getLastOpRevision`: the initial sync cursor of a fresh account.
    async fn get_last_op_revision(&self) -> Result<i64, ApiError>;

    /// One `/SYNC4` long-poll. `Ok(None)` is the idle `410`: poll again at once. Dropping the
    /// future cancels the poll.
    async fn sync(&self, request: idl::SyncRequest) -> Result<Option<idl::SyncResponse>, ApiError>;
}

/// One client shared by several users (the sync loop, sends, history).
#[async_trait]
impl<T: TalkApi + ?Sized> TalkApi for Arc<T> {
    async fn get_profile(&self) -> Result<Profile, ApiError> {
        (**self).get_profile().await
    }

    async fn get_all_contact_ids(&self) -> Result<Vec<Mid>, ApiError> {
        (**self).get_all_contact_ids().await
    }

    async fn get_contacts(&self, mids: &[Mid]) -> Result<Vec<Contact>, ApiError> {
        (**self).get_contacts(mids).await
    }

    async fn get_all_chat_mids(&self) -> Result<ChatMids, ApiError> {
        (**self).get_all_chat_mids().await
    }

    async fn get_chats(&self, chats: &[ChatId]) -> Result<Vec<Chat>, ApiError> {
        (**self).get_chats(chats).await
    }

    async fn get_message_boxes(
        &self,
        request: idl::MessageBoxListRequest,
    ) -> Result<idl::MessageBoxList, ApiError> {
        (**self).get_message_boxes(request).await
    }

    async fn get_recent_messages(
        &self,
        chat: &ChatId,
        count: u16,
    ) -> Result<Vec<idl::Message>, ApiError> {
        (**self).get_recent_messages(chat, count).await
    }

    async fn get_previous_messages(
        &self,
        chat: &ChatId,
        before: MessageAnchor,
        count: u16,
    ) -> Result<Vec<idl::Message>, ApiError> {
        (**self).get_previous_messages(chat, before, count).await
    }

    async fn send_message(
        &self,
        seq: ReqSeq,
        message: idl::Message,
    ) -> Result<idl::Message, ApiError> {
        (**self).send_message(seq, message).await
    }

    async fn unsend_message(&self, seq: ReqSeq, message: MessageId) -> Result<(), ApiError> {
        (**self).unsend_message(seq, message).await
    }

    async fn react(
        &self,
        seq: ReqSeq,
        message: MessageId,
        reaction: PredefinedReaction,
    ) -> Result<(), ApiError> {
        (**self).react(seq, message, reaction).await
    }

    async fn cancel_reaction(&self, seq: ReqSeq, message: MessageId) -> Result<(), ApiError> {
        (**self).cancel_reaction(seq, message).await
    }

    async fn send_chat_checked(
        &self,
        seq: ReqSeq,
        chat: &ChatId,
        last: MessageId,
    ) -> Result<(), ApiError> {
        (**self).send_chat_checked(seq, chat, last).await
    }

    async fn get_read_ranges(
        &self,
        chats: &[ChatId],
    ) -> Result<Vec<idl::TMessageReadRange>, ApiError> {
        (**self).get_read_ranges(chats).await
    }

    async fn determine_media_flow(
        &self,
        chat: &ChatId,
    ) -> Result<idl::DetermineMediaMessageFlowResponse, ApiError> {
        (**self).determine_media_flow(chat).await
    }

    async fn get_last_op_revision(&self) -> Result<i64, ApiError> {
        (**self).get_last_op_revision().await
    }

    async fn sync(&self, request: idl::SyncRequest) -> Result<Option<idl::SyncResponse>, ApiError> {
        (**self).sync(request).await
    }
}

/// `getAllChatMids` result.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ChatMids {
    /// Chats we are a member of.
    pub member: Vec<ChatId>,
    /// Chats we are invited to.
    pub invited: Vec<ChatId>,
}

/// A message's position in its message box (`MessageBoxV2MessageId`), the paging anchor of
/// [`TalkApi::get_previous_messages`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct MessageAnchor {
    /// `deliveredTime` of the message.
    pub delivered_at: Timestamp,
    /// Its id.
    pub id: MessageId,
}
