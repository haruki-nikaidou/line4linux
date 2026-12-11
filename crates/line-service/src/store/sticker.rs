//! [`StickerRepo`]: the owned sticker and emoji products and the picker's recent stickers.
//!
//! Research: docs/src/prepare/line-api.md §4.11 (owned products), linux-platform.md §4.6.

use std::collections::HashSet;

use line_core::{
    EmojiPackage, PickerCatalog, RECENT_STICKERS, Sticker, StickerKind, StickerPackage, Timestamp,
};

use super::StoreError;

/// Stored sticker message rows scanned for [`PickerCatalog::recent_received`].
pub(crate) const RECEIVED_SCAN: i64 = 200;

/// The `sticker_package.kind` column of `kind`.
pub(crate) const fn kind_column(kind: StickerKind) -> &'static str {
    match kind {
        StickerKind::Static => "static",
        StickerKind::Animated => "animated",
        StickerKind::Sound => "sound",
        StickerKind::AnimatedSound => "animated_sound",
        StickerKind::Popup => "popup",
        StickerKind::PopupSound => "popup_sound",
    }
}

/// The kind a `sticker_package.kind` column names.
pub(crate) fn parse_kind(column: &str) -> Option<StickerKind> {
    Some(match column {
        "static" => StickerKind::Static,
        "animated" => StickerKind::Animated,
        "sound" => StickerKind::Sound,
        "animated_sound" => StickerKind::AnimatedSound,
        "popup" => StickerKind::Popup,
        "popup_sound" => StickerKind::PopupSound,
        _ => return None,
    })
}

/// The first [`RECENT_STICKERS`] stickers of `newest_first`, one per
/// `(package_id, sticker_id)`.
pub(crate) fn distinct_recent(newest_first: impl IntoIterator<Item = Sticker>) -> Vec<Sticker> {
    let mut seen = HashSet::new();
    newest_first
        .into_iter()
        .filter(|s| seen.insert((s.package_id.clone(), s.sticker_id.clone())))
        .take(RECENT_STICKERS)
        .collect()
}

/// The owned products and the recent stickers of the composer's picker.
///
/// Invariants:
///
/// - The replace calls keep the given order and drop every package not given.
/// - A package with `valid_until` at or before `now` is left out of
///   [`picker`](StickerRepo::picker); `None` never expires.
/// - Each recent list holds at most [`RECENT_STICKERS`](line_core::RECENT_STICKERS) stickers,
///   newest first, one per `(package_id, sticker_id)`.
pub trait StickerRepo: Send + Sync {
    /// Replaces the owned sticker packages, in this order; `valid_until` `None` never
    /// expires.
    fn replace_sticker_packages(
        &self,
        packages: Vec<(StickerPackage, Option<Timestamp>)>,
        at: Timestamp,
    ) -> impl Future<Output = Result<(), StoreError>> + Send;

    /// Replaces the owned emoji products, in this order.
    fn replace_emoji_packages(
        &self,
        packages: Vec<(EmojiPackage, Option<Timestamp>)>,
        at: Timestamp,
    ) -> impl Future<Output = Result<(), StoreError>> + Send;

    /// Records a sent sticker as used at `at` (one entry per package and sticker id, the
    /// newest use wins).
    fn record_sticker_use(
        &self,
        sticker: &Sticker,
        at: Timestamp,
    ) -> impl Future<Output = Result<(), StoreError>> + Send;

    /// The picker at `now`: the unexpired packages and products in order; `recent_used`
    /// newest first; `recent_received` the distinct stickers of the newest
    /// [`RECEIVED_SCAN`] sticker messages from others that are not unsent, newest first.
    /// Without a stored profile `recent_received` is empty.
    fn picker(
        &self,
        now: Timestamp,
    ) -> impl Future<Output = Result<PickerCatalog, StoreError>> + Send;
}
