# Framework lowering adapters (#520)

The first extraction isolates **AMQP 0-9-1 consumer loops** in
`crates/tinox-codegen/src/amqp091_adapter.rs`. It deliberately preserves the
existing language API, annotation validation and generated IR. It introduces no
new type registry, runtime ABI, protocol behavior or scheduling policy.

## Boundary inventory

| Boundary | Current owner | Next extraction constraint |
| --- | --- | --- |
| AMQP 0-9-1 generated consumer loop | `amqp091_adapter.rs` | First extracted adapter; contract below. |
| AMQP 1.0 consumer loop | `amqp10_adapter.rs` (#792) | Extracted; contract below. |
| WebSocket endpoints | `ws_adapter.rs` (#791) | Extracted; contract below. |
| TCP and HTTP/3 routes | `emit_route_code`, `emit_http3_route_code` | Share checked route inputs; retain protocol-specific listener/response cleanup. |
| DI | `di_plan.rs` (#788) plans; `emit_di_code` emits | Extracted; contract below. |
| Configuration | `emit_config_injection` | Separate key resolution from field stores. |
| ORM | `orm_plan.rs` (#790) plans; `gen_orm_query`, `gen_orm_save_delete`, `gen_orm_raw`, `emit_entity_code` emit | Planning extracted; contract below and in `docs/orm-queries.md`. |
| CLI | `cli_entry.rs` (#793) | Extracted; see the `@Command` rules in `docs/SPEC.md`. |
| JSON | `json_contract.rs` (typecheck) checks the field contract; `json_adapter.rs` (#789) emits | Extracted; contract below. |
| UI | `emit_tinoxui_code` | Separate registration metadata from dispatch emission. |
| Process bootstrap and service lifecycle | `bootstrap.rs`, `lifecycle.rs` | Existing shared boundaries; remain the authority for startup and shutdown. |

These are follow-on boundaries, not migrations performed by this change. A
shared trait or universal adapter registry is unnecessary for one extraction.

## AMQP 0-9-1 input and linkage contract

The frontend supplies validated `Amqp091ConsumerEntry` records. Codegen's normal
checked-program path supplies the existing `SemanticFacts`; the adapter checks
that the callback's declaration identity is present, and that the checked
protocol fields have the expected types. Physical layout remains CodeGen's
responsibility. The adapter verifies the four ABI slots it dereferences:

| Source field | Checked type | Physical word slot |
| --- | --- | --- |
| `AmqpConnection091.conn` | `Int64` | 0 |
| `AmqpChannel091.chanId` | `Int64` | 1 |
| `AmqpMessage091.deliveryTag` | `Int64` | 0 |
| `AmqpMessage091.ok` | `Bool` | 5 |

These checks detect an internal frontend/layout integration error before emitting
the loop. Synthetic unchecked CodeGen callers preserve their previous behavior.
No source type is inferred from LLVM strings. A private prepared input fixes the
instance allocation size, unique run symbol and service policy before emission.

Each consumer defines `i64 @__tinox_run_amqp091_<index>()` with internal generated
naming and registers precisely one background task and one startup endpoint.
The shared bootstrap owns thread spawning/joining and entry-point generation.
The adapter never creates a competing `tinox_main`.

The imported module must define `AmqpConnection091_connect`/`close` and
`AmqpChannel091_open`/`qos`/`consume`/`nextMessage`/`ack`, with the existing compiled
method ABI. The callback receives the complete message object. Allocation and
string length use shared runtime declarations; service helper declarations remain
owned by `lifecycle.rs`. The adapter adds definitions and calls, not duplicate
extern declarations. The normal undefined-callee and LLVM verification gates
continue to check final module linkage.

## Ownership and cleanup contract

Each generated consumer owns one connection, channel and initialized consumer
instance. Prefetch remains one, receive/handler/ack remain sequential. Connect,
open, QoS and consume failures retain return codes 1, 2, 3 and 4. With service
lifecycle enabled, post-connect setup failures close the registered connection.
Admitted callbacks leave service work accounting on both success and error;
acknowledgement occurs after the callback succeeds. Shutdown performs the
existing cleanup-enter, protocol close and connection-close sequence. Without
service lifecycle, all prior loop and failure behavior remains unchanged.

This refactor does not claim to add reconnect, nack/retry, concurrency, deadlines
or a new non-service cleanup policy. Those remain separate behavior changes.

## Maintenance and verification evidence

At baseline `ac96a66`, central `codegen.rs` contains 19,968 lines. The extraction
removes 163 lines and adds two module-registration lines: **161 fewer lines**
(about 0.81%) in the central emitter. Consumer-loop changes can now be reviewed in
one protocol-specific module with six independent contract tests, without paging
through routing, ORM or DI implementations. This is a measured locality benefit,
not a runtime performance claim; additional contract checks run at compile time.

Six unit tests cover prepared metadata, mutated semantic types/layout slots,
missing callback identity, lifecycle cleanup/accounting and entrypoint suppression.
The native composition test compiles four consumers plus Main in debug, release
and checked modes. Deterministic protocol stand-ins take all four setup failure
edges; each executable runs 20 times and must produce precisely the expected
output despite thread ordering. A negative test checks frontend diagnostics with
backend tools absent. These stand-ins test compiler composition, not AMQP wire
conformance; existing real-broker/protocol suites retain that responsibility.

Baseline comparison of the four generated consumer function bodies is
byte-for-byte equal. The original missing-import guard and frontend diagnostics
remain in place. Full project validation is performed on the integrated branch
before committing, alongside independently implemented framework changes.

## Callback signatures (#791, #792)

The frontend rejects callbacks whose shape does not match the call the adapter emits
(`validate_amqp_consumer`, `validate_ws_endpoint` in `tinox-typecheck/src/annotations.rs`).
Before this check, a mismatching handler compiled and misread its arguments.

| Annotation | Required callback |
| --- | --- |
| `@Amqp10Consumer` | exactly one `@OnMessage fn m(msg: Amqp10Message) -> Nothing` |
| `@Amqp091Consumer` | exactly one `@OnMessage fn m(msg: AmqpMessage091) -> Nothing` |
| `@WebsocketEndpoint` | at most one each: `@OnOpen fn m(conn: Int64)`, `@OnMessage fn m(conn: Int64, msg: String)`, `@OnClose fn m(conn: Int64)`, all `-> Nothing` |

All callbacks are instance methods without type parameters.

## AMQP 1.0 contract (#792)

`Amqp10Input::prepare` checks the callback's declaration identity and these fields:

| Source field | Checked type | Physical word slot |
| --- | --- | --- |
| `Amqp10Connection.conn` | `Int64` | 0 |
| `Amqp10Session.chanId` | `Int64` | 1 |
| `Amqp10Link.handle` | `Int64` | 2 |
| `Amqp10Message.deliveryId`, `.ok`, `.errorMessage` | `Int64`, `Bool`, `String` | any (looked up) |

Each consumer owns one connection, session and receiver link, and one instance created before the
connect loop (Bug 523 reconnect keeps it). The loop grants one credit per message. It accepts the
delivery only after the callback returns normally. Otherwise the `@MessageFailure` policy retries,
then rejects. A cancelled receive returns no message and is never dereferenced. The reconnect and
setup-failure IR is shared with the 0-9-1 adapter.

## WebSocket contract (#791)

`WsInput::prepare` checks the identity of each declared callback, and `WsFrame.opcode` (`Int64`,
slot 1). It also fixes the port, the symbols and the instance ownership:

- **Instance:** an application- or startup-scoped endpoint is one shared singleton
  (`{Class}_di_get`). Any other endpoint gets a fresh instance per connection, with its field
  defaults.
- **Connection:** the accept loop owns the listening socket. Each accepted connection belongs to
  its own detached worker thread.
- **Cleanup:** every exit of the worker reaches one shared cleanup: `@OnClose`, `Ws::close`,
  budget release.
- **Failed read:** a read that fails returns no frame. The worker ends the connection without
  dereferencing it.

Callback failures:

- **Managed service:** a throwing callback is a service failure (fail-fast). The service stops,
  and active connections receive close code 1001.
- **Unmanaged** (Bug 559): the failure is reported on stderr and ends only that connection, with
  close code 1011. Before, the error stayed set, the next read returned no frame, and the worker
  crashed the process.

Verified by `crates/tinox/tests/ws_endpoint_lifecycle.rs` with an independent client (Python
`websockets`):
- open, message and close on per-connection and shared instances;
- a throwing callback, in managed and unmanaged mode;
- an abrupt client disconnect;
- SIGTERM with active connections on two endpoints;
- exactly one `@OnClose` per connection in every case.

## ORM planning contract (#790)

`orm_plan.rs` decides each `DB::of(T)` statement without emitting IR: its SQL text, the bound
values in placeholder order (`QueryPlan.steps`, also the evaluation order), the per-column
conversion (`FieldCodec`: text, nullable text, integer, Float64, enum name) and the INSERT,
UPDATE, key and DELETE statements with their bind orders. Codegen evaluates the steps in order,
then acquires a statement connection, executes and checks the result. A failed statement frees
the result, releases the connection and throws before any row is read. Inside `@Transactional`
the runtime hands out the transaction's connection, and the thrown error rolls the transaction
back. `DB::raw` has no plan: its SQL and its `List<String>` parameters are passed through as
given. Unit tests in `orm_plan.rs` cover placeholder order, repeated placeholders, NULL against
empty strings and LIKE escaping. `crates/tinox/tests/orm_binding_drivers.rs` runs the same program
on SQLite, PostgreSQL and MySQL and reads the rows back with each database's own client.

## JSON field contract (#789)

`tinox_typecheck::json_contract::class_fields` describes every field of a `@JsonSerializable`
class once:
- source name and declaring class;
- wire name (`@JsonField`, otherwise the source name);
- nullability: not null, nullable reference (null pointer), or nullable integer (0 sentinel);
- whether the field is written (`@DoNotSerialize` excludes it) and read (always).

Fields are ordered ancestor first; a redeclared field replaces the inherited one. The checker
rejects the following:
- `@JsonField` outside `@JsonSerializable`;
- a `@JsonField` argument that is not one non-empty string literal;
- two fields with the same wire name, inherited ones included;
- nullable float, `Bool` and `Char` fields, whose null would be written as a value (#772).

Every consumer reads this same contract:
- `json_adapter.rs`: the `_toJson` writer and the `_fromJson` reader. A nullable reference is
  stored as null when its key is missing or `null`.
- request validation;
- the OpenAPI schemas of `tinox contract`;
- the Dev UI examples.

`crates/tinox/tests/json_contract_roundtrip.rs` checks the result with an independent reader
(serde_json), in Debug and Release:
- nested DTOs, lists, numeric `JsonValue` values (including integers beyond Int64);
- nullable fields, a renamed field, an excluded field;
- REST bodies, validation paths and the generated contract.

## Component plan contract (#788)

The checker (`resolve_di_providers`) selects a provider for every `@Inject` field. `di_plan.rs`
turns its result into the plan consumed by provider emission, eager startup, lifecycle hooks
and `tinox explain` (`components`, `component_order`). For each component the plan records:
- its scope (application, startup, request);
- its request-cache slot;
- every injection: field, declared type, provider, provider scope and qualifier.

The plan also fixes the initialization order: a provider comes before every component that
injects it, independent components are ordered by class name, and dependencies are visited by
provider name, so the order does not depend on import merge order. Eager `@Startup` creation
and `@OnStart` hooks follow this order; `@OnStop` hooks run in exactly the reverse order.

`tinox check` and `tinox build` report these errors before any IR is emitted:

| Graph problem | Diagnostic |
| --- | --- |
| Cycle | `Cyclic @Inject dependency: A -> B -> C -> A` |
| No provider | `Missing provider for @Inject 'A.field': ...` |
| Several providers | `Ambiguous providers for @Inject 'A.field': One, Two; select @Qualifier("name")` |
| Singleton injects request state | `Singleton cannot capture request-scoped state: A.field -> R; ...` |

The plan re-checks cycles, providers and scopes rather than trusting the checker, so lowering
never calls a missing provider symbol. An injected field without a layout slot is a hard
internal error; it used to be stored into slot 0, the vtable.

Tests:
- `crates/tinox/tests/di_component_plan.rs`: the diagnostics.
- `tests/e2e/di_component_order`: start and stop order, one instance across injection paths.
- `request_context.rs`: per-request identity and isolation.
- `shared_state.rs`: concurrent first access publishes one graph.

