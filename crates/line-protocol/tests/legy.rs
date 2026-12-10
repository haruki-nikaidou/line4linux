//! `LegyTransport` against `mocked-server` over real TLS (issue #28): the identity headers on
//! a keep-alive HTTP/1.1 connection, token rotation, `x-lc` wrapping, the 503 HTML page, the
//! empty gateway 404, a reset mid-body, host failover, and a long-poll beside an RPC.

use std::net::{SocketAddr, TcpListener};
use std::sync::Arc;
use std::time::Duration;

use line_core::Redacted;
use line_protocol::endpoint::Endpoint;
use line_protocol::identity::{DeviceNames, IdentityProfile, RequestKind, render_headers};
use line_protocol::idl::talk_service::NoopArgs;
use line_protocol::idl::{Method, TalkException};
use line_protocol::thrift::{self, Proto, Reply};
use line_protocol::transport::{
    LegyTransport, RpcRequest, RpcResponse, RpcTransport, TransportError,
};
use mocked_server::{Fault, FaultRule, HeaderRules, MockServer, ThriftService};
use tokio::sync::Notify;

fn profile() -> IdentityProfile {
    IdentityProfile::desktop_win(DeviceNames::from_raw(Some("synthetic-host"), None))
}

fn host(server: &MockServer) -> String {
    format!("127.0.0.1:{}", server.addr().port())
}

/// A loopback address nothing listens on: connecting to it is refused.
fn refused_host() -> String {
    let addr: SocketAddr = TcpListener::bind("127.0.0.1:0")
        .and_then(|listener| listener.local_addr())
        .expect("ephemeral port");
    format!("127.0.0.1:{}", addr.port())
}

fn transport(server: &MockServer, hosts: &[String]) -> LegyTransport {
    LegyTransport::builder(profile())
        .hosts(hosts.iter().cloned())
        .trust_only(server.ca_pem())
        .build()
        .expect("transport builds")
}

async fn talk_server() -> MockServer {
    MockServer::builder()
        .endpoint(
            Endpoint::Talk,
            ThriftService::new()
                .headers(HeaderRules::AUTHENTICATED)
                .void_method("noop"),
        )
        .start()
        .await
        .expect("server starts")
}

fn noop(token: &str) -> RpcRequest {
    RpcRequest::new(Endpoint::Talk, NoopArgs::default().encode_call())
        .with_access(Redacted::new(token.to_owned()))
}

fn sync_call() -> RpcRequest {
    RpcRequest::new(
        Endpoint::Sync,
        thrift::encode_call(Proto::Compact, "sync", &NoopArgs::default()),
    )
}

fn assert_void(response: RpcResponse) {
    let body = response.error_for_status().expect("status 200");
    assert_eq!(NoopArgs::decode_reply(&body).unwrap(), Reply::Void);
}

#[tokio::test]
async fn sends_the_identity_headers_on_one_keep_alive_connection() {
    let server = talk_server().await;
    let token = server.tokens().issue().access;
    let transport = transport(&server, &[host(&server)]);

    for _ in 0..2 {
        assert_void(transport.call(noop(&token)).await.unwrap());
    }

    let requests = server.requests();
    assert_eq!(requests.len(), 2);
    assert_eq!(
        requests[0].peer, requests[1].peer,
        "keep-alive reuses the connection"
    );
    let request = &requests[0];
    assert_eq!(request.version, reqwest::Version::HTTP_11);
    assert_eq!(
        (request.method.as_str(), request.path.as_str()),
        ("POST", "/S4")
    );
    let access = Redacted::new(token);
    let expected = render_headers(
        &profile(),
        Some(&access),
        RequestKind::Thrift { long_poll: None },
    );
    for header in expected {
        assert_eq!(
            request
                .headers
                .get(header.name)
                .and_then(|v| v.to_str().ok()),
            Some(header.value.expose()),
            "{}",
            header.name
        );
    }
    let encoding = request.headers.get("accept-encoding").unwrap();
    assert!(encoding.to_str().unwrap().contains("gzip"), "{encoding:?}");
}

#[tokio::test]
async fn rotated_token_is_surfaced() {
    let server = talk_server().await;
    let old = server.tokens().issue().access;
    let transport = transport(&server, &[host(&server)]);

    server.tokens().rotate_on_next_response();
    let mut response = transport.call(noop(&old)).await.unwrap();
    let new = response
        .next_access
        .take()
        .expect("x-line-next-access")
        .into_inner();
    assert_void(response);
    assert_ne!(new, old);
    assert_eq!(server.tokens().state(&old), None, "old token revoked");

    let response = transport.call(noop(&new)).await.unwrap();
    assert_eq!(response.next_access, None);
    assert_void(response);
}

