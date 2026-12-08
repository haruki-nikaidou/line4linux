//! Messaging RPCs: [`TalkApi`].
//!
//! Research: docs/src/prepare/line-api.md §4.1–§4.5 and §4.7 (RPC catalogue), §5 (data
//! model), §8.3 (behavioural defaults); docs/src/prepare/line-protocol.md §5 (sync and
//! revisions).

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
pub trait TalkApi: Send + Sync {
    /// `getProfile`: our own profile; also validates the token.
    fn get_profile(&self) -> impl Future<Output = Result<Profile, ApiError>> + Send;

    /// `getAllContactIds`: the friend list.
    fn get_all_contact_ids(&self) -> impl Future<Output = Result<Vec<Mid>, ApiError>> + Send;

    /// `getContactsV2` (chunked at 100 mids): the given contacts. Unknown mids are left out.
    fn get_contacts(
        &self,
        mids: &[Mid],
    ) -> impl Future<Output = Result<Vec<Contact>, ApiError>> + Send;

    /// `getAllChatMids`: groups and rooms we are in or invited to.
    fn get_all_chat_mids(&self) -> impl Future<Output = Result<ChatMids, ApiError>> + Send;

    /// `getChats` (chunked at 100, with members and invitees): the given groups and rooms.
    fn get_chats(
        &self,
        chats: &[ChatId],
    ) -> impl Future<Output = Result<Vec<Chat>, ApiError>> + Send;

    /// `getMessageBoxes`: the chat list with unread counts and last messages. The engine pages
    /// with `minChatId` / `hasNext`.
    fn get_message_boxes(
        &self,
        request: idl::MessageBoxListRequest,
    ) -> impl Future<Output = Result<idl::MessageBoxList, ApiError>> + Send;

    /// `getRecentMessagesV2`: the newest `count` messages of `chat`.
    fn get_recent_messages(
        &self,
        chat: &ChatId,
        count: u16,
    ) -> impl Future<Output = Result<Vec<idl::Message>, ApiError>> + Send;

    /// `getPreviousMessagesV2WithRequest`: up to `count` messages of `chat` older than
    /// `before`.
    fn get_previous_messages(
        &self,
        chat: &ChatId,
        before: MessageAnchor,
        count: u16,
    ) -> impl Future<Output = Result<Vec<idl::Message>, ApiError>> + Send;

    /// `sendMessage(seq, message)`: returns the server copy (id, `createdTime`). The engine
    /// builds `message`, sealed or plain (§4.4).
    fn send_message(
        &self,
        seq: ReqSeq,
        message: idl::Message,
    ) -> impl Future<Output = Result<idl::Message, ApiError>> + Send;

    /// `unsendMessage(seq, messageId)`: own messages only.
    fn unsend_message(
        &self,
        seq: ReqSeq,
        message: MessageId,
    ) -> impl Future<Output = Result<(), ApiError>> + Send;

    /// `react`: sets our reaction on `message`.
    fn react(
        &self,
        seq: ReqSeq,
        message: MessageId,
        reaction: PredefinedReaction,
    ) -> impl Future<Output = Result<(), ApiError>> + Send;

    /// `cancelReaction`: removes our reaction from `message`.
    fn cancel_reaction(
        &self,
        seq: ReqSeq,
        message: MessageId,
    ) -> impl Future<Output = Result<(), ApiError>> + Send;

    /// `sendChatChecked`: read receipt for everything in `chat` up to `last`. `chat` is the
    /// group mid, or the peer's mid in a 1:1 chat.
    fn send_chat_checked(
        &self,
        seq: ReqSeq,
        chat: &ChatId,
        last: MessageId,
    ) -> impl Future<Output = Result<(), ApiError>> + Send;

    /// `getMessageReadRange`: who read up to where in each chat.
    fn get_read_ranges(
        &self,
        chats: &[ChatId],
    ) -> impl Future<Output = Result<Vec<idl::TMessageReadRange>, ApiError>> + Send;

    /// `determineMediaMessageFlow`: plain or E2EE media per content type for `chat`.
    fn determine_media_flow(
        &self,
        chat: &ChatId,
    ) -> impl Future<Output = Result<idl::DetermineMediaMessageFlowResponse, ApiError>> + Send;

    /// `getLastOpRevision`: the initial sync cursor of a fresh account.
    fn get_last_op_revision(&self) -> impl Future<Output = Result<i64, ApiError>> + Send;

    /// One `/SYNC4` long-poll. `Ok(None)` is the idle `410`: poll again at once. Dropping the
    /// future cancels the poll.
    fn sync(
        &self,
        request: idl::SyncRequest,
    ) -> impl Future<Output = Result<Option<idl::SyncResponse>, ApiError>> + Send;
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
