//! Deterministic synthetic fixtures. Everything here is derived from a small integer seed, so
//! the same seed always yields the same value and no value belongs to a real account
//! (AGENTS.md hard rule 3). The typed builders fill the generated [`line_protocol::idl`]
//! structs with the fields a client reads first and leave the rest `None`.

use std::collections::BTreeMap;

use line_protocol::idl::{
    Chat, ChatType, Contact, ContactRelation, ContactStatus, ContactType, ContentType, Extra,
    GroupExtra, MIDType, Message, ProductSummary, ProductSummaryList, ProductTypeSummary, Profile,
    StickerIdRange, StickerResourceType, StickerSummary, SticonResourceType, SticonSummary,
};

/// Epoch of every fixture timestamp: 2026-01-01T00:00:00Z in milliseconds.
pub const BASE_TIME_MILLIS: i64 = 1_767_225_600_000;

/// Kind of a LINE MID, which fixes its one-letter prefix (docs/src/prepare/line-api.md §5.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MidKind {
    /// `u…`: a user.
    User,
    /// `c…`: a group chat.
    Group,
    /// `r…`: a multi-person room.
    Room,
}

impl MidKind {
    const fn prefix(self) -> char {
        match self {
            MidKind::User => 'u',
            MidKind::Group => 'c',
            MidKind::Room => 'r',
        }
    }

    const fn salt(self) -> u64 {
        match self {
            MidKind::User => 0x75,
            MidKind::Group => 0x63,
            MidKind::Room => 0x72,
        }
    }
}

/// SplitMix64: a fixed, well-known mixing function, so fixtures look random but never change.
const fn splitmix64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9e37_79b9_7f4a_7c15);
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^ (x >> 31)
}

/// 32 lowercase hex digits derived from `seed`.
fn hex32(seed: u64) -> String {
    let hi = splitmix64(seed);
    let lo = splitmix64(hi ^ seed.rotate_left(32));
    format!("{hi:016x}{lo:016x}")
}

/// A synthetic MID: the kind's prefix followed by 32 lowercase hex digits.
pub fn mid(kind: MidKind, n: u64) -> String {
    format!(
        "{}{}",
        kind.prefix(),
        hex32(n.wrapping_mul(0x100).wrapping_add(kind.salt()))
    )
}

/// The n-th synthetic access token. Its shape is ours, not LINE's: clients must treat tokens
/// as opaque.
pub fn access_token(n: u64) -> String {
    format!("mock-access-{n:04}-{}", &hex32(n ^ 0xacce55)[..16])
}

/// The n-th synthetic refresh token.
pub fn refresh_token(n: u64) -> String {
    format!("mock-refresh-{n:04}-{}", &hex32(n ^ 0x7e7e5)[..16])
}

/// The n-th synthetic display name (Japanese, like the UI).
pub fn display_name(n: u64) -> String {
    format!("テストユーザー{n}")
}

/// The n-th synthetic group name.
pub fn group_name(n: u64) -> String {
    format!("テストグループ{n}")
}

/// The n-th synthetic message text.
pub fn message_text(n: u64) -> String {
    format!("テストメッセージ{n}")
}

/// The n-th fixture timestamp: [`BASE_TIME_MILLIS`] plus `n` minutes.
pub fn time_millis(n: u64) -> i64 {
    BASE_TIME_MILLIS.saturating_add(i64::try_from(n).unwrap_or(i64::MAX).saturating_mul(60_000))
}

/// The n-th synthetic message id: LINE ids are decimal strings (docs/src/prepare/line-api.md
/// §5.2).
pub fn message_id(n: u64) -> String {
    (600_000_000_000_000_000u64 + n).to_string()
}

/// The picture path of synthetic user `n`, as `Profile.picturePath` carries it.
pub fn picture_path(n: u64) -> String {
    format!("/0h{}", hex32(n ^ 0x9e7))
}

/// The n-th synthetic QR login session id (`authSessionId`).
pub fn auth_session_id(n: u64) -> String {
    format!("SQ{}", hex32(n ^ 0x5e55))
}

