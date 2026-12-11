-- E2EE media key material (`keyMaterial`) per message, written when a sealed media message is
-- opened or sent; read when its media is fetched (e2ee.md §10, §17.3). No foreign key: the
-- receive pipeline writes it before the message row exists.
CREATE TABLE e2ee_media_key (
    message_id   INTEGER PRIMARY KEY,
    key_material BLOB NOT NULL
) STRICT;

-- The message each replay entry came from: the same message fetched again is not a replay.
ALTER TABLE e2ee_replay ADD COLUMN message_id INTEGER NOT NULL DEFAULT 0;
