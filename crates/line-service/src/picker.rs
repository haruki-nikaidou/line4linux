//! [`PickerService`]: the composer's sticker and emoji picker. It serves the stored
//! [`PickerCatalog`] and refreshes the owned products from ShopService in the background.
//!
//! Research: docs/src/prepare/line-api.md §4.11 (`getOwnedProductSummaries`, paging, the emoji
//! `meta.json`). Contract: docs/src/architecture/service.md ("Picker service").

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use line_api::shop::{STICKER_SHOP, STICON_SHOP, emoji_package, sticker_package};
use line_api::{ApiError, LogoutReason, Retry, ShopApi};
use line_core::{AppError, AppEvent, PickerCatalog, Timestamp};
use line_protocol::idl::ProductSummary;
use line_protocol::obs::CdnClient;
use line_protocol::obs::cdn::Cdn;
use serde::Deserialize;
use tokio::sync::{broadcast, mpsc};
use tokio::task::AbortHandle;
use tokio::time::Instant;
use tracing::{info, warn};

use crate::limit::RateLimiter;
use crate::store::Store;

/// How long a refresh of the owned products stays fresh: a `GetPicker` after this starts
/// the next one.
pub const PICKER_REFRESH_INTERVAL: Duration = Duration::from_secs(3600);

/// The picker of one session. Clones share the state.
pub struct PickerService<A, C, S> {
    inner: Arc<Inner<A, C, S>>,
}

impl<A, C, S> Clone for PickerService<A, C, S> {
    fn clone(&self) -> Self {
        PickerService {
            inner: self.inner.clone(),
        }
    }
}

struct Inner<A, C, S> {
    api: A,
    cdn_client: C,
    cdn: Cdn,
    store: S,
    limiter: RateLimiter,
    events: broadcast::Sender<AppEvent>,
    fatal: mpsc::UnboundedSender<ApiError>,
    state: Mutex<PickerState>,
}

#[derive(Default)]
struct PickerState {
    /// When the last refresh began, on the tokio clock.
    last: Option<Instant>,
    running: bool,
    /// The background refresh, while it runs.
    task: Option<AbortHandle>,
}

/// Clears `running` when a refresh ends, also when its task is aborted.
struct Running<'a>(&'a Mutex<PickerState>);

impl Drop for Running<'_> {
    fn drop(&mut self) {
        let mut state = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        state.running = false;
        state.task = None;
    }
}

/// The part of an emoji product's `meta.json` the picker reads.
#[derive(Deserialize)]
struct Meta {
    orders: Vec<String>,
}

