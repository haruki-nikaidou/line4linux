//! `ContentType` and typed helpers for `Message.contentMetadata`.
//!
//! Research: `docs/src/prepare/line-api.md` §4.4 (building messages), §5.3 (content types),
//! §5.4 (metadata keys); `e2ee.md` §8 (key material in sealed media payloads).

use std::collections::BTreeMap;
use std::fmt;
use std::ops::Range;

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use thiserror::Error;

use crate::macros::open_i32_enum;
use crate::objects::id::{Mid, Timestamp};

open_i32_enum! {
    /// `Message.contentType` (`line-api.md` §5.3). Unknown values are preserved.
    pub enum ContentType {
        /// Plain text (`NONE`).
        Text = 0,
        /// Image.
        Image = 1,
        /// Video.
        Video = 2,
        /// Voice message or audio.
        Audio = 3,
        /// HTML.
        Html = 4,
        /// PDF.
        Pdf = 5,
        /// Call record.
        Call = 6,
        /// Sticker.
        Sticker = 7,
        /// Presence.
        Presence = 8,
        /// Gift.
        Gift = 9,
        /// Group board.
        GroupBoard = 10,
        /// App link.
        AppLink = 11,
        /// Link.
        Link = 12,
        /// Shared contact card.
        Contact = 13,
        /// File.
        File = 14,
        /// Location.
        Location = 15,
        /// Post notification.
        PostNotification = 16,
        /// Rich message.
        Rich = 17,
        /// System message in a chat.
        ChatEvent = 18,
        /// Music.
        Music = 19,
        /// Payment.
        Payment = 20,
        /// External image.
        ExtImage = 21,
        /// Flex message (receive only).
        Flex = 22,
    }
}

/// Well-known `contentMetadata` keys (`line-api.md` §5.4).
pub mod keys {
    /// Mentions JSON.
    pub const MENTION: &str = "MENTION";
    /// Inline LINE emoji (sticon) JSON.
    pub const REPLACE: &str = "REPLACE";
    /// Sticon product ids the sender owns (JSON array).
    pub const STICON_OWNERSHIP: &str = "STICON_OWNERSHIP";
    /// Sticker package id.
    pub const STKPKGID: &str = "STKPKGID";
    /// Sticker id.
    pub const STKID: &str = "STKID";
    /// Sticker version.
    pub const STKVER: &str = "STKVER";
    /// Sticker alt text.
    pub const STKTXT: &str = "STKTXT";
    /// Sticker option: what the sticker shows and plays ([`StickerKind`]).
    pub const STKOPT: &str = "STKOPT";
    /// Sticker package hash; selects the `stickershop/v2` image URLs.
    pub const STKHASH: &str = "STKHASH";
    /// OBS object id.
    pub const OID: &str = "OID";
    /// OBS namespace.
    pub const SID: &str = "SID";
    /// Media duration in milliseconds.
    pub const DURATION: &str = "DURATION";
    /// File name.
    pub const FILE_NAME: &str = "FILE_NAME";
    /// File size in bytes.
    pub const FILE_SIZE: &str = "FILE_SIZE";
    /// File expiry.
    pub const FILE_EXPIRE_TIMESTAMP: &str = "FILE_EXPIRE_TIMESTAMP";
    /// Edited marker (`"true"`).
    pub const EDITED: &str = "EDITED";
    /// Edit time in milliseconds.
    pub const UPDATED_TIME: &str = "UPDATED_TIME";
    /// Letter Sealing version of a sealed message.
    pub const E2EE_VERSION: &str = "e2eeVersion";
    /// Shared contact mid.
    pub const CONTACT_MID: &str = "mid";
    /// Shared contact display name.
    pub const CONTACT_DISPLAY_NAME: &str = "displayName";
    /// Alternative text of a flex, rich or HTML message.
    pub const ALT_TEXT: &str = "ALT_TEXT";
    /// Flex message JSON.
    pub const FLEX_JSON: &str = "FLEX_JSON";
    /// Rich (imagemap) message JSON: canvas, scenes, listeners, actions.
    pub const MARKUP_JSON: &str = "MARKUP_JSON";
    /// Body of an HTML message.
    pub const HTML_CONTENT: &str = "HTML_CONTENT";

