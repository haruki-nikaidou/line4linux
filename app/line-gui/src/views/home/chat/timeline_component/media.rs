//! Media in the timeline (issue #22): stickers, photos, videos, voice messages and files, the
//! image viewer, and opening or saving a file.
//!
//! Files come from the daemon's cache through [`MediaFiles`] (`FetchMedia`, gpui-ce.md §5.2): a
//! photo or video shows its thumbnail, the viewer the original over the thumbnail until it
//! loads. Each shows a loading, failed (a click asks again) or expired state. Images are drawn
//! through [`images::cache`], which decodes APNG stickers frame by frame and keeps the decoded
//! frames within a budget. Videos, voice messages and files are not played here: a click opens
//! them in the system application, and 「名前を付けて保存」 copies them where the portal's save
//! dialog says.

use std::{
    fs::File,
    io,
    path::{Path, PathBuf},
    sync::Arc,
};

use gpui::{
    AnyElement, App, AppContext as _, Context, InteractiveElement as _, IntoElement, ObjectFit,
    ParentElement as _, Pixels, Render, SharedString, Size, StatefulInteractiveElement as _,
    Styled as _, StyledImage as _, Subscription, Window, div, img, prelude::FluentBuilder as _, px,
    size,
};
use gpui_component::{
    Icon, IconName, Sizable as _, WindowExt as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    notification::Notification,
    v_flex,
};
use line_core::{MediaRequest, MediaSource, MediaVariant};
use tracing::warn;

use crate::icons::AppIcon;
use crate::system::images;
use crate::system::media::{self, Fetch, Unavailable};
use crate::{
    strings,
    theme::{ActiveTokens as _, Tokens},
};

use super::rows::{Media, MediaKind};

/// Side of a sticker.
const STICKER: f32 = 150.;

/// The longest side of a photo or video thumbnail in a bubble.
const THUMBNAIL: f32 = 240.;

/// A thumbnail is drawn up to this many times its natural size.
const THUMBNAIL_SCALE: f32 = 2.;

/// The box of a thumbnail whose size is not known yet.
fn placeholder() -> Size<Pixels> {
    size(px(THUMBNAIL), px(THUMBNAIL * 0.75))
}

/// `natural` scaled to fit in `bounds` with its aspect ratio, at most `max_scale` times.
fn fit(natural: Size<Pixels>, bounds: Size<Pixels>, max_scale: f32) -> Size<Pixels> {
    if natural.width <= px(0.) || natural.height <= px(0.) {
        return bounds;
    }
    let scale = (bounds.width / natural.width)
        .min(bounds.height / natural.height)
        .min(max_scale);
    size(natural.width * scale, natural.height * scale)
}

/// The text of a notice about why a file is not there.
fn unavailable(why: Unavailable) -> &'static str {
    match why {
        Unavailable::Failed => strings::MEDIA_UNAVAILABLE,
        Unavailable::Expired => strings::MEDIA_EXPIRED,
    }
}

/// What `request` is, asking the daemon unless it was asked already.
fn fetch(request: &MediaRequest, cx: &mut App) -> Fetch {
    media::files(cx).update(cx, |files, cx| files.fetch(request, cx))
}

