//! Flex, rich (imagemap) and HTML messages as a [`RichContent`] tree the GUI draws natively,
//! with no web engine (`webview.md` §1.4, §4).
//!
//! - `FLEX_JSON` (Flex): the bubbles' texts, buttons and separators in block order (header,
//!   hero, body, footer), carousel bubbles one after another. Images are not fetched: a
//!   tappable image, box or bubble becomes a button.
//! - `MARKUP_JSON` (rich): the image itself is not fetched, so the tree is `ALT_TEXT` plus a
//!   button per web link of the initial scene's tap areas.
//! - `HTML_CONTENT` (HTML): text only. Markup is never interpreted beyond line breaks and
//!   character references, and `script`, `style`, `head`, … are dropped with their content.
//!
//! A `uri` action becomes a link only when it is `https://` ([`WebLink`]); on desktop the
//! official clients open `altUri.desktop` instead of `uri` when it is set
//! ([Actions](https://developers.line.biz/en/docs/messaging-api/actions/#uri-action)).
//! Other actions keep their button label but do nothing (no automation, hard rule 5).
//!
//! Every parser is bounded: the source by [`MAX_SOURCE_BYTES`], the tree by [`MAX_NODES`],
//! [`MAX_DEPTH`] and [`MAX_CHILDREN`], each text by [`MAX_TEXT_CHARS`]. Content over a limit
//! or malformed is an error, and the GUI shows `ALT_TEXT` instead.

mod html;

use line_core::objects::content::keys;
use line_core::{ContentMetadata, ContentType, RichContent, RichLayout, RichNode, WebLink};
use serde_json::Value;
use thiserror::Error;

/// The largest source parsed. LINE caps a Flex bubble at 30 KB and a carousel at 50 KB of
/// JSON; this leaves room for escaping.
pub const MAX_SOURCE_BYTES: usize = 64 * 1024;

/// The most components (each bubble, component and span) one message may have.
pub const MAX_NODES: usize = 512;

/// The deepest nesting of components, the bubble being depth 1.
pub const MAX_DEPTH: usize = 12;

/// The most children of one box, carousel, text or scene.
pub const MAX_CHILDREN: usize = 48;

/// The longest text, in characters.
pub const MAX_TEXT_CHARS: usize = 4096;

/// Why a message has no rich-content tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum RichError {
    /// The content type is not Flex, rich or HTML.
    #[error("not a flex, rich or html message")]
    NotRich,
    /// The source key is missing from `contentMetadata`.
    #[error("no rich content in the metadata")]
    Missing,
    /// Over one of the limits.
    #[error("rich content over the limits")]
    TooLarge,
    /// Not the expected JSON shape.
    #[error("malformed rich content")]
    Malformed,
    /// Nothing to show.
    #[error("rich content has nothing to show")]
    Empty,
}

/// The tree of a Flex, rich or HTML message, from its `contentMetadata`.
pub fn parse(
    content_type: ContentType,
    metadata: &ContentMetadata,
) -> Result<RichContent, RichError> {
    let source = |key| {
        let source = metadata.get(key).ok_or(RichError::Missing)?;
        if source.len() > MAX_SOURCE_BYTES {
            return Err(RichError::TooLarge);
        }
        Ok(source)
    };
    match content_type {
        ContentType::Flex => parse_flex(source(keys::FLEX_JSON)?),
        ContentType::Rich => parse_markup(source(keys::MARKUP_JSON)?, metadata.get(keys::ALT_TEXT)),
        ContentType::Html => parse_html(source(keys::HTML_CONTENT)?),
        _ => Err(RichError::NotRich),
    }
}

/// A `FLEX_JSON` container: a bubble or a carousel of bubbles.
pub fn parse_flex(source: &str) -> Result<RichContent, RichError> {
    let root = json(source)?;
    let mut budget = Budget::default();
    let blocks = match kind(&root)? {
        "bubble" => bubble(&root, &mut budget)?,
        "carousel" => {
            let mut blocks = Vec::new();
            for item in children(root.get("contents"))? {
                if kind(item)? != "bubble" {
                    return Err(RichError::Malformed);
                }
                let children = bubble(item, &mut budget)?;
                if children.is_empty() {
                    continue;
                }
                if !blocks.is_empty() {
                    blocks.push(RichNode::Separator);
                }
                blocks.push(group(RichLayout::Vertical, children).expect("not empty"));
            }
            blocks
        }
        _ => return Err(RichError::Malformed),
    };
    content(blocks)
}