#[tokio::test]
async fn x_lc_carries_the_idle_410_and_its_rotated_token() {
    let server = MockServer::builder()
        .endpoint(Endpoint::Sync, ThriftService::new().void_method("sync"))
        .start()
        .await
        .expect("server starts");
    let token = server.tokens().issue().access;
    server
        .faults()
        .push(FaultRule::new(Fault::Status(410)).path(Endpoint::Sync.path()));
    server.tokens().rotate_on_next_response();
    let transport = transport(&server, &[host(&server)]);

    let request = sync_call().with_access(Redacted::new(token));
    let mut response = transport.call(request).await.unwrap();
    assert_eq!(response.status, 410);
    assert!(response.body.is_empty());
    assert!(
        response.next_access.take().is_some(),
        "any response may rotate"
    );
    assert!(response.error_for_status().unwrap_err().is_idle_long_poll());
}

#[tokio::test]
async fn html_503_is_unparsable_and_not_sent_to_the_backup() {
    let server = talk_server().await;
    let token = server.tokens().issue().access;
    server
        .faults()
        .push(FaultRule::new(Fault::ServiceUnavailableHtml));
    let primary = host(&server);
    let transport = transport(&server, &[primary.clone(), refused_host()]);

    assert_eq!(
        transport.call(noop(&token)).await,
        Err(TransportError::Unparsable {
            status: 503,
            next_access: None
        })
    );
    assert_eq!(transport.active_host(), primary);
    assert_eq!(server.requests().len(), 1);
}

#[tokio::test]
async fn empty_legy_404_is_a_gateway_rejection() {
    let server = talk_server().await;
    let token = server.tokens().issue().access;
    server
        .faults()
        .push(FaultRule::new(Fault::LegyEmptyNotFound));
    let transport = transport(&server, &[host(&server)]);

    assert_eq!(
        transport.call(noop(&token)).await,
        Err(TransportError::GatewayRejected {
            status: 404,
            next_access: None
        })
    );
}

#[tokio::test]
async fn reset_mid_body_keeps_the_rotated_token() {
    let server = talk_server().await;
    let old = server.tokens().issue().access;
    server.faults().push(FaultRule::new(Fault::ResetMidBody));
    server.tokens().rotate_on_next_response();
    let transport = transport(&server, &[host(&server)]);

    let error = transport.call(noop(&old)).await.unwrap_err();
    assert!(
        matches!(error, TransportError::Unparsable { status: 200, .. }),
        "{error:?}"
    );
    let new = error.next_access().expect("rotated token kept").expose();
    assert_void(transport.call(noop(new)).await.unwrap());
}

#[tokio::test]
async fn unreachable_primary_fails_over_to_the_backup() {
    let server = talk_server().await;
    let token = server.tokens().issue().access;
    let backup = host(&server);
    let transport = transport(&server, &[refused_host(), backup.clone()]);

    assert_void(transport.call(noop(&token)).await.unwrap());
    assert_eq!(transport.active_host(), backup);
    assert_void(transport.call(noop(&token)).await.unwrap());
    assert_eq!(server.requests().len(), 2);
}

#[tokio::test]
async fn long_poll_does_not_block_a_concurrent_rpc() {
    let entered = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let sync = {
        let (entered, release) = (entered.clone(), release.clone());
        ThriftService::new().handler("sync", move |_, _| {
            let (entered, release) = (entered.clone(), release.clone());
            async move {
                entered.notify_one();
                release.notified().await;
                Ok(Reply::<(), TalkException>::Void)
            }
        })
    };
    let server = MockServer::builder()
        .endpoint(Endpoint::Sync, sync)
        .endpoint(Endpoint::Talk, ThriftService::new().void_method("noop"))
        .start()
        .await
        .expect("server starts");
    let token = server.tokens().issue().access;
    let transport = Arc::new(transport(&server, &[host(&server)]));

    let poll = tokio::spawn({
        let transport = transport.clone();
        async move { transport.call(sync_call()).await }
    });
    entered.notified().await;
    let rpc = tokio::time::timeout(Duration::from_secs(10), transport.call(noop(&token)))
        .await
        .expect("the RPC does not wait for the long-poll");
    assert_void(rpc.unwrap());

    release.notify_one();
    assert_eq!(poll.await.unwrap().unwrap().status, 200);
    let requests = server.requests();
    assert_eq!(requests.len(), 2);
    assert_ne!(requests[0].peer, requests[1].peer, "separate connections");
}
