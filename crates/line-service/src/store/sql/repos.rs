//! The repository traits on [`SqlStore`]: row codecs, compile-time checked queries, and the
//! two run-time search queries over the FTS5 table.

use futures::TryStreamExt as _;
use line_core::{
    Chat, ChatEncryption, ChatId, ChatKind, ChatListEntry, ClientMsgId, Contact, ContactRelation,
    ContactStatus, ContentType, DecryptFailure, DomainEvent, E2eeState, GroupExtra,
    HISTORY_PAGE_SIZE, HistoryCursor, HistoryPage, HistoryRequest, KeyFingerprint,
    MembershipChange, Message, MessageId, Mid, OutboxEntry, PlaintextConsent, Profile, Reaction,
    ReactionKind, ReadMarker, Redacted, RelatedMessage, RelationType, SealVersion, SearchHit,
    SearchQuery, SendState, Settings, Timestamp,
};
use serde::Serialize;
use serde::de::DeserializeOwned;
use sqlx::{Row as _, Sqlite, SqliteConnection, Transaction};

use super::{SqlStore, now_millis};
use crate::store::{
    AccountRepo, ChatRepo, ContactRepo, MessageRepo, OutboxRepo, StoreError, SyncChange, SyncRepo,
    Upsert, preview, search_hit,
};
use crate::sync::SyncCursor;

/// `kv` key of the settings.
const SETTINGS_KEY: &str = "settings";

/// Queries of 3 or more characters use the trigram index (§4.5).
const SEARCH_FTS: &str = "SELECT m.id, m.chat_mid, m.from_mid, m.created_at, m.text
     FROM message_fts JOIN message m ON m.id = message_fts.rowid
     WHERE message_fts MATCH ?1 AND m.unsent_at IS NULL AND (?2 IS NULL OR m.chat_mid = ?2)
     ORDER BY m.created_at DESC, m.id DESC";
/// Shorter queries match nothing in the trigram index, so they scan with `LIKE`, which is
/// ASCII-case-insensitive like the search contract.
const SEARCH_LIKE: &str = "SELECT m.id, m.chat_mid, m.from_mid, m.created_at, m.text
     FROM message m
     WHERE m.text LIKE ?1 ESCAPE '\\' AND m.unsent_at IS NULL
       AND (?2 IS NULL OR m.chat_mid = ?2)
     ORDER BY m.created_at DESC, m.id DESC";

pub(super) fn db(err: sqlx::Error) -> StoreError {
    StoreError::Backend(err.to_string())
}

/// A JSON column failed to (de)serialize. The parser position only: never the value.
fn json(err: serde_json::Error) -> StoreError {
    StoreError::Backend(format!(
        "JSON column: {:?} error at line {} column {}",
        err.classify(),
        err.line(),
        err.column()
    ))
}

pub(super) fn corrupt(what: &str) -> StoreError {
    StoreError::Backend(format!("corrupt {what} in the database"))
}

pub(super) fn to_json(value: &impl Serialize) -> Result<String, StoreError> {
    serde_json::to_string(value).map_err(json)
}

pub(super) fn from_json<T: DeserializeOwned>(text: &str) -> Result<T, StoreError> {
    serde_json::from_str(text).map_err(json)
}

pub(super) fn mid(text: &str) -> Result<Mid, StoreError> {
    Mid::parse(text).map_err(|_| corrupt("mid"))
}

pub(super) fn chat_id(text: &str) -> Result<ChatId, StoreError> {
    ChatId::parse(text).map_err(|_| corrupt("chat id"))
}

pub(super) fn message_id(value: i64) -> Result<MessageId, StoreError> {
    MessageId::new(value).map_err(|_| corrupt("message id"))
}

fn int32(value: i64) -> Result<i32, StoreError> {
    i32::try_from(value).map_err(|_| corrupt("32-bit value"))
}

fn e2ee_columns(state: E2eeState) -> (&'static str, Option<&'static str>) {
    match state {
        E2eeState::Plain => ("plain", None),
        E2eeState::Sealed(SealVersion::V1) => ("sealed_v1", None),
        E2eeState::Sealed(SealVersion::V2) => ("sealed_v2", None),
        E2eeState::CannotDecrypt { reason } => (
            "failed",
            Some(match reason {
                DecryptFailure::UnknownKeyId => "unknown_key_id",
                DecryptFailure::MissingKey => "missing_key",
                DecryptFailure::AuthenticationFailed => "authentication_failed",
                DecryptFailure::Malformed => "malformed",
                DecryptFailure::UnsupportedVersion => "unsupported_version",
            }),
        ),
    }
}

fn e2ee_state(state: &str, failure: Option<&str>) -> Result<E2eeState, StoreError> {
    Ok(match (state, failure) {
        ("plain", None) => E2eeState::Plain,
        ("sealed_v1", None) => E2eeState::Sealed(SealVersion::V1),
        ("sealed_v2", None) => E2eeState::Sealed(SealVersion::V2),
        ("failed", Some(reason)) => E2eeState::CannotDecrypt {
            reason: match reason {
                "unknown_key_id" => DecryptFailure::UnknownKeyId,
                "missing_key" => DecryptFailure::MissingKey,
                "authentication_failed" => DecryptFailure::AuthenticationFailed,
                "malformed" => DecryptFailure::Malformed,
                "unsupported_version" => DecryptFailure::UnsupportedVersion,
                _ => return Err(corrupt("E2EE state")),
            },
        },
        _ => return Err(corrupt("E2EE state")),
    })
}

fn consent_column(consent: PlaintextConsent) -> &'static str {
    match consent {
        PlaintextConsent::NotAsked => "not_asked",
        PlaintextConsent::Granted => "granted",
        PlaintextConsent::Refused => "refused",
    }
}

fn consent(column: &str) -> Result<PlaintextConsent, StoreError> {
    Ok(match column {
        "not_asked" => PlaintextConsent::NotAsked,
        "granted" => PlaintextConsent::Granted,
        "refused" => PlaintextConsent::Refused,
        _ => return Err(corrupt("plaintext consent")),
    })
}

/// A `message` row; `read_count` is derived by the query.
struct MessageRow {
    id: i64,
    chat_mid: String,
    from_mid: String,
    to_mid: String,
    created_at: i64,
    content_type: i64,
    text: Option<String>,
    metadata: String,
    rich: Option<String>,
    related_id: Option<i64>,
    relation: Option<i64>,
    e2ee: String,
    e2ee_failure: Option<String>,
    client_msg_id: Option<String>,
    unsent_at: Option<i64>,
    read_count: Option<i64>,
}

