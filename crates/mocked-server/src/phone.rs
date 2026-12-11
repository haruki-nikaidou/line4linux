//! The scripted primary device of a QR login: it scans the QR code, confirms the PIN and
//! hands the account's identity keys over (docs/src/prepare/line-api.md §3.2,
//! docs/src/prepare/e2ee.md §5). Serves
//! [`services::secondary_qr_login`](crate::services::secondary_qr_login) and
//! [`services::secondary_qr_login_permit_notice`](crate::services::secondary_qr_login_permit_notice).

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex, MutexGuard};

use aws_lc_rs::cipher::{AES_256, EncryptionContext, PaddedBlockEncryptingKey, UnboundCipherKey};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use bytes::Bytes;
use line_protocol::e2ee::{Secret32, kdf_iv, kdf_key, public_key, x25519};
use line_protocol::idl::{E2EEKey, E2EEKeyChain};
use line_protocol::thrift::{Proto, encode_value};

use crate::account::Account;
use crate::fixtures;

/// One login by a secondary device, as the phone saw it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceLogin {
    /// `systemName` of `qrCodeLoginV2ForSecure`.
    pub system_name: String,
    /// `modelName`.
    pub model_name: String,
}

#[derive(Debug)]
pub(crate) struct LoginSession {
    pub(crate) n: u64,
    pub(crate) nonce: String,
    /// The client's ephemeral public key from the QR code's `secret`.
    pub(crate) client_public: Option<[u8; 32]>,
    pub(crate) scanned: bool,
    /// `verifyCertificate` was asked after the scan: LINE issues a PIN only then.
    pub(crate) certificate_checked: bool,
    pub(crate) certificate_verified: bool,
    pub(crate) pin: Option<String>,
    pub(crate) pin_verified: bool,
}

#[derive(Debug)]
pub(crate) struct PhoneState {
    pub(crate) account: Account,
    pub(crate) next: u64,
    pub(crate) sessions: HashMap<String, LoginSession>,
    pub(crate) login_allowed: bool,
    pub(crate) upgrade_required: bool,
    pub(crate) hand_over_keychain: bool,
    pub(crate) long_polling_max_count: i32,
    pub(crate) long_polling_interval_sec: i32,
    pub(crate) logins: Vec<DeviceLogin>,
    pub(crate) certificates: Vec<String>,
}

/// The primary device of `account`. Cloning shares the state.
///
/// Defaults: login allowed, keychain handed over, `longPollingMaxCount` 3,
/// `longPollingIntervalSec` 1.
#[derive(Debug, Clone)]
pub struct Phone {
    inner: Arc<Mutex<PhoneState>>,
}

impl Phone {
    /// The phone of `account`.
    pub fn new(account: &Account) -> Phone {
        Phone {
            inner: Arc::new(Mutex::new(PhoneState {
                account: account.clone(),
                next: 0,
                sessions: HashMap::new(),
                login_allowed: true,
                upgrade_required: false,
                hand_over_keychain: true,
                long_polling_max_count: 3,
                long_polling_interval_sec: 1,
                logins: Vec::new(),
                certificates: Vec::new(),
            })),
        }
    }

    pub(crate) fn lock(&self) -> MutexGuard<'_, PhoneState> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Scans the QR code `url` (the callback URL plus `?secret=…&e2eeVersion=1`). `false`
    /// for an unknown session or a `secret` that is not a base64 X25519 key.
    pub fn scan(&self, url: &str) -> bool {
        let Some((_, rest)) = url.split_once("/sq/") else {
            return false;
        };
        let (id, query) = rest.split_once('?').unwrap_or((rest, ""));
        let Some(secret) = query
            .split('&')
            .find_map(|pair| pair.strip_prefix("secret="))
            .map(percent_decode)
            .and_then(|b64| STANDARD.decode(b64).ok())
            .and_then(|bytes| <[u8; 32]>::try_from(bytes).ok())
        else {
            return false;
        };
        let mut state = self.lock();
        let Some(session) = state.sessions.get_mut(id) else {
            return false;
        };
        session.client_public = Some(secret);
        session.scanned = true;
        true
    }