/// A box of `side` saying why media is missing; a click on a failed one asks again.
fn missing(
    id: (&'static str, usize),
    side: Size<Pixels>,
    icon: AppIcon,
    text: SharedString,
    retry: Option<MediaRequest>,
    t: &Tokens,
) -> AnyElement {
    v_flex()
        .id(id)
        .w(side.width)
        .h(side.height)
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .gap_1()
        .p_2()
        .rounded_xl()
        .border_1()
        .border_color(t.border)
        .bg(t.surface_hover)
        .text_xs()
        .text_center()
        .text_color(t.text_muted)
        .child(Icon::new(icon).small())
        .child(text)
        .when_some(retry, |this, request| {
            this.cursor_pointer().on_click(move |_, _, cx| {
                media::files(cx).update(cx, |files, cx| files.retry(&request, cx))
            })
        })
        .into_any_element()
}

/// The empty box of media on its way.
fn loading(side: Size<Pixels>, t: &Tokens) -> AnyElement {
    div()
        .w(side.width)
        .h(side.height)
        .flex_shrink_0()
        .rounded_xl()
        .bg(t.surface_hover)
        .into_any_element()
}

/// A sticker, animated when it is (an APNG decoded by [`images::cache`]); its alt text when the
/// image is missing.
pub fn sticker(ix: usize, source: &MediaSource, alt: &SharedString, cx: &mut App) -> AnyElement {
    let t = *cx.tokens();
    let request = MediaRequest {
        source: source.clone(),
        variant: MediaVariant::Full,
    };
    let side = size(px(STICKER), px(STICKER));
    match fetch(&request, cx) {
        Fetch::Ready(path) => {
            let alt = alt.clone();
            img(path)
                .image_cache(&images::cache(cx))
                // The frame index of an animation lives in element state.
                .id(("sticker", ix))
                .size(px(STICKER))
                .flex_shrink_0()
                .object_fit(ObjectFit::Contain)
                .with_fallback(move || {
                    missing(
                        ("sticker-broken", ix),
                        side,
                        AppIcon::Sticker,
                        alt.clone(),
                        None,
                        &t,
                    )
                })
                .into_any_element()
        }
        Fetch::Pending => loading(side, &t),
        Fetch::Failed => missing(
            ("sticker-failed", ix),
            side,
            AppIcon::Sticker,
            alt.clone(),
            Some(request),
            &t,
        ),
        Fetch::Expired => missing(
            ("sticker-gone", ix),
            side,
            AppIcon::Sticker,
            alt.clone(),
            None,
            &t,
        ),
    }
}

/// The thumbnail of a photo or video at its fitted size; a click opens it.
fn thumbnail(ix: usize, media: &Media, cx: &mut App) -> AnyElement {
    let t = *cx.tokens();
    let request = media.request(MediaVariant::Thumbnail);
    let failed_icon = match media.kind {
        MediaKind::Video => AppIcon::Video,
        _ => AppIcon::ImageFailed,
    };
    match fetch(&request, cx) {
        Fetch::Ready(path) => {
            let cache = images::cache(cx);
            let side = cache
                .read(cx)
                .size(&path)
                .map_or_else(placeholder, |natural| {
                    fit(natural, size(px(THUMBNAIL), px(THUMBNAIL)), THUMBNAIL_SCALE)
                });
            let open = media.clone();
            img(path)
                .image_cache(&cache)
                .id(("thumbnail", ix))
                .w(side.width)
                .h(side.height)
                .flex_shrink_0()
                .rounded_xl()
                .object_fit(ObjectFit::Cover)
                .cursor_pointer()
                .with_loading(move || loading(side, &t))
                .with_fallback(move || {
                    missing(
                        ("thumbnail-broken", ix),
                        side,
                        failed_icon,
                        strings::MEDIA_FAILED.into(),
                        None,
                        &t,
                    )
                })
                .on_click(move |_, window, cx| open_media(&open, window, cx))
                .into_any_element()
        }
        Fetch::Pending => loading(placeholder(), &t),
        Fetch::Failed => missing(
            ("thumbnail-failed", ix),
            placeholder(),
            failed_icon,
            strings::MEDIA_FAILED.into(),
            Some(request),
            &t,
        ),
        Fetch::Expired => missing(
            ("thumbnail-gone", ix),
            placeholder(),
            AppIcon::Expired,
            strings::MEDIA_EXPIRED.into(),
            None,
            &t,
        ),
    }
}

/// The body of a photo, video, voice message or file bubble.
pub fn attachment(ix: usize, media: &Media, cx: &mut App) -> AnyElement {
    let t = *cx.tokens();
    match media.kind {
        MediaKind::Image => thumbnail(ix, media, cx),
        MediaKind::Video => div()
            .relative()
            .flex_shrink_0()
            .child(thumbnail(ix, media, cx))
            .child(
                h_flex().absolute().inset_0().justify_center().child(
                    h_flex()
                        .size_10()
                        .justify_center()
                        .rounded_full()
                        .bg(t.surface_raised)
                        .text_color(t.text)
                        .child(Icon::new(IconName::Play)),
                ),
            )
            .when_some(media.duration.clone(), |this, duration| {
                this.child(
                    div()
                        .absolute()
                        .bottom_2()
                        .right_2()
                        .px_1p5()
                        .rounded_full()
                        .bg(t.surface_raised)
                        .text_color(t.text)
                        .text_xs()
                        .child(duration),
                )
            })
            .into_any_element(),
        MediaKind::Audio | MediaKind::File => {
            let (icon, title) = match media.kind {
                MediaKind::Audio => (
                    Icon::new(AppIcon::Audio),
                    SharedString::from(strings::PREVIEW_AUDIO),
                ),
                _ => (
                    Icon::new(IconName::File),
                    media
                        .name
                        .clone()
                        .unwrap_or_else(|| strings::PREVIEW_FILE.into()),
                ),
            };
            let detail: Vec<SharedString> = [media.duration.clone(), media.size.clone()]
                .into_iter()
                .flatten()
                .collect();
            let expired = media::files(cx)
                .read(cx)
                .get(&media.request(MediaVariant::Full))
                == Some(&Fetch::Expired);
            let open = media.clone();
            h_flex()
                .id(("attachment", ix))
                .min_w_0()
                .gap_2()
                .cursor_pointer()
                .on_click(move |_, window, cx| open_media(&open, window, cx))
                .child(icon.large().flex_shrink_0())
                .child(
                    v_flex()
                        .min_w_0()
                        .child(div().truncate().child(title))
                        .when(!detail.is_empty(), |this| {
                            this.child(
                                div()
                                    .text_xs()
                                    .opacity(0.8)
                                    .child(detail.join(strings::DETAIL_SEPARATOR)),
                            )
                        })
                        .when(expired, |this| {
                            this.child(div().text_xs().opacity(0.8).child(strings::MEDIA_EXPIRED))
                        }),
                )
                .into_any_element()
        }
    }
}

/// Opens `media`: a photo in the viewer, anything else in the system application.
pub fn open_media(media: &Media, window: &mut Window, cx: &mut App) {
    match media.kind {
        MediaKind::Image => ImageViewer::open(media.clone(), window, cx),
        _ => open_with_system(media.request(MediaVariant::Full), window, cx),
    }
}

/// Opens the file of `request` in the system application (`xdg-open`).
fn open_with_system(request: MediaRequest, window: &mut Window, cx: &mut App) {
    let file = media::files(cx).update(cx, |files, cx| files.load(request, cx));
    window
        .spawn(cx, async move |cx| {
            let file = file.await;
            let _ = cx.update(|window, cx| match file {
                Ok(path) => cx.open_with_system(&path),
                Err(why) => window.push_notification(Notification::error(unavailable(why)), cx),
            });
        })
        .detach();
}

/// Asks where to save the original of `media` (the portal's save dialog) and copies it there.
pub fn save_media(media: Media, window: &mut Window, cx: &mut App) {
    let file = media::files(cx).update(cx, |files, cx| {
        files.load(media.request(MediaVariant::Full), cx)
    });
    window
        .spawn(cx, async move |cx| {
            let notify = |cx: &mut gpui::AsyncWindowContext, notification: Notification| {
                let _ = cx.update(|window, cx| window.push_notification(notification, cx));
            };
            let path = match file.await {
                Ok(path) => path,
                Err(why) => return notify(cx, Notification::error(unavailable(why))),
            };
            let name = media.save_name(&path);
            let dir = dirs::download_dir()
                .or_else(dirs::home_dir)
                .unwrap_or_else(|| PathBuf::from("/"));
            let Ok(picked) = cx.update(|_, cx| cx.prompt_for_new_path(&dir, Some(&name))) else {
                return;
            };
            let target = match picked.await {
                Ok(Ok(Some(target))) => target,
                Ok(Ok(None)) | Err(_) => return,
                Ok(Err(error)) => {
                    warn!("save dialog failed: {error:#}");
                    return notify(cx, Notification::error(strings::SAVE_DIALOG_FAILED));
                }
            };
            let copied = cx
                .background_executor()
                .spawn(async move { copy(&path, &target) })
                .await;
            match copied {
                Ok(()) => notify(cx, Notification::success(strings::SAVED)),
                Err(error) => {
                    warn!("saving media failed: {error}");
                    notify(cx, Notification::error(strings::SAVE_FAILED));
                }
            }
        })
        .detach();
}

/// Copies `from` into a new file `to` with the default permissions (the cached file is
/// private to the user).
fn copy(from: &Path, to: &Path) -> io::Result<()> {
    let mut writer = File::create(to)?;
    io::copy(&mut File::open(from)?, &mut writer)?;
    writer.sync_all()
}

/// The image viewer in a dialog: the original photo, over its thumbnail until it loads.
pub struct ImageViewer {
    media: Media,
    _files: Subscription,
}

impl ImageViewer {
    /// Opens the viewer of the photo `media`.
    pub fn open(media: Media, window: &mut Window, cx: &mut App) {
        let viewer = cx.new(|cx| Self {
            media: media.clone(),
            _files: cx.observe(&media::files(cx), |_, _, cx| cx.notify()),
        });
        window.open_dialog(cx, move |dialog, window, _| {
            let (save, open) = (media.clone(), media.clone());
            dialog
                .w(viewer_width(window))
                .title(strings::PREVIEW_IMAGE)
                .child(viewer.clone())
                .footer(
                    h_flex()
                        .w_full()
                        .justify_end()
                        .gap_2()
                        .child(
                            Button::new("viewer-save")
                                .ghost()
                                .icon(AppIcon::Save)
                                .label(strings::SAVE_AS)
                                .on_click(move |_, window, cx| {
                                    save_media(save.clone(), window, cx)
                                }),
                        )
                        .child(
                            Button::new("viewer-open")
                                .primary()
                                .icon(IconName::ExternalLink)
                                .label(strings::OPEN)
                                .on_click(move |_, window, cx| {
                                    open_with_system(open.request(MediaVariant::Full), window, cx)
                                }),
                        ),
                )
        });
    }
}

/// The dialog's width: most of the window.
fn viewer_width(window: &Window) -> Pixels {
    (window.viewport_size().width - px(96.)).clamp(px(320.), px(1200.))
}

impl Render for ImageViewer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.tokens();
        let full_request = self.media.request(MediaVariant::Full);
        let full = fetch(&full_request, cx);
        let thumbnail = media::files(cx)
            .read(cx)
            .path(&self.media.request(MediaVariant::Thumbnail))
            .cloned();
        // The dialog's padding is inside its width.
        let area = size(
            viewer_width(window) - px(48.),
            (window.viewport_size().height * 0.6).max(px(160.)),
        );
        let (shown, max_scale): (Option<Arc<Path>>, f32) = match &full {
            Fetch::Ready(path) => (Some(path.clone()), 1.),
            _ => (thumbnail, THUMBNAIL_SCALE),
        };
        let cache = images::cache(cx);
        let image = shown.map(|path| {
            let side = cache
                .read(cx)
                .size(&path)
                .map_or(area, |natural| fit(natural, area, max_scale));
            img(path)
                .image_cache(&cache)
                .id("viewer-image")
                .w(side.width)
                .h(side.height)
                .object_fit(ObjectFit::Contain)
        });
        let status = match full {
            Fetch::Ready(_) => None,
            Fetch::Pending => Some(div().child(strings::ORIGINAL_LOADING).into_any_element()),
            Fetch::Expired => Some(div().child(strings::MEDIA_EXPIRED).into_any_element()),
            Fetch::Failed => Some(
                h_flex()
                    .gap_2()
                    .child(strings::ORIGINAL_FAILED)
                    .child(
                        Button::new("viewer-retry")
                            .ghost()
                            .xsmall()
                            .label(strings::RETRY)
                            .on_click(move |_, _, cx| {
                                media::files(cx)
                                    .update(cx, |files, cx| files.retry(&full_request, cx))
                            }),
                    )
                    .into_any_element(),
            ),
        };
        v_flex()
            .items_center()
            .gap_2()
            .child(
                div()
                    .w(area.width)
                    .h(area.height)
                    .flex()
                    .items_center()
                    .justify_center()
                    .children(image),
            )
            .children(status.map(|status| div().text_sm().text_color(t.text_muted).child(status)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thumbnails_fit_their_box() {
        let bounds = size(px(240.), px(240.));
        assert_eq!(
            fit(size(px(160.), px(120.)), bounds, 2.),
            size(px(240.), px(180.))
        );
        assert_eq!(
            fit(size(px(1000.), px(2000.)), bounds, 2.),
            size(px(120.), px(240.))
        );
        assert_eq!(
            fit(size(px(50.), px(50.)), bounds, 2.),
            size(px(100.), px(100.)),
            "small images grow at most twice"
        );
        assert_eq!(fit(size(px(0.), px(10.)), bounds, 2.), bounds);
    }
}
