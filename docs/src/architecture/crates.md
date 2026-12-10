# Crate graph

The workspace has five library crates and three binaries. Dependencies point one way: from the
binaries down to `line-core`. The canonical crate map is in `AGENTS.md`; the research pages map
their own topics onto it ([linux-platform.md §11](../prepare/linux-platform.md#11-implementation-notes-for-line4linux-rs),
[line-protocol.md §9.4](../prepare/line-protocol.md#94-mapping-to-crates),
[e2ee.md §18](../prepare/e2ee.md#18-implementation-notes-for-line4linux-rs)).

```text
 app/line-gui               app/line-daemon
      │                       │          │
      │          ┌────────────┘          ▼
      ▼          ▼                crates/line-service
   crates/line-ipc                  │          │
                                    ▼          │
                             crates/line-api   │
                                    │          │
                                    ▼          ▼
                             crates/line-protocol ◄──── crates/mocked-server

 Every crate also depends on crates/line-core (edges not drawn);
 line-core depends on no workspace crate.
```

`mocked-server` is a binary and an in-process library; `line-protocol`, `line-api`,
`line-service` and `line-daemon` use it as a dev-dependency for integration tests only (for `line-protocol` that
is a dev-dependency cycle, which Cargo allows: the integration tests and `mocked-server` link
the same `line-protocol` library).

`line-service` depends on `line-protocol` directly for `line_protocol::e2ee`: the engine owns the
receive, send and media pipelines that call the pure crypto functions
([e2ee.md §18](../prepare/e2ee.md#18-implementation-notes-for-line4linux-rs)).

## Crates

| Crate | Kind | Responsibility | Contract page |
|---|---|---|---|
| `line-core` | lib | App-facing view types (ids/mids, chats, messages, contacts, profiles, events) with serde, and `Redacted<T>`. Shared by the engine `Backend` trait and the IPC protocol, so the daemon maps between them without translation. | [core.md](core.md) |
| `line-protocol` | lib | Wire level: Thrift `Value` model, binary/compact codecs and generated types; byte-level LEGY transport and identity headers; OBS media HTTP; `line_protocol::e2ee` pure crypto. | [thrift.md](thrift.md), [transport.md](transport.md), [e2ee.md](e2ee.md) |
| `line-api` | lib | Typed TalkService/AuthService clients composed on the byte-level transport; QR + PIN login; token refresh; Thrift ↔ line-core mapping; `ApiError`. | [api.md](api.md), [errors.md](errors.md) |
| `line-service` | lib | Daemon engine: `Backend` trait, session lifecycle, sync loop behind `EventSource`, send queue and rate limiter, E2EE key management, SQLCipher storage, `SecretStore` (oo7), media cache, `DemoBackend`. | [service.md](service.md) |
| `line-ipc` | lib | Daemon ↔ GUI protocol: frames, requests, events, postcard over `LengthDelimitedCodec`, version handshake, `SO_PEERCRED` check, client and server helpers, `APP_ID`, `socket_path()`. | [ipc.md](ipc.md) |
| `line-daemon` | bin | Process wiring: tracing, lock, socket activation, `sd_notify`, `Backend` ↔ IPC server, notifications, tray, badge, GUI launch. `--demo` selects `DemoBackend`. | [Overview](README.md#line-daemon) |
| `line-gui` | bin | The gpui-ce application; Japanese UI; OKLCH theme. Talks only to `line-ipc`. | [Overview](README.md#line-gui) |
| `mocked-server` | bin | Fake LEGY for tests: Thrift endpoints, long-poll and push, OBS; synthetic fixtures; usable in-process from `#[tokio::test]` and as a binary. | [Test strategy](testing.md) |

## Dependency rules

These come from `AGENTS.md` and are checked in review.

1. **`line-gui` depends only on `line-ipc` and `line-core`** among workspace crates. It never
   depends on `line-service`, `line-api`, `line-protocol`, sqlx, oo7 or reqwest
   ([gpui-ce.md §8.1](../prepare/gpui-ce.md#81-dependency--workspace-fixes)).
2. **`line-core` has no I/O, no crypto, no sqlx and no GPUI.** The GUI depends on it, so it stays
   light: serde types and `Redacted<T>` only.
3. **Direction is fixed:** `line-gui → line-ipc → line-core` and
   `line-daemon → line-service → line-api → line-protocol`. No crate depends on a crate above it,
   and nothing depends on a binary.
4. **`line-api` composes typed calls on top of the byte-level transport.** `line-protocol`
   transports take an encoded body plus endpoint and protocol; they know nothing about service
   methods.
5. **Errors:** `thiserror` in library crates, `anyhow` only in `app/*`.
6. **Third-party dependencies** are declared once in the root `[workspace.dependencies]` and used
   with `dep.workspace = true`.

Where the heavy dependencies live follows from the responsibilities above:

| Dependency | Used in |
|---|---|
| `gpui-ce`, `gpui_ce_platform`, `gpui_ce_components` | `line-gui` |
| `reqwest` (native-tls, http2) | `line-protocol` |
| `aws-lc-rs`, `zeroize` | `line-protocol` (`e2ee`); `line-service` for key storage and the DB key |
| `sqlx` + `libsqlite3-sys` (`bundled-sqlcipher`), `oo7` | `line-service` |
| `tokio-util` (codec), `postcard` | `line-ipc` |
| `zbus`, `ksni`, `sd-notify`, `tracing-journald` | `line-daemon` |

A separate `line-webview` helper for LIFF is planned after the MVP
([webview.md](../prepare/webview.md)); until then links open in the system browser.

## Fakes per boundary

Every trait boundary ships an in-memory fake so the layer above can be built and tested before
the real implementation exists; see [Test strategy](testing.md#layer-1-in-memory-fakes).
