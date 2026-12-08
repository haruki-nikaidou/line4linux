//! Throw-away test certificate authority and the rustls server configuration that serves a
//! leaf certificate signed by it, with ALPN `h2` and `http/1.1`
//! (docs/src/prepare/line-protocol.md §3.4, §10.3 "TLS + ALPN").

use std::sync::Arc;

use rcgen::{
    BasicConstraints, CertificateParams, CertifiedIssuer, DnType, ExtendedKeyUsagePurpose, IsCa,
    KeyPair, KeyUsagePurpose,
};
use rustls::ServerConfig;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};

use crate::Error;

/// Names every leaf certificate is valid for, besides the caller's extra names: the loopback
/// names and the LEGY hosts, so a client can keep the real host in its URLs and resolve it to
/// the mock (for example with `reqwest::ClientBuilder::resolve`).
const DEFAULT_SERVER_NAMES: [&str; 5] = [
    "localhost",
    "127.0.0.1",
    "::1",
    line_protocol::endpoint::LEGY_HOST,
    line_protocol::endpoint::LEGY_BACKUP_HOST,
];

/// A certificate authority generated at start-up. Nothing outside the test process trusts it.
pub struct TestCa {
    issuer: CertifiedIssuer<'static, KeyPair>,
}

impl std::fmt::Debug for TestCa {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TestCa").finish_non_exhaustive()
    }
}

impl TestCa {
    /// Generates a fresh ECDSA P-256 CA.
    pub fn generate() -> Result<TestCa, Error> {
        let mut params = CertificateParams::new(Vec::<String>::new())?;
        params
            .distinguished_name
            .push(DnType::CommonName, "line4linux mocked-server test CA");
        params.is_ca = IsCa::Ca(BasicConstraints::Constrained(0));
        params.key_usages = vec![
            KeyUsagePurpose::KeyCertSign,
            KeyUsagePurpose::CrlSign,
            KeyUsagePurpose::DigitalSignature,
        ];
        let issuer = CertifiedIssuer::self_signed(params, KeyPair::generate()?)?;
        Ok(TestCa { issuer })
    }

    /// The CA certificate in PEM form, for a client's trust store.
    pub fn ca_pem(&self) -> String {
        self.issuer.pem()
    }

    /// Issues a leaf certificate for the default names plus `extra_names` and returns a
    /// rustls server configuration offering ALPN `h2` and `http/1.1`.
    pub fn server_config(&self, extra_names: &[String]) -> Result<ServerConfig, Error> {
        let names: Vec<String> = DEFAULT_SERVER_NAMES
            .iter()
            .map(|n| (*n).to_owned())
            .chain(extra_names.iter().cloned())
            .collect();
        let mut params = CertificateParams::new(names)?;
        params
            .distinguished_name
            .push(DnType::CommonName, "line4linux mocked-server");
        params.use_authority_key_identifier_extension = true;
        params.key_usages = vec![KeyUsagePurpose::DigitalSignature];
        params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
        let key = KeyPair::generate()?;
        let leaf = params.signed_by(&key, &self.issuer)?;

        let chain: Vec<CertificateDer<'static>> =
            vec![leaf.der().clone(), self.issuer.der().clone()];
        let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key.serialize_der()));
        let mut config = ServerConfig::builder_with_provider(Arc::new(
            rustls::crypto::aws_lc_rs::default_provider(),
        ))
        .with_safe_default_protocol_versions()?
        .with_no_client_auth()
        .with_single_cert(chain, key)?;
        config.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
        Ok(config)
    }
}