    /// Keys that carry media key material (`e2ee.md` §8, §17). [`super::ContentMetadata`]
    /// drops them on every insert and on deserialization, so they never leave the engine.
    pub const KEY_MATERIAL: [&str; 2] = ["keyMaterial", "ENC_KM"];
}

/// A metadata value is present but malformed.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum MetadataError {
    /// The value under `key` is not the expected JSON.
    #[error("contentMetadata[{key}] is not valid JSON: {reason}")]
    Json {
        /// The metadata key.
        key: &'static str,
        /// Parser message (contains no input text).
        reason: String,
    },
    /// The value under `key` has the right syntax but an invalid field.
    #[error("contentMetadata[{key}] is invalid: {reason}")]
    Invalid {
        /// The metadata key.
        key: &'static str,
        /// What is wrong.
        reason: &'static str,
    },
}

impl MetadataError {
    fn json(key: &'static str, err: serde_json::Error) -> Self {
        MetadataError::Json {
            key,
            reason: format!(
                "{:?} at line {} column {}",
                err.classify(),
                err.line(),
                err.column()
            ),
        }
    }
}

/// `Message.contentMetadata`: a string map with typed accessors.
///
/// Invariant: never contains media key material ([`keys::KEY_MATERIAL`]); such keys are
/// dropped on insert and on deserialization. `Debug` prints only the keys, since values
/// can hold message content.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct ContentMetadata(BTreeMap<String, String>);

impl ContentMetadata {
    /// An empty map.
    pub const fn new() -> Self {
        ContentMetadata(BTreeMap::new())
    }

    /// The raw value of `key`.
    pub fn get(&self, key: &str) -> Option<&str> {
        self.0.get(key).map(String::as_str)
    }

    /// Sets `key`; key-material keys are ignored.
    pub fn insert(&mut self, key: impl Into<String>, value: impl Into<String>) {
        let key = key.into();
        if !keys::KEY_MATERIAL.contains(&key.as_str()) {
            self.0.insert(key, value.into());
        }
    }

    /// Removes `key`, returning its value.
    pub fn remove(&mut self, key: &str) -> Option<String> {
        self.0.remove(key)
    }

