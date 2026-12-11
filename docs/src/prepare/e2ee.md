# E2EE and cryptography (Letter Sealing)

This page describes every cryptographic operation line4linux-rs needs to talk to LINE:

- the identity key model and the RPCs around it;
- how a secondary device receives the account's private keys at login (E2EE login key hand-over);
- Letter Sealing v1 and v2 for 1:1 and group messages, down to the byte;
- E2EE media (image, video, audio, file), including the per-chunk video tag;
- E2EE key backup;
- the RSA encryption of login credentials;
- what the official whitepaper says about client-server transport encryption;
- the published attacks, and which of their mitigations our client can actually apply;
- a Rust crate mapping and test vectors.

It does not cover the RPC transport, Thrift framing or HTTP headers. Those are in
[line-protocol.md](line-protocol.md), [line-api.md](line-api.md) and
[chrome-gateway.md](chrome-gateway.md).

> **Status / confidence (observed 2026-12-03).**
> - **Algorithms (high confidence).** These come from the official *LINE Encryption Overview*
>   v2.2 (2025-12-16) and the encryption report (*LINE Encryption Report (2025)*, last revised
>   2026-02). Four independent client implementations agree on them:
>   linejs @ `d97c818` (Dec 2026), CHRLINE @ `3ee3206` (2023), OkLine @ `2e34379` and
>   beeper/line @ `6ea0619`. Where they disagree, the disagreement is shown below. A fifth,
>   the Rust port softnetics/line-rs @ `884203c` (Nov 2026), was cross-checked for the crate
>   mapping ([§17.4](#174-cross-check-softneticsline-rs)).
> - **Byte layouts (high confidence).** The v1/v2 framing, the AAD, group-key wrapping and media
>   crypto are cross-checked by known-answer vectors computed for this page
>   ([§15](#15-test-vectors)). The media vector matches a vector pinned independently in OkLine's
>   tests.
> - **Lower confidence.** Some items are only inferred or not confirmed at all. They are marked
>   **[INFERENCE]** or **[UNVERIFIED]**: the PIN/hash-key-chain semantics on the primary device,
>   the client-side crypto of key backup, the fingerprint format, and how group-key rotation is
>   triggered.
> - **Client versions.** The facts here hold for the client versions that support media E2EE
>   (Android ≥ 13.3.0, iOS ≥ 13.15.0, Desktop ≥ 7.17.0, Chrome extension ≥ 3.0.0) and Letter
>   Sealing v2 (Android ≥ 8.17.0, iOS ≥ 8.15.0, Desktop ≥ 5.12.0, Chrome ≥ 2.2.0)
>   ([LINE Encryption Report 2025][er2025]).

---

## Contents

1. [Notation](#1-notation)
2. [What is end-to-end encrypted (scope)](#2-what-is-end-to-end-encrypted-scope)
3. [Primitive inventory](#3-primitive-inventory)
4. [Key model](#4-key-model)
5. [E2EE login key hand-over](#5-e2ee-login-key-hand-over)
6. [Letter Sealing v1 (1:1)](#6-letter-sealing-v1-11)
7. [Letter Sealing v2 (1:1)](#7-letter-sealing-v2-11)
8. [Message envelope: chunks, metadata, payloads, version choice](#8-message-envelope-chunks-metadata-payloads-version-choice)
9. [Group E2EE](#9-group-e2ee)
10. [Media E2EE](#10-media-e2ee)
11. [Other content types: what is and is not sealed](#11-other-content-types-what-is-and-is-not-sealed)
12. [E2EE key backup](#12-e2ee-key-backup)
13. [Client-server transport encryption (whitepaper summary)](#13-client-server-transport-encryption-whitepaper-summary)
14. [Login credential crypto (RSA)](#14-login-credential-crypto-rsa)
15. [Test vectors](#15-test-vectors)
16. [Security analysis summary and client decisions](#16-security-analysis-summary-and-client-decisions)
17. [Rust mapping](#17-rust-mapping)
18. [Implementation notes for line4linux-rs](#18-implementation-notes-for-line4linux-rs)
19. [Open questions / risks](#19-open-questions--risks)
20. [Sources](#20-sources)

---

## 1. Notation

| Symbol | Meaning |
|---|---|
| `a ‖ b` | byte concatenation |
| `SHA256(x ‖ y ‖ "Key")` | one SHA-256 over the concatenation. String literals are ASCII bytes with no terminator. |
| `fold(h)` | XOR of the halves of a 32-byte hash: `out[i] = h[i] ^ h[i+16]` for `i in 0..16`. linejs calls it `xor` ([lj-xor]), CHRLINE `_xor`, beeper "XOR-folded" ([bl-deriveiv]). |
| `BE32(n)` | 4-byte big-endian two's-complement int32. linejs `getIntBytes` uses `DataView.setInt32` ([lj-intbytes]). |
| `X25519(k, U)` | RFC 7748 function: clamps `k`, returns a 32-byte u-coordinate |
| `mid` | LINE user/group id, e.g. `u` + 32 lowercase hex characters (33 ASCII chars). Prefixes: `u` user, `c` group, `r` room. |
| `b64` | standard base64 with padding (RFC 4648 §4) |
| "Thrift surface" | Native Thrift surface (DESKTOPWIN/DESKTOPMAC/IOSIPAD/ANDROIDSECONDARY; linejs, CHRLINE) |
| "Gateway surface" | Chrome gateway surface (CHROMEOS; JSON; OkLine, beeper/line). See [chrome-gateway.md](chrome-gateway.md). |

The crypto is identical on both surfaces. On the Thrift surface `chunks` is `list<binary>`; on
the gateway surface it is a JSON array of base64 strings ([ok-chunks]).

---

## 2. What is end-to-end encrypted (scope)

From the [LINE Encryption Report 2025][er2025]:

| Item | Protection | Notes |
|---|---|---|
| Text (`ContentType.NONE`=0) | Letter Sealing | 1:1, and groups of ≤ 50 members, when *all* parties have Letter Sealing on |
| Location (15) | Letter Sealing | same |
| Image (1), Video (2), Audio (3), File (14) | Letter Sealing ("Media E2EE") | 1:1, and groups of ≤ 50 members ([er2025] §Protection Scope); rolled out Nov 2023 – Nov 2024; files saved to *albums* are TLS only |
| 1:1 voice/video calls | Letter Sealing (secp256r1 + SRTP) | group calls / LINE meeting are TLS only |
| Stickers, custom stickers, reactions, read receipts, announcements, Flex/template/imagemap, URL previews | transport only | the server sees them |
| Open chat (Square), official-account chats, bots, notes, albums | transport only | a bot joining a chat ends Letter Sealing from then on |
| Key backup (Backup PIN), LY Premium Backup | "SGX-based E2EE" | see [§12](#12-e2ee-key-backup) |

**MVP scope (owner decision, 2026-12-03):** the MVP excludes OpenChat (Square), calls, LIFF
and VOOM. Any E2EE aspects of these (for example 1:1 call SRTP, [§11](#11-other-content-types-what-is-and-is-not-sealed))
are post-MVP. The MVP E2EE scope is text, location and media in 1:1 chats and groups.

Letter Sealing is enabled by default and, according to [er2025], "*cannot be manually turned
it off since 2021*". Yet accounts with Letter Sealing off ("LSOFF") were still being
live-tested by beeper ([beeper LETTER_SEALING.md][bl-lsdoc], issues #42/#54). The likely
reconciliation is that accounts that disabled it before 2021 kept the setting
**[INFERENCE]**, so the client must handle LSOFF peers either way. For those peers
`negotiateE2EEPublicKey` reports `specVersion = -1` and messages go in plaintext
([lj-getlocalpub]).

The sealable content-type whitelist used by the official Chrome extension is
`{NONE, LOCATION, IMAGE, VIDEO, FILE, AUDIO}` ([ok-sealable]). The negotiation answer also
carries `allowedTypes` (`set<ContentType>`), which gates sealing per content type
([ct-ttypes]).

---

## 3. Primitive inventory

| # | Operation | Algorithm and parameters | Used by |
|---|---|---|---|
| P1 | Identity / group / login ephemeral keys | X25519 (Curve25519), 32-byte private and public keys | everything |
| P2 | v1/v2 message key | `SHA256(S ‖ salt ‖ "Key")` | [§6](#6-letter-sealing-v1-11), [§7](#7-letter-sealing-v2-11) |
| P3 | v1 IV | `fold(SHA256(S ‖ salt ‖ "IV"))` | [§6](#6-letter-sealing-v1-11) |
| P4 | v1 cipher | AES-256-CBC, PKCS#7 padding | [§6](#6-letter-sealing-v1-11) |
| P5 | v1 MAC | `AES-256-ECB(Key, fold(SHA256(C)))`: one block, no padding | [§6](#6-letter-sealing-v1-11) |
| P6 | v2 cipher | AES-256-GCM, 12-byte nonce, 16-byte tag, AAD 82 bytes | [§7](#7-letter-sealing-v2-11) |
| P7 | Saltless wrap ("channel" key/IV) | key `SHA256(S ‖ "Key")`, IV `fold(SHA256(S ‖ "IV"))` | group-key wrap, login keychain |
| P8 | Group-key wrap | AES-256-CBC + PKCS#7 with P7 → 48-byte ciphertext | [§9](#9-group-e2ee) |
| P9 | Keychain hand-over | AES-256-CBC with P7, plaintext is a Thrift Compact `E2EEKeyChain` | [§5](#5-e2ee-login-key-hand-over) |
| P10 | Hash key chain / `deviceSecret` | `AES-256-ECB(SHA256(S ‖ "Key"), fold(SHA256(encryptedKeyChain)))`, 16 bytes | [§5.2](#52-emailpassword-login-with-e2ee-loginv2-type-2) |
| P11 | Email-login `secret` | `AES-256-ECB(SHA256(PIN6), pub32)`, 32 bytes, no padding | [§5.2](#52-emailpassword-login-with-e2ee-loginv2-type-2) |
| P12 | Media KDF | HKDF-SHA256(ikm = KM, salt = empty, info = `"FileEncryption"`, L = 76) | [§10](#10-media-e2ee) |
| P13 | Media cipher | AES-256-CTR, counter block `IV12 ‖ 00000000` | [§10](#10-media-e2ee) |
| P14 | Media MAC | HMAC-SHA256 over C, or (video) over `SHA256(C_0) ‖ … ‖ SHA256(C_N)` with 128 KiB chunks | [§10](#10-media-e2ee) |
| P15 | Login credentials | RSA PKCS#1 v1.5 *encryption*, hex output | [§14](#14-login-credential-crypto-rsa) |
| P16 | QR identifier (newer "secure" flow) | AES-GCM-SIV (RFC 8452) keyed by X25519 output | [§5.5](#55-aes-gcm-siv-encrypted-qr-identifier-unverified-usage) |
| P17 | 1:1 VoIP (scope only) | ECDH secp256r1 + HKDF + SRTP `AES_CM_128_HMAC_SHA1_80` | not in MVP |

---

## 4. Key model

### 4.1 Identity key pairs and key ids

- Each account has an X25519 key pair. The client generates it and registers the public key.
  The server returns a **key id**, a small per-account integer: "*represents the latest
  version of the user's public key*" ([wp22] §Key Generation and Registration). Key ids are
  per-account counters (often 1, 2, …). Two contacts can therefore share the same key id, so
  every cache must be keyed by `(mid, keyId)` ([lj-getlocalpub], comment lines 233-237).
- The official app generates a new key on reinstall and on device migration ([wp22]). Old key
  generations are kept on the device and are handed to secondary devices as a keychain
  ([§5.4](#54-keychain-plaintext-and-validation)).
- There are **no per-device keys**. A secondary device (our Linux client) receives *copies* of
  the account's private keys. So messages the user sends from the phone are encrypted with the
  same identity key we hold, and we can decrypt them ([§7.4](#74-decryption-key-selection)).

Thrift structs. Field ids come from [ct-ttypes] and linejs `thrift.ts` ([lj-types-pk],
[lj-types-gsk], [lj-types-keychain]):

```text
struct E2EEPublicKey {          // linejs name: Pb1_C13097n4
  1: i32    version             // 1 for all observed keys
  2: i32    keyId
  4: binary keyData             // 32-byte X25519 public key, raw
  5: i64    createdTime
}
struct E2EENegotiationResult { 1: set<ContentType> allowedTypes, 2: E2EEPublicKey publicKey, 3: i32 specVersion }
struct E2EEGroupSharedKey {     // linejs name: Pb1_U3
  1: i32 keyVersion  2: i32 groupKeyId  3: string creator  4: i32 creatorKeyId
  5: string receiver 6: i32 receiverKeyId  7: binary encryptedSharedKey
  8: set<ContentType> allowedTypes  9: i32 specVersion
}
struct E2EEKeyChain { 1: list<E2EEKey> keychain }
struct E2EEKey {                // linejs name: Pb1_V3
  1: i32 version  2: i32 keyId  4: binary publicKey  5: binary privateKey  6: i64 createdTime
}
```

### 4.2 RPCs

All of these are TalkService methods, except the AuthService ones and `/EKBS4`. For endpoint
paths and protocol versions see [line-protocol.md](line-protocol.md) and
[line-api.md](line-api.md).

| Method | Args (field id: type name) | Returns | Notes |
|---|---|---|---|
| `registerE2EEPublicKey` | `1: i32 reqSeq, 2: E2EEPublicKey publicKey` | `E2EEPublicKey` (with assigned `keyId`) | send `{version:1, keyId:0, keyData:pub32, createdTime:0}` ([lj-register], [ct-talk]). **Do not call from line4linux-rs** (see [§4.4](#44-rotation-and-what-a-secondary-device-must-not-do)). |
| `registerE2EEPublicKeyV2` | `1: {1: reqSeq, 2: E2EEPublicKey, 3: binary blobPayload}` | `{1: E2EEPublicKey publicKey, 2: bool isMasterKeyConflict}` | newer variant tied to key backup ([lj-types-regv2]). **[UNVERIFIED]** semantics. |
| `getE2EEPublicKeys` | — | `list<E2EEPublicKey>` | **own** registered keys; used to verify a received keychain ([lj-verify]) |
| `getE2EEPublicKey` | `2: string mid, 3: i32 keyVersion, 4: i32 keyId` | `E2EEPublicKey` | fetch a *specific* key id of a peer. OkLine and beeper pass `keyVersion=1` ([ok-userpub]). |
| `negotiateE2EEPublicKey` | `2: string mid` | `E2EENegotiationResult` | the peer's *current* key, `specVersion` (1, 2, or −1 = no E2EE) and `allowedTypes` |
| `getLastE2EEPublicKeys` | `2: string chatMid` | `map<mid, E2EEPublicKey>` | current keys of all group members, including self ([lj-tryreg]) |
| `registerE2EEGroupKey` | `2: i32 keyVersion(=1), 3: string chatMid, 4: list<string> members, 5: list<i32> keyIds, 6: list<binary> encryptedSharedKeys` | `E2EEGroupSharedKey` | [lj-types-reggk]. CHRLINE-Thrift lists no args here (incomplete). |
| `getLastE2EEGroupSharedKey` | `2: i32 keyVersion(=2), 3: string chatMid` | `E2EEGroupSharedKey` | `NOT_FOUND` (code 5) means the group has no key yet ([lj-getlocalpub], [ch-getlocal]) |
| `getE2EEGroupSharedKey` | `2: i32 keyVersion(=2), 3: string chatMid, 4: i32 groupKeyId` | `E2EEGroupSharedKey` | fetch the generation named in a message ([lj-types-getgsk]) |
| AuthService `confirmE2EELogin` | `1: string verifier, 2: binary deviceSecret` | `string` (new verifier) | [§5.2](#52-emailpassword-login-with-e2ee-loginv2-type-2) |
| `respondE2EELoginRequest` | `1: string verifier, 2: E2EEPublicKey publicKey, 3: binary encryptedKeyChain, 4: binary hashKeyChain, 5: i32 errorCode` | void | primary-device side ([lj-respond]); not needed by us |
| `determineMediaMessageFlow` | `{chatMid}` | `{flowMap: map<ContentType, 1|2>, cacheTtlMillis}` | 2 = E2EE media ([ok-mediaflow], [ok-flowenum]) |

Note that `keyVersion` is 1 when *registering* a group key and 2 when *fetching* one. All
sources agree on this asymmetry ([lj-tryreg], [lj-getlocalpub], [ch-getlocal], [ok-regroup]).

### 4.3 Relevant enums

`TalkException.code` values, from [ct-types]. Retry semantics follow the official extension
as reproduced by [ok-retry]:

| Code | Name | Client action |
|---|---|---|
| 81 | `E2EE_INVALID_PROTOCOL` | fail |
| 82 | `E2EE_RETRY_ENCRYPT` | the chat requires E2EE: encrypt and resend (OkLine, linejs compact path) |
| 83 | `E2EE_UPDATE_SENDER_KEY` | our key is stale: re-login needed **[INFERENCE]** |
| 84 | `E2EE_UPDATE_RECEIVER_KEY` | drop cached negotiation, re-negotiate, retry (≤ 3 retries) |
| 85 | `E2EE_INVALID_ARGUMENT` | fail |
| 86 | `E2EE_INVALID_VERSION` | re-negotiate and retry. linejs saw it when `contentType` was missing ([lj-sendmsg]). |
| 87 / 88 | `E2EE_SENDER_DISABLED` / `E2EE_RECEIVER_DISABLED` | re-negotiate and retry |
| 89 | `E2EE_SENDER_NOT_ALLOWED` | extension disables E2EE. Also returned by `loginV2` type 2 for LSOFF accounts ([bl-lsdoc]). |
| 90 | `E2EE_RECEIVER_NOT_ALLOWED` | re-negotiate and retry |
| 91 / 92 | `E2EE_RESEND_FAIL` / `E2EE_RESEND_OK` | resend protocol **[UNVERIFIED]** |
| 94 | `E2EE_UPDATE_PRIMARY_DEVICE` | **[UNVERIFIED]** |
| 97 | `E2EE_PRIMARY_NOT_SUPPORT` | **[UNVERIFIED]** |
| 98 | `E2EE_RETRY_PLAIN` | send in plaintext (policy decision, see [§16](#16-security-analysis-summary-and-client-decisions)) |
| 99 | `E2EE_RECREATE_GROUP_KEY` | register a new group key, then retry |
| 100 | `E2EE_GROUP_TOO_MANY_MEMBERS` | group > 50 members: no E2EE |
| 122 | `REFRESH_MEDIA_FLOW` | reset the cached media flow, rethrow ([ok-retry]) |

Operation types (`OpType`) related to E2EE, from [ct-types]: `REGISTER_E2EE_PUBLICKEY`=72,
`NOTIFIED_E2EE_KEY_EXCHANGE_REQ`=73, `…_RESP`=74, `NOTIFIED_E2EE_MESSAGE_RESEND_REQ`=75,
`…_RESP`=76, `NOTIFIED_E2EE_KEY_UPDATE`=77 and `SEND_ENCRYPTED_E2EE_KEY_REQUESTED`=143.
Their client-side handling is **[UNVERIFIED]**; no reference client implements it. The
whitepaper says clients "*automatically request the LINE messaging server to resend recent
messages targeting a previous key pair*" ([wp22] §v1 sender), which matches ops 75/76
**[INFERENCE]**.

`E2EEKeyBackupErrorCode`: `ILLEGAL_ARGUMENT`=0, `AUTHENTICATION_FAILED`=1,
`INTERNAL_ERROR`=2, `RESTORE_KEY_FIRST`=3, `NO_BACKUP`=4, `LOCKOUT`=5, `INVALID_PIN`=6
([ct-types]).

### 4.4 Rotation, and what a secondary device must not do

- Registering a public key makes it the account's *latest* key. If the Linux client called
  `registerE2EEPublicKey`, peers would start encrypting to a key the phone does not have.
  **[INFERENCE]** from [wp22]: one latest key per account and no per-device keys.
- linejs registers a fresh key pair when a QR login returns no keychain ([lj-sqr], lines
  237-242). Its `verifyLoginKey` explicitly refuses to rotate on mismatch ("*Never rotate keys
  on failure*", [lj-verify]). beeper never registers. **Decision for us:** never register or
  rotate the identity key. If no keychain was handed over, run in non-E2EE mode and tell the
  user.
- When the phone rotates its key (reinstall or migration), the Linux client still holds only
  the old generations. Messages to the new key id will fail with "unknown receiver key id". The
  fix is a fresh QR login. **[INFERENCE]** Watch for `REGISTER_E2EE_PUBLICKEY` (72) or
  `NOTIFIED_E2EE_KEY_UPDATE` (77) about our own mid as a trigger.

### 4.5 Clamping

X25519 clamping (RFC 7748) normally happens inside the scalar multiplication. linejs found that
"*the LINE apps run X25519 over all 256 bits of the scalar without clamping*" for group keys
([lj-unclamped], issue #301 referenced there). Consequences:

- Every key generated by the official apps is already clamped, so standard (clamping) X25519
  gives identical results. Interop is unaffected.
- A group key that a third-party client generated **unclamped** yields different shared
  secrets in the official app than in a clamping implementation. **Rule:** always clamp
  generated private keys before using or wrapping them
  (`k[0] &= 248; k[31] &= 127; k[31] |= 64`, [lj-clamp]).
- Reading old groups created by buggy clients needs an unclamped Montgomery ladder (fallback
  only). linejs tries the unclamped ladder first, then clamped ([lj-groupsecret]).
- CHRLINE generates group keys with `Curve25519.generatePrivateKey(bytes(32))` ("ios patch",
  [ch-tryreg] line 109). That clamps the **all-zero** seed, so **every CHRLINE-created group
  key is the same constant** `00…0040`. Groups created by CHRLINE bots are effectively
  unencrypted. Do not copy this.
  softnetics/line-rs registers **unclamped** `random_bytes(32)` group keys ([lr-groupkey]),
  which is the pre-#301 linejs bug. Groups it creates are unreadable in the official apps. Do
  not copy this either.

---

## 5. E2EE login key hand-over

A secondary device gets the account's private keys only during login. Three flows exist. The
login RPC sequence (endpoints, long-polling, certificates, PIN polling) lives in
[line-api.md](line-api.md); this section covers the crypto.

> **Owner decision (2026-12-03):** the MVP supports **QR code + PIN login only**
> ([§5.1](#51-qr-code-login-sqr-all-device-types)). That is the only login path and the only
> way we obtain keys. E-mail/password login ([§5.2](#52-emailpassword-login-with-e2ee-loginv2-type-2))
> and RSA credential crypto ([§14](#14-login-credential-crypto-rsa)) are **reference only**,
> and the client handles no passwords. The PIN in the QR flow comes from the server
> (`createPinCode`): it is shown on our screen and typed on the phone. It is not a
> cryptographic input.

### 5.1 QR-code login (SQR, all device types)

```text
Linux client                                   Phone (primary)                 Server
------------                                   ---------------                 ------
(e_priv, e_pub) = X25519 keygen  (P1)
url = callbackUrl + "?secret=" + urlenc(b64(e_pub)) + "&e2eeVersion=1"
show QR(url) ─────────────────────────────────► scan; user confirms
                                               (p_priv?, p_pub) ephemeral **[INFERENCE]**
                                               S = X25519(p_priv, e_pub)
                                               encryptedKeyChain = AES-256-CBC(P7(S), E2EEKeyChain)
                                               ───────────────────────────────────────────► stored
qrCodeLogin / qrCodeLoginV2(ForSecure) ◄──────────────────────────────────────────────────── e2eeInfo:
                                                  {keyId, publicKey=p_pub, encryptedKeyChain, e2eeVersion}
S = X25519(e_priv, p_pub); decrypt keychain (§5.4)
```

- The secret URL parameter is built in `createSqrSecret` ([lj-sqrsecret]) and in the beeper
  and OkLine equivalents ([ok-auth]). The key pair comes from `nacl.box.keyPair()`
  (X25519). linejs stores the raw random secret; tweetnacl clamps inside the scalar
  multiplication.
- Where `e2eeInfo` lives in the response:
  - legacy `qrCodeLogin`: response field 4 ([lj-sqr] line 231);
  - `qrCodeLoginV2` / `…ForSecure`: field 10, or the `metaData` map (field 6) ([lj-sqr2] line
    297). OkLine reads `metaData.{keyId, publicKey, encryptedKeyChain}` ([ok-e2ee-load]).
    **Live 2026-12-11** (`qrCodeLoginV2ForSecure`, `DESKTOPWIN`,
    [issue #50](https://github.com/haruki-nikaidou/line4linux/issues/50)): field 10 is the
    `metaData` map with flat keys `encryptedKeyChain`, `hashKeyChain`, `keyId`, `publicKey` and
    `e2eeVersion`, and there is no `e2eeInfo` key. The keychain held three key pairs, and the
    current one matched `getE2EEPublicKeys`.
- `publicKey` and `encryptedKeyChain` are base64 strings. beeper accepts a `publicKey` longer
  than 32 bytes and keeps the **last 32 bytes** ("type-prefix byte", [bl-normpub]). Do the
  same.
- `keyId` names the account's *current* key. The keychain may hold many generations.

### 5.2 Email/password login with E2EE (`loginV2` type 2)

> **Reference only. Not implemented in the MVP** (owner decision, 2026-12-03).

`LoginType`: `ID_CREDENTIAL`=0, `QRCODE`=1 (verifier), `ID_CREDENTIAL_WITH_E2EE`=2
([ok-logintype]).

```text
1. rsa = getRSAKeyInfo(provider)                       → §14
2. (e_priv, e_pub) = X25519 keygen
   PIN = 6 random decimal digits (CSPRNG, uniform)     → shown to the user
   secret = AES-256-ECB(key = SHA256(ascii(PIN)), e_pub)   // 32 bytes = 2 blocks, no padding (P11)
3. loginV2 / loginZ(LoginRequest{1: type=2, 2: identityProvider=1, 3: identifier=rsa.keynm,
      4: password=hex(RSA(...)), 5: keepLoggedIn, 6: accessLocation, 7: systemName,
      8: certificate?, 9: verifier=None, 10: secret, 11: e2eeVersion=1, 12: modelName})
   → no token; returns verifier (+ pinCode)
4. user types PIN on the phone; phone recovers e_pub = AES-ECB-dec(SHA256(PIN), secret) [INFERENCE]
5. long-poll GET https://<legy>/LF1   (Thrift surface: header x-line-access: <verifier>)
                                      (gateway: /api/talk/long-polling/LF1, X-Line-Session-ID, X-LST: 110000)
   → JSON result.metadata = {publicKey, encryptedKeyChain, keyId, e2eeVersion}
6. S = X25519(e_priv, publicKey); keychain = decrypt (§5.4)
7. deviceSecret = AES-256-ECB(SHA256(S ‖ "Key"), fold(SHA256(encryptedKeyChain_raw_bytes)))   // 16 bytes (P10)
8. newVerifier = confirmE2EELogin(verifier, deviceSecret)
9. loginV2(type=1 QRCODE, verifier=newVerifier, …) → tokens (+ certificate)
```

Sources: linejs `requestEmailLogin` / `requestEmailLoginV2` ([lj-email], [lj-email2]) and
`encryptDeviceSecret` ([lj-devsecret]), `confirmE2EELogin` ([lj-confirm]); CHRLINE ([ch-devsecret]); OkLine ([ok-auth],
[ok-loginsecret]); beeper `buildLoginSecret` / `GenerateConfirmHash` ([bl-loginsecret]).

Where the sources disagree:

- **Encoding of `secret`.** OkLine describes "*per-16-byte-block AES-CBC with zero IV, keep
  the first 16 bytes*". For two full blocks that is exactly AES-ECB, which is what linejs,
  CHRLINE and beeper do. Identical output. On the gateway surface it is sent as base64; on the
  Thrift surface as raw `binary` ([lj-loginv2] line 648).
- **PIN source.** linejs defaults to the **constant** `"114514"` ([lj-email]). beeper and OkLine
  use a uniform random 6-digit PIN with rejection sampling ([bl-loginsecret]). The PIN is the
  only thing binding our ephemeral key to the user's confirmation. **Use a CSPRNG PIN.**
- **Naming.** OkLine/beeper call the 16-byte value the "hash key chain"
  (`e2eeChannelGenerateHashKeyChainToConfirmE2EE`, [ok-hashkc]). That suggests the primary's
  `respondE2EELoginRequest.hashKeyChain` is the same function computed on the primary side, so
  the server can compare the two. **[INFERENCE]**

For LSOFF accounts, `loginV2` type 2 fails with code 89. The client must then fetch a **fresh**
RSA key and retry with type 0, polling `JQ` instead of `LF1` ([bl-lsdoc]).

### 5.3 Primary-side approval (`respondE2EELoginRequest`)

This is documented only for completeness: the wire shape `1: verifier, 2: E2EEPublicKey,
3: encryptedKeyChain, 4: hashKeyChain, 5: errorCode` comes from Android 26.6.2 smali
([lj-respond], [lj-respond-test]). Our client is always secondary.

### 5.4 Keychain plaintext and validation

```text
S        = X25519(e_priv, server_publicKey[−32:])
K, IV    = SHA256(S ‖ "Key"), fold(SHA256(S ‖ "IV"))      // P7, no salt
pt       = AES-256-CBC-decrypt(K, IV, encryptedKeyChain)   // PKCS#7 padded
keychain = Thrift **Compact** decode of E2EEKeyChain { 1: list<E2EEKey> }
```

- The keychain is Thrift Compact: linejs `readThriftStruct` defaults to `TCompactProtocol`
  ([lj-readstruct]), the linejs test fixture encodes it with `Protocols[4]` (Compact)
  ([lj-test-keychain]), and CHRLINE uses `TCompactProtocol` ([ch-keychain]).
- Padding: linejs decrypts with `setAutoPadding(false)` and lets the Thrift parser stop at the
  struct end ([lj-keychain]). CHRLINE does the same. The fixture encrypts *with* PKCS#7. For
  us: strip PKCS#7 if it is valid; otherwise parse the raw plaintext. Either way the Thrift
  `STOP` byte ends the parse.

Validation. This is mandatory: the AES-CBC is unauthenticated, and linejs added each check
after a bug ([lj-keychain], [lj-verify]).

1. `keychain` is non-empty. Every `keyId` is an integer and unique.
2. Every `privateKey` and `publicKey` is 32 bytes, and `X25519(priv, 9) == pub`.
3. `e2eeInfo.keyId` exists in the keychain. Otherwise abort: never fall back to "the only
   key".
4. After the access token is installed, call `getE2EEPublicKeys()` and check that the server's
   `keyData` for the selected `keyId` equals our derived public key. On mismatch, **abort
   without registering a replacement**. If the server call fails, the result is "unknown",
   not "verified".
5. Persist **all** generations by `keyId`. Older ones are needed to decrypt history and
   messages that peers encrypted to stale keys.

### 5.5 AES-GCM-SIV encrypted QR identifier (unverified usage)

linejs ports CHRLINE-Patch's `decryptEncryptedQrIdentifier`:
`AES-GCM-SIV(key = X25519(priv, pub), nonce = data[0..12], ct‖tag = data[12..])`, empty
AAD ([lj-gcmsiv]). It is attributed to "*LINE's newer secure-login / QR-identity flow*".
**[UNVERIFIED]**: no login path in any reference client calls it. Keep the primitive available
(aws-lc-rs has `AES_256_GCM_SIV`), but do not build on it.

### 5.6 Gateway-surface notes

> **Owner decision (2026-12-03):** line4linux-rs implements the **Native Thrift surface only**.
> The default device type is `DESKTOPWIN`, and it is configurable. This section is kept only
> so the gateway-based references (OkLine, beeper/line) can be read correctly. The crypto in
> this page is identical on both surfaces. Device identity: copy the official **LINE for
> Windows** client's values (owner decision, 2026-12-03; the concrete values are in
> [line-api.md](line-api.md) and [line-protocol.md](line-protocol.md)). For `DESKTOPWIN`, linejs sends the login RPCs
> (`loginV2`/`loginZ`, `confirmE2EELogin`) to `/api/v3p/rs` with Thrift protocol 3 (binary);
> only `ANDROID`/`ANDROIDSECONDARY` use `/api/v4p/rs` ([lj-regendpoint]). See
> [line-api.md](line-api.md) for the authoritative endpoint table.

On the gateway surface the official extension runs this crypto inside `ltsm.wasm`, and exports
keys as white-box-wrapped blobs (`exportedKeyMap`, `StorageInit/Encrypt`) ([ok-e2ee-load],
[bl-manager-load]). That blob format is **WASM-specific and must not be adopted**. Hold raw
32-byte keys in our own storage instead ([§17.3](#173-secret-handling-and-storage)).

beeper re-implemented v1/v2 message crypto in pure Go and it interoperates with the official
apps ([bl-crypto]), so the algorithms are the same on both surfaces. Whether the keychain
plaintext format is identical on the gateway surface is **[INFERENCE]** (same primary-side
producer); test it.

---

## 6. Letter Sealing v1 (1:1)

From the whitepaper ([wp22] §"1:1 Message Encryption with Letter Sealing v1") and beeper's
implementation ([bl-v1enc], [bl-v1dec]):

```text
S      = X25519(my_priv, peer_pub)
salt   = random(8)
Key    = SHA256(S ‖ salt ‖ "Key")                // 32 bytes
IV     = fold(SHA256(S ‖ salt ‖ "IV"))           // 16 bytes
C      = AES-256-CBC(Key, IV, PKCS7(M))
MAC    = AES-256-ECB(Key, fold(SHA256(C)))       // 16 bytes, single block
chunks = [ salt(8), C, MAC(16), BE32(senderKeyId), BE32(receiverKeyId) ]
```

To decrypt, in this order:

1. Check that the key ids are known.
2. Recompute the MAC and compare it in **constant time**. On mismatch, do not display anything
   ([wp22]: "*If not, the client does not display the message*").
3. Decrypt.
4. Strip PKCS#7 strictly.

v1 has no AAD: the sender/recipient ids and key ids are not authenticated. This is the root of
the Isobe–Minematsu forgeries ([§16](#16-security-analysis-summary-and-client-decisions)).

Where the sources disagree:

- **linejs and CHRLINE never check the v1 MAC.** linejs even retries with padding disabled
  when unpadding fails ([lj-v1dec]; [ch-v1dec]). beeper verifies first ([bl-v1dec]). The
  whitepaper mandates verification. **Follow beeper and the whitepaper.**
- linejs has no v1 *encrypt*. beeper falls back to v1 encryption when the v2 WASM call fails
  ([bl-encv2raw]). OkLine sends v1 when the peer negotiated `specVersion == 1` ([ok-encuser]).

---

## 7. Letter Sealing v2 (1:1)

### 7.1 Algorithm

```text
S      = X25519(my_priv, peer_pub)
salt   = random(16)
Key    = SHA256(S ‖ salt ‖ "Key")
nonce  = BE64(per_chat_counter) ‖ random(4)     // 12 bytes
AAD    = to ‖ from ‖ BE32(senderKeyId) ‖ BE32(receiverKeyId) ‖ BE32(2) ‖ BE32(contentType)
C‖tag  = AES-256-GCM(Key, nonce, M, AAD)         // tag 16 bytes, appended
chunks = [ salt(16), C‖tag, nonce(12), BE32(senderKeyId), BE32(receiverKeyId) ]
```

Sources: [wp22] §"1:1 Message Encryption with Letter Sealing v2"; linejs
`encryptE2EETextMessage` / `generateAAD` / `encryptE2EEMessageV2` ([lj-enctext], [lj-aad],
[lj-gcm], decryption [lj-v2dec]); beeper `EncryptV2` / `buildAADv2` ([bl-v2enc], [bl-aad]); CHRLINE
([ch-aad]).

### 7.2 AAD byte layout (82 bytes for standard mids)

| Offset | Len | Field | Encoding |
|---|---|---|---|
| 0 | 33 | `to`: recipient mid (1:1) or group mid | ASCII of the mid string as it appears in `Message.to` |
| 33 | 33 | `from`: sender mid | ASCII |
| 66 | 4 | `senderKeyId` | BE32 |
| 70 | 4 | `receiverKeyId` (1:1) / `groupKeyId` (group) | BE32 |
| 74 | 4 | version | BE32(2). linejs passes `specVersion`, beeper hard-codes 2. Always 2 for v2. |
| 78 | 4 | `contentType` | BE32 of the **numeric** `ContentType` (NONE 0, IMAGE 1, VIDEO 2, AUDIO 3, FILE 14, LOCATION 15) |

- linejs concatenates `Buffer.from(mid)` (variable length). beeper forces exactly 33 bytes,
  lowercased, zero-padded or truncated ([bl-mid]). These are identical for well-formed mids.
  Reject mids that are not 33 lowercase-hex characters rather than guessing.
- Pass the **numeric** content type. linejs had a bug where the enum *name* (`"LOCATION"`)
  became `NaN → 0` and every GCM check failed (see the comment in [lj-locdec];
  [lj-test-loc]).
- The AAD always uses the envelope's `to`/`from`, including for messages we sent ourselves.

### 7.3 Nonce

The sources disagree. The current official spec is the whitepaper.

| Source | Nonce |
|---|---|
| Whitepaper v2.2 | `per_chat_counter[8] ‖ random(4)` |
| beeper | `BE64(seq) ‖ random(4)`, seq per chat, starting at 1 ([bl-v2enc], [bl-seq]) |
| linejs | 12 random bytes ([lj-enctext]) |
| CHRLINE | **16** random bytes (`os.urandom(16)`, [ch-enc16]). AES-GCM with a non-96-bit IV goes through GHASH. |
| Drawing the LINE | describes a "32-bit counter" ([dtl] §2.1.2). Inconsistent with the whitepaper; treat as an editorial simplification. |

- Receivers do **not** validate the counter ([lb] §3.2, §4.1). Every message also uses a fresh
  key from its random 16-byte salt. So nonce reuse across messages is not catastrophic, but
  follow the whitepaper anyway: persist a per-chat u64 counter in SQLite and add 4 random bytes.
- **Receive side:** accept any nonce length that AES-GCM allows. 12 is normal; 16 can come
  from CHRLINE-based senders. aws-lc-rs only supports 12 ([§17](#17-rust-mapping)).

### 7.4 Decryption key selection

`self` means our mid. All key ids come from `chunks[3]` and `chunks[4]`, decoded as big-endian
unsigned integers of any length (`byte2int`, [lj-byte2int]).

| Case | Our private key | Peer public key |
|---|---|---|
| 1:1, received (`from != self`) | `keys[receiverKeyId]` | `getE2EEPublicKey(from, 1, senderKeyId)` |
| 1:1, our own (`from == self`: sent from the phone, or history) | `keys[senderKeyId]` | `getE2EEPublicKey(to, 1, receiverKeyId)` |
| group (any sender) | `groupKey(to, receiverKeyId)` ([§9](#9-group-e2ee)) | `pub(from, senderKeyId)`; our own pub if `from == self` |

Sources: linejs "#88: pin self-key by id from envelope" ([lj-dectext]); OkLine
`_channel_for_own` ([ok-own]); beeper `ensureChannelForEncrypt` matching raw ids
([bl-ensurechan]).

Where the sources disagree on peer-key lookup:

- linejs fetches peer keys via `negotiateE2EEPublicKey` and **throws** if the negotiated
  current key id differs from the requested one ([lj-getlocalpub] lines 249-269). It therefore
  cannot read messages encrypted under a peer's *older* key.
- OkLine and beeper use `getE2EEPublicKey(mid, 1, keyId)` ([ok-userpub]).

Use `getE2EEPublicKey` with the exact `keyId` and cache by `(mid, keyId)`. Use `negotiate…`
only to pick the *send* key.

Fallbacks: linejs and OkLine fall back to "latest own key" when the `receiverKeyId` is unknown
([lj-test-keysel], [ok-own]). With GCM this just fails authentication. **Our rule:** an unknown
own key id is a distinct, user-visible state ("encrypted for a key this device does not have"),
not a silent retry.

---

## 8. Message envelope: chunks, metadata, payloads, version choice

### 8.1 `Message` fields that matter

Thrift field ids: `1: from`, `2: to`, `3: toType`, `10: text`, `11: location`,
`15: contentType`, `18: contentMetadata map<string,string>`, `20: chunks list<binary>`
([ch-fields]).

On a sealed send, `text` and `location` are **absent**. The server fills `from`: OkLine
removes `from` because the gateway answers 500 otherwise ([ok-crypto-doc]).

### 8.2 Chunks layout

| Index | v1 | v2 | Notes |
|---|---|---|---|
| 0 | salt (8) | salt (16) | beeper detects the version from this length: 16 means v2, otherwise v1 ([bl-cipherver]) |
| 1 | C (CBC, multiple of 16) | C‖tag (len(M)+16) | |
| 2 | MAC (16) | nonce (12) | the "sign" in linejs and CHRLINE is the nonce |
| 3 | BE32 senderKeyId | BE32 senderKeyId | |
| 4 | BE32 receiverKeyId | BE32 receiverKeyId / groupKeyId | |

On the gateway the WASM returns a single blob. For v2 it is `salt(16) ‖ nonce(12) ‖ C ‖ tag`,
which OkLine and beeper split into the chunks above. Their comments call bytes 16..28 the
"tag", but those bytes are the nonce ([ok-chunks], [bl-encv2raw], [bl-v2enc]). For v1 the blob
is `salt(8) ‖ C ‖ MAC(16)` ([ok-chunks-v1]).

The compact send endpoint `/ECA5` re-encodes chunks 3 and 4 as compact varints. See
[line-protocol.md](line-protocol.md) and [lj-compact].

### 8.3 `contentMetadata` flags

| Key | Value | Set by |
|---|---|---|
| `e2eeVersion` | `"1"` or `"2"` | always on sealed messages |
| `contentType` | decimal string of the content type | linejs on sends ([lj-sendmsg]); the server rejected a sealed send with no `contentType` field (`E2EE_INVALID_VERSION`) |
| `e2eeMark` | `"2"` | linejs on text and video sends ([lj-sendmsg], [lj-obs-meta]). Meaning **[UNVERIFIED]**. |
| `SID`, `OID`, `FILE_SIZE`, `MEDIA_CONTENT_INFO`, `DURATION` | media, see [§10](#10-media-e2ee) | plaintext metadata |
| `EDITED`, `UPDATED_TIME` | edit markers ([lj-test-edit]) | server |

**Version choice on send:**

- 1:1: `negotiateE2EEPublicKey(peer).specVersion`. −1 means no E2EE, 1 means v1, 2 means v2.
- Group: `E2EEGroupSharedKey.specVersion`.

Sources: [lj-getlocalpub], [ok-encuser], [ok-unwrapgroup]. The whitepaper says the sender
"*downgrades the protocol to Letter Sealing v1 and resends*" when the receiver lacks v2 ([wp22]).

**Version detection on receive:** use `contentMetadata.e2eeVersion`. If it is absent, assume 2
(linejs, CHRLINE and OkLine default to 2), and cross-check the salt length (8 or 16).

### 8.4 Plaintext payloads (UTF-8 JSON, compact)

| contentType | JSON | Source |
|---|---|---|
| NONE (0) | `{"text": "<message>"}`, optionally with `"REPLACE": {…}` (sticon/emoji replacement map, moved inside the ciphertext) | [lj-enctext], [ok-serialize] |
| LOCATION (15) | `{"location": {title, address, latitude, longitude, phone?, categoryId?, provider?, accuracy?, altitudeMeters?}}` (Thrift `Location` field names) | [lj-encloc], [lj-types-loc] |
| IMAGE / VIDEO / AUDIO / FILE (1/2/3/14) | `{"keyMaterial": "<b64 32 bytes>", "fileName": "<name>"}` | [lj-obs-chunks], [ok-serialize] |

- **Decrypt side:** after decryption, linejs copies every non-`text` key into `contentMetadata`
  ([lj-dectext]). OkLine maps `keyMaterial → ENC_KM` and `fileName → FILE_NAME`, restores
  `REPLACE` ([ok-finish]), and escapes U+0000–U+001F and U+0080–U+00FF before `JSON.parse`
  ([ok-crypto] `deserialize_plaintext`). Be lenient about unknown keys and strict about JSON
  validity.
- **Encrypt side:** OkLine uses `separators=(",", ":")` with `ensure_ascii=False`, which
  matches `JSON.stringify` ([ok-serialize]). Byte-exact JSON is not required: the receiver
  parses it.

---

## 9. Group E2EE

### 9.1 Creating and registering a group key

Done by whichever member first needs a key: on `NOT_FOUND` from `getLastE2EEGroupSharedKey`,
or on `E2EE_RECREATE_GROUP_KEY` (99).

```text
members = getLastE2EEPublicKeys(chatMid)          // map mid -> E2EEPublicKey, includes self
(my_kid, my_priv) = own key whose id == members[self].keyId   // must be our LATEST key
g_priv = clamp(random(32))                        // group shared key = an X25519 private key
for (mid, pk) in members:
    S_m  = X25519(my_priv, pk.keyData)
    K, IV = SHA256(S_m ‖ "Key"), fold(SHA256(S_m ‖ "IV"))            // P7
    wrapped_m = AES-256-CBC(K, IV, PKCS7(g_priv))  // 48 bytes
registerE2EEGroupKey(keyVersion=1, chatMid, members=[mid…], keyIds=[pk.keyId…],
                     encryptedSharedKeys=[wrapped…])  // parallel lists, same order
→ E2EEGroupSharedKey (our own wrapped copy, with groupKeyId)
```

Sources: [wp22] §Group "Key Generation and Registration"; linejs `tryRegisterE2EEGroupKey`
([lj-tryreg]); CHRLINE ([ch-tryreg]); OkLine `register_group_key` ([ok-regroup]). In beeper
the wrap happens inside the WASM: the WASM HMAC-prefix code computes `fold(…"IV")` and
prepends it as the CBC IV ([bl-groupkey]). That matches P7/P8.

- The request carries no `creatorKeyId`. The server presumably records the caller's latest
  key id **[INFERENCE]**, so wrap with the latest own key only.
- Members missing from `getLastE2EEPublicKeys` (LSOFF users) mean the group cannot be sealed.
  beeper then sends plaintext ([bl-lsdoc]). That is a policy decision
  ([§16](#16-security-analysis-summary-and-client-decisions)).

### 9.2 Retrieving and unwrapping

```text
gsk = getE2EEGroupSharedKey(2, chatMid, groupKeyId)      // when decrypting: id from chunks[4]
    | getLastE2EEGroupSharedKey(2, chatMid)              // when sending
S   = X25519(keys[gsk.receiverKeyId], pub(gsk.creator, gsk.creatorKeyId))
g_priv = PKCS7-unpad(AES-256-CBC-decrypt(SHA256(S‖"Key"), fold(SHA256(S‖"IV")), gsk.encryptedSharedKey))
cache[(chatMid, gsk.groupKeyId)] = g_priv ; also cache gsk.specVersion, gsk.allowedTypes
```

Sources: linejs `unwrapE2EEGroupSharedKey` ([lj-unwrap]); OkLine `_unwrap_group_key`
([ok-unwrapgroup]); CHRLINE ([ch-getlocal], which tolerates bad padding).

- **Cache per generation `(chatMid, groupKeyId)`, never per chat.** linejs's single-slot cache
  made two generations evict each other ([lj-getlocalpub] lines 333-345; tests
  [lj-test-gks]).
- If `getE2EEGroupSharedKey` returns `NOT_FOUND` for an old generation, linejs falls back to
  the latest key. That yields a GCM failure, which is the honest outcome; show "older group key
  unavailable".

### 9.3 Group message encryption

Identical to v1/v2 ([§6](#6-letter-sealing-v1-11), [§7](#7-letter-sealing-v2-11)) with:

```text
S        = X25519(g_priv, sender_pub)        // send: sender_pub = our own latest public key
to       = group mid ; receiverKeyId = groupKeyId ; senderKeyId = sender's key id
```

([wp22] §Group v1/v2; [lj-encmsg] lines 669-676; [ok-encgroup]). Note what this implies:
anyone holding `g_priv` can compute `S` for **any** member. This is the group impersonation
property described in [§16](#16-security-analysis-summary-and-client-decisions).

### 9.4 Rotation on membership change

"*When members join or leave the group chat, a new shared group key is generated and associated
with the group*" ([wp22]). Clients observe this as:

- a new `groupKeyId` in incoming chunks;
- `getLastE2EEGroupSharedKey` returning a new generation, or `NOT_FOUND`;
- error 99 on send.

Who generates the new key (the server invalidates, the next sender creates) is **[INFERENCE]**
from client behaviour (linejs, OkLine, beeper all register on `NOT_FOUND` or 99). The server
enforces the 50-member cap (error 100).

---

## 10. Media E2EE

### 10.1 Flow selection

Before sending media, call `determineMediaMessageFlow({chatMid})`. The result maps a content
type to `1` (legacy: upload in plaintext to `r/talk/m/{messageId}` *after* `sendMessage`;
transport-only) or `2` (E2EE media). Cache it for `cacheTtlMillis`. On error 122
(`REFRESH_MEDIA_FLOW`), drop the cache ([ok-mediaflow], [ok-retry], [bl-lsdoc]).

### 10.2 Key derivation and encryption

From the whitepaper ([wp22] §Media Encryption) and all three implementations
([lj-derive], [lj-encmedia], [ok-derive], [ok-blob], [bl-media]):

```text
KM                      = random(32)
OKM                     = HKDF-SHA256(ikm=KM, salt=<empty>, info="FileEncryption", L=76)
encKey, macKey, iv12    = OKM[0..32], OKM[32..64], OKM[64..76]
C                       = AES-256-CTR(encKey, ctr0 = iv12 ‖ 00 00 00 00, P)
tag (image/audio/file)  = HMAC-SHA256(macKey, C)
tag (video)             = HMAC-SHA256(macKey, H_0 ‖ H_1 ‖ … ‖ H_N),  H_i = SHA256(C[i·131072 .. (i+1)·131072])
blob                    = C ‖ tag          // tag is 32 bytes
```

- An empty HKDF salt is the RFC 5869 "not provided" case: HashLen zero bytes. HMAC pads keys
  with zeros, so the two are equivalent ([ok-derive] comment).
- The counter is 128-bit big-endian in OpenSSL/Node (`aes-256-ctr`) and the low 32 bits in
  WebCrypto (`length: 32`). The two agree below 2³² blocks (64 GiB) ([lj-ctr], [ok-blob]
  comment).
- **Video random access** ([wp22] §Video Encryption): chunk `i` (131072 bytes = 8192 AES
  blocks) decrypts with counter block `iv12 ‖ to_bytes(i·8192)`. **[INFERENCE]**:
  `to_bytes` is BE32, consistent with the `00000000` start and the 32-bit WebCrypto counter.
- Decrypt order:
  1. Check that the blob is at least 32 bytes long.
  2. **Verify the tag in constant time before decrypting.** For video, verify the HMAC over
     the hash list first, then each chunk's SHA-256 while streaming.
  3. Decrypt.

  linejs tries the whole-ciphertext tag, then the chunked tag ([lj-decmedia]). **beeper does
  not verify the HMAC at all** when decrypting ([bl-media] `decryptImageData`: "`macKey` …
  for HMAC verification" is commented out). Do not copy that.

### 10.3 Upload (OBS) and message

The HTTP details (headers, `X-Obs-Params`, tokens) are in [line-api.md](line-api.md). The
crypto-relevant parts follow, from linejs `uploadMediaByE2EE` ([lj-obs-upload]) and beeper
([bl-lsdoc], [bl-obsupload]).

| Media | OBS `SID` | contentType | Tag mode | Preview object | Hash sidecar |
|---|---|---|---|---|---|
| image (incl. GIF) | `emi` | 1 | whole C | `{oid}__ud-preview`: thumbnail encrypted with the **same KM** (linejs uploads the full blob when there is no separate preview) | — |
| video | `emv` | 2 | chunked | `{oid}__ud-preview` only if a thumbnail exists | `{oid}__ud-hash` = raw `H_0‖…‖H_N` (not encrypted) |
| audio | `ema` | 3 | whole C | — | — |
| file | `emf` | 14 | whole C | — | — |

Steps:

1. Upload the blob to `POST https://obs.line-apps.com/r/talk/{SID}/reqid-{uuid}` with params
   `{"type":"file","ver":"2.0","name":…}`. The response header `x-obs-oid` gives the OID. A
   video goes up under its file name with its video MIME type (`video/mp4`) as `content-type`,
   because LINE clients stream it from OBS and give up on an anonymous
   `application/octet-stream` object
   ([linejs obs/mod.ts L352-L360](https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/obs/mod.ts#L352-L360),
   checked 2026-12-11).
2. Upload the preview and/or hash sidecar to `talk/{SID}/{OID}__ud-preview|__ud-hash`. The
   preview's returned OID must equal the main one. linejs uploads a video's preview only when
   there is a thumbnail, and its `__ud-hash` (named `hash`) only when the ciphertext is not
   empty
   ([L362-L407](https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/obs/mod.ts#L362-L407),
   checked 2026-12-11).
3. `sendMessage(contentType=N, chunks=seal({"keyMaterial":b64(KM),"fileName":name}),
   contentMetadata={SID, OID, FILE_SIZE, e2eeVersion:"2", …})`. For video add
   `e2eeMark:"2", contentType:"2", DURATION:<ms>`, and set `FILE_SIZE = len(C)` (without the
   tag). Other media send `FILE_SIZE = len(C ‖ tag)`, "the historical full length"; `DURATION`
   is sent only when the caller knows the clip length
   ([L415-L426](https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/obs/mod.ts#L415-L426),
   checked 2026-12-11). For images add `MEDIA_CONTENT_INFO = {"category":"original","fileSize":…,"extension":…,"animated":bool}`
   with the same `fileSize` ([lj-obs-meta]).
4. Download:
   1. Decrypt the chunks to get `keyMaterial` and `fileName`.
   2. `GET /r/talk/{SID}/{OID}` with header
      `X-Talk-Meta: b64(JSON{"message": b64(TBinary{4: id, 27: []})})` ([lj-obs-download]).
   3. Verify, then decrypt.

   For the preview, use `{OID}__ud-preview` with the same KM ([bl-video-preview]).

> **Keystream reuse.** The preview is encrypted under the same KM, hence the same
> `encKey`/`iv12`, as the original. Both start at counter 0. So `C_orig ⊕ C_preview =
> P_orig ⊕ P_preview` over the common prefix, and anyone holding both ciphertexts (the server)
> gets that XOR. linejs (#103) and beeper reproduce this deliberately to interoperate
> ([lj-obs-upload] lines 362-392, [bl-media] `encryptThumbnail`: "*matching LINE's E2EE
> thumbnail format*"). **[INFERENCE]**: this is a weakness of LINE's design, not a reference-
> client bug. We must do the same to interoperate.

---

## 11. Other content types: what is and is not sealed

| Item | Crypto | Notes |
|---|---|---|
| Location | sealed (v1/v2), payload in [§8.4](#84-plaintext-payloads-utf-8-json-compact) | AAD contentType 15 |
| Contact card (13) | **not sealed**: not in the sealable whitelist ([ok-sealable]) | metadata in plaintext |
| Sticker (7) | **not sealed** ([er2025]) | `STKID`/`STKPKGID` metadata visible to the server; sticker *suggestions* also leak typed keywords ([lb] §4.6) |
| Emoji (sticon) and mentions in text | `REPLACE` goes **inside** the ciphertext (OkLine/extension, [ok-serialize]); `STICON_OWNERSHIP` stays in plaintext `contentMetadata`, because OkLine's port of the extension's `EL` removes only `REPLACE` ([ok-build], checked 2026-12-11) | `MENTION` stays in plaintext `contentMetadata` **[INFERENCE]** (not in the extension's sealed set) |
| Reactions | transport only ([er2025]) | |
| Read receipts | transport only. Server timestamps, forgeable ([lb] §4.4). | |
| Unsend | `unsendMessage(seq, messageId)`, no crypto | |
| Edits | ops `EDIT_MESSAGE` (158) / `NOTIFIED_EDIT_MESSAGE` (159) carry a full `Message` that is decrypted like a normal one ([lj-edit]); metadata `EDITED`/`UPDATED_TIME` | the edited body is re-sealed by the editor **[INFERENCE]** |
| Replies | `relatedMessageId` / `messageRelationType` in plaintext ([lj-sendmsg]) | |
| URL previews | the URL is sent to the server for rendering ([er2025], [lb] §4.6) | we should render previews locally or not at all |
| 1:1 calls | secp256r1 ECDH + HKDF + SRTP `AES_CM_128_HMAC_SHA1_80`; the signaling server signs call setup ([wp22] §1:1 VoIP) | out of MVP scope |

---

## 12. E2EE key backup

- **What it is.**
  - *Backup PIN*: E2EE keys encrypted client-side with a key derived from a 6-digit PIN, then
    additionally protected by an SGX enclave server.
  - *LY Premium Backup* (June 2025): same design, with the LINE password as the secret, plus
    an E2EE backup of chat history ([er2025]).
  - Phone-to-phone *migration* is different: ephemeral ECDH, old-device public key carried in
    a QR code, keys encrypted with AES-256-GCM ([er2025] §E2EE key migration).
- **RPC surface:** `E2EEKeyBackupService` at `/EKBS4`, protocol 4 ([lj-ekbs]). Struct field ids
  come from linejs types ([lj-types-backup]):

| Method | Request | Response |
|---|---|---|
| `getE2EEKeyBackupCertificates` | `{}` | `{1: list<string> urlHashList}` |
| `getE2EEKeyBackupInfo` | `{}` | `{1: blobHeaderHash, 2: blobPayloadHash, 3: set<i32> missingKeyIds, 4: i64 startTimeMillis, 5: i64 endTimeMillis}` |
| `createE2EEKeyBackupEnforced` | `{1: blobHeader, 2: blobPayload, 3: reason}` | `{}` |
| `createLifetimeKeyBackup` | `{1: blobHeader, 2: list payloadDataList}` | `{}` |
| `restoreE2EEKeyBackup` | `{1: restoreClaim}` | `{1: recoveryKey, 2: blobPayload}` |
| `deleteE2EEKeyBackup` | — | — |

- **[UNVERIFIED]:** no public source documents the PIN KDF, the blob format, the SGX
  attestation (`urlHashList` probably names attestation certificates), or how a
  `restoreClaim` is built. No reference client implements restore.
- **What a Linux secondary needs:** nothing for the MVP. The QR/email login hand-over
  ([§5](#5-e2ee-login-key-hand-over)) already delivers every key generation the phone holds.
  Backup restore matters only for recovering keys the phone itself lost. Read-only use of
  `getE2EEKeyBackupInfo.missingKeyIds` is a possible diagnostic. Never call `create*` or
  `delete*`: they would overwrite the user's backup.

---

## 13. Client-server transport encryption (whitepaper summary)

- **Current, v2.2** ([wp22] §Client-to-Server Transport Encryption): mobile clients moved from
  SPDY 2.0 to **HTTP/2**. The earlier proprietary transport encryption is deprecated along with
  SPDY. LINE "*is in the process of migrating to TLS 1.2 and TLS 1.3*".
- **Encryption report 2025** ([er2025]):
  - "LEGY encryption" (LEGY = *LINE Event-delivery GatewaY*) was the former default. TLS
    (1.2/1.3) is now the default, with DHE/ECDHE for forward secrecy.
  - TLS 1.3 **0-RTT** has been enabled since 2021, which "reduced" the forward-secrecy cases.
  - Letter Sealing itself has **no forward secrecy**.
- **Legacy LEGY, v1.0 §3.1** (quoted in [lutwidse]): a 0-RTT handshake "*loosely based on TLS
  1.3*", ECC on **secp256k1** for key exchange and server identity, AES, HKDF.
  **Not needed**: our client speaks HTTPS to LEGY. The actual client behaviour (hosts, TLS
  settings, pinning) is in [line-protocol.md](line-protocol.md).
- **Observed:** "Drawing the LINE" saw TLS 1.2 wrapping the Letter Sealing payloads
  ([dtl] §2.1.5). LINE-Break found the iOS client does **no certificate pinning** ([lb] §4).
- **Gateway surface:** the mandatory `X-Hmac` request signature (computed in `ltsm.wasm`) is
  an *authenticity* mechanism, not encryption. See [chrome-gateway.md](chrome-gateway.md).

---

## 14. Login credential crypto (RSA)

> **Reference only. Not implemented in the MVP**, which has QR login only and no password
> handling (owner decision, 2026-12-03).

```text
rsa = getRSAKeyInfo(provider) → RSAKey{1: keynm, 2: nvalue (hex modulus), 3: evalue (hex exponent), 4: sessionKey}
pt  = len(sessionKey) ‖ sessionKey ‖ len(email) ‖ email ‖ len(password) ‖ password
ct  = RSAES-PKCS1-v1_5-Encrypt((n,e), UTF-8(pt))
LoginRequest.identifier (3) = keynm ;  LoginRequest.password (4) = lowercase hex(ct)
```

Sources: [ct-ttypes] `RSAKey`; linejs ([lj-email] lines 403-410, [lj-rsa]); OkLine
([ok-rsa]); beeper ([bl-password]).

Where the sources disagree on the length prefix:

| Source | Prefix | Behaviour beyond ASCII |
|---|---|---|
| linejs, OkLine | `chr(len(s))`: UTF-16 code units, the whole string then UTF-8 encoded | a non-ASCII field gets a "character count" prefix; a prefix ≥ 0x80 becomes 2 UTF-8 bytes |
| beeper | one raw byte = UTF-8 **byte** length, fields > 255 bytes rejected | |

All three agree for ASCII. Which one the server expects for non-ASCII passwords is
**[UNVERIFIED]**. Implement the JS behaviour (it mirrors the official extension `main.js`
quoted by OkLine), restrict v1 to ASCII passwords, and surface an error otherwise.

`getRSAKeyInfo` provider: linejs passes `0` (`UNKNOWN`), OkLine passes `LINE` (1)
([lj-rsakey], [ok-rsa]). After a failed attempt the server invalidates the RSA key, so fetch a
fresh one for each attempt ([bl-lsdoc]). `rsa-verify.ts` in linejs is misnamed: it performs
*encryption* ([lj-rsa]).

---

## 15. Test vectors

### 15.1 Vectors in linejs tests (MIT, reusable in Rust unit tests)

| Test | What it fixes |
|---|---|
| [lj-test-siv] `aes_gcm_siv.test.ts` L5-L28 | RFC 8452 §C.2 AES-256-GCM-SIV: key `01 00…00`, nonce `03 00…00`, AAD `01`, pt `0200000000000000` |
| [lj-test-clamp] `group_key_clamp.test.ts` L21-L30 | RFC 7748 §5.2: scalar `a546e36b…449ac4`, u `e6db6867…ab1c4c` → `c3da5537…a28552`, through the unclamped ladder on a clamped key |
| [lj-test-clamp] L40-L48, L71-L88 | an unclamped group key agrees with its unclamped public key; decrypt reads both conventions |
| [lj-test-clamp] L90-L118 | generated group keys are clamped; the wrap round-trips with P7/P8 |
| [lj-test-keychain] `login_keychain.test.ts` L10-L64 | full keychain fixture: privs `Buffer.alloc(32, i+1)`, secret `alloc(32, 99)`, server priv `alloc(32, 100)`, Compact `E2EEKeyChain`, P7 CBC. Selects id 80 of 8 entries. |
| [lj-test-keychain] L66-L137 | negative cases: missing id, invalid pair, duplicate ids, deferred server verification |
| [lj-test-media] `keymaterial_hmac.test.ts` L30-L117 | media round-trip, tamper/wrong-KM/truncation rejection, chunked video tag over 2 × 128 KiB + 4097 bytes |
| [lj-test-loc] `location_decrypt.test.ts` L109-L177 | AAD contentType 15 and key selection for sent/received locations |
| [lj-test-keysel] `key_selection.test.ts` L102-L170 | self-key chosen by receiverKeyId (received) or senderKeyId (sent) |
| [lj-test-pkcache] `publickey_cache.test.ts` L49-L73 | `(mid, keyId)` cache isolation |
| [lj-test-gks] `group_key_selection.test.ts` L121-L294 | per-generation group-key cache and fallback rules |
| [lj-test-register] `register_keypair.test.ts` L5-L34 | `registerE2EEPublicKey` sends a raw 32-byte `keyData` |
| [lj-test-respond] `respond_e2ee.test.ts` L36-L72 | `respondE2EELoginRequest` wire shape |
| [lj-test-upload] `upload_e2ee.test.ts` L229-L255, L400-L446 | media metadata, `__ud-preview` / `__ud-hash` paths, hash-sidecar content |

### 15.2 Independent vectors

- **OkLine, MIT** ([ok-test-blob]): `encrypt_blob(KM = 00 01 … 1f, P = "okline")` →
  `b64 = OgtqusWMqZLZ+9pICPfDisnDS5CoOqmDISRWpW794GeFPdNFmWI=`.
- **beeper deterministic-vector *inputs*** ([bl-vector] L209-L245) are reused below. beeper logs
  the outputs but does not pin them.

### 15.3 Known-answer vectors computed for this page

These were computed on 2026-12-03 with Bun's `node:crypto` (OpenSSL), following the formulas in
this page; the script is in [Appendix A](#appendix-a-vector-script). The media vector
reproduces OkLine's pinned vector byte-for-byte, which cross-validates the HKDF/CTR/HMAC
reading. The other vectors check *self-consistency with this spec*, not LINE servers. Validate
them once against a real message ([§19](#19-open-questions--risks)).

Live check, 2026-12-11 ([issue #50](https://github.com/haruki-nikaidou/line4linux/issues/50),
`DESKTOPWIN`): the line4linux implementation of these formulas opened real Letter Sealing
**v2** messages: 1:1 texts, 1:1 E2EE images (sealed metadata plus the §10 media decryption and
MAC check of the OBS download) and group texts (`getE2EEGroupSharedKey`, group key unwrap,
§9). Every sealed message had chunks of 16, *n*, 12, 4 and 4 bytes (§8.2). No v1 message
arrived. No real vector is recorded here, because one would need real keys and mids (hard
rule 3).

```text
# Keys (beeper vector_test.go inputs)
sender_priv   = a546e36bf0527c9d3b16154b82465edd62144c0ac1fc5a18506a2244ba449ac4
receiver_priv = 4b66e9d4d1b4673c5ad22691957d6af5c11b6421e0ea01d42ca4169e7918ba0d
sender_pub    = 1c9fd88f45606d932a80c71824ae151d15d73e77de38e8e000852e614fae7019
receiver_pub  = ff63fe57bfbf43fa3f563628b149af704d3db625369c49983650347a6a71e00e
S = X25519(sender_priv, receiver_pub) = X25519(receiver_priv, sender_pub)
  = 739311d35d8d3c41da4062c799a6c748808a31343facaaa7aa7e311908c1846e

# v2 (to=u8ae764e8e69e6bd4ecdd9b6ea0c40fce from=uf1a2b3c4d5e6f7a8b9c0d1e2f3a4b5c6 sid=42 rid=99 ct=0)
salt  = 0102030405060708090a0b0c0d0e0f10
nonce = 0000000000000001aabbccdd
M     = {"text":"hello from pure Go V2 test vector"}
Key   = 08525a357a40bfdee9ca78de8490a9ec3bb764104d72b1282f8923c394b207a9
AAD   = 75386165373634653865363965366264346563646439623665613063343066636575663161
        32623363346435653666376138623963306431653266336134623563360000002a00000063
        0000000200000000                                            (82 bytes)
C     = 2e4b593f4113650250bf8433720cd30ad6b2985a9b8b232393ecd9de71d154e31d55ebbaea793ef5efb1349c
tag   = babbeb3b38f41bd1000fdedf3e7ed36f
chunks = [salt, C‖tag, nonce, 0000002a, 00000063]

# v1 (same S)
salt  = 0102030405060708        M = {"text":"hello v1"}
Key   = c5010add0bfb59d3b73d8d765cc2bf65ed764978601954479be64a4e76cda8d4
IV    = 322293ea206aa75cc945b47db39ce7d2
C     = aeac94fb19c768448389b8634720fe19f680459dabbfb81874dd0f51f2720da9
MAC   = 48a290fe128bb2cb6294c3641f1103eb

# Group-key wrap (creator = sender_priv, member = receiver_pub; S as above)
g_priv   = 404142434445464748494a4b4c4d4e4f505152535455565758595a5b5c5d5e5f   (already clamped)
g_pub    = 79a631eede1bf9c98f12032cdeadd0e7a079398fc786b88cc846ec89af85a51a
wrapKey  = 85710b8b9a957c2c5b302fb9af3a5b5c298b5d17f98d8b6735634ccae07837ea
wrapIV   = b27e6b6e7ea8e949926cc0fccee8dfe4
wrapped  = 9909fa6c8b74e1e5380085ca49e77e9fcc3112c3742ee99ebcc280c843468e9b
           52c10292b9d73e8212a99bfbb8644d30                                   (48 bytes)
group S for sender = X25519(g_priv, sender_pub) = X25519(sender_priv, g_pub)
         = 98e7c11bb414fdccef0908b6cbce8b2cfe10783ea42aac5db9d0421e05af4652

# Media (KM = 000102…1f)
encKey = 54480d998f8e329e5a0a33fdc64f6aee8d9b0edb7a2792f8e52c33d59b1b72e0
macKey = 682c748ebd8593d84ae2974fe79b5448cc7dbf05c419f4b554d14d3f26e25536
iv12   = 70679ffec9e08b4e8f569eb1
blob("okline") b64 = OgtqusWMqZLZ+9pICPfDisnDS5CoOqmDISRWpW794GeFPdNFmWI=   (== OkLine)

# Email-login secret (PIN "123456", pub = receiver_pub)
secret = a9af221c1611b6b99c1b9e9f388d82f4ae07ccad71c01035f695506a02db5ad3
# deviceSecret with S above and encryptedKeyChain := wrapped (dummy input)
deviceSecret = d1f4e0a6deeab58528b35de2d21cc06b
```

---

## 16. Security analysis summary and client decisions

### 16.1 Published results

| Work | Target | Findings |
|---|---|---|
| Isobe & Minematsu, ESORICS 2018 ([im18], [hyogo]); IEICE 2020 follow-up | LS v1 | (1) a malicious *group member* can impersonate other members or forge their messages; (2) in 1:1, a malicious user can impersonate or forge under certain assumptions, because of how the key exchange is reused; (3) the v1 encryption/MAC scheme (a 128-bit AES-ECB "MAC" over a folded hash) is too weak against nation-state computation. Accepted by the LINE bug bounty in Dec 2017. LINE answered that server-side checks prevent the attacks unless LINE itself is malicious. v2 was designed with the authors ([er2025]). |
| Espinoza et al. 2017; Shi & Yoneyama 2019 (ProVerif) | LS v1 | no replay resilience and no forward secrecy (cited in [dtl] §1.1) |
| "Drawing the LINE" (Dowling, Gope, Nisa, Wimalasiri), arXiv 2602.18370, Feb 2026 ([dtl]) | LS v2 1:1 | key indistinguishability and message authentication hold. **No FS, no PCS, no replay protection, no KCI resistance** (static-static DH). Proposes LINEvDR, a double ratchet. Bot messages are not E2EE. |
| "LINE-Break" (Aranha, Blatchley Hansen, Mogensen), ASIA CCS '26 ([lb], [lbsite]); also IACR ePrint 2026/2649 ([lb-eprint], same abstract) and Black Hat EU 2025 slides ([lb-bh], no extra technical content beyond the paper) | LS v2 | (a) **replay / reorder / drop**: stateless protocol; the server-side replay filter can be bypassed via `reqSeq` encodings. (b) **impersonation**: any chat member can create valid messages "from" others, in 1:1 by swapping AAD direction and key ids, and in groups trivially. (c) forged read receipts. (d) plaintext leakage via sticker suggestions and URL previews. (e) group-key rotation is not bound to membership. The iOS client does no certificate pinning. Disclosed 2025-06-06; LY confirmed. |

Note: LINE-Break's §3.1 pseudocode labelled "Version 1" actually shows the v2 construction
(16-byte salt, GCM). Use the whitepaper for v1 ([wp22]). **[INFERENCE]** that this is an
editorial slip.

### 16.2 Interop constraints vs our choices

**Mandatory for interoperability.** We cannot change these:

- static X25519 identity keys shared across the user's devices;
- `SHA256(S‖salt‖"Key")`;
- AES-GCM v2 with the 82-byte AAD;
- the v1 fallback when a peer negotiates `specVersion = 1`;
- group keys wrapped with saltless CBC;
- `S = X25519(g_priv, sender_pub)`;
- media KM reused for the preview (keystream reuse);
- RSA PKCS#1 v1.5 for credentials;
- an unauthenticated keychain CBC.

**Client-side choices.** We can and should do these:

| # | Decision | Rationale |
|---|---|---|
| D1 | Verify the v1 MAC (constant time) **before** CBC decryption; strict PKCS#7; never retry with padding disabled | whitepaper; linejs and CHRLINE skip it |
| D2 | Verify the media HMAC (and the video hash list, then per-chunk hashes) before decrypting or displaying | beeper skips it |
| D3 | Reject unknown key ids: no "latest key" fallback; show a distinct state per case | avoids confusing errors and silent key confusion |
| D4 | Fetch peer keys by exact `(mid, keyId)`; validate 32-byte length; reject all-zero shared secrets (aws-lc-rs does this) | |
| D5 | **Key-change notices (TOFU):** persist the first-seen `(mid → keyId, pubkey)`. When a peer's current key id or key bytes change, show a notice in the chat. Offer a fingerprint view. The official format is **[UNVERIFIED]**; display `SHA-256(pub)` in groups of hex digits and label it "line4linux fingerprint". | the whitepaper relies on out-of-band fingerprint checks ([wp22]) |
| D6 | **Replay detection:** store `(chatMid, from, salt)` for each decrypted message; flag duplicates as "possible replay" instead of showing them as new | [lb] §4.1, [dtl] §3 |
| D7 | **Plan of record (owner decision, 2026-12-03):** when a peer or group cannot use Letter Sealing (peer `specVersion = -1`, a member without a key, error 98, media flow V1), ask the user **once per chat** before sending in plaintext. After that, show a persistent 「暗号化されていません」 badge on the chat. There is never a silent downgrade; beeper downgrades silently ([bl-lsdoc]). | owner decision |
| D8 | Generate group keys clamped with a CSPRNG; never reuse; wrap with our latest key | [lj-clamp]; the CHRLINE constant-key bug |
| D9 | (Reference only: e-mail login is not in the MVP.) A CSPRNG 6-digit PIN for e-mail E2EE login, never a constant. | linejs default `114514` |
| D10 | Validate every keychain pair and cross-check with `getE2EEPublicKeys`; never register or rotate identity keys | [§5.4](#54-keychain-plaintext-and-validation), [§4.4](#44-rotation-and-what-a-secondary-device-must-not-do) |
| D11 | Do not request server-side URL previews or sticker suggestions by default | leakage per [lb] §4.6 and [er2025] |
| D12 | Treat group message authorship as unauthenticated in the UI copy (no "verified sender" wording) | the impersonation results |

---

## 17. Rust mapping

### 17.1 Primitive → crate

Checked on docs.rs on 2026-12-03 against `aws-lc-rs` **1.19.0** ([awslc], [awslc-cipher],
[awslc-aead], [awslc-rsa], [awslc-agree]):

| Primitive | aws-lc-rs 1.x API | Available? | Notes and alternatives |
|---|---|---|---|
| X25519 (static keys) | `agreement::PrivateKey::from_private_key(&X25519, &[u8;32])`, `compute_public_key()`, `agreement::agree(&priv, UnparsedPublicKey::new(&X25519, pub), …)`; export via `AsBigEndian<Curve25519SeedBin>` | **yes** | clamps internally |
| X25519 *unclamped* ladder (legacy group keys) | — | **no** | `curve25519-dalek` 5.x `MontgomeryPoint::mul_bits_be` ([dalek]); only for decrypting groups created by buggy clients |
| SHA-256 | `digest::digest(&SHA256, …)` / `digest::Context` | yes | |
| HMAC-SHA256 (+ constant-time verify) | `hmac::sign`, `hmac::verify` | yes | |
| HKDF-SHA256 (empty salt, info, L=76) | `hkdf::Salt::new(HKDF_SHA256, &[])` → `extract(km).expand(&[b"FileEncryption"], Len76)` | yes | needs a small `KeyType` impl returning 76 |
| AES-256-GCM, 12-byte nonce | `aead::LessSafeKey` + `AES_256_GCM`, `Nonce::assume_unique_for_key` | yes | `NONCE_LEN` is fixed at 96 bits |
| AES-256-GCM, 16-byte nonce (CHRLINE senders) | — | **no** | RustCrypto `aes-gcm` 0.11 `AesGcm<Aes256, U16>` ([aesgcm]); receive-only compatibility |
| AES-256-GCM-SIV | `aead::AES_256_GCM_SIV` | yes | [§5.5](#55-aes-gcm-siv-encrypted-qr-identifier-unverified-usage) |
| AES-256-CBC + PKCS#7 | `cipher::PaddedBlockEncryptingKey::cbc_pkcs7` / `PaddedBlockDecryptingKey::cbc_pkcs7` with `EncryptionContext::Iv128` | yes | v1 messages, group wrap |
| AES-256-CBC, no padding | `cipher::EncryptingKey::cbc` / `DecryptingKey::cbc` | yes | keychain decrypt fallback |
| AES-256-ECB (one block) | `cipher::EncryptingKey::ecb` (`OperatingMode::ECB`) | **yes** | v1 MAC, email `secret`, `deviceSecret` |
| AES-256-CTR | `cipher::EncryptingKey::ctr` / `DecryptingKey::ctr` with `less_safe_encrypt(…, EncryptionContext::Iv128(iv12‖ctr))` | yes | streaming: `StreamingEncryptingKey::ctr` |
| RSA PKCS#1 v1.5 **encryption** | `rsa::Pkcs1PublicEncryptingKey::new(PublicEncryptingKey)`; build the key from `(n, e)` via `rsa::PublicKeyComponents { n, e }` → `TryInto<PublicEncryptingKey>` | **yes** | no need for the `rsa` crate. Check the modulus size ≥ 1024. |
| RSA signature verify | `signature::RsaPublicKeyComponents::verify` / `RSA_PKCS1_*` | yes | no LINE flow needs it (linejs `rsa-verify.ts` is misnamed) |
| Constant-time compare | `constant_time::verify_slices_are_equal` | yes | |
| CSPRNG | `rand::fill` | yes | |

Result: aws-lc-rs covers everything mandatory. The only gaps are legacy-compatibility paths:
the unclamped ladder and 16-byte GCM nonces. That avoids pulling in RustCrypto `aes`, `cbc`,
`ctr`, `ecb`, `rsa` or `x25519-dalek`.

### 17.2 Missing or misconfigured workspace dependencies

The workspace `Cargo.toml` declares `aws-lc-rs = "1"` and none of the following:

| Need | Suggested crate | Why |
|---|---|---|
| Secret Service keyring | `oo7` 0.7 (async, tokio feature default, MIT; Secret Service D-Bus, with a file backend + portal when sandboxed) ([oo7]). Alternative: `keyring` 3 with the Secret Service backend. | owner requirement; see [linux-platform.md](linux-platform.md) |
| Zeroizing secret buffers | `zeroize` (with `Zeroizing<[u8; 32]>`) | raw private keys, group keys, KM, PIN |
| JSON payloads | `serde` + `serde_json` | plaintext payloads, LF1 and gateway JSON |
| base64 | `base64` | chunks on the gateway, keychain fields, KM |
| Thrift Compact codec | in-house in `line-protocol` | keychain plaintext ([§5.4](#54-keychain-plaintext-and-validation)) |
| Optional: unclamped X25519 | `curve25519-dalek` 5 | [§4.5](#45-clamping) |
| Optional: 16-byte-nonce GCM | `aes-gcm` 0.11 | [§7.3](#73-nonce) |

`aws-lc-rs` builds from C. Non-FIPS builds need a C compiler but not CMake, Go or bindgen
([awslc]). On NixOS, provide `cc` in the dev shell. Note that `reqwest` uses `native-tls`
(OpenSSL) while crypto uses AWS-LC; that is fine, as they are independent.

### 17.3 Secret handling and storage

| Secret | Where | How |
|---|---|---|
| Identity keychain (all generations `keyId → priv32`) | **Secret Service** item per account (attributes `app=line4linux`, `mid`, `kind=e2ee-keychain`); value = serialized map | load once into `Zeroizing` buffers in the daemon; never send over IPC to the GUI |
| SQLCipher database key (raw 256-bit) | **Secret Service** item (`kind=db-key`) | generated once with `aws_lc_rs::rand::fill`; applied as the first statement on every connection with `PRAGMA key = "x'<64 hex>'"` (raw key, so SQLCipher skips its PBKDF2) ([sqlcipher-key]); zeroize the hex string after use |
| Access/refresh tokens, certificate | Secret Service | owned by [linux-platform.md](linux-platform.md) and [line-api.md](line-api.md) |
| Group shared keys `(chatMid, groupKeyId) → priv32` | SQLCipher DB, as plain columns | too many for the keyring; as sensitive as identity keys for that group, protected by the DB key |
| Peer public keys `(mid, keyId) → pub32` + first-seen timestamp | SQLCipher DB | public. Used for TOFU ([§16](#16-security-analysis-summary-and-client-decisions) D5). |
| Per-chat v2 nonce counter | SQLCipher DB | monotonic; never reset |
| Replay set `(chatMid, from, salt)` | SQLCipher DB | can be pruned by age |
| Decrypted message bodies, media KM (`ENC_KM` / `keyMaterial`) | SQLCipher DB, as plain columns | KM gives access to the media on OBS, so it stays inside the encrypted DB only |

**Owner decision (2026-12-03):** the whole SQLite database is encrypted with SQLCipher. There
is **no per-row encryption**.

**Is a separate key-encryption key (KEK) for group keys still needed? No.** It would be a
second 32-byte secret in the same Secret Service collection as the DB key, unlocked by the
same login session, and read by the same daemon process. Anyone able to read the DB key can
read the KEK too, so it adds no protection against any attacker the DB key does not already
stop. It would also add a second AEAD layer, nonce management and a rekey path for no gain.

What *does* still deserve separation is the **identity keychain**, which stays in Secret
Service rather than in the DB, for three reasons:

1. It is the root of every E2EE secret.
2. It is small.
3. Keeping it out of the DB means that if only the DB file and its key leak (for example the
   DB key ends up in a log, or the DB is copied together with that one secret), stored history
   and group keys are exposed, but the attacker still cannot decrypt *future* 1:1 messages.
   **[INFERENCE]**: this is a modest gain, chosen because it costs nothing.

Build: **verified** by a probe build (SQLCipher 4.20.0 on SQLite 3.54.1 under sqlx). The raw-key
pragma works, and opening the DB without the key fails with SQLite error code 26
(`SQLITE_NOTADB`). See [linux-platform.md](linux-platform.md) §4.8 for the build
configuration.

Rules:

- Never log chunks, keys, KM, PINs or plaintext. Keep `tracing` fields to ids and lengths.
- Prefer `aws_lc_rs::agreement::PrivateKey` objects over raw bytes when computing. Keep raw
  bytes in `Zeroizing` only at the storage boundary.
- The login ephemeral key (`e_priv`) and PIN are dropped and zeroized once login finishes.

### 17.4 Cross-check: softnetics/line-rs

> **Owner decision (2026-12-03):** softnetics/line-rs is a **reference only**. line4linux-rs
> writes its own crates on aws-lc-rs, and adds a RustCrypto crate only where aws-lc-rs has a
> gap: today only `curve25519-dalek` (unclamped read fallback) and `aes-gcm` (non-12-byte GCM
> nonces), both optional ([§17.1](#171-primitive--crate)).

softnetics/line-rs (MIT, edition 2024) is a Rust port of linejs @ `884203c`, cloned for this
check. It implements Letter Sealing entirely with RustCrypto, not aws-lc-rs ([lr-cargo]):
`aes` 0.8, `cbc` 0.1, `ctr` 0.9 (`Ctr32BE`, matching WebCrypto's 32-bit counter), `ecb` 0.1,
`aes-gcm` 0.10, `aes-gcm-siv` 0.11, `hkdf`/`hmac`/`sha2`, `rsa` 0.9 (PKCS#1 v1.5 from hex
n/e, [lr-rsa]) and `x25519-dalek` 2 (`x25519()`, clamping).

Findings that confirm or refine this page:

- **Same algorithms** as [§6](#6-letter-sealing-v1-11) to [§10](#10-media-e2ee): the
  saltless/salted key and IV derivation, the AAD, the keychain decrypt, the `deviceSecret`,
  and HKDF with 76 output bytes ([lr-crypto]).
- **v1 MAC:** checked before decrypting ([lr-v1]), but with a plain `!=` comparison, which is
  not constant time. Use `constant_time::verify_slices_are_equal`.
- **GCM nonces:** encryption only accepts 12 bytes. Decryption accepts **1–32-byte** nonces by
  instantiating `AesGcm<Aes256, U1..U32>` ([lr-gcm]). This confirms the 16-byte-nonce
  compatibility gap in aws-lc-rs and the RustCrypto workaround in [§17.1](#171-primitive--crate).
- **No unclamped X25519 ladder,** and its group keys are generated unclamped
  ([lr-groupkey], see [§4.5](#45-clamping)). Our requirement stays: clamp generated keys, and
  use `curve25519-dalek` `mul_bits_be` only as an optional read fallback.
- **Raw AES-ECB:** line-rs needs the `ecb` crate. aws-lc-rs provides
  `cipher::EncryptingKey::ecb` natively, so one crypto backend remains enough for us.

---

## 18. Implementation notes for line4linux-rs

These notes follow the integrator's canonical crate map; this page's work is placed as follows.

```text
line-core      (lib, no IO/crypto)  domain types only: Message{to, from, contentType, contentMetadata, e2ee state
                                    enum: Sealed v1/v2 | Plain | CannotDecrypt{reason}}, key-change / fingerprint
                                    display types, ids/mids. No keys, no aws-lc-rs.
line-protocol  (lib, wire + crypto) Thrift codecs for E2EEPublicKey, E2EEGroupSharedKey, E2EEKeyChain (Compact),
                                    E2EENegotiationResult, Message{chunks}, LoginRequest; OBS media HTTP incl.
                                    __ud-preview/__ud-hash and X-Talk-Meta. `line_protocol::e2ee`: all pure
                                    crypto of this page (§6–§10, §5 hand-over, §14 RSA) on aws-lc-rs, RustCrypto
                                    only for the §17.1 gaps; §15 vectors live here as unit tests.
line-api       (lib)                typed TalkService/AuthService calls of §4.2, LF1 long-poll, confirmE2EELogin,
                                    determineMediaMessageFlow; QR ForSecure + PIN and e-mail login flows that call
                                    `line_protocol::e2ee` for the secret/keychain/deviceSecret; Thrift ↔ line-core.
line-service   (lib, daemon engine) E2EE key management: KeyStore (identity keychain + group keys per
                                    generation), PeerKeyCache(mid,keyId), NegotiationCache(ttl); send pipeline with
                                    the §4.3 retry table; receive pipeline (§7.4); media pipeline (§10); TOFU + replay
                                    tracking; oo7 (keychain, DB key, tokens) and SQLCipher via sqlx (§17.3).
line-ipc       (lib)                events/requests for: login PIN display, "key changed", "not E2EE", "cannot decrypt",
                                    fingerprint view. Never carries private keys, group keys or media KM.
line-daemon    (bin)                wires line-service to line-ipc; notifications show only decrypted previews per
                                    user setting. No crypto of its own.
line-gui       (bin)                displays the above states; no network, keyring, DB or crypto.
mocked-server  (bin)                fake LEGY implementing the §4.2 RPCs with `line_protocol::e2ee` and synthetic
                                    keys, so seal/open/group-wrap/keychain round-trips run offline.
```

Notes on the map (kept as given):

- Concern: the map lists "Letter Sealing, media crypto and E2EE login hand-over crypto" for
  `line_protocol::e2ee`. The §14 RSA and §5.2 e-mail-login functions in the sketch below are
  reference only and are **not built for the MVP** (QR login only).
- Concern: the QR login PIN (from `createPinCode`, §5.1) must cross `line-ipc` to be displayed.
  This is acceptable: it is single-use and short-lived, and the socket is SO_PEERCRED-checked.
  It must not be logged or persisted.

Crypto API sketch for `line_protocol::e2ee` (Rust-flavoured pseudocode):

```rust
pub struct Secret32(Zeroizing<[u8; 32]>);
pub fn x25519(priv_: &Secret32, pub_: &[u8; 32]) -> Result<Secret32>;           // aws-lc agree()
fn kdf_key(s: &[u8], salt: &[u8]) -> [u8; 32] { sha256(&[s, salt, b"Key"]) }       // P2/P7
fn kdf_iv(s: &[u8], salt: &[u8]) -> [u8; 16] { fold(sha256(&[s, salt, b"IV"])) }   // P3/P7

pub struct Envelope<'a> { to: &'a str, from: &'a str, sender_key_id: i32, receiver_key_id: i32, content_type: i32 }

pub fn seal_v2(s: &Secret32, env: &Envelope, nonce_ctr: u64, m: &[u8]) -> Result<[Vec<u8>; 5]> {
    let salt = rand::<16>();
    let key = kdf_key(s, &salt);
    let nonce = [nonce_ctr.to_be_bytes().as_slice(), &rand::<4>()].concat();
    let aad = [env.to.as_bytes(), env.from.as_bytes(), &be32(env.sender_key_id),
               &be32(env.receiver_key_id), &be32(2), &be32(env.content_type)].concat();
    let ct_tag = aes256gcm_seal(&key, &nonce, &aad, m)?;
    Ok([salt.into(), ct_tag, nonce, be32(env.sender_key_id).into(), be32(env.receiver_key_id).into()])
}

pub fn open_v1(s: &Secret32, chunks: &[Vec<u8>; 5]) -> Result<Vec<u8>> {
    let (salt, c, mac) = (&chunks[0], &chunks[1], &chunks[2]);
    let key = kdf_key(s, salt);
    let expect = aes256_ecb_block(&key, &fold(sha256(&[c])));
    constant_time::verify_slices_are_equal(&expect, mac)?;                          // D1: MAC first
    aes256_cbc_pkcs7_decrypt(&key, &kdf_iv(s, salt), c)
}

pub fn wrap_group_key(creator: &Secret32, member_pub: &[u8; 32], g: &Secret32) -> Result<Vec<u8>> {
    let s = x25519(creator, member_pub)?;
    aes256_cbc_pkcs7_encrypt(&kdf_key(&s.0, &[]), &kdf_iv(&s.0, &[]), &g.0[..])     // 48 bytes
}

pub fn media_keys(km: &[u8; 32]) -> (Secret32 /*enc*/, Secret32 /*mac*/, [u8; 12] /*iv*/);  // HKDF L=76
pub fn media_verify_then_decrypt(km: &[u8; 32], blob: &[u8], chunked_tag: bool) -> Result<Vec<u8>>;
pub fn login_secret(pin6: &str, e_pub: &[u8; 32]) -> [u8; 32];                       // AES-ECB(SHA256(pin))
pub fn device_secret(s: &Secret32, enc_keychain: &[u8]) -> [u8; 16];                // P10
pub fn decrypt_keychain(e_priv: &Secret32, server_pub: &[u8], ct: &[u8]) -> Result<Vec<KeyPair>>; // §5.4 + validation
pub fn rsa_credentials(n_hex: &str, e_hex: &str, session_key: &str, email: &str, pw: &str) -> Result<String>; // §14
```

Receive pipeline (`line-service`):

1. `chunks.len() >= 5`? Otherwise the message is not sealed.
2. Determine the version from `e2eeVersion`, cross-checked against `chunks[0].len()` (8 or 16).
3. Decode `sid`/`rid` with `byte2int`.
4. Select keys (§7.4). For groups, use the cache entry `(to, rid)`; if absent, call
   `getE2EEGroupSharedKey` and unwrap.
5. Open: v2 GCM with the envelope AAD and numeric `contentType`, or v1 MAC-then-CBC.
6. Parse the JSON and merge `REPLACE` / `keyMaterial` / `fileName`.
7. Record replay and TOFU state; persist.

Send pipeline:

1. Check the sealable whitelist and `allowedTypes`. For media, check the media flow.
2. Negotiate the peer key (1:1) or fetch the latest group key; register one on `NOT_FOUND`.
3. Seal with our latest key id; bump the per-chat counter.
4. Send with `contentMetadata {e2eeVersion:"2", contentType:"<n>"}` and set
   `Message.contentType`.
5. On error codes, apply the [§4.3](#43-relevant-enums) table (≤ 3 retries).

Testing: put [§15](#15-test-vectors) into `line-protocol` (`line_protocol::e2ee`) unit tests,
and port the linejs negative cases (keychain validation, per-generation group cache,
`(mid, keyId)` cache) to `line-service` tests against `mocked-server`.

---

## 19. Open questions / risks

1. ~~Plaintext fallback policy~~. **Resolved 2026-12-03 (plan of record):** ask once per chat,
   then show a persistent 「暗号化されていません」 badge (D7 in
   [§16.2](#162-interop-constraints-vs-our-choices)).
2. ~~At-rest encryption of message history~~. **Resolved and verified 2026-12-03:** the whole
   DB uses SQLCipher with a raw 256-bit key in Secret Service, and there is no per-row
   encryption or KEK ([§17.3](#173-secret-handling-and-storage)). A probe build verified the
   sqlx integration (see [linux-platform.md](linux-platform.md) §4.8).
3. **Fingerprint format** shown by the official app is unknown **[UNVERIFIED]**. Our D5 format
   will not match LINE's, so users cannot compare across clients until it is known.
4. ~~**Live validation of [§15.3](#153-known-answer-vectors-computed-for-this-page).**~~
   **Done 2026-12-11:** a real v2 1:1 text, a 1:1 E2EE image and a group text all decrypted
   (§15.3). v1 is still unchecked against live traffic.
5. **Gateway-surface keychain format** and the `publicKey` prefix byte
   ([§5.6](#56-gateway-surface-notes)). **Out of scope:** the owner chose the Native Thrift
   surface only (default `DESKTOPWIN`). Keep the "last 32 bytes" tolerance anyway, because it
   is free.
6. **Key rotation by the phone** leaves the Linux client unable to decrypt until re-login. The
   detection heuristics ([§4.4](#44-rotation-and-what-a-secondary-device-must-not-do)) are
   **[INFERENCE]**.
7. **Message resend ops (75/76) and key-exchange ops (73/74/143)** are unimplemented in every
   reference client. Old-key messages may stay unreadable on our side.
8. ~~Non-ASCII passwords~~ in RSA login ([§14](#14-login-credential-crypto-rsa)). **Moot for the
   MVP:** it has QR login only and no password handling.
9. **Video preview/keystream reuse** is a LINE design weakness that we must reproduce for
   interop. Document it for users of sensitive media.
10. **Account risk.** Unofficial clients may be flagged by LINE. Crypto mistakes such as
    unclamped keys, the CHRLINE constant group key, or wrong AAD produce visible failures on
    other users' devices, which raises detection risk.
11. **Key backup restore** cannot be implemented from public information
    ([§12](#12-e2ee-key-backup)).

---

## 20. Sources

Every pinned link below is a permalink at the commit SHA listed in the Status note.

**Official**

- [wp22] LY Corporation, *LINE Encryption Overview* v2.2, 2025-12-16. The primary spec for
  v1/v2, group, media, VoIP and transport.
  <https://www.lycorp.co.jp/en/privacy-security/line-encryption-whitepaper-ver2.2.pdf>.
  v2.1 (2021-11-29) at <https://scdn.line-apps.com/stf/linecorp/en/csr/line-encryption-whitepaper-ver2.1.pdf>
  returned HTTP 403 on 2026-12-03. According to the v2.2 revision table, v2.2's only change is
  "Update for Media E2EE", and LINE-Break analysed v2.1 with the same v1/v2 algorithms.
- [er2025] LY Corporation, *LINE Encryption Report (2025)*, last revised 2026-02. Scope tables,
  minimum versions, Backup PIN / Premium Backup (SGX), key migration (AES-256-GCM), 0-RTT.
  <https://www.lycorp.co.jp/en/privacy-security/security/transparency/encryption-report/2025/>.
- [lutwidse] Quote of whitepaper v1.0 §3.1 (legacy LEGY transport: SPDY 2.0, secp256k1, AES,
  HKDF). <https://github.com/lutwidse/Extract-Protocol-From-LINE-Write-up>.

**Academic**

- [im18] T. Isobe, K. Minematsu, *Breaking Message Integrity of an End-to-End Encryption Scheme
  of LINE*, ESORICS 2018, ePrint 2018/668 (the PDF was Cloudflare-blocked; findings taken from
  the press release and from citing papers). <https://eprint.iacr.org/2018/668>.
- [hyogo] University of Hyogo press release, 2018-08-30 (Japanese): the three attack classes
  and LINE's response.
  <https://www.hyogo-c.ed.jp/~board-bo/kisya30/3008/300830daigaku.pdf>.
- [dtl] B. Dowling, P. Gope, M. U. Nisa, B. Wimalasiri, *Drawing the LINE: Cryptographic
  Analysis and Security Improvements for the LINE E2EE Protocol*, arXiv:2602.18370 (Feb 2026).
  Formal analysis: no FS, PCS or replay protection; bots not E2EE.
  <https://arxiv.org/html/2602.18370>.
- [lb] D. F. Aranha, A. Blatchley Hansen, T. K. T. Mogensen, *LINE-Break: Cryptanalysis and
  Reverse Engineering of Letter Sealing*, ASIA CCS '26 (doi 10.1145/3779208.3805983; the ACM
  PDF was Cloudflare-blocked, so the authors' full version was read). Replay, impersonation,
  receipt forgery, sticker/URL leakage, no iOS pinning.
  <https://linebreak.info/full-paper.pdf>; [lbsite] <https://linebreak.info/>.
  Also published as IACR ePrint 2026/2649 [lb-eprint] (same abstract) and presented at Black
  Hat EU 2025 [lb-bh]. The slides restate the paper's findings and add nothing new technically.

**Code** (pinned)

- linejs (MIT): `base/e2ee/mod.ts` (the whole algorithm set), tests (vectors), `login/mod.ts`
  (QR/email flows, RSA), `obs/mod.ts` (media), `service/talk` (send/compact),
  `service/e2eekeybackup`, `types/thrift.ts` (field ids).
- CHRLINE (BSD-3): `CHRLINE/e2ee.py` (v1 decrypt, 16-byte nonce, constant group key,
  keychain). CHRLINE-Thrift (Apache-2.0): IDL for E2EE structs, error codes and op types.
- OkLine (MIT): gateway framing, media blob, login secret, RSA, media flow, retry semantics,
  fixed media vector.
- beeper/line (MIT): pure-Go v1/v2, AAD/MID handling, chunk version detection, media and video
  hash, login PIN/secret, RSA byte-length prefix, Letter Sealing behaviour matrix.
- softnetics/line-rs (MIT, Rust): crate choices and a Rust reference for the same algorithms;
  confirms the non-12-byte nonce handling; shows the unclamped group-key bug.

**Crate docs** (docs.rs, 2026-12-03): aws-lc-rs 1.19.0 [awslc] [awslc-cipher] [awslc-aead]
[awslc-rsa] [awslc-agree]; curve25519-dalek 5.1.0 [dalek]; aes-gcm 0.11.1 [aesgcm];
x25519-dalek 3.0.0 <https://docs.rs/x25519-dalek/3.0.0/x25519_dalek/>; oo7 0.7.3 [oo7].

### Appendix A: vector script

Our own code: run with `bun` or `node`.

```js
const c = require("node:crypto"), H = (b) => Buffer.from(b).toString("hex");
const priv = (r) => c.createPrivateKey({ key: Buffer.concat([Buffer.from("302e020100300506032b656e04220420","hex"), r]), format: "der", type: "pkcs8" });
const pubObj = (r) => c.createPublicKey({ key: Buffer.concat([Buffer.from("302a300506032b656e032100","hex"), r]), format: "der", type: "spki" });
const pubOf = (r) => c.createPublicKey(priv(r)).export({ format: "der", type: "spki" }).subarray(12);
const dh = (a, B) => c.diffieHellman({ privateKey: priv(a), publicKey: pubObj(B) });
const sha = (...x) => x.reduce((h, v) => h.update(v), c.createHash("sha256")).digest();
const fold = (b) => Buffer.from([...Array(16).keys()].map((i) => b[i] ^ b[i + 16]));
const be32 = (n) => { const b = Buffer.alloc(4); b.writeInt32BE(n); return b; };
const sp = Buffer.from("a546e36bf0527c9d3b16154b82465edd62144c0ac1fc5a18506a2244ba449ac4", "hex");
const rp = Buffer.from("4b66e9d4d1b4673c5ad22691957d6af5c11b6421e0ea01d42ca4169e7918ba0d", "hex");
const S = dh(sp, pubOf(rp));
const salt = Buffer.from("0102030405060708090a0b0c0d0e0f10", "hex"), nonce = Buffer.from("0000000000000001aabbccdd", "hex");
const aad = Buffer.concat([Buffer.from("u8ae764e8e69e6bd4ecdd9b6ea0c40fce"), Buffer.from("uf1a2b3c4d5e6f7a8b9c0d1e2f3a4b5c6"), be32(42), be32(99), be32(2), be32(0)]);
const g = c.createCipheriv("aes-256-gcm", sha(S, salt, Buffer.from("Key")), nonce); g.setAAD(aad);
console.log(H(S), H(Buffer.concat([g.update('{"text":"hello from pure Go V2 test vector"}'), g.final()])), H(g.getAuthTag()));
const okm = Buffer.from(c.hkdfSync("sha256", Buffer.from([...Array(32).keys()]), Buffer.alloc(0), "FileEncryption", 76));
const ctr = c.createCipheriv("aes-256-ctr", okm.subarray(0, 32), Buffer.concat([okm.subarray(64, 76), Buffer.alloc(4)]));
const C = Buffer.concat([ctr.update("okline"), ctr.final()]);
console.log(Buffer.concat([C, c.createHmac("sha256", okm.subarray(32, 64)).update(C).digest()]).toString("base64"));
```

<!-- reference links: linejs -->
[lj-xor]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/e2ee/mod.ts#L469-L476
[lj-intbytes]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/e2ee/mod.ts#L621-L637
[lj-clamp]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/e2ee/mod.ts#L41-L52
[lj-unclamped]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/e2ee/mod.ts#L78-L127
[lj-verify]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/e2ee/mod.ts#L133-L179
[lj-getlocalpub]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/e2ee/mod.ts#L224-L345
[lj-unwrap]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/e2ee/mod.ts#L346-L386
[lj-tryreg]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/e2ee/mod.ts#L388-L429
[lj-groupsecret]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/e2ee/mod.ts#L439-L467
[lj-keychain]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/e2ee/mod.ts#L495-L595
[lj-devsecret]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/e2ee/mod.ts#L597-L609
[lj-aad]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/e2ee/mod.ts#L611-L620
[lj-encmsg]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/e2ee/mod.ts#L639-L710
[lj-enctext]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/e2ee/mod.ts#L712-L741
[lj-encloc]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/e2ee/mod.ts#L775-L804
[lj-gcm]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/e2ee/mod.ts#L806-L812
[lj-dectext]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/e2ee/mod.ts#L838-L918
[lj-locdec]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/e2ee/mod.ts#L920-L940
[lj-v1dec]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/e2ee/mod.ts#L1059-L1110
[lj-v2dec]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/e2ee/mod.ts#L1112-L1188
[lj-sqrsecret]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/e2ee/mod.ts#L1195-L1204
[lj-register]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/e2ee/mod.ts#L1206-L1240
[lj-ctr]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/e2ee/mod.ts#L1240-L1272
[lj-derive]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/e2ee/mod.ts#L1347-L1372
[lj-encmedia]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/e2ee/mod.ts#L1374-L1397
[lj-decmedia]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/e2ee/mod.ts#L1399-L1428
[lj-gcmsiv]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/e2ee/mod.ts#L1430-L1470
[lj-byte2int]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/e2ee/mod.ts#L1477-L1484
[lj-sqr]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/login/mod.ts#L216-L246
[lj-sqr2]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/login/mod.ts#L248-L310
[lj-email]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/login/mod.ts#L379-L504
[lj-email2]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/login/mod.ts#L506-L600
[lj-rsakey]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/login/mod.ts#L609-L617
[lj-loginv2]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/login/mod.ts#L619-L660
[lj-confirm]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/login/mod.ts#L883-L893
[lj-respond]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/login/mod.ts#L895-L947
[lj-rsa]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/login/rsa-verify.ts#L1-L10
[lj-regendpoint]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/login/mod.ts#L22-L28
[lj-obs-upload]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/obs/mod.ts#L295-L453
[lj-obs-chunks]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/obs/mod.ts#L409-L413
[lj-obs-meta]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/obs/mod.ts#L415-L452
[lj-obs-download]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/obs/mod.ts#L455-L494
[lj-sendmsg]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/service/talk/mod.ts#L92-L181
[lj-compact]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/service/talk/compact.ts#L39-L84
[lj-ekbs]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/service/e2eekeybackup/mod.ts#L12-L44
[lj-readstruct]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/thrift/readwrite/read.ts#L137-L146
[lj-edit]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/client/client.ts#L175-L197
[lj-types-pk]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L16826-L16845
[lj-types-gsk]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L17029-L17102
[lj-types-keychain]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L7875-L7881
[lj-types-reggk]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L36449-L36488
[lj-types-regv2]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L19104-L19115
[lj-types-getgsk]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L32128-L32156
[lj-types-loc]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L14776-L14822
[lj-types-backup]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L9513-L9546
[lj-test-siv]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/e2ee/aes_gcm_siv.test.ts#L5-L28
[lj-test-clamp]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/e2ee/group_key_clamp.test.ts#L21-L118
[lj-test-keychain]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/e2ee/login_keychain.test.ts#L10-L137
[lj-test-media]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/e2ee/keymaterial_hmac.test.ts#L30-L117
[lj-test-loc]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/e2ee/location_decrypt.test.ts#L109-L177
[lj-test-keysel]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/e2ee/key_selection.test.ts#L102-L170
[lj-test-pkcache]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/e2ee/publickey_cache.test.ts#L49-L73
[lj-test-gks]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/e2ee/group_key_selection.test.ts#L121-L294
[lj-test-register]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/e2ee/register_keypair.test.ts#L5-L34
[lj-test-respond]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/login/respond_e2ee.test.ts#L36-L72
[lj-respond-test]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/login/respond_e2ee.test.ts#L36-L72
[lj-test-upload]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/obs/upload_e2ee.test.ts#L229-L446
[lj-test-edit]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/client/features/message/talk.test.ts#L10-L45

<!-- reference links: CHRLINE / CHRLINE-Thrift -->
[ch-getlocal]: https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/CHRLINE/e2ee.py#L20-L93
[ch-tryreg]: https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/CHRLINE/e2ee.py#L98-L131
[ch-keychain]: https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/CHRLINE/e2ee.py#L148-L161
[ch-devsecret]: https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/CHRLINE/e2ee.py#L163-L168
[ch-aad]: https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/CHRLINE/e2ee.py#L170-L178
[ch-enc16]: https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/CHRLINE/e2ee.py#L228-L253
[ch-fields]: https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/CHRLINE/e2ee.py#L286-L296
[ch-v1dec]: https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/CHRLINE/e2ee.py#L360-L371
[ct-ttypes]: https://github.com/DeachSword/CHRLINE-Thrift/blob/49aed159e08d8db368add63fddc6c63562187068/subs/TalkService/ttypes.thrift#L285-L403
[ct-talk]: https://github.com/DeachSword/CHRLINE-Thrift/blob/49aed159e08d8db368add63fddc6c63562187068/subs/TalkService/TalkService.thrift#L20-L59
[ct-types]: https://github.com/DeachSword/CHRLINE-Thrift/blob/49aed159e08d8db368add63fddc6c63562187068/subs/Types.thrift#L205-L725

<!-- reference links: OkLine -->
[ok-crypto-doc]: https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/okline/e2ee_crypto.py#L1-L23
[ok-crypto]: https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/okline/e2ee_crypto.py#L84-L103
[ok-serialize]: https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/okline/e2ee_crypto.py#L54-L81
[ok-build]: https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/okline/e2ee_crypto.py#L169-L200
[ok-chunks]: https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/okline/e2ee_crypto.py#L106-L132
[ok-chunks-v1]: https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/okline/e2ee_crypto.py#L135-L157
[ok-derive]: https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/okline/e2ee_crypto.py#L233-L251
[ok-blob]: https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/okline/e2ee_crypto.py#L254-L289
[ok-sealable]: https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/okline/e2ee.py#L51-L67
[ok-retry]: https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/okline/e2ee.py#L667-L710
[ok-e2ee-load]: https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/okline/e2ee.py#L111-L198
[ok-own]: https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/okline/e2ee.py#L238-L271
[ok-encuser]: https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/okline/e2ee.py#L425-L482
[ok-finish]: https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/okline/e2ee.py#L398-L423
[ok-userpub]: https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/okline/e2ee.py#L484-L490
[ok-unwrapgroup]: https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/okline/e2ee.py#L521-L549
[ok-regroup]: https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/okline/e2ee.py#L551-L595
[ok-encgroup]: https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/okline/e2ee.py#L597-L653
[ok-mediaflow]: https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/okline/services/messaging.py#L312-L324
[ok-flowenum]: https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/okline/enums.py#L231-L239
[ok-logintype]: https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/okline/enums.py#L19-L24
[ok-auth]: https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/okline/auth.py#L1-L43
[ok-hashkc]: https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/okline/hmac_signer.py#L280-L296
[ok-rsa]: https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/okline/crypto.py#L1-L77
[ok-loginsecret]: https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/okline/crypto.py#L83-L159
[ok-test-blob]: https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/tests/test_e2ee.py#L350-L361

<!-- reference links: beeper/line -->
[bl-lsdoc]: https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/readme/LETTER_SEALING.md#L36-L71
[bl-crypto]: https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/ltsm/crypto.go#L1-L36
[bl-v1enc]: https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/ltsm/crypto.go#L38-L81
[bl-v1dec]: https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/ltsm/crypto.go#L83-L124
[bl-v2enc]: https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/ltsm/crypto.go#L126-L176
[bl-deriveiv]: https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/ltsm/crypto.go#L226-L264
[bl-aad]: https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/ltsm/crypto.go#L266-L293
[bl-mid]: https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/ltsm/crypto.go#L295-L317
[bl-groupkey]: https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/ltsm/group_key.go#L20-L134
[bl-manager-load]: https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/e2ee/manager.go#L178-L338
[bl-encv2raw]: https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/e2ee/manager.go#L349-L418
[bl-ensurechan]: https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/e2ee/manager.go#L420-L477
[bl-seq]: https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/e2ee/manager.go#L472-L476
[bl-cipherver]: https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/e2ee/manager.go#L571-L592
[bl-media]: https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/connector/media.go#L260-L464
[bl-video-preview]: https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/connector/handlers/video.go#L156-L170
[bl-obsupload]: https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/line/client.go#L782-L831
[bl-loginsecret]: https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/runner.go#L1138-L1410
[bl-normpub]: https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/runner.go#L1329-L1343
[bl-password]: https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/line/password/password.go#L12-L70
[bl-vector]: https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/ltsm/vector_test.go#L209-L245

<!-- reference links: softnetics/line-rs -->
[lr-cargo]: https://github.com/softnetics/line-rs/blob/884203cb747193d83b476460a7a3a5e611f197bb/Cargo.toml#L11-L44
[lr-crypto]: https://github.com/softnetics/line-rs/blob/884203cb747193d83b476460a7a3a5e611f197bb/src/e2ee/crypto.rs#L54-L355
[lr-gcm]: https://github.com/softnetics/line-rs/blob/884203cb747193d83b476460a7a3a5e611f197bb/src/e2ee/crypto.rs#L137-L194
[lr-v1]: https://github.com/softnetics/line-rs/blob/884203cb747193d83b476460a7a3a5e611f197bb/src/e2ee/message.rs#L89-L112
[lr-groupkey]: https://github.com/softnetics/line-rs/blob/884203cb747193d83b476460a7a3a5e611f197bb/src/e2ee/keys.rs#L748-L766
[lr-rsa]: https://github.com/softnetics/line-rs/blob/884203cb747193d83b476460a7a3a5e611f197bb/src/login/rsa_crypto.rs#L1-L18
[lb-eprint]: https://eprint.iacr.org/2026/2649
[lb-bh]: https://i.blackhat.com/BH-EU-25/BHEU25-Mogensen-LINE-Break-Cryptanalysis-And-Reverse-Engineering-Of-Letter-Sealing-Final.pdf

<!-- reference links: external -->
[wp22]: https://www.lycorp.co.jp/en/privacy-security/line-encryption-whitepaper-ver2.2.pdf
[er2025]: https://www.lycorp.co.jp/en/privacy-security/security/transparency/encryption-report/2025/
[lutwidse]: https://github.com/lutwidse/Extract-Protocol-From-LINE-Write-up
[im18]: https://eprint.iacr.org/2018/668
[hyogo]: https://www.hyogo-c.ed.jp/~board-bo/kisya30/3008/300830daigaku.pdf
[dtl]: https://arxiv.org/html/2602.18370
[lb]: https://linebreak.info/full-paper.pdf
[lbsite]: https://linebreak.info/
[awslc]: https://docs.rs/aws-lc-rs/1.19.0/aws_lc_rs/
[awslc-cipher]: https://docs.rs/aws-lc-rs/1.19.0/aws_lc_rs/cipher/
[awslc-aead]: https://docs.rs/aws-lc-rs/1.19.0/aws_lc_rs/aead/
[awslc-rsa]: https://docs.rs/aws-lc-rs/1.19.0/aws_lc_rs/rsa/
[awslc-agree]: https://docs.rs/aws-lc-rs/1.19.0/aws_lc_rs/agreement/
[dalek]: https://docs.rs/curve25519-dalek/5.1.0/curve25519_dalek/montgomery/struct.MontgomeryPoint.html
[aesgcm]: https://docs.rs/aes-gcm/0.11.1/aes_gcm/
[oo7]: https://docs.rs/oo7/0.7.3/oo7/
[sqlcipher-key]: https://www.zetetic.net/sqlcipher/sqlcipher-api/#PRAGMA_key