impl<A, C, S> PickerService<A, C, S>
where
    A: ShopApi + 'static,
    C: CdnClient + 'static,
    S: Store + Clone + 'static,
{
    /// The picker over `api` (behind `limiter` already) and the CDN. Errors that end the
    /// session go to `fatal`; `AppEvent::PickerUpdated` goes to `events`.
    pub fn new(
        api: A,
        cdn_client: C,
        cdn: Cdn,
        store: S,
        limiter: RateLimiter,
        events: broadcast::Sender<AppEvent>,
        fatal: mpsc::UnboundedSender<ApiError>,
    ) -> Self {
        PickerService {
            inner: Arc::new(Inner {
                api,
                cdn_client,
                cdn,
                store,
                limiter,
                events,
                fatal,
                state: Mutex::new(PickerState::default()),
            }),
        }
    }

    /// The stored catalog. Starts a background refresh when none runs and the last one
    /// began [`PICKER_REFRESH_INTERVAL`] ago or never.
    pub async fn catalog(&self) -> Result<PickerCatalog, AppError> {
        let catalog = self.inner.store.picker(now()).await?;
        let stale = {
            let state = self.lock();
            !state.running
                && state
                    .last
                    .is_none_or(|last| last.elapsed() >= PICKER_REFRESH_INTERVAL)
        };
        if stale {
            self.refresh();
        }
        Ok(catalog)
    }

    /// Starts a background refresh now unless one runs (after a login, and on
    /// `NOTIFIED_UPDATE_PURCHASES`).
    pub fn refresh(&self) {
        let mut state = self.lock();
        if state.running {
            return;
        }
        state.running = true;
        state.last = Some(Instant::now());
        let picker = self.clone();
        let task = tokio::spawn(async move {
            let _running = Running(&picker.inner.state);
            picker.run().await;
        });
        state.task = Some(task.abort_handle());
    }

    /// One refresh, unless one runs already; what [`refresh`](Self::refresh) spawns.
    pub async fn refresh_now(&self) {
        {
            let mut state = self.lock();
            if state.running {
                return;
            }
            state.running = true;
            state.last = Some(Instant::now());
        }
        let _running = Running(&self.inner.state);
        self.run().await;
    }

    /// Aborts a running background refresh (the session ends).
    pub fn stop(&self) {
        if let Some(task) = self.lock().task.take() {
            task.abort();
        }
    }

    fn lock(&self) -> MutexGuard<'_, PickerState> {
        self.inner
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    async fn run(&self) {
        let inner = &self.inner;
        let country = match inner.store.profile().await {
            Ok(profile) => profile.and_then(|p| p.region_code),
            Err(error) => {
                warn!(%error, "picker: reading the profile failed");
                return;
            }
        };
        let now = now();
        let mut updated = false;

        if let Some(products) = self.owned(STICKER_SHOP, country.as_deref()).await {
            let packages = products
                .iter()
                .filter_map(|p| Some((sticker_package(p, now)?, valid_until(p))))
                .collect();
            match inner.store.replace_sticker_packages(packages, now).await {
                Ok(()) => updated = true,
                Err(error) => warn!(%error, "picker: storing the sticker packages failed"),
            }
        }

        if let Some(products) = self.owned(STICON_SHOP, country.as_deref()).await {
            let mut packages = Vec::new();
            for product in &products {
                let is_emoji = product
                    .product_type_summary
                    .as_ref()
                    .is_some_and(|t| t.sticon_summary.is_some());
                let Some(id) = product
                    .id
                    .as_deref()
                    .filter(|id| is_emoji && !id.is_empty())
                else {
                    continue;
                };
                let Some(orders) = self.orders(id).await else {
                    continue;
                };
                if let Some(package) = emoji_package(product, orders, now) {
                    packages.push((package, valid_until(product)));
                }
            }
            match inner.store.replace_emoji_packages(packages, now).await {
                Ok(()) => updated = true,
                Err(error) => warn!(%error, "picker: storing the emoji products failed"),
            }
        }

        if updated {
            // No receiver (no GUI connected) is fine.
            let _ = inner.events.send(AppEvent::PickerUpdated);
        }
    }

    /// Every owned product of `shop`, or `None` when a page failed (the stored ones stay).
    async fn owned(&self, shop: &str, country: Option<&str>) -> Option<Vec<ProductSummary>> {
        let mut products = Vec::new();
        let mut offset = 0i32;
        loop {
            let page = match self
                .inner
                .api
                .get_owned_products(shop, offset, country)
                .await
            {
                Ok(page) => page,
                Err(error) => {
                    self.failed(shop, &error);
                    return None;
                }
            };
            let list = page.product_list.unwrap_or_default();
            let len = i32::try_from(list.len()).unwrap_or(i32::MAX);
            products.extend(list);
            let Some(total) = page.total_size else {
                break;
            };
            if len == 0 || i64::from(offset) + i64::from(len) >= i64::from(total) {
                break;
            }
            offset = offset.saturating_add(len);
        }
        Some(products)
    }

    /// The emoji ids of product `id`, from its CDN `meta.json`; `None` (logged) on failure.
    async fn orders(&self, id: &str) -> Option<Vec<String>> {
        let inner = &self.inner;
        if let Err(error) = inner.limiter.acquire().await {
            info!(%error, "picker: an emoji product waits for the rate limit");
            return None;
        }
        let body = match inner.cdn_client.get(&inner.cdn.sticon_meta(id)).await {
            Ok(body) => body,
            Err(error) => {
                warn!(%error, "picker: fetching an emoji product's meta.json failed");
                return None;
            }
        };
        match serde_json::from_slice::<Meta>(&body) {
            Ok(meta) => Some(meta.orders),
            Err(error) => {
                warn!(category = ?error.classify(), "picker: an emoji meta.json is malformed");
                None
            }
        }
    }

    /// Logs a failed page; errors that end the session also go to `fatal`.
    fn failed(&self, shop: &str, error: &ApiError) {
        match error {
            ApiError::Retryable(Retry::Later) | ApiError::NotCapable => {
                info!(shop, %error, "picker: owned products unavailable; keeping the stored ones");
            }
            _ => warn!(shop, %error, "picker: listing owned products failed"),
        }
        let ends_session = match error {
            ApiError::LoggedOut { reason } => *reason != LogoutReason::NoSession,
            ApiError::MustUpgrade => true,
            _ => false,
        };
        if ends_session {
            // The engine is gone when nobody receives; nothing to tell then.
            let _ = self.inner.fatal.send(error.clone());
        }
    }
}

