//! The rich-content tree: a Flex, rich (imagemap) or HTML message reduced to what the GUI
//! draws natively, with no web engine (`webview.md` §1.4). `line-service` builds it from
//! `FLEX_JSON`, `MARKUP_JSON` or `HTML_CONTENT` within fixed limits; the GUI only draws it.

use std::borrow::Cow;
use std::fmt;

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Direction in which a [`RichNode::Box`] lays out its children.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum RichLayout {
    /// Top to bottom.
    Vertical,
    /// Side by side (Flex `horizontal` and `baseline`), wrapping when narrow.
    Horizontal,
}

/// One node of a [`RichContent`] tree.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum RichNode {
    /// A group of nodes.
    Box {
        /// How the children are laid out.
        layout: RichLayout,
        /// The children, in order.
        children: Vec<RichNode>,
    },
    /// A paragraph; `\n` breaks a line.
    Text {
        /// The text, never empty.
        text: String,
        /// Drawn in bold (Flex `weight: bold`).
        bold: bool,
        /// Where a click on the text goes.
        link: Option<WebLink>,
    },
    /// A button. Without a link (actions other than `uri`, or a non-web URI) it is shown
    /// but does nothing.
    Button {
        /// The label; empty for a tappable image or box without one.
        label: String,
        /// Where a click goes.
        link: Option<WebLink>,
    },
    /// A horizontal rule.
    Separator,
}

/// A parsed Flex, rich or HTML message: its blocks, top to bottom. Never empty.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct RichContent {
    /// The top-level nodes.
    pub blocks: Vec<RichNode>,
}

impl RichContent {
    /// The flattened text: every text and button label on a line of its own, the children
    /// of a horizontal box on one line separated by spaces. What 「コピー」 copies.
    pub fn text(&self) -> String {
        fn flatten(children: &[RichNode], layout: RichLayout) -> String {
            let separator = match layout {
                RichLayout::Vertical => '\n',
                RichLayout::Horizontal => ' ',
            };
            let mut out = String::new();
            for child in children {
                let part = match child {
                    RichNode::Box { layout, children } => Cow::Owned(flatten(children, *layout)),
                    RichNode::Text { text, .. } => Cow::Borrowed(text.as_str()),
                    RichNode::Button { label, .. } => Cow::Borrowed(label.as_str()),
                    RichNode::Separator => continue,
                };
                if part.is_empty() {
                    continue;
                }
                if !out.is_empty() {
                    out.push(separator);
                }
                out.push_str(&part);
            }
            out
        }
        flatten(&self.blocks, RichLayout::Vertical)
    }

    /// The distinct links, in document order.
    pub fn links(&self) -> Vec<&WebLink> {
        fn walk<'a>(node: &'a RichNode, out: &mut Vec<&'a WebLink>) {
            match node {
                RichNode::Box { children, .. } => children.iter().for_each(|c| walk(c, out)),
                RichNode::Text {
                    link: Some(link), ..
                }
                | RichNode::Button {
                    link: Some(link), ..
                } if !out.contains(&link) => out.push(link),
                _ => {}
            }
        }
        let mut out = Vec::new();
        self.blocks.iter().for_each(|node| walk(node, &mut out));
        out
    }
}

/// An `https://` URL from a `uri` action, which the GUI opens in the system browser. Other
/// schemes (`http:`, `line:`, `tel:`, …) are not web links and are ignored (`webview.md`
/// §1.4, §4).
///
/// Invariant: at most [`WebLink::MAX_LEN`] bytes, an `https://` scheme (any case), a
/// non-empty host without user info, and no whitespace, control or invisible formatting
/// characters. Deserialization checks it too.
#[derive(Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct WebLink(String);

/// A string is not a web link.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
#[error("not an https link")]
pub struct NotAWebLink;

