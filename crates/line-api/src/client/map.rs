//! Generated Thrift types → `line-core` entities (docs/src/prepare/line-api.md §5).
//!
//! Ids the client cannot represent (an invalid mid) are left out, never an error; a response
//! lacking its main field is [`DecodeError::MissingField`].

use std::collections::BTreeMap;

use line_core::{
    Chat, ChatId, Contact, ContactRelation, ContactStatus, GroupExtra, Mid, Profile, Timestamp,
};
use line_protocol::idl;
use line_protocol::thrift::DecodeError;

use crate::error::ApiError;

/// Our own profile; its mid is required.
pub(super) fn profile(profile: idl::Profile) -> Result<Profile, ApiError> {
    let mid = profile
        .mid
        .ok_or(ApiError::Protocol(DecodeError::MissingField("mid")))?;
    let mid =
        Mid::try_from(mid).map_err(|_| ApiError::Protocol(DecodeError::InvalidField("mid")))?;
    Ok(Profile {
        mid,
        display_name: profile.display_name.unwrap_or_default(),
        status_message: profile.status_message,
        picture_path: profile.picture_path,
        region_code: profile.region_code.filter(|c| !c.is_empty()),
    })
}

/// A contact; `None` without a valid mid.
pub(super) fn contact(contact: idl::Contact) -> Option<Contact> {
    let mid = Mid::try_from(contact.mid?).ok()?;
    Some(Contact {
        mid,
        display_name: contact.display_name.unwrap_or_default(),
        display_name_override: contact
            .display_name_overridden
            .filter(|name| !name.is_empty()),
        status_message: contact.status_message,
        picture_path: contact.picture_path,
        status: contact.status.map_or(ContactStatus::Unspecified, |status| {
            ContactStatus::from(status.0)
        }),
        relation: contact
            .relation
            .map(|relation| ContactRelation::from(relation.0)),
        favorite: contact.favorite_time.is_some_and(|time| time > 0),
    })
}

/// A group or room; `None` without a valid chat mid.
pub(super) fn chat(chat: idl::Chat) -> Option<Chat> {
    let id = ChatId::parse(chat.chat_mid.as_deref()?).ok()?;
    let group = chat
        .extra
        .and_then(|extra| extra.group_extra)
        .map(|group| GroupExtra {
            creator: group.creator.and_then(|mid| Mid::try_from(mid).ok()),
            members: mids(group.member_mids),
            invitees: mids(group.invitee_mids),
            prevented_join_by_ticket: group.prevented_join_by_ticket.unwrap_or(false),
            auto_name: group.auto_name.unwrap_or(false),
        });
    Some(Chat {
        id,
        name: chat.chat_name.unwrap_or_default(),
        picture_path: chat.picture_path,
        created_at: timestamp(chat.created_time),
        notifications_disabled: chat.notification_disabled.unwrap_or(false),
        favorite_at: timestamp(chat.favorite_timestamp),
        group,
    })
}

/// A positive millisecond time.
fn timestamp(millis: Option<i64>) -> Option<Timestamp> {
    millis
        .filter(|&millis| millis > 0)
        .map(Timestamp::from_millis)
}

/// `mid → time` maps, skipping invalid mids.
fn mids(map: Option<BTreeMap<String, i64>>) -> BTreeMap<Mid, Timestamp> {
    map.unwrap_or_default()
        .into_iter()
        .filter_map(|(mid, time)| Some((Mid::try_from(mid).ok()?, Timestamp::from_millis(time))))
        .collect()
}
