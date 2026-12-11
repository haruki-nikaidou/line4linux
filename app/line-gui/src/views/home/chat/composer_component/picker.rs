//! The emoji and sticker panel above the input row, behind one button (after Telegram
//! Desktop). It has an 絵文字 and a スタンプ tab; each tab is one scrolling list of all its
//! packages, a header above each, with a nav row at the bottom: one thumbnail per package
//! that jumps to it and marks the package in view. The スタンプ tab starts with the
//! stickers we sent lately (最近使ったスタンプ) and those others sent us
//! (最近受け取ったスタンプ), each shown only when it has any.
//!
//! The catalogue comes from the daemon (`Request::GetPicker`) when the panel first opens,
//! and again after `AppEvent::PickerUpdated` (the owned products were refreshed).
//! Images are fetched through `MediaFiles` as `MediaSource::Sticker` / `MediaSource::Sticon`
//! thumbnails for the packages in view, plus the first one of every package for the nav. A
//! sticker is sent at once; an emoji goes into the text as an atomic `$` token.

use std::{ops::Range, path::Path, rc::Rc, sync::Arc};

use gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement, ListAlignment, ListOffset,
    ListState, ParentElement as _, Pixels, ScrollHandle, Stateful, StatefulInteractiveElement as _,
    Styled as _, WeakEntity, Window, div, img, list, prelude::FluentBuilder as _, px,
};
use gpui_component::{
    Icon, Selectable as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    tab::{Tab as TabItem, TabBar},
    v_flex,
};
use line_core::{
    MediaRequest, MediaSource, MediaVariant, PickerCatalog, Sticker, StickerImage, StickerPackage,
};
use line_ipc::{Request, Response};
use tracing::{debug, warn};

use crate::icons::AppIcon;
use crate::system::ipc::Daemon;
use crate::system::media::{self, MediaFiles};
use crate::{strings, theme::Tokens};

use super::ComposerView;

/// Height of the open panel.
const PANEL_HEIGHT: f32 = 320.;

/// Side of a sticker cell.
const STICKER: f32 = 72.;

/// Side of an emoji cell.
const EMOJI: f32 = 32.;

/// Side of a nav thumbnail.
const NAV_IMAGE: f32 = 24.;

/// Side of a nav button.
const NAV_BUTTON: f32 = 32.;

/// A package with less than this left in view (about its header) counts as scrolled past.
const PASSED: f32 = 24.;

/// Packages fetched past the last one in view.
const PREFETCH: usize = 1;

/// A tab of the panel.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Tab {
    /// Emoji products.
    #[default]
    Emoji,
    /// Sticker packages.
    Stickers,
}

impl Tab {
    /// The tabs, in the tab bar's order.
    const ALL: [Tab; 2] = [Tab::Emoji, Tab::Stickers];

    /// Packages of this tab in `catalog`.
    fn packages(self, catalog: &PickerCatalog) -> usize {
        match self {
            Tab::Emoji => catalog.emojis.len(),
            Tab::Stickers => sticker_sections(catalog).len(),
        }
    }
}

/// One section of the stickers tab.
enum StickerSection<'a> {
    /// A recent list.
    Recent {
        name: &'static str,
        stickers: &'a [Sticker],
    },
    /// An owned package.
    Package(&'a StickerPackage),
}

impl<'a> StickerSection<'a> {
    fn name(&self) -> &'a str {
        match self {
            StickerSection::Recent { name, .. } => name,
            StickerSection::Package(package) => &package.name,
        }
    }

    fn len(&self) -> usize {
        match self {
            StickerSection::Recent { stickers, .. } => stickers.len(),
            StickerSection::Package(package) => package.stickers.len(),
        }
    }

    /// The still image of sticker `cell`.
    fn image(&self, cell: usize) -> Option<MediaSource> {
        match self {
            StickerSection::Recent { stickers, .. } => {
                stickers.get(cell).map(|sticker| MediaSource::Sticker {
                    sticker_id: sticker.sticker_id.clone(),
                    hash: sticker.hash.clone(),
                    image: StickerImage::Still,
                })
            }
            StickerSection::Package(package) => {
                package.stickers.get(cell).map(|id| package.still_image(id))
            }
        }
    }

    /// The sticker to send for `cell`.
    fn sticker(&self, cell: usize) -> Option<Sticker> {
        match self {
            StickerSection::Recent { stickers, .. } => stickers.get(cell).cloned(),
            StickerSection::Package(package) => {
                package.stickers.get(cell).map(|id| package.sticker(id))
            }
        }
    }
}