impl MessageRow {
    fn decode(self, reactions: Vec<Reaction>) -> Result<Message, StoreError> {
        Ok(Message {
            id: message_id(self.id)?,
            chat: chat_id(&self.chat_mid)?,
            from: mid(&self.from_mid)?,
            to: mid(&self.to_mid)?,
            created_at: Timestamp::from_millis(self.created_at),
            content_type: ContentType::from_i32(int32(self.content_type)?),
            text: self.text.map(Redacted::new),
            metadata: from_json(&self.metadata)?,
            rich: self
                .rich
                .as_deref()
                .map(from_json)
                .transpose()?
                .map(Redacted::new),
            related: match (self.related_id, self.relation) {
                (Some(id), Some(relation)) => Some(RelatedMessage {
                    id: message_id(id)?,
                    relation: RelationType::from_i32(int32(relation)?),
                }),
                (None, None) => None,
                _ => return Err(corrupt("message relation")),
            },
            reactions,
            read_count: self
                .read_count
                .map(|n| u32::try_from(n).map_err(|_| corrupt("read count")))
                .transpose()?,
            e2ee: e2ee_state(&self.e2ee, self.e2ee_failure.as_deref())?,
            unsent: self.unsent_at.is_some(),
            client_msg_id: self
                .client_msg_id
                .as_deref()
                .map(|id| {
                    id.parse()
                        .map(ClientMsgId::from_uuid)
                        .map_err(|_| corrupt("client message id"))
                })
                .transpose()?,
        })
    }
}

async fn reactions(conn: &mut SqliteConnection, id: i64) -> Result<Vec<Reaction>, StoreError> {
    sqlx::query!(
        "SELECT actor_mid, kind, at FROM reaction WHERE message_id = ?1 ORDER BY seq",
        id
    )
    .fetch_all(&mut *conn)
    .await
    .map_err(db)?
    .into_iter()
    .map(|row| {
        Ok(Reaction {
            from: mid(&row.actor_mid)?,
            at: Timestamp::from_millis(row.at),
            kind: from_json(&row.kind)?,
        })
    })
    .collect()
}

/// One message with its reactions and derived read count.
async fn load_message(
    conn: &mut SqliteConnection,
    id: MessageId,
) -> Result<Option<Message>, StoreError> {
    let id = id.get();
    let row = sqlx::query_as!(
        MessageRow,
        r#"SELECT m.id, m.chat_mid, m.from_mid, m.to_mid, m.created_at, m.content_type, m.text,
                  m.metadata, m.rich, m.related_id, m.relation, m.e2ee, m.e2ee_failure,
                  m.client_msg_id, m.unsent_at,
                  CASE WHEN m.from_mid = (SELECT mid FROM profile WHERE id = 1) THEN
                      (SELECT COUNT(*) FROM read_marker r
                       WHERE r.chat_mid = m.chat_mid AND r.reader_mid <> m.from_mid
                         AND r.up_to >= m.id)
                  END AS "read_count?: i64"
           FROM message m WHERE m.id = ?1"#,
        id
    )
    .fetch_optional(&mut *conn)
    .await
    .map_err(db)?;
    match row {
        Some(row) => {
            let reactions = reactions(conn, id).await?;
            row.decode(reactions).map(Some)
        }
        None => Ok(None),
    }
}

async fn upsert_message(
    conn: &mut SqliteConnection,
    mut message: Message,
    at: Timestamp,
) -> Result<Upsert, StoreError> {
    message.read_count = None;
    let old = load_message(conn, message.id).await?.map(|mut old| {
        old.read_count = None;
        old
    });
    let mut unsent_at = None;
    if let Some(old) = &old {
        if old.unsent {
            message.unsent = true;
            let id = message.id.get();
            unsent_at = sqlx::query_scalar!("SELECT unsent_at FROM message WHERE id = ?1", id)
                .fetch_one(&mut *conn)
                .await
                .map_err(db)?;
        }
        if message.reactions.is_empty() {
            message.reactions.clone_from(&old.reactions);
        }
        if *old == message {
            return Ok(Upsert::Unchanged);
        }
    }
    if message.unsent && unsent_at.is_none() {
        unsent_at = Some(at.millis());
    }

    let id = message.id.get();
    let chat_mid = message.chat.as_str();
    let from_mid = message.from.as_str();
    let to_mid = message.to.as_str();
    let created_at = message.created_at.millis();
    let content_type = message.content_type.to_i32();
    let text = message.text.as_ref().map(|t| t.expose().as_str());
    let metadata = to_json(&message.metadata)?;
    let rich = message
        .rich
        .as_ref()
        .map(|r| to_json(r.expose()))
        .transpose()?;
    let related_id = message.related.map(|r| r.id.get());
    let relation = message.related.map(|r| r.relation.to_i32());
    let (e2ee, e2ee_failure) = e2ee_columns(message.e2ee);
    let client_msg_id = message.client_msg_id.map(|id| id.to_string());
    sqlx::query!(
        "INSERT INTO message (id, chat_mid, from_mid, to_mid, created_at, content_type, text,
                              metadata, rich, related_id, relation, e2ee, e2ee_failure,
                              client_msg_id, unsent_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)
         ON CONFLICT (id) DO UPDATE SET
             chat_mid = excluded.chat_mid, from_mid = excluded.from_mid,
             to_mid = excluded.to_mid, created_at = excluded.created_at,
             content_type = excluded.content_type, text = excluded.text,
             metadata = excluded.metadata, rich = excluded.rich,
             related_id = excluded.related_id, relation = excluded.relation,
             e2ee = excluded.e2ee, e2ee_failure = excluded.e2ee_failure,
             client_msg_id = excluded.client_msg_id, unsent_at = excluded.unsent_at",
        id,
        chat_mid,
        from_mid,
        to_mid,
        created_at,
        content_type,
        text,
        metadata,
        rich,
        related_id,
        relation,
        e2ee,
        e2ee_failure,
        client_msg_id,
        unsent_at
    )
    .execute(&mut *conn)
    .await
    .map_err(db)?;

    sqlx::query!("DELETE FROM reaction WHERE message_id = ?1", id)
        .execute(&mut *conn)
        .await
        .map_err(db)?;
    for (seq, reaction) in (1_i64..).zip(&message.reactions) {
        let actor = reaction.from.as_str();
        let kind = to_json(&reaction.kind)?;
        let at = reaction.at.millis();
        sqlx::query!(
            "INSERT INTO reaction (message_id, actor_mid, kind, at, seq) VALUES (?1, ?2, ?3, ?4, ?5)",
            id,
            actor,
            kind,
            at,
            seq
        )
        .execute(&mut *conn)
        .await
        .map_err(db)?;
    }
    Ok(if old.is_some() {
        Upsert::Updated
    } else {
        Upsert::Inserted
    })
}