    /// Iterates over all entries in key order.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &str)> {
        self.0.iter().map(|(k, v)| (k.as_str(), v.as_str()))
    }

    /// Whether the map is empty.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The `MENTION` entries; empty when the key is absent.
    pub fn mentions(&self) -> Result<Vec<Mention>, MetadataError> {
        self.get(keys::MENTION)
            .map_or(Ok(Vec::new()), parse_mentions)
    }

    /// Writes `MENTION`, or removes it when `mentions` is empty.
    pub fn set_mentions(&mut self, mentions: &[Mention]) {
        if mentions.is_empty() {
            self.0.remove(keys::MENTION);
        } else {
            self.insert(keys::MENTION, encode_mentions(mentions));
        }
    }

    /// The sticker keys, when `STKID` is present.
    pub fn sticker(&self) -> Result<Option<Sticker>, MetadataError> {
        let Some(sticker_id) = self.get(keys::STKID) else {
            return Ok(None);
        };
        let package_id = self.get(keys::STKPKGID).ok_or(MetadataError::Invalid {
            key: keys::STKPKGID,
            reason: "missing next to STKID",
        })?;
        Ok(Some(Sticker {
            package_id: package_id.to_owned(),
            sticker_id: sticker_id.to_owned(),
            version: self.get(keys::STKVER).map(str::to_owned),
            text: self.get(keys::STKTXT).map(str::to_owned),
            option: self.get(keys::STKOPT).map(str::to_owned),
            hash: self.get(keys::STKHASH).map(str::to_owned),
        }))
    }

    /// Writes the sticker keys (absent optional fields are removed).
    pub fn set_sticker(&mut self, sticker: &Sticker) {
        self.insert(keys::STKPKGID, sticker.package_id.clone());
        self.insert(keys::STKID, sticker.sticker_id.clone());
        for (key, value) in [
            (keys::STKVER, &sticker.version),
            (keys::STKTXT, &sticker.text),
            (keys::STKOPT, &sticker.option),
            (keys::STKHASH, &sticker.hash),
        ] {
            match value {
                Some(v) => self.insert(key, v.clone()),
                None => {
                    self.0.remove(key);
                }
            }
        }
    }

    /// The inline emoji (`REPLACE.sticon.resources`); empty when the key is absent.
    pub fn sticons(&self) -> Result<Vec<Sticon>, MetadataError> {
        let Some(raw) = self.get(keys::REPLACE) else {
            return Ok(Vec::new());
        };
        let replace: wire::Replace =
            serde_json::from_str(raw).map_err(|e| MetadataError::json(keys::REPLACE, e))?;
        replace
            .sticon
            .map(|s| s.resources)
            .unwrap_or_default()
            .into_iter()
            .map(|r| {
                Ok(Sticon {
                    start: r.s.get(keys::REPLACE)?,
                    end: r.e.get(keys::REPLACE)?,
                    product_id: r.product_id,
                    sticon_id: r.sticon_id,
                    version: r.version.map(|v| v.get(keys::REPLACE)).transpose()?,
                    resource_type: r.resource_type,
                })
            })
            .collect()
    }

    /// Writes `REPLACE` and `STICON_OWNERSHIP` (the distinct product ids, in order of first
    /// use), as linejs does (`line-api.md` §4.4); removes both when `sticons` is empty.
    pub fn set_sticons(&mut self, sticons: &[Sticon]) {
        if sticons.is_empty() {
            self.0.remove(keys::REPLACE);
            self.0.remove(keys::STICON_OWNERSHIP);
            return;
        }
        let resources = sticons
            .iter()
            .map(|s| wire::SticonResourceOut {
                s: s.start,
                e: s.end,
                product_id: &s.product_id,
                sticon_id: &s.sticon_id,
                version: s.version,
                resource_type: s.resource_type.as_deref(),
            })
            .collect();
        let mut products: Vec<&str> = Vec::new();
        for sticon in sticons {
            if !products.contains(&sticon.product_id.as_str()) {
                products.push(&sticon.product_id);
            }
        }
        let replace = wire::ReplaceOut {
            sticon: wire::SticonRootOut { resources },
        };
        self.insert(
            keys::REPLACE,
            serde_json::to_string(&replace).expect("serializing strings to JSON cannot fail"),
        );
        self.insert(
            keys::STICON_OWNERSHIP,
            serde_json::to_string(&products).expect("serializing strings to JSON cannot fail"),
        );
    }

    /// Media and file keys (all optional).
    pub fn media(&self) -> Result<MediaInfo, MetadataError> {
        Ok(MediaInfo {
            object_id: self.get(keys::OID).map(str::to_owned),
            service_id: self.get(keys::SID).map(str::to_owned),
            duration_ms: self.number(keys::DURATION)?,
            file_name: self.get(keys::FILE_NAME).map(str::to_owned),
            file_size: self.number(keys::FILE_SIZE)?,
            file_expire_timestamp: self.number(keys::FILE_EXPIRE_TIMESTAMP)?,
        })
    }

    /// The edit markers `EDITED` / `UPDATED_TIME`.
    pub fn edit(&self) -> Result<EditInfo, MetadataError> {
        let updated_at = self
            .number::<i64>(keys::UPDATED_TIME)?
            .map(Timestamp::from_millis);
        Ok(EditInfo {
            edited: self.get(keys::EDITED) == Some("true") || updated_at.is_some(),
            updated_at,
        })
    }

    fn number<T: std::str::FromStr>(&self, key: &'static str) -> Result<Option<T>, MetadataError> {
        self.get(key)
            .map(|v| {
                v.parse().map_err(|_| MetadataError::Invalid {
                    key,
                    reason: "not a decimal number",
                })
            })
            .transpose()
    }
}

impl fmt::Debug for ContentMetadata {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_set().entries(self.0.keys()).finish()
    }
}

impl From<BTreeMap<String, String>> for ContentMetadata {
    fn from(mut map: BTreeMap<String, String>) -> Self {
        for key in keys::KEY_MATERIAL {
            map.remove(key);
        }
        ContentMetadata(map)
    }
}

