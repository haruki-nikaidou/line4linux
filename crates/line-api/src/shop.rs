//! Owned sticker and emoji products: [`ShopApi`], the ShopService `getOwnedProductSummaries`
//! (`/TSHOP4`) call, and its summaries mapped to the picker's `line-core` types.
//!
//! Research: docs/src/prepare/line-api.md §4.11 (the RPC, the response structs and the mapping,
//! after beeper's `productStickers` / `productSticons`). Contract:
//! docs/src/architecture/api.md.

use std::sync::Arc;

use async_trait::async_trait;
use line_core::{EmojiPackage, StickerKind, StickerPackage, Timestamp};
use line_protocol::idl::{self, StickerResourceType};

use crate::error::ApiError;

/// `shopId` of sticker packages.
pub const STICKER_SHOP: &str = "stickershop";
/// `shopId` of LINE emoji (sticon) products.
pub const STICON_SHOP: &str = "sticonshop";
/// Most stickers one package expands to; larger id ranges are malformed (beeper's bound).
pub const MAX_STICKERS_PER_PACKAGE: usize = 1000;
/// Products per `getOwnedProductSummaries` page (`line-api.md` §4.11).
pub const OWNED_PAGE_SIZE: i32 = 1000;

/// The ShopService call the picker needs.
#[async_trait]
pub trait ShopApi: Send + Sync {
    /// One page of `getOwnedProductSummaries(shop, offset, OWNED_PAGE_SIZE, Locale { "ja",
    /// country })` on `/TSHOP4`; `country` is the profile's `regionCode` (left out when `None`).
    async fn get_owned_products(
        &self,
        shop: &str,
        offset: i32,
        country: Option<&str>,
    ) -> Result<idl::ProductSummaryList, ApiError>;
}

#[async_trait]
impl<T: ShopApi + ?Sized> ShopApi for Arc<T> {
    async fn get_owned_products(
        &self,
        shop: &str,
        offset: i32,
        country: Option<&str>,
    ) -> Result<idl::ProductSummaryList, ApiError> {
        (**self).get_owned_products(shop, offset, country).await
    }
}

/// The picker package of an owned sticker product, or `None` when the product cannot be sent
/// from the picker: it is not a sticker package, it expired at `now`, its stickers carry
/// per-user text (`NAME_TEXT`, `PER_STICKER_TEXT`) or an unknown resource type, or its id
/// ranges are missing or malformed.
pub fn sticker_package(product: &idl::ProductSummary, now: Timestamp) -> Option<StickerPackage> {
    let package_id = product.id.as_deref().filter(|id| !id.is_empty())?;
    if expired(product, now) {
        return None;
    }
    let summary = product
        .product_type_summary
        .as_ref()?
        .sticker_summary
        .as_ref()?;
    let kind = match summary.sticker_resource_type? {
        StickerResourceType::STATIC => StickerKind::Static,
        StickerResourceType::ANIMATION => StickerKind::Animated,
        StickerResourceType::SOUND => StickerKind::Sound,
        StickerResourceType::ANIMATION_SOUND => StickerKind::AnimatedSound,
        StickerResourceType::POPUP => StickerKind::Popup,
        StickerResourceType::POPUP_SOUND => StickerKind::PopupSound,
        _ => return None,
    };
    let mut stickers = Vec::new();
    for range in summary.sticker_id_ranges.as_deref()? {
        let start = u64::try_from(range.start?)
            .ok()
            .filter(|&start| start > 0)?;
        let size = usize::try_from(range.size?).ok()?;
        if size > MAX_STICKERS_PER_PACKAGE - stickers.len() {
            return None;
        }
        stickers.extend((start..).take(size).map(|id| id.to_string()));
    }
    if stickers.is_empty() {
        return None;
    }
    Some(StickerPackage {
        package_id: package_id.to_owned(),
        version: version(product).map(|v| v.to_string()),
        name: name(product, package_id),
        kind,
        hash: summary.sticker_hash.clone().filter(|hash| !hash.is_empty()),
        stickers,
    })
}

/// The picker product of an owned emoji product, or `None` when it is not an emoji product,
/// expired at `now`, or has no emoji. The summary lists no emoji ids: `emojis` are the
/// `orders` of the product's CDN `meta.json` (`line-protocol.md` §7.6).
pub fn emoji_package(
    product: &idl::ProductSummary,
    emojis: Vec<String>,
    now: Timestamp,
) -> Option<EmojiPackage> {
    let product_id = product.id.as_deref().filter(|id| !id.is_empty())?;
    product
        .product_type_summary
        .as_ref()?
        .sticon_summary
        .as_ref()?;
    if expired(product, now) || emojis.is_empty() {
        return None;
    }
    Some(EmojiPackage {
        product_id: product_id.to_owned(),
        version: version(product).and_then(|v| u32::try_from(v).ok()),
        name: name(product, product_id),
        emojis,
    })
}

