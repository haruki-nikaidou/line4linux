//! The sticker and emoji panel above the input row. The catalogue comes from the daemon
//! (`Request::GetPicker`) when the panel first opens; images are fetched per tab as
//! `MediaSource::Sticker` / `MediaSource::Sticon` thumbnails. A sticker is sent at once; an
//! emoji goes into the text as an atomic `$` token.

use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    rc::Rc,
};

use gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, div, img, prelude::FluentBuilder as _, px,
};
use gpui_component::{
    Selectable as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex, v_flex,
};
use line_core::{MediaRequest, MediaSource, MediaVariant, PickerCatalog};
use line_ipc::{Request, RequestError, Response};
use tracing::{debug, warn};

use crate::system::ipc::Daemon;
use crate::{strings, theme::Tokens};

use super::ComposerView;

/// Height of the open panel.
const PANEL_HEIGHT: f32 = 240.;

/// Side of a sticker cell.
const STICKER: f32 = 72.;

/// Side of an emoji cell.
const EMOJI: f32 = 32.;

/// Which panel is open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Panel {
    /// Sticker packages.
    Stickers,
    /// Emoji products.
    Emoji,
}

/// The catalogue as far as it is known.
#[derive(Debug, Default)]
pub enum Catalog {
    /// Not asked for yet.
    #[default]
    Unloaded,
    /// Asked for.
    Loading,
    /// The daemon's answer.
    Loaded(PickerCatalog),
    /// The daemon could not answer; asked again when the panel opens next.
    Failed,
}

/// The pickers' state.
#[derive(Default)]
pub struct Picker {
    /// The open panel.
    pub open: Option<Panel>,
    /// Selected sticker package.
    sticker_tab: usize,
    /// Selected emoji product.
    emoji_tab: usize,
    /// The catalogue.
    catalog: Catalog,
    /// Images in the daemon's media cache; shared with the input's token renderer.
    pub images: Rc<HashMap<MediaSource, PathBuf>>,
    /// Images asked for on this connection.
    requested: HashSet<MediaSource>,
}

impl Picker {
    /// Forgets what failed or was asked for on a previous connection.
    pub fn reconnected(&mut self) {
        self.requested.clear();
        if matches!(self.catalog, Catalog::Failed | Catalog::Loading) {
            self.catalog = Catalog::Unloaded;
        }
    }

    /// The loaded catalogue.
    pub fn catalog(&self) -> Option<&PickerCatalog> {
        match &self.catalog {
            Catalog::Loaded(catalog) => Some(catalog),
            _ => None,
        }
    }

    /// The images the open tab shows.
    fn tab_sources(&self) -> Vec<MediaSource> {
        let Some(catalog) = self.catalog() else {
            return Vec::new();
        };
        match self.open {
            Some(Panel::Stickers) => catalog
                .stickers
                .get(self.sticker_tab)
                .map(|package| {
                    package
                        .stickers
                        .iter()
                        .map(|id| sticker_source(id))
                        .collect()
                })
                .unwrap_or_default(),
            Some(Panel::Emoji) => catalog
                .emojis
                .get(self.emoji_tab)
                .map(|package| {
                    package
                        .emojis
                        .iter()
                        .map(|id| sticon_source(&package.product_id, id))
                        .collect()
                })
                .unwrap_or_default(),
            None => Vec::new(),
        }
    }
}

/// The still image of a sticker (the panel does not animate).
fn sticker_source(sticker_id: &str) -> MediaSource {
    MediaSource::Sticker {
        sticker_id: sticker_id.to_owned(),
        animated: false,
    }
}

/// The image of an emoji.
pub fn sticon_source(product_id: &str, sticon_id: &str) -> MediaSource {
    MediaSource::Sticon {
        product_id: product_id.to_owned(),
        sticon_id: sticon_id.to_owned(),
    }
}

impl ComposerView {
    /// Opens `panel`, or closes it when it is open.
    pub(super) fn toggle_panel(&mut self, panel: Panel, cx: &mut Context<Self>) {
        self.picker.open = (self.picker.open != Some(panel)).then_some(panel);
        if self.picker.open.is_some() {
            self.load_catalog(cx);
            self.fetch_tab_images(cx);
        }
        cx.notify();
    }

    fn select_tab(&mut self, tab: usize, cx: &mut Context<Self>) {
        match self.picker.open {
            Some(Panel::Stickers) => self.picker.sticker_tab = tab,
            Some(Panel::Emoji) => self.picker.emoji_tab = tab,
            None => return,
        }
        self.fetch_tab_images(cx);
        cx.notify();
    }