/// The QR callback URL of a login session. The `.invalid` host never resolves.
pub fn qr_callback_url(session_id: &str) -> String {
    format!("https://mocked-server.invalid/R/au/lgn/sq/{session_id}")
}

/// The n-th synthetic login nonce.
pub fn nonce(n: u64) -> String {
    format!("mock-nonce-{n:04}-{}", &hex32(n ^ 0x90ce)[..16])
}

/// The n-th synthetic login certificate.
pub fn certificate(n: u64) -> String {
    format!("mock-certificate-{n:04}-{}", &hex32(n ^ 0xce47)[..16])
}

/// The n-th synthetic six-digit login PIN.
pub fn pin_code(n: u64) -> String {
    format!("{:06}", splitmix64(n ^ 0x919) % 1_000_000)
}

/// The n-th synthetic encrypted OBS access token.
pub fn obs_token(n: u64) -> String {
    format!("mock-obs-{n:04}-{}", &hex32(n ^ 0x0b5)[..16])
}

/// The n-th synthetic OBS object id: 32 lowercase hex digits.
pub fn obs_object_id(n: u64) -> String {
    hex32(n ^ 0x0b1d)
}

/// The X25519 private key of identity key generation `generation` of synthetic account
/// `account`.
pub fn identity_private_key(account: u64, generation: u32) -> [u8; 32] {
    let seed = account.rotate_left(20) ^ u64::from(generation) ^ 0x1de7;
    let mut key = [0; 32];
    for (i, word) in key.as_chunks_mut::<8>().0.iter_mut().enumerate() {
        *word = splitmix64(seed.wrapping_add(i as u64)).to_le_bytes();
    }
    key
}

/// The key id of identity key generation `generation`.
pub fn key_id(generation: u32) -> i32 {
    1000 + generation as i32
}

/// `len` deterministic bytes standing in for image `n`.
pub fn image_bytes(n: u64, len: usize) -> Vec<u8> {
    (0..len)
        .map(|i| splitmix64(n ^ 0x1a6e ^ (i as u64 / 8)).to_le_bytes()[i % 8])
        .collect()
}

