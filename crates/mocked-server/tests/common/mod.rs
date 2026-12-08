//! Helpers shared by the integration tests: a real reqwest client (native-tls) that trusts
//! only the server's test CA.

#![allow(dead_code)]

use mocked_server::MockServer;

/// Which HTTP version the client may negotiate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Http {
    /// ALPN offers only `http/1.1`.
    One,
    /// ALPN offers `h2` and `http/1.1`; the server prefers `h2`.
    Two,
}

pub const ALL: [Http; 2] = [Http::One, Http::Two];

/// `DESKTOPWIN` identity header in the documented shape (docs/src/prepare/line-protocol.md §3.1).
pub const APPLICATION: &str = "DESKTOPWIN\t9.7.0.3556\tWINDOWS\t10.0.0-NT-x64";

pub fn client(server: &MockServer, http: Http) -> reqwest::Client {
    let ca = reqwest::Certificate::from_pem(server.ca_pem().as_bytes()).expect("CA PEM parses");
    let builder = reqwest::Client::builder()
        .tls_backend_native()
        .tls_certs_only([ca]);
    let builder = match http {
        Http::One => builder.http1_only(),
        Http::Two => builder,
    };
    builder.build().expect("client builds")
}

pub fn expected_version(http: Http) -> reqwest::Version {
    match http {
        Http::One => reqwest::Version::HTTP_11,
        Http::Two => reqwest::Version::HTTP_2,
    }
}