async fn mark_unsent(
    conn: &mut SqliteConnection,
    id: MessageId,
    at: Timestamp,
) -> Result<bool, StoreError> {
    let (id, at) = (id.get(), at.millis());
    let done = sqlx::query!(
        "UPDATE message SET unsent_at = ?2 WHERE id = ?1 AND unsent_at IS NULL",
        id,
        at
    )
    .execute(&mut *conn)
    .await
    .map_err(db)?;
    Ok(done.rows_affected() > 0)
}

async fn set_reaction(
    conn: &mut SqliteConnection,
    id: MessageId,
    actor: &Mid,
    reaction: Option<ReactionKind>,
    at: Timestamp,
) -> Result<bool, StoreError> {
    let (id, actor, at) = (id.get(), actor.as_str(), at.millis());
    let exists = sqlx::query_scalar!("SELECT 1 AS one FROM message WHERE id = ?1", id)
        .fetch_optional(&mut *conn)
        .await
        .map_err(db)?;
    if exists.is_none() {
        return Ok(false);
    }
    let current = sqlx::query_scalar!(
        "SELECT kind FROM reaction WHERE message_id = ?1 AND actor_mid = ?2",
        id,
        actor
    )
    .fetch_optional(&mut *conn)
    .await
    .map_err(db)?;
    let current = current
        .as_deref()
        .map(from_json::<ReactionKind>)
        .transpose()?;
    match (current, reaction) {
        (None, None) => Ok(false),
        (Some(_), None) => {
            sqlx::query!(
                "DELETE FROM reaction WHERE message_id = ?1 AND actor_mid = ?2",
                id,
                actor
            )
            .execute(&mut *conn)
            .await
            .map_err(db)?;
            Ok(true)
        }
        (Some(current), Some(kind)) if current == kind => Ok(false),
        (Some(_), Some(kind)) => {
            let kind = to_json(&kind)?;
            sqlx::query!(
                "UPDATE reaction SET kind = ?3, at = ?4 WHERE message_id = ?1 AND actor_mid = ?2",
                id,
                actor,
                kind,
                at
            )
            .execute(&mut *conn)
            .await
            .map_err(db)?;
            Ok(true)
        }
        (None, Some(kind)) => {
            let kind = to_json(&kind)?;
            sqlx::query!(
                "INSERT INTO reaction (message_id, actor_mid, kind, at, seq)
                 VALUES (?1, ?2, ?3, ?4,
                         (SELECT COALESCE(MAX(seq), 0) + 1 FROM reaction WHERE message_id = ?1))",
                id,
                actor,
                kind,
                at
            )
            .execute(&mut *conn)
            .await
            .map_err(db)?;
            Ok(true)
        }
    }
}

async fn set_read_marker(
    conn: &mut SqliteConnection,
    marker: &ReadMarker,
) -> Result<bool, StoreError> {
    let (chat, reader, up_to) = (
        marker.chat.as_str(),
        marker.reader.as_str(),
        marker.up_to.get(),
    );
    let done = sqlx::query!(
        "INSERT INTO read_marker (chat_mid, reader_mid, up_to) VALUES (?1, ?2, ?3)
         ON CONFLICT (chat_mid, reader_mid) DO UPDATE SET up_to = excluded.up_to
         WHERE excluded.up_to > read_marker.up_to",
        chat,
        reader,
        up_to
    )
    .execute(&mut *conn)
    .await
    .map_err(db)?;
    Ok(done.rows_affected() > 0)
}

async fn load_contact(conn: &mut SqliteConnection, m: &Mid) -> Result<Option<Contact>, StoreError> {
    let key = m.as_str();
    let row = sqlx::query!(
        "SELECT mid, display_name, display_name_override, status_message, picture_path, status,
                relation, favorite
         FROM contact WHERE mid = ?1",
        key
    )
    .fetch_optional(&mut *conn)
    .await
    .map_err(db)?;
    row.map(|row| {
        Ok(Contact {
            mid: mid(&row.mid)?,
            display_name: row.display_name,
            display_name_override: row.display_name_override,
            status_message: row.status_message,
            picture_path: row.picture_path,
            status: ContactStatus::from_i32(int32(row.status)?),
            relation: row
                .relation
                .map(|r| int32(r).map(ContactRelation::from_i32))
                .transpose()?,
            favorite: row.favorite != 0,
        })
    })
    .transpose()
}

async fn upsert_contact(
    conn: &mut SqliteConnection,
    contact: &Contact,
) -> Result<Upsert, StoreError> {
    let old = load_contact(conn, &contact.mid).await?;
    if old.as_ref() == Some(contact) {
        return Ok(Upsert::Unchanged);
    }
    let key = contact.mid.as_str();
    let status = contact.status.to_i32();
    let relation = contact.relation.map(ContactRelation::to_i32);
    let favorite = i64::from(contact.favorite);
    sqlx::query!(
        "INSERT INTO contact (mid, display_name, display_name_override, status_message,
                              picture_path, status, relation, favorite)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
         ON CONFLICT (mid) DO UPDATE SET
             display_name = excluded.display_name,
             display_name_override = excluded.display_name_override,
             status_message = excluded.status_message, picture_path = excluded.picture_path,
             status = excluded.status, relation = excluded.relation,
             favorite = excluded.favorite",
        key,
        contact.display_name,
        contact.display_name_override,
        contact.status_message,
        contact.picture_path,
        status,
        relation,
        favorite
    )
    .execute(&mut *conn)
    .await
    .map_err(db)?;
    Ok(if old.is_some() {
        Upsert::Updated
    } else {
        Upsert::Inserted
    })
}

async fn load_chat(conn: &mut SqliteConnection, id: &ChatId) -> Result<Option<Chat>, StoreError> {
    let key = id.as_str();
    let Some(row) = sqlx::query!(
        "SELECT name, picture_path, created_at, notifications_disabled, favorite_at, has_group,
                creator, prevented_join_by_ticket, auto_name
         FROM chat WHERE chat_mid = ?1",
        key
    )
    .fetch_optional(&mut *conn)
    .await
    .map_err(db)?
    else {
        return Ok(None);
    };
    let group = if row.has_group != 0 {
        let mut extra = GroupExtra {
            creator: row.creator.as_deref().map(mid).transpose()?,
            members: Default::default(),
            invitees: Default::default(),
            prevented_join_by_ticket: row.prevented_join_by_ticket != 0,
            auto_name: row.auto_name != 0,
        };
        let members = sqlx::query!(
            "SELECT state, member_mid, since FROM chat_member WHERE chat_mid = ?1",
            key
        )
        .fetch_all(&mut *conn)
        .await
        .map_err(db)?;
        for member in members {
            let list = match member.state.as_str() {
                "joined" => &mut extra.members,
                "invited" => &mut extra.invitees,
                _ => return Err(corrupt("membership state")),
            };
            list.insert(
                mid(&member.member_mid)?,
                Timestamp::from_millis(member.since),
            );
        }
        Some(extra)
    } else {
        None
    };
    Ok(Some(Chat {
        id: id.clone(),
        name: row.name,
        picture_path: row.picture_path,
        created_at: row.created_at.map(Timestamp::from_millis),
        notifications_disabled: row.notifications_disabled != 0,
        favorite_at: row.favorite_at.map(Timestamp::from_millis),
        group,
    }))
}

