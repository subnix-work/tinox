# Tinox-UI session contract and resource measurements (#710)

**A session lasts for one WebSocket connection. Reconnect rebuilds the view.**
A tab, another tab under the same account and a different user each receive
a fresh app instance. There is no built-in session token, identity binding,
expiry timer, durable view store or cross-instance resume in this model.

## Ownership and deployment

* The [generated worker](../../crates/tinox-codegen/src/codegen.rs) created
  by `emit_tinoxui_code` owns the app fields, current tree, ID counter and
  handler map. It reads a path frame before the initial render, then handles
  events serially. [The browser](../../crates/tinox-core-ext/ui/tinox/core/ui/Assets.tnx)
  sends its current path on open and replaces the tree on init. A routed
  app can seed its route from that path. The path carries no user identity.
  Fields in shared services or database records need separate authorization
  and synchronization. This probe uses neither.
* [Dispatch](../../crates/tinox-core-ext/ui/tinox/core/ui/TinoxUIRuntime.tnx)
  ignores IDs absent from the current handler map. IDs are local, positional
  and reusable. A replay whose ID exists on a new connection can invoke the
  **new** handler. Discard pending events when reconnecting. Never use a
  component ID to authorize an action or to guarantee exactly-once delivery.
* An authenticated deployment must protect the HTTP shell and WebSocket
  endpoint separately, validate the upgrade and close active sockets on
  expiry or revocation. Keep direct access to the upstream private.
  The test gateway uses random, memory-only tickets and one upstream per
  accepted connection. It rejects unknown and expired tickets and closes
  both tabs on expiry with code 1008. Identity stays at the gateway.
  This tests external lifecycle enforcement with two synthetic identities.
  It cannot certify an application login flow or per-record permissions.
* [WsServer.accept](../../crates/tinox-core-ext/websocket/tinox/core/websocket/WsServer.tnx)
  clears the handshake read timeout. An idle client still works after six
  seconds without a heartbeat. Define idle and absolute deadlines externally.
  Once a close or transport loss is observed, the worker closes the socket,
  releases its WebSocket slot and exits. Unreferenced state becomes eligible
  for GC. A silent network partition has no demonstrated cleanup deadline.
* **Multi-instance session migration and transparent failover are unsupported.**
  Keep an upgraded connection on its original process. Even a reconnect to
  the same process reinitializes state. Do not rely on sticky routing for
  restoration. A restart loses the in-memory view. Rebuild durable state
  explicitly from authorized storage if required.

## Reproduction and assertions

On Linux/glibc with the Tinox toolchain, Python 3.11+ and `websockets`
(tested with 17.2), run `make ui-sessions` from the repository root.
This separate target writes `target/ui-sessions.json`. It needs the
[routed demo dependencies](../../examples/tinox_ui_routed_demo/tinox.toml)
in the cache or available from tinox-central. Use an isolated test host.
Clients use loopback. The fixture uses the normal Tinox listeners and
exposes process counters to the test client. Do not deploy it.

[verify.py](verify.py) builds the [annotated fixture](fixture/SessionApp.tnx)
with OS-selected ports substituted before compilation. Three fresh release
processes each run 20 isolation scenarios. Independent Python clients check
concurrent increments with distinct counts, two tabs, route changes, a
removed button event followed by a navigation barrier, a reused ID after
reconnect, ticket expiry, rejected reconnect and uninterrupted service to
the other identity. No credentials, events or rendered content enter the
results. This exercises the wire protocol without a browser DOM.

Capacity tests then connect directly to each process. The monitor is one
of the admitted sessions. It forces a collection and samples
`Debug::gcUsedEstimateBytes` and `tinox_limits_json`. The harness reads
process RSS and thread count from Linux procfs and checks established
TCP socket counts against active WebSocket counters. Each process runs
with Tinox GC, two HTTP workers, maximum 64 connections, 64 tasks, 16
WebSockets and zero admission wait. Admission follows the handshake.
Session 17 must receive no view, increment the rejection count once and
leave existing sessions usable. The test allows three seconds for the
15-client close and return to one active session and the baseline thread
count. It also checks abrupt transport loss and 16 new connect/click/close
cycles. The three-second threshold is a regression check on local sockets.

## Observations

Medians from [three Linux x86-64 runs](results.json) at `f59d7b5b`. The raw
file includes dependencies, machine details, limits and all observations.

| Stage | Active | Threads | RSS KiB | Heap estimate after GC, bytes | TCP send queue, bytes |
|---|---:|---:|---:|---:|---:|
| Monitor only | 1 | 5 | 9,588 | 106,276 | 0 |
| Steady | 4 | 8 | 9,616 | 164,017 | 2,403 |
| Steady | 8 | 12 | 9,784 | 219,861 | 4,847 |
| At limit | 16 | 20 | 10,112 | 310,932 | 9,736 |
| Slow reader | 16 | 20 | 12,656 | 1,524,230 | 928,435 |
| Drained | 16 | 20 | 12,656 | 1,529,326 | 0 |
| After close | 1 | 5 | 10,336 | 148,841 | 570 |
| After reconnect cycles | 1 | 5 | 10,356 | 147,663 | 571 |

From 1 to 16 sessions the median within-process increase per additional
session was one thread, 35.5 KiB RSS and 13,644 estimated managed bytes.
The three close-to-cleanup observations ranged from 2.37 to 3.05 ms.
RSS and estimated heap stayed above baseline. These short trials cannot
prove leak freedom or predict capacity for larger trees or longer sessions.

One client paused reads for 100 ms while requesting a 16 KiB label and
64 updates. The monitor received its own increment, then the slow client
received all 65 patches in order. Linux TCP send queues are sampled across
the service port and include normal in-flight bytes. The generated worker
writes patches synchronously. There is no separate per-view queue counter.
This finite burst establishes neither a bound on pending bytes per client
nor a write deadline. Admission limits control the connection count.
Use explicit downstream timeouts and test prolonged stalls before sizing
production deployments.
