//! A message text as one selectable paragraph (issue #54, gpui-ce.md §4.4 option 1).
//!
//! The text joins the window's text selection (`gpui_base`'s `TextSelectionLayer`, which the
//! kit's `Root` mounts): a drag selects across lines, inline emoji, mentions and links, the
//! selection is painted with the `selection` token, and Ctrl+C copies it (`HomeView`).
//! `gpui_base::SelectableText` lays its text out without highlights, and a `StyledText` inside
//! gpui's inline layout keeps no layout of its own to project a selection onto, so this element
//! does what `SelectableText` does around one `StyledText` with every run styled:
//!
//! - links and mentions are highlight runs; a click on a link that selected nothing opens it;
//! - an inline LINE emoji keeps its placeholder text (so a copy keeps it, as the whole-message
//!   「コピー」 does), drawn transparent and widened by letter spacing to the emoji's side, and
//!   the image is painted over it.

use std::{cell::Cell, ops::Range, rc::Rc};

use gpui::{
    AnyElement, App, AvailableSpace, Bounds, CursorStyle, Element, ElementId, GlobalElementId,
    HighlightStyle, Hitbox, HitboxBehavior, Hsla, InspectorElementId, IntoElement, LayoutId,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PaintQuad, Pixels, Point,
    SharedString, StyledText, Subscription, TextLayout, TextRun, Window, point, px, size,
    transparent_black,
};
use gpui_base::{TextSelection, TextSelectionHandle, TextSelectionRegistration, TextSelectionRun};
use tracing::debug;

/// A selectable message text with clickable links and inline images.
pub struct MessageText {
    id: ElementId,
    text: SharedString,
    /// Styled ranges (links and mentions): sorted, disjoint.
    highlights: Vec<(Range<usize>, HighlightStyle)>,
    /// The links, by range, with their URLs.
    links: Rc<[(Range<usize>, String)]>,
    /// The image of each placeholder range, `None` while it loads.
    images: Vec<(Range<usize>, Option<AnyElement>)>,
    /// Side of an inline image.
    image_side: Pixels,
    /// Background of the selected text.
    selection: Hsla,
    /// Place among the window's other selectable texts, for copying several in order.
    order: u64,
    styled: Option<StyledText>,
}

impl MessageText {
    /// `text` selected in `selection`'s colour; `order` places it among the window's other
    /// selectable texts.
    pub fn new(id: impl Into<ElementId>, text: SharedString, selection: Hsla, order: u64) -> Self {
        Self {
            id: id.into(),
            text,
            highlights: Vec::new(),
            links: Rc::new([]),
            images: Vec::new(),
            image_side: Pixels::ZERO,
            selection,
            order,
            styled: None,
        }
    }

    /// Styled ranges, sorted, disjoint and on character boundaries; one that overlaps an
    /// image is dropped.
    pub fn highlights(mut self, highlights: Vec<(Range<usize>, HighlightStyle)>) -> Self {
        self.highlights = highlights;
        self
    }

    /// Ranges that open their URL on click.
    pub fn links(mut self, links: Vec<(Range<usize>, String)>) -> Self {
        self.links = links.into();
        self
    }

    /// Images drawn over their placeholder ranges (sorted, disjoint), `side` square; `None`
    /// keeps the room while an image loads.
    pub fn images(mut self, images: Vec<(Range<usize>, Option<AnyElement>)>, side: Pixels) -> Self {
        self.images = images;
        self.image_side = side;
        self
    }

    /// The text runs: the inherited style, highlights over it, and each image placeholder
    /// transparent and spaced out to the image's side.
    fn text_runs(&self, window: &mut Window) -> Vec<TextRun> {
        let style = window.text_style();
        let font_size = style.font_size.to_pixels(window.rem_size());
        let mut pieces: Vec<(Range<usize>, Option<HighlightStyle>)> = self
            .highlights
            .iter()
            .filter(|(range, _)| {
                !self
                    .images
                    .iter()
                    .any(|(image, _)| image.start < range.end && range.start < image.end)
            })
            .map(|(range, style)| (range.clone(), Some(*style)))
            .chain(self.images.iter().map(|(range, _)| (range.clone(), None)))
            .collect();
        pieces.sort_by_key(|(range, _)| range.start);
        let mut runs = Vec::with_capacity(pieces.len() * 2 + 1);
        let mut ix = 0;
        for (range, highlight) in pieces {
            if ix < range.start {
                runs.push(style.to_run(range.start - ix));
            }
            let run = match highlight {
                Some(highlight) => style.clone().highlight(highlight).to_run(range.len()),
                None => {
                    let mut run = style.to_run(range.len());
                    run.color = transparent_black();
                    let placeholder = &self.text[range.clone()];
                    let width = window
                        .text_system()
                        .layout_line(placeholder, font_size, std::slice::from_ref(&run))
                        .width;
                    let glyphs = placeholder.chars().count().max(1) as f32;
                    run.letter_spacing = Some((self.image_side - width) / glyphs);
                    run
                }
            };
            ix = range.end;
            runs.push(run);
        }
        if ix < self.text.len() {
            runs.push(style.to_run(self.text.len() - ix));
        }
        runs
    }
}

