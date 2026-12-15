//! Volery coordination server library (the binary is `src/main.rs`).
//! Exposed as a library so integration tests can run a real server in-process.

pub mod conn;
pub mod db;
pub mod state;

use axum::{
    Router,
    extract::{State, WebSocketUpgrade},
    http::{HeaderMap, StatusCode},
    response::IntoResponse,
    routing::get,
};

/// Compares secrets without leaking where they differ.
pub(crate) fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// Router with only the API (no static files); used by tests.
pub fn api(st: state::Shared) -> Router {
    async fn ws(upgrade: WebSocketUpgrade, State(st): State<state::Shared>) -> impl IntoResponse {
        // Larger than an envelope may be, so oversized ones get a `too_large` reply.
        let max = volery_protocol::wire::MAX_MESSAGE;
        upgrade.max_message_size(max).max_frame_size(max).on_upgrade(move |s| conn::handle(s, st))
    }
    // Healthy when the database answers.
    async fn health(State(st): State<state::Shared>) -> impl IntoResponse {
        match tokio::task::spawn_blocking(move || st.db.stats()).await {
            Ok(Ok(_)) => (StatusCode::OK, "ok"),
            _ => (StatusCode::SERVICE_UNAVAILABLE, "database unavailable"),
        }
    }
    // Prometheus metrics, only with `VOLERY_METRICS_TOKEN` set and presented.
    async fn metrics(headers: HeaderMap, State(st): State<state::Shared>) -> impl IntoResponse {
        let Some(token) = st.config.metrics_token.clone() else { return (StatusCode::NOT_FOUND, String::new()) };
        let ok = headers.get("authorization").and_then(|v| v.to_str().ok()).and_then(|v| v.strip_prefix("Bearer ")).is_some_and(|t| ct_eq(t.as_bytes(), token.as_bytes()));
        if !ok {
            return (StatusCode::UNAUTHORIZED, String::new());
        }
        let online = st.online_count();
        let stats = tokio::task::spawn_blocking({
            let st = st.clone();
            move || st.db.stats()
        })
        .await;
        let Ok(Ok(s)) = stats else { return (StatusCode::SERVICE_UNAVAILABLE, String::new()) };
        let body = format!(
            "# HELP volery_accounts Accounts on this server.\n# TYPE volery_accounts gauge\nvolery_accounts {}\n\
             # HELP volery_sessions Stored sessions.\n# TYPE volery_sessions gauge\nvolery_sessions {}\n\
             # HELP volery_stored_bytes Bytes of stored envelopes and slots.\n# TYPE volery_stored_bytes gauge\nvolery_stored_bytes {}\n\
             # HELP volery_online_connections Open client and device connections.\n# TYPE volery_online_connections gauge\nvolery_online_connections {online}\n",
            s.accounts, s.sessions, s.bytes
        );
        (StatusCode::OK, body)
    }
    Router::new().route("/v1/ws", get(ws)).route("/healthz", get(health)).route("/metrics", get(metrics)).with_state(st)
}
