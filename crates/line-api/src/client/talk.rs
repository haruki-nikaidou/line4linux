//! [`TalkApi`] and [`E2eeKeyApi`] for [`LineClient`] (issue #37): every call is a session call
//! (`getProfile` in [`CallContext::Session`], the rest in [`CallContext::Talk`]).
//!
//! Research: docs/src/prepare/line-api.md §4 (RPC catalogue, chunking at 100, sync reasons),
//! §5 (data model). Contract: docs/src/architecture/api.md.

use std::collections::BTreeMap;

use async_trait::async_trait;
use line_core::{Chat, ChatId, Contact, MessageId, Mid, PredefinedReaction, Profile};
use line_protocol::idl::sync_service::SyncArgs;
use line_protocol::idl::talk_service::{
    CancelReactionArgs, DetermineMediaMessageFlowArgs, GetAllChatMidsArgs, GetAllContactIdsArgs,
    GetChatsArgs, GetContactsV2Args, GetE2EEGroupSharedKeyArgs, GetE2EEPublicKeyArgs,
    GetE2EEPublicKeysArgs, GetLastE2EEGroupSharedKeyArgs, GetLastE2EEPublicKeysArgs,
    GetLastOpRevisionArgs, GetMessageBoxesArgs, GetMessageReadRangeArgs,
    GetPreviousMessagesV2WithRequestArgs, GetProfileArgs, GetRecentMessagesV2Args,
    NegotiateE2EEPublicKeyArgs, ReactArgs, RegisterE2EEGroupKeyArgs, SendChatCheckedArgs,
    SendMessageArgs, UnsendMessageArgs,
};
use line_protocol::idl::{
    self, CancelReactionRequest, DetermineMediaMessageFlowRequest, GetAllChatMidsRequest,
    GetChatsRequest, GetContactsV2Request, GetPreviousMessagesV2Request, MessageBoxV2MessageId,
    MessageReactionType, ReactRequest, ReactionType, TalkSyncReason,
};
use line_protocol::transport::RpcTransport;

use super::{LineClient, map};
use crate::e2ee::{E2eeKeyApi, GroupKeyRegistration};
use crate::error::{ApiError, CallContext, Retry};
use crate::req_seq::ReqSeq;
use crate::talk::{ChatMids, MessageAnchor, TalkApi};

/// Most mids or chats per `getContactsV2` / `getChats` call (line-api.md §4.2, §4.3).
const CHUNK: usize = 100;

fn wire_strings<'a>(ids: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    ids.into_iter().map(str::to_owned).collect()
}

fn chat_ids(mids: Option<impl IntoIterator<Item = String>>) -> Vec<ChatId> {
    mids.into_iter()
        .flatten()
        .filter_map(|mid| ChatId::parse(&mid).ok())
        .collect()
}

