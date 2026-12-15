//! Volery coordination server library (the binary is `src/main.rs`).
//! Exposed as a library so integration tests can run a real server in-process.

pub mod conn;
pub mod db;
pub mod state;

use std::net::{IpAddr, SocketAddr};

use axum::{
    Router,
    extract::{ConnectInfo, State, WebSocketUpgrade},
    http::{Extensions, HeaderMap, StatusCode},
    response::IntoResponse,
    routing::get,
};

/// Compares secrets without leaking where they differ.
pub(crate) fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// The client's network, for limits on anonymous requests: the peer address,
/// or, from a proxy on this machine, the address the proxy appended last to
/// `X-Forwarded-For` (the one it saw; earlier entries are the client's own
/// claims). IPv6 addresses count per /64. `None` without connection info.
pub fn source_key(peer: Option<SocketAddr>, headers: &HeaderMap) -> Option<String> {
    let mut ip = peer?.ip();
    if ip.is_loopback()
        && let Some(fwd) = headers.get_all("x-forwarded-for").iter().filter_map(|v| v.to_str().ok()).next_back()
        && let Some(last) = fwd.rsplit(',').next().and_then(|s| s.trim().parse::<IpAddr>().ok())
    {
        ip = last;
    }
    Some(match ip {
        IpAddr::V4(v4) => v4.to_string(),
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => v4.to_string(),
            None => {
                let s = v6.segments();
                format!("{:x}:{:x}:{:x}:{:x}::/64", s[0], s[1], s[2], s[3])
            }
        },
    })
}

/// Router with only the API (no static files); used by tests.
pub fn api(st: state::Shared) -> Router {
    async fn ws(upgrade: WebSocketUpgrade, headers: HeaderMap, ext: Extensions, State(st): State<state::Shared>) -> impl IntoResponse {
        // Served with connection info (the binary does), the client's network limits its anonymous requests.
        let source = source_key(ext.get::<ConnectInfo<SocketAddr>>().map(|c| c.0), &headers);
        // Larger than an envelope may be, so oversized ones get a `too_large` reply.
        let max = volery_protocol::wire::MAX_MESSAGE;
        upgrade.max_message_size(max).max_frame_size(max).on_upgrade(move |s| conn::handle_from(s, st, source))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_keys() {
        let h = HeaderMap::new();
        assert_eq!(source_key(None, &h), None);
        assert_eq!(source_key(Some("203.0.113.7:5000".parse().unwrap()), &h).as_deref(), Some("203.0.113.7"));
        assert_eq!(source_key(Some("[2001:db8:1:2:3:4:5:6]:5000".parse().unwrap()), &h).as_deref(), Some("2001:db8:1:2::/64"));
        assert_eq!(source_key(Some("[::ffff:198.51.100.1]:5000".parse().unwrap()), &h).as_deref(), Some("198.51.100.1"));
        let mut fwd = HeaderMap::new();
        fwd.insert("x-forwarded-for", "1.2.3.4, 198.51.100.9".parse().unwrap());
        // From a local proxy: the address it appended. From anyone else: ignored.
        assert_eq!(source_key(Some("127.0.0.1:5000".parse().unwrap()), &fwd).as_deref(), Some("198.51.100.9"));
        assert_eq!(source_key(Some("203.0.113.7:5000".parse().unwrap()), &fwd).as_deref(), Some("203.0.113.7"));
        assert_eq!(source_key(Some("127.0.0.1:5000".parse().unwrap()), &h).as_deref(), Some("127.0.0.1"));
    }
}