async fn insert_member(
    conn: &mut SqliteConnection,
    chat: &str,
    state: &str,
    member: &Mid,
    since: Timestamp,
) -> Result<(), StoreError> {
    let (member, since) = (member.as_str(), since.millis());
    sqlx::query!(
        "INSERT INTO chat_member (chat_mid, state, member_mid, since) VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT (chat_mid, state, member_mid) DO UPDATE SET since = excluded.since",
        chat,
        state,
        member,
        since
    )
    .execute(&mut *conn)
    .await
    .map_err(db)?;
    Ok(())
}

async fn upsert_chat(conn: &mut SqliteConnection, chat: &Chat) -> Result<Upsert, StoreError> {
    let old = load_chat(conn, &chat.id).await?;
    if old.as_ref() == Some(chat) {
        return Ok(Upsert::Unchanged);
    }
    let key = chat.id.as_str();
    let created_at = chat.created_at.map(Timestamp::millis);
    let notifications_disabled = i64::from(chat.notifications_disabled);
    let favorite_at = chat.favorite_at.map(Timestamp::millis);
    let group = chat.group.as_ref();
    let has_group = i64::from(group.is_some());
    let creator = group.and_then(|g| g.creator.as_ref()).map(Mid::as_str);
    let prevented = i64::from(group.is_some_and(|g| g.prevented_join_by_ticket));
    let auto_name = i64::from(group.is_some_and(|g| g.auto_name));
    sqlx::query!(
        "INSERT INTO chat (chat_mid, name, picture_path, created_at, notifications_disabled,
                           favorite_at, has_group, creator, prevented_join_by_ticket, auto_name)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
         ON CONFLICT (chat_mid) DO UPDATE SET
             name = excluded.name, picture_path = excluded.picture_path,
             created_at = excluded.created_at,
             notifications_disabled = excluded.notifications_disabled,
             favorite_at = excluded.favorite_at, has_group = excluded.has_group,
             creator = excluded.creator,
             prevented_join_by_ticket = excluded.prevented_join_by_ticket,
             auto_name = excluded.auto_name",
        key,
        chat.name,
        chat.picture_path,
        created_at,
        notifications_disabled,
        favorite_at,
        has_group,
        creator,
        prevented,
        auto_name
    )
    .execute(&mut *conn)
    .await
    .map_err(db)?;
    sqlx::query!("DELETE FROM chat_member WHERE chat_mid = ?1", key)
        .execute(&mut *conn)
        .await
        .map_err(db)?;
    if let Some(group) = group {
        for (member, since) in &group.members {
            insert_member(conn, key, "joined", member, *since).await?;
        }
        for (invitee, since) in &group.invitees {
            insert_member(conn, key, "invited", invitee, *since).await?;
        }
    }
    Ok(if old.is_some() {
        Upsert::Updated
    } else {
        Upsert::Inserted
    })
}

async fn remove_chat(conn: &mut SqliteConnection, id: &ChatId) -> Result<bool, StoreError> {
    let key = id.as_str();
    let mut removed = 0;
    removed += sqlx::query!("DELETE FROM chat WHERE chat_mid = ?1", key)
        .execute(&mut *conn)
        .await
        .map_err(db)?
        .rows_affected();
    removed += sqlx::query!("DELETE FROM chat_e2ee WHERE chat_mid = ?1", key)
        .execute(&mut *conn)
        .await
        .map_err(db)?
        .rows_affected();
    removed += sqlx::query!("DELETE FROM message WHERE chat_mid = ?1", key)
        .execute(&mut *conn)
        .await
        .map_err(db)?
        .rows_affected();
    removed += sqlx::query!("DELETE FROM read_marker WHERE chat_mid = ?1", key)
        .execute(&mut *conn)
        .await
        .map_err(db)?
        .rows_affected();
    Ok(removed > 0)
}

async fn is_member(
    conn: &mut SqliteConnection,
    chat: &str,
    state: &str,
    member: &str,
) -> Result<bool, StoreError> {
    let row = sqlx::query_scalar!(
        "SELECT 1 AS one FROM chat_member WHERE chat_mid = ?1 AND state = ?2 AND member_mid = ?3",
        chat,
        state,
        member
    )
    .fetch_optional(&mut *conn)
    .await
    .map_err(db)?;
    Ok(row.is_some())
}

async fn delete_member(
    conn: &mut SqliteConnection,
    chat: &str,
    state: &str,
    member: &str,
) -> Result<bool, StoreError> {
    let done = sqlx::query!(
        "DELETE FROM chat_member WHERE chat_mid = ?1 AND state = ?2 AND member_mid = ?3",
        chat,
        state,
        member
    )
    .execute(&mut *conn)
    .await
    .map_err(db)?;
    Ok(done.rows_affected() > 0)
}

async fn membership(
    conn: &mut SqliteConnection,
    chat: &ChatId,
    member: &Mid,
    change: &MembershipChange,
    at: Timestamp,
) -> Result<bool, StoreError> {
    let key = chat.as_str();
    let found = sqlx::query!("UPDATE chat SET has_group = 1 WHERE chat_mid = ?1", key)
        .execute(&mut *conn)
        .await
        .map_err(db)?;
    if found.rows_affected() == 0 {
        return Ok(false);
    }
    let who = member.as_str();
    match change {
        MembershipChange::Joined => {
            let invited = delete_member(conn, key, "invited", who).await?;
            let was_member = is_member(conn, key, "joined", who).await?;
            insert_member(conn, key, "joined", member, at).await?;
            Ok(!was_member || invited)
        }
        MembershipChange::Left | MembershipChange::Removed { .. } => {
            delete_member(conn, key, "joined", who).await
        }
        MembershipChange::Invited => {
            let was_invited = is_member(conn, key, "invited", who).await?;
            insert_member(conn, key, "invited", member, at).await?;
            Ok(!was_invited)
        }
        MembershipChange::InvitationCancelled | MembershipChange::InvitationRejected => {
            delete_member(conn, key, "invited", who).await
        }
    }
}

async fn load_profile(conn: &mut SqliteConnection) -> Result<Option<Profile>, StoreError> {
    let row = sqlx::query!(
        "SELECT mid, display_name, status_message, picture_path, region_code
         FROM profile WHERE id = 1"
    )
    .fetch_optional(&mut *conn)
    .await
    .map_err(db)?;
    row.map(|row| {
        Ok(Profile {
            mid: mid(&row.mid)?,
            display_name: row.display_name,
            status_message: row.status_message,
            picture_path: row.picture_path,
            region_code: row.region_code,
        })
    })
    .transpose()
}

