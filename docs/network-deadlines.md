# Deadlines and cancellation in network clients (#808)

This page lists, for every supported client operation, what bounds it in time, what stops it, and
what the caller must clean up. It builds on structured concurrency (`scope`, `taskSetDeadline`,
`taskCancel`, issue #301), the instance-scoped HTTP client (#525) and the cancellable AMQP 1.0
handshake reads (Bug 495, #748).

## Deadline sources

- **Task deadline or cancellation.** A `taskSetDeadline(ms)` in the enclosing `scope`, or
  `taskCancel` on the task, applies when the task performing the I/O has one. The operation stops
  within about 10 ms and throws `"Task deadline exceeded"` or `"Task cancelled"`.
- **HttpClient timeouts.** `HttpClient.timeouts(connectMs, readMs, totalMs)` applies per instance.
  The request returns `failed() == true` with a description instead of throwing.
- **Peer and kernel.** The remote side closes, or TCP gives up (about 2 minutes for an unanswered
  connect). This is what bounds an operation that has no task deadline.
- **Service shutdown.** During a service's shutdown, blocked reads return end-of-stream.

Without a task deadline, cancellation or HttpClient timeout, the client operations keep their
previous blocking behavior. That is intentional: server workers share the same socket code and
must not change behavior.

## By client and stage

| Client | Name resolution | Connect | TLS handshake | Handshake/reads | Writes | Shutdown |
| --- | --- | --- | --- | --- | --- | --- |
| `HttpClient` (instance) | `connectMs`, `totalMs`, task | `connectMs`, `totalMs`, task | `readMs`, `totalMs`, task | `readMs`, `totalMs`, task | `readMs`, `totalMs`, task | `close()` ends the pool; per-request connections close themselves |
| `Http::get/post` (legacy static) | task | task | task | task | task | each request closes its connection |
| `WsClient` | **not bounded** | task | task (`wss` via `httpConnFromFdTls`) | task | task (plain TCP); TLS: see below | `WsClient.close(conn)`, owned by the caller |
| AMQP 0-9-1 `AmqpConnection091` | **not bounded** | task | task | task (handshake on the calling task) | task (plain TCP) | `close()` stops heartbeat and dispatcher |
| AMQP 1.0 `Amqp10Connection` | **not bounded** | task | task | task (handshake on the calling task) | task (plain TCP) | `close()` / `reconnect()` |

Each "task" entry means: bounded by the calling task's deadline or cancellation, and otherwise
by the peer and kernel.

The legacy static `Http` helpers use the same engine as `HttpClient` with every timeout at 0. A
task deadline or cancellation still stops them, but they have no timeouts of their own: use an
`HttpClient` instance for those.

## What a stopped operation leaves behind

- **Connect and handshake.** The AMQP clients close the socket or connection they opened before
  rethrowing, and the caller never receives a handle. The published `websocket` package does not
  do this yet: a `WsClient.connect` stopped by a deadline leaks one descriptor, and so does a
  refused connect. Both are Bug 540 (#932), whose fix ships with the next `websocket` release.
- **A write or read on an open connection.** The connection's framing state is undefined, so the
  caller must close it. Use `defer WsClient.close(conn)`, or the AMQP connection's `close()`.
- **HttpClient.** A cancelled request always discards its connection, also from the keep-alive
  pool, and the client stays usable.

## Intentionally unsupported stages

- **Name resolution** (`getaddrinfo`) in WebSocket and AMQP clients cannot be interrupted. Use IP
  literals or a local resolver when a deadline must cover it; `HttpClient` bounds it with
  `connectMs`/`totalMs`.
- **TLS writes** (`wss://`, `amqps://`) check the deadline before each write, but a single
  `SSL_write` on a peer that stopped reading can block until the kernel's send timeout.
  Plain-TCP writes are fully bounded.
- **AMQP consumer reads after connect** run on the connection's dispatcher task, not on the
  caller's. A deadline on the caller does not stop the dispatcher. `close()` stops it, and the
  heartbeat (`startHeartbeat`) detects a dead broker.
- **CPU loops** are not cancellation points. Call `taskCheckCancellation()` in long computations.

## Verification

`crates/tinox/tests/client_deadlines.rs` runs `tests/fixtures/client_deadlines` against
controlled delayed peers on dynamic ports (`peers.py`):

- a listener whose accept queue is full, so connects never complete;
- a peer that accepts and never answers;
- a WebSocket peer that upgrades and then never reads.

Each round runs these stages, each under a 150 ms task deadline that must stop it within one
second:

- WebSocket connect, handshake and write;
- AMQP 0-9-1 and AMQP 1.0 connect and handshake;
- an `HttpClient` total timeout.

The same process then completes an exchange with independent servers:

- a Python WebSocket echo server written against RFC 6455;
- Python's `http.server`;
- with docker, a real RabbitMQ: an AMQP 0-9-1 declare and publish (the broker's queue depth is
  checked with `rabbitmqctl`), and an AMQP 1.0 open and close.

40 rounds run in one process. The number of open file descriptors must grow by exactly the known
WebSocket leak (two per round, Bug 540, #932) and nothing else.
