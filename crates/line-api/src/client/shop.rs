//! [`ShopApi`] for [`LineClient`]: `getOwnedProductSummaries` on `/TSHOP4`, a session call in
//! [`CallContext::Talk`] (`ShopException`s are classified by their own rules).
//!
//! Research: docs/src/prepare/line-api.md §4.11. Contract: docs/src/architecture/api.md.

use async_trait::async_trait;
use line_protocol::idl::{self, shop_service::GetOwnedProductSummariesArgs};
use line_protocol::transport::RpcTransport;

use super::LineClient;
use crate::error::{ApiError, CallContext};
use crate::shop::{OWNED_PAGE_SIZE, ShopApi};

/// The UI language: Japanese only (AGENTS.md).
const LANGUAGE: &str = "ja";

#[async_trait]
impl<T: RpcTransport + Clone + 'static> ShopApi for LineClient<T> {
    async fn get_owned_products(
        &self,
        shop: &str,
        offset: i32,
        country: Option<&str>,
    ) -> Result<idl::ProductSummaryList, ApiError> {
        let args = GetOwnedProductSummariesArgs {
            shop_id: Some(shop.to_owned()),
            offset: Some(offset),
            limit: Some(OWNED_PAGE_SIZE),
            locale: Some(idl::Locale {
                language: Some(LANGUAGE.to_owned()),
                country: country.map(str::to_owned),
            }),
        };
        self.call(CallContext::Talk, &args).await
    }
}