impl FromIterator<(String, String)> for ContentMetadata {
    fn from_iter<I: IntoIterator<Item = (String, String)>>(iter: I) -> Self {
        let mut metadata = ContentMetadata::new();
        for (k, v) in iter {
            metadata.insert(k, v);
        }
        metadata
    }
}

impl Serialize for ContentMetadata {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for ContentMetadata {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        BTreeMap::deserialize(deserializer).map(ContentMetadata::from)
    }
}

/// Who a mention points at.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum MentionTarget {
    /// One member (`"M": mid`).
    User(Mid),
    /// Everyone in the chat (`"A": "1"`).
    All,
}

/// One `MENTIONEES` entry. `start..end` are **UTF-16 code-unit** offsets into the message
/// text, as linejs computes them with JS `String.length` (`line-api.md` §4.4).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Mention {
    /// Start offset (UTF-16 code units, inclusive).
    pub start: u32,
    /// End offset (UTF-16 code units, exclusive).
    pub end: u32,
    /// The mentioned member, or everyone.
    pub target: MentionTarget,
}

impl Mention {
    /// Builds a mention from a byte range of `text`; `None` if the range is not on char
    /// boundaries or out of bounds.
    pub fn from_byte_range(text: &str, range: Range<usize>, target: MentionTarget) -> Option<Self> {
        if range.start > range.end {
            return None;
        }
        Some(Mention {
            start: byte_to_utf16(text, range.start)?,
            end: byte_to_utf16(text, range.end)?,
            target,
        })
    }

    /// The byte range of the mention in `text`; `None` if the offsets are out of bounds,
    /// reversed, or split a surrogate pair.
    pub fn byte_range(&self, text: &str) -> Option<Range<usize>> {
        let start = utf16_to_byte(text, self.start)?;
        let end = utf16_to_byte(text, self.end)?;
        (start <= end).then_some(start..end)
    }
}

/// Converts a UTF-16 code-unit offset into a byte offset of `text`.
///
/// `None` when the offset is past the end or falls inside a surrogate pair.
pub fn utf16_to_byte(text: &str, utf16_offset: u32) -> Option<usize> {
    let target = utf16_offset as usize;
    let mut units = 0usize;
    for (byte, ch) in text.char_indices() {
        if units == target {
            return Some(byte);
        }
        if units > target {
            return None;
        }
        units += ch.len_utf16();
    }
    (units == target).then_some(text.len())
}

/// Converts a byte offset of `text` into a UTF-16 code-unit offset.
///
/// `None` when the offset is past the end or not on a char boundary.
pub fn byte_to_utf16(text: &str, byte_offset: usize) -> Option<u32> {
    if !text.is_char_boundary(byte_offset) {
        return None;
    }
    let units: usize = text[..byte_offset].chars().map(char::len_utf16).sum();
    u32::try_from(units).ok()
}

/// Parses a `MENTION` value: `{"MENTIONEES":[{"S":"0","E":"5","M":"u…"} | {…,"A":"1"}]}`.
///
/// `S`/`E` are decimal strings on the wire; plain numbers are accepted as well.
pub fn parse_mentions(json: &str) -> Result<Vec<Mention>, MetadataError> {
    let parsed: wire::MentionRoot =
        serde_json::from_str(json).map_err(|e| MetadataError::json(keys::MENTION, e))?;
    parsed
        .mentionees
        .into_iter()
        .map(|m| {
            let target = match (m.m, m.a) {
                (Some(mid), _) => {
                    MentionTarget::User(Mid::parse(&mid).map_err(|_| MetadataError::Invalid {
                        key: keys::MENTION,
                        reason: "M is not a mid",
                    })?)
                }
                (None, Some(_)) => MentionTarget::All,
                (None, None) => {
                    return Err(MetadataError::Invalid {
                        key: keys::MENTION,
                        reason: "mentionee has neither M nor A",
                    });
                }
            };
            Ok(Mention {
                start: m.s.get(keys::MENTION)?,
                end: m.e.get(keys::MENTION)?,
                target,
            })
        })
        .collect()
}