/// A `MARKUP_JSON` rich message with its `ALT_TEXT`: the text, then one button per distinct
/// web link of the initial scene's listeners (every action when the scene has none).
///
/// Shape (Vyline `RichMarkup`, [types.ts L84-L115](https://github.com/nezumi0627/vyline/blob/8b6b27e81b08609c8c6aa25b53f14e1188e8e921/Vyline/apps/desktop/src/lib/flex/types.ts#L84-L115)):
/// `canvas.initialScene` (default `scene1`), `scenes.<name>.listeners[].action` naming an
/// entry of `actions`, whose `params.linkUri` is the link and `text` the label.
pub fn parse_markup(source: &str, alt: Option<&str>) -> Result<RichContent, RichError> {
    let root = json(source)?;
    let root = root.as_object().ok_or(RichError::Malformed)?;
    let actions = match root.get("actions") {
        None => None,
        Some(actions) => Some(actions.as_object().ok_or(RichError::Malformed)?),
    };
    let scene = root
        .get("canvas")
        .and_then(|canvas| canvas.get("initialScene"))
        .and_then(Value::as_str)
        .unwrap_or("scene1");
    let listeners = root
        .get("scenes")
        .and_then(|scenes| scenes.get(scene))
        .and_then(|scene| scene.get("listeners"));
    let names: Vec<&str> = match listeners {
        Some(listeners) => children(Some(listeners))?
            .iter()
            .filter_map(|listener| listener.get("action").and_then(Value::as_str))
            .collect(),
        None => {
            let names: Vec<&str> = actions
                .map(|actions| actions.keys().map(String::as_str).collect())
                .unwrap_or_default();
            if names.len() > MAX_CHILDREN {
                return Err(RichError::TooLarge);
            }
            names
        }
    };
    let mut blocks = Vec::new();
    if let Some(text) = alt.map(clean).transpose()?.flatten() {
        blocks.push(RichNode::Text {
            text,
            bold: false,
            link: None,
        });
    }
    let mut seen: Vec<WebLink> = Vec::new();
    for name in names {
        let Some(action) = actions.and_then(|actions| actions.get(name)) else {
            continue;
        };
        let Some(link) = action
            .get("params")
            .and_then(|params| params.get("linkUri"))
            .and_then(Value::as_str)
            .and_then(|uri| WebLink::parse(uri).ok())
        else {
            continue;
        };
        if seen.contains(&link) {
            continue;
        }
        seen.push(link.clone());
        blocks.push(RichNode::Button {
            label: label(action)?,
            link: Some(link),
        });
    }
    content(blocks)
}

/// The text of an `HTML_CONTENT` body.
pub fn parse_html(source: &str) -> Result<RichContent, RichError> {
    let text = clean(&html::text(source))?.ok_or(RichError::Empty)?;
    content(vec![RichNode::Text {
        text,
        bold: false,
        link: None,
    }])
}

/// Counts components against [`MAX_NODES`] and [`MAX_DEPTH`].
#[derive(Default)]
struct Budget {
    nodes: usize,
}

impl Budget {
    fn enter(&mut self, depth: usize) -> Result<(), RichError> {
        self.nodes += 1;
        if self.nodes > MAX_NODES || depth > MAX_DEPTH {
            return Err(RichError::TooLarge);
        }
        Ok(())
    }
}

/// Parses JSON, unwrapping it once more when it was stringified twice, as Vyline sees on
/// desktop ([parse.ts L20-L35](https://github.com/nezumi0627/vyline/blob/8b6b27e81b08609c8c6aa25b53f14e1188e8e921/Vyline/apps/desktop/src/lib/flex/parse.ts#L20-L35)).
/// serde_json's recursion limit bounds the nesting.
fn json(source: &str) -> Result<Value, RichError> {
    match serde_json::from_str(source).map_err(|_| RichError::Malformed)? {
        Value::String(inner) => serde_json::from_str(&inner).map_err(|_| RichError::Malformed),
        value => Ok(value),
    }
}

fn content(blocks: Vec<RichNode>) -> Result<RichContent, RichError> {
    if blocks.is_empty() {
        return Err(RichError::Empty);
    }
    Ok(RichContent { blocks })
}

