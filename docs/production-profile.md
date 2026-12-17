# Production configuration profile

This page lists what a Tinox service does by default, how to change each setting, and which
settings are development-only. It applies to the supported service stack: HTTP/1, HTTP/3,
WebSocket, AMQP consumers and the database pool. Every default here is either safe for
production or reported where it is not (#815).

## The build summary

`tinox build --release` (also the default mode of `tinox build`) of a project with a
`tinox.toml` writes `<output>.config.json` next to the binary. It prints one line:

```
Configuration summary: app.config.json (1 warning(s))
```

The summary records:

- the package, version, compiler and collector;
- the auto-run endpoints;
- the dev UI and metrics switches and the startup banner;
- the database driver, pool and migration switch;
- every `@Config` key, and whether it is required;
- the environment variables a route guard needs;
- the runtime defaults with their overrides;
- warnings for development-only settings.

**It contains no secret values.** The database URL loses its user info and query string, as in
`postgres://***@db.internal:5432/shop`. Runtime values from environment variables and
`application.properties` are not known at build time, so the summary names the keys only. A
debug build writes no summary.

## Effective defaults and overrides

| Area | Default | Override | Notes |
|---|---|---|---|
| HTTP listener address | all interfaces | `TINOX_BIND_ADDRESS` | Bind to a private interface behind a proxy. |
| HTTP port | `8080`, or the annotation's port | `TINOX_PORT` at build time | Fixed in the binary. `[docker] ports` only documents exposure. |
| CPUs | affinity and cgroup quota | `TINOX_CPUS` | Shown in the startup banner. |
| HTTP workers | CPUs | `TINOX_HTTP_WORKERS`, `tinox.limits.http_workers` | |
| Connections | 4096 | `TINOX_MAX_CONNECTIONS`, `tinox.limits.max_connections` | Above budget: `503` with `Retry-After: 1`. |
| Tasks | 4096 | `TINOX_MAX_TASKS`, `tinox.limits.max_tasks` | Above budget, `spawn` returns a failed task. |
| WebSocket connections | 1024 | `TINOX_MAX_WS_CONNECTIONS`, `tinox.limits.max_ws_connections` | Above budget, the connection is closed after the upgrade. |
| Queue wait | 0 ms | `TINOX_QUEUE_WAIT_MS`, `tinox.limits.queue_wait_ms` | 0 rejects immediately. |
| Outgoing TLS verification | on (system trust store, hostname check) | `Http::setTlsInsecureSkipVerify`, `HttpClient.tlsInsecureSkipVerify` | Disabling it prints a warning on stderr, once per process. |
| Dev UI introspection | off | `[dev] enabled = true` | Loopback only. A release build warns and lists it in the summary. |
| Metrics endpoint | off | `[metrics] enabled = true` | Unauthenticated on the application port. Listed as a warning. |
| Startup banner | on for services | `[startup] banner = false` | |
| Telemetry export | off | `tinox.telemetry.enabled`, `tinox.telemetry.endpoint` | |
| Database pool | 5 connections | `[database] pool` | |
| Schema migration at startup | off | `[database] migrate_on_startup` | |

Environment variables take precedence over `application.properties`. Every limit value is
validated at startup. A malformed or out-of-range value stops the process with
`tinox: invalid ...`; it is never replaced by a default.

## Required settings fail at startup

| Feature | Requirement | Missing |
|---|---|---|
| `@Config` field without a default | key in the environment or `application.properties` | every missing or unparseable key is listed, then the service exits with status 1 before any component starts |
| `@OIDCRolesAllowed` | `OIDC_ISSUER`, `OIDC_JWKS_URI`, `OIDC_AUDIENCE` | same. Before #815 the guard exited on the first protected request, after the service had reported ready. |
| `@Auth` | a validator | compile error |

## Allowed exceptions are visible

A development or insecure setting may be used deliberately, but never silently. The dev UI
and the metrics endpoint appear as warnings in the build summary and the dev UI also on
stderr. Disabled certificate verification is announced on stderr when it is first enabled.

## Overload behaviour

The budgets above are enforced and tested under controlled load in
`crates/tinox/tests/concurrency_budgets.rs`:

- HTTP connections over budget get `503`, and the server serves again once load drops.
- `spawn` over the task budget fails instead of growing threads.
- WebSocket connections over budget are closed, and the budget recovers.
- More than 4096 simultaneous connections are served without slot mix-ups.

Readiness and shutdown under signals are covered by `service_lifecycle.rs`.

## Tests

`crates/tinox/tests/production_profile.rs` checks that:

- the summary is redacted;
- the OIDC settings are required at startup;
- the TLS warning appears exactly once.

Invalid limits are covered in `concurrency_budgets.rs`, and missing `@Config` keys in
`config_validation.rs`.