/// Encodes mentions as the official clients do (`S`/`E` as decimal strings).
pub fn encode_mentions(mentions: &[Mention]) -> String {
    let mentionees: Vec<_> = mentions
        .iter()
        .map(|m| {
            let (mid, all) = match &m.target {
                MentionTarget::User(mid) => (Some(mid.as_str()), None),
                MentionTarget::All => (None, Some("1")),
            };
            wire::MentioneeOut {
                s: m.start.to_string(),
                e: m.end.to_string(),
                m: mid,
                a: all,
            }
        })
        .collect();
    serde_json::to_string(&wire::MentionRootOut { mentionees })
        .expect("serializing strings to JSON cannot fail")
}

/// Sticker keys (`STKPKGID`, `STKID`, `STKVER`, `STKTXT`, `STKOPT`, `STKHASH`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Sticker {
    /// Package id.
    pub package_id: String,
    /// Sticker id.
    pub sticker_id: String,
    /// Package version.
    pub version: Option<String>,
    /// Alt text.
    pub text: Option<String>,
    /// `STKOPT` as received; [`Sticker::kind`] interprets it.
    pub option: Option<String>,
    /// `STKHASH`: the package's `stickerHash`.
    pub hash: Option<String>,
}

impl Sticker {
    /// What the sticker shows and plays, from `STKOPT`.
    pub fn kind(&self) -> StickerKind {
        StickerKind::from_option(self.option.as_deref())
    }
}

/// What a sticker shows and plays: a package's `StickerResourceType`, sent as `STKOPT`
/// (`line-api.md` §4.4, §4.11).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum StickerKind {
    /// A still image; no `STKOPT`.
    #[default]
    Static,
    /// An animated image (`A`).
    Animated,
    /// A still image with sound (`S`).
    Sound,
    /// An animated image with sound (`AS`).
    AnimatedSound,
    /// A full-screen popup animation (`P`).
    Popup,
    /// A popup animation with sound (`PS`).
    PopupSound,
}

impl StickerKind {
    /// The `STKOPT` value sent with stickers of this kind.
    pub const fn option(self) -> Option<&'static str> {
        match self {
            StickerKind::Static => None,
            StickerKind::Animated => Some("A"),
            StickerKind::Sound => Some("S"),
            StickerKind::AnimatedSound => Some("AS"),
            StickerKind::Popup => Some("P"),
            StickerKind::PopupSound => Some("PS"),
        }
    }

    /// The kind a received `STKOPT` names. Values this client does not send (`T` and `CT`,
    /// name and custom-text stickers) and unknown ones are `Static`: their still image is
    /// the plain `sticker.png`.
    pub fn from_option(option: Option<&str>) -> StickerKind {
        match option {
            Some("A") => StickerKind::Animated,
            Some("S") => StickerKind::Sound,
            Some("AS") => StickerKind::AnimatedSound,
            Some("P") => StickerKind::Popup,
            Some("PS") => StickerKind::PopupSound,
            _ => StickerKind::Static,
        }
    }

    /// Whether the sticker moves (animation or popup).
    pub const fn is_animated(self) -> bool {
        !matches!(self, StickerKind::Static | StickerKind::Sound)
    }

    /// The image that shows the sticker in a message (`line-protocol.md` §7.6).
    pub const fn image(self) -> StickerImage {
        match self {
            StickerKind::Static | StickerKind::Sound => StickerImage::Still,
            StickerKind::Animated | StickerKind::AnimatedSound => StickerImage::Animation,
            StickerKind::Popup | StickerKind::PopupSound => StickerImage::Popup,
        }
    }
}

/// Which CDN image of a sticker (`line-protocol.md` §7.6).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum StickerImage {
    /// `sticker.png`.
    Still,
    /// `sticker_animation.png` (APNG).
    Animation,
    /// `sticker_popup.png` (APNG).
    Popup,
}

