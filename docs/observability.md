# Request correlation, logging and tracing

This first increment of #305 builds on `@Log`, `@Timed` and `@Counted`.
It uses [W3C Trace Context](https://www.w3.org/TR/trace-context/) for HTTP
propagation and [OTLP/HTTP JSON](https://opentelemetry.io/docs/specs/otlp/)
for span export. It adds no proprietary tracing wire format and publishes
no extended package.

## Configuration

Read once at process startup, before application threads run. Environment
variables override `application.properties`. Invalid booleans, sampling
rates, service names and endpoints stop startup with an English diagnostic
that names the setting without printing its value.

| Environment variable | Property | Default |
| --- | --- | --- |
| `TINOX_TELEMETRY_ENABLED` | `tinox.telemetry.enabled` | `false` |
| `TINOX_TELEMETRY_SAMPLE` | `tinox.telemetry.sample` | `10000` |
| `TINOX_TELEMETRY_SERVICE` | `tinox.telemetry.service` | `tinox` |
| `TINOX_TELEMETRY_ENDPOINT` | `tinox.telemetry.endpoint` | empty (no exporter) |

Enabled accepts `true` or `false`. Sampling is an integer in 0..10000,
representing the fraction of new root traces sampled in ten-thousandths.
Children inherit their parent's sampled decision, including remote parents.
An unsampled trace still propagates correlation and records metrics.
Service names are 1..64 ASCII letters, digits, dots, underscores or hyphens.

An endpoint must have the form `http://127.0.0.1:4318/v1/traces` (numeric
IPv4, explicit port, fixed path). Use a local OpenTelemetry collector to
forward over TLS, authenticate, retry or store spans durably. The runtime
exporter intentionally supports this bounded local-agent transport only.
Enabling telemetry without an endpoint still enables correlation, logs
and metrics.

## Automatic behavior

* The runtime route dispatcher used by `@GET`/`@POST` and other HTTP/1.1
  route annotations creates a server span and request ID, emits JSON
  `request.start` and `request.end` records, and restores the previous
  context after the handler. Unmatched routes are included. Response
  `X-Request-Id` carries the correlation ID.
* `spawn` captures the current context by value. The spawned operation
  gets its own child span, records queue delay and execution duration,
  and passes context through further spawned work. Parent and sibling
  contexts remain independent. Joinable and detached tasks share this path.
* `Http::get/post/put/delete/patch` and their corresponding runtime
  builtins create client spans and inject `traceparent` and `x-request-id`.
  Client spans close on both transport success and failure. Active tracing
  owns these headers; manual setters cannot add duplicates or stale
  `tracestate`. Both plain HTTP and HTTPS use this client path.
* `@Log` loggers automatically select JSON when telemetry is enabled.
  Existing `TINOX_LOG_JSON=true` remains available with telemetry disabled.
  JSON records carry `timestamp`, `level`, `logger`, `message`, `request_id`,
  `trace_id` and `span_id`. Correlation fields are empty outside a context.
  Each structured record uses one stdio operation to prevent line interleaving.
* Process start and orderly stop emit `service.start` / `service.stop`
  events and increment service lifecycle counters.

Incoming `traceparent` validates lowercase hexadecimal, separators, version,
length and nonzero trace/span IDs. Version 00 has exactly 55 bytes; future
versions with the known prefix are accepted and emitted as version 00.
Invalid or duplicate parents start a new trace. Request IDs must be 1..64
ASCII token bytes, using the same character set as service names. Invalid,
oversized, missing or duplicate request IDs are replaced with the trace ID.
Provider-specific `tracestate` and baggage are discarded; neither is required
to preserve the distributed trace identity.

No URL, query, body, authorization header, exception text, or application
object is captured automatically. Existing `@Sensitive` and `@Masked`
conversions remain in place before the logger receives its message. Literal
secrets passed directly as message strings remain the application's
responsibility. JSON escaping covers every control byte; message text is
bounded to 4096 bytes and logger names to 128 bytes, without splitting UTF-8
characters at the truncation boundary. These limits also apply when only
`TINOX_LOG_JSON` is enabled. Plain text logging is unchanged.

Automatic message boundaries (issue #548): every `@OnMessage` call of a
`@WebsocketEndpoint` (`ws.message`), `@Amqp10Consumer` (`amqp10.consume`) and
`@Amqp091Consumer` (`amqp091.consume`) runs inside its own span of kind
consumer. Each message starts a FRESH root trace and sampling decision, never
a child of whatever the reused connection/consumer thread was last doing, so
no context bleeds from one message to the next. Spawned work and outbound
HTTP calls made by the handler are children of that span. The span covers the
handler call itself (per attempt, when a failure policy retries), not the
acknowledgement. Remote context is NOT extracted from the message: WebSocket
frames carry no headers, and the adapter does not read the AMQP 1.0 application
properties yet (`Amqp10Message.appProps` exposes them since #745), so the explicit API below remains the way to
continue an upstream trace. Manual Tinox server loops, HTTP/2 and HTTP/3
still use the explicit API; automatic adapters for them are a future
increment. Log output to stdout retains the operating system's normal
backpressure behavior.

## Custom log fields (MDC)

`Mdc` (in `tinox.core.logger`) attaches structured fields to every log record of the
current request, message or task: a customer number, a tenant, an order id. The fields
become top-level keys of the JSON record, which is what Logstash/Kibana expect:

```tinox
import tinox.core.logger

Mdc::put("customer", "4711")
log.info("order paid")
// {"timestamp":"...","level":"INFO","logger":"OrderService","message":"order paid",
//  "request_id":"...","trace_id":"...","span_id":"...","customer":"4711"}
Mdc::remove("customer")
```

`Mdc::put(key, value) -> Bool`, `Mdc::remove(key) -> Bool`, `Mdc::get(key) -> String`
(empty when unset) and `Mdc::clear()`.

* Works with `TINOX_LOG_JSON=true` alone; telemetry is not required. The plain-text format
  appends ` key=value` pairs only when a field is set, so existing output does not change.
* A `spawn`ed task starts with a copy of its parent's fields. Its own changes do not flow
  back, and sibling tasks do not see each other's fields.
* Every HTTP request and every WebSocket/AMQP message starts and ends with an empty MDC, so
  a reused worker cannot leak fields into the next request.
* At most 8 fields. Keys are 1..32 bytes of `[A-Za-z0-9_.-]` starting with a letter or `_`;
  values are at most 128 bytes (longer values are truncated at a UTF-8 boundary and counted
  in `tinox_mdc_truncated_total`). The keys `timestamp`, `level`, `logger`, `message`,
  `request_id`, `trace_id` and `span_id` are reserved.
* A rejected `put` returns `false`, increments `tinox_mdc_rejected_total` and prints one
  warning to stderr per process.
* **`@LogField`** puts a bound REST parameter into the MDC without code: on a
  `@PathParam` or `@QueryParam` parameter, `@LogField` logs the raw value under the parameter's
  name and `@LogField("customer")` under that key.
  ```tinox
  fn order(@PathParam @LogField orderId: Int64, @QueryParam @LogField("customer") c: String) -> String
  ```
  The raw text is stored before it is converted. The key is checked at compile time against the
  same rules as `Mdc::put`. For other values (a header, a field of a request body) call
  `Mdc::put` in the handler.
* Fields stay in the process: they are not sent as headers (no `baggage`) and not exported as
  span attributes. Do not store secrets; values are not masked.

## Explicit API

Import `tinox.core.logger`. These functions are also available for message
boundaries and custom operations:

```tinox
const token = telemetryBegin("message.process", receivedTraceparent, receivedRequestId)
// Application work; spawn and outgoing HTTP inherit this context.
const outgoingParent = telemetryTraceparent()
const requestId = telemetryRequestId()
telemetryEnd(token)
```

Names use the bounded ASCII token character set, with `operation` as a
fallback. Empty parent continues the active context, or creates a new root
when none is active. Empty request ID inherits the active request ID for
local work. End tokens in LIFO order, including error paths. `telemetryEnd`
returns 0 for an out-of-order token without modifying context, otherwise 1.
There are at most 32 nested scopes; a rejected begin returns 0 and increments
`tinox_telemetry_scope_rejected_total`. Ending token 0 is harmless.
Disabled mode returns token 0 and creates no IDs, clocks or exporter thread.

`telemetryFlush()` is an optional best-effort drain with a 250ms maximum
wait. It returns 1 if the queue is empty and no send is in flight, otherwise
0. It does not guarantee successful delivery. Orderly process exit attempts
the same bounded drain; abnormal exit can lose pending spans.

## Resource bounds and metrics

The exporter has one worker and a fixed queue of 128 value-only spans.
Producers hold a short mutex only to copy a span. Network I/O happens
outside that mutex. A full queue drops the newest span and increments
`tinox_telemetry_dropped_total`.

Each attempt has a single absolute 200 ms deadline for connecting, sending
and reading the HTTP status. The endpoint must use a numeric IPv4 address.
The exporter retries once if connection setup or sending fails before the
complete request has left the client. A socket creation failure ends the
export immediately. Once the full request is sent, the collector may have
accepted the span. Neither a lost acknowledgement nor an HTTP error triggers
another submission. Two attempts can outlast the separate 250 ms flush
budget. Do not rely on flush for durable delivery.

The worker updates one counter per dequeued span after the final attempt.
A failed export increments `tinox_telemetry_export_failed_total`. An HTTP
200 acknowledgement increments `tinox_telemetry_exported_total`. Collector
partial-success bodies are not interpreted. No exporter traffic creates
additional spans.

Existing Prometheus metrics infrastructure records
`tinox_http_server_duration_ns`, `tinox_http_client_duration_ns`,
`tinox_operation_duration_ns`, and `tinox_task_queue_duration_ns` histograms.
All automatic metric names are fixed: request IDs, trace IDs, URLs, operation
names, errors and service names never become metric labels. `@Timed` and
`@Counted` keep their existing behavior and metric names.

## Example and verification

See [the annotated example](../examples/observability/src/Probe.tnx) and
[its configuration](../examples/observability/application.properties).
Start an independent dependency on port 8081, then run `tinox install` and
`tinox run` from `examples/observability`. Call `/probe` on port 8080 with a
W3C `traceparent` and `x-request-id` header. Handler and child logs share the
request/trace IDs and have distinct span IDs; outbound HTTP carries the
client span ID.

Run `cargo test --release -p tinox --test observability -- --nocapture`, or
`python3 scripts/check-observability.py`. The test uses independent Python
HTTP clients, a dependency service and an OTLP JSON receiver, checks 23
request/task/outbound-call chains on a reused worker, validates span
relationships and JSON escaping, and exercises invalid metadata, sampling,
queue saturation, a stalled exporter (15 repetitions) and connection refusal. It prints
baseline and instrumented nanoseconds per operation with telemetry disabled
and enabled.

`cargo test --release -p tinox --test observability_collector` (Docker
required, skipped otherwise) repeats the verification against the official
`otel/opentelemetry-collector` image (OTLP/HTTP receiver, `debug` exporter):
the span graphs are rebuilt from what the Collector itself decoded. It
covers the 23 HTTP request/task/outbound chains including remote parents,
10 WebSocket messages on one reused connection and 6+6 AMQP 1.0 / 0-9-1
messages from a real RabbitMQ 4, each in its own trace with the handler's
outbound call as child. The Collector accepts the exporter's OTLP JSON
without warnings (empty `parentSpanId` for roots, nanosecond timestamps as
strings). Partial-success bodies are still not interpreted by the exporter;
queue drops and failed exports remain visible through their counters.


### Export regression checks (#725)

The independent HTTP test uses test-only linker wrappers to fail the first
connect or send, or both connects. It checks the number of attempts and
compares complete requests and span IDs at a Python receiver. It also checks
ordinary success, a 503 response and a receiver that closes after reading the
complete body. The latter two must produce a failed export with one delivery.
The wrappers are absent from production builds and official Collector runs.

To repeat all three integration tests concurrently on two CPUs, select two
allowed CPU IDs on the host. Docker must be running. A SKIP line means the
corresponding graph was not verified.

```bash
set -eu
for i in $(seq 1 15); do
  taskset -c 0,1 cargo test --profile ci -p tinox --test observability_collector -- --test-threads=3 --nocapture
done
```

Each round requires 69 HTTP spans, 20 WebSocket message spans and 24 AMQP
message spans. The latter two exclude connection task spans. The checks
require exact operation counts and distinct span IDs, then verify parentage.
A mismatch reports the observed operation counts. The original CI logs
showed [23 of 24](https://github.com/subnix-work/tinox/actions/runs/45954510514/job/140357761220)
and [68 of 69](https://github.com/subnix-work/tinox/actions/runs/46066126904/job/140731747176).
They do not identify which export step failed. The deterministic probe
isolates the connection failure addressed by `09b988e0`. It cannot prove the
cause of those two historical observations.
