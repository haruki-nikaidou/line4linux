//! [`SecretStore`] on the Secret Service D-Bus API through oo7 (`linux-platform.md` §3.4).

use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use futures::StreamExt as _;
use line_core::KeyringState;
use oo7::dbus::{Collection, Error as DbusError, Service, ServiceError};
use zbus::message::Type;
use zbus::{MatchRule, MessageStream};

use super::{
    AccountId, Secret, SecretError, SecretKind, SecretStore, attributes, kind_attributes, label,
};

/// The Secret Service's well-known bus name.
const SECRETS_BUS_NAME: &str = "org.freedesktop.secrets";
/// Timeout of D-Bus method calls (prompts wait for a signal, not a method reply).
const METHOD_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Debug)]
enum Bus {
    Session,
    Address(String),
}

/// A session with the provider.
#[derive(Clone)]
struct Connected {
    connection: zbus::Connection,
    service: Arc<Service>,
}

struct Inner {
    bus: Bus,
    connected: tokio::sync::Mutex<Option<Connected>>,
    /// Items read or written so far (§3.7: keep them for the session).
    cache: Mutex<HashMap<(AccountId, SecretKind), Secret>>,
    names: Mutex<HashMap<AccountId, String>>,
}

/// The Secret Service store: items in the provider's default collection, with the attribute
/// schema of [`attributes`] and the label of [`label`], payloads as `text/plain`.
///
/// - **No provider** (`org.freedesktop.secrets` is neither owned nor activatable, so calls
///   fail with `ServiceUnknown`, or there is no session bus): every operation fails with
///   [`SecretError::NoProvider`] and [`state`](SecretStore::state) is `NoSecretService`.
///   There is no file fallback (owner decision, §3.8).
/// - **Locked**: item operations check the default collection first and fail with
///   [`SecretError::Locked`] instead of letting the provider prompt; a missing default
///   collection counts as locked. [`unlock`](SecretStore::unlock) triggers the provider's
///   prompt from the daemon's own connection (§3.7) and creates the default collection if
///   there is none. [`wait_unlocked`](SecretStore::wait_unlocked) re-checks on every signal
///   of the provider (`PropertiesChanged` of the collection, `CollectionChanged`, …) and on
///   provider changes.
/// - **Memory**: an item read or written is kept in zeroizing memory and later `get`s answer
///   from there; `delete` (logout) forgets it.
///
/// The connection is opened on first use. After a failure other than a locked collection or
/// a dismissed prompt it is dropped, so the next call reconnects (the provider may have
/// restarted or appeared). Clones share the connection and the memory.
#[derive(Clone)]
pub struct KeyringSecretStore {
    inner: Arc<Inner>,
}

impl fmt::Debug for KeyringSecretStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("KeyringSecretStore")
            .field("bus", &self.inner.bus)
            .finish_non_exhaustive()
    }
}

impl Default for KeyringSecretStore {
    fn default() -> Self {
        KeyringSecretStore::new()
    }
}

impl KeyringSecretStore {
    /// A store on the session bus (`DBUS_SESSION_BUS_ADDRESS`).
    pub fn new() -> Self {
        Self::with_bus(Bus::Session)
    }

    /// A store on the bus at `address` (a D-Bus address such as `unix:path=…`), e.g. a
    /// private test bus.
    pub fn with_address(address: impl Into<String>) -> Self {
        Self::with_bus(Bus::Address(address.into()))
    }

    fn with_bus(bus: Bus) -> Self {
        KeyringSecretStore {
            inner: Arc::new(Inner {
                bus,
                connected: tokio::sync::Mutex::new(None),
                cache: Mutex::default(),
                names: Mutex::default(),
            }),
        }
    }

    async fn connect(&self) -> Result<Connected, SecretError> {
        let mut slot = self.inner.connected.lock().await;
        if let Some(connected) = slot.as_ref() {
            return Ok(connected.clone());
        }
        let builder = match &self.inner.bus {
            Bus::Session => zbus::connection::Builder::session(),
            Bus::Address(address) => zbus::connection::Builder::address(address.as_str()),
        };
        let connection = builder
            .method_timeout(METHOD_TIMEOUT)
            .build()
            .await
            .map_err(|err| {
                tracing::debug!(error = %err, "no session bus for the Secret Service");
                SecretError::NoProvider
            })?;
        let service = Service::new_with_connection(&connection)
            .await
            .map_err(map_error)?;
        let connected = Connected {
            connection,
            service: Arc::new(service),
        };
        *slot = Some(connected.clone());
        Ok(connected)
    }