impl WebLink {
    /// The longest link kept, in bytes: the limit of `altUri.desktop`
    /// ([Actions](https://developers.line.biz/en/docs/messaging-api/actions/#uri-action)).
    pub const MAX_LEN: usize = 10_000;

    /// `link` when it is an `https://` link.
    pub fn parse(link: &str) -> Result<WebLink, NotAWebLink> {
        const SCHEME: &str = "https://";
        if link.len() > Self::MAX_LEN
            || !link
                .get(..SCHEME.len())
                .is_some_and(|scheme| scheme.eq_ignore_ascii_case(SCHEME))
        {
            return Err(NotAWebLink);
        }
        let rest = &link[SCHEME.len()..];
        let authority = &rest[..rest.find(['/', '?', '#']).unwrap_or(rest.len())];
        let invisible = |c: char| {
            c.is_whitespace()
                || c.is_control()
                || matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}')
        };
        if authority.is_empty()
            || authority.starts_with(':')
            || authority.contains('@')
            || link.chars().any(invisible)
        {
            return Err(NotAWebLink);
        }
        Ok(WebLink(link.to_owned()))
    }

    /// The URL.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for WebLink {
    type Error = NotAWebLink;

    fn try_from(link: String) -> Result<Self, Self::Error> {
        WebLink::parse(&link)?;
        Ok(WebLink(link))
    }
}

impl From<WebLink> for String {
    fn from(link: WebLink) -> String {
        link.0
    }
}

/// Prints `WebLink(<redacted>)`: links in messages are message content (hard rule 4).
impl fmt::Debug for WebLink {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("WebLink(<redacted>)")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(text: &str, link: Option<&str>) -> RichNode {
        RichNode::Text {
            text: text.into(),
            bold: false,
            link: link.map(|link| WebLink::parse(link).unwrap()),
        }
    }

    #[test]
    fn web_links_are_https_only() {
        for ok in [
            "https://example.com",
            "HTTPS://example.com/a?b=c#d",
            "https://example.com:8443/パス",
        ] {
            assert_eq!(WebLink::parse(ok).unwrap().as_str(), ok);
        }
        for bad in [
            "http://example.com",
            "line://ti/p/x",
            "tel:0000000000",
            "https://",
            "https:///path",
            "https://:443/",
            "https://user@example.com/",
            "https://example.com/a b",
            "https://example.com/\u{202e}gpj.exe",
            "javascript:alert(1)",
            " https://example.com",
        ] {
            assert_eq!(WebLink::parse(bad), Err(NotAWebLink), "{bad}");
        }
        let long = format!("https://example.com/{}", "a".repeat(WebLink::MAX_LEN));
        assert_eq!(WebLink::parse(&long), Err(NotAWebLink));
        assert!(serde_json::from_str::<WebLink>("\"http://example.com\"").is_err());
        assert_eq!(
            format!("{:?}", WebLink::parse("https://example.com").unwrap()),
            "WebLink(<redacted>)"
        );
    }

    #[test]
    fn flattens_text_and_links() {
        let content = RichContent {
            blocks: vec![
                RichNode::Box {
                    layout: RichLayout::Vertical,
                    children: vec![
                        text("見出し", None),
                        RichNode::Box {
                            layout: RichLayout::Horizontal,
                            children: vec![text("日時", None), text("12/1", None)],
                        },
                    ],
                },
                RichNode::Separator,
                RichNode::Button {
                    label: "詳細".into(),
                    link: Some(WebLink::parse("https://example.com/a").unwrap()),
                },
                text("https://example.com/a", Some("https://example.com/a")),
                RichNode::Button {
                    label: "予約".into(),
                    link: None,
                },
            ],
        };
        assert_eq!(
            content.text(),
            "見出し\n日時 12/1\n詳細\nhttps://example.com/a\n予約"
        );
        let links: Vec<_> = content.links().iter().map(|l| l.as_str()).collect();
        assert_eq!(links, ["https://example.com/a"]);
    }
}