    /// Enters `pin` on the phone; `true` when a login session issued it.
    pub fn enter_pin(&self, pin: &str) -> bool {
        let mut state = self.lock();
        match state
            .sessions
            .values_mut()
            .find(|s| s.pin.as_deref() == Some(pin))
        {
            Some(session) => {
                session.pin_verified = true;
                true
            }
            None => false,
        }
    }

    /// The user refuses the login on the phone: a scanned QR code answers
    /// `NOT_ALLOWED_QR_CODE_LOGIN`.
    pub fn disallow_login(&self) {
        self.lock().login_allowed = false;
    }

    /// Every login RPC answers `APP_UPGRADE_REQUIRED`.
    pub fn require_upgrade(&self) {
        self.lock().upgrade_required = true;
    }

    /// The login response carries no keychain (an account without Letter Sealing).
    pub fn withhold_keychain(&self) {
        self.lock().hand_over_keychain = false;
    }

    /// The long-poll budget `createQrCodeForSecure` announces.
    pub fn set_long_polling(&self, max_count: i32, interval_sec: i32) {
        let mut state = self.lock();
        state.long_polling_max_count = max_count;
        state.long_polling_interval_sec = interval_sec;
    }

    /// Every completed login, in order.
    pub fn logins(&self) -> Vec<DeviceLogin> {
        self.lock().logins.clone()
    }

    /// Every certificate issued so far; `verifyCertificate` accepts these.
    pub fn issued_certificates(&self) -> Vec<String> {
        self.lock().certificates.clone()
    }
}

/// Inverse of `LoginKeyPair::qr_secret_query`'s escaping of the base64 alphabet.
fn percent_decode(value: &str) -> String {
    value
        .replace("%2B", "+")
        .replace("%2F", "/")
        .replace("%3D", "=")
}

impl PhoneState {
    /// The flat `metaData` of the login response: the account's identity keys encrypted for
    /// the client's QR key (e2ee.md §5.1), or empty when the keychain is withheld or the
    /// session has no client key.
    pub(crate) fn key_hand_over(&self, session: &LoginSession) -> BTreeMap<String, String> {
        let Some(client_public) = session.client_public.filter(|_| self.hand_over_keychain) else {
            return BTreeMap::new();
        };
        let primary =
            Secret32::from_bytes(fixtures::identity_private_key(0xFEED, session.n as u32));
        let primary_public = public_key(&primary).expect("X25519 of a fixed key");
        let shared = x25519(&primary, &client_public).expect("X25519 with a 32-byte key");
        let keys = self.account.identity_keys();
        let current = keys.last().map_or(0, |key| key.key_id);
        let chain = E2EEKeyChain {
            keychain: Some(
                keys.iter()
                    .map(|key| E2EEKey {
                        version: Some(1),
                        key_id: Some(key.key_id),
                        public_key: Some(Bytes::copy_from_slice(&key.public)),
                        private_key: Some(Bytes::copy_from_slice(&key.private)),
                        created_time: Some(fixtures::BASE_TIME_MILLIS),
                    })
                    .collect(),
            ),
        };
        let plaintext = encode_value(Proto::Compact, &chain);
        let encrypted =
            cbc_pkcs7_encrypt(&kdf_key(&shared, &[]), &kdf_iv(&shared, &[]), &plaintext);
        BTreeMap::from([
            ("keyId".to_owned(), current.to_string()),
            ("publicKey".to_owned(), STANDARD.encode(primary_public)),
            ("encryptedKeyChain".to_owned(), STANDARD.encode(encrypted)),
            ("e2eeVersion".to_owned(), "1".to_owned()),
        ])
    }
}

/// AES-256-CBC with PKCS#7 padding, as `line_protocol::e2ee`'s private helper does.
fn cbc_pkcs7_encrypt(key: &Secret32, iv: &[u8; 16], plaintext: &[u8]) -> Vec<u8> {
    let key = UnboundCipherKey::new(&AES_256, key.expose()).expect("a 32-byte AES key");
    let key = PaddedBlockEncryptingKey::cbc_pkcs7(key).expect("CBC with PKCS#7");
    let mut buf = Vec::with_capacity(plaintext.len() + 16);
    buf.extend_from_slice(plaintext);
    key.less_safe_encrypt(&mut buf, EncryptionContext::Iv128((*iv).into()))
        .expect("CBC encryption of an in-memory buffer");
    buf
}