#[async_trait]
impl<T: RpcTransport + Clone + 'static> TalkApi for LineClient<T> {
    async fn get_profile(&self) -> Result<Profile, ApiError> {
        let profile = self
            .call(CallContext::Session, &GetProfileArgs { sync_reason: None })
            .await?;
        map::profile(profile)
    }

    async fn get_all_contact_ids(&self) -> Result<Vec<Mid>, ApiError> {
        let ids = self
            .call(
                CallContext::Talk,
                &GetAllContactIdsArgs { sync_reason: None },
            )
            .await?;
        Ok(ids
            .into_iter()
            .filter_map(|mid| Mid::try_from(mid).ok())
            .collect())
    }

    async fn get_contacts(&self, mids: &[Mid]) -> Result<Vec<Contact>, ApiError> {
        let mut contacts = Vec::with_capacity(mids.len());
        for chunk in mids.chunks(CHUNK) {
            let args = GetContactsV2Args {
                request: Some(GetContactsV2Request {
                    target_user_mids: Some(wire_strings(chunk.iter().map(Mid::as_str))),
                    ..GetContactsV2Request::default()
                }),
                sync_reason: None,
            };
            let response = self.call(CallContext::Talk, &args).await?;
            contacts.extend(
                response
                    .contacts
                    .unwrap_or_default()
                    .into_values()
                    .filter_map(|entry| map::contact(entry.contact?)),
            );
        }
        Ok(contacts)
    }

    async fn get_all_chat_mids(&self) -> Result<ChatMids, ApiError> {
        let args = GetAllChatMidsArgs {
            request: Some(GetAllChatMidsRequest {
                with_member_chats: Some(true),
                with_invited_chats: Some(true),
            }),
            sync_reason: None,
        };
        let response = self.call(CallContext::Talk, &args).await?;
        Ok(ChatMids {
            member: chat_ids(response.member_chat_mids),
            invited: chat_ids(response.invited_chat_mids),
        })
    }

    async fn get_chats(&self, chats: &[ChatId]) -> Result<Vec<Chat>, ApiError> {
        let mut out = Vec::with_capacity(chats.len());
        for chunk in chats.chunks(CHUNK) {
            let args = GetChatsArgs {
                request: Some(GetChatsRequest {
                    chat_mids: Some(wire_strings(chunk.iter().map(ChatId::as_str))),
                    with_members: Some(true),
                    with_invitees: Some(true),
                }),
                // linejs sends INTERNAL here.
                sync_reason: Some(TalkSyncReason::INTERNAL),
            };
            let response = self.call(CallContext::Talk, &args).await?;
            out.extend(
                response
                    .chats
                    .unwrap_or_default()
                    .into_iter()
                    .filter_map(map::chat),
            );
        }
        Ok(out)
    }

    async fn get_message_boxes(
        &self,
        request: idl::MessageBoxListRequest,
    ) -> Result<idl::MessageBoxList, ApiError> {
        let args = GetMessageBoxesArgs {
            message_box_list_request: Some(request),
            sync_reason: None,
        };
        self.call(CallContext::Talk, &args).await
    }

    async fn get_recent_messages(
        &self,
        chat: &ChatId,
        count: u16,
    ) -> Result<Vec<idl::Message>, ApiError> {
        let args = GetRecentMessagesV2Args {
            message_box_id: Some(chat.as_str().to_owned()),
            messages_count: Some(i32::from(count)),
        };
        self.call(CallContext::Talk, &args).await
    }

    async fn get_previous_messages(
        &self,
        chat: &ChatId,
        before: MessageAnchor,
        count: u16,
    ) -> Result<Vec<idl::Message>, ApiError> {
        let args = GetPreviousMessagesV2WithRequestArgs {
            request: Some(GetPreviousMessagesV2Request {
                message_box_id: Some(chat.as_str().to_owned()),
                end_message_id: Some(MessageBoxV2MessageId {
                    delivered_time: Some(before.delivered_at.millis()),
                    message_id: Some(before.id.get()),
                }),
                messages_count: Some(i32::from(count)),
                with_read_count: Some(true),
                received_only: Some(false),
                last_op_revision: None,
            }),
            sync_reason: None,
        };
        self.call(CallContext::Talk, &args).await
    }

    async fn send_message(
        &self,
        seq: ReqSeq,
        message: idl::Message,
    ) -> Result<idl::Message, ApiError> {
        let args = SendMessageArgs {
            seq: Some(seq.get()),
            message: Some(message),
        };
        self.call(CallContext::Talk, &args).await
    }

    async fn unsend_message(&self, seq: ReqSeq, message: MessageId) -> Result<(), ApiError> {
        let args = UnsendMessageArgs {
            seq: Some(seq.get()),
            message_id: Some(message.to_string()),
        };
        self.call(CallContext::Talk, &args).await
    }

    async fn react(
        &self,
        seq: ReqSeq,
        message: MessageId,
        reaction: PredefinedReaction,
    ) -> Result<(), ApiError> {
        let args = ReactArgs {
            react_request: Some(ReactRequest {
                req_seq: Some(seq.get()),
                message_id: Some(message.get()),
                reaction_type: Some(ReactionType {
                    predefined_reaction_type: Some(MessageReactionType(reaction.to_i32())),
                }),
            }),
        };
        self.call(CallContext::Talk, &args).await
    }

    async fn cancel_reaction(&self, seq: ReqSeq, message: MessageId) -> Result<(), ApiError> {
        let args = CancelReactionArgs {
            cancel_reaction_request: Some(CancelReactionRequest {
                req_seq: Some(seq.get()),
                message_id: Some(message.get()),
            }),
        };
        self.call(CallContext::Talk, &args).await
    }

    async fn send_chat_checked(
        &self,
        seq: ReqSeq,
        chat: &ChatId,
        last: MessageId,
    ) -> Result<(), ApiError> {
        let args = SendChatCheckedArgs {
            seq: Some(seq.get()),
            chat_mid: Some(chat.as_str().to_owned()),
            last_message_id: Some(last.to_string()),
            session_id: None,
        };
        self.call(CallContext::Talk, &args).await
    }

    async fn get_read_ranges(
        &self,
        chats: &[ChatId],
    ) -> Result<Vec<idl::TMessageReadRange>, ApiError> {
        let args = GetMessageReadRangeArgs {
            chat_ids: Some(wire_strings(chats.iter().map(ChatId::as_str))),
            sync_reason: None,
        };
        self.call(CallContext::Talk, &args).await
    }

    async fn determine_media_flow(
        &self,
        chat: &ChatId,
    ) -> Result<idl::DetermineMediaMessageFlowResponse, ApiError> {
        let args = DetermineMediaMessageFlowArgs {
            request: Some(DetermineMediaMessageFlowRequest {
                chat_mid: Some(chat.as_str().to_owned()),
            }),
        };
        self.call(CallContext::Talk, &args).await
    }

    async fn get_last_op_revision(&self) -> Result<i64, ApiError> {
        self.call(CallContext::Talk, &GetLastOpRevisionArgs::default())
            .await
    }

    async fn sync(&self, request: idl::SyncRequest) -> Result<Option<idl::SyncResponse>, ApiError> {
        let args = SyncArgs {
            request: Some(request),
        };
        match self.call(CallContext::Talk, &args).await {
            Ok(response) => Ok(Some(response)),
            Err(ApiError::Retryable(Retry::PollAgain)) => Ok(None),
            Err(error) => Err(error),
        }
    }
}

