//! Volery coordination server library (the binary is `src/main.rs`).
//! Exposed as a library so integration tests can run a real server in-process.

pub mod conn;
pub mod db;
pub mod state;

use axum::{
    Router,
    extract::{State, WebSocketUpgrade},
    response::IntoResponse,
    routing::get,
};

/// Router with only the API (no static files); used by tests.
pub fn api(st: state::Shared) -> Router {
    async fn ws(upgrade: WebSocketUpgrade, State(st): State<state::Shared>) -> impl IntoResponse {
        upgrade.max_message_size(conn::MAX_FRAME + 64 * 1024).on_upgrade(move |s| conn::handle(s, st))
    }
    Router::new().route("/v1/ws", get(ws)).route("/healthz", get(|| async { "ok" })).with_state(st)
}