async fn store_profile(conn: &mut SqliteConnection, profile: &Profile) -> Result<(), StoreError> {
    let me = profile.mid.as_str();
    sqlx::query!(
        "INSERT INTO profile (id, mid, display_name, status_message, picture_path, region_code)
         VALUES (1, ?1, ?2, ?3, ?4, ?5)
         ON CONFLICT (id) DO UPDATE SET
             mid = excluded.mid, display_name = excluded.display_name,
             status_message = excluded.status_message, picture_path = excluded.picture_path,
             region_code = excluded.region_code",
        me,
        profile.display_name,
        profile.status_message,
        profile.picture_path,
        profile.region_code
    )
    .execute(&mut *conn)
    .await
    .map_err(db)?;
    Ok(())
}

async fn key_changed(
    conn: &mut SqliteConnection,
    peer: &Mid,
    fingerprint: Option<&KeyFingerprint>,
) -> Result<bool, StoreError> {
    let key = peer.as_str();
    let new = fingerprint.map(|f| f.0.as_str());
    let old = sqlx::query_scalar!(
        "SELECT fingerprint FROM key_fingerprint WHERE mid = ?1",
        key
    )
    .fetch_optional(&mut *conn)
    .await
    .map_err(db)?;
    if old.as_ref().is_some_and(|old| old.as_deref() == new) {
        return Ok(false);
    }
    sqlx::query!(
        "INSERT INTO key_fingerprint (mid, fingerprint) VALUES (?1, ?2)
         ON CONFLICT (mid) DO UPDATE SET fingerprint = excluded.fingerprint",
        key,
        new
    )
    .execute(&mut *conn)
    .await
    .map_err(db)?;
    Ok(true)
}

/// Applies one sync change; `true` if it changed stored state (always for the stateless
/// `MissedCall` and `OwnKeyChanged`).
async fn apply(conn: &mut SqliteConnection, change: &SyncChange) -> Result<bool, StoreError> {
    let at = change.at;
    match &change.event {
        DomainEvent::MessageUpserted(message) => {
            Ok(upsert_message(conn, message.clone(), at).await?.changed())
        }
        DomainEvent::MessageUnsent { message, .. } => mark_unsent(conn, *message, at).await,
        DomainEvent::ReactionChanged {
            message,
            actor,
            reaction,
            ..
        } => set_reaction(conn, *message, actor, reaction.clone(), at).await,
        DomainEvent::Read(marker) => set_read_marker(conn, marker).await,
        DomainEvent::Membership {
            chat,
            member,
            change: what,
        } => membership(conn, chat, member, what, at).await,
        DomainEvent::ContactUpdated(contact) => Ok(upsert_contact(conn, contact).await?.changed()),
        DomainEvent::ProfileUpdated(profile) => {
            if load_profile(conn).await?.as_ref() == Some(profile) {
                return Ok(false);
            }
            store_profile(conn, profile).await?;
            Ok(true)
        }
        DomainEvent::ChatUpdated(chat) => Ok(upsert_chat(conn, chat).await?.changed()),
        DomainEvent::ChatRemoved { chat } => remove_chat(conn, chat).await,
        DomainEvent::KeyChanged { mid, fingerprint } => {
            key_changed(conn, mid, fingerprint.as_ref()).await
        }
        DomainEvent::MissedCall { .. } | DomainEvent::OwnKeyChanged => Ok(true),
    }
}

/// The last message of a chat by `(created_at, id)`, without reactions (for the preview).
async fn last_message(
    conn: &mut SqliteConnection,
    chat: &str,
) -> Result<Option<Message>, StoreError> {
    sqlx::query_as!(
        MessageRow,
        r#"SELECT id, chat_mid, from_mid, to_mid, created_at, content_type, text, metadata, rich,
                  related_id, relation, e2ee, e2ee_failure, client_msg_id, unsent_at,
                  NULL AS "read_count?: i64"
           FROM message WHERE chat_mid = ?1 ORDER BY created_at DESC, id DESC LIMIT 1"#,
        chat
    )
    .fetch_optional(&mut *conn)
    .await
    .map_err(db)?
    .map(|row| row.decode(Vec::new()))
    .transpose()
}

async fn list_entry(
    conn: &mut SqliteConnection,
    id: &ChatId,
) -> Result<Option<ChatListEntry>, StoreError> {
    let details = load_chat(conn, id).await?;
    let key = id.as_str();
    let last = last_message(conn, key).await?;
    if details.is_none() && last.is_none() {
        return Ok(None);
    }
    let contact = match id.kind() {
        ChatKind::Peer => load_contact(conn, id.mid()).await?,
        ChatKind::Group | ChatKind::Room => None,
    };
    let unread = sqlx::query_scalar!(
        r#"SELECT COUNT(*) AS "n!: i64" FROM message m
           WHERE m.chat_mid = ?1
             AND m.from_mid IS NOT (SELECT mid FROM profile WHERE id = 1)
             AND m.id > COALESCE((SELECT up_to FROM read_marker
                                  WHERE chat_mid = ?1
                                    AND reader_mid = (SELECT mid FROM profile WHERE id = 1)), 0)"#,
        key
    )
    .fetch_one(&mut *conn)
    .await
    .map_err(db)?;
    let e2ee = sqlx::query!(
        "SELECT sealable, consent FROM chat_e2ee WHERE chat_mid = ?1",
        key
    )
    .fetch_optional(&mut *conn)
    .await
    .map_err(db)?;
    let encryption = match e2ee {
        None => ChatEncryption::Unknown,
        Some(row) => match row.sealable {
            None => ChatEncryption::Unknown,
            Some(0) => ChatEncryption::NotSealed(consent(&row.consent)?),
            Some(_) => ChatEncryption::Sealed,
        },
    };
    let name = details
        .as_ref()
        .map(|c| c.name.clone())
        .or_else(|| contact.as_ref().map(|c| c.name().to_owned()))
        .unwrap_or_else(|| id.as_str().to_owned());
    Ok(Some(ChatListEntry {
        chat: id.clone(),
        name,
        has_picture: details.as_ref().map_or_else(
            || contact.as_ref().is_some_and(|c| c.picture_path.is_some()),
            |c| c.picture_path.is_some(),
        ),
        last_message: last.as_ref().map(preview),
        unread: u32::try_from(unread).map_err(|_| corrupt("unread count"))?,
        encryption,
        muted: details.as_ref().is_some_and(|c| c.notifications_disabled),
        favorite: details.as_ref().map_or_else(
            || contact.as_ref().is_some_and(|c| c.favorite),
            |c| c.favorite_at.is_some(),
        ),
        last_activity: last
            .as_ref()
            .map(|m| m.created_at)
            .or_else(|| details.as_ref().and_then(|c| c.created_at))
            .unwrap_or(Timestamp::from_millis(0)),
    }))
}