    /// Runs `op` with a connection, dropping the connection when `op` fails for another
    /// reason than a locked collection or a dismissed prompt.
    async fn with_service<T, Op, Fut>(&self, op: Op) -> Result<T, SecretError>
    where
        Op: FnOnce(Connected) -> Fut,
        Fut: Future<Output = Result<T, SecretError>>,
    {
        let result = op(self.connect().await?).await;
        if let Err(SecretError::NoProvider | SecretError::Backend(_)) = &result {
            *self.inner.connected.lock().await = None;
        }
        result
    }

    fn cache(&self) -> MutexGuard<'_, HashMap<(AccountId, SecretKind), Secret>> {
        self.inner
            .cache
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn names(&self) -> MutexGuard<'_, HashMap<AccountId, String>> {
        self.inner
            .names
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn label(&self, account: &AccountId, kind: SecretKind) -> String {
        match self.names().get(account) {
            Some(name) => label(name, kind),
            None => label(&account.to_string(), kind),
        }
    }
}

/// The default collection, or [`SecretError::Locked`] when it is locked or missing.
async fn unlocked_collection(connected: &Connected) -> Result<Collection, SecretError> {
    let collection = connected
        .service
        .with_alias(Service::DEFAULT_COLLECTION)
        .await
        .map_err(map_error)?
        .ok_or(SecretError::Locked)?;
    if collection.is_locked().await.map_err(map_error)? {
        return Err(SecretError::Locked);
    }
    Ok(collection)
}

/// Whether the default collection exists and is unlocked.
async fn is_unlocked(connected: &Connected) -> Result<bool, SecretError> {
    match unlocked_collection(connected).await {
        Ok(_) => Ok(true),
        Err(SecretError::Locked) => Ok(false),
        Err(err) => Err(err),
    }
}

fn map_error(err: DbusError) -> SecretError {
    match &err {
        DbusError::Dismissed => SecretError::Dismissed,
        DbusError::Service(ServiceError::IsLocked(_)) => SecretError::Locked,
        DbusError::ZBus(err) | DbusError::Service(ServiceError::ZBus(err)) if no_provider(err) => {
            SecretError::NoProvider
        }
        other => SecretError::Backend(other.to_string()),
    }
}

/// `ServiceUnknown` / `NameHasNoOwner`: nobody owns or activates `org.freedesktop.secrets`.
fn no_provider(err: &zbus::Error) -> bool {
    match err {
        zbus::Error::FDO(err) => match &**err {
            zbus::fdo::Error::ServiceUnknown(_) | zbus::fdo::Error::NameHasNoOwner(_) => true,
            zbus::fdo::Error::ZBus(err) => no_provider(err),
            _ => false,
        },
        _ => false,
    }
}

fn zbus_error(err: zbus::Error) -> SecretError {
    if no_provider(&err) {
        SecretError::NoProvider
    } else {
        SecretError::Backend(err.to_string())
    }
}

impl SecretStore for KeyringSecretStore {
    async fn state(&self) -> KeyringState {
        let unlocked = self
            .with_service(|connected| async move { is_unlocked(&connected).await })
            .await;
        match unlocked {
            Ok(true) => KeyringState::Ready,
            Ok(false) | Err(SecretError::Locked | SecretError::Dismissed) => {
                KeyringState::NeedsUnlock
            }
            Err(SecretError::NoProvider) => KeyringState::NoSecretService,
            Err(SecretError::Backend(err)) => {
                tracing::warn!(error = %err, "the Secret Service provider failed");
                KeyringState::NoSecretService
            }
        }
    }

    async fn unlock(&self) -> Result<(), SecretError> {
        self.with_service(|connected| async move {
            let collection = connected
                .service
                .default_collection()
                .await
                .map_err(map_error)?;
            if collection.is_locked().await.map_err(map_error)? {
                collection.unlock(None).await.map_err(map_error)?;
            }
            Ok(())
        })
        .await
    }

