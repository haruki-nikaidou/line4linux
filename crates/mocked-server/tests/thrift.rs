//! Thrift endpoints through a real reqwest client over TLS: `noop` on HTTP/1.1 and h2,
//! unknown methods, and TalkException scenarios (119, 8, logout reasons, rate limits).

mod common;

use common::{ALL, APPLICATION, Http, client, expected_version};
use line_protocol::endpoint::Endpoint;
use line_protocol::idl::talk_service::NoopArgs;
use line_protocol::idl::{ErrorCode, TalkException};
use line_protocol::thrift::{self, ApplicationExceptionType, DecodeError, Proto, Reply};
use mocked_server::headers::{X_LC, X_LINE_ACCESS, X_LINE_APPLICATION, X_LPV};
use mocked_server::{
    Fault, FaultRule, HeaderRules, LogoutReason, MockServer, RateLimit, ThriftService,
};
use reqwest::StatusCode;

/// Compact `REPLY` for a void `noop` (docs/src/prepare/line-protocol.md §1.2: header
/// `82 41 00`, name length 4, "noop", empty result struct).
const COMPACT_NOOP_REPLY: &[u8] = b"\x82\x41\x00\x04noop\x00";
/// Binary `REPLY` for a void `noop` (docs/src/prepare/line-protocol.md §1.1 worked example).
const BINARY_NOOP_REPLY: &[u8] = b"\x80\x01\x00\x02\x00\x00\x00\x04noop\x00\x00\x00\x00\x00";

fn talk_service() -> ThriftService {
    ThriftService::new().method::<NoopArgs, _, _>(|_args, _req| async { Reply::Void })
}

async fn post(
    client: &reqwest::Client,
    server: &MockServer,
    path: &str,
    proto: Proto,
    method: &str,
    token: Option<&str>,
) -> reqwest::Response {
    let mut req = client
        .post(server.url(path))
        .header("content-type", "application/x-thrift")
        .header(X_LINE_APPLICATION, APPLICATION)
        .body(thrift::encode_call(proto, method, &NoopArgs::default()));
    if let Some(token) = token {
        req = req.header(X_LINE_ACCESS, token);
    }
    req.send().await.expect("request succeeds")
}

fn decode(body: &[u8]) -> Result<Reply<(), TalkException>, DecodeError> {
    thrift::decode_reply::<(), TalkException>(Proto::Compact, body)
}

fn talk_code(reply: Result<Reply<(), TalkException>, DecodeError>) -> (ErrorCode, String) {
    match reply {
        Ok(Reply::Exception(exc)) => (exc.code.expect("code"), exc.reason.expect("reason")),
        other => panic!("expected a TalkException, got {other:?}"),
    }
}

#[tokio::test]
async fn noop_over_http1_and_h2() {
    let server = MockServer::builder()
        .endpoint(Endpoint::Talk, talk_service())
        .thrift(
            "/S3",
            ThriftService::new()
                .proto(Proto::Binary)
                .method::<NoopArgs, _, _>(|_args, _req| async { Reply::Void }),
        )
        .start()
        .await
        .expect("server starts");
    for http in ALL {
        let client = client(&server, http);

        let resp = post(&client, &server, "/S4", Proto::Compact, "noop", None).await;
        assert_eq!(resp.version(), expected_version(http));
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(
            resp.headers().get("content-type").unwrap(),
            "application/x-thrift"
        );
        let body = resp.bytes().await.unwrap();
        assert_eq!(&body[..], COMPACT_NOOP_REPLY);
        assert_eq!(decode(&body).unwrap(), Reply::Void);

        let resp = post(&client, &server, "/S3", Proto::Binary, "noop", None).await;
        assert_eq!(resp.version(), expected_version(http));
        assert_eq!(&resp.bytes().await.unwrap()[..], BINARY_NOOP_REPLY);
    }
}

#[tokio::test]
async fn unknown_method_gets_an_application_exception() {
    let server = MockServer::builder()
        .endpoint(Endpoint::Talk, talk_service())
        .start()
        .await
        .unwrap();
    let client = client(&server, Http::Two);
    let resp = post(&client, &server, "/S4", Proto::Compact, "getProfile", None).await;
    assert_eq!(resp.status(), StatusCode::OK);
    match decode(&resp.bytes().await.unwrap()) {
        Err(DecodeError::Application(exc)) => {
            assert_eq!(exc.kind, ApplicationExceptionType::UNKNOWN_METHOD);
        }
        other => panic!("expected TApplicationException, got {other:?}"),
    }
}