struct OutboxRow {
    outgoing: String,
    queued_at: i64,
    state: String,
}

impl OutboxRow {
    fn decode(self) -> Result<OutboxEntry, StoreError> {
        Ok(OutboxEntry {
            outgoing: from_json(&self.outgoing)?,
            queued_at: Timestamp::from_millis(self.queued_at),
            state: from_json(&self.state)?,
        })
    }
}

/// `text LIKE` pattern matching `needle` anywhere, with `\` escaping the wildcards.
fn like_pattern(needle: &str) -> String {
    let mut pattern = String::with_capacity(needle.len() + 2);
    pattern.push('%');
    for c in needle.chars() {
        if matches!(c, '%' | '_' | '\\') {
            pattern.push('\\');
        }
        pattern.push(c);
    }
    pattern.push('%');
    pattern
}

/// An FTS5 phrase query matching `needle` as one string.
fn fts_phrase(needle: &str) -> String {
    format!("\"{}\"", needle.replace('"', "\"\""))
}

impl SqlStore {
    pub(super) async fn begin_read(&self) -> Result<Transaction<'static, Sqlite>, StoreError> {
        self.reader.begin().await.map_err(db)
    }

    pub(super) async fn begin_write(&self) -> Result<Transaction<'static, Sqlite>, StoreError> {
        self.writer.begin_with("BEGIN IMMEDIATE").await.map_err(db)
    }

    pub(super) async fn commit(&self, tx: Transaction<'static, Sqlite>) -> Result<(), StoreError> {
        tx.commit().await.map_err(db)?;
        self.wrote();
        Ok(())
    }
}

impl AccountRepo for SqlStore {
    async fn profile(&self) -> Result<Option<Profile>, StoreError> {
        let mut conn = self.reader.acquire().await.map_err(db)?;
        load_profile(&mut conn).await
    }

    async fn set_profile(&self, profile: Profile) -> Result<(), StoreError> {
        let mut tx = self.begin_write().await?;
        store_profile(&mut tx, &profile).await?;
        self.commit(tx).await
    }

    async fn settings(&self) -> Result<Settings, StoreError> {
        let value = sqlx::query_scalar!("SELECT value FROM kv WHERE key = ?1", SETTINGS_KEY)
            .fetch_optional(&self.reader)
            .await
            .map_err(db)?;
        value.map_or_else(|| Ok(Settings::default()), |v| from_json(&v))
    }

    async fn set_settings(&self, settings: Settings) -> Result<(), StoreError> {
        let value = to_json(&settings)?;
        let mut tx = self.begin_write().await?;
        sqlx::query!(
            "INSERT INTO kv (key, value) VALUES (?1, ?2)
             ON CONFLICT (key) DO UPDATE SET value = excluded.value",
            SETTINGS_KEY,
            value
        )
        .execute(&mut *tx)
        .await
        .map_err(db)?;
        self.commit(tx).await
    }
}

impl ContactRepo for SqlStore {
    async fn upsert_contact(&self, contact: Contact) -> Result<Upsert, StoreError> {
        let mut tx = self.begin_write().await?;
        let done = upsert_contact(&mut tx, &contact).await?;
        self.commit(tx).await?;
        Ok(done)
    }

    async fn contacts(&self, mids: &[Mid]) -> Result<Vec<Contact>, StoreError> {
        let mut tx = self.begin_read().await?;
        let mut found = Vec::with_capacity(mids.len());
        for m in mids {
            found.extend(load_contact(&mut tx, m).await?);
        }
        Ok(found)
    }
}

impl ChatRepo for SqlStore {
    async fn upsert_chat(&self, chat: Chat) -> Result<Upsert, StoreError> {
        let mut tx = self.begin_write().await?;
        let done = upsert_chat(&mut tx, &chat).await?;
        self.commit(tx).await?;
        Ok(done)
    }

    async fn chat(&self, id: &ChatId) -> Result<Option<Chat>, StoreError> {
        let mut tx = self.begin_read().await?;
        load_chat(&mut tx, id).await
    }

    async fn remove_chat(&self, id: &ChatId) -> Result<bool, StoreError> {
        let mut tx = self.begin_write().await?;
        let removed = remove_chat(&mut tx, id).await?;
        self.commit(tx).await?;
        Ok(removed)
    }

    async fn set_sealable(&self, id: &ChatId, sealable: bool) -> Result<(), StoreError> {
        let (key, sealable) = (id.as_str(), i64::from(sealable));
        let mut tx = self.begin_write().await?;
        sqlx::query!(
            "INSERT INTO chat_e2ee (chat_mid, sealable) VALUES (?1, ?2)
             ON CONFLICT (chat_mid) DO UPDATE SET sealable = excluded.sealable",
            key,
            sealable
        )
        .execute(&mut *tx)
        .await
        .map_err(db)?;
        self.commit(tx).await
    }

    async fn plaintext_consent(&self, id: &ChatId) -> Result<PlaintextConsent, StoreError> {
        let key = id.as_str();
        let value = sqlx::query_scalar!("SELECT consent FROM chat_e2ee WHERE chat_mid = ?1", key)
            .fetch_optional(&self.reader)
            .await
            .map_err(db)?;
        value.map_or(Ok(PlaintextConsent::NotAsked), |v| consent(&v))
    }

    async fn set_plaintext_consent(
        &self,
        id: &ChatId,
        consent: PlaintextConsent,
    ) -> Result<(), StoreError> {
        let (key, consent) = (id.as_str(), consent_column(consent));
        let mut tx = self.begin_write().await?;
        sqlx::query!(
            "INSERT INTO chat_e2ee (chat_mid, consent) VALUES (?1, ?2)
             ON CONFLICT (chat_mid) DO UPDATE SET consent = excluded.consent",
            key,
            consent
        )
        .execute(&mut *tx)
        .await
        .map_err(db)?;
        self.commit(tx).await
    }

    async fn list_entry(&self, id: &ChatId) -> Result<Option<ChatListEntry>, StoreError> {
        let mut tx = self.begin_read().await?;
        list_entry(&mut tx, id).await
    }

    async fn list_entries(&self) -> Result<Vec<ChatListEntry>, StoreError> {
        let mut tx = self.begin_read().await?;
        let ids = sqlx::query_scalar!(
            r#"SELECT chat_mid AS "chat_mid!" FROM chat
               UNION SELECT chat_mid FROM message"#
        )
        .fetch_all(&mut *tx)
        .await
        .map_err(db)?;
        let mut entries = Vec::with_capacity(ids.len());
        for id in ids {
            entries.extend(list_entry(&mut tx, &chat_id(&id)?).await?);
        }
        entries.sort_by(|a, b| {
            b.last_activity
                .cmp(&a.last_activity)
                .then_with(|| a.chat.cmp(&b.chat))
        });
        Ok(entries)
    }
}

