//! TLS, routing, header checks, token rotation, `x-lpv` wrapping and fault injection, driven
//! through a real reqwest client on HTTP/1.1 and h2.

mod common;

use std::time::{Duration, Instant};

use common::{ALL, APPLICATION, Http, client, expected_version};
use mocked_server::fault::SERVICE_UNAVAILABLE_HTML;
use mocked_server::headers::{X_LC, X_LINE_ACCESS, X_LINE_APPLICATION, X_LINE_NEXT_ACCESS, X_LPV};
use mocked_server::{
    Fault, FaultRule, HeaderRules, MockResponse, MockServer, PlainRoute, RateLimit,
};
use reqwest::{Method, StatusCode};

async fn json_server() -> MockServer {
    MockServer::builder()
        .get("/json", |req| async move {
            MockResponse::json(&serde_json::json!({ "path": req.path, "query": req.query }))
        })
        .route(
            Method::POST,
            "/authed",
            PlainRoute::new(|req| async move { MockResponse::bytes("text/plain", req.body) })
                .headers(HeaderRules::AUTHENTICATED),
        )
        .start()
        .await
        .expect("server starts")
}

fn header<'a>(resp: &'a reqwest::Response, name: &str) -> Option<&'a str> {
    resp.headers().get(name).and_then(|v| v.to_str().ok())
}

#[tokio::test]
async fn json_route_over_http1_and_h2() {
    let server = json_server().await;
    for http in ALL {
        let resp = client(&server, http)
            .get(server.url("/json?a=1"))
            .send()
            .await
            .expect("request succeeds");
        assert_eq!(resp.version(), expected_version(http));
        assert_eq!(resp.status(), StatusCode::OK);
        let body: serde_json::Value = resp.json().await.expect("JSON body");
        assert_eq!(body, serde_json::json!({ "path": "/json", "query": "a=1" }));
    }
    let versions: Vec<_> = server.requests().iter().map(|r| r.version).collect();
    assert_eq!(
        versions,
        [reqwest::Version::HTTP_11, reqwest::Version::HTTP_2]
    );
}

#[tokio::test]
async fn real_legy_host_resolves_to_the_mock() {
    let server = json_server().await;
    let ca = reqwest::Certificate::from_pem(server.ca_pem().as_bytes()).unwrap();
    let client = reqwest::Client::builder()
        .tls_backend_native()
        .tls_certs_only([ca])
        .resolve(line_protocol::endpoint::LEGY_HOST, server.addr())
        .build()
        .unwrap();
    let url = format!(
        "https://{}:{}/json",
        line_protocol::endpoint::LEGY_HOST,
        server.addr().port()
    );
    let resp = client.get(url).send().await.expect("request succeeds");
    assert_eq!(resp.status(), StatusCode::OK);
}

#[tokio::test]
async fn unknown_path_and_method_are_wrapped_with_x_lpv() {
    let server = json_server().await;
    for http in ALL {
        let client = client(&server, http);
        let resp = client.get(server.url("/nope")).send().await.unwrap();
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);
        assert_eq!(header(&resp, X_LC), None);

        let resp = client
            .get(server.url("/nope"))
            .header(X_LPV, "1")
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(header(&resp, X_LC), Some("404"));

        let resp = client
            .delete(server.url("/json"))
            .header(X_LPV, "1")
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(header(&resp, X_LC), Some("405"));

        let resp = client
            .get(server.url("/json"))
            .header(X_LPV, "1")
            .send()
            .await
            .unwrap();
        assert_eq!(header(&resp, X_LC), Some("200"));
    }
}

#[tokio::test]
async fn header_checks_on_an_authenticated_route() {
    let server = json_server().await;
    let token = server.tokens().issue().access;
    let client = client(&server, Http::Two);
    let post = || client.post(server.url("/authed")).body("hello");

    let resp = post().header(X_LINE_ACCESS, &token).send().await.unwrap();
    assert_eq!(
        resp.status(),
        StatusCode::BAD_REQUEST,
        "x-line-application missing"
    );

    let resp = post()
        .header(X_LINE_APPLICATION, APPLICATION)
        .send()
        .await
        .unwrap();
    assert_eq!(
        resp.status(),
        StatusCode::FORBIDDEN,
        "x-line-access missing"
    );

    let resp = post()
        .header(X_LINE_APPLICATION, APPLICATION)
        .header(X_LINE_ACCESS, "mock-access-9999-unknown")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::FORBIDDEN, "unknown token");

    let resp = post()
        .header(X_LINE_APPLICATION, APPLICATION)
        .header(X_LINE_ACCESS, &token)
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(resp.text().await.unwrap(), "hello");

    assert!(server.tokens().expire(&token));
    let resp = post()
        .header(X_LINE_APPLICATION, APPLICATION)
        .header(X_LINE_ACCESS, &token)
        .header(X_LPV, "1")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(header(&resp, X_LC), Some("401"), "expired token");

    let recorded = server.requests();
    assert_eq!(recorded.len(), 5);
    assert_eq!(
        recorded[3].headers.get(X_LINE_APPLICATION).unwrap(),
        APPLICATION
    );
}