/// What the element keeps across frames.
#[derive(Clone)]
pub struct TextState {
    selection: TextSelectionHandle,
    /// Repaints the window when this text's part of the selection changes.
    _refresh: Rc<Subscription>,
    /// The link a left press started on.
    pressed: Rc<Cell<Option<usize>>>,
    /// The link under the pointer, to change the cursor.
    hovered: Rc<Cell<Option<usize>>>,
}

impl IntoElement for MessageText {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

impl Element for MessageText {
    type RequestLayoutState = TextState;
    type PrepaintState = Hitbox;

    fn id(&self) -> Option<ElementId> {
        Some(self.id.clone())
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        global_id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let state = window.with_element_state(
            global_id.expect("MessageText has an id"),
            |retained: Option<TextState>, window| {
                let state = retained.unwrap_or_else(|| {
                    let selection = TextSelectionHandle::new(self.text.to_string(), cx);
                    let refresh = selection.refresh_window_on_change(window, cx);
                    TextState {
                        selection,
                        _refresh: Rc::new(refresh),
                        pressed: Rc::default(),
                        hovered: Rc::default(),
                    }
                });
                (state.clone(), state)
            },
        );
        let runs = self.text_runs(window);
        let styled = self
            .styled
            .insert(StyledText::new(self.text.clone()).with_runs(runs));
        let (text_id, ()) = styled.request_layout(global_id, inspector_id, window, cx);
        // A box of its own, as `SelectableText` does: text directly in a parent joins its
        // inline layout and is then neither measured nor placed on its own. A block box, not
        // `SelectableText`'s flex box: a block stretches the text to the box's width, so it
        // wraps there. As a flex item the text could not shrink below its min-content width,
        // and gpui-ce 0.3.0 measures that without wrapping (`TextLayout::layout_options`
        // ignores `evaluate_wrap_width`), so a long line ran out of its bubble.
        let style = gpui::Style {
            display: gpui::Display::Block,
            ..Default::default()
        };
        (window.request_layout(style, [text_id], cx), state)
    }

    fn prepaint(
        &mut self,
        global_id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        state: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let styled = self.styled.as_mut().expect("laid out");
        styled.prepaint(global_id, inspector_id, bounds, &mut (), window, cx);
        let layout = styled.layout().clone();
        let hitbox = window.insert_hitbox(bounds, HitboxBehavior::Normal);
        let registration = TextSelectionRegistration::new(hitbox.clone(), bounds)
            .with_document_order(self.order)
            .with_text_bounds(vec![bounds])
            .with_rendered_element(&state.selection, window, cx);
        state.selection.register(registration, window, cx);

        let side = self.image_side;
        let line_height = layout.line_height();
        for (range, image) in &mut self.images {
            let (Some(image), Some(caret)) = (image, layout.position_for_index(range.start)) else {
                continue;
            };
            // A placeholder that starts a wrapped line can be reported at the end of the line
            // before it.
            let caret = if caret.x + side > bounds.right() + px(1.) {
                point(bounds.left(), caret.y + line_height)
            } else {
                caret
            };
            let origin = point(caret.x, caret.y + (line_height - side) / 2.);
            image.prepaint_as_root(
                origin,
                size(side, side).map(AvailableSpace::Definite),
                window,
                cx,
            );
        }
        hitbox
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        state: &mut Self::RequestLayoutState,
        hitbox: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let layout = self.styled.as_ref().expect("laid out").layout().clone();
        let projection = state.selection.update_runs(
            &[TextSelectionRun::new(
                self.text.clone(),
                layout.clone(),
                bounds,
            )],
            cx,
        );
        // Mention backgrounds, then the selection, then the glyphs over both.
        if let Err(error) = layout.paint_background(window, cx) {
            debug!("message text background: {error}");
        }
        for range in projection.ranges().iter().flatten() {
            for quad in selection_quads(&layout, range.clone(), bounds) {
                window.paint_quad(PaintQuad::new(quad).background(self.selection));
            }
        }
        if let Err(error) = layout.paint_foreground(window, cx) {
            debug!("message text: {error}");
        }
        for image in self
            .images
            .iter_mut()
            .filter_map(|(_, image)| image.as_mut())
        {
            image.paint(window, cx);
        }
        self.paint_links(&layout, state, hitbox, window);
    }
}

impl MessageText {
    /// The pointer cursor over links (the text cursor elsewhere), and a click on a link that
    /// selected nothing opens it in the system browser (webview.md §3.1).
    fn paint_links(
        &self,
        layout: &TextLayout,
        state: &TextState,
        hitbox: &Hitbox,
        window: &mut Window,
    ) {
        let link_at = {
            let (layout, links) = (layout.clone(), self.links.clone());
            move |position: Point<Pixels>| {
                let ix = layout.index_for_position(position).ok()?;
                links.iter().position(|(range, _)| range.contains(&ix))
            }
        };
        if hitbox.is_hovered(window) {
            let over_link = link_at(window.mouse_position()).is_some();
            let cursor = if over_link {
                CursorStyle::PointingHand
            } else {
                CursorStyle::IBeam
            };
            window.set_cursor_style(cursor, hitbox);
        }
        if self.links.is_empty() {
            return;
        }

        let (hovered, hover_box, hover_link) =
            (state.hovered.clone(), hitbox.clone(), link_at.clone());
        window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, _| {
            if !phase.bubble() {
                return;
            }
            let now = hover_box
                .is_hovered(window)
                .then(|| hover_link(event.position))
                .flatten();
            if hovered.replace(now) != now {
                window.refresh();
            }
        });
        let (pressed, press_box, press_link) =
            (state.pressed.clone(), hitbox.clone(), link_at.clone());
        window.on_mouse_event(move |event: &MouseDownEvent, phase, window, _| {
            if phase.bubble() && event.button == MouseButton::Left {
                let link = press_box
                    .is_hovered(window)
                    .then(|| press_link(event.position))
                    .flatten();
                pressed.set(link);
            }
        });
        let (pressed, release_box, links) =
            (state.pressed.clone(), hitbox.clone(), self.links.clone());
        window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
            if !phase.bubble() || event.button != MouseButton::Left {
                return;
            }
            let Some(link) = pressed.take() else {
                return;
            };
            if release_box.is_hovered(window)
                && link_at(event.position) == Some(link)
                && !TextSelection::has_selection(window, cx)
            {
                cx.open_url(&links[link].1);
            }
        });
    }
}