impl MessageRepo for SqlStore {
    async fn upsert_message(&self, message: Message) -> Result<Upsert, StoreError> {
        let mut tx = self.begin_write().await?;
        let done = upsert_message(&mut tx, message, Timestamp::from_millis(now_millis())).await?;
        self.commit(tx).await?;
        Ok(done)
    }

    async fn message(&self, id: MessageId) -> Result<Option<Message>, StoreError> {
        let mut tx = self.begin_read().await?;
        load_message(&mut tx, id).await
    }

    async fn history(&self, request: &HistoryRequest) -> Result<HistoryPage, StoreError> {
        let limit = match request.limit {
            0 => HISTORY_PAGE_SIZE,
            n => n,
        };
        let chat = request.chat.as_str();
        let before_at = request.before.map(|c| c.created_at.millis());
        let before_id = request.before.map(|c| c.id.get());
        // One more than the page, to learn whether older messages exist.
        let fetch = i64::from(limit) + 1;
        let mut tx = self.begin_read().await?;
        let mut rows = sqlx::query_as!(
            MessageRow,
            r#"SELECT m.id, m.chat_mid, m.from_mid, m.to_mid, m.created_at, m.content_type,
                      m.text, m.metadata, m.rich, m.related_id, m.relation, m.e2ee,
                      m.e2ee_failure, m.client_msg_id, m.unsent_at,
                      CASE WHEN m.from_mid = (SELECT mid FROM profile WHERE id = 1) THEN
                          (SELECT COUNT(*) FROM read_marker r
                           WHERE r.chat_mid = m.chat_mid AND r.reader_mid <> m.from_mid
                             AND r.up_to >= m.id)
                      END AS "read_count?: i64"
               FROM message m
               WHERE m.chat_mid = ?1
                 AND (?2 IS NULL OR m.created_at < ?2 OR (m.created_at = ?2 AND m.id < ?3))
               ORDER BY m.created_at DESC, m.id DESC
               LIMIT ?4"#,
            chat,
            before_at,
            before_id,
            fetch
        )
        .fetch_all(&mut *tx)
        .await
        .map_err(db)?;
        let more = rows.len() > usize::from(limit);
        rows.truncate(usize::from(limit));
        let mut messages = Vec::with_capacity(rows.len());
        for row in rows.into_iter().rev() {
            let reactions = reactions(&mut tx, row.id).await?;
            messages.push(row.decode(reactions)?);
        }
        Ok(HistoryPage {
            chat: request.chat.clone(),
            older: more
                .then(|| messages.first().map(HistoryCursor::before))
                .flatten(),
            messages,
        })
    }

    async fn mark_unsent(&self, id: MessageId) -> Result<bool, StoreError> {
        let mut tx = self.begin_write().await?;
        let done = mark_unsent(&mut tx, id, Timestamp::from_millis(now_millis())).await?;
        self.commit(tx).await?;
        Ok(done)
    }

    async fn set_reaction(
        &self,
        id: MessageId,
        actor: &Mid,
        reaction: Option<ReactionKind>,
        at: Timestamp,
    ) -> Result<bool, StoreError> {
        let mut tx = self.begin_write().await?;
        let done = set_reaction(&mut tx, id, actor, reaction, at).await?;
        self.commit(tx).await?;
        Ok(done)
    }

    async fn set_read_marker(&self, marker: ReadMarker) -> Result<bool, StoreError> {
        let mut tx = self.begin_write().await?;
        let done = set_read_marker(&mut tx, &marker).await?;
        self.commit(tx).await?;
        Ok(done)
    }

    async fn read_marker(
        &self,
        chat: &ChatId,
        reader: &Mid,
    ) -> Result<Option<MessageId>, StoreError> {
        let (chat, reader) = (chat.as_str(), reader.as_str());
        sqlx::query_scalar!(
            "SELECT up_to FROM read_marker WHERE chat_mid = ?1 AND reader_mid = ?2",
            chat,
            reader
        )
        .fetch_optional(&self.reader)
        .await
        .map_err(db)?
        .map(message_id)
        .transpose()
    }

    async fn search(&self, query: &SearchQuery) -> Result<Vec<SearchHit>, StoreError> {
        let needle = query.text.expose().to_ascii_lowercase();
        let limit = usize::from(query.limit);
        if needle.is_empty() || limit == 0 {
            return Ok(Vec::new());
        }
        let chat = query.chat.as_ref().map(ChatId::as_str);
        let mut conn = self.reader.acquire().await.map_err(db)?;
        // Candidates newest first; the exact (ASCII-case-insensitive) match and the snippet
        // come from `search_hit`, so the index only has to over-approximate.
        let mut rows = if needle.chars().count() >= 3 {
            sqlx::query(SEARCH_FTS)
                .bind(fts_phrase(&needle))
                .bind(chat)
                .fetch(&mut *conn)
        } else {
            sqlx::query(SEARCH_LIKE)
                .bind(like_pattern(&needle))
                .bind(chat)
                .fetch(&mut *conn)
        };
        let mut hits = Vec::new();
        while let Some(row) = rows.try_next().await.map_err(db)? {
            let Some(text) = row.try_get::<Option<String>, _>("text").map_err(db)? else {
                continue;
            };
            let hit = search_hit(
                chat_id(row.try_get("chat_mid").map_err(db)?)?,
                message_id(row.try_get("id").map_err(db)?)?,
                mid(row.try_get("from_mid").map_err(db)?)?,
                Timestamp::from_millis(row.try_get("created_at").map_err(db)?),
                &text,
                &needle,
            );
            hits.extend(hit);
            if hits.len() == limit {
                break;
            }
        }
        Ok(hits)
    }
}

impl OutboxRepo for SqlStore {
    async fn enqueue(&self, entry: OutboxEntry) -> Result<Upsert, StoreError> {
        let id = entry.outgoing.client_msg_id.to_string();
        let outgoing = to_json(&entry.outgoing)?;
        let queued_at = entry.queued_at.millis();
        let state = to_json(&entry.state)?;
        let mut tx = self.begin_write().await?;
        let done = sqlx::query!(
            "INSERT INTO outbox (client_msg_id, outgoing, queued_at, state)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT (client_msg_id) DO NOTHING",
            id,
            outgoing,
            queued_at,
            state
        )
        .execute(&mut *tx)
        .await
        .map_err(db)?;
        self.commit(tx).await?;
        Ok(if done.rows_affected() > 0 {
            Upsert::Inserted
        } else {
            Upsert::Unchanged
        })
    }

