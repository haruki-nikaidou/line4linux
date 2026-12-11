//! Media files in the daemon's cache, shared by every view (gpui-ce.md §5.2).
//!
//! The daemon downloads (and decrypts) media and answers `Request::FetchMedia` with a path
//! that never changes, so a path is asked for once. [`MediaFiles::fetch`] is cheap enough to
//! call while rendering: views ask for what they are about to show, and every answer notifies
//! the observers. A failed fetch is retried after a reconnect or on [`MediaFiles::retry`]; an
//! object gone from LINE's servers (`AppError::NotFound`, OBS answers 404 for expired objects,
//! line-protocol.md §7.6) is never asked for again. Everything is forgotten when the session
//! ends, because the paths belong to it.

use std::{collections::HashMap, path::Path, sync::Arc};

use gpui::{App, AppContext as _, Context, Entity, Global, Subscription, Task};
use line_core::{AppError, MediaRequest};
use line_ipc::{Request, RequestError, Response};
use tracing::{debug, warn};

use crate::system::ipc::Daemon;
use crate::system::store::{Connection, Store};

/// Where a media file is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fetch {
    /// Asked for; the answer is on its way.
    Pending,
    /// In the daemon's cache.
    Ready(Arc<Path>),
    /// The daemon could not get it.
    Failed,
    /// Gone from LINE's servers.
    Expired,
}

/// Why [`MediaFiles::load`] has no file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unavailable {
    /// The daemon could not get it, or is unreachable.
    Failed,
    /// Gone from LINE's servers.
    Expired,
}

/// The app-wide [`MediaFiles`].
struct GlobalMedia(Entity<MediaFiles>);

impl Global for GlobalMedia {}

/// Creates the app-wide [`MediaFiles`], which follows `store`'s connection and session.
pub fn init(store: &Entity<Store>, cx: &mut App) {
    let files = cx.new(|cx| MediaFiles::new(store, cx));
    cx.set_global(GlobalMedia(files));
}

/// The app-wide [`MediaFiles`].
pub fn files(cx: &App) -> Entity<MediaFiles> {
    cx.global::<GlobalMedia>().0.clone()
}

/// What the daemon answered about media files on this connection.
pub struct MediaFiles {
    entries: HashMap<MediaRequest, Fetch>,
    /// Connected and logged in: requests can be answered.
    online: bool,
    _store: Subscription,
}

impl MediaFiles {
    fn new(store: &Entity<Store>, cx: &mut Context<Self>) -> Self {
        let mut this = Self {
            entries: HashMap::new(),
            online: false,
            _store: cx.observe(store, |this, store, cx| this.store_changed(&store, cx)),
        };
        this.store_changed(store, cx);
        this
    }

    fn store_changed(&mut self, store: &Entity<Store>, cx: &mut Context<Self>) {
        let store = store.read(cx);
        let logged_in = store.logged_in();
        if store.daemon().is_some() && !logged_in {
            self.entries.clear();
        }
        let online = store.connection() == Connection::Online && logged_in;
        if online != self.online {
            self.online = online;
            if online {
                // A new connection or session: what failed is asked for again when shown.
                self.entries
                    .retain(|_, fetch| matches!(fetch, Fetch::Ready(_) | Fetch::Expired));
                cx.notify();
            }
        }
    }

    /// What is known about `request`, without asking.
    pub fn get(&self, request: &MediaRequest) -> Option<&Fetch> {
        self.entries.get(request)
    }

    /// The file of `request`, once it is in the cache.
    pub fn path(&self, request: &MediaRequest) -> Option<&Arc<Path>> {
        match self.entries.get(request) {
            Some(Fetch::Ready(path)) => Some(path),
            _ => None,
        }
    }

    /// What is known about `request`; asks the daemon unless it was asked already. Offline it
    /// stays [`Fetch::Pending`] until the connection is back.
    pub fn fetch(&mut self, request: &MediaRequest, cx: &mut Context<Self>) -> Fetch {
        if let Some(known) = self.entries.get(request) {
            return known.clone();
        }
        if self.online {
            self.entries.insert(request.clone(), Fetch::Pending);
            self.request(request.clone(), cx).detach();
        }
        Fetch::Pending
    }

    /// Forgets a failure of `request` and asks again.
    pub fn retry(&mut self, request: &MediaRequest, cx: &mut Context<Self>) {
        if self.entries.get(request) == Some(&Fetch::Failed) {
            self.entries.remove(request);
            self.fetch(request, cx);
            cx.notify();
        }
    }

    /// The file of `request` for an action (open, save, view): from the cache, or asked for
    /// now, also after a failure.
    pub fn load(
        &mut self,
        request: MediaRequest,
        cx: &mut Context<Self>,
    ) -> Task<Result<Arc<Path>, Unavailable>> {
        match self.entries.get(&request) {
            Some(Fetch::Ready(path)) => return Task::ready(Ok(path.clone())),
            Some(Fetch::Expired) => return Task::ready(Err(Unavailable::Expired)),
            _ if !self.online => return Task::ready(Err(Unavailable::Failed)),
            _ => {}
        }
        self.entries.insert(request.clone(), Fetch::Pending);
        cx.notify();
        self.request(request, cx)
    }