/// The `type` of a container or component.
fn kind(value: &Value) -> Result<&str, RichError> {
    value
        .get("type")
        .and_then(Value::as_str)
        .ok_or(RichError::Malformed)
}

/// An array of at most [`MAX_CHILDREN`] items.
fn children(value: Option<&Value>) -> Result<&[Value], RichError> {
    let items = value
        .and_then(Value::as_array)
        .ok_or(RichError::Malformed)?;
    if items.len() > MAX_CHILDREN {
        return Err(RichError::TooLarge);
    }
    Ok(items)
}

/// `children` as one node: nothing, the only child, or a box.
fn group(layout: RichLayout, mut children: Vec<RichNode>) -> Option<RichNode> {
    match children.len() {
        0 => None,
        1 => children.pop(),
        _ => Some(RichNode::Box { layout, children }),
    }
}

/// A bubble's blocks in display order, then its own tap action.
fn bubble(value: &Value, budget: &mut Budget) -> Result<Vec<RichNode>, RichError> {
    budget.enter(1)?;
    let mut nodes = Vec::new();
    for block in ["header", "hero", "body", "footer"] {
        if let Some(block) = value.get(block)
            && let Some(node) = component(block, budget, 2)?
        {
            nodes.push(node);
        }
    }
    nodes.extend(tap(value)?);
    Ok(nodes)
}

/// One Flex component. Fillers, spacers, icons and unknown types show nothing.
fn component(
    value: &Value,
    budget: &mut Budget,
    depth: usize,
) -> Result<Option<RichNode>, RichError> {
    budget.enter(depth)?;
    Ok(match kind(value)? {
        "box" => {
            let layout = match value.get("layout").and_then(Value::as_str) {
                Some("horizontal" | "baseline") => RichLayout::Horizontal,
                _ => RichLayout::Vertical,
            };
            let mut nodes = Vec::new();
            for child in children(value.get("contents"))? {
                nodes.extend(component(child, budget, depth + 1)?);
            }
            nodes.extend(tap(value)?);
            group(layout, nodes)
        }
        "text" => {
            let text = match value.get("contents").and_then(Value::as_array) {
                Some(spans) if !spans.is_empty() => {
                    let mut text = String::new();
                    for span in children(value.get("contents"))? {
                        budget.enter(depth + 1)?;
                        if kind(span)? == "span" {
                            text.push_str(span.get("text").and_then(Value::as_str).unwrap_or(""));
                        }
                    }
                    text
                }
                _ => value
                    .get("text")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned(),
            };
            clean(&text)?.map(|text| RichNode::Text {
                text,
                bold: value.get("weight").and_then(Value::as_str) == Some("bold"),
                link: link(value.get("action")),
            })
        }
        "button" => {
            let action = value.get("action");
            let label = action.map(label).transpose()?.unwrap_or_default();
            let link = link(action);
            (!label.is_empty() || link.is_some()).then_some(RichNode::Button { label, link })
        }
        "separator" => Some(RichNode::Separator),
        "image" | "video" => tap(value)?,
        _ => None,
    })
}

/// A button for the web link of a tappable image, box or bubble.
fn tap(value: &Value) -> Result<Option<RichNode>, RichError> {
    let action = value.get("action");
    let Some(link) = link(action) else {
        return Ok(None);
    };
    Ok(Some(RichNode::Button {
        label: action.map(label).transpose()?.unwrap_or_default(),
        link: Some(link),
    }))
}

/// The web link of a `uri` action: `altUri.desktop` when set, else `uri`.
fn link(action: Option<&Value>) -> Option<WebLink> {
    let action = action?;
    if action.get("type").and_then(Value::as_str) != Some("uri") {
        return None;
    }
    let target = match action.get("altUri").and_then(|alt| alt.get("desktop")) {
        Some(desktop) => desktop.as_str()?,
        None => action.get("uri").and_then(Value::as_str)?,
    };
    WebLink::parse(target).ok()
}

/// An action's `label` (Flex) or `text` (rich), cleaned; empty without one.
fn label(action: &Value) -> Result<String, RichError> {
    let label = action
        .get("label")
        .or_else(|| action.get("text"))
        .and_then(Value::as_str)
        .unwrap_or("");
    Ok(clean(label)?.unwrap_or_default())
}

