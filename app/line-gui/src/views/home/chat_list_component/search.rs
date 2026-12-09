//! The sidebar search: chat names are filtered at once; after a short pause the daemon is asked
//! for messages (`Request::Search`). The results list matching chats, then matching messages.

use std::{ops::Range, time::Duration};

use chrono::Local;
use gpui::{
    AnyElement, Context, FontWeight, HighlightStyle, InteractiveElement as _, IntoElement,
    ParentElement as _, StatefulInteractiveElement as _, Styled as _, StyledText, Task, div,
    prelude::FluentBuilder as _, rgb_to_hsla,
};
use gpui_component::{h_flex, v_flex};
use line_core::{Redacted, SearchHit, SearchQuery};
use line_ipc::{Request, Response};
use tracing::{debug, warn};

use crate::system::ipc::Daemon;
use crate::{format, strings, theme::Tokens};

use super::ChatListView;
use super::filter::filter_chats;
use super::labels::{muted_line, section};

/// Pause after the last keystroke before the message search runs.
const SEARCH_DEBOUNCE: Duration = Duration::from_millis(300);

/// Message hits asked for per search.
const SEARCH_LIMIT: u16 = 50;

/// The message search for the current query.
pub enum MessageSearch {
    /// Nothing typed.
    Idle,
    /// Waiting for the pause or the daemon.
    Running,
    /// The daemon's hits, newest first.
    Done(Vec<SearchHit>),
    /// The daemon could not search.
    Failed,
}

impl ChatListView {
    pub(super) fn query_changed(&mut self, cx: &mut Context<Self>) {
        let query = self.search.read(cx).value().trim().to_owned();
        if query == self.query {
            return;
        }
        self.query = query.clone();
        if query.is_empty() {
            self.messages = MessageSearch::Idle;
            self.search_task = Task::ready(());
            cx.notify();
            return;
        }
        self.messages = MessageSearch::Running;
        self.search_task = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SEARCH_DEBOUNCE).await;
            let Ok(reply) = this.update(cx, |_, cx| {
                cx.global::<Daemon>().request(Request::Search(SearchQuery {
                    text: Redacted::new(query.clone()),
                    chat: None,
                    limit: SEARCH_LIMIT,
                }))
            }) else {
                return;
            };
            let reply = reply.await;
            let _ = this.update(cx, |this, cx| {
                if this.query != query {
                    return;
                }
                this.messages = match reply {
                    Ok(Response::SearchHits(hits)) => MessageSearch::Done(hits),
                    Ok(_) => {
                        warn!("the daemon answered a search with another kind");
                        MessageSearch::Failed
                    }
                    Err(error) => {
                        debug!("search failed: {error}");
                        MessageSearch::Failed
                    }
                };
                cx.notify();
            });
        });
        cx.notify();
    }

    fn hit_row(&self, ix: usize, hit: &SearchHit, t: &Tokens, cx: &Context<Self>) -> AnyElement {
        let store = self.store.read(cx);
        let entry = store.chats().iter().find(|entry| entry.chat == hit.chat);
        let chat_name = entry.map_or(strings::UNKNOWN_CHAT, |entry| entry.name.as_str());
        let snippet = hit.snippet.expose().clone();
        let highlights: Vec<_> = valid_ranges(&snippet, &hit.matches)
            .into_iter()
            .map(|range| {
                (
                    range,
                    HighlightStyle {
                        font_weight: Some(FontWeight::BOLD),
                        color: Some(rgb_to_hsla(t.accent_strong)),
                        ..HighlightStyle::default()
                    },
                )
            })
            .collect();
        let (chat, message, at) = (hit.chat.clone(), hit.message, hit.at);
        h_flex()
            .id(("search-hit", ix))
            .w_full()
            .gap_3()
            .px_3()
            .py_2()
            .cursor_pointer()
            .hover(|style| style.bg(t.surface_hover))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.store
                    .update(cx, |store, cx| store.reveal(chat.clone(), message, at, cx));
                window.focus(&this.focus, cx);
            }))
            .child(self.avatar(&hit.chat, chat_name, cx))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_0p5()
                    .child(
                        h_flex()
                            .gap_2()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(chat_name.to_owned()),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .text_xs()
                                    .text_color(t.text_muted)
                                    .child(format::time_label(at, Local::now())),
                            ),
                    )
                    .child(
                        div()
                            .text_sm()
                            .text_color(t.text_muted)
                            .line_clamp(2)
                            .child(StyledText::new(snippet).with_highlights(highlights)),
                    ),
            )
            .into_any_element()
    }

    /// The search results: matching chats, then matching messages.
    pub(super) fn results(&self, t: &Tokens, cx: &Context<Self>) -> AnyElement {
        let store = self.store.read(cx);
        let selected = store.selected().map(|entry| entry.chat.clone());
        let chats: Vec<AnyElement> = filter_chats(store.chats(), &self.query)
            .into_iter()
            .enumerate()
            .map(|(ix, chat_ix)| {
                let entry = &store.chats()[chat_ix];
                self.row(ix, entry, selected.as_ref() == Some(&entry.chat), t, cx)
            })
            .collect();
        let no_chats = chats.is_empty();
        let messages: AnyElement = match &self.messages {
            MessageSearch::Idle => div().into_any_element(),
            MessageSearch::Running => muted_line(strings::SEARCHING, t).into_any_element(),
            MessageSearch::Failed => muted_line(strings::SEARCH_FAILED, t).into_any_element(),
            MessageSearch::Done(hits) if hits.is_empty() => {
                muted_line(strings::NO_MESSAGE_HITS, t).into_any_element()
            }
            MessageSearch::Done(hits) => v_flex()
                .children(
                    hits.iter()
                        .enumerate()
                        .map(|(ix, hit)| self.hit_row(ix, hit, t, cx)),
                )
                .into_any_element(),
        };
        v_flex()
            .id("search-results")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .child(section(strings::SEARCH_CHATS, t))
            .when(no_chats, |this| {
                this.child(muted_line(strings::NO_CHAT_HITS, t))
            })
            .children(chats)
            .child(section(strings::SEARCH_MESSAGES, t))
            .child(messages)
            .into_any_element()
    }
}

/// `ranges` that are sorted, disjoint and on char boundaries of `text` (the daemon's byte
/// offsets are not trusted to be).
fn valid_ranges(text: &str, ranges: &[line_core::TextRange]) -> Vec<Range<usize>> {
    let mut valid: Vec<Range<usize>> = Vec::new();
    for range in ranges {
        let (start, end) = (range.start as usize, range.end as usize);
        let after_previous = valid.last().is_none_or(|last| last.end <= start);
        if start < end
            && end <= text.len()
            && text.is_char_boundary(start)
            && text.is_char_boundary(end)
            && after_previous
        {
            valid.push(start..end);
        }
    }
    valid
}

#[cfg(test)]
mod tests {
    use line_core::TextRange;

    use super::*;

    #[test]
    fn drops_search_ranges_it_cannot_draw() {
        let text = "あいう abc";
        let range = |start, end| TextRange { start, end };
        assert_eq!(
            valid_ranges(
                text,
                &[range(0, 3), range(1, 4), range(10, 13), range(10, 20)]
            ),
            [0..3, 10..13]
        );
    }
}
