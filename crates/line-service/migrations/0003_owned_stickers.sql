-- Owned sticker and emoji products from ShopService `getOwnedProductSummaries`, and the
-- picker's recent stickers (docs/src/prepare/line-api.md §4.11, linux-platform.md §4.6).

-- A boolean cannot hold the sticker kinds a package's `stickerResourceType` sends as STKOPT
-- (none, A, S, AS, P, PS), and the image URLs need the package hash (STKHASH). Owned products
-- can expire (`validUntil`; NULL here means never).
ALTER TABLE sticker_package ADD COLUMN kind TEXT NOT NULL DEFAULT 'static'
    CHECK (kind IN ('static', 'animated', 'sound', 'animated_sound', 'popup', 'popup_sound'));
ALTER TABLE sticker_package ADD COLUMN hash TEXT;
ALTER TABLE sticker_package ADD COLUMN valid_until INTEGER;
UPDATE sticker_package SET kind = 'animated' WHERE animated = 1;
ALTER TABLE sticker_package DROP COLUMN animated;

-- LINE emoji products the user can type from, in picker order. The summary lists no emoji
-- ids: they are the `orders` of the product's CDN `meta.json`.
CREATE TABLE emoji_package (
    product_id  TEXT PRIMARY KEY,
    version     INTEGER,
    name        TEXT NOT NULL,
    emojis      TEXT NOT NULL,              -- JSON array of sticon ids, in display order
    position    INTEGER NOT NULL,
    valid_until INTEGER,
    fetched_at  INTEGER NOT NULL
) STRICT;

-- 最近使ったスタンプ: kept on this device only, as no RPC syncs it [INFERENCE].
CREATE TABLE recent_sticker (
    package_id TEXT NOT NULL,
    sticker_id TEXT NOT NULL,
    sticker    TEXT NOT NULL,               -- JSON line_core::Sticker as last sent
    used_at    INTEGER NOT NULL,
    PRIMARY KEY (package_id, sticker_id)
) STRICT;
CREATE INDEX recent_sticker_by_time ON recent_sticker (used_at DESC);

-- Recently received stickers are the newest STICKER (7) messages from others.
CREATE INDEX message_stickers ON message (created_at DESC) WHERE content_type = 7;