#[tokio::test]
async fn token_rotation_through_x_line_next_access() {
    let server = json_server().await;
    let pair = server.tokens().issue();
    let client = client(&server, Http::One);
    let call = |token: String| {
        client
            .post(server.url("/authed"))
            .header(X_LINE_APPLICATION, APPLICATION)
            .header(X_LINE_ACCESS, token)
            .send()
    };

    let resp = call(pair.access.clone()).await.unwrap();
    assert_eq!(header(&resp, X_LINE_NEXT_ACCESS), None);

    server.tokens().rotate_on_next_response();
    let resp = call(pair.access.clone()).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let next = header(&resp, X_LINE_NEXT_ACCESS)
        .expect("rotated token")
        .to_owned();
    assert_ne!(next, pair.access);

    assert_eq!(
        call(pair.access.clone()).await.unwrap().status(),
        StatusCode::FORBIDDEN
    );
    let resp = call(next.clone()).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(
        header(&resp, X_LINE_NEXT_ACCESS),
        None,
        "rotation is one-shot"
    );

    // The refresh token follows the rotation.
    let refreshed = server
        .tokens()
        .refresh(&pair.refresh)
        .expect("refresh token known")
        .access;
    assert_eq!(call(next).await.unwrap().status(), StatusCode::FORBIDDEN);
    assert_eq!(call(refreshed).await.unwrap().status(), StatusCode::OK);
}

#[tokio::test]
async fn status_faults_are_wrapped_and_one_shot() {
    let server = json_server().await;
    server
        .faults()
        .push(FaultRule::new(Fault::Status(410)).path("/json"));
    server
        .faults()
        .push(FaultRule::new(Fault::rate_limit(RateLimit::TooManyRequests)).path("/json"));
    for http in ALL {
        let client = client(&server, http);
        let resp = client
            .get(server.url("/json"))
            .header(X_LPV, "1")
            .send()
            .await
            .unwrap();
        assert_eq!(resp.version(), expected_version(http));
        match http {
            Http::One => assert_eq!(header(&resp, X_LC), Some("410")),
            Http::Two => assert_eq!(header(&resp, X_LC), Some("429")),
        }
        assert_eq!(resp.status(), StatusCode::OK);
        assert!(resp.bytes().await.unwrap().is_empty());
    }
    let resp = client(&server, Http::One)
        .get(server.url("/json"))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK, "both rules ran out");
    assert!(server.faults().is_empty());
}

#[tokio::test]
async fn service_unavailable_html_is_never_wrapped() {
    let server = json_server().await;
    server
        .faults()
        .push(FaultRule::new(Fault::ServiceUnavailableHtml).times(2));
    for http in ALL {
        let resp = client(&server, http)
            .get(server.url("/json"))
            .header(X_LPV, "1")
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(header(&resp, X_LC), None);
        assert!(
            header(&resp, "content-type")
                .unwrap()
                .starts_with("text/html")
        );
        assert_eq!(resp.text().await.unwrap(), SERVICE_UNAVAILABLE_HTML);
    }
}

#[tokio::test]
async fn empty_legy_404() {
    let server = json_server().await;
    server.faults().push(
        FaultRule::new(Fault::LegyEmptyNotFound)
            .path("/json")
            .always(),
    );
    for http in ALL {
        let resp = client(&server, http)
            .get(server.url("/json"))
            .header(X_LPV, "1")
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);
        assert_eq!(header(&resp, "server"), Some("legy"));
        assert_eq!(header(&resp, X_LC), None);
        assert!(resp.bytes().await.unwrap().is_empty());
    }
    assert_eq!(server.faults().len(), 1, "an `always` rule stays armed");
}

#[tokio::test]
async fn reset_mid_body() {
    let server = json_server().await;
    server
        .faults()
        .push(FaultRule::new(Fault::ResetMidBody).times(2));
    for http in ALL {
        let resp = client(&server, http)
            .get(server.url("/json"))
            .send()
            .await
            .expect("status line and headers arrive");
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(resp.version(), expected_version(http));
        assert!(resp.bytes().await.is_err(), "body is cut off ({http:?})");
    }
    // The server keeps serving after the abort.
    let resp = client(&server, Http::One)
        .get(server.url("/json"))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
}

#[tokio::test]
async fn latency_delays_the_answer() {
    let server = json_server().await;
    let delay = Duration::from_millis(300);
    server
        .faults()
        .push(FaultRule::new(Fault::Latency(delay)).path("/json"));
    let client = client(&server, Http::Two);
    let start = Instant::now();
    let resp = client.get(server.url("/json")).send().await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    assert!(start.elapsed() >= delay);
}
