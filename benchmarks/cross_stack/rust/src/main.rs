// Service fixture for issue #823: the external contract of benchmarks/cross_stack (#707) on axum
// (hyper HTTP/1.1) and tokio-postgres with a deadpool pool of eight connections. Only the documented
// request domain is timed; see README.md for the differences from the Go and Tinox fixtures.
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::Router;
use deadpool_postgres::{Manager, ManagerConfig, Pool, RecyclingMethod};
use serde::{Deserialize, Serialize};

#[derive(Deserialize, Serialize)]
struct Payload {
    value: i64,
}

fn reply(code: u16, value: i64) -> Response {
    let body = if code >= 400 { "{}".to_string() } else { format!("{{\"value\":{value}}}") };
    (StatusCode::from_u16(code).unwrap(), [(header::CONTENT_TYPE, "application/json")], body).into_response()
}

async fn validate(body: Bytes) -> Response {
    match serde_json::from_slice::<Payload>(&body) {
        Ok(p) if (1..=1000).contains(&p.value) => reply(200, p.value),
        _ => reply(422, 0),
    }
}

/// One statement in its own explicit transaction, like the other fixtures. A missing row commits
/// and answers `missing`; any database error answers 500.
async fn database(pool: &Pool, sql: &str, id: &str, success: u16, missing: u16) -> Response {
    let Ok(id) = id.parse::<i64>() else { return reply(400, 0) };
    let Ok(mut client) = pool.get().await else { return reply(500, 0) };
    let Ok(tx) = client.transaction().await else { return reply(500, 0) };
    let Ok(stmt) = tx.prepare_cached(sql).await else { return reply(500, 0) };
    let row = match tx.query_opt(&stmt, &[&id]).await {
        Ok(row) => row,
        Err(_) => return reply(500, 0),
    };
    if tx.commit().await.is_err() {
        return reply(500, 0);
    }
    match row {
        Some(row) => reply(success, row.get(0)),
        None => reply(missing, 0),
    }
}

const INSERT: &str = "INSERT INTO items VALUES ($1,1) ON CONFLICT DO NOTHING RETURNING value";
const SELECT: &str = "SELECT value FROM items WHERE id=$1";
const UPDATE: &str = "UPDATE items SET value=value+1 WHERE id=$1 RETURNING value";
const DELETE: &str = "DELETE FROM items WHERE id=$1 RETURNING value";

#[tokio::main]
async fn main() {
    let config: tokio_postgres::Config =
        "postgres://bench:bench@pg:5432/bench?sslmode=disable".parse().expect("database url");
    let manager = Manager::from_config(config, tokio_postgres::NoTls,
                                       ManagerConfig { recycling_method: RecyclingMethod::Fast });
    let pool = Pool::builder(manager).max_size(8).build().expect("pool");
    let app = Router::new()
        .route("/validate", post(validate))
        .route("/items/{id}", post(|State(p): State<Pool>, Path(id): Path<String>| async move {
            database(&p, INSERT, &id, 201, 409).await
        }).get(|State(p): State<Pool>, Path(id): Path<String>| async move {
            database(&p, SELECT, &id, 200, 404).await
        }).put(|State(p): State<Pool>, Path(id): Path<String>| async move {
            database(&p, UPDATE, &id, 200, 404).await
        }).delete(|State(p): State<Pool>, Path(id): Path<String>| async move {
            database(&p, DELETE, &id, 200, 404).await
        }))
        .with_state(pool);
    let listener = tokio::net::TcpListener::bind("0.0.0.0:8080").await.expect("bind :8080");
    axum::serve(listener, app).await.expect("serve");
}