#[async_trait]
impl<T: RpcTransport + Clone + 'static> E2eeKeyApi for LineClient<T> {
    async fn get_own_public_keys(&self) -> Result<Vec<idl::E2EEPublicKey>, ApiError> {
        self.call(CallContext::Talk, &GetE2EEPublicKeysArgs::default())
            .await
    }

    async fn get_public_key(
        &self,
        mid: &Mid,
        key_version: i32,
        key_id: i32,
    ) -> Result<idl::E2EEPublicKey, ApiError> {
        let args = GetE2EEPublicKeyArgs {
            mid: Some(mid.as_str().to_owned()),
            key_version: Some(key_version),
            key_id: Some(key_id),
        };
        self.call(CallContext::Talk, &args).await
    }

    async fn negotiate_public_key(
        &self,
        mid: &Mid,
    ) -> Result<idl::E2EENegotiationResult, ApiError> {
        let args = NegotiateE2EEPublicKeyArgs {
            mid: Some(mid.as_str().to_owned()),
        };
        self.call(CallContext::Talk, &args).await
    }

    async fn get_last_public_keys(
        &self,
        chat: &ChatId,
    ) -> Result<BTreeMap<Mid, idl::E2EEPublicKey>, ApiError> {
        let args = GetLastE2EEPublicKeysArgs {
            chat_mid: Some(chat.as_str().to_owned()),
        };
        let keys = self.call(CallContext::Talk, &args).await?;
        Ok(keys
            .into_iter()
            .filter_map(|(mid, key)| Some((Mid::try_from(mid).ok()?, key)))
            .collect())
    }

    async fn get_group_shared_key(
        &self,
        chat: &ChatId,
        key_version: i32,
        group_key_id: i32,
    ) -> Result<idl::E2EEGroupSharedKey, ApiError> {
        let args = GetE2EEGroupSharedKeyArgs {
            key_version: Some(key_version),
            chat_mid: Some(chat.as_str().to_owned()),
            group_key_id: Some(group_key_id),
        };
        self.call(CallContext::Talk, &args).await
    }

    async fn get_last_group_shared_key(
        &self,
        chat: &ChatId,
        key_version: i32,
    ) -> Result<idl::E2EEGroupSharedKey, ApiError> {
        let args = GetLastE2EEGroupSharedKeyArgs {
            key_version: Some(key_version),
            chat_mid: Some(chat.as_str().to_owned()),
        };
        self.call(CallContext::Talk, &args).await
    }

    async fn register_group_key(
        &self,
        registration: GroupKeyRegistration,
    ) -> Result<idl::E2EEGroupSharedKey, ApiError> {
        let args = RegisterE2EEGroupKeyArgs {
            key_version: Some(registration.key_version),
            chat_mid: Some(registration.chat.as_str().to_owned()),
            members: Some(
                registration
                    .members
                    .iter()
                    .map(|mid| mid.as_str().to_owned())
                    .collect(),
            ),
            key_ids: Some(registration.key_ids),
            encrypted_shared_keys: Some(registration.encrypted_shared_keys),
        };
        self.call(CallContext::Talk, &args).await
    }
}
