---
name: test-the-project
description: Test guideline for line4linux-rs: decide whether a change needs a test, which kind (throw-away vs committed, unit vs integration), and how integration tests must clean up files and other side effects
---

# Test the project

Apply these rules whenever you add a feature, fix a bug, or are asked to write tests. Also
follow [`docs/src/architecture/testing.md`](../../../docs/src/architecture/testing.md) (test
layers, fakes, `mocked-server`, no live LINE traffic, synthetic fixtures only).

## 1. Don't test what is obviously correct

Skip a test when reading the code proves it right. Examples:

- getters, setters, `From`/`Into` impls that move fields, derived traits;
- constants, default values, string tables, re-exports;
- wiring: "function A calls B", "the handler is registered", "the struct has field X";
- echoing the implementation (asserting the same expression the code computes);
- "does not panic" with no assertion on the result, or "the list got longer".

A test is worth committing only when a plausible bug would make it fail and a user or
caller would notice that bug.

## 2. New feature: prefer a throw-away test

When you add a feature, prove it works with a throw-away check, then delete it:

- a scratch `#[test]` or `examples/` file you remove before committing;
- a one-off script or CLI call (`cargo run -p … -- …`, the demo daemon, a headless GUI run);
- a REPL-style snippet in the eval tool.

Commit a test only when correctness is hard to see without one:

- parsing, encoding, decoding, crypto, framing: anything with known-answer vectors or
  round trips;
- state machines, ordering, retries, back-off, revision bookkeeping;
- edge cases the request names (limits, empty input, errors, concurrency, overflow);
- a bug you just fixed that could plausibly come back (regression test).

## 3. Prefer small units

- Test the smallest unit that owns the behaviour: a pure function before a module, a module
  before a crate, a crate before the whole process.
- Use the in-memory fake at the trait boundary instead of a real dependency.
- Write integration tests only for behaviour that exists only when the pieces are put together
  (process start-up, socket handshake, database migrations, end-to-end against `mocked-server`).
- One behaviour per test, named after that behaviour; deterministic (fixed seeds, no wall-clock
  sleeps, no real network).

## 4. Integration tests leave nothing behind

When the test finishes, pass **or fail**, the machine is as it was before it started.

- **Files and directories**: create them only under a `tempfile::tempdir()` (or
  `tempfile::tempfile()`) owned by the test, and keep the `TempDir` alive for the whole test
  (bind it to a named variable or a struct field, never `_`). Its `Drop` deletes it, also while a
  failing assertion unwinds. Never write into the repo, `$HOME`, real XDG directories, or a fixed
  path under `/tmp`.
- **Paths the code under test chooses** (XDG config/state/cache/runtime dirs, sockets,
  databases): point them into the temp dir through the crate's config or environment, so nothing
  reaches the user's real directories.
- **Child processes** (daemon, mock server, compositors): hold them in a guard whose `Drop` kills
  and waits for them, so a failed assertion does not leave orphans or stale sockets.
- **Other global state** (environment variables, D-Bus/keyring items, listening ports): avoid it;
  if unavoidable, scope it (`dbus-run-session`, port 0, a per-test keyring collection) and undo it
  in a `Drop` guard.
- Cleanup that sits after the assertions is a bug: it never runs when an assertion panics. Use
  RAII guards, not trailing `remove_dir_all` calls.
- A test that must clean up something RAII cannot reach is not allowed to rely on luck: restructure
  it until cleanup is guaranteed.

## 5. Verify

Run only the tests you touched and those of the code's callers:

```sh
nix develop -c cargo test -p <crate> [<test-name>]
```

After an integration test run, check that it left nothing behind (no new files in the repo,
`git status` clean apart from your edits, no stray processes). Run the full
`nix develop -c scripts/check.sh` once at the end, not between edits.