/// The stickers tab: the recent lists that have stickers, then every package.
fn sticker_sections(catalog: &PickerCatalog) -> Vec<StickerSection<'_>> {
    let recent = [
        (strings::RECENT_USED_STICKERS, &catalog.recent_used),
        (strings::RECENT_RECEIVED_STICKERS, &catalog.recent_received),
    ];
    recent
        .into_iter()
        .filter(|(_, stickers)| !stickers.is_empty())
        .map(|(name, stickers)| StickerSection::Recent { name, stickers })
        .chain(catalog.stickers.iter().map(StickerSection::Package))
        .collect()
}

/// The catalogue as far as it is known.
#[derive(Debug, Default)]
pub enum Catalog {
    /// Not asked for yet.
    #[default]
    Unloaded,
    /// Asked for.
    Loading,
    /// The daemon's answer; shared with the lists' item renderers.
    Loaded(Rc<PickerCatalog>),
    /// The daemon could not answer; asked again when the panel opens next.
    Failed,
}

/// One tab's list of packages and its nav.
struct Pane {
    /// One item per package.
    list: ListState,
    /// The package the nav jumped to, until the user scrolls: a package near the end never
    /// reaches the top of the list.
    jumped: Option<usize>,
    /// The package the nav marked last, kept in view when it changes.
    marked: Option<usize>,
    nav: ScrollHandle,
    /// Packages whose images were asked for at the last look.
    fetched: Range<usize>,
}

impl Pane {
    fn new(tab: Tab, view: WeakEntity<ComposerView>) -> Self {
        let list = ListState::new(0, ListAlignment::Top, px(PANEL_HEIGHT));
        list.set_scroll_handler(move |_, window, cx| {
            // The list state is borrowed while this runs; touch the view after the scroll.
            let view = view.clone();
            window.defer(cx, move |_, cx| {
                let _ = view.update(cx, |this, cx| {
                    this.picker.pane_mut(tab).jumped = None;
                    cx.notify();
                });
            });
        });
        Self {
            list,
            jumped: None,
            marked: None,
            nav: ScrollHandle::new(),
            fetched: 0..0,
        }
    }

    /// The package the nav marks: the jumped-to one, else the one at the top of the list.
    fn current(&self) -> usize {
        if let Some(ix) = self.jumped {
            return ix;
        }
        let top = self.list.logical_scroll_top().item_ix;
        let passed = self
            .list
            .bounds_for_item(top)
            .is_some_and(|bounds| bounds.bottom() - self.list.viewport_bounds().top() < px(PASSED));
        (top + usize::from(passed)).min(self.list.item_count().saturating_sub(1))
    }

    /// Packages in view and the next [`PREFETCH`], and whether all of them were laid out.
    fn in_view(&self) -> (Range<usize>, bool) {
        let count = self.list.item_count();
        let start = self.list.logical_scroll_top().item_ix.min(count);
        let bottom = self.list.viewport_bounds().bottom();
        let mut end = start;
        let mut measured = true;
        while end < count {
            match self.list.bounds_for_item(end) {
                Some(bounds) if bounds.top() < bottom => end += 1,
                Some(_) => break,
                None => {
                    end += 1;
                    measured = false;
                    break;
                }
            }
        }
        (start..(end + PREFETCH).min(count), measured)
    }
}

/// The panel's state.
pub struct Picker {
    /// Whether the panel is open.
    pub open: bool,
    /// The shown tab, kept while the GUI runs.
    tab: Tab,
    emoji: Pane,
    stickers: Pane,
    /// The catalogue.
    catalog: Catalog,
    /// The store's `picker_generation` the catalogue belongs to.
    generation: u64,
    /// A `GetPicker` is on its way.
    requested: bool,
}

