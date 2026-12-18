//! Volery coordination server library (the binary is `src/main.rs`).
//! Exposed as a library so integration tests can run a real server in-process.

pub mod conn;
pub mod db;
pub mod gate;
pub mod state;

use std::{
    net::{IpAddr, SocketAddr},
    path::PathBuf,
};

use axum::{
    Router,
    extract::{ConnectInfo, Request, State, WebSocketUpgrade},
    http::{Extensions, HeaderMap, HeaderValue, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::get,
};
use tower_http::services::{ServeDir, ServeFile};

/// Compares secrets without leaking where they differ.
pub(crate) fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// Set by `VOLERY_TRUSTED_PROXY`: a proxy on a private network (Docker, a LAN) is believed too.
static TRUST_PRIVATE_PROXY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn trust_private_proxy(on: bool) {
    TRUST_PRIVATE_PROXY.store(on, std::sync::atomic::Ordering::Relaxed);
}

fn trusted_proxy(ip: IpAddr) -> bool {
    let private = match ip {
        IpAddr::V4(v4) => v4.is_private(),
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map_or(v6.is_unique_local(), |v4| v4.is_private()),
    };
    ip.is_loopback() || (private && TRUST_PRIVATE_PROXY.load(std::sync::atomic::Ordering::Relaxed))
}

/// The client's network, for limits on anonymous requests: the peer address,
/// or, from a trusted proxy, the address the proxy appended last to
/// `X-Forwarded-For` (the one it saw; earlier entries are the client's own
/// claims). IPv6 addresses count per /64. `None` without connection info.
pub fn source_key(peer: Option<SocketAddr>, headers: &HeaderMap) -> Option<String> {
    let mut ip = peer?.ip();
    if trusted_proxy(ip)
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
        let peer = ext.get::<ConnectInfo<gate::Peer>>().map(|c| c.0.clone());
        let source = source_key(peer.as_ref().map(|p| p.addr), &headers);
        // From here on, a connection that doesn't sign in may only send so many bytes.
        let gate = peer.map(|p| p.gate);
        if let Some(g) = &gate {
            g.arm();
        }
        // Larger than an envelope may be, so oversized ones get a `too_large` reply.
        let max = volery_protocol::wire::MAX_MESSAGE;
        upgrade.max_message_size(max).max_frame_size(max).on_upgrade(move |s| conn::handle_from(s, st, source, gate))
    }
    // Healthy when the database answers.
    async fn health(State(st): State<state::Shared>) -> impl IntoResponse {
        match tokio::task::spawn_blocking(move || st.db.ping()).await {
            Ok(Ok(())) => (StatusCode::OK, "ok"),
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
        let version = env!("CARGO_PKG_VERSION");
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
             # HELP volery_online_connections Open client and device connections.\n# TYPE volery_online_connections gauge\nvolery_online_connections {online}\n\
             # HELP volery_build_info The running server's version.\n# TYPE volery_build_info gauge\nvolery_build_info{{version=\"{version}\"}} 1\n",
            s.accounts, s.sessions, s.bytes
        );
        (StatusCode::OK, body)
    }
    // The server's version, so the device installer can fetch the matching
    // voleryd release when this server has no build for a platform.
    async fn version() -> &'static str {
        env!("CARGO_PKG_VERSION")
    }
    Router::new()
        .route("/v1/ws", get(ws))
        .route("/v1/version", get(version))
        .route("/healthz", get(health))
        .route("/metrics", get(metrics))
        .with_state(st)
}

/// The whole server: the API, `/download/` and, with `ui_dir`, the web app,
/// all with [`security_headers`].
pub fn app(st: state::Shared, ui_dir: Option<PathBuf>, downloads_dir: Option<PathBuf>) -> Router {
    /// `/download/*` on a server without `VOLERY_DOWNLOADS_DIR`. The body is a shell
    /// script too, so `curl … | sh` without `-f` still says what's wrong.
    async fn no_downloads() -> (StatusCode, &'static str) {
        (StatusCode::NOT_FOUND, "echo 'error: this Volery server does not host voleryd downloads (VOLERY_DOWNLOADS_DIR is not set); install voleryd another way' >&2; exit 1\n")
    }
    let mut r = api(st);
    // Always routed, so a missing download is a 404 (and `curl -f … | sh` fails
    // clearly) rather than the web app's index.html.
    r = match downloads_dir {
        Some(dir) => r.nest_service("/download", ServeDir::new(dir)),
        None => r.nest_service("/download", get(no_downloads)),
    };
    if let Some(dir) = ui_dir {
        // SPA: unknown paths fall back to index.html.
        r = r.fallback_service(ServeDir::new(&dir).fallback(ServeFile::new(dir.join("index.html"))));
    }
    r.layer(middleware::from_fn(security_headers))
}

/// The Content-Security-Policy for the web app; the same as `deploy/Caddyfile`.
/// The app is a static bundle from this origin: no inline scripts (the theme
/// loader is `/theme-init.js`), WebAssembly for the crypto core, a worker,
/// a same-origin WebSocket, and font subsets the build inlines as `data:`.
pub const CSP: &str = "default-src 'self'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self' 'unsafe-inline'; font-src 'self' data:; img-src 'self' data:; connect-src 'self'; worker-src 'self' blob:; manifest-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'";

/// Adds the security headers `deploy/Caddyfile` sets, so setups without Caddy
/// (`tailscale serve`, the systemd unit on its own) get them too. A header the
/// response already has is kept; a proxy in front may replace them (Caddy's
/// `header` directive does), so they're never doubled. HSTS only when the
/// request came over HTTPS (a TLS proxy says so with `X-Forwarded-Proto`):
/// over plain HTTP browsers ignore it, and it would pin a test setup to HTTPS.
pub async fn security_headers(req: Request, next: Next) -> Response {
    let https = req.headers().get("x-forwarded-proto").and_then(|v| v.to_str().ok()).is_some_and(|v| v.split(',').next().is_some_and(|p| p.trim().eq_ignore_ascii_case("https")));
    let mut res = next.run(req).await;
    let h = res.headers_mut();
    let mut set = |name: header::HeaderName, value: &'static str| {
        h.entry(name).or_insert(HeaderValue::from_static(value));
    };
    set(header::CONTENT_SECURITY_POLICY, CSP);
    // For browsers without CSP `frame-ancestors`.
    set(header::X_FRAME_OPTIONS, "DENY");
    set(header::X_CONTENT_TYPE_OPTIONS, "nosniff");
    set(header::REFERRER_POLICY, "no-referrer");
    if https {
        set(header::STRICT_TRANSPORT_SECURITY, "max-age=31536000");
    }
    res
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
