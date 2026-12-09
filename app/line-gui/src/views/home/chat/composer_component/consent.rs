//! The plaintext question: asked once per chat while a send waits for the user's answer
//! (owner decision, line-api.md §4.4).

use gpui::{Context, Window};
use gpui_component::{WindowExt as _, notification::Notification};
use line_core::{ChatId, PlaintextConsent, SendState};
use line_ipc::Request;
use tracing::debug;

use crate::strings;
use crate::system::ipc::Daemon;

use super::ComposerView;

impl ComposerView {
    /// Puts the plaintext question once per chat while a send of the shown chat waits for
    /// it (owner decision 2026-12-03).
    pub(super) fn ask_consent(
        &mut self,
        chat: &ChatId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let waiting = self
            .store
            .read(cx)
            .outbox(chat)
            .any(|entry| entry.state == SendState::AwaitingConsent);
        if !waiting || !self.online() || !self.consent_asked.insert(chat.clone()) {
            return;
        }
        let view = cx.entity().downgrade();
        let chat = chat.clone();
        // Not while the store notifies observers: the dialog updates the window's root.
        window.defer(cx, move |window, cx| {
            window.open_alert_dialog(cx, move |alert, _, _| {
                let (granted, refused) = (view.clone(), view.clone());
                let (chat_granted, chat_refused) = (chat.clone(), chat.clone());
                alert
                    .confirm()
                    .keyboard(false)
                    .title(strings::CONSENT_TITLE)
                    .description(strings::CONSENT_BODY)
                    .ok_text(strings::CONSENT_SEND)
                    .cancel_text(strings::CONSENT_REFUSE)
                    .on_ok(move |_, window, cx| {
                        let _ = granted.update(cx, |this, cx| {
                            this.answer_consent(
                                chat_granted.clone(),
                                PlaintextConsent::Granted,
                                window,
                                cx,
                            )
                        });
                        true
                    })
                    .on_cancel(move |_, window, cx| {
                        let _ = refused.update(cx, |this, cx| {
                            this.answer_consent(
                                chat_refused.clone(),
                                PlaintextConsent::Refused,
                                window,
                                cx,
                            )
                        });
                        true
                    })
            });
        });
    }

    fn answer_consent(
        &mut self,
        chat: ChatId,
        consent: PlaintextConsent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let reply = cx.global::<Daemon>().request(Request::SetPlaintextConsent {
            chat: chat.clone(),
            consent,
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Err(error) = reply.await {
                debug!("SetPlaintextConsent failed: {error}");
                let _ = this.update_in(cx, |this, window, cx| {
                    // Ask again at the next store change.
                    this.consent_asked.remove(&chat);
                    window.push_notification(Notification::error(strings::CONSENT_FAILED), cx);
                });
            }
        })
        .detach();
    }
}
