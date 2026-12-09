//! Mentions in groups and rooms: typing `@` lists the members (asked for with `GetChat`), and
//! the choice becomes an atomic `@name` token.

use std::ops::Range;

use gpui::{
    AnyElement, App, Context, InteractiveElement as _, IntoElement as _, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder as _,
};
use gpui_component::{h_flex, v_flex};
use line_core::{ChatId, ChatKind, MentionTarget, Mid};
use line_ipc::{Request, RequestError, Response};
use tracing::{debug, warn};

use crate::system::ipc::Daemon;
use crate::{strings, theme::Tokens};

use super::ComposerView;
use super::draft::{self, Candidate};

/// Mention candidates listed at once.
const MENTION_LIMIT: usize = 8;

/// The open mention list.
pub struct MentionPick {
    /// `@query` in the text (bytes).
    pub range: Range<usize>,
    /// The text after the `@`.
    pub query: String,
    /// Highlighted row.
    pub selected: usize,
}

impl ComposerView {
    pub(super) fn update_mention(&mut self, cx: &mut Context<Self>) {
        let group = self
            .chat
            .as_ref()
            .is_some_and(|chat| chat.kind() != ChatKind::Peer);
        let input = self.input.read(cx);
        let text = input.value();
        let range = group
            .then(|| draft::mention_query(&text, input.cursor(), input.tokens()))
            .flatten();
        self.mention = range.map(|range| {
            let selected = self
                .mention
                .as_ref()
                .filter(|m| m.range.start == range.start)
                .map_or(0, |m| m.selected);
            MentionPick {
                query: text[range.start + 1..range.end].to_owned(),
                range,
                selected,
            }
        });
    }

    /// Everyone this chat can mention, by name: everyone at once first, then members.
    fn people(&self, cx: &App) -> Vec<Candidate> {
        let store = self.store.read(cx);
        let (Some(chat), Some(entry)) = (self.chat.as_ref(), store.selected()) else {
            return Vec::new();
        };
        let me = store.me();
        let mut mids: Vec<&Mid> = self
            .members
            .get(chat)
            .map(|members| members.iter().collect())
            .unwrap_or_default();
        // Rooms and members not loaded yet: whoever wrote in the loaded history.
        if let Some(timeline) = store.timeline(chat) {
            for message in timeline.messages() {
                if !mids.contains(&&message.from) {
                    mids.push(&message.from);
                }
            }
        }
        let mut people: Vec<Candidate> = mids
            .into_iter()
            .filter(|mid| Some(*mid) != me)
            .filter_map(|mid| {
                Some(Candidate {
                    target: MentionTarget::User(mid.clone()),
                    name: store.name_of(mid, entry)?.to_owned(),
                })
            })
            .collect();
        people.sort_by(|a, b| a.name.cmp(&b.name));
        people.insert(
            0,
            Candidate {
                target: MentionTarget::All,
                name: strings::MENTION_ALL.to_owned(),
            },
        );
        people
    }

    /// The listed candidates while the mention list is open and has any.
    pub(super) fn mention_candidates(&self, cx: &App) -> Option<Vec<Candidate>> {
        let mention = self.mention.as_ref()?;
        let people = self.people(cx);
        let shown: Vec<Candidate> =
            draft::filter_candidates(&people, &mention.query, MENTION_LIMIT)
                .into_iter()
                .cloned()
                .collect();
        (!shown.is_empty()).then_some(shown)
    }

    /// Replaces the `@query` with the highlighted candidate's token and a space.
    pub(super) fn accept_mention(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(candidates) = self.mention_candidates(cx) else {
            return;
        };
        let Some(mention) = self.mention.take() else {
            return;
        };
        let Some(token) = candidates
            .get(mention.selected)
            .and_then(|c| draft::mention_token(&c.target, &c.name))
        else {
            return;
        };
        self.input.update(cx, |input, cx| {
            match input.replace_range_with_token(mention.range, token, window, cx) {
                Ok(()) => input.insert(" ", window, cx),
                Err(error) => debug!("mention not inserted: {error}"),
            }
            input.focus(window, cx);
        });
        self.seen = self.input.read(cx).content();
        cx.notify();
    }

    /// Asks for the members of a group or room once per connection, and for the contacts
    /// of members the store cannot name.
    pub(super) fn request_members(&mut self, chat: &ChatId, cx: &mut Context<Self>) {
        if chat.kind() == ChatKind::Peer
            || !self.online()
            || !self.members_requested.insert(chat.clone())
        {
            return;
        }
        let daemon = cx.global::<Daemon>().clone();
        let chat = chat.clone();
        cx.spawn(async move |this, cx| {
            let members: Vec<Mid> = match daemon
                .request(Request::GetChat { chat: chat.clone() })
                .await
            {
                Ok(Response::Chat(Some(found))) => found
                    .group
                    .map(|group| group.members.into_keys().collect())
                    .unwrap_or_default(),
                Ok(_) => Vec::new(),
                Err(error) => {
                    debug!("GetChat failed: {error}");
                    if matches!(error, RequestError::Disconnected) {
                        let _ = this.update(cx, |this, _| this.members_requested.remove(&chat));
                    }
                    return;
                }
            };
            let Ok(unknown) = this.update(cx, |this, cx| {
                let store = this.store.read(cx);
                let unknown: Vec<Mid> = members
                    .iter()
                    .filter(|mid| store.contact(mid).is_none() && store.me() != Some(*mid))
                    .cloned()
                    .collect();
                this.members.insert(chat.clone(), members);
                cx.notify();
                unknown
            }) else {
                return;
            };
            if unknown.is_empty() {
                return;
            }
            match daemon.request(Request::GetContacts { mids: unknown }).await {
                Ok(Response::Contacts(contacts)) => {
                    let _ = this.update(cx, |this, cx| {
                        this.store
                            .update(cx, |store, cx| store.apply_contacts(contacts, cx));
                    });
                }
                Ok(_) => warn!("the daemon answered a contacts request with another kind"),
                Err(error) => debug!("contacts request failed: {error}"),
            }
        })
        .detach();
    }

    pub(super) fn mention_list(&self, t: &Tokens, cx: &mut Context<Self>) -> Option<AnyElement> {
        let candidates = self.mention_candidates(cx)?;
        let selected = self.mention.as_ref().map_or(0, |m| m.selected);
        Some(
            v_flex()
                .py_1()
                .rounded_lg()
                .border_1()
                .border_color(t.border)
                .bg(t.surface_raised)
                .children(candidates.into_iter().enumerate().map(|(ix, candidate)| {
                    let label = match &candidate.target {
                        MentionTarget::All => {
                            format!("{} ({})", candidate.name, draft::MENTION_ALL_TEXT)
                        }
                        MentionTarget::User(_) => candidate.name,
                    };
                    h_flex()
                        .id(("mention", ix))
                        .px_3()
                        .py_1()
                        .gap_2()
                        .text_sm()
                        .cursor_pointer()
                        .when(ix == selected, |this| this.bg(t.surface_hover))
                        .hover(|style| style.bg(t.surface_hover))
                        .child(div().text_color(t.text_muted).child("@"))
                        .child(div().truncate().child(label))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if let Some(mention) = &mut this.mention {
                                mention.selected = ix;
                            }
                            this.accept_mention(window, cx);
                        }))
                }))
                .into_any_element(),
        )
    }
}
