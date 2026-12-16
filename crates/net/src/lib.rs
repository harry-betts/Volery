//! Async client for the Volery server's WebSocket protocol.
//!
//! [`Connection::connect`] returns the connection plus a receiver of server
//! [`Push`] events. Requests are matched to replies by `rid`.
//!
//! TLS: `https://`/`wss://` servers are verified against the Mozilla root
//! store (webpki-roots), negotiated by rustls with hybrid post-quantum key exchange (X25519MLKEM768). Plain `ws://` works for local
//! servers and over private networks such as Tailscale.

#![forbid(unsafe_code)]

pub mod http;

use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU32, AtomicU64, Ordering},
    },
    time::Duration,
};

use futures_util::{SinkExt, StreamExt};
use tokio::sync::{mpsc, oneshot};
use tokio_tungstenite::tungstenite::{Message, protocol::WebSocketConfig};
use volery_core::keys::Identity;
use volery_protocol::{
    Id,
    wire::{ClientFrame, MAX_MESSAGE, Push, Request, Response, ServerFrame, WireError, auth_message},
};

/// How long connecting (TCP, TLS, WebSocket upgrade) may take.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
/// How often we ping the server.
const PING_EVERY: Duration = Duration::from_secs(20);
/// A connection that hears nothing (not even a pong) for this long is dead.
const IDLE_TIMEOUT: Duration = Duration::from_secs(60);
/// A request fails if the server sends nothing for this long while it waits.
/// Frames still arriving (a long inbox replay, a big page on a slow link) keep
/// it waiting: the server answers in order, so the reply is on its way.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

/// Errors talking to the server.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// Transport failure.
    #[error("connection: {0}")]
    Transport(String),
    /// The server answered with an error.
    #[error("server: {} ({})", .0.message, .0.code)]
    Server(WireError),
    /// The server's answer wasn't what this request expects.
    #[error("unexpected response: {0}")]
    Unexpected(String),
    /// Crypto failure.
    #[error("crypto: {0}")]
    Crypto(#[from] volery_crypto::Error),
    /// Timed out.
    #[error("timed out")]
    Timeout,
}

/// Result alias.
pub type Result<T> = core::result::Result<T, Error>;

type Pending = Arc<Mutex<HashMap<u32, oneshot::Sender<core::result::Result<Response, WireError>>>>>;

/// A live connection. Cheap to clone.
#[derive(Clone)]
pub struct Connection {
    out: mpsc::UnboundedSender<Vec<u8>>,
    pending: Pending,
    next: Arc<AtomicU32>,
    closed: Arc<std::sync::atomic::AtomicBool>,
    /// When the server was last heard from, in ms since `since`.
    heard: Arc<AtomicU64>,
    since: tokio::time::Instant,
}

/// Turns `http(s)://host` into `ws(s)://host/v1/ws`.
pub fn ws_url(server: &str) -> String {
    let s = server.trim_end_matches('/');
    let s = if let Some(rest) = s.strip_prefix("https://") {
        format!("wss://{rest}")
    } else if let Some(rest) = s.strip_prefix("http://") {
        format!("ws://{rest}")
    } else {
        s.to_owned()
    };
    if s.ends_with("/v1/ws") { s } else { format!("{s}/v1/ws") }
}

impl Connection {
    /// Connects to `server` (`http://…`, `https://…`, `ws://…/v1/ws`).
    pub async fn connect(server: &str) -> Result<(Connection, mpsc::UnboundedReceiver<Push>)> {
        // aws-lc-rs provider: hybrid X25519MLKEM768 key exchange preferred.
        // Installed once per process ("already installed" is fine).
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        let url = ws_url(server);
        let config = WebSocketConfig::default().max_message_size(Some(MAX_MESSAGE)).max_frame_size(Some(MAX_MESSAGE));
        let (ws, _) = tokio::time::timeout(CONNECT_TIMEOUT, tokio_tungstenite::connect_async_with_config(&url, Some(config), true))
            .await
            .map_err(|_| Error::Transport(format!("{url}: no answer within {}s", CONNECT_TIMEOUT.as_secs())))?
            .map_err(|e| Error::Transport(format!("{url}: {e}")))?;
        let (mut sink, mut stream) = ws.split();
        let (out_tx, mut out_rx) = mpsc::unbounded_channel::<Vec<u8>>();
        let (push_tx, push_rx) = mpsc::unbounded_channel::<Push>();
        let pending: Pending = Arc::new(Mutex::new(HashMap::new()));

        // Closing this stops the writer (and so the socket) when the reader gives up.
        let (dead_tx, mut dead_rx) = oneshot::channel::<()>();
        tokio::spawn(async move {
            let mut ping = tokio::time::interval(PING_EVERY);
            loop {
                tokio::select! {
                    m = out_rx.recv() => match m {
                        Some(b) => if sink.send(Message::Binary(b.into())).await.is_err() { break },
                        None => break,
                    },
                    _ = ping.tick() => if sink.send(Message::Ping(Vec::new().into())).await.is_err() { break },
                    _ = &mut dead_rx => break,
                }
            }
            let _ = sink.close().await;
        });

        let p = pending.clone();
        let closed = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let closed2 = closed.clone();
        let since = tokio::time::Instant::now();
        let heard = Arc::new(AtomicU64::new(0));
        let heard2 = heard.clone();
        tokio::spawn(async move {
            loop {
                // Anything from the server (pongs included) proves the connection alive;
                // silence means a half-open connection TCP hasn't noticed yet.
                let msg = match tokio::time::timeout(IDLE_TIMEOUT, stream.next()).await {
                    Ok(Some(Ok(m))) => m,
                    Ok(_) => break,
                    Err(_) => {
                        tracing::warn!("no answer from the server for {}s, reconnecting", IDLE_TIMEOUT.as_secs());
                        break;
                    }
                };
                heard2.store(since.elapsed().as_millis() as u64, Ordering::Relaxed);
                let Message::Binary(b) = msg else { continue };
                match ServerFrame::decode(&b) {
                    Ok(ServerFrame::Reply { rid, result }) => {
                        if let Some(tx) = p.lock().unwrap_or_else(|e| e.into_inner()).remove(&rid) {
                            let _ = tx.send(result);
                        }
                    }
                    Ok(ServerFrame::Push { push }) => {
                        // A caller that dropped the push receiver just isn't
                        // interested in events; the connection stays up.
                        let _ = push_tx.send(push);
                    }
                    Err(e) => tracing::warn!("undecodable frame from server: {e}"),
                }
            }
            // Fail everything still waiting, and refuse new requests.
            closed2.store(true, Ordering::Relaxed);
            p.lock().unwrap_or_else(|e| e.into_inner()).clear();
            drop(dead_tx);
        });

        Ok((Connection { out: out_tx, pending, next: Arc::new(AtomicU32::new(1)), closed, heard, since }, push_rx))
    }

