-- Initial schema: docs/src/prepare/linux-platform.md §4.6, extended for e2ee.md §17.3.
--
-- One database belongs to one local account: SQLCipher opens it with that account's
-- `db-key` keyring item, so no table carries an account column. Mids are TEXT, message ids
-- are LINE's positive i64, times are unix milliseconds. Never edit an applied migration;
-- add a new file instead (§4.3).

-- The local account this database belongs to (keyring attribute `account`).
CREATE TABLE account (
    id         INTEGER PRIMARY KEY CHECK (id = 1),
    local_uuid TEXT NOT NULL,
    created_at INTEGER NOT NULL
) STRICT;

-- Our own profile; its mid is "me" for read markers, unread and read counts.
CREATE TABLE profile (
    id             INTEGER PRIMARY KEY CHECK (id = 1),
    mid            TEXT NOT NULL,
    display_name   TEXT NOT NULL,
    status_message TEXT,
    picture_path   TEXT
) STRICT;

-- Settings the daemon owns (key `settings`: JSON `Settings`).
CREATE TABLE kv (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL
) STRICT;

-- The sync cursor (line-protocol.md §5.3, §5.4), written with the operations it covers.
CREATE TABLE sync_state (
    id                  INTEGER PRIMARY KEY CHECK (id = 1),
    revision            INTEGER NOT NULL,
    global_revision     INTEGER NOT NULL,
    individual_revision INTEGER NOT NULL,
    updated_at          INTEGER NOT NULL
) STRICT;

-- `lastPartialFullSyncs`: category → revision.
CREATE TABLE sync_partial_full (
    category INTEGER PRIMARY KEY,
    revision INTEGER NOT NULL
) STRICT;

-- `reqSeq` counters by name (line-api.md §1.4): the next value to hand out, never reused.
CREATE TABLE req_seq (
    counter TEXT PRIMARY KEY,
    next    INTEGER NOT NULL CHECK (next >= 0)
) STRICT;

CREATE TABLE contact (
    mid                   TEXT PRIMARY KEY,
    display_name          TEXT NOT NULL,
    display_name_override TEXT,
    status_message        TEXT,
    picture_path          TEXT,
    status                INTEGER NOT NULL,   -- ContactStatus
    relation              INTEGER,            -- ContactRelation
    favorite              INTEGER NOT NULL CHECK (favorite IN (0, 1))
) STRICT;

-- Group and room details (1:1 chats have none).
CREATE TABLE chat (
    chat_mid                 TEXT PRIMARY KEY,
    name                     TEXT NOT NULL,
    picture_path             TEXT,
    created_at               INTEGER,
    notifications_disabled   INTEGER NOT NULL CHECK (notifications_disabled IN (0, 1)),
    favorite_at              INTEGER,
    has_group                INTEGER NOT NULL CHECK (has_group IN (0, 1)),   -- extra.groupExtra
    creator                  TEXT,
    prevented_join_by_ticket INTEGER NOT NULL CHECK (prevented_join_by_ticket IN (0, 1)),
    auto_name                INTEGER NOT NULL CHECK (auto_name IN (0, 1))
) STRICT;

CREATE TABLE chat_member (
    chat_mid   TEXT NOT NULL REFERENCES chat (chat_mid) ON DELETE CASCADE,
    state      TEXT NOT NULL CHECK (state IN ('joined', 'invited')),
    member_mid TEXT NOT NULL,
    since      INTEGER NOT NULL,
    PRIMARY KEY (chat_mid, state, member_mid)
) STRICT;

-- Per-chat Letter Sealing capability and the plaintext answer, asked once per chat (owner
-- decision 2026-12-03). Every chat kind, 1:1 included.
CREATE TABLE chat_e2ee (
    chat_mid TEXT PRIMARY KEY,
    sealable INTEGER CHECK (sealable IN (0, 1)),   -- NULL: not probed
    consent  TEXT NOT NULL DEFAULT 'not_asked'
             CHECK (consent IN ('not_asked', 'granted', 'refused'))
) STRICT;