/// One inline LINE emoji from `REPLACE.sticon.resources`. Offsets are UTF-16 code units.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Sticon {
    /// Start offset (UTF-16 code units).
    pub start: u32,
    /// End offset (UTF-16 code units).
    pub end: u32,
    /// Product id.
    pub product_id: String,
    /// Emoji id inside the product.
    pub sticon_id: String,
    /// Product version.
    pub version: Option<u32>,
    /// Resource type (e.g. `STATIC`, `ANIMATION`).
    pub resource_type: Option<String>,
}

impl Sticon {
    /// The byte range of the emoji's placeholder in `text`; `None` if the offsets are out of
    /// bounds, reversed, or split a surrogate pair.
    pub fn byte_range(&self, text: &str) -> Option<Range<usize>> {
        let start = utf16_to_byte(text, self.start)?;
        let end = utf16_to_byte(text, self.end)?;
        (start <= end).then_some(start..end)
    }
}

/// Media and file keys of `contentMetadata`. Contains no key material.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct MediaInfo {
    /// `OID`: OBS object id.
    pub object_id: Option<String>,
    /// `SID`: OBS namespace.
    pub service_id: Option<String>,
    /// `DURATION` in milliseconds.
    pub duration_ms: Option<u64>,
    /// `FILE_NAME`.
    pub file_name: Option<String>,
    /// `FILE_SIZE` in bytes.
    pub file_size: Option<u64>,
    /// `FILE_EXPIRE_TIMESTAMP`, verbatim (unit unverified).
    pub file_expire_timestamp: Option<i64>,
}

/// Edit markers: `EDITED = "true"` and/or `UPDATED_TIME`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct EditInfo {
    /// The message was edited.
    pub edited: bool,
    /// When it was last edited, if known.
    pub updated_at: Option<Timestamp>,
}

/// JSON shapes of metadata values.
mod wire {
    use serde::{Deserialize, Serialize};

    use super::MetadataError;

    /// A number that LINE sends either as a JSON number or as a decimal string.
    #[derive(Deserialize)]
    #[serde(untagged)]
    pub(super) enum Num {
        Int(u64),
        Str(String),
    }

    impl Num {
        pub(super) fn get(&self, key: &'static str) -> Result<u32, MetadataError> {
            let invalid = MetadataError::Invalid {
                key,
                reason: "offset is not a u32",
            };
            match self {
                Num::Int(n) => u32::try_from(*n).map_err(|_| invalid),
                Num::Str(s) => s.parse().map_err(|_| invalid),
            }
        }
    }

    #[derive(Deserialize)]
    pub(super) struct MentionRoot {
        #[serde(rename = "MENTIONEES", default)]
        pub(super) mentionees: Vec<Mentionee>,
    }

    #[derive(Deserialize)]
    pub(super) struct Mentionee {
        #[serde(rename = "S")]
        pub(super) s: Num,
        #[serde(rename = "E")]
        pub(super) e: Num,
        #[serde(rename = "M")]
        pub(super) m: Option<String>,
        #[serde(rename = "A")]
        pub(super) a: Option<String>,
    }