impl Picker {
    /// A closed panel of the composer `view`.
    pub fn new(view: WeakEntity<ComposerView>) -> Self {
        Self {
            open: false,
            tab: Tab::default(),
            emoji: Pane::new(Tab::Emoji, view.clone()),
            stickers: Pane::new(Tab::Stickers, view),
            catalog: Catalog::default(),
            generation: 0,
            requested: false,
        }
    }

    /// Forgets what was looked at on a previous connection.
    pub fn reconnected(&mut self) {
        self.emoji.fetched = 0..0;
        self.stickers.fetched = 0..0;
        self.requested = false;
        if matches!(self.catalog, Catalog::Failed | Catalog::Loading) {
            self.catalog = Catalog::Unloaded;
        }
    }

    /// Measures every package again (after a font size change).
    pub fn remeasure(&self) {
        self.emoji.list.remeasure();
        self.stickers.list.remeasure();
    }

    /// The loaded catalogue.
    pub fn catalog(&self) -> Option<&PickerCatalog> {
        match &self.catalog {
            Catalog::Loaded(catalog) => Some(catalog.as_ref()),
            _ => None,
        }
    }

    fn pane_mut(&mut self, tab: Tab) -> &mut Pane {
        match tab {
            Tab::Emoji => &mut self.emoji,
            Tab::Stickers => &mut self.stickers,
        }
    }
}

/// The panel's image of `source`.
pub fn thumbnail(source: MediaSource) -> MediaRequest {
    MediaRequest {
        source,
        variant: MediaVariant::Thumbnail,
    }
}

/// The image of `source` in the daemon's cache, once it is there.
fn image(files: &MediaFiles, source: MediaSource) -> Option<Arc<Path>> {
    files.path(&thumbnail(source)).cloned()
}

/// A tab with `icon` before `label` (the kit's tab shows one or the other).
fn tab_item(icon: AppIcon, label: &'static str) -> TabItem {
    TabItem::new().aria_label(label).child(
        h_flex()
            .gap_1()
            .items_center()
            .child(Icon::new(icon).size_4())
            .child(label),
    )
}

/// The image of an emoji.
pub fn sticon_source(product_id: &str, sticon_id: &str) -> MediaSource {
    MediaSource::Sticon {
        product_id: product_id.to_owned(),
        sticon_id: sticon_id.to_owned(),
    }
}

/// `range` cut to `0..len`.
fn clamp(range: Range<usize>, len: usize) -> Range<usize> {
    range.start.min(len)..range.end.min(len)
}

/// A cell showing `image` once it is loaded.
fn cell(side: f32, ix: usize, image: Option<Arc<Path>>, t: &Tokens) -> Stateful<gpui::Div> {
    div()
        .id(("picker-cell", ix))
        .size(px(side))
        .flex_shrink_0()
        .rounded_md()
        .cursor_pointer()
        .hover(|style| style.bg(t.surface_hover))
        .when_some(image, |this, path| this.child(img(path).size_full()))
}

/// One package in the list: its name above a wrapping grid of `cells`.
fn section(
    ix: usize,
    name: &str,
    gap: Pixels,
    cells: impl IntoIterator<Item = impl IntoElement>,
    t: &Tokens,
) -> AnyElement {
    v_flex()
        .id(("picker-package", ix))
        .px_2()
        .pb_2()
        .child(
            div()
                .px_1()
                .py_1()
                .text_xs()
                .text_color(t.text_muted)
                .child(name.to_owned()),
        )
        .child(h_flex().flex_wrap().gap(gap).children(cells))
        .into_any_element()
}