/// The image the fake CDN serves at `path`: 64 bytes of [`image_bytes`] seeded by an FNV-1a
/// hash of the path.
pub fn cdn_image(path: &str) -> Vec<u8> {
    let seed = path.bytes().fold(0xcbf2_9ce4_8422_2325u64, |hash, b| {
        (hash ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    });
    image_bytes(seed, 64)
}

/// The profile of synthetic user `n` (mid `mid(MidKind::User, n)`).
pub fn profile(n: u64) -> Profile {
    Profile {
        mid: Some(mid(MidKind::User, n)),
        display_name: Some(display_name(n)),
        status_message: Some(String::new()),
        picture_path: Some(picture_path(n)),
        region_code: Some("JP".to_owned()),
        created_time_millis: Some(time_millis(n)),
        ..Profile::default()
    }
}

/// Synthetic user `n` as a friend.
pub fn contact(n: u64) -> Contact {
    Contact {
        mid: Some(mid(MidKind::User, n)),
        created_time: Some(time_millis(n)),
        r#type: Some(ContactType::MID),
        status: Some(ContactStatus::FRIEND),
        relation: Some(ContactRelation::BOTH),
        display_name: Some(display_name(n)),
        status_message: Some(String::new()),
        picture_path: Some(picture_path(n)),
        ..Contact::default()
    }
}

/// Synthetic group `n` created by user `creator`, with users `members` (the creator is added
/// when missing).
pub fn group_chat(n: u64, creator: u64, members: &[u64]) -> Chat {
    let member_mids: BTreeMap<String, i64> = std::iter::once(creator)
        .chain(members.iter().copied())
        .map(|m| (mid(MidKind::User, m), time_millis(n)))
        .collect();
    Chat {
        r#type: Some(ChatType::GROUP),
        chat_mid: Some(mid(MidKind::Group, n)),
        created_time: Some(time_millis(n)),
        notification_disabled: Some(false),
        chat_name: Some(group_name(n)),
        extra: Some(Extra {
            group_extra: Some(GroupExtra {
                creator: Some(mid(MidKind::User, creator)),
                member_mids: Some(member_mids),
                invitee_mids: Some(BTreeMap::new()),
                ..GroupExtra::default()
            }),
            ..Extra::default()
        }),
        ..Chat::default()
    }
}

/// Plain-text message `n` from `from` to `to` (a user, group or room mid; `to_kind` sets
/// `toType`).
pub fn text_message(n: u64, from: &str, to: &str, to_kind: MidKind) -> Message {
    Message {
        from: Some(from.to_owned()),
        to: Some(to.to_owned()),
        to_type: Some(match to_kind {
            MidKind::User => MIDType::USER,
            MidKind::Group => MIDType::GROUP,
            MidKind::Room => MIDType::ROOM,
        }),
        id: Some(message_id(n)),
        created_time: Some(time_millis(n)),
        text: Some(message_text(n)),
        has_content: Some(false),
        content_type: Some(ContentType::NONE),
        content_metadata: Some(BTreeMap::new()),
        ..Message::default()
    }
}

/// `shopId` of sticker packages (docs/src/prepare/line-api.md §4.11).
pub const STICKER_SHOP: &str = "stickershop";
/// `shopId` of LINE emoji products.
pub const STICON_SHOP: &str = "sticonshop";
/// Stickers in every fixture sticker package.
pub const STICKERS_PER_PRODUCT: i32 = 8;
/// Emoji in every fixture emoji product.
pub const EMOJIS_PER_PRODUCT: usize = 8;

/// The n-th synthetic sticker package id (a decimal string, like LINE's).
pub fn sticker_product_id(n: u64) -> String {
    (90_000_000 + n).to_string()
}

/// Owned sticker package `n` of resource type `kind`: [`STICKERS_PER_PRODUCT`] stickers in two
/// id ranges, a `stickerHash`, no expiry.
pub fn sticker_product(n: u64, kind: StickerResourceType) -> ProductSummary {
    let first = i64::try_from(900_000_000 + n * 1_000).unwrap_or(i64::MAX);
    let half = STICKERS_PER_PRODUCT / 2;
    ProductSummary {
        id: Some(sticker_product_id(n)),
        name: Some(format!("テストスタンプ{n}")),
        latest_version: Some(1),
        granted_by_default: Some(false),
        product_type_summary: Some(ProductTypeSummary {
            sticker_summary: Some(StickerSummary {
                sticker_id_ranges: Some(vec![
                    StickerIdRange {
                        start: Some(first),
                        size: Some(half),
                    },
                    StickerIdRange {
                        start: Some(first + 500),
                        size: Some(STICKERS_PER_PRODUCT - half),
                    },
                ]),
                sticker_hash: Some(hex32(n ^ 0x57c4)[..16].to_owned()),
                default_display_on_keyboard: Some(true),
                sticker_resource_type: Some(kind),
                ..StickerSummary::default()
            }),
            ..ProductTypeSummary::default()
        }),
        valid_until: Some(-1),
        installed_time: Some(time_millis(n)),
        ..ProductSummary::default()
    }
}

/// The n-th synthetic emoji product id (24 hex digits, like LINE's).
pub fn sticon_product_id(n: u64) -> String {
    hex32(n ^ 0x5717)[..24].to_owned()
}

/// Owned LINE emoji product `n`.
pub fn sticon_product(n: u64) -> ProductSummary {
    ProductSummary {
        id: Some(sticon_product_id(n)),
        name: Some(format!("テスト絵文字{n}")),
        latest_version: Some(1),
        granted_by_default: Some(false),
        product_type_summary: Some(ProductTypeSummary {
            sticon_summary: Some(SticonSummary {
                sticon_resource_type: Some(SticonResourceType::STATIC),
                ..SticonSummary::default()
            }),
            ..ProductTypeSummary::default()
        }),
        valid_until: Some(-1),
        installed_time: Some(time_millis(n)),
        ..ProductSummary::default()
    }
}

/// The `orders` of the `meta.json` of emoji product `product_id`: `"001"` to `"008"` for
/// the owned products ([`sticon_product`] 1 and 2), `None` for any other id.
pub fn sticon_orders(product_id: &str) -> Option<Vec<String>> {
    (1..=2)
        .any(|n| sticon_product_id(n) == product_id)
        .then(|| {
            (1..=EMOJIS_PER_PRODUCT)
                .map(|n| format!("{n:03}"))
                .collect()
        })
}

/// What the fixture account owns in `shop_id`, in the server's order; `None` for an unknown
/// shop. Stickers: one package of each sendable resource type (1–6) and one `NAME_TEXT`
/// package, which the picker leaves out. Emoji: two products.
pub fn owned_products(shop_id: &str) -> Option<Vec<ProductSummary>> {
    match shop_id {
        STICKER_SHOP => Some(
            [
                StickerResourceType::STATIC,
                StickerResourceType::ANIMATION,
                StickerResourceType::SOUND,
                StickerResourceType::ANIMATION_SOUND,
                StickerResourceType::POPUP,
                StickerResourceType::POPUP_SOUND,
                StickerResourceType::NAME_TEXT,
            ]
            .into_iter()
            .zip(1..)
            .map(|(kind, n)| sticker_product(n, kind))
            .collect(),
        ),
        STICON_SHOP => Some((1..=2).map(sticon_product).collect()),
        _ => None,
    }
}

/// The page of `products` starting at `offset`, at most `limit` long, with `totalSize`.
pub fn product_page(
    products: &[ProductSummary],
    offset: usize,
    limit: usize,
) -> ProductSummaryList {
    ProductSummaryList {
        product_list: Some(products.iter().skip(offset).take(limit).cloned().collect()),
        offset: i32::try_from(offset).ok(),
        total_size: i32::try_from(products.len()).ok(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mids_are_deterministic_well_formed_and_distinct() {
        let a = mid(MidKind::User, 1);
        assert_eq!(a, mid(MidKind::User, 1));
        assert_eq!(a.len(), 33);
        assert!(a.starts_with('u'));
        assert!(
            a[1..]
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        );
        assert_ne!(a, mid(MidKind::User, 2));
        assert_ne!(a[1..], mid(MidKind::Group, 1)[1..]);
        assert!(mid(MidKind::Room, 1).starts_with('r'));
    }

    #[test]
    fn tokens_are_deterministic_and_distinct() {
        assert_eq!(access_token(3), access_token(3));
        assert_ne!(access_token(3), access_token(4));
        assert_ne!(access_token(3), refresh_token(3));
    }

    #[test]
    fn typed_fixtures_survive_the_codec() {
        use line_protocol::idl::TalkException;
        use line_protocol::thrift::{
            Proto, Reply, ThriftRead, ThriftWrite, decode_reply, encode_reply,
        };

        fn round_trip<T: ThriftRead + ThriftWrite + Clone + PartialEq + std::fmt::Debug>(value: T) {
            for proto in [Proto::Compact, Proto::Binary] {
                let reply = Reply::<T, TalkException>::Success(value.clone());
                let body = encode_reply(proto, "fixture", 0, &reply);
                match decode_reply::<T, TalkException>(proto, &body) {
                    Ok(Reply::Success(decoded)) => assert_eq!(decoded, value),
                    other => panic!("{proto:?}: {other:?}"),
                }
            }
        }

        assert_eq!(profile(1), profile(1));
        round_trip(profile(1));
        round_trip(contact(2));
        round_trip(group_chat(1, 1, &[2, 3]));
        let to = mid(MidKind::Group, 1);
        round_trip(text_message(7, &mid(MidKind::User, 1), &to, MidKind::Group));
        round_trip(product_page(&owned_products(STICKER_SHOP).unwrap(), 0, 100));
        round_trip(product_page(&owned_products(STICON_SHOP).unwrap(), 0, 100));
    }
}
