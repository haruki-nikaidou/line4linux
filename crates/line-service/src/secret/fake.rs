//! In-memory [`SecretStore`] for tests and the demo backend.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use line_core::KeyringState;
use tokio::sync::watch;

use super::{AccountId, Secret, SecretError, SecretKind, SecretStore};

#[derive(Debug, Default)]
struct Inner {
    dismiss_unlock: bool,
    items: BTreeMap<(AccountId, SecretKind), Secret>,
    names: BTreeMap<AccountId, String>,
}

/// An in-memory keyring whose availability tests can script.
///
/// It follows every [`SecretStore`] invariant: item operations fail with
/// [`SecretError::NoProvider`] in `NoSecretService` and with [`SecretError::Locked`] in
/// `NeedsUnlock`; [`unlock`](SecretStore::unlock) moves `NeedsUnlock` to `Ready` unless
/// [`dismiss_unlock`](FakeSecretStore::dismiss_unlock) is set, and
/// [`wait_unlocked`](SecretStore::wait_unlocked) resolves on every move to `Ready`. It keeps
/// no in-memory copies beyond the keyring itself, so a locked keyring refuses every `get`.
/// Clones share the same keyring. Items survive [`set_state`](FakeSecretStore::set_state)
/// changes, as a real collection survives locking.
#[derive(Debug, Clone)]
pub struct FakeSecretStore {
    inner: Arc<Mutex<Inner>>,
    state: Arc<watch::Sender<KeyringState>>,
}

impl Default for FakeSecretStore {
    fn default() -> Self {
        FakeSecretStore::new(KeyringState::default())
    }
}

impl FakeSecretStore {
    /// An empty keyring in `state`.
    pub fn new(state: KeyringState) -> Self {
        FakeSecretStore {
            inner: Arc::default(),
            state: Arc::new(watch::Sender::new(state)),
        }
    }

    /// Changes the availability (a provider appears or goes away, the collection re-locks).
    pub fn set_state(&self, state: KeyringState) {
        self.state.send_replace(state);
    }

    /// When `true`, [`unlock`](SecretStore::unlock) behaves as if the user dismissed the
    /// prompt.
    pub fn dismiss_unlock(&self, dismiss: bool) {
        self.lock().dismiss_unlock = dismiss;
    }

    /// Number of stored items, regardless of state (for assertions).
    pub fn item_count(&self) -> usize {
        self.lock().items.len()
    }

    /// The display name set for `account` (for assertions).
    pub fn display_name(&self, account: &AccountId) -> Option<String> {
        self.lock().names.get(account).cloned()
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn ready(&self) -> Result<(), SecretError> {
        match *self.state.borrow() {
            KeyringState::NoSecretService => Err(SecretError::NoProvider),
            KeyringState::NeedsUnlock => Err(SecretError::Locked),
            KeyringState::Ready => Ok(()),
        }
    }

    fn with_items<T>(
        &self,
        f: impl FnOnce(&mut BTreeMap<(AccountId, SecretKind), Secret>) -> T,
    ) -> Result<T, SecretError> {
        self.ready()?;
        Ok(f(&mut self.lock().items))
    }
}

impl SecretStore for FakeSecretStore {
    async fn state(&self) -> KeyringState {
        *self.state.borrow()
    }

    async fn unlock(&self) -> Result<(), SecretError> {
        match *self.state.borrow() {
            KeyringState::NoSecretService => return Err(SecretError::NoProvider),
            KeyringState::NeedsUnlock if self.lock().dismiss_unlock => {
                return Err(SecretError::Dismissed);
            }
            KeyringState::NeedsUnlock | KeyringState::Ready => {}
        }
        self.state.send_replace(KeyringState::Ready);
        Ok(())
    }

    async fn wait_unlocked(&self) -> Result<(), SecretError> {
        let mut state = self.state.subscribe();
        let state = state
            .wait_for(|state| *state != KeyringState::NeedsUnlock)
            .await
            .map_err(|_| SecretError::NoProvider)?;
        match *state {
            KeyringState::Ready => Ok(()),
            _ => Err(SecretError::NoProvider),
        }
    }

    async fn get(
        &self,
        account: &AccountId,
        kind: SecretKind,
    ) -> Result<Option<Secret>, SecretError> {
        self.with_items(|items| items.get(&(*account, kind)).cloned())
    }

    async fn put(
        &self,
        account: &AccountId,
        kind: SecretKind,
        secret: Secret,
    ) -> Result<(), SecretError> {
        self.with_items(|items| {
            items.insert((*account, kind), secret);
        })
    }

    async fn delete(&self, account: &AccountId, kind: SecretKind) -> Result<(), SecretError> {
        self.with_items(|items| {
            items.remove(&(*account, kind));
        })
    }

    async fn accounts(&self, kind: SecretKind) -> Result<Vec<AccountId>, SecretError> {
        self.with_items(|items| {
            items
                .keys()
                .filter(|(_, k)| *k == kind)
                .map(|(account, _)| *account)
                .collect()
        })
    }

    async fn set_display_name(
        &self,
        account: &AccountId,
        display_name: &str,
    ) -> Result<(), SecretError> {
        self.lock().names.insert(*account, display_name.to_owned());
        self.ready()
    }
}

#[cfg(test)]
mod tests {
    use line_core::AppError;
    use uuid::Uuid;

