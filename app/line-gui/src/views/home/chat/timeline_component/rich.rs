//! Flex, rich and HTML messages in the timeline (issue #24): the daemon's parsed tree
//! (`line_core::RichContent`) drawn with plain boxes, texts and buttons, without any web
//! engine (webview.md §1.4). Links are `https://` only (`line_core::WebLink`) and open in the
//! system browser (webview.md §3.1); a button without a link is shown disabled.

use std::fmt;

use gpui::{
    AnyElement, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _, px, relative,
};
use gpui_component::{Disableable as _, IconName, Sizable as _, button::Button, h_flex, v_flex};
use line_core::{RichContent, RichLayout, RichNode};

use crate::{strings, theme::Tokens};

/// One part of a rich bubble, with what it shows ready to draw. `Debug` leaves out texts and
/// links (hard rule 4).
#[derive(Clone, PartialEq)]
pub enum RichPart {
    /// Parts top to bottom.
    Column(Vec<RichPart>),
    /// Parts side by side, wrapping when narrow.
    Row(Vec<RichPart>),
    /// A paragraph, a link when `link` is set.
    Text {
        /// The text.
        text: SharedString,
        /// Bold.
        bold: bool,
        /// The `https://` URL it opens.
        link: Option<SharedString>,
    },
    /// A button; disabled without a link.
    Button {
        /// The label (「リンクを開く」 for a tappable image without one).
        label: SharedString,
        /// The `https://` URL it opens.
        link: Option<SharedString>,
    },
    /// A horizontal rule.
    Separator,
}

impl fmt::Debug for RichPart {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RichPart::Column(children) => f.debug_tuple("Column").field(children).finish(),
            RichPart::Row(children) => f.debug_tuple("Row").field(children).finish(),
            RichPart::Text { bold, link, .. } => {
                write!(
                    f,
                    "Text(<redacted>, bold: {bold}, link: {})",
                    link.is_some()
                )
            }
            RichPart::Button { link, .. } => {
                write!(f, "Button(<redacted>, link: {})", link.is_some())
            }
            RichPart::Separator => f.write_str("Separator"),
        }
    }
}

/// The parts of `content`, top to bottom.
pub fn parts(content: &RichContent) -> Vec<RichPart> {
    content.blocks.iter().map(part).collect()
}

fn part(node: &RichNode) -> RichPart {
    let url = |link: &Option<line_core::WebLink>| {
        link.as_ref()
            .map(|link| SharedString::from(link.as_str().to_owned()))
    };
    match node {
        RichNode::Box { layout, children } => {
            let children = children.iter().map(part).collect();
            match layout {
                RichLayout::Vertical => RichPart::Column(children),
                RichLayout::Horizontal => RichPart::Row(children),
            }
        }
        RichNode::Text { text, bold, link } => RichPart::Text {
            text: text.clone().into(),
            bold: *bold,
            link: url(link),
        },
        RichNode::Button { label, link } => RichPart::Button {
            label: if label.is_empty() {
                strings::OPEN_LINK.into()
            } else {
                label.clone().into()
            },
            link: url(link),
        },
        RichNode::Separator => RichPart::Separator,
    }
}

/// The body of a rich bubble. `link` colours its text links.
pub fn render(parts: &[RichPart], link: gpui::Rgba, unsent: bool, t: &Tokens) -> AnyElement {
    let mut ids = 0;
    v_flex()
        .min_w_0()
        .gap_1p5()
        .when(unsent, |this| this.line_through().text_color(t.text_muted))
        .children(parts.iter().map(|p| element(p, link, t, &mut ids)))
        .into_any_element()
}

/// The element of `part`; `ids` numbers the clickable ones.
fn element(part: &RichPart, link: gpui::Rgba, t: &Tokens, ids: &mut usize) -> AnyElement {
    match part {
        RichPart::Column(children) => v_flex()
            .min_w_0()
            .gap_1()
            .children(children.iter().map(|c| element(c, link, t, ids)))
            .into_any_element(),
        RichPart::Row(children) => h_flex()
            .min_w_0()
            .flex_wrap()
            .gap_2()
            .children(children.iter().map(|c| element(c, link, t, ids)))
            .into_any_element(),
        RichPart::Text {
            text,
            bold,
            link: url,
        } => {
            let paragraph = div()
                .min_w_0()
                .whitespace_normal()
                .line_height(relative(1.5))
                .when(*bold, |this| this.font_weight(FontWeight::BOLD))
                .child(text.clone());
            match url {
                None => paragraph.into_any_element(),
                Some(url) => {
                    *ids += 1;
                    let url = url.clone();
                    paragraph
                        .id(("rich-link", *ids))
                        .text_color(link)
                        .underline()
                        .cursor_pointer()
                        .on_click(move |_, _, cx| cx.open_url(&url))
                        .into_any_element()
                }
            }
        }
        RichPart::Button { label, link: url } => {
            *ids += 1;
            let button = Button::new(("rich-button", *ids))
                .small()
                .w_full()
                .label(label.clone());
            match url {
                Some(url) => {
                    let url = url.clone();
                    button
                        .icon(IconName::ExternalLink)
                        .on_click(move |_, _, cx| cx.open_url(&url))
                        .into_any_element()
                }
                None => button.disabled(true).into_any_element(),
            }
        }
        RichPart::Separator => div().w_full().h(px(1.)).bg(t.border).into_any_element(),
    }
}