/// `text` trimmed, without control characters (tabs become spaces, line breaks stay);
/// `None` when nothing is left.
fn clean(text: &str) -> Result<Option<String>, RichError> {
    let text = text.trim();
    if text.chars().count() > MAX_TEXT_CHARS {
        return Err(RichError::TooLarge);
    }
    let text: String = text
        .chars()
        .filter_map(|c| match c {
            '\n' => Some('\n'),
            '\t' => Some(' '),
            c if c.is_control() => None,
            c => Some(c),
        })
        .collect();
    Ok((!text.is_empty()).then_some(text))
}

/// Synthetic sources for tests and the demo.
#[cfg(any(test, feature = "demo"))]
pub(crate) mod fixtures {
    /// A receipt-like bubble: header, a tappable hero image, spans, a horizontal row, and
    /// `uri` (one with `altUri.desktop`), `postback` and `tel:` buttons.
    pub(crate) const FLEX_BUBBLE: &str = include_str!("fixtures/flex_bubble.json");
    /// A carousel of two bubbles.
    pub(crate) const FLEX_CAROUSEL: &str = include_str!("fixtures/flex_carousel.json");
    /// A rich message with two web links, a duplicate and a message action.
    pub(crate) const MARKUP: &str = include_str!("fixtures/markup.json");
    /// An HTML message with a head, a script, a style, paragraphs, a list and references.
    pub(crate) const HTML: &str = include_str!("fixtures/notice.html");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(text: &str) -> RichNode {
        RichNode::Text {
            text: text.into(),
            bold: false,
            link: None,
        }
    }

    fn button(label: &str, link: Option<&str>) -> RichNode {
        RichNode::Button {
            label: label.into(),
            link: link.map(|link| WebLink::parse(link).unwrap()),
        }
    }

    fn metadata(entries: &[(&str, &str)]) -> ContentMetadata {
        entries
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect()
    }

    #[test]
    fn flex_bubble_flattens_in_block_order() {
        let content = parse_flex(fixtures::FLEX_BUBBLE).unwrap();
        assert_eq!(
            content.blocks,
            [
                RichNode::Text {
                    text: "デモストア".into(),
                    bold: true,
                    link: None,
                },
                button("", Some("https://example.com/campaign")),
                RichNode::Box {
                    layout: RichLayout::Vertical,
                    children: vec![
                        text("ご注文ありがとうございます。\n発送までお待ちください。"),
                        RichNode::Separator,
                        RichNode::Box {
                            layout: RichLayout::Horizontal,
                            children: vec![text("合計"), text("¥1,200")],
                        },
                        RichNode::Text {
                            text: "利用規約".into(),
                            bold: false,
                            link: Some(WebLink::parse("https://example.com/terms").unwrap()),
                        },
                    ],
                },
                RichNode::Box {
                    layout: RichLayout::Vertical,
                    children: vec![
                        button("注文を確認", Some("https://example.com/desktop/orders/1")),
                        button("問い合わせる", None),
                        button("電話する", None),
                    ],
                },
            ]
        );
        let links: Vec<_> = content.links().iter().map(|l| l.as_str()).collect();
        assert_eq!(
            links,
            [
                "https://example.com/campaign",
                "https://example.com/terms",
                "https://example.com/desktop/orders/1",
            ]
        );
    }

    #[test]
    fn flex_carousel_separates_bubbles() {
        let content = parse_flex(fixtures::FLEX_CAROUSEL).unwrap();
        assert_eq!(content.blocks.len(), 3);
        assert_eq!(content.blocks[1], RichNode::Separator);
        assert_eq!(
            content.text(),
            "春のセール\n対象商品が最大30%オフ\n詳しく見る\n新商品\n12月の新商品を紹介します\n詳しく見る"
        );
    }

    #[test]
    fn rich_markup_is_alt_text_and_web_links() {
        let content = parse_markup(fixtures::MARKUP, Some("デモのリッチメッセージ")).unwrap();
        assert_eq!(
            content.blocks,
            [
                text("デモのリッチメッセージ"),
                button("クーポン", Some("https://example.com/coupon")),
                button("", Some("https://example.org/shop")),
            ]
        );
        // Without listeners, every action with a web link, in key order.
        let content = parse_markup(
            r#"{"actions":{"b":{"params":{"linkUri":"https://example.com/b"}},"a":{"type":"text","text":"x"}}}"#,
            None,
        )
        .unwrap();
        assert_eq!(content.blocks, [button("", Some("https://example.com/b"))]);
        assert_eq!(parse_markup("{}", None), Err(RichError::Empty));
    }