/// `validUntil` is milliseconds since the epoch; `-1` (or none) means no expiry.
fn expired(product: &idl::ProductSummary, now: Timestamp) -> bool {
    product
        .valid_until
        .is_some_and(|until| until != -1 && until <= now.millis())
}

/// `latestVersion`, when it is a usable `STKVER`.
fn version(product: &idl::ProductSummary) -> Option<i64> {
    product.latest_version.filter(|&v| v > 0)
}

/// The localised name, or the id when the server sent none.
fn name(product: &idl::ProductSummary, id: &str) -> String {
    product
        .name
        .clone()
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| id.to_owned())
}

#[cfg(test)]
mod tests {
    use idl::{ProductTypeSummary, StickerIdRange, StickerSummary, SticonSummary};

    use super::*;

    const NOW: Timestamp = Timestamp::from_millis(1_767_225_600_000);

    fn sticker_product(kind: StickerResourceType, ranges: &[(i64, i32)]) -> idl::ProductSummary {
        idl::ProductSummary {
            id: Some("1000001".into()),
            name: Some("テストスタンプ".into()),
            latest_version: Some(3),
            valid_until: Some(-1),
            product_type_summary: Some(ProductTypeSummary {
                sticker_summary: Some(StickerSummary {
                    sticker_id_ranges: Some(
                        ranges
                            .iter()
                            .map(|&(start, size)| StickerIdRange {
                                start: Some(start),
                                size: Some(size),
                            })
                            .collect(),
                    ),
                    sticker_hash: Some("h1".into()),
                    sticker_resource_type: Some(kind),
                    ..StickerSummary::default()
                }),
                ..ProductTypeSummary::default()
            }),
            ..idl::ProductSummary::default()
        }
    }

    #[test]
    fn a_sticker_product_expands_its_ranges_in_order() {
        let product = sticker_product(StickerResourceType::POPUP_SOUND, &[(500, 2), (90, 1)]);
        let package = sticker_package(&product, NOW).unwrap();
        assert_eq!(package.stickers, ["500", "501", "90"]);
        assert_eq!(package.kind, StickerKind::PopupSound);
        let sticker = package.sticker("501");
        assert_eq!(sticker.option.as_deref(), Some("PS"));
        assert_eq!(sticker.hash.as_deref(), Some("h1"));
        assert_eq!(sticker.version.as_deref(), Some("3"));
        assert_eq!(sticker.package_id, "1000001");
    }

    #[test]
    fn unsendable_sticker_products_are_left_out() {
        let text = sticker_product(StickerResourceType::NAME_TEXT, &[(1, 1)]);
        assert_eq!(sticker_package(&text, NOW), None);
        let empty = sticker_product(StickerResourceType::STATIC, &[]);
        assert_eq!(sticker_package(&empty, NOW), None);
        let bad_start = sticker_product(StickerResourceType::STATIC, &[(0, 3)]);
        assert_eq!(sticker_package(&bad_start, NOW), None);
        let negative = sticker_product(StickerResourceType::STATIC, &[(10, -1)]);
        assert_eq!(sticker_package(&negative, NOW), None);
        let huge = sticker_product(StickerResourceType::STATIC, &[(10, 999), (5000, 2)]);
        assert_eq!(sticker_package(&huge, NOW), None);
        let largest = sticker_product(StickerResourceType::STATIC, &[(10, 999), (5000, 1)]);
        assert_eq!(sticker_package(&largest, NOW).unwrap().stickers.len(), 1000);
    }

    #[test]
    fn expiry_follows_valid_until() {
        let mut product = sticker_product(StickerResourceType::STATIC, &[(1, 1)]);
        product.valid_until = Some(NOW.millis());
        assert_eq!(sticker_package(&product, NOW), None);
        product.valid_until = Some(NOW.millis() + 1);
        assert!(sticker_package(&product, NOW).is_some());
        product.valid_until = None;
        assert!(sticker_package(&product, NOW).is_some());
    }

    #[test]
    fn emoji_products_take_their_ids_from_the_cdn_orders() {
        let product = idl::ProductSummary {
            id: Some("0123456789abcdef01234567".into()),
            latest_version: Some(2),
            product_type_summary: Some(ProductTypeSummary {
                sticon_summary: Some(SticonSummary::default()),
                ..ProductTypeSummary::default()
            }),
            ..idl::ProductSummary::default()
        };
        let package = emoji_package(&product, vec!["001".into(), "002".into()], NOW).unwrap();
        assert_eq!(package.version, Some(2));
        assert_eq!(package.name, "0123456789abcdef01234567");
        assert_eq!(package.emojis, ["001", "002"]);
        assert_eq!(emoji_package(&product, Vec::new(), NOW), None);
        let stickers = sticker_product(StickerResourceType::STATIC, &[(1, 1)]);
        assert_eq!(emoji_package(&stickers, vec!["001".into()], NOW), None);
        assert_eq!(sticker_package(&product, NOW), None);
    }
}