/// The rectangles a selection of `range` covers: from its start to the right edge, whole
/// lines in between, and from the left edge to its end.
fn selection_quads(
    layout: &TextLayout,
    range: Range<usize>,
    bounds: Bounds<Pixels>,
) -> Vec<Bounds<Pixels>> {
    let (Some(start), Some(end)) = (
        layout.position_for_index(range.start),
        layout.position_for_index(range.end),
    ) else {
        return Vec::new();
    };
    let line = layout.line_height();
    if start.y == end.y {
        return vec![Bounds::from_corners(start, point(end.x, end.y + line))];
    }
    let mut quads = vec![Bounds::from_corners(
        start,
        point(bounds.right(), start.y + line),
    )];
    if end.y > start.y + line {
        quads.push(Bounds::from_corners(
            point(bounds.left(), start.y + line),
            point(bounds.right(), end.y),
        ));
    }
    quads.push(Bounds::from_corners(
        point(bounds.left(), end.y),
        point(end.x, end.y + line),
    ));
    quads
}

#[cfg(test)]
mod tests {
    use gpui::{
        Context, Modifiers, ParentElement as _, Render, Styled as _, TestAppContext,
        VisualTestContext, div, px,
    };
    use gpui_base::TextSelectionLayer;

    use super::*;

    const TEXT: &str = "see https://example.invalid/a now";
    const LINK: Range<usize> = 4..29;

    /// One message text with a link under a selection layer.
    struct View;

    impl Render for View {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full().child(TextSelectionLayer).child(
                div().w(px(600.)).child(
                    MessageText::new("text", TEXT.into(), transparent_black(), 0)
                        .links(vec![(LINK, TEXT[LINK].to_owned())]),
                ),
            )
        }
    }

    fn open(cx: &mut TestAppContext) -> &mut VisualTestContext {
        cx.update(crate::theme::init_for_tests);
        let (_, cx) = cx.add_window_view(|_, _| View);
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
        cx
    }

    /// The x of byte `ix`: the width of the text before it in the window's text style.
    fn x_of(ix: usize, cx: &mut VisualTestContext) -> Pixels {
        cx.update(|window, _| {
            let style = window.text_style();
            let size = style.font_size.to_pixels(window.rem_size());
            window
                .text_system()
                .layout_line(&TEXT[..ix], size, &[style.to_run(ix)])
                .width
        })
    }

    fn drag(from: Pixels, to: Pixels, cx: &mut VisualTestContext) {
        let y = px(8.);
        cx.simulate_mouse_down(point(from, y), MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_move(point(to, y), Some(MouseButton::Left), Modifiers::default());
        cx.simulate_mouse_up(point(to, y), MouseButton::Left, Modifiers::default());
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
    }

    fn selected(cx: &mut VisualTestContext) -> String {
        cx.update(TextSelection::selected_text)
    }

    #[gpui::test]
    fn a_click_on_a_link_opens_it(cx: &mut TestAppContext) {
        let cx = open(cx);
        let x = x_of(LINK.start + 3, cx);
        drag(x, x, cx);
        assert_eq!(cx.opened_url().as_deref(), Some(&TEXT[LINK]));
        assert_eq!(selected(cx), "");
    }

    #[gpui::test]
    fn a_drag_across_a_link_selects_and_opens_nothing(cx: &mut TestAppContext) {
        let cx = open(cx);
        let part = LINK.start + 1..LINK.end - 1;
        let (from, to) = (x_of(part.start, cx), x_of(part.end, cx));
        drag(from, to, cx);
        assert_eq!(selected(cx), TEXT[part]);
        assert_eq!(cx.opened_url(), None);
    }
}
