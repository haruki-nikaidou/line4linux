//! Serves any `line_service::Backend` over `line-ipc`: [`BackendHandler`] maps every
//! [`Request`] to the Backend method of the same name, and [`forward_events`] republishes
//! the Backend's [`AppEvent`](line_core::AppEvent)s as [`Event::App`].
//!
//! Contract: `docs/src/architecture/README.md` (process model), `ipc.md`, `service.md`.

use std::sync::Arc;

use line_core::{AppError, AppEvent, Snapshot};
use line_ipc::{Event, EventPublisher, Handler, Request, Response};
use line_service::Backend;
use tokio::sync::broadcast;
use tokio::sync::broadcast::error::RecvError;

use crate::gui::Gui;

/// A [`Handler`] that answers requests with a [`Backend`].
///
/// `ActivateGui` and `SetFocus` are the daemon's own requests and never reach the Backend:
/// [`Gui`] raises the GUI with [`Event::Activate`] and remembers the focused chat.
#[derive(Debug)]
pub struct BackendHandler<B> {
    backend: B,
    gui: Arc<Gui>,
}

impl<B: Backend> BackendHandler<B> {
    /// Serves `backend`; `gui` reaches the clients of the IPC server.
    pub fn new(backend: B, gui: Arc<Gui>) -> Self {
        BackendHandler { backend, gui }
    }

    /// The served backend.
    pub fn backend(&self) -> &B {
        &self.backend
    }
}

impl<B: Backend> Handler for BackendHandler<B> {
    async fn snapshot(&self) -> Snapshot {
        self.backend.snapshot().await
    }

    async fn handle(&self, request: Request) -> Result<Response, AppError> {
        let backend = &self.backend;
        Ok(match request {
            Request::ListChats => Response::Chats(backend.list_chats().await?),
            Request::GetChat { chat } => Response::Chat(backend.get_chat(chat).await?),
            Request::GetContacts { mids } => Response::Contacts(backend.get_contacts(mids).await?),
            Request::LoadHistory(request) => {
                Response::History(backend.load_history(request).await?)
            }
            Request::Send(outgoing) => done(backend.send(outgoing).await)?,
            Request::RetrySend { client_msg_id } => done(backend.retry_send(client_msg_id).await)?,
            Request::DiscardSend { client_msg_id } => {
                done(backend.discard_send(client_msg_id).await)?
            }
            Request::MarkRead { chat, up_to } => done(backend.mark_read(chat, up_to).await)?,
            Request::React { message, reaction } => done(backend.react(message, reaction).await)?,
            Request::Unreact { message } => done(backend.unreact(message).await)?,
            Request::Unsend { message } => done(backend.unsend(message).await)?,
            Request::FetchMedia(request) => Response::Media(backend.fetch_media(request).await?),
            Request::Search(query) => Response::SearchHits(backend.search(query).await?),
            Request::StartLogin => done(backend.start_login().await)?,
            Request::CancelLogin => done(backend.cancel_login().await)?,
            Request::Logout => done(backend.logout().await)?,
            Request::UnlockKeyring => done(backend.unlock_keyring().await)?,
            Request::GetSettings => Response::Settings(backend.settings().await?),
            Request::SetSettings(settings) => done(backend.set_settings(settings).await)?,
            Request::SetPlaintextConsent { chat, consent } => {
                done(backend.set_plaintext_consent(chat, consent).await)?
            }
            Request::GetPicker => Response::Picker(backend.picker().await?),
            Request::ActivateGui { token, chat } => {
                self.gui
                    .activate(token, chat)
                    .map_err(|error| AppError::Internal(error.to_string()))?;
                Response::Done
            }
            Request::SetFocus { chat } => {
                self.gui.set_focus(chat);
                Response::Done
            }
        })
    }
}

fn done(result: Result<(), AppError>) -> Result<Response, AppError> {
    result.map(|()| Response::Done)
}

/// Republishes the Backend's events (`events`, from [`Backend::subscribe`]) to every IPC
/// client until the Backend closes its event channel.
///
/// Take `events` before the server accepts its first connection, so nothing published in
/// between is lost. Two cases end in [`EventPublisher::resync_all`] (every client gets
/// [`Event::ResyncRequired`] and a fresh snapshot from [`Handler::snapshot`]):
///
/// - after an [`AppEvent::Session`]: a login or logout replaces the chat list and outbox
///   wholesale, which the Backend does not spell out as individual events;
/// - when this task falls behind the Backend's channel and events were dropped.
pub async fn forward_events(mut events: broadcast::Receiver<AppEvent>, publisher: &EventPublisher) {
    loop {
        match events.recv().await {
            Ok(event) => {
                let session_changed = matches!(event, AppEvent::Session(_));
                if let Err(error) = publisher.publish(Event::App(event)) {
                    tracing::error!(%error, "dropping an event that cannot be encoded");
                }
                if session_changed {
                    tracing::debug!("session changed; resyncing clients");
                    publisher.resync_all();
                }
            }
            Err(RecvError::Lagged(missed)) => {
                tracing::warn!(
                    missed,
                    "fell behind the backend's events; resyncing clients"
                );
                publisher.resync_all();
            }
            Err(RecvError::Closed) => {
                tracing::debug!("the backend closed its event channel");
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use line_core::{DaemonState, SessionState, Settings};
    use line_ipc::fake::{FnHandler, connect_in_memory};
    use line_ipc::{Connection, EventFrame, Server};

    use super::*;

    async fn next_event(connection: &mut Connection) -> EventFrame {
        tokio::time::timeout(Duration::from_secs(10), connection.events.recv())
            .await
            .expect("no event in time")
            .expect("connection closed")
    }

    #[tokio::test]
    async fn a_session_change_resyncs_every_client() {
        let publisher = EventPublisher::default();
        let handler = Arc::new(FnHandler::new(Snapshot::default(), |_| Ok(Response::Done)));
        let server = Server::new(Arc::clone(&handler), publisher.clone(), "test");
        let (mut connection, _task) = connect_in_memory(&server, "test").await.unwrap();
        assert_eq!(
            next_event(&mut connection).await.event,
            Event::Snapshot(Box::default())
        );

        let (backend, events) = broadcast::channel(16);
        let forwarder = tokio::spawn({
            let publisher = publisher.clone();
            async move { forward_events(events, &publisher).await }
        });
        // What the Backend's state looks like once the session changed.
        let fresh = Snapshot {
            state: DaemonState {
                session: SessionState::LoggingIn,
                ..DaemonState::default()
            },
            ..Snapshot::default()
        };
        handler.set_snapshot(fresh.clone());
        backend
            .send(AppEvent::Settings(Settings::default()))
            .unwrap();
        backend
            .send(AppEvent::Session(SessionState::LoggingIn))
            .unwrap();

        let expected = [
            (1, Event::App(AppEvent::Settings(Settings::default()))),
            (2, Event::App(AppEvent::Session(SessionState::LoggingIn))),
            (2, Event::ResyncRequired),
            (2, Event::Snapshot(Box::new(fresh))),
        ];
        for (seq, event) in expected {
            assert_eq!(next_event(&mut connection).await, EventFrame { seq, event });
        }

        drop(backend);
        forwarder.await.unwrap();
    }
}
