//! The open chat (issues #20, #21): its header, the timeline of its messages and the composer
//! below them. Files dropped anywhere on the pane go into the composer's tray.

mod composer_component;
mod header;
mod timeline_component;

use gpui::{
    AppContext as _, Context, Entity, ExternalPaths, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, Styled as _, Subscription, Window,
};
use gpui_component::v_flex;

use crate::components::empty_state;
use crate::system::store::Store;
use crate::{strings, theme::ActiveTokens as _};

use composer_component::ComposerView;
use header::header;
use timeline_component::TimelineView;

/// The pane right of the sidebar.
pub struct ChatView {
    store: Entity<Store>,
    timeline: Entity<TimelineView>,
    composer: Entity<ComposerView>,
    _subscription: Subscription,
}

impl ChatView {
    /// Shows the chat selected in `store`.
    pub fn new(store: Entity<Store>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let timeline = cx.new(|cx| TimelineView::new(store.clone(), window, cx));
        let composer = cx.new(|cx| ComposerView::new(store.clone(), window, cx));
        let _subscription = cx.observe(&store, |_, _, cx| cx.notify());
        Self {
            store,
            timeline,
            composer,
            _subscription,
        }
    }
}

impl Render for ChatView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.tokens();
        let pane = v_flex().flex_1().min_w_0().h_full().bg(t.bg);
        let Some(entry) = self.store.read(cx).selected() else {
            return pane
                .child(empty_state(strings::SELECT_CHAT, &t))
                .into_any_element();
        };
        let header = header(entry, &t);
        pane.id("chat")
            .drag_over::<ExternalPaths>(move |style, _, _, _| style.bg(t.surface_hover))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| {
                let paths = paths.paths().to_vec();
                this.composer
                    .update(cx, |composer, cx| composer.attach_paths(paths, cx));
            }))
            .child(header)
            .child(self.timeline.clone())
            .child(self.composer.clone())
            .into_any_element()
    }
}