    #[derive(Serialize)]
    pub(super) struct MentionRootOut<'a> {
        #[serde(rename = "MENTIONEES")]
        pub(super) mentionees: Vec<MentioneeOut<'a>>,
    }

    #[derive(Serialize)]
    pub(super) struct MentioneeOut<'a> {
        #[serde(rename = "S")]
        pub(super) s: String,
        #[serde(rename = "E")]
        pub(super) e: String,
        #[serde(rename = "M", skip_serializing_if = "Option::is_none")]
        pub(super) m: Option<&'a str>,
        #[serde(rename = "A", skip_serializing_if = "Option::is_none")]
        pub(super) a: Option<&'a str>,
    }

    #[derive(Deserialize)]
    pub(super) struct Replace {
        pub(super) sticon: Option<SticonRoot>,
    }

    #[derive(Deserialize)]
    pub(super) struct SticonRoot {
        #[serde(default)]
        pub(super) resources: Vec<SticonResource>,
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    pub(super) struct SticonResource {
        #[serde(rename = "S")]
        pub(super) s: Num,
        #[serde(rename = "E")]
        pub(super) e: Num,
        pub(super) product_id: String,
        pub(super) sticon_id: String,
        pub(super) version: Option<Num>,
        pub(super) resource_type: Option<String>,
    }

    #[derive(Serialize)]
    pub(super) struct ReplaceOut<'a> {
        pub(super) sticon: SticonRootOut<'a>,
    }

    #[derive(Serialize)]
    pub(super) struct SticonRootOut<'a> {
        pub(super) resources: Vec<SticonResourceOut<'a>>,
    }

    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    pub(super) struct SticonResourceOut<'a> {
        #[serde(rename = "S")]
        pub(super) s: u32,
        #[serde(rename = "E")]
        pub(super) e: u32,
        pub(super) product_id: &'a str,
        pub(super) sticon_id: &'a str,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub(super) version: Option<u32>,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub(super) resource_type: Option<&'a str>,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const USER: &str = "u0123456789abcdef0123456789abcdef";

    #[test]
    fn content_type_keeps_unknown_values() {
        assert_eq!(ContentType::from_i32(7), ContentType::Sticker);
        assert_eq!(ContentType::from_i32(99), ContentType::Unknown(99));
        assert_eq!(ContentType::Unknown(99).to_i32(), 99);
        let json = serde_json::to_string(&ContentType::from_i32(99)).unwrap();
        assert_eq!(json, "99");
        assert_eq!(
            serde_json::from_str::<ContentType>("14").unwrap(),
            ContentType::File
        );
    }

    #[test]
    fn mention_offsets_around_non_bmp_characters() {
        // "😀" is one char, 4 UTF-8 bytes, 2 UTF-16 units; "あ" is 3 bytes, 1 unit.
        let text = "😀あ @Taro 🍣 @All";
        let json = format!(
            r#"{{"MENTIONEES":[{{"S":"4","E":"9","M":"{USER}"}},{{"S":"13","E":"17","A":"1"}}]}}"#
        );
        let mentions = parse_mentions(&json).unwrap();
        assert_eq!(mentions.len(), 2);
        assert_eq!(
            mentions[0].target,
            MentionTarget::User(Mid::parse(USER).unwrap())
        );
        assert_eq!(&text[mentions[0].byte_range(text).unwrap()], "@Taro");
        assert_eq!(mentions[1].target, MentionTarget::All);
        assert_eq!(&text[mentions[1].byte_range(text).unwrap()], "@All");

        // Building from byte ranges gives the same UTF-16 offsets, and encoding round-trips.
        let taro = text.find("@Taro").unwrap();
        let built = Mention::from_byte_range(
            text,
            taro..taro + "@Taro".len(),
            MentionTarget::User(Mid::parse(USER).unwrap()),
        )
        .unwrap();
        assert_eq!(built, mentions[0]);
        assert_eq!(
            parse_mentions(&encode_mentions(&mentions)).unwrap(),
            mentions
        );
    }

    #[test]
    fn mention_offsets_inside_a_surrogate_pair_are_rejected() {
        let text = "😀@a";
        let inside = Mention {
            start: 1,
            end: 4,
            target: MentionTarget::All,
        };
        assert_eq!(inside.byte_range(text), None);
        let past_end = Mention {
            start: 2,
            end: 5,
            target: MentionTarget::All,
        };
        assert_eq!(past_end.byte_range(text), None);
        let whole = Mention {
            start: 2,
            end: 4,
            target: MentionTarget::All,
        };
        assert_eq!(whole.byte_range(text), Some(4..6));
        assert_eq!(
            Mention::from_byte_range(text, 1..6, MentionTarget::All),
            None
        );
    }

    #[test]
    fn mentions_accept_numeric_offsets_and_reject_bad_entries() {
        let numeric = r#"{"MENTIONEES":[{"S":0,"E":2,"A":"1"}]}"#;
        assert_eq!(parse_mentions(numeric).unwrap()[0].end, 2);
        assert!(parse_mentions(r#"{"MENTIONEES":[{"S":"0","E":"2"}]}"#).is_err());
        assert!(parse_mentions(r#"{"MENTIONEES":[{"S":"x","E":"2","A":"1"}]}"#).is_err());
        assert!(parse_mentions("not json").is_err());
    }

    #[test]
    fn metadata_drops_key_material_and_hides_values_in_debug() {
        let mut metadata: ContentMetadata = [
            ("keyMaterial".to_owned(), "synthetic".to_owned()),
            ("FILE_NAME".to_owned(), "secret-name.txt".to_owned()),
        ]
        .into_iter()
        .collect();
        metadata.insert("ENC_KM", "synthetic");
        assert_eq!(metadata.get("keyMaterial"), None);
        assert_eq!(metadata.get("ENC_KM"), None);
        let json = r#"{"keyMaterial":"x","OID":"o"}"#;
        let parsed: ContentMetadata = serde_json::from_str(json).unwrap();
        assert_eq!(parsed.iter().collect::<Vec<_>>(), [("OID", "o")]);
        let debug = format!("{metadata:?}");
        assert!(debug.contains("FILE_NAME"));
        assert!(!debug.contains("secret-name"));
    }

    #[test]
    fn sticker_sticon_media_and_edit_helpers() {
        let mut metadata = ContentMetadata::new();
        let sticker = Sticker {
            package_id: "1".into(),
            sticker_id: "2".into(),
            version: Some("100".into()),
            text: None,
            option: Some("A".into()),
            hash: Some("h1".into()),
        };
        metadata.set_sticker(&sticker);
        assert_eq!(metadata.get(keys::STKHASH), Some("h1"));
        assert_eq!(metadata.sticker().unwrap(), Some(sticker.clone()));
        assert_eq!(sticker.kind(), StickerKind::Animated);
        for kind in [
            StickerKind::Static,
            StickerKind::Animated,
            StickerKind::Sound,
            StickerKind::AnimatedSound,
            StickerKind::Popup,
            StickerKind::PopupSound,
        ] {
            assert_eq!(StickerKind::from_option(kind.option()), kind);
        }
        assert_eq!(StickerKind::from_option(Some("CT")), StickerKind::Static);
        assert_eq!(StickerKind::PopupSound.image(), StickerImage::Popup);
        assert!(!StickerKind::Sound.is_animated());

        metadata.insert(
            keys::REPLACE,
            r#"{"sticon":{"resources":[{"S":0,"E":8,"productId":"p","sticonId":"s","version":1,"resourceType":"STATIC"}]}}"#,
        );
        let sticons = metadata.sticons().unwrap();
        assert_eq!(sticons[0].end, 8);
        assert_eq!(sticons[0].version, Some(1));

        metadata.insert(keys::FILE_SIZE, "1024");
        metadata.insert(keys::DURATION, "3000");
        let media = metadata.media().unwrap();
        assert_eq!(media.file_size, Some(1024));
        assert_eq!(media.duration_ms, Some(3000));
        metadata.insert(keys::FILE_SIZE, "big");
        assert!(metadata.media().is_err());

        assert_eq!(metadata.edit().unwrap(), EditInfo::default());
        metadata.insert(keys::EDITED, "true");
        assert!(metadata.edit().unwrap().edited);
        metadata.insert(keys::UPDATED_TIME, "1700000000000");
        assert_eq!(
            metadata.edit().unwrap().updated_at,
            Some(Timestamp::from_millis(1_700_000_000_000))
        );
    }

    /// Written sticons read back unchanged; `STICON_OWNERSHIP` lists each product once; an
    /// empty list removes both keys.
    #[test]
    fn sticons_round_trip_with_ownership() {
        let sticon = |start, product: &str, id: &str| Sticon {
            start,
            end: start + 1,
            product_id: product.into(),
            sticon_id: id.into(),
            version: Some(1),
            resource_type: Some("STATIC".into()),
        };
        let sticons = [
            sticon(0, "p1", "001"),
            sticon(3, "p2", "002"),
            sticon(5, "p1", "003"),
        ];
        let mut metadata = ContentMetadata::new();
        metadata.set_sticons(&sticons);
        assert_eq!(metadata.sticons().unwrap(), sticons);
        assert_eq!(metadata.get(keys::STICON_OWNERSHIP), Some(r#"["p1","p2"]"#));
        metadata.set_sticons(&[]);
        assert!(metadata.is_empty());
    }
}