/// `validUntil`, with `-1` (never) as `None`.
fn valid_until(product: &ProductSummary) -> Option<Timestamp> {
    product
        .valid_until
        .filter(|&until| until != -1)
        .map(Timestamp::from_millis)
}

fn now() -> Timestamp {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX));
    Timestamp::from_millis(millis)
}

#[cfg(test)]
mod tests {
    use line_api::fake::{ApiCall, FakeLineApi};
    use line_core::{Mid, Profile};
    use line_protocol::idl::{ProductSummaryList, StickerResourceType};
    use line_protocol::obs::FakeObs;
    use mocked_server::fixtures::{
        product_page, sticker_product, sticon_product, sticon_product_id,
    };

    use super::*;
    use crate::limit::Limited;
    use crate::store::{AccountRepo as _, FakeStore, StickerRepo as _};

    const CDN_BASE: &str = "https://cdn.invalid";

    struct World {
        picker: PickerService<Limited<FakeLineApi>, FakeObs, FakeStore>,
        api: FakeLineApi,
        cdn: FakeObs,
        store: FakeStore,
        events: broadcast::Receiver<AppEvent>,
        _fatal: mpsc::UnboundedReceiver<ApiError>,
    }

    async fn world() -> World {
        let api = FakeLineApi::new();
        let (cdn, store) = (FakeObs::new(), FakeStore::new());
        store
            .set_profile(Profile {
                mid: Mid::parse(&format!("u{:032x}", 1)).unwrap(),
                display_name: "デモ".into(),
                status_message: None,
                picture_path: None,
                region_code: Some("JP".into()),
            })
            .await
            .unwrap();
        let (events, rx) = broadcast::channel(16);
        let (fatal, fatal_rx) = mpsc::unbounded_channel();
        let limiter = RateLimiter::new();
        let picker = PickerService::new(
            Limited::new(api.clone(), limiter.clone()),
            cdn.clone(),
            Cdn::with_base(CDN_BASE),
            store.clone(),
            limiter,
            events,
            fatal,
        );
        World {
            picker,
            api,
            cdn,
            store,
            events: rx,
            _fatal: fatal_rx,
        }
    }

    fn page(products: &[ProductSummary], offset: usize) -> Result<ProductSummaryList, ApiError> {
        let limit = usize::try_from(line_api::OWNED_PAGE_SIZE).unwrap();
        Ok(product_page(products, offset, limit))
    }

    fn listed(api: &FakeLineApi) -> Vec<(String, i32, Option<String>)> {
        api.calls()
            .into_iter()
            .filter_map(|call| match call {
                ApiCall::GetOwnedProducts {
                    shop,
                    offset,
                    country,
                } => Some((shop, offset, country)),
                _ => None,
            })
            .collect()
    }