/// Package `ix` of the emoji tab.
fn emoji_section(
    catalog: &PickerCatalog,
    ix: usize,
    files: &MediaFiles,
    view: &WeakEntity<ComposerView>,
    t: &Tokens,
) -> AnyElement {
    let Some(package) = catalog.emojis.get(ix) else {
        return div().into_any_element();
    };
    let cells = package.emojis.iter().enumerate().map(|(cell_ix, id)| {
        let (view, sticon_id) = (view.clone(), id.clone());
        let image = image(files, sticon_source(&package.product_id, id));
        cell(EMOJI, cell_ix, image, t).on_click(move |_, window, cx| {
            let _ = view.update(cx, |this, cx| this.insert_emoji(ix, &sticon_id, window, cx));
        })
    });
    section(ix, &package.name, px(4.), cells, t)
}

/// Section `ix` of the stickers tab.
fn sticker_section(
    catalog: &Rc<PickerCatalog>,
    ix: usize,
    files: &MediaFiles,
    view: &WeakEntity<ComposerView>,
    t: &Tokens,
) -> AnyElement {
    let sections = sticker_sections(catalog);
    let Some(entry) = sections.get(ix) else {
        return div().into_any_element();
    };
    let cells = (0..entry.len()).map(|cell_ix| {
        let (view, catalog) = (view.clone(), catalog.clone());
        let image = entry.image(cell_ix).and_then(|source| image(files, source));
        cell(STICKER, cell_ix, image, t).on_click(move |_, window, cx| {
            let Some(sticker) = sticker_sections(&catalog)
                .get(ix)
                .and_then(|section| section.sticker(cell_ix))
            else {
                return;
            };
            let _ = view.update(cx, |this, cx| this.send_sticker(sticker, window, cx));
        })
    });
    section(ix, entry.name(), px(8.), cells, t)
}

impl ComposerView {
    /// Opens the panel, or closes it when it is open.
    pub(super) fn toggle_panel(&mut self, cx: &mut Context<Self>) {
        self.picker.open = !self.picker.open;
        if self.picker.open {
            self.load_catalog(cx);
        }
        cx.notify();
    }

    fn select_tab(&mut self, tab: Tab, cx: &mut Context<Self>) {
        self.picker.tab = tab;
        cx.notify();
    }

    /// Scrolls the shown tab to package `ix`.
    fn jump(&mut self, ix: usize, cx: &mut Context<Self>) {
        let tab = self.picker.tab;
        let pane = self.picker.pane_mut(tab);
        pane.list.scroll_to(ListOffset {
            item_ix: ix,
            offset_in_item: px(0.),
        });
        pane.jumped = Some(ix);
        self.fetch_packages(tab, ix..ix + 1 + PREFETCH, cx);
        cx.notify();
    }