-- Messages keyed by LINE's id, which is also the FTS rowid. An unsent message keeps its
-- row, marked by `unsent_at` (送信取消).
CREATE TABLE message (
    id            INTEGER PRIMARY KEY,
    chat_mid      TEXT NOT NULL,
    from_mid      TEXT NOT NULL,
    to_mid        TEXT NOT NULL,
    created_at    INTEGER NOT NULL,
    content_type  INTEGER NOT NULL,
    text          TEXT,                     -- plaintext, after opening a sealed message
    metadata      TEXT NOT NULL,            -- JSON map, never key material
    rich          TEXT,                     -- JSON RichContent
    related_id    INTEGER,
    relation      INTEGER,                  -- RelationType
    e2ee          TEXT NOT NULL CHECK (e2ee IN ('plain', 'sealed_v1', 'sealed_v2', 'failed')),
    e2ee_failure  TEXT CHECK (e2ee_failure IN (
                      'unknown_key_id', 'missing_key', 'authentication_failed', 'malformed',
                      'unsupported_version')),
    client_msg_id TEXT,
    unsent_at     INTEGER,
    CHECK ((e2ee = 'failed') = (e2ee_failure IS NOT NULL)),
    CHECK ((related_id IS NULL) = (relation IS NULL))
) STRICT;
CREATE INDEX message_by_chat_time ON message (chat_mid, created_at, id);

-- Substring search for Japanese (§4.5): trigram FTS over `message.text`, kept in sync by
-- triggers. Queried at run time, not through the compile-time checked macros.
CREATE VIRTUAL TABLE message_fts USING fts5 (
    text, content = 'message', content_rowid = 'id', tokenize = 'trigram'
);
CREATE TRIGGER message_ai AFTER INSERT ON message BEGIN
    INSERT INTO message_fts (rowid, text) VALUES (new.id, new.text);
END;
CREATE TRIGGER message_ad AFTER DELETE ON message BEGIN
    INSERT INTO message_fts (message_fts, rowid, text) VALUES ('delete', old.id, old.text);
END;
CREATE TRIGGER message_au AFTER UPDATE OF text ON message BEGIN
    INSERT INTO message_fts (message_fts, rowid, text) VALUES ('delete', old.id, old.text);
    INSERT INTO message_fts (rowid, text) VALUES (new.id, new.text);
END;

-- Reactions in the order they were first set (`seq`).
CREATE TABLE reaction (
    message_id INTEGER NOT NULL REFERENCES message (id) ON DELETE CASCADE,
    actor_mid  TEXT NOT NULL,
    kind       TEXT NOT NULL,               -- JSON ReactionKind
    at         INTEGER NOT NULL,
    seq        INTEGER NOT NULL,
    PRIMARY KEY (message_id, actor_mid)
) STRICT;

-- 既読: the last message each member read, per chat. Only moves forward.
CREATE TABLE read_marker (
    chat_mid   TEXT NOT NULL,
    reader_mid TEXT NOT NULL,
    up_to      INTEGER NOT NULL,
    PRIMARY KEY (chat_mid, reader_mid)
) STRICT;

-- The latest key fingerprint reported for a peer (`DomainEvent::KeyChanged`).
CREATE TABLE key_fingerprint (
    mid         TEXT PRIMARY KEY,
    fingerprint TEXT
) STRICT;

-- The send queue, in queue order (`seq`).
CREATE TABLE outbox (
    seq           INTEGER PRIMARY KEY,
    client_msg_id TEXT NOT NULL UNIQUE,
    outgoing      TEXT NOT NULL,            -- JSON Outgoing
    queued_at     INTEGER NOT NULL,
    state         TEXT NOT NULL             -- JSON SendState
) STRICT;