    /// Sends a request and waits for its reply, for as long as the server keeps
    /// sending (it fails after 30 s without a frame).
    pub async fn request(&self, msg: Request) -> Result<Response> {
        if !self.is_open() {
            return Err(Error::Transport("connection closed".into()));
        }
        let rid = self.next.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        self.pending.lock().unwrap_or_else(|e| e.into_inner()).insert(rid, tx);
        self.out.send(ClientFrame { rid, msg }.encode()).map_err(|_| Error::Transport("connection closed".into()))?;
        let sent = tokio::time::Instant::now();
        let mut rx = rx;
        loop {
            // The deadline moves with the last frame heard after sending.
            let heard = self.since + Duration::from_millis(self.heard.load(Ordering::Relaxed));
            let deadline = heard.max(sent) + REQUEST_TIMEOUT;
            if tokio::time::Instant::now() >= deadline {
                self.pending.lock().unwrap_or_else(|e| e.into_inner()).remove(&rid);
                return Err(Error::Timeout);
            }
            match tokio::time::timeout_at(deadline, &mut rx).await {
                Err(_) => continue,
                Ok(Err(_)) => return Err(Error::Transport("connection closed".into())),
                Ok(Ok(r)) => return r.map_err(Error::Server),
            }
        }
    }

    /// Sends a request without waiting for its reply, which is dropped. For
    /// live events: waiting would hold each one back by a round trip.
    pub fn send_nowait(&self, msg: Request) -> Result<()> {
        let rid = self.next.fetch_add(1, Ordering::Relaxed);
        self.out.send(ClientFrame { rid, msg }.encode()).map_err(|_| Error::Transport("connection closed".into()))
    }

    /// True while the connection is up.
    pub fn is_open(&self) -> bool {
        !self.out.is_closed() && !self.closed.load(Ordering::Relaxed)
    }

    /// Logs in as `identity` in `account` (each step within the request timeout).
    pub async fn authenticate(&self, account: Id, identity: &Identity) -> Result<()> {
        let (nonce, server_id) = match self.request(Request::Hello { account, endpoint: identity.id }).await? {
            Response::Challenge { nonce, server_id } => (nonce, server_id),
            other => return Err(Error::Unexpected(format!("{other:?}"))),
        };
        let s = identity.sig.sign("ws-auth", &auth_message(&server_id, &nonce, &account, &identity.id))?;
        match self.request(Request::Auth { sig: s.as_bytes().to_vec() }).await? {
            Response::Ok => Ok(()),
            other => Err(Error::Unexpected(format!("{other:?}"))),
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn urls() {
        assert_eq!(super::ws_url("https://v.example/"), "wss://v.example/v1/ws");
        assert_eq!(super::ws_url("http://127.0.0.1:7878"), "ws://127.0.0.1:7878/v1/ws");
        assert_eq!(super::ws_url("ws://h/v1/ws"), "ws://h/v1/ws");
    }
}

#[cfg(test)]
mod tls_tests {
    /// Needs the internet: `cargo test -p volery-net -- --ignored`.
    /// A TLS failure would mention certificates/handshake; reaching HTTP means TLS worked.
    #[tokio::test]
    #[ignore]
    async fn tls_handshake_reaches_http_layer() {
        let err = super::Connection::connect("https://example.com").await.err().expect("example.com has no websocket endpoint").to_string();
        assert!(err.contains("HTTP error") || err.contains("404") || err.contains("405") || err.contains("400"), "{err}");
    }
}
