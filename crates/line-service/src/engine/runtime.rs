//! [`Runtime`]: the parts of one logged-in session (rate limiter, key store, send queue,
//! media, history, picker, sync loop) and the supervisor that ends the session when LINE
//! does.

use std::sync::{Arc, Mutex, PoisonError, Weak};

use line_api::{ApiError, LineClient, LogoutReason};
use line_core::{AppError, AppEvent, KickReason, Mid};
use line_protocol::e2ee::KeyChain;
use line_protocol::identity::IdentityProfile;
use line_protocol::obs::HttpObsClient;
use line_protocol::obs::cdn::Cdn;
use line_protocol::transport::LegyTransport;
use tokio::sync::{broadcast, mpsc, oneshot, watch};
use tokio::task::{AbortHandle, JoinHandle};
use tracing::{error, warn};

use super::handler::EngineSyncHandler;
use super::{Engine, EngineConfig, Inner, Network};
use crate::e2ee::{KeyPipeline, KeyStore};
use crate::history::HistoryLoader;
use crate::limit::{Limited, RateLimiter};
use crate::media::MediaService;
use crate::picker::PickerService;
use crate::resync::Resyncer;
use crate::secret::AccountId;
use crate::send::SendQueue;
use crate::store::SqlStore;
use crate::sync::{LongPollSource, OperationDecoder, SentEchoes, SyncExit, SyncLoop};

/// The LINE client of the engine.
pub(crate) type Client = LineClient<Arc<LegyTransport>>;
/// The client behind the session's rate limiter.
pub(crate) type Api = Limited<Arc<Client>>;
pub(crate) type Media = MediaService<Api, HttpObsClient, SqlStore, HttpObsClient>;
pub(crate) type Keys = KeyStore<Api, SqlStore>;
pub(crate) type Pipeline = KeyPipeline<Api, SqlStore>;
pub(crate) type Queue = SendQueue<Api, SqlStore, Keys, Media>;
pub(crate) type Picker = PickerService<Api, HttpObsClient, SqlStore>;
pub(crate) type History = HistoryLoader<Api, SqlStore, Pipeline>;
type Sync = SyncLoop<LongPollSource<Api>, SqlStore, EngineSyncHandler, Api>;

/// Where the session's Letter Sealing keys come from.
pub(crate) enum ChainSource {
    /// Handed over by the login that just finished (`None`: no E2EE this session).
    Handed(Option<KeyChain>),
    /// The `e2ee-self` keyring item (a resumed session).
    Keyring,
}

/// How LINE ended a session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SessionEnd {
    Kicked(KickReason),
    UpgradeRequired,
}

/// The session end an error means: a logout other than our own (`NoSession`), or a
/// must-upgrade answer.
pub(crate) fn session_end(error: &ApiError) -> Option<SessionEnd> {
    match error {
        ApiError::LoggedOut { reason } if *reason != LogoutReason::NoSession => {
            Some(SessionEnd::Kicked(reason.kick_reason()))
        }
        ApiError::MustUpgrade => Some(SessionEnd::UpgradeRequired),
        _ => None,
    }
}

/// The LEGY transport for `profile` on `network`.
pub(crate) fn transport(
    profile: &IdentityProfile,
    network: &Network,
) -> Result<Arc<LegyTransport>, AppError> {
    let builder = LegyTransport::builder(profile.clone());
    let builder = match network {
        Network::Line => builder,
        Network::Custom { host, ca_pem } => builder
            .hosts([host.clone()])
            .trust_only(ca_pem.as_bytes().to_vec()),
    };
    builder.build().map(Arc::new).map_err(|err| {
        error!(error = %err, "building the LINE client failed");
        AppError::Internal("building the LINE client failed".into())
    })
}

/// An OBS / CDN client for `profile` on `network`.
fn http_client(profile: &IdentityProfile, network: &Network) -> Result<HttpObsClient, AppError> {
    let builder = HttpObsClient::builder(profile.clone());
    let builder = match network {
        Network::Line => builder,
        Network::Custom { host, ca_pem } => builder
            .host(host.clone())
            .trust_only(ca_pem.as_bytes().to_vec()),
    };
    builder.build().map_err(|err| {
        error!(error = %err, "building the LINE client failed");
        AppError::Internal("building the LINE client failed".into())
    })
}