-- Message media: OBS location and the E2EE key material (`ENC_KM` / `keyMaterial`), which
-- never leaves the encrypted database (e2ee.md §17.3).
CREATE TABLE attachment (
    id                INTEGER PRIMARY KEY,
    message_id        INTEGER NOT NULL REFERENCES message (id) ON DELETE CASCADE,
    kind              TEXT NOT NULL CHECK (kind IN ('image', 'video', 'audio', 'file', 'sticker')),
    obs_oid           TEXT,
    obs_service       TEXT,
    mime              TEXT,
    size              INTEGER,
    width             INTEGER,
    height            INTEGER,
    duration_ms       INTEGER,
    file_name         TEXT,
    sha256            BLOB,
    e2ee_key_material BLOB,
    local_path        TEXT,                 -- relative to the cache or data root
    thumb_path        TEXT,
    state             TEXT NOT NULL DEFAULT 'remote'
                      CHECK (state IN ('remote', 'downloading', 'local', 'failed'))
) STRICT;
CREATE INDEX attachment_by_message ON attachment (message_id);

-- Peer public keys by exact (mid, keyId), with the time each was first seen.
CREATE TABLE e2ee_peer_key (
    mid           TEXT NOT NULL,
    key_id        INTEGER NOT NULL,
    public_key    BLOB NOT NULL,
    first_seen_at INTEGER NOT NULL,
    fetched_at    INTEGER NOT NULL,
    PRIMARY KEY (mid, key_id)
) STRICT;

-- TOFU (e2ee.md §16 D5): the first key seen per peer; a different current key id or key is
-- shown as a key-change notice.
CREATE TABLE e2ee_tofu_key (
    mid           TEXT PRIMARY KEY,
    key_id        INTEGER NOT NULL,
    public_key    BLOB NOT NULL,
    first_seen_at INTEGER NOT NULL
) STRICT;

-- Decrypted group private keys per (chat, groupKeyId).
CREATE TABLE e2ee_group_key (
    chat_mid     TEXT NOT NULL,
    group_key_id INTEGER NOT NULL,
    private_key  BLOB NOT NULL,
    fetched_at   INTEGER NOT NULL,
    PRIMARY KEY (chat_mid, group_key_id)
) STRICT;

-- The per-chat Letter Sealing v2 nonce counter: monotonic, never reset, so it is not
-- removed with the chat.
CREATE TABLE e2ee_nonce_counter (
    chat_mid TEXT PRIMARY KEY,
    next     INTEGER NOT NULL CHECK (next >= 0)
) STRICT;

-- Replay detection (e2ee.md §16 D6): (chat, sender, salt) of every opened message; pruned
-- by age.
CREATE TABLE e2ee_replay (
    chat_mid TEXT NOT NULL,
    from_mid TEXT NOT NULL,
    salt     BLOB NOT NULL,
    seen_at  INTEGER NOT NULL,
    PRIMARY KEY (chat_mid, from_mid, salt)
) STRICT;
CREATE INDEX e2ee_replay_by_age ON e2ee_replay (seen_at);

-- LRU index of the files under $XDG_CACHE_HOME/line4linux.
CREATE TABLE media_cache (
    path        TEXT PRIMARY KEY,
    kind        TEXT NOT NULL,
    bytes       INTEGER NOT NULL,
    last_access INTEGER NOT NULL,
    pinned      INTEGER NOT NULL DEFAULT 0 CHECK (pinned IN (0, 1))
) STRICT;

-- Sticker packages the user can send from, in picker order.
CREATE TABLE sticker_package (
    package_id TEXT PRIMARY KEY,
    version    TEXT,
    name       TEXT NOT NULL,
    animated   INTEGER NOT NULL CHECK (animated IN (0, 1)),
    stickers   TEXT NOT NULL,               -- JSON array of STKIDs, in display order
    position   INTEGER NOT NULL,
    fetched_at INTEGER NOT NULL
) STRICT;