    /// Asks the daemon for the catalogue (each time the panel opens, so the recent stickers
    /// are current). A loaded catalogue stays shown until the answer replaces it.
    fn load_catalog(&mut self, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.picker.requested, true) {
            return;
        }
        if !matches!(self.picker.catalog, Catalog::Loaded(_)) {
            self.picker.catalog = Catalog::Loading;
        }
        let reply = cx.global::<Daemon>().request(Request::GetPicker);
        cx.spawn(async move |this, cx| {
            let reply = reply.await;
            this.update(cx, |this, cx| {
                this.picker.requested = false;
                match reply {
                    Ok(Response::Picker(catalog)) => this.catalog_loaded(catalog, cx),
                    Ok(_) => {
                        warn!("the daemon answered GetPicker with another kind");
                        this.catalog_failed();
                    }
                    Err(error) => {
                        debug!("GetPicker failed: {error}");
                        this.catalog_failed();
                    }
                }
                cx.notify();
            })
        })
        .detach();
    }

    /// A failed `GetPicker` keeps a catalogue that is shown already.
    fn catalog_failed(&mut self) {
        if !matches!(self.picker.catalog, Catalog::Loaded(_)) {
            self.picker.catalog = Catalog::Failed;
        }
    }

    /// Shows `catalog` and fetches the nav's thumbnails. A first catalogue shows from the
    /// top; a refreshed one keeps the place, shifted by the sections added in front (the
    /// recent lists).
    fn catalog_loaded(&mut self, catalog: PickerCatalog, cx: &mut Context<Self>) {
        let catalog = Rc::new(catalog);
        let refreshed = matches!(self.picker.catalog, Catalog::Loaded(_));
        for tab in Tab::ALL {
            let pane = self.picker.pane_mut(tab);
            let (top, before) = (pane.list.logical_scroll_top(), pane.list.item_count());
            let count = tab.packages(&catalog);
            pane.list.reset(count);
            if refreshed && count > 0 {
                pane.list.scroll_to(ListOffset {
                    item_ix: (top.item_ix + count).saturating_sub(before).min(count - 1),
                    offset_in_item: top.offset_in_item,
                });
            }
            pane.jumped = None;
            pane.marked = None;
            pane.fetched = 0..0;
        }
        self.picker.catalog = Catalog::Loaded(catalog.clone());
        for package in &catalog.emojis {
            if let Some(id) = package.emojis.first() {
                self.fetch_image(sticon_source(&package.product_id, id), cx);
            }
        }
        for section in sticker_sections(&catalog) {
            if let Some(source) = section.image(0) {
                self.fetch_image(source, cx);
            }
        }
    }

    /// The catalogue changed in the daemon (`AppEvent::PickerUpdated`, counted by the store
    /// as `generation`): an open panel asks again at once (also when a request is on its
    /// way, as its answer may predate the change); a closed one asks when it opens.
    pub(super) fn picker_updated(&mut self, generation: u64, cx: &mut Context<Self>) {
        if generation == self.picker.generation {
            return;
        }
        self.picker.generation = generation;
        if self.picker.open {
            self.picker.requested = false;
            self.load_catalog(cx);
        }
    }

    /// Fetches the images of packages `range` of `tab`.
    fn fetch_packages(&mut self, tab: Tab, range: Range<usize>, cx: &mut Context<Self>) {
        let Catalog::Loaded(catalog) = &self.picker.catalog else {
            return;
        };
        let catalog = catalog.clone();
        match tab {
            Tab::Emoji => {
                for package in &catalog.emojis[clamp(range, catalog.emojis.len())] {
                    for id in &package.emojis {
                        self.fetch_image(sticon_source(&package.product_id, id), cx);
                    }
                }
            }
            Tab::Stickers => {
                let sections = sticker_sections(&catalog);
                for section in &sections[clamp(range, sections.len())] {
                    for cell in 0..section.len() {
                        if let Some(source) = section.image(cell) {
                            self.fetch_image(source, cx);
                        }
                    }
                }
            }
        }
    }

    /// Fetches the images of the packages in view of the shown tab. Packages not laid out
    /// yet are looked at again on the next frame.
    fn fetch_in_view(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.picker.open || self.picker.catalog().is_none() {
            return;
        }
        let tab = self.picker.tab;
        let pane = self.picker.pane_mut(tab);
        let (range, measured) = pane.in_view();
        if pane.fetched == range {
            return;
        }
        pane.fetched = range.clone();
        if !measured {
            cx.on_next_frame(window, |this, window, cx| this.fetch_in_view(window, cx));
        }
        self.fetch_packages(tab, range, cx);
    }

    /// Asks the daemon for the thumbnail of `source` (once per connection).
    pub(super) fn fetch_image(&mut self, source: MediaSource, cx: &mut Context<Self>) {
        media::files(cx).update(cx, |files, cx| files.fetch(&thumbnail(source), cx));
    }

    /// The open panel: the tab bar, then the shown tab's packages and nav.
    pub(super) fn panel(
        &mut self,
        t: &Tokens,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.picker.open {
            return None;
        }
        self.fetch_in_view(window, cx);
        let tab = self.picker.tab;
        let tabs = TabBar::new("picker-tabs")
            .underline()
            .small()
            .px_2()
            .selected_index(Tab::ALL.iter().position(|&each| each == tab).unwrap_or(0))
            .on_click(cx.listener(|this, ix: &usize, _, cx| {
                if let Some(&tab) = Tab::ALL.get(*ix) {
                    this.select_tab(tab, cx);
                }
            }))
            .child(tab_item(AppIcon::Emoji, strings::EMOJI))
            .child(tab_item(AppIcon::Sticker, strings::STICKERS));
        let message = |text: &'static str| {
            div()
                .flex()
                .flex_1()
                .items_center()
                .justify_center()
                .text_sm()
                .text_color(t.text_muted)
                .child(text)
                .into_any_element()
        };
        let body = match &self.picker.catalog {
            Catalog::Loaded(catalog) if tab.packages(catalog) == 0 => message(match tab {
                Tab::Emoji => strings::NO_EMOJI,
                Tab::Stickers => strings::NO_STICKERS,
            }),
            Catalog::Loaded(catalog) => {
                let catalog = catalog.clone();
                self.pane(tab, catalog, t, cx)
            }
            Catalog::Failed => message(strings::PICKER_FAILED),
            Catalog::Unloaded | Catalog::Loading => message(strings::LOADING),
        };
        Some(
            v_flex()
                .h(px(PANEL_HEIGHT))
                .overflow_hidden()
                .rounded_lg()
                .border_1()
                .border_color(t.border)
                .bg(t.surface_raised)
                .child(tabs)
                .child(body)
                .into_any_element(),
        )
    }

    /// The packages of `tab` as one list, and the nav below it.
    fn pane(
        &mut self,
        tab: Tab,
        catalog: Rc<PickerCatalog>,
        t: &Tokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let pane = self.picker.pane_mut(tab);
        let current = pane.current();
        if pane.marked != Some(current) {
            pane.marked = Some(current);
            pane.nav.scroll_to_item(current);
        }
        let packages = {
            let (catalog, t) = (catalog.clone(), *t);
            let view = cx.entity().downgrade();
            list(pane.list.clone(), move |ix, _, cx| {
                let files = media::files(cx);
                let files = files.read(cx);
                match tab {
                    Tab::Emoji => emoji_section(&catalog, ix, files, &view, &t),
                    Tab::Stickers => sticker_section(&catalog, ix, files, &view, &t),
                }
            })
            .size_full()
        };
        let covers: Vec<(&str, Option<MediaSource>)> = match tab {
            Tab::Emoji => catalog
                .emojis
                .iter()
                .map(|package| {
                    let cover = package
                        .emojis
                        .first()
                        .map(|id| sticon_source(&package.product_id, id));
                    (package.name.as_str(), cover)
                })
                .collect(),
            Tab::Stickers => sticker_sections(&catalog)
                .into_iter()
                .map(|section| (section.name(), section.image(0)))
                .collect(),
        };
        let nav = h_flex()
            .id(match tab {
                Tab::Emoji => "picker-nav-emoji",
                Tab::Stickers => "picker-nav-stickers",
            })
            .track_scroll(&pane.nav)
            .overflow_x_scroll()
            .flex_shrink_0()
            .gap_1()
            .px_2()
            .py_1()
            .border_t_1()
            .border_color(t.border)
            .children(covers.into_iter().enumerate().map(|(ix, (name, cover))| {
                let image = cover.map(|cover| image(media::files(cx).read(cx), cover));
                Button::new(("picker-nav", ix))
                    .ghost()
                    .with_size(px(NAV_BUTTON))
                    .flex_shrink_0()
                    .tooltip(name.to_owned())
                    .selected(ix == current)
                    .map(|button| match image.flatten() {
                        Some(path) => button.child(img(path).size(px(NAV_IMAGE))),
                        None => button.child(
                            div()
                                .text_xs()
                                .text_color(t.text_muted)
                                .children(name.chars().next().map(String::from)),
                        ),
                    })
                    .on_click(cx.listener(move |this, _, _, cx| this.jump(ix, cx)))
            }));
        v_flex()
            .flex_1()
            .min_h_0()
            .child(div().flex_1().min_h_0().child(packages))
            .child(nav)
            .into_any_element()
    }

    /// Closes the panel; `false` if it was not open.
    pub(super) fn close_panel(&mut self, cx: &mut Context<Self>) -> bool {
        let was_open = std::mem::take(&mut self.picker.open);
        if was_open {
            cx.notify();
        }
        was_open
    }
}