/// The CDN URLs of `network`.
fn cdn(network: &Network) -> Cdn {
    match network {
        Network::Line => Cdn::default(),
        Network::Custom { host, .. } => Cdn::with_base(format!("https://{host}")),
    }
}

/// What a session runs on.
pub(crate) struct RuntimeParts<'a> {
    pub(crate) id: u64,
    pub(crate) me: Mid,
    pub(crate) client: Arc<Client>,
    pub(crate) profile: &'a IdentityProfile,
    pub(crate) chain: ChainSource,
    pub(crate) store: SqlStore,
    pub(crate) account: AccountId,
    pub(crate) config: &'a EngineConfig,
    pub(crate) events: broadcast::Sender<AppEvent>,
    pub(crate) engine: Weak<Inner>,
}

/// The tasks [`Runtime::launch`] starts.
pub(crate) struct Launch {
    sync: Sync,
    fatal: mpsc::UnboundedReceiver<ApiError>,
}

#[derive(Default)]
struct Tasks {
    sync: Option<JoinHandle<()>>,
    supervisor: Option<AbortHandle>,
}

/// One logged-in session.
pub(crate) struct Runtime {
    /// Tells this session apart from later ones (a late end of an old session is ignored).
    pub(crate) id: u64,
    pub(crate) me: Mid,
    pub(crate) client: Arc<Client>,
    pub(crate) api: Api,
    pub(crate) store: SqlStore,
    pub(crate) queue: Queue,
    pub(crate) media: Media,
    pub(crate) history: History,
    pub(crate) picker: Picker,
    fatal: mpsc::UnboundedSender<ApiError>,
    stop: watch::Sender<bool>,
    tasks: Mutex<Tasks>,
}

impl Runtime {
    /// Builds the session's parts and recovers the outbox; [`launch`](Self::launch) starts
    /// syncing.
    pub(crate) async fn start(parts: RuntimeParts<'_>) -> Result<(Arc<Runtime>, Launch), AppError> {
        let RuntimeParts {
            id,
            me,
            client,
            profile,
            chain,
            store,
            account,
            config,
            events,
            engine,
        } = parts;
        let limiter = RateLimiter::new();
        let api = Limited::new(client.clone(), limiter.clone());
        let keys = match chain {
            ChainSource::Handed(chain) => Keys::new(
                me.clone(),
                chain,
                api.clone(),
                store.clone(),
                events.clone(),
            ),
            ChainSource::Keyring => Keys::load(
                me.clone(),
                &account,
                &config.secrets,
                api.clone(),
                store.clone(),
                events.clone(),
            )
            .await
            .map_err(|err| {
                error!(error = %err, "loading the E2EE keys failed");
                AppError::Internal("loading the E2EE keys failed".into())
            })?,
        };
        let network = &config.network;
        let cdn = cdn(network);
        let echoes = SentEchoes::new();
        let media = MediaService::new(
            api.clone(),
            http_client(profile, network)?,
            http_client(profile, network)?,
            cdn.clone(),
            store.clone(),
            limiter.clone(),
            config.cache_dir.clone(),
        );
        let queue = SendQueue::new(
            me.clone(),
            api.clone(),
            store.clone(),
            keys.clone(),
            media.clone(),
            limiter.clone(),
            echoes.clone(),
            events.clone(),
        );
        if let Err(err) = queue.start().await {
            queue.shutdown().await;
            return Err(err);
        }
        let history = HistoryLoader::new(me.clone(), api.clone(), store.clone(), keys.pipeline());
        let (fatal, fatal_rx) = mpsc::unbounded_channel();
        let picker = PickerService::new(
            api.clone(),
            http_client(profile, network)?,
            cdn,
            store.clone(),
            limiter,
            events.clone(),
            fatal.clone(),
        );
        let handler = EngineSyncHandler {
            decoder: OperationDecoder::new(
                me.clone(),
                api.clone(),
                store.clone(),
                keys.pipeline(),
                echoes,
            ),
            resyncer: Resyncer::new(me.clone(), api.clone(), store.clone(), keys.pipeline()),
            store: store.clone(),
            picker: picker.clone(),
            engine,
            events,
        };
        let sync = SyncLoop::new(
            LongPollSource::new(api.clone()),
            store.clone(),
            handler,
            api.clone(),
        );
        let runtime = Arc::new(Runtime {
            id,
            me,
            client,
            api,
            store,
            queue,
            media,
            history,
            picker,
            fatal,
            stop: watch::Sender::new(false),
            tasks: Mutex::default(),
        });
        let launch = Launch {
            sync,
            fatal: fatal_rx,
        };
        Ok((runtime, launch))
    }