    fn load_catalog(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.picker.catalog, Catalog::Unloaded | Catalog::Failed) {
            return;
        }
        self.picker.catalog = Catalog::Loading;
        let reply = cx.global::<Daemon>().request(Request::GetPicker);
        cx.spawn(async move |this, cx| {
            let reply = reply.await;
            this.update(cx, |this, cx| {
                this.picker.catalog = match reply {
                    Ok(Response::Picker(catalog)) => Catalog::Loaded(catalog),
                    Ok(_) => {
                        warn!("the daemon answered GetPicker with another kind");
                        Catalog::Failed
                    }
                    Err(error) => {
                        debug!("GetPicker failed: {error}");
                        Catalog::Failed
                    }
                };
                this.fetch_tab_images(cx);
                cx.notify();
            })
        })
        .detach();
    }

    fn fetch_tab_images(&mut self, cx: &mut Context<Self>) {
        for source in self.picker.tab_sources() {
            self.fetch_image(source, cx);
        }
    }

    /// Asks the daemon for the thumbnail of `source` once per connection.
    pub(super) fn fetch_image(&mut self, source: MediaSource, cx: &mut Context<Self>) {
        if self.picker.images.contains_key(&source) || !self.picker.requested.insert(source.clone())
        {
            return;
        }
        let reply = cx
            .global::<Daemon>()
            .request(Request::FetchMedia(MediaRequest {
                source: source.clone(),
                variant: MediaVariant::Thumbnail,
            }));
        cx.spawn(async move |this, cx| {
            let reply = reply.await;
            this.update(cx, |this, cx| match reply {
                Ok(Response::Media(file)) => {
                    Rc::make_mut(&mut this.picker.images).insert(source, file.path);
                    cx.notify();
                }
                Ok(_) => warn!("the daemon answered a picker image request with another kind"),
                Err(RequestError::Disconnected) => {
                    this.picker.requested.remove(&source);
                }
                Err(error) => debug!("no picker image: {error}"),
            })
        })
        .detach();
    }

    /// The open panel: package tabs and a grid of stickers or emoji.
    pub(super) fn panel(&self, t: &Tokens, cx: &mut Context<Self>) -> Option<AnyElement> {
        let panel = self.picker.open?;
        let frame = || {
            v_flex()
                .h(px(PANEL_HEIGHT))
                .rounded_lg()
                .border_1()
                .border_color(t.border)
                .bg(t.surface_raised)
        };
        let message = |text: &'static str| {
            frame()
                .items_center()
                .justify_center()
                .text_sm()
                .text_color(t.text_muted)
                .child(text)
                .into_any_element()
        };
        let catalog = match &self.picker.catalog {
            Catalog::Loaded(catalog) => catalog,
            Catalog::Failed => return Some(message(strings::PICKER_FAILED)),
            Catalog::Unloaded | Catalog::Loading => return Some(message(strings::LOADING)),
        };
        let (names, tab): (Vec<&str>, usize) = match panel {
            Panel::Stickers => (
                catalog.stickers.iter().map(|p| p.name.as_str()).collect(),
                self.picker.sticker_tab,
            ),
            Panel::Emoji => (
                catalog.emojis.iter().map(|p| p.name.as_str()).collect(),
                self.picker.emoji_tab,
            ),
        };
        if names.is_empty() {
            return Some(message(match panel {
                Panel::Stickers => strings::NO_STICKERS,
                Panel::Emoji => strings::NO_EMOJI,
            }));
        }
        let tabs = h_flex()
            .id("picker-tabs")
            .gap_1()
            .px_2()
            .py_1()
            .border_b_1()
            .border_color(t.border)
            .overflow_x_scroll()
            .children(names.iter().enumerate().map(|(ix, name)| {
                Button::new(("picker-tab", ix))
                    .ghost()
                    .xsmall()
                    .label(name.to_string())
                    .selected(ix == tab)
                    .on_click(cx.listener(move |this, _, _, cx| this.select_tab(ix, cx)))
            }));
        let images = &self.picker.images;
        let cell = |source: MediaSource, side: f32, ix: usize| {
            div()
                .id(("picker-cell", ix))
                .size(px(side))
                .flex_shrink_0()
                .rounded_md()
                .cursor_pointer()
                .hover(|style| style.bg(t.surface_hover))
                .when_some(images.get(&source), |this, path| {
                    this.child(img(path.clone()).size_full())
                })
        };
        let grid = match panel {
            Panel::Stickers => {
                let package = catalog.stickers.get(tab)?;
                h_flex()
                    .flex_wrap()
                    .gap_2()
                    .children(package.stickers.iter().enumerate().map(|(ix, id)| {
                        let (package_ix, sticker_id) = (tab, id.clone());
                        cell(sticker_source(id), STICKER, ix).on_click(cx.listener(
                            move |this, _, window, cx| {
                                this.send_sticker(package_ix, &sticker_id, window, cx)
                            },
                        ))
                    }))
            }
            Panel::Emoji => {
                let package = catalog.emojis.get(tab)?;
                h_flex()
                    .flex_wrap()
                    .gap_1()
                    .children(package.emojis.iter().enumerate().map(|(ix, id)| {
                        let (package_ix, sticon_id) = (tab, id.clone());
                        cell(sticon_source(&package.product_id, id), EMOJI, ix).on_click(
                            cx.listener(move |this, _, window, cx| {
                                this.insert_emoji(package_ix, &sticon_id, window, cx)
                            }),
                        )
                    }))
            }
        };
        Some(
            frame()
                .child(tabs)
                .child(
                    div()
                        .id("picker-grid")
                        .flex_1()
                        .min_h_0()
                        .p_2()
                        .overflow_y_scroll()
                        .child(grid),
                )
                .into_any_element(),
        )
    }

    /// Whether the open panel is `panel`.
    pub(super) fn panel_open(&self, panel: Panel) -> bool {
        self.picker.open == Some(panel)
    }

    /// Closes the open panel; `false` if none was open.
    pub(super) fn close_panel(&mut self, cx: &mut Context<Self>) -> bool {
        let was_open = self.picker.open.take().is_some();
        if was_open {
            cx.notify();
        }
        was_open
    }
}