    /// 1001 owned packages come in two pages, asked for in the profile's country.
    #[tokio::test(start_paused = true)]
    async fn owned_products_are_paged_in_the_profile_country() {
        let w = world().await;
        let stickers: Vec<_> = (1..=1001)
            .map(|n| sticker_product(n, StickerResourceType::STATIC))
            .collect();
        w.api.script(|s| {
            s.owned_products
                .extend([page(&stickers, 0), page(&stickers, 1000), page(&[], 0)]);
        });
        w.picker.refresh_now().await;

        let jp = Some("JP".to_owned());
        assert_eq!(
            listed(&w.api),
            [
                (STICKER_SHOP.to_owned(), 0, jp.clone()),
                (STICKER_SHOP.to_owned(), 1000, jp.clone()),
                (STICON_SHOP.to_owned(), 0, jp),
            ]
        );
        let catalog = w.store.picker(now()).await.unwrap();
        assert_eq!(catalog.stickers.len(), 1001);
        assert_eq!(catalog.stickers[1000].package_id, "90001001");
    }

    /// A maintenance answer from the emoji shop keeps the stored emoji products, while the
    /// sticker packages are still replaced.
    #[tokio::test(start_paused = true)]
    async fn a_later_answer_keeps_the_stored_products() {
        let mut w = world().await;
        let old_emoji = line_core::EmojiPackage {
            product_id: "old".into(),
            version: None,
            name: "古い絵文字".into(),
            emojis: vec!["001".into()],
        };
        w.store
            .replace_emoji_packages(vec![(old_emoji.clone(), None)], now())
            .await
            .unwrap();
        let stickers = [sticker_product(1, StickerResourceType::POPUP)];
        w.api.script(|s| {
            s.owned_products
                .extend([page(&stickers, 0), Err(ApiError::Retryable(Retry::Later))]);
        });
        w.picker.refresh_now().await;

        let catalog = w.store.picker(now()).await.unwrap();
        assert_eq!(catalog.stickers.len(), 1);
        assert_eq!(catalog.emojis, [old_emoji]);
        assert_eq!(w.events.try_recv(), Ok(AppEvent::PickerUpdated));
    }

    /// The emoji ids come from each product's `meta.json`; a product whose `meta.json`
    /// fails is left out.
    #[tokio::test(start_paused = true)]
    async fn emoji_ids_come_from_meta_json() {
        let w = world().await;
        let products = [sticon_product(1), sticon_product(2)];
        let cdn = Cdn::with_base(CDN_BASE);
        w.cdn.insert_url(
            &cdn.sticon_meta(&sticon_product_id(1)),
            &br#"{"productId":"x","orders":["005","003"]}"#[..],
        );
        w.api.script(|s| {
            s.owned_products.extend([page(&[], 0), page(&products, 0)]);
        });
        w.picker.refresh_now().await;

        let catalog = w.store.picker(now()).await.unwrap();
        assert_eq!(catalog.emojis.len(), 1);
        assert_eq!(catalog.emojis[0].product_id, sticon_product_id(1));
        assert_eq!(catalog.emojis[0].emojis, ["005", "003"]);
    }

    /// Asking for the catalog twice within an hour refreshes once; after an hour again.
    #[tokio::test(start_paused = true)]
    async fn the_catalog_refreshes_at_most_once_an_hour() {
        let mut w = world().await;
        let refresh = || [page(&[], 0), page(&[], 0)];
        w.api.script(|s| s.owned_products.extend(refresh()));
        w.picker.catalog().await.unwrap();
        assert_eq!(w.events.recv().await, Ok(AppEvent::PickerUpdated));
        w.picker.catalog().await.unwrap();
        tokio::time::advance(PICKER_REFRESH_INTERVAL / 2).await;
        w.picker.catalog().await.unwrap();
        tokio::task::yield_now().await;
        assert_eq!(listed(&w.api).len(), 2, "one refresh: two shops");

        tokio::time::advance(PICKER_REFRESH_INTERVAL / 2).await;
        w.api.script(|s| s.owned_products.extend(refresh()));
        w.picker.catalog().await.unwrap();
        assert_eq!(w.events.recv().await, Ok(AppEvent::PickerUpdated));
        assert_eq!(listed(&w.api).len(), 4);
    }
}