    /// Starts the sync loop and the supervisor. The first session end it sees (the sync
    /// loop stopping on a logout or must-upgrade, a refused proactive refresh, or a fatal
    /// error of a command or the picker) ends the session through `Engine::end_session`.
    pub(crate) fn launch(&self, launch: Launch, engine: Weak<Inner>) {
        let stop = self.stop.subscribe();
        let (exit_tx, exit_rx) = oneshot::channel();
        let sync = tokio::spawn(async move {
            // The supervisor may be gone (stopped); the exit then needs no handling.
            let _ = exit_tx.send(launch.sync.run(stop).await);
        });
        let supervisor = tokio::spawn(supervise(
            engine,
            self.id,
            self.client.clone(),
            exit_rx,
            launch.fatal,
        ));
        let mut tasks = self.tasks();
        tasks.sync = Some(sync);
        tasks.supervisor = Some(supervisor.abort_handle());
    }

    /// Reports `error` to the supervisor when it ends the session.
    pub(crate) fn observe(&self, error: &ApiError) {
        if session_end(error).is_some() {
            // The supervisor is gone only while the session is being stopped.
            let _ = self.fatal.send(error.clone());
        }
    }

    /// `result` as a command result; a session-ending error is reported first.
    pub(crate) fn check<T>(&self, result: Result<T, ApiError>) -> Result<T, AppError> {
        result.map_err(|error| {
            self.observe(&error);
            AppError::from(error)
        })
    }

    /// Stops the supervisor, the picker, the sync loop (awaited) and the send queue; the
    /// client keeps its session (logout still needs it).
    pub(crate) async fn halt(&self) {
        let (sync, supervisor) = {
            let mut tasks = self.tasks();
            (tasks.sync.take(), tasks.supervisor.take())
        };
        if let Some(supervisor) = supervisor {
            supervisor.abort();
        }
        self.picker.stop();
        self.stop.send_replace(true);
        if let Some(sync) = sync
            && let Err(err) = sync.await
        {
            warn!(error = %err, "the sync task failed");
        }
        self.queue.shutdown().await;
    }

    /// [`halt`](Self::halt), then clears the client's session.
    pub(crate) async fn stop(&self) {
        self.halt().await;
        self.client.end_session();
    }

    fn tasks(&self) -> std::sync::MutexGuard<'_, Tasks> {
        self.tasks.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

async fn supervise(
    engine: Weak<Inner>,
    id: u64,
    client: Arc<Client>,
    mut exit: oneshot::Receiver<SyncExit>,
    mut fatal: mpsc::UnboundedReceiver<ApiError>,
) {
    let refresh = client.run_proactive_refresh();
    tokio::pin!(refresh);
    let mut refreshing = true;
    let end = loop {
        tokio::select! {
            exit = &mut exit => {
                break match exit {
                    Ok(SyncExit::LoggedOut(reason)) if reason != LogoutReason::NoSession => {
                        Some(SessionEnd::Kicked(reason.kick_reason()))
                    }
                    Ok(SyncExit::MustUpgrade) => Some(SessionEnd::UpgradeRequired),
                    _ => None,
                };
            }
            error = &mut refresh, if refreshing => {
                refreshing = false;
                match session_end(&error) {
                    Some(end) => break Some(end),
                    None if error == (ApiError::LoggedOut { reason: LogoutReason::NoSession }) => {}
                    None => warn!(%error, "the proactive token refresh stopped"),
                }
            }
            Some(error) = fatal.recv() => {
                if let Some(end) = session_end(&error) {
                    break Some(end);
                }
            }
        }
    };
    if let (Some(end), Some(inner)) = (end, engine.upgrade()) {
        // Ending the session stops this runtime, so it runs outside the supervisor.
        tokio::spawn(async move { Engine { inner }.end_session(id, end).await });
    }
}
