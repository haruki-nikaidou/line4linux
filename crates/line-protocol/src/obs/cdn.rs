//! Public CDN URLs of profile pictures, stickers and emoji (sticons)
//! (docs/src/prepare/line-protocol.md §7.6) and [`CdnClient`], which fetches them. These hosts
//! need no token: fetch them with a plain HTTPS client.

use std::borrow::Cow;
use std::fmt::Write as _;

use bytes::Bytes;
use line_core::StickerImage;

use super::ObsError;

/// Host of profile pictures.
pub const PROFILE_CDN_HOST: &str = "profile.line-scdn.net";
/// Host of sticker and emoji images.
pub const STICKER_CDN_HOST: &str = "stickershop.line-scdn.net";

/// Size of a profile picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PictureSize {
    /// The uploaded picture.
    Original,
    /// The `/small` thumbnail.
    Small,
}

/// Builds CDN URLs. [`Cdn::default`] points at the public hosts; [`Cdn::with_base`] at one
/// base URL for both, such as a `mocked-server`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cdn {
    profile_base: String,
    sticker_base: String,
}

impl Default for Cdn {
    fn default() -> Self {
        Cdn {
            profile_base: format!("https://{PROFILE_CDN_HOST}"),
            sticker_base: format!("https://{STICKER_CDN_HOST}"),
        }
    }
}

impl Cdn {
    /// Both kinds of URL under `base`, a scheme and authority without a trailing slash
    /// (e.g. `https://127.0.0.1:8443`).
    pub fn with_base(base: impl Into<String>) -> Self {
        let base = base.into();
        Cdn {
            profile_base: base.clone(),
            sticker_base: base,
        }
    }

    /// `<profile host><picture_path>[/small]`; `picture_path` is `Profile.picturePath` or
    /// `Contact.picturePath`, which starts with `/`.
    pub fn profile_picture(&self, picture_path: &str, size: PictureSize) -> String {
        match size {
            PictureSize::Original => format!("{}{picture_path}", self.profile_base),
            PictureSize::Small => format!("{}{picture_path}/small", self.profile_base),
        }
    }

    /// The image of sticker `sticker_id` (`STKID`): under `stickershop/v2/sticker/<id>/<hash>/`
    /// when the message or package carries a non-empty `STKHASH`, else under
    /// `stickershop/v1/sticker/<id>/` (beeper `lineStickerBaseURL`, line-protocol.md §7.6). The
    /// hash comes from the server or a peer and is percent-encoded as one path segment.
    pub fn sticker(&self, sticker_id: &str, hash: Option<&str>, image: StickerImage) -> String {
        let file = match image {
            StickerImage::Still => "sticker.png",
            StickerImage::Animation => "sticker_animation.png",
            StickerImage::Popup => "sticker_popup.png",
        };
        let base = &self.sticker_base;
        match hash.filter(|hash| !hash.is_empty()) {
            Some(hash) => format!(
                "{base}/stickershop/v2/sticker/{sticker_id}/{}/android/{file}",
                path_segment(hash)
            ),
            None => format!("{base}/stickershop/v1/sticker/{sticker_id}/android/{file}"),
        }
    }

    /// The image of emoji `sticon_id` of product `product_id`.
    pub fn sticon(&self, product_id: &str, sticon_id: &str) -> String {
        format!(
            "{}/sticonshop/v1/sticon/{product_id}/android/{sticon_id}.png",
            self.sticker_base
        )
    }

    /// The `meta.json` of emoji product `product_id`, whose `orders` list its sticon ids in
    /// display order (`line-api.md` §4.11, after beeper).
    pub fn sticon_meta(&self, product_id: &str) -> String {
        format!(
            "{}/sticonshop/v1/product/{product_id}/android/meta.json",
            self.sticker_base
        )
    }
}

/// `segment` with every byte outside RFC 3986's unreserved set percent-encoded.
fn path_segment(segment: &str) -> Cow<'_, str> {
    let unreserved = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~');
    if segment.bytes().all(unreserved) {
        return Cow::Borrowed(segment);
    }
    let mut encoded = String::with_capacity(segment.len() * 3);
    for b in segment.bytes() {
        if unreserved(b) {
            encoded.push(char::from(b));
        } else {
            let _ = write!(encoded, "%{b:02X}");
        }
    }
    Cow::Owned(encoded)
}

/// Fetches public CDN objects ([`Cdn`] URLs) without a token.
///
/// Contract for implementations: a plain `GET` with no LINE headers and no token; any `2xx`
/// is success, every other status is [`ObsError::Status`]; error messages never contain the
/// URL or the body.
pub trait CdnClient: Send + Sync {
    /// The whole body of `url`.
    fn get(&self, url: &str) -> impl Future<Output = Result<Bytes, ObsError>> + Send;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls_follow_the_cdn_layout() {
        let cdn = Cdn::default();
        assert_eq!(
            cdn.profile_picture("/0habc", PictureSize::Small),
            "https://profile.line-scdn.net/0habc/small"
        );
        assert_eq!(
            cdn.sticker("52002734", None, StickerImage::Animation),
            "https://stickershop.line-scdn.net/stickershop/v1/sticker/52002734/android/sticker_animation.png"
        );
        assert_eq!(
            cdn.sticker("52002734", Some("a/b c"), StickerImage::Popup),
            "https://stickershop.line-scdn.net/stickershop/v2/sticker/52002734/a%2Fb%20c/android/sticker_popup.png"
        );
        assert_eq!(
            cdn.sticker("52002734", Some(""), StickerImage::Still),
            cdn.sticker("52002734", None, StickerImage::Still)
        );
        assert_eq!(
            cdn.sticon("5ac1bfd5040ab15980c9b435", "001"),
            "https://stickershop.line-scdn.net/sticonshop/v1/sticon/5ac1bfd5040ab15980c9b435/android/001.png"
        );
        assert_eq!(
            Cdn::with_base("https://127.0.0.1:8443").sticon_meta("5ac1bfd5040ab15980c9b435"),
            "https://127.0.0.1:8443/sticonshop/v1/product/5ac1bfd5040ab15980c9b435/android/meta.json"
        );
    }
}