    #[test]
    fn html_is_text_only() {
        let content = parse_html(fixtures::HTML).unwrap();
        assert_eq!(
            content.blocks,
            [text(
                "年末年始のお知らせ\n12/29〜1/3 は休業します & 発送は 1/4 から。\n店舗 A\n店舗 B <本店>"
            )]
        );
        assert_eq!(parse_html("<script>x</script>  "), Err(RichError::Empty));
    }

    #[test]
    fn content_type_selects_the_source() {
        let flex = metadata(&[(keys::FLEX_JSON, fixtures::FLEX_CAROUSEL)]);
        assert!(parse(ContentType::Flex, &flex).is_ok());
        assert_eq!(parse(ContentType::Html, &flex), Err(RichError::Missing));
        assert_eq!(parse(ContentType::Text, &flex), Err(RichError::NotRich));
        let html = metadata(&[(keys::HTML_CONTENT, "<p>a</p>")]);
        assert!(parse(ContentType::Html, &html).is_ok());
        let rich = metadata(&[(keys::MARKUP_JSON, "{}"), (keys::ALT_TEXT, "alt")]);
        assert_eq!(
            parse(ContentType::Rich, &rich).unwrap().blocks,
            [text("alt")]
        );
    }

    #[test]
    fn malformed_and_oversized_sources_are_rejected() {
        let bubble = |body: &str| format!(r#"{{"type":"bubble","body":{body}}}"#);
        for malformed in [
            "",
            "{",
            "[]",
            r#"{"type":"flex"}"#,
            r#"{"type":"carousel"}"#,
            r#"{"type":"carousel","contents":[{"type":"box"}]}"#,
            &bubble(r#"{"type":"box","layout":"vertical"}"#),
            &bubble(r#"{"text":"no type"}"#),
        ] {
            assert_eq!(
                parse_flex(malformed),
                Err(RichError::Malformed),
                "{malformed}"
            );
        }
        assert_eq!(
            parse_flex(&bubble(r#"{"type":"filler"}"#)),
            Err(RichError::Empty)
        );

        let big = format!(r#"{{"x":"{}"}}"#, "a".repeat(MAX_SOURCE_BYTES));
        let metadata = metadata(&[(keys::FLEX_JSON, &big), (keys::ALT_TEXT, "alt")]);
        assert_eq!(
            parse(ContentType::Flex, &metadata),
            Err(RichError::TooLarge)
        );

        let long = format!(
            r#"{{"type":"text","text":"{}"}}"#,
            "あ".repeat(MAX_TEXT_CHARS + 1)
        );
        assert_eq!(parse_flex(&bubble(&long)), Err(RichError::TooLarge));

        let wide = format!(
            r#"{{"type":"box","layout":"vertical","contents":[{}]}}"#,
            [r#"{"type":"separator"}"#; MAX_CHILDREN + 1].join(",")
        );
        assert_eq!(parse_flex(&bubble(&wide)), Err(RichError::TooLarge));

        let mut deep = r#"{"type":"text","text":"x"}"#.to_owned();
        for _ in 0..MAX_DEPTH {
            deep = format!(r#"{{"type":"box","layout":"vertical","contents":[{deep}]}}"#);
        }
        assert_eq!(parse_flex(&bubble(&deep)), Err(RichError::TooLarge));

        // Many boxes of many separators: within every per-box limit, over the node budget.
        let row = format!(
            r#"{{"type":"box","layout":"vertical","contents":[{}]}}"#,
            [r#"{"type":"separator"}"#; MAX_CHILDREN].join(",")
        );
        let many = format!(
            r#"{{"type":"box","layout":"vertical","contents":[{}]}}"#,
            [row.as_str(); MAX_NODES / MAX_CHILDREN + 1].join(",")
        );
        assert_eq!(parse_flex(&bubble(&many)), Err(RichError::TooLarge));
    }

    #[test]
    fn double_encoded_flex_is_unwrapped() {
        let twice = serde_json::to_string(fixtures::FLEX_CAROUSEL).unwrap();
        assert_eq!(parse_flex(&twice), parse_flex(fixtures::FLEX_CAROUSEL));
    }
}
