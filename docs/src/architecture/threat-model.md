# Threat model

What line4linux protects, from whom, and the rules every crate follows to keep it that way.
The hard rules in `AGENTS.md` are the source; this page groups them by asset and boundary.

## Trust boundary: the user's uid

Everything running as the **same uid** inside the user's login session is trusted. This is the
same boundary the Secret Service uses: it specifies no access control, so any same-uid process
can read unlocked items ([linux-platform.md §3.1](../prepare/linux-platform.md#31-protocol-essentials-secret-service-api-02-draft)).
Same-uid malware can read the keyring, connect to the daemon socket and obtain the DB key; that
is accepted by design and stated in the user docs
([linux-platform.md §12](../prepare/linux-platform.md#12-open-questions--risks)).

| Adversary | In scope? | Protection |
|---|---|---|
| Other local users | yes | runtime dir 0700, socket 0600, `SO_PEERCRED` uid check, data dir 0700 and DB file 0600, keyring per user |
| Stolen disk, copied home directory, backups | yes | SQLCipher database with a raw 256-bit key that lives only in Secret Service; the keyring is encrypted with the login password |
| Same-user processes monitoring the session bus | yes | daemon ↔ GUI traffic uses a private Unix socket, never the D-Bus session bus ([linux-platform.md §6.2](../prepare/linux-platform.md#62-decision-resolved-2026-12-03-uds--lengthdelimitedcodec--postcard-crate-line-ipc)). Desktop notifications do cross the session bus (and show on the lock screen), so `notification_preview` can limit them to the sender or to 「新着メッセージがあります」 ([§7.3](../prepare/linux-platform.md#73-crate-choice-our-own-zbus-6-proxy-not-notify-rust)) |
| Network attacker | yes | HTTPS to LEGY via native-tls (OpenSSL); E2EE for sealable content |
| LINE's servers | partly | Letter Sealing hides sealed text, location and media; metadata, stickers, reactions and read receipts are visible to the server ([e2ee.md §2](../prepare/e2ee.md#2-what-is-end-to-end-encrypted-scope)) |
| Same-uid malware, root, a compromised compositor | no | out of scope (same as every Linux messenger) |

## Assets and where they live

| Asset | Lives in | Crosses IPC? |
|---|---|---|
| Access token, refresh token, QR login certificate | Secret Service item `kind=session`; daemon memory | **never** |
| E2EE identity keychain (all generations) | Secret Service item `kind=e2ee-self`; daemon memory in zeroizing buffers | **never** |
| SQLCipher DB key (raw 256-bit) | Secret Service item `kind=db-key` | **never** |
| Login ephemeral X25519 key | daemon memory during one login, zeroized after | **never** |
| Group shared keys, peer public keys, nonce counters, replay set | SQLCipher DB | **never** |
| Media key material (KM, `keyMaterial` / `ENC_KM`) | SQLCipher DB | **never** |
| Decrypted message text | SQLCipher DB | yes: it is what the GUI shows |
| Decrypted media | media cache directory (0700), handed over as a path | path only |
| Images pasted into the composer | `$XDG_RUNTIME_DIR/<APP_ID>/outgoing/` (tmpfs, 0700 directory, 0600 files), written by the GUI and removed once the send leaves the outbox | path only |
| Login PIN (from `createPinCode`) | daemon memory during one login | yes, so the GUI can show it; never logged or persisted |
| Fingerprints, key-change and "not encrypted" states | derived, SQLCipher DB | yes (display only) |

Sources: [linux-platform.md §3.5](../prepare/linux-platform.md#35-what-goes-into-the-keyring-vs-sqlite),
[§3.6](../prepare/linux-platform.md#36-attribute-schema-proposal),
[e2ee.md §17.3](../prepare/e2ee.md#173-secret-handling-and-storage),
[e2ee.md §18](../prepare/e2ee.md#18-implementation-notes-for-line4linux-rs).

Keyring attributes are stored unencrypted, so they carry only an opaque local account UUID, never
a mid, phone number or e-mail address.

## Keyring (Secret Service)

- A provider is **required**. Without one the daemon stays in `NoSecretService`, refuses to log
  in and the GUI explains how to set one up. There is no passphrase file and no plaintext
  fallback ([linux-platform.md §3.8](../prepare/linux-platform.md#38-no-provider-headless-bare-wm-ci)).
- A locked collection puts the daemon into `KeyringState::NeedsUnlock`; the daemon itself triggers the
  provider's prompt, the GUI only tells the user
  ([§3.7](../prepare/linux-platform.md#37-locked-collection-daemon-flow)).
- Only `line-service` talks to the keyring (`SecretStore`, [service.md](service.md)).

## Database (SQLCipher)

- The whole database is encrypted from the first release; there is no per-row encryption and
  no separate key-encryption key. The key is applied as the first statement on every pooled
  connection with the raw-key pragma
  ([linux-platform.md §4.8](../prepare/linux-platform.md#48-encryption-at-rest-sqlcipher--plan-of-record)).
- The data directory is created 0700 and the database file 0600 before sqlx opens it; SQLite's
  `-wal`/`-shm` files inherit the mode
  ([§4.7](../prepare/linux-platform.md#47-location-and-permissions)).
- The database is opened only after the keyring is unlocked and the single-instance lock is
  held. Only `line-daemon` (through `line-service`) opens it; the GUI never does.
- The identity keychain stays out of the database, so a leaked DB plus DB key exposes history
  and group keys but not future 1:1 messages
  ([e2ee.md §17.3](../prepare/e2ee.md#173-secret-handling-and-storage)).
- **Open:** decrypted media in the cache directory is plaintext on disk. Keeping the cache small,
  wiping it on logout, or encrypting it under a key in the DB is an owner decision still to be
  made ([linux-platform.md §9.2](../prepare/linux-platform.md#9-paths-logging-packaging)).

## IPC

- Unix socket in `$XDG_RUNTIME_DIR/io.github.haruki_nikaidou.Line4Linux/` (directory 0700,
  socket 0600). On accept the server checks `peer_cred().uid() == getuid()` and closes the
  connection otherwise. There is no authentication beyond the uid: same-uid processes are inside
  the boundary ([IPC protocol](ipc.md)).
- The protocol has **no request that returns** a token, a certificate, a private key, a group key,
  the DB key or media key material, and no event that carries one. Media crosses as file paths.
- The login PIN may cross so the GUI can display it. It is single-use and short-lived, and it is
  wrapped in `Redacted<T>` so it is never logged.
- No automation commands exist in the protocol: no bulk send, auto-reply or auto friend-add
  (hard rule 5).

## Logging

- Never log secrets or message bodies (hard rule 4): tokens, certificates, keys, KM, PINs,
  chunks, plaintext, phone numbers. Wrap such values in `line_core::Redacted<T>`, whose `Debug`
  and `Display` print `<redacted>`.
- `tracing` fields carry ids and lengths only
  ([e2ee.md §17.3](../prepare/e2ee.md#173-secret-handling-and-storage),
  [linux-platform.md §9.3](../prepare/linux-platform.md#93-logging)).
- Secret types in `line_protocol::e2ee` implement neither `Display` nor `Serialize`
  ([E2EE contract](e2ee.md#invariants)).
- No personal data in the repository, including fixtures, docs and commit messages (hard
  rule 3). Recorded fixtures are scrubbed before commit
  ([line-protocol.md §10.2](../prepare/line-protocol.md#102-recorded-fixtures)).

## E2EE rules

From hard rule 6 and [e2ee.md §16.2](../prepare/e2ee.md#162-interop-constraints-vs-our-choices):

- Verify the MAC or tag before trusting any plaintext; reject unknown key ids, with a distinct
  user-visible state instead of a silent fallback.
- This client never registers or rotates identity keys. Without a handed-over keychain the
  session runs without E2EE and says so
  ([e2ee.md §4.4](../prepare/e2ee.md#44-rotation-and-what-a-secondary-device-must-not-do)).
- Plaintext fallback is never silent: ask once per chat, then show 「暗号化されていません」.
- Key changes of peers are recorded first-seen (TOFU) and shown as a notice; duplicate
  `(chat, sender, salt)` triples are flagged as possible replays.
- Group authorship is not authenticated (anyone holding the group key can impersonate a member);
  the UI never says "verified sender".
- Media previews reuse the original's key material, a LINE design weakness we must reproduce
  for interop ([e2ee.md §10.3](../prepare/e2ee.md#103-upload-obs-and-message)).

## Ban-risk rules with security impact

From hard rule 5 and [prior-art.md §4.4](../prepare/prior-art.md#44-risk-reduction-rules-derived-from-the-evidence):

| Rule | Security relevance |
|---|---|
| Never retry or loop a login automatically | every login is an explicit user action, so no bug or network error can produce a login storm; the stored certificate makes re-login rare |
| Persist sync revisions exactly | never restart from revision 0 in a loop (CHRLINE#1); the revision is written in the same transaction as the applied operations ([line-protocol.md §5.4](../prepare/line-protocol.md#54-what-to-persist-sqlite-same-transaction-as-the-applied-ops)) |
| Back off on rate-limit and congestion errors (`EXCESSIVE_ACCESS`, `ABUSE_BLOCK`, `CONGESTION_CONTROL`, HTTP 429, 5xx) | avoids hammering LEGY ([line-api.md §6.5](../prepare/line-api.md#65-rate-limits-and-ban-risk)) |
| Identify exactly like the official LINE for Windows client; never claim a primary device type | a custom user agent marks the session; `ANDROID`/`IOS` would move the account off the phone |
| On "must upgrade", tell the user and stop, with no automatic retry | identity profile bumps are a maintainer action ([line-api.md §1.1.1](../prepare/line-api.md#111-which-desktopwin-version-to-send)) |
| No automation features | out of scope by policy, and kept out of the IPC protocol |
| Crypto mistakes (unclamped keys, constant group keys, wrong AAD) | they fail visibly on other users' devices, which raises detection risk ([e2ee.md §19](../prepare/e2ee.md#19-open-questions--risks)) |

## Process hardening

The daemon's user unit enables the systemd hardening that works without user namespaces
(`NoNewPrivileges`, `RestrictAddressFamilies=AF_UNIX AF_INET AF_INET6 AF_NETLINK`,
`SystemCallFilter=@system-service`, …); namespace-based options are tested on NixOS before they
are enabled. The GUI is launched through a transient systemd unit rather than forked, so it does
not inherit the daemon's sandbox
([linux-platform.md §5.1](../prepare/linux-platform.md#51-units-proposal),
[§7.6](../prepare/linux-platform.md#76-raising-the-gui-from-a-notification-click)).