    async fn set_outbox_state(
        &self,
        id: ClientMsgId,
        state: SendState,
    ) -> Result<OutboxEntry, StoreError> {
        let id = id.to_string();
        let state = to_json(&state)?;
        let mut tx = self.begin_write().await?;
        let row = sqlx::query_as!(
            OutboxRow,
            "UPDATE outbox SET state = ?2 WHERE client_msg_id = ?1
             RETURNING outgoing, queued_at, state",
            id,
            state
        )
        .fetch_optional(&mut *tx)
        .await
        .map_err(db)?
        .ok_or(StoreError::NotFound)?;
        self.commit(tx).await?;
        row.decode()
    }

    async fn outbox_entry(&self, id: ClientMsgId) -> Result<Option<OutboxEntry>, StoreError> {
        let id = id.to_string();
        sqlx::query_as!(
            OutboxRow,
            "SELECT outgoing, queued_at, state FROM outbox WHERE client_msg_id = ?1",
            id
        )
        .fetch_optional(&self.reader)
        .await
        .map_err(db)?
        .map(OutboxRow::decode)
        .transpose()
    }

    async fn remove_outbox(&self, id: ClientMsgId) -> Result<bool, StoreError> {
        let id = id.to_string();
        let mut tx = self.begin_write().await?;
        let done = sqlx::query!("DELETE FROM outbox WHERE client_msg_id = ?1", id)
            .execute(&mut *tx)
            .await
            .map_err(db)?;
        self.commit(tx).await?;
        Ok(done.rows_affected() > 0)
    }

    async fn outbox(&self) -> Result<Vec<OutboxEntry>, StoreError> {
        sqlx::query_as!(
            OutboxRow,
            "SELECT outgoing, queued_at, state FROM outbox ORDER BY seq"
        )
        .fetch_all(&self.reader)
        .await
        .map_err(db)?
        .into_iter()
        .map(OutboxRow::decode)
        .collect()
    }
}

impl SyncRepo for SqlStore {
    async fn cursor(&self) -> Result<SyncCursor, StoreError> {
        let mut tx = self.begin_read().await?;
        let row = sqlx::query!(
            "SELECT revision, global_revision, individual_revision FROM sync_state WHERE id = 1"
        )
        .fetch_optional(&mut *tx)
        .await
        .map_err(db)?;
        let partial = sqlx::query!("SELECT category, revision FROM sync_partial_full")
            .fetch_all(&mut *tx)
            .await
            .map_err(db)?;
        let mut cursor = row.map_or_else(SyncCursor::default, |row| SyncCursor {
            revision: row.revision,
            global_revision: row.global_revision,
            individual_revision: row.individual_revision,
            partial_full_syncs: Default::default(),
        });
        for row in partial {
            cursor
                .partial_full_syncs
                .insert(int32(row.category)?, row.revision);
        }
        Ok(cursor)
    }

    async fn apply_sync(
        &self,
        changes: Vec<SyncChange>,
        cursor: SyncCursor,
    ) -> Result<Vec<DomainEvent>, StoreError> {
        let mut tx = self.begin_write().await?;
        let mut applied = Vec::with_capacity(changes.len());
        for change in changes {
            if apply(&mut tx, &change).await? {
                applied.push(change.event);
            }
        }
        let now = now_millis();
        sqlx::query!(
            "INSERT INTO sync_state (id, revision, global_revision, individual_revision, updated_at)
             VALUES (1, ?1, ?2, ?3, ?4)
             ON CONFLICT (id) DO UPDATE SET
                 revision = excluded.revision, global_revision = excluded.global_revision,
                 individual_revision = excluded.individual_revision,
                 updated_at = excluded.updated_at",
            cursor.revision,
            cursor.global_revision,
            cursor.individual_revision,
            now
        )
        .execute(&mut *tx)
        .await
        .map_err(db)?;
        sqlx::query!("DELETE FROM sync_partial_full")
            .execute(&mut *tx)
            .await
            .map_err(db)?;
        for (category, revision) in &cursor.partial_full_syncs {
            sqlx::query!(
                "INSERT INTO sync_partial_full (category, revision) VALUES (?1, ?2)",
                category,
                revision
            )
            .execute(&mut *tx)
            .await
            .map_err(db)?;
        }
        self.commit(tx).await?;
        Ok(applied)
    }

    async fn next_req_seq(&self, counter: &str) -> Result<i32, StoreError> {
        let mut tx = self.begin_write().await?;
        // Starts at 0 (`next` = 1 after the first value); refuses to move past i32::MAX.
        let value = sqlx::query_scalar!(
            r#"INSERT INTO req_seq (counter, next) VALUES (?1, 1)
               ON CONFLICT (counter) DO UPDATE SET next = next + 1 WHERE next <= 2147483647
               RETURNING next - 1 AS "value!: i64""#,
            counter
        )
        .fetch_optional(&mut *tx)
        .await
        .map_err(db)?;
        self.commit(tx).await?;
        let exhausted = || StoreError::ReqSeqExhausted(counter.to_owned());
        i32::try_from(value.ok_or_else(exhausted)?).map_err(|_| exhausted())
    }
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::*;
    use crate::secret::AccountId;
    use crate::store::DbKey;
    use crate::store::contract::{TestStore, store_contract_tests};
    use crate::store::contract_e2ee::{TestE2eeStore, e2ee_contract_tests};
    use crate::store::contract_media::media_contract_tests;
    use crate::store::contract_sticker::sticker_contract_tests;

    impl TestStore for SqlStore {
        async fn set_next_req_seq(&self, counter: &str, next: i64) {
            sqlx::query!(
                "INSERT INTO req_seq (counter, next) VALUES (?1, ?2)
                 ON CONFLICT (counter) DO UPDATE SET next = excluded.next",
                counter,
                next
            )
            .execute(&self.writer)
            .await
            .unwrap();
        }

        async fn close(&self) {
            SqlStore::close(self).await;
        }
    }

    impl TestE2eeStore for SqlStore {
        async fn peer_key_first_seen(
            &self,
            mid: &Mid,
            key_id: line_protocol::e2ee::KeyId,
        ) -> Option<Timestamp> {
            let mid = mid.as_str();
            sqlx::query_scalar!(
                "SELECT first_seen_at FROM e2ee_peer_key WHERE mid = ?1 AND key_id = ?2",
                mid,
                key_id
            )
            .fetch_optional(&self.reader)
            .await
            .unwrap()
            .map(Timestamp::from_millis)
        }
    }

    async fn open() -> (TempDir, SqlStore) {
        let dir = tempfile::tempdir().unwrap();
        let store = SqlStore::open(
            &dir.path().join("data").join(super::super::DB_FILE_NAME),
            &DbKey::generate(),
            &AccountId::new_random(),
        )
        .await
        .unwrap();
        (dir, store)
    }

    store_contract_tests!(open);
    e2ee_contract_tests!(open);
    media_contract_tests!(open);
    sticker_contract_tests!(open);
}