    use super::*;
    use crate::secret::{SECRET_APPLICATION, SECRET_SCHEMA, attributes};

    fn account(n: u128) -> AccountId {
        AccountId::from_uuid(Uuid::from_u128(n))
    }

    fn secret(s: &str) -> Secret {
        Secret::new(s.as_bytes().to_vec())
    }

    #[tokio::test]
    async fn items_are_per_account_and_kind_and_put_replaces() {
        let store = FakeSecretStore::new(KeyringState::Ready);
        let (a, b) = (account(1), account(2));
        store
            .put(&a, SecretKind::Session, secret("one"))
            .await
            .unwrap();
        store
            .put(&a, SecretKind::DbKey, secret("key"))
            .await
            .unwrap();
        store
            .put(&b, SecretKind::Session, secret("other"))
            .await
            .unwrap();
        store
            .put(&a, SecretKind::Session, secret("two"))
            .await
            .unwrap();

        assert_eq!(store.item_count(), 3);
        assert_eq!(store.accounts(SecretKind::Session).await.unwrap(), [a, b]);
        assert_eq!(store.accounts(SecretKind::DbKey).await.unwrap(), [a]);
        let got = store.get(&a, SecretKind::Session).await.unwrap().unwrap();
        assert_eq!(got.expose(), b"two");
        assert_eq!(
            store
                .get(&b, SecretKind::Session)
                .await
                .unwrap()
                .unwrap()
                .expose(),
            b"other"
        );
        assert_eq!(store.get(&b, SecretKind::E2eeSelf).await.unwrap(), None);

        store.delete(&a, SecretKind::Session).await.unwrap();
        store.delete(&a, SecretKind::Session).await.unwrap();
        assert_eq!(store.get(&a, SecretKind::Session).await.unwrap(), None);
        assert_eq!(store.item_count(), 2);
    }

    #[tokio::test]
    async fn no_provider_refuses_everything() {
        let store = FakeSecretStore::new(KeyringState::NoSecretService);
        let a = account(1);
        assert_eq!(store.state().await, KeyringState::NoSecretService);
        assert_eq!(store.unlock().await, Err(SecretError::NoProvider));
        assert_eq!(
            store.put(&a, SecretKind::Session, secret("x")).await,
            Err(SecretError::NoProvider)
        );
        assert_eq!(
            store.get(&a, SecretKind::Session).await,
            Err(SecretError::NoProvider)
        );
        assert_eq!(store.wait_unlocked().await, Err(SecretError::NoProvider));
        assert_eq!(
            store.set_display_name(&a, "デモ").await,
            Err(SecretError::NoProvider)
        );
        assert_eq!(store.display_name(&a).as_deref(), Some("デモ"));
        assert_eq!(
            AppError::from(SecretError::NoProvider),
            AppError::NoSecretService
        );
    }

    #[tokio::test]
    async fn locked_collection_needs_unlock_and_keeps_items() {
        let store = FakeSecretStore::new(KeyringState::Ready);
        let a = account(7);
        store
            .put(&a, SecretKind::E2eeSelf, secret("keys"))
            .await
            .unwrap();
        store.set_state(KeyringState::NeedsUnlock);

        assert_eq!(
            store.get(&a, SecretKind::E2eeSelf).await,
            Err(SecretError::Locked)
        );
        assert_eq!(
            store.delete(&a, SecretKind::E2eeSelf).await,
            Err(SecretError::Locked)
        );

        store.dismiss_unlock(true);
        assert_eq!(store.unlock().await, Err(SecretError::Dismissed));
        assert_eq!(store.state().await, KeyringState::NeedsUnlock);
        assert_eq!(
            AppError::from(SecretError::Dismissed),
            AppError::KeyringLocked
        );

        let waiter = {
            let store = store.clone();
            tokio::spawn(async move { store.wait_unlocked().await })
        };
        store.dismiss_unlock(false);
        store.unlock().await.unwrap();
        assert_eq!(waiter.await.unwrap(), Ok(()));
        assert_eq!(store.state().await, KeyringState::Ready);
        assert_eq!(store.wait_unlocked().await, Ok(()));
        assert_eq!(
            store
                .get(&a, SecretKind::E2eeSelf)
                .await
                .unwrap()
                .unwrap()
                .expose(),
            b"keys"
        );
    }

    #[test]
    fn secrets_never_print_and_attributes_follow_the_schema() {
        let s = secret("synthetic-token");
        assert_eq!(format!("{s:?}"), "Secret(<redacted>)");

        let a = AccountId::from_uuid(Uuid::from_u128(0x0123_4567_89ab_cdef_0123_4567_89ab_cdef));
        let attrs = attributes(&a, SecretKind::DbKey);
        assert_eq!(
            attrs,
            [
                ("xdg:schema", SECRET_SCHEMA.to_owned()),
                ("application", SECRET_APPLICATION.to_owned()),
                ("account", "01234567-89ab-cdef-0123-456789abcdef".to_owned()),
                ("kind", "db-key".to_owned()),
                ("version", "1".to_owned()),
            ]
        );
        let kinds: Vec<_> = SecretKind::ALL.iter().map(|k| k.attribute()).collect();
        assert_eq!(kinds, ["session", "db-key", "e2ee-self"]);
    }
}