    async fn wait_unlocked(&self) -> Result<(), SecretError> {
        self.with_service(|connected| async move {
            // Subscribe before checking, so an unlock in between is not missed.
            let provider = MatchRule::builder()
                .msg_type(Type::Signal)
                .sender(SECRETS_BUS_NAME)
                .build()
                .map_err(zbus_error)?;
            let owner = MatchRule::builder()
                .msg_type(Type::Signal)
                .sender("org.freedesktop.DBus")
                .interface("org.freedesktop.DBus")
                .member("NameOwnerChanged")
                .arg(0, SECRETS_BUS_NAME)
                .build()
                .map_err(zbus_error)?;
            let mut provider = MessageStream::for_match_rule(provider, &connected.connection, None)
                .await
                .map_err(zbus_error)?;
            let mut owner = MessageStream::for_match_rule(owner, &connected.connection, None)
                .await
                .map_err(zbus_error)?;
            while !is_unlocked(&connected).await? {
                let next = tokio::select! {
                    next = provider.next() => next,
                    next = owner.next() => next,
                };
                if next.is_none() {
                    return Err(SecretError::NoProvider);
                }
            }
            Ok(())
        })
        .await
    }

    async fn get(
        &self,
        account: &AccountId,
        kind: SecretKind,
    ) -> Result<Option<Secret>, SecretError> {
        if let Some(secret) = self.cache().get(&(*account, kind)) {
            return Ok(Some(secret.clone()));
        }
        let secret = self
            .with_service(|connected| async move {
                let collection = unlocked_collection(&connected).await?;
                let items = collection
                    .search_items(&attributes(account, kind))
                    .await
                    .map_err(map_error)?;
                let Some(item) = items.first() else {
                    return Ok(None);
                };
                let secret = item.secret().await.map_err(map_error)?;
                Ok(Some(Secret::new(secret.as_bytes().to_vec())))
            })
            .await?;
        if let Some(secret) = &secret {
            self.cache().insert((*account, kind), secret.clone());
        }
        Ok(secret)
    }

    async fn put(
        &self,
        account: &AccountId,
        kind: SecretKind,
        secret: Secret,
    ) -> Result<(), SecretError> {
        let text = std::str::from_utf8(secret.expose())
            .map_err(|_| SecretError::Backend("secret payloads must be UTF-8".into()))?;
        let label = self.label(account, kind);
        self.with_service(|connected| async move {
            let collection = unlocked_collection(&connected).await?;
            collection
                .create_item(
                    &label,
                    &attributes(account, kind),
                    oo7::Secret::text(text),
                    true,
                    None,
                )
                .await
                .map_err(map_error)?;
            Ok(())
        })
        .await?;
        self.cache().insert((*account, kind), secret);
        Ok(())
    }

    async fn delete(&self, account: &AccountId, kind: SecretKind) -> Result<(), SecretError> {
        self.cache().remove(&(*account, kind));
        self.with_service(|connected| async move {
            let collection = unlocked_collection(&connected).await?;
            let items = collection
                .search_items(&attributes(account, kind))
                .await
                .map_err(map_error)?;
            for item in items {
                item.delete(None).await.map_err(map_error)?;
            }
            Ok(())
        })
        .await
    }

    async fn accounts(&self, kind: SecretKind) -> Result<Vec<AccountId>, SecretError> {
        self.with_service(|connected| async move {
            let collection = unlocked_collection(&connected).await?;
            let items = collection
                .search_items(&kind_attributes(kind))
                .await
                .map_err(map_error)?;
            let mut accounts = Vec::with_capacity(items.len());
            for item in items {
                let attributes = item.attributes().await.map_err(map_error)?;
                // Items with a malformed `account` were not written by this client.
                if let Some(uuid) = attributes.get("account").and_then(|a| a.parse().ok()) {
                    accounts.push(AccountId::from_uuid(uuid));
                }
            }
            accounts.sort_unstable();
            accounts.dedup();
            Ok(accounts)
        })
        .await
    }

    async fn set_display_name(
        &self,
        account: &AccountId,
        display_name: &str,
    ) -> Result<(), SecretError> {
        self.names().insert(*account, display_name.to_owned());
        self.with_service(|connected| async move {
            let collection = unlocked_collection(&connected).await?;
            for kind in SecretKind::ALL {
                let items = collection
                    .search_items(&attributes(account, kind))
                    .await
                    .map_err(map_error)?;
                for item in items {
                    item.set_label(&label(display_name, kind))
                        .await
                        .map_err(map_error)?;
                }
            }
            Ok(())
        })
        .await
    }
}
