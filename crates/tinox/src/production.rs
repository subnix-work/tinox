//! Redacted production configuration summary (#815).
//!
//! `tinox build` in release mode writes `<output>.config.json` for a project with a `tinox.toml`:
//! the effective build-time settings, the runtime defaults and how to override them, the
//! auto-run endpoints, the configuration keys and environment variables the program needs, and
//! warnings for development-only settings. It names settings, never their secret values: the
//! database URL loses user info and query, and runtime values (environment, properties) are not
//! known at build time at all. See docs/production-profile.md.

use crate::pm::TinoxManifest;
use serde_json::{json, Value};
use tinox_codegen::ProductionFacts;

/// `scheme://user:secret@host:port/db?password=x` -> `scheme://***@host:port/db`. A plain path
/// (SQLite) is kept; anything that looks like `user:secret@...` without a scheme is replaced.
pub fn redact_url(url: &str) -> String {
    let (scheme, rest) = match url.split_once("://") {
        Some((s, r)) => (Some(s), r),
        None => (None, url),
    };
    let rest = rest.split(['?', '#']).next().unwrap_or("");
    let (authority, path) = match rest.find('/') {
        Some(i) => rest.split_at(i),
        None => (rest, ""),
    };
    let authority = match authority.rsplit_once('@') {
        Some((_, host)) => format!("***@{host}"),
        None => authority.to_string(),
    };
    match scheme {
        Some(s) => format!("{s}://{authority}{path}"),
        None if url.contains('@') => "***".to_string(),
        None => format!("{authority}{path}"),
    }
}

/// Runtime settings with their defaults and the override that changes them. Values are read at
/// startup, so the summary documents the mechanism, not the deployed value.
fn runtime_defaults() -> Value {
    json!([
        {"setting": "HTTP listener bind address", "default": "all interfaces (0.0.0.0 / ::)", "override": "TINOX_BIND_ADDRESS"},
        {"setting": "CPUs", "default": "affinity and cgroup quota", "override": "TINOX_CPUS"},
        {"setting": "HTTP workers", "default": "CPUs", "override": "TINOX_HTTP_WORKERS / tinox.limits.http_workers"},
        {"setting": "max connections", "default": 4096, "override": "TINOX_MAX_CONNECTIONS / tinox.limits.max_connections"},
        {"setting": "max tasks", "default": 4096, "override": "TINOX_MAX_TASKS / tinox.limits.max_tasks"},
        {"setting": "max WebSocket connections", "default": 1024, "override": "TINOX_MAX_WS_CONNECTIONS / tinox.limits.max_ws_connections"},
        {"setting": "queue wait", "default": "0 ms (reject immediately)", "override": "TINOX_QUEUE_WAIT_MS / tinox.limits.queue_wait_ms"},
        {"setting": "outgoing TLS certificate verification", "default": "on (system trust store, hostname check)", "override": "Http::setTlsInsecureSkipVerify / HttpClient.tlsInsecureSkipVerify; prints a runtime warning"},
        {"setting": "telemetry export", "default": "off", "override": "tinox.telemetry.enabled / tinox.telemetry.endpoint"}
    ])
}

pub fn summary(manifest: &TinoxManifest, facts: &ProductionFacts, collector: &str) -> Value {
    let mut warnings = Vec::new();
    if manifest.dev.enabled {
        warnings.push(format!(
            "[dev] is enabled: the dev UI introspection API (config, components, test runner) listens on 127.0.0.1:{}",
            manifest.dev.port
        ));
    }
    if manifest.metrics.enabled {
        warnings.push(format!(
            "[metrics] is enabled: {} is served on the application port without authentication",
            manifest.metrics.path
        ));
    }
    let database = manifest.database.as_ref().map(|db| {
        json!({
            "driver": db.driver,
            "url": redact_url(&db.url),
            "pool": db.pool,
            "migrate_on_startup": db.migrate_on_startup,
        })
    });
    let package = manifest.package.as_ref();
    json!({
        "schema": 1,
        "package": package.map(|p| &p.name),
        "version": package.map(|p| &p.version),
        "compiler": env!("CARGO_PKG_VERSION"),
        "build": "release",
        "collector": collector,
        "endpoints": facts.endpoints.iter().map(|(protocol, detail)| json!({"protocol": protocol, "detail": detail})).collect::<Vec<_>>(),
        "dev_ui": {"enabled": manifest.dev.enabled, "port": manifest.dev.port},
        "metrics": {"enabled": manifest.metrics.enabled, "path": manifest.metrics.path},
        "startup_banner": manifest.startup.banner,
        "database": database,
        "config_keys": facts.config_keys.iter().map(|(key, required)| json!({"key": key, "required": required})).collect::<Vec<_>>(),
        "required_environment": facts.required_env,
        "runtime_defaults": runtime_defaults(),
        "warnings": warnings,
    })
}

#[cfg(test)]
mod tests {
    use super::redact_url;

    #[test]
    fn credentials_and_query_are_removed() {
        assert_eq!(redact_url("postgres://app:s3cret@db.example:5432/shop?sslmode=require&password=x"),
                   "postgres://***@db.example:5432/shop");
        assert_eq!(redact_url("mysql://root@localhost/app"), "mysql://***@localhost/app");
        assert_eq!(redact_url("postgres://db.example/shop"), "postgres://db.example/shop");
        assert_eq!(redact_url("data/app.db"), "data/app.db");
        assert_eq!(redact_url("user:pw@host/db"), "***");
        assert_eq!(redact_url("postgresql://u:p%40ss@h/d"), "postgresql://***@h/d");
    }
}
