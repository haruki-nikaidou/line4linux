//! How an inline token of the input is drawn.

use gpui::{AnyElement, App, IntoElement as _, Styled as _, img};
use gpui_component::input::{InlineTokenContext, InputToken};

use crate::system::media::{self, Fetch};

use super::draft::{self, TokenRef};
use super::picker;

/// An inline token: an emoji as its image once loaded, anything else as the kit's chip.
pub fn token_element(context: &InlineTokenContext, cx: &mut App) -> AnyElement {
    if let Some(TokenRef::Emoji {
        product_id,
        sticon_id,
        ..
    }) = draft::parse_token(context.token().id())
    {
        let request = picker::thumbnail(picker::sticon_source(&product_id, &sticon_id));
        if let Fetch::Ready(path) =
            media::files(cx).update(cx, |files, cx| files.fetch(&request, cx))
        {
            return img(path).size(context.line_height()).into_any_element();
        }
    }
    InputToken::new(context).into_any_element()
}