    /// Sends the request and records its answer.
    fn request(
        &mut self,
        request: MediaRequest,
        cx: &mut Context<Self>,
    ) -> Task<Result<Arc<Path>, Unavailable>> {
        let reply = cx
            .global::<Daemon>()
            .request(Request::FetchMedia(request.clone()));
        cx.spawn(async move |this, cx| {
            let (fetch, outcome) = match reply.await {
                Ok(Response::Media(file)) => {
                    let path: Arc<Path> = file.path.into();
                    (Some(Fetch::Ready(path.clone())), Ok(path))
                }
                Ok(_) => {
                    warn!("the daemon answered a media request with another kind");
                    (Some(Fetch::Failed), Err(Unavailable::Failed))
                }
                // Asked again once the connection is back.
                Err(RequestError::Disconnected) => (None, Err(Unavailable::Failed)),
                Err(RequestError::Daemon(AppError::NotFound)) => {
                    (Some(Fetch::Expired), Err(Unavailable::Expired))
                }
                Err(error) => {
                    debug!("media request failed: {error}");
                    (Some(Fetch::Failed), Err(Unavailable::Failed))
                }
            };
            let _ = this.update(cx, |this, cx| {
                // Forgotten meanwhile: the session ended.
                if this.entries.get(&request) != Some(&Fetch::Pending) {
                    return;
                }
                match fetch {
                    Some(fetch) => this.entries.insert(request, fetch),
                    None => this.entries.remove(&request),
                };
                cx.notify();
            });
            outcome
        })
    }
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;
    use line_core::{
        DaemonState, MediaFile, MediaSource, MediaVariant, Mid, Profile, SessionState, Snapshot,
    };

    use super::*;
    use crate::system::store::StoreEvent;

    fn picture(n: u8) -> MediaRequest {
        MediaRequest {
            source: MediaSource::Picture(Mid::parse(&format!("u{n:032x}")).unwrap()),
            variant: MediaVariant::Thumbnail,
        }
    }

    fn logged_in() -> Snapshot {
        Snapshot {
            state: DaemonState {
                session: SessionState::LoggedIn {
                    me: Profile {
                        mid: Mid::parse(&format!("u{:032x}", 9)).unwrap(),
                        display_name: "自分".into(),
                        status_message: None,
                        picture_path: None,
                        region_code: None,
                    },
                },
                ..DaemonState::default()
            },
            ..Snapshot::default()
        }
    }

    /// Each file is asked for once; an expired one is never asked for again, a failed one is
    /// asked for again after a reconnect, and a logout forgets every path.
    #[gpui::test]
    fn asks_once_and_remembers_the_answer(cx: &mut TestAppContext) {
        let (daemon, mut requests) = Daemon::fake();
        cx.update(|cx| cx.set_global(daemon));
        let store = cx.new(|_| Store::default());
        cx.update(|cx| init(&store, cx));
        let files = cx.update(|cx| files(cx));
        let online = |cx: &mut TestAppContext, connection| {
            store.update(cx, |store, cx| {
                store.apply_batch(
                    [
                        StoreEvent::Connection(connection),
                        StoreEvent::Snapshot(Box::new(logged_in())),
                    ],
                    cx,
                )
            })
        };
        online(cx, Connection::Online);

        for _ in 0..3 {
            for n in 1..=3 {
                files.update(cx, |files, cx| files.fetch(&picture(n), cx));
            }
        }
        let mut answers = Vec::new();
        for n in 1..=3 {
            let (request, reply) = requests.try_recv().unwrap().into_parts();
            assert_eq!(request, Request::FetchMedia(picture(n)));
            answers.push(reply);
        }
        let mut answers = answers.into_iter();
        let path = std::path::PathBuf::from("/cache/one.png");
        let _ = answers
            .next()
            .unwrap()
            .send(Ok(Response::Media(MediaFile { path: path.clone() })));
        let _ = answers
            .next()
            .unwrap()
            .send(Err(RequestError::Daemon(AppError::NotFound)));
        let _ = answers
            .next()
            .unwrap()
            .send(Err(RequestError::Daemon(AppError::Network)));
        cx.run_until_parked();
        files.read_with(cx, |files, _| {
            assert_eq!(files.get(&picture(1)), Some(&Fetch::Ready(path.into())));
            assert_eq!(files.get(&picture(2)), Some(&Fetch::Expired));
            assert_eq!(files.get(&picture(3)), Some(&Fetch::Failed));
        });
        for n in 1..=3 {
            files.update(cx, |files, cx| files.fetch(&picture(n), cx));
        }
        assert!(requests.try_recv().is_err(), "nothing is asked twice");

        online(cx, Connection::Reconnecting);
        online(cx, Connection::Online);
        for n in 1..=3 {
            files.update(cx, |files, cx| files.fetch(&picture(n), cx));
        }
        let (request, _) = requests.try_recv().unwrap().into_parts();
        assert_eq!(request, Request::FetchMedia(picture(3)), "only the failure");
        assert!(requests.try_recv().is_err());

        store.update(cx, |store, cx| {
            store.apply_batch([StoreEvent::Snapshot(Box::default())], cx)
        });
        files.read_with(cx, |files, _| assert_eq!(files.get(&picture(1)), None));
    }
}