#[tokio::test]
async fn garbage_body_and_thrift_headers() {
    let server = MockServer::builder()
        .endpoint(Endpoint::Talk, talk_service())
        .start()
        .await
        .unwrap();
    let client = client(&server, Http::One);
    let resp = client
        .post(server.url("/S4"))
        .header(X_LINE_APPLICATION, APPLICATION)
        .body("not thrift")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);

    let resp = client
        .post(server.url("/S4"))
        .header(X_LPV, "1")
        .body(thrift::encode_call(
            Proto::Compact,
            "noop",
            &NoopArgs::default(),
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(
        resp.headers().get(X_LC).unwrap(),
        "400",
        "x-line-application missing"
    );
}

#[tokio::test]
async fn talk_exception_faults() {
    let server = MockServer::builder()
        .endpoint(Endpoint::Talk, talk_service())
        .start()
        .await
        .unwrap();
    let faults = server.faults();
    faults.push(FaultRule::new(Fault::must_refresh_token()).method("noop"));
    faults.push(FaultRule::new(Fault::not_authorized_device()).path("/S4"));
    for reason in LogoutReason::ALL {
        faults.push(FaultRule::new(Fault::logout(reason)));
    }
    for kind in [
        RateLimit::ExcessiveAccess,
        RateLimit::AbuseBlock,
        RateLimit::CongestionControl,
    ] {
        faults.push(FaultRule::new(Fault::rate_limit(kind)));
    }
    faults.push(FaultRule::new(Fault::must_upgrade()));

    let mut expected = vec![
        (
            ErrorCode::MUST_REFRESH_V3_TOKEN,
            "MUST_REFRESH_V3_TOKEN".to_owned(),
        ),
        (
            ErrorCode::NOT_AUTHORIZED_DEVICE,
            "NOT_AUTHORIZED_DEVICE".to_owned(),
        ),
    ];
    for reason in LogoutReason::ALL {
        let err = reason.talk_error();
        expected.push((err.code, err.reason));
    }
    expected.extend([
        (ErrorCode::EXCESSIVE_ACCESS, "EXCESSIVE_ACCESS".to_owned()),
        (ErrorCode::ABUSE_BLOCK, "ABUSE_BLOCK".to_owned()),
        (
            ErrorCode::CONGESTION_CONTROL,
            "CONGESTION_CONTROL".to_owned(),
        ),
        (ErrorCode::MUST_UPGRADE, "MUST_UPGRADE".to_owned()),
    ]);

    for (i, want) in expected.into_iter().enumerate() {
        let http = ALL[i % 2];
        let resp = post(
            &client(&server, http),
            &server,
            "/S4",
            Proto::Compact,
            "noop",
            None,
        )
        .await;
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(talk_code(decode(&resp.bytes().await.unwrap())), want);
    }
    assert!(faults.is_empty());
    let resp = post(
        &client(&server, Http::One),
        &server,
        "/S4",
        Proto::Compact,
        "noop",
        None,
    )
    .await;
    assert_eq!(decode(&resp.bytes().await.unwrap()).unwrap(), Reply::Void);
}

#[tokio::test]
async fn expired_token_refresh_and_replay() {
    let server = MockServer::builder()
        .endpoint(
            Endpoint::Talk,
            talk_service().headers(HeaderRules::AUTHENTICATED),
        )
        .start()
        .await
        .unwrap();
    let pair = server.tokens().issue();
    let client = client(&server, Http::Two);

    let resp = post(&client, &server, "/S4", Proto::Compact, "noop", None).await;
    assert_eq!(resp.status(), StatusCode::FORBIDDEN, "no token");

    let resp = post(
        &client,
        &server,
        "/S4",
        Proto::Compact,
        "noop",
        Some(&pair.access),
    )
    .await;
    assert_eq!(decode(&resp.bytes().await.unwrap()).unwrap(), Reply::Void);

    server.tokens().expire(&pair.access);
    let resp = post(
        &client,
        &server,
        "/S4",
        Proto::Compact,
        "noop",
        Some(&pair.access),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(
        talk_code(decode(&resp.bytes().await.unwrap())).0,
        ErrorCode::MUST_REFRESH_V3_TOKEN
    );

    let fresh = server
        .tokens()
        .refresh(&pair.refresh)
        .expect("refresh token known")
        .access;
    let resp = post(
        &client,
        &server,
        "/S4",
        Proto::Compact,
        "noop",
        Some(&fresh),
    )
    .await;
    assert_eq!(decode(&resp.bytes().await.unwrap()).unwrap(), Reply::Void);
    let resp = post(
        &client,
        &server,
        "/S4",
        Proto::Compact,
        "noop",
        Some(&pair.access),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::FORBIDDEN, "old token revoked");
}

#[tokio::test]
async fn typed_success_reply_and_token_rotation() {
    use line_protocol::idl::Method;
    use line_protocol::idl::talk_service::GetProfileArgs;

    let server = MockServer::builder()
        .endpoint(
            Endpoint::Talk,
            ThriftService::new()
                .headers(HeaderRules::AUTHENTICATED)
                .method::<GetProfileArgs, _, _>(|_, _| async {
                    Reply::Success(mocked_server::fixtures::profile(1))
                }),
        )
        .start()
        .await
        .unwrap();
    let token = server.tokens().issue().access;
    server.tokens().rotate_on_next_response();
    let resp = client(&server, Http::Two)
        .post(server.url("/S4"))
        .header(X_LINE_APPLICATION, APPLICATION)
        .header(X_LINE_ACCESS, &token)
        .body(GetProfileArgs::default().encode_call())
        .send()
        .await
        .unwrap();
    let next = resp
        .headers()
        .get(mocked_server::headers::X_LINE_NEXT_ACCESS)
        .expect("rotated token")
        .to_str()
        .unwrap()
        .to_owned();
    assert_eq!(
        GetProfileArgs::decode_reply(&resp.bytes().await.unwrap()).unwrap(),
        Reply::Success(mocked_server::fixtures::profile(1))
    );
    assert_ne!(next, token);
    assert_eq!(server.tokens().state(&token), None);
}

/// `getOwnedProductSummaries` pages through the fixture products in the server's order and
/// refuses an unknown shop with its declared `ShopException` (docs/src/prepare/line-api.md §4.11).
#[tokio::test]
async fn owned_products_page_through_the_shop_endpoint() {
    use line_protocol::idl::shop_service::GetOwnedProductSummariesArgs;
    use line_protocol::idl::{Locale, Method, ShopErrorCode};
    use mocked_server::fixtures::{STICKER_SHOP, owned_products};
    use mocked_server::services;

    let server = MockServer::builder()
        .endpoint(Endpoint::Shop, services::shop())
        .start()
        .await
        .unwrap();
    let token = server.tokens().issue().access;
    let client = client(&server, Http::Two);
    let call = |shop: &str, offset: i32| {
        let args = GetOwnedProductSummariesArgs {
            shop_id: Some(shop.to_owned()),
            offset: Some(offset),
            limit: Some(3),
            locale: Some(Locale {
                language: Some("ja".into()),
                country: Some("JP".into()),
            }),
        };
        let request = client
            .post(server.url("/TSHOP4"))
            .header(X_LINE_APPLICATION, APPLICATION)
            .header(X_LINE_ACCESS, &token)
            .body(args.encode_call());
        async move {
            let body = request.send().await.unwrap().bytes().await.unwrap();
            GetOwnedProductSummariesArgs::decode_reply(&body).unwrap()
        }
    };

    let expected = owned_products(STICKER_SHOP).unwrap();
    let mut ids = Vec::new();
    let mut offset = 0;
    loop {
        let Reply::Success(page) = call(STICKER_SHOP, offset).await else {
            panic!("expected a page at offset {offset}");
        };
        assert_eq!(page.total_size, Some(7));
        let products = page.product_list.unwrap();
        assert!(products.len() <= 3);
        if products.is_empty() {
            break;
        }
        offset += i32::try_from(products.len()).unwrap();
        ids.extend(products.into_iter().map(|p| p.id.unwrap()));
    }
    let expected_ids: Vec<_> = expected.into_iter().map(|p| p.id.unwrap()).collect();
    assert_eq!(ids, expected_ids);

    let Reply::Exception(exception) = call("themeshop", 0).await else {
        panic!("an unknown shop is refused");
    };
    assert_eq!(exception.code, Some(ShopErrorCode::ILLEGAL_ARGUMENT));
}
