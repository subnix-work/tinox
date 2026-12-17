# Stateful WebSocket reference service (#827)

A repeatable multi-session workload for release qualification (#828/#829): one
annotation-driven `@WebsocketEndpoint` and one shared `@ApplicationComponent`
`@Synchronized` session store, run under `@Service`'s coordinated lifecycle.

## Protocol

One text command per message on `ws://localhost:8794/sessions`:

| Command | Reply |
|---|---|
| `join <id>` | `joined <id> <total>`: attach this connection to session `<id>` |
| `add <n>` | `total <id> <total>` |
| `get` | `total <id> <total>` |
| `stats` | `sessions=.. connected=.. idle=.. expired=..` |

`add`/`get` before `join`, or an unknown command, answers `error <reason>`
and keeps the connection open.

## Declared state behavior

- **Isolation:** each session id has its own total. Connections on different
  sessions never see each other's updates.
- **Reconnect:** a session outlives its connections. Joining it again, from any
  connection, resumes its total. Several connections may share one session.
- **Expiration:** a session with no connection for longer than
  `SESSION_TTL_MS` (default 30000) is dropped. A later `join` starts at 0.
- **Restart and upgrade:** state is in memory only. A restarted or upgraded
  service starts with no sessions, and clients must `join` again.
- **Slow clients:** a client that stops reading only blocks its own connection.
  Its replies queue in the socket and are delivered in order once it reads
  again. Other sessions are unaffected. A client that disconnects while blocked
  releases its worker.
- **Shutdown:** SIGTERM/SIGINT stops accepting connections and closes the open
  ones; each runs `@OnClose`, which detaches it. `SessionStore`'s `@OnStop` then
  prints the final `stopped sessions=.. connected=0 ...` line, and the process
  exits 0.

## Start, verify, stop

```sh
cd examples/reference_ws_sessions
tinox install
tinox run Main.tnx                 # prints "listening 8794"
# in another shell: any WebSocket client, e.g. the browser console
#   s = new WebSocket("ws://localhost:8794/sessions"); s.onmessage = e => console.log(e.data)
#   s.send("join demo"); s.send("add 3"); s.send("stats")
kill -TERM <pid>                   # graceful shutdown, prints the "stopped" line
```

The automated qualification is `cargo test --release -p tinox --test
reference_ws_sessions -- --nocapture`. It stages this example with an
OS-assigned port and drives it with the independent raw-socket client
`crates/tinox/tests/common/reference_ws_sessions.py`, using 64 concurrent
sessions (the approved concurrent-session target for this workload). The client
fails on:

- cross-session state or a lost update;
- a reconnect that does not resume;
- a slow client that stalls another session, or a lost or reordered reply;
- a session that does not expire;
- threads or file descriptors more than 4 above the idle baseline, or RSS more
  than 64 MiB above it, after cleanup;
- an unclean shutdown, or a listener still open afterwards.

## Upgrade and recovery

The test runs the whole scenario twice:

1. against the package set this example pins (`websocket` 1.1.15, compiler 2.9.11);
2. after an upgrade to the workspace sources of the next release, applied with
   `[[overrides]]` for `tinox.core:websocket`.

Migration steps for an upgrade:

1. Set `[package] compiler` and the `websocket` version in `tinox.toml` to the
   new release's supported stack (`docs/supported-stack.toml`).
2. Run `tinox install` and rebuild.
3. Stop the old process with SIGTERM and start the new one.

Clients reconnect and `join` again. Session totals are not carried over: that is
the declared restart behavior, not data loss. No other migration is needed.

Packages are pinned to the compiler they were published for, so an older
package set (for example `websocket` 1.1.14 for compiler 2.9.10) cannot be built
with this compiler. The path from the previous release is therefore exercised
by the release lanes (#830) with that release's own compiler, not inside this
repository's test. Recovery from a crash is the same as a restart: start the
service again and clients re-join.

## Observations (2026-12-17, x86-64, 32 CPUs, both lanes)

| Measurement | Value |
|---|---|
| 64 sessions × 23 messages | 0.08–0.09 s |
| slow client backpressure | blocked after ~176 500 unread requests; another client answered in < 1 ms |
| idle baseline | 4 threads, 6 fds, ~7.1 MB RSS |
| after all clients left | 5 threads, 7 fds, ~10.9 MB RSS |
| after expiry | 4–5 threads, 6 fds, ~10.8 MB RSS; 67 sessions expired |
| shutdown | `stopped sessions=2 connected=0 idle=2 expired=67`, exit 0, listener closed |
