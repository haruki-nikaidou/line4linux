//! The world the `LineClient` scenarios run in: `mocked-server` with a synthetic account, its
//! phone, every login/talk/sync/refresh/logout service and the fake OBS and CDN, a
//! `LegyTransport` to it, and a recording `SessionSink`. Synthetic data only.

#![allow(dead_code)]

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use line_api::{LineClient, SessionSink, TokenSink, Tokens};
use line_core::Redacted;
use line_protocol::endpoint::Endpoint;
use line_protocol::identity::{DeviceNames, IdentityProfile};
use line_protocol::thrift::{self, Call};
use line_protocol::transport::LegyTransport;
use mocked_server::{Account, MockServer, ObsStore, Phone, RecordedRequest, TokenPair, services};

/// Records what the client asked the engine to store.
#[derive(Debug, Default)]
pub struct RecordingSink {
    persisted: Mutex<Vec<String>>,
    refreshed: Mutex<Vec<Tokens>>,
}

impl RecordingSink {
    /// Every access token persisted, in order.
    pub fn persisted(&self) -> Vec<String> {
        self.persisted.lock().unwrap().clone()
    }

    /// Every refresh result, in order.
    pub fn refreshed(&self) -> Vec<Tokens> {
        self.refreshed.lock().unwrap().clone()
    }
}

#[async_trait]
impl TokenSink for RecordingSink {
    async fn persist(&self, access_token: &Redacted<String>) {
        self.persisted
            .lock()
            .unwrap()
            .push(access_token.expose().clone());
    }
}

#[async_trait]
impl SessionSink for RecordingSink {
    async fn refreshed(&self, tokens: &Tokens) {
        self.refreshed.lock().unwrap().push(tokens.clone());
    }
}

pub fn profile() -> IdentityProfile {
    IdentityProfile::desktop_win(DeviceNames::from_raw(Some("synthetic-host"), None))
}

pub struct World {
    pub server: MockServer,
    pub account: Account,
    pub phone: Phone,
    pub store: ObsStore,
    pub transport: Arc<LegyTransport>,
    pub sink: Arc<RecordingSink>,
    pub client: LineClient<Arc<LegyTransport>>,
}

pub async fn world() -> World {
    let account = Account::synthetic(1);
    let phone = Phone::new(&account);
    let store = ObsStore::new();
    let server = MockServer::builder()
        .endpoint(
            Endpoint::SecondaryQrLogin,
            services::secondary_qr_login(&phone),
        )
        .endpoint(
            Endpoint::SecondaryQrLoginPermitNotice,
            services::secondary_qr_login_permit_notice(&phone),
        )
        .endpoint(Endpoint::TokenRefresh, services::token_refresh())
        .endpoint(Endpoint::Talk, services::talk(&account))
        .endpoint(Endpoint::Sync, services::sync(&account))
        .endpoint(Endpoint::Auth, services::logout_v2())
        .endpoint(Endpoint::AuthRs, services::logout_z())
        .obs(&store)
        .cdn()
        .start()
        .await
        .expect("server starts");
    let transport = Arc::new(
        LegyTransport::builder(profile())
            .hosts([host(&server)])
            .trust_only(server.ca_pem())
            .build()
            .expect("transport builds"),
    );
    let sink = Arc::new(RecordingSink::default());
    let client = LineClient::new(transport.clone(), &profile(), sink.clone());
    World {
        server,
        account,
        phone,
        store,
        transport,
        sink,
        client,
    }
}

pub fn host(server: &MockServer) -> String {
    format!("127.0.0.1:{}", server.addr().port())
}

impl World {
    /// Installs a freshly issued token pair as the session, as after a restart.
    pub fn resume(&self) -> TokenPair {
        let pair = self.server.tokens().issue();
        self.client.resume(
            Redacted::new(pair.access.clone()),
            Redacted::new(pair.refresh.clone()),
            None,
        );
        pair
    }

    /// Requests on `endpoint`, in order.
    pub fn requests(&self, endpoint: Endpoint) -> Vec<RecordedRequest> {
        self.server
            .requests()
            .into_iter()
            .filter(|r| r.path == endpoint.path())
            .collect()
    }

    /// The decoded Thrift calls on `endpoint`, in order.
    pub fn calls(&self, endpoint: Endpoint) -> Vec<Call> {
        self.requests(endpoint)
            .iter()
            .map(|r| thrift::decode_call(endpoint.proto(), &r.body).expect("a Thrift call"))
            .collect()
    }

    /// The method names called on `endpoint`, in order.
    pub fn methods(&self, endpoint: Endpoint) -> Vec<String> {
        self.calls(endpoint).into_iter().map(|c| c.name).collect()
    }

    /// Every request path, in order.
    pub fn paths(&self) -> Vec<String> {
        self.server.requests().into_iter().map(|r| r.path).collect()
    }
}
