//! One WebSocket connection: authentication, then request handling.

use std::{
    collections::VecDeque,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use axum::extract::ws::{Message, WebSocket};
use futures_util::{SinkExt, StreamExt};
use tokio::sync::{Notify, mpsc};
use volery_crypto::sig;
use volery_protocol::{
    Envelope, Id, Kind,
    roster::{Role, SignedRoster},
    wire::{ClientFrame, MAX_ENVELOPE, Push, Request, Response, ServerFrame, SessionMeta, WireError, auth_message},
};

use crate::{
    db::{StoreError, now},
    state::{OUTBOX, Online, Outbox, Shared, Signup},
};

/// Max envelope size accepted (bytes of CBOR).
pub const MAX_FRAME: usize = MAX_ENVELOPE;
/// Frames this connection queues for itself (replies, and what they bring:
/// sync and inbox replay). Kept apart from the push outbox, so a long replay
/// waits for the client instead of filling the outbox and getting it cut off.
const REPLIES: usize = 64;
/// Rows per replay batch, and the bytes a page (history, session index, replay
/// batch) aims to stay under. A page always holds at least one row.
const REPLAY_BATCH: u32 = 200;
const PAGE_BUDGET: usize = 1024 * 1024;
/// Server pings this often; browsers and voleryd answer (browsers automatically).
const PING_EVERY: Duration = Duration::from_secs(25);
/// A connection silent this long (no request, ping or pong) is gone: a sleeping
/// laptop or a dropped network that never sent a FIN.
const IDLE_TIMEOUT: Duration = Duration::from_secs(75);
/// Link offers kept at once, server-wide (they are anonymous).
const MAX_LIVE_LINKS: u32 = 1000;
/// Length of enrolment and link MACs.
const MAC_LEN: usize = volery_crypto::pairing::MAC_LEN;
/// DESIGN.md §6.5: one-time, 15 minutes.
const ENROL_TTL: i64 = 15 * 60;
const LINK_TTL: i64 = 900;
/// Largest message read from a connection that hasn't signed in: room for a
/// new account or a long device list, far less than a chat message may be.
const MAX_ANON_FRAME: usize = 2 * 1024 * 1024;
/// How long a connection may stay without signing in. Longer than a link code lives.
const ANON_TIMEOUT: Duration = Duration::from_secs(20 * 60);
/// Differently named status slots one browser or device may keep.
const MAX_SLOTS_PER_SENDER: u32 = 512;

type Reply = Result<Response, WireError>;

/// Requests per second and burst, before and after authentication. History
/// paging and approvals burst; nothing legitimate sustains more.
const RATE_ANON: (f64, f64) = (5.0, 20.0);
const RATE_AUTHED: (f64, f64) = (100.0, 400.0);
/// Rejected requests in a row before the connection is closed.
const MAX_REJECTED: u32 = 100;

struct Bucket {
    tokens: f64,
    at: Instant,
}

impl Bucket {
    fn take(&mut self, (rate, burst): (f64, f64)) -> bool {
        let now = Instant::now();
        self.tokens = (self.tokens + now.duration_since(self.at).as_secs_f64() * rate).min(burst);
        self.at = now;
        if self.tokens >= 1.0 {
            self.tokens -= 1.0;
            true
        } else {
            false
        }
    }
}

/// Runs blocking work (SQLite) without stalling other connections' tasks.
fn blocking<T>(f: impl FnOnce() -> T) -> T {
    match tokio::runtime::Handle::try_current().map(|h| h.runtime_flavor()) {
        Ok(tokio::runtime::RuntimeFlavor::MultiThread) => tokio::task::block_in_place(f),
        _ => f(),
    }
}

/// Push endpoints must be `https://` on a public host name (no IP literals,
/// localhost or local names, no unusual ports), so the relay can't be pointed
/// at the server's own network. Tests may allow anything `http(s)://`.
fn push_url_allowed(url: &str, allow_insecure: bool) -> bool {
    // Nothing that could end the request line early and start another.
    if url.bytes().any(|b| b <= b' ' || b >= 0x7f) {
        return false;
    }
    let Some(origin) = volery_push::origin(url) else { return false };
    if allow_insecure {
        return true;
    }
    let Some(authority) = origin.strip_prefix("https://") else { return false };
    if authority.contains('@') || authority.starts_with('[') {
        return false;
    }
    let host = match authority.rsplit_once(':') {
        Some((h, "443")) => h,
        Some(_) => return false,
        None => authority,
    }
    .to_ascii_lowercase();
    let host = host.trim_end_matches('.');
    !(host.is_empty()
        || host.parse::<std::net::IpAddr>().is_ok()
        || !host.contains('.')
        || host.bytes().any(|b| !(b.is_ascii_alphanumeric() || b == b'.' || b == b'-'))
        || host.rsplit('.').next().is_some_and(|tld| tld.bytes().all(|b| b.is_ascii_digit()) || ["localhost", "local", "internal", "lan", "home", "arpa", "test", "invalid"].contains(&tld)))
}

fn err(code: &str, msg: impl Into<String>) -> WireError {
    WireError::new(code, msg)
}

fn internal<E: std::fmt::Display>(e: E) -> WireError {
    tracing::error!("internal error: {e}");
    err("internal", "Something went wrong on the server. Try again; if it keeps happening, check the server's logs.")
}

enum Auth {
    None,
    Challenged { account: Id, endpoint: Id, nonce: Vec<u8> },
    Done { account: Id, endpoint: Id, role: Role },
}

struct Conn {
    st: Shared,
    tx: Outbox,
    kill: Arc<Notify>,
    /// See `hold` in [`handle_from`].
    hold: Arc<AtomicBool>,
    /// The client's address, if known.
    source: Option<String>,
    auth: Auth,
    /// Pushes produced while handling a request, sent before its reply.
    queued: Vec<ServerFrame>,
    /// Stored envelopes to stream after `queued`: before the reply for `Sync`,
    /// after it for a device's inbox.
    replay: Option<Replay>,
}

/// A backlog sent in batches, so it's never all in memory at once.
enum Replay {
    /// Stored direct envelopes for clients (`Sync`).
    Directs { account: Id, after: u64 },
    /// A device's undelivered envelopes (on authentication).
    Inbox { account: Id, endpoint: Id },
}

/// What a connection queues for itself (bounded by `REPLIES`, so the
/// size difference between variants costs little).
#[allow(clippy::large_enum_variant)]
enum Out {
    Frame(ServerFrame),
    /// A device's inbox replay is done: release the pushes held during it,
    /// skipping stored envelopes it already carried (cursor up to `replayed`).
    Release { replayed: u64 },
}

/// Skips a held or later push the inbox replay already delivered.
fn already_replayed(f: &ServerFrame, replayed: u64) -> bool {
    matches!(f, ServerFrame::Push { push: Push::Deliver { cursor, .. } } if *cursor != 0 && *cursor <= replayed)
}

/// Time a frame of `len` bytes may take to reach the client: the idle timeout,
/// plus the time to send it at 64 KiB/s (a slow phone uplink).
fn write_timeout(len: usize) -> Duration {
    IDLE_TIMEOUT + Duration::from_secs((len / (64 * 1024)) as u64)
}

pub async fn handle(socket: WebSocket, st: Shared) {
    handle_from(socket, st, None, None).await
}

/// The largest status one browser or device may keep on the server, per name.
const MAX_SLOT_BYTES: usize = 4 * 1024 * 1024;

/// Connections that haven't signed in yet, per client address: each may make
/// the server buffer a large message, so one address only gets so many.
const MAX_ANON_PER_SOURCE: usize = 8;
static ANON: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<String, usize>>> = std::sync::LazyLock::new(Default::default);

/// The status slots Volery uses: a fixed few, and one policy per device.
fn slot_name_ok(n: &str) -> bool {
    matches!(n, "status" | "sessions" | "approvals" | "push" | "notes" | "keyring") || n.strip_prefix("policy:").is_some_and(|h| h.len() == 32 && h.bytes().all(|c| c.is_ascii_hexdigit()))
}

/// Whether a `source` (an IPv4 address, or an IPv6 /64) is loopback or private.
fn is_local_source(s: &str) -> bool {
    match s.parse::<std::net::Ipv4Addr>() {
        Ok(ip) => ip.is_loopback() || ip.is_private(),
        Err(_) => s.starts_with("0:0:0:0:") || s.starts_with("fc") || s.starts_with("fd"),
    }
}

/// Counts one unsigned-in connection; dropped when it signs in or closes.
struct AnonSlot(String);

impl AnonSlot {
    /// `None`: this address already has as many as it may.
    fn take(source: &str) -> Option<Self> {
        let mut m = ANON.lock().unwrap_or_else(|e| e.into_inner());
        let n = m.entry(source.to_owned()).or_insert(0);
        if *n >= MAX_ANON_PER_SOURCE {
            return None;
        }
        *n += 1;
        Some(Self(source.to_owned()))
    }
}

impl Drop for AnonSlot {
    fn drop(&mut self) {
        let mut m = ANON.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(n) = m.get_mut(&self.0) {
            *n -= 1;
            if *n == 0 {
                m.remove(&self.0);
            }
        }
    }
}

/// [`handle`] for a connection from `source` (the client's address, used to
/// limit anonymous requests that are kept server-wide).
pub async fn handle_from(socket: WebSocket, st: Shared, source: Option<String>, gate: Option<Arc<crate::gate::Gate>>) {
    let (mut sink, mut stream) = socket.split();
    // Pushes from other connections (bounded: a client too slow for them is cut off)…
    let (tx, mut rx) = mpsc::channel::<ServerFrame>(OUTBOX);
    // …and this connection's own replies, which wait for the client instead.
    let (reply_tx, mut reply_rx) = mpsc::channel::<Out>(REPLIES);
    let kill = Arc::new(Notify::new());
    // Set while a device's inbox is replayed: pushes from other connections
    // wait, so nothing newer overtakes the backlog (a Record before its Open).
    let hold = Arc::new(AtomicBool::new(false));

    let held_flag = hold.clone();
    let mut writer = tokio::spawn(async move {
        let mut ping = tokio::time::interval_at(tokio::time::Instant::now() + PING_EVERY, PING_EVERY);
        let mut held: VecDeque<ServerFrame> = VecDeque::new();
        let mut replayed = 0u64;
        loop {
            let frame = if held_flag.load(Ordering::Acquire) {
                // Only this connection's own frames (the replay) until released.
                tokio::select! {
                    f = reply_rx.recv() => match f {
                        Some(f) => Some(f),
                        None => break,
                    },
                    _ = ping.tick() => None,
                }
            } else if let Some(f) = held.pop_front() {
                if already_replayed(&f, replayed) {
                    continue;
                }
                Some(Out::Frame(f))
            } else {
                // Pushes first: a push queued before a reply (e.g. the roster a
                // request just published) reaches the client before that reply.
                tokio::select! {
                    biased;
                    Some(f) = rx.recv() => {
                        if held_flag.load(Ordering::Acquire) {
                            held.push_back(f);
                            continue;
                        }
                        if already_replayed(&f, replayed) {
                            continue;
                        }
                        Some(Out::Frame(f))
                    }
                    f = reply_rx.recv() => match f {
                        Some(f) => Some(f),
                        None => break,
                    },
                    _ = ping.tick() => None,
                }
            };
            let (msg, len) = match frame {
                Some(Out::Frame(f)) => {
                    let b = f.encode();
                    let len = b.len();
                    (Message::Binary(b.into()), len)
                }
                Some(Out::Release { replayed: r }) => {
                    replayed = r;
                    held_flag.store(false, Ordering::Release);
                    continue;
                }
                None => (Message::Ping(Vec::new().into()), 0),
            };
            // A client that stops reading (a sleeping laptop, a dead network
            // without a FIN) closes the connection instead of stalling it.
            let limit = write_timeout(len);
            if !matches!(tokio::time::timeout(limit, sink.send(msg)).await, Ok(Ok(()))) {
                break;
            }
        }
        let _ = tokio::time::timeout(Duration::from_secs(1), sink.close()).await;
    });

    // Not for this machine or a private network: a reverse proxy there that names
    // no client would put everyone under one limit.
    let mut anon_slot = match source.as_deref().filter(|s| !is_local_source(s)) {
        Some(s) => match AnonSlot::take(s) {
            Some(slot) => Some(slot),
            None => {
                tracing::debug!("too many connections from one address waiting to sign in");
                return;
            }
        },
        None => None,
    };
    let mut c = Conn { st, tx: tx.clone(), kill: kill.clone(), hold, source, auth: Auth::None, queued: Vec::new(), replay: None };
    let mut bucket = Bucket { tokens: RATE_ANON.1, at: Instant::now() };
    let mut rejected = 0u32;
    let mut last_rx = Instant::now();
    let connected = Instant::now();
    loop {
        tokio::select! {
            _ = kill.notified() => break,
            _ = reply_tx.closed() => break,
            _ = tokio::time::sleep_until((connected + ANON_TIMEOUT).into()), if !matches!(c.auth, Auth::Done { .. }) => break,
            _ = tokio::time::sleep_until((last_rx + IDLE_TIMEOUT).into()) => {
                tracing::debug!("connection silent for {}s, closing", IDLE_TIMEOUT.as_secs());
                break;
            }
            msg = stream.next() => {
                let msg = match msg {
                    Some(Ok(m)) => m,
                    Some(Err(e)) => { tracing::debug!("websocket error: {e}"); break }
                    None => break,
                };
                last_rx = Instant::now();
                let bytes = match msg {
                    Message::Binary(b) => b,
                    Message::Close(_) => break,
                    // Pings (answered by axum) and pongs only prove the client is alive.
                    _ => continue,
                };
                // Before decoding: a stranger's message costs us only its bytes.
                if !matches!(c.auth, Auth::Done { .. }) && bytes.len() > MAX_ANON_FRAME {
                    tracing::debug!("oversized message before sign-in, closing");
                    break;
                }
                let frame = match ClientFrame::decode(&bytes) {
                    Ok(f) => f,
                    Err(e) => { tracing::debug!("undecodable frame, closing: {e}"); break }
                };
                let rate = if matches!(c.auth, Auth::Done { .. }) { RATE_AUTHED } else { RATE_ANON };
                let result = if bytes.len() > MAX_FRAME {
                    Err(err("too_large", format!("That's too large to send ({} MB); the server accepts at most {} MB.", bytes.len() / (1024 * 1024), MAX_FRAME / (1024 * 1024))))
                } else if bucket.take(rate) {
                    rejected = 0;
                    blocking(|| c.dispatch(frame.msg))
                } else {
                    rejected += 1;
                    if rejected > MAX_REJECTED {
                        tracing::debug!("client ignores rate limits, closing");
                        break;
                    }
                    Err(err("rate_limited", "Too many requests in a short time. Wait a moment, then try again."))
                };
                drop(bytes);
                if matches!(c.auth, Auth::Done { .. }) {
                    drop(anon_slot.take());
                    if let Some(g) = &gate {
                        g.disarm();
                    }
                }
                // Waiting here (not dropping) applies backpressure to this client
                // only; a kick (revocation, too slow, shutdown) still ends it.
                let delivered = tokio::select! {
                    ok = c.deliver(frame.rid, result, &reply_tx) => ok,
                    _ = kill.notified() => false,
                };
                if !delivered {
                    break;
                }
                // Time spent handling (and replaying) isn't the client's silence.
                last_rx = Instant::now();
            }
        }
    }

    if let Auth::Done { account, endpoint, .. } = c.auth {
        c.st.unregister(&account, &endpoint, &tx);
    }
    drop(c);
    drop(tx);
    drop(reply_tx);
    // The writer flushes what's queued, unless the client stopped reading.
    if tokio::time::timeout(Duration::from_secs(5), &mut writer).await.is_err() {
        writer.abort();
    }
}

impl Conn {
    fn authed(&self) -> Result<(Id, Id, Role), WireError> {
        match self.auth {
            Auth::Done { account, endpoint, role } => Ok((account, endpoint, role)),
            _ => Err(err("unauthorized", "Not signed in to the server yet. Wait until Volery is connected, then try again.")),
        }
    }

    fn client(&self) -> Result<(Id, Id), WireError> {
        match self.authed()? {
            (a, e, Role::Client) => Ok((a, e)),
            _ => Err(err("forbidden", "Only a browser can do this, not a device.")),
        }
    }

    fn queue(&mut self, push: Push) {
        self.queued.push(ServerFrame::Push { push });
    }

    /// Sends what handling a request produced: queued pushes, then the reply
    /// and any replay. False if the connection closed.
    async fn deliver(&mut self, rid: u32, mut result: Reply, out: &mpsc::Sender<Out>) -> bool {
        for f in self.queued.drain(..) {
            if out.send(Out::Frame(f)).await.is_err() {
                return false;
            }
        }
        let reply = |result: Reply| Out::Frame(ServerFrame::Reply { rid, result });
        match self.replay.take() {
            None => out.send(reply(result)).await.is_ok(),
            // Sync: the backlog, then the reply with the last cursor sent.
            Some(r @ Replay::Directs { .. }) => {
                let Some((last, e)) = self.stream_replay(r, out).await else { return false };
                match (e, &mut result) {
                    (Some(e), _) => result = Err(e),
                    (None, Ok(Response::SyncDone { cursor })) => *cursor = last,
                    _ => {}
                }
                out.send(reply(result)).await.is_ok()
            }
            // A device's inbox: the Auth reply first (a long backlog mustn't time
            // out the login), then the backlog as pushes, then the held pushes.
            Some(r @ Replay::Inbox { .. }) => {
                if out.send(reply(result)).await.is_err() {
                    return false;
                }
                let Some((last, e)) = self.stream_replay(r, out).await else { return false };
                if let Some(e) = e {
                    // What wasn't sent is replayed on the next connection.
                    tracing::warn!("inbox replay stopped: {}", e.message);
                }
                out.send(Out::Release { replayed: last }).await.is_ok()
            }
        }
    }

    /// Streams a backlog in batches through `out`, waiting for the client as it
    /// goes. Returns the last cursor sent and the database error that stopped
    /// it, if any, or `None` if the connection closed.
    async fn stream_replay(&self, replay: Replay, out: &mpsc::Sender<Out>) -> Option<(u64, Option<WireError>)> {
        let mut after = match replay {
            Replay::Directs { after, .. } => after,
            Replay::Inbox { .. } => 0,
        };
        loop {
            let batch = blocking(|| match &replay {
                Replay::Directs { account, .. } => self.st.db.client_directs(account, after, REPLAY_BATCH, PAGE_BUDGET),
                Replay::Inbox { account, endpoint } => self.st.db.inbox(account, endpoint, after, REPLAY_BATCH, PAGE_BUDGET),
            });
            let batch = match batch {
                Ok(b) => b,
                Err(e) => return Some((after, Some(internal(e)))),
            };
            if batch.is_empty() {
                return Some((after, None));
            }
            for (cursor, bytes) in batch {
                after = cursor;
                if let Ok(env) = Envelope::from_cbor(&bytes) {
                    out.send(Out::Frame(ServerFrame::Push { push: Push::Deliver { cursor, index: None, env } })).await.ok()?;
                }
            }
        }
    }

    fn dispatch(&mut self, req: Request) -> Reply {
        match req {
            Request::Info => Ok(Response::Info {
                name: self.st.config.name.clone(),
                version: env!("CARGO_PKG_VERSION").into(),
                signup: self.st.config.signup.label().into(),
                has_accounts: self.st.db.has_accounts().map_err(internal)?,
                release_key: self.st.config.release_key.clone(),
                push_key: self.st.vapid.as_ref().map(|v| v.public_key()),
                time: Some(crate::db::now_ms() as u64),
            }),
            Request::RegisterPush { endpoint: url } => {
                let (account, client) = self.client()?;
                if url.len() > 2048 || !push_url_allowed(&url, self.st.config.allow_insecure_push) {
                    return Err(err("invalid", "This browser's notification service isn't supported: it must be a public https:// push service."));
                }
                if self.st.db.add_push_endpoint(&account, &client, &url).map_err(internal)? > 50 {
                    self.st.db.remove_push_endpoint(&account, &url).map_err(internal)?;
                    return Err(err("too_many", "Too many browsers have notifications turned on for this account. Turn them off in browsers you no longer use, then try again."));
                }
                Ok(Response::Ok)
            }
            Request::UnregisterPush { endpoint: url } => {
                let (account, _) = self.client()?;
                self.st.db.remove_push_endpoint(&account, &url).map_err(internal)?;
                Ok(Response::Ok)
            }
            Request::SendPush { endpoint: url, body, urgency, topic } => self.send_push(url, body, urgency, topic),
            Request::GetSettings => {
                let (account, _) = self.client()?;
                Ok(Response::Settings { retention_days: self.st.db.retention_days(&account).map_err(internal)? })
            }
            Request::SetRetention { days } => {
                let (account, endpoint) = self.client()?;
                let (r, _) = self.st.roster(&account).ok_or_else(|| err("not_found", "The server has no record of this account."))?;
                if !r.is_admin(&endpoint) {
                    return Err(err("forbidden", "Only an admin can change how long chat history is kept."));
                }
                self.st.db.set_retention_days(&account, days.min(36_500)).map_err(internal)?;
                Ok(Response::Ok)
            }
            Request::CreateAccount { roster, backup_id, backup, signup_token } => self.create_account(roster, backup_id, backup, signup_token),
            Request::FetchBackup { backup_id } => match self.st.db.backup(&backup_id).map_err(internal)? {
                Some((account, backup)) => Ok(Response::Backup { account, backup }),
                None => Err(err("not_found", "This server has nothing saved for that recovery key. Check that you typed it correctly and that this is the right server.")),
            },
            Request::Enrol { token, endpoint, sig_pk, kem_pk, mac, info_ct } => self.enrol(token, endpoint, sig_pk, kem_pk, mac, info_ct),
            Request::EnrolStatus { token } => self.enrol_status(&token),
            Request::Hello { account, endpoint } => self.hello(account, endpoint),
            Request::Auth { sig } => self.auth(&sig),
            Request::LinkOffer { link_id, endpoint, sig_pk, kem_pk, mac } => {
                if sig::VerifyingKey::from_bytes(&sig_pk).is_err() || volery_crypto::xwing::PublicKey::from_bytes(&kem_pk).is_err() || mac.len() != MAC_LEN {
                    return Err(err("invalid", "The server couldn't accept this browser's keys. Reload the page and try again."));
                }
                // Offers are anonymous and kept server-wide: limit each network too.
                if let Some(src) = &self.source
                    && !self.st.link_offer_allowed(src, LINK_TTL as u64)
                {
                    return Err(err("rate_limited", "too many browsers were linked from this network recently; try again in 15 minutes"));
                }
                if !self.st.db.create_link(&link_id, &endpoint, &sig_pk, &kem_pk, &mac, MAX_LIVE_LINKS, LINK_TTL).map_err(|_| err("conflict", "That link code is already in use. Start linking again to get a new code."))? {
                    return Err(err("rate_limited", "too many browsers are being linked right now; try again in 15 minutes"));
                }
                Ok(Response::Ok)
            }
            Request::LinkPoll { link_id } => match self.st.db.link(&link_id).map_err(internal)? {
                Some(l) if now() - l.created < LINK_TTL => Ok(Response::LinkResult { account: l.account, wrapped_keyring: l.wrapped }),
                _ => Err(err("not_found", "This link code has expired or isn't valid. Start linking again to get a new code.")),
            },
            Request::Send { env } => self.send(env),
            Request::Ack { cursor } => {
                let (account, endpoint, _) = self.authed()?;
                self.st.db.ack(&account, &endpoint, cursor).map_err(internal)?;
                Ok(Response::Ok)
            }
            Request::Sync { after } => self.sync(after),
            Request::ListSessions { before, limit } => self.list_sessions(before, limit),
            Request::GetRecords { session, before, limit } => self.get_records(session, before, limit),
            Request::GetSlots => {
                let (account, _) = self.client()?;
                Ok(Response::Slots { slots: self.st.db.slots(&account).map_err(internal)?.iter().filter_map(|b| Envelope::from_cbor(b).ok()).collect() })
            }
            Request::DeleteSession { session } => {
                let (account, endpoint) = self.client()?;
                let (r, _) = self.st.roster(&account).ok_or_else(|| err("not_found", "The server has no record of this account."))?;
                if !r.is_admin(&endpoint) {
                    return Err(err("forbidden", "Only an admin can delete chat history."));
                }
                self.st.db.delete_session(&account, &session).map_err(internal)?;
                self.st.recount(&account);
                Ok(Response::Ok)
            }
            Request::GetRoster => {
                let (account, _, _) = self.authed()?;
                Ok(Response::Roster { chain: self.st.db.rosters(&account).map_err(internal)? })
            }
            Request::PublishRoster { roster } => {
                let (account, _) = self.client()?;
                self.publish_roster(account, roster)
            }
            Request::GetRosterFor { account } => {
                if self.st.roster(&account).is_none() {
                    return Err(err("not_found", "This server has no such account. Check that you're using the right server."));
                }
                Ok(Response::Roster { chain: self.st.db.rosters(&account).map_err(internal)? })
            }
            Request::PublishRosterFor { account, roster } => self.publish_roster(account, roster),
            Request::CreateEnrolToken => {
                let (account, _) = self.client()?;
                let raw: [u8; 16] = volery_crypto::rng::random_array().map_err(internal)?;
                let token = hex::encode(raw);
                let expires = now() + ENROL_TTL;
                self.st.db.create_enrolment(&token, &account, expires).map_err(internal)?;
                Ok(Response::EnrolToken { token, expires_at: expires as u64 })
            }
            Request::LinkGet { link_id } => {
                self.client()?;
                match self.st.db.link(&link_id).map_err(internal)? {
                    Some(l) if l.account.is_none() && now() - l.created < LINK_TTL => {
                        Ok(Response::LinkOffer { endpoint: l.endpoint, sig_pk: l.sig_pk, kem_pk: l.kem_pk, mac: l.mac })
                    }
                    _ => Err(err("not_found", "This link code has expired or isn't valid. Start linking again to get a new code.")),
                }
            }
            Request::LinkComplete { link_id, wrapped_keyring } => {
                let (account, _) = self.client()?;
                let l = self.st.db.link(&link_id).map_err(internal)?.ok_or_else(|| err("not_found", "This link code has expired or isn't valid. Start linking again to get a new code."))?;
                let (r, _) = self.st.roster(&account).ok_or_else(|| err("not_found", "The server has no record of this account."))?;
                // The roster entry must be the very keys the new browser offered.
                match r.entry(&l.endpoint) {
                    Some(e) if e.role == Role::Client && e.sig_pk == l.sig_pk && e.kem_pk == l.kem_pk => {}
                    _ => return Err(err("invalid", "The new browser hasn't been added to the account yet. Approve it again.")),
                }
                if wrapped_keyring.len() > 64 * 1024 || !self.st.db.complete_link(&link_id, &account, &wrapped_keyring, now() - LINK_TTL).map_err(internal)? {
                    return Err(err("not_found", "This link code has expired or was already used. Start linking again to get a new code."));
                }
                Ok(Response::Ok)
            }
            Request::UpdateBackup { backup_id, backup, replaces } => {
                let (account, endpoint) = self.client()?;
                let (r, _) = self.st.roster(&account).ok_or_else(|| err("not_found", "The server has no record of this account."))?;
                if !r.is_admin(&endpoint) {
                    return Err(err("forbidden", "Only an admin can update the recovery backup."));
                }
                if backup.len() > 64 * 1024 {
                    return Err(err("invalid", "The recovery backup sent to the server isn't valid."));
                }
                // The id comes from the recovery kit: it changes only when the kit is replaced.
                if !self.st.db.update_backup(&account, &backup_id, &backup, replaces.as_deref()).map_err(internal)? {
                    return Err(err("invalid", "This backup doesn't match this account's recovery key."));
                }
                Ok(Response::Ok)
            }
            Request::Presence => {
                let (account, _, _) = self.authed()?;
                Ok(Response::Presence { online: self.st.online_in(&account) })
            }
        }
    }

    fn create_account(&mut self, roster: SignedRoster, backup_id: Vec<u8>, backup: Vec<u8>, token: Option<String>) -> Reply {
        let closed = || err("signup_closed", "This server isn't accepting new accounts.");
        match &self.st.config.signup {
            Signup::Open => {}
            Signup::First => {
                if self.st.db.has_accounts().map_err(internal)? {
                    return Err(closed());
                }
            }
            Signup::Token(t) => {
                // Guesses are limited server-wide, not per connection.
                if !self.st.signup_attempt_allowed() {
                    return Err(err("rate_limited", "Too many sign-up attempts. Try again in a minute."));
                }
                if !token.as_deref().is_some_and(|g| crate::ct_eq(g.as_bytes(), t.as_bytes())) {
                    self.st.signup_failed();
                    return Err(closed());
                }
            }
        }
        if backup_id.len() != 32 || backup.len() > 64 * 1024 {
            return Err(err("invalid", "The recovery backup sent to the server isn't valid."));
        }
        let r = roster.verify_genesis(None).map_err(|e| {
            tracing::warn!("new account refused: {e}");
            err("invalid", "The new account's keys didn't pass verification, so it wasn't created.")
        })?;
        if r.live(Role::Client).count() != 1 || r.live(Role::Device).count() != 0 {
            return Err(err("invalid", "A new account must start with exactly one browser and its recovery key."));
        }
        // `first`: checked again inside the insert's transaction, so two racing sign-ups can't both win.
        let first_only = self.st.config.signup == Signup::First;
        if !self.st.db.create_account(&r.account, &roster, &backup_id, &backup, first_only).map_err(|_| err("conflict", "This account already exists."))? {
            return Err(closed());
        }
        tracing::info!(account = %hex::encode(r.account), "account created");
        self.st.set_roster(r.account, r, roster);
        Ok(Response::Ok)
    }

    fn enrol(&mut self, token: String, endpoint: Id, sig_pk: Vec<u8>, kem_pk: Vec<u8>, mac: Vec<u8>, info_ct: Vec<u8>) -> Reply {
        let e = self.st.db.enrolment(&token).map_err(internal)?.ok_or_else(|| err("not_found", "This join code has expired or isn't valid. In the web app, open Devices -> Add device to get a new one."))?;
        if e.expires < now() {
            return Err(err("not_found", "This join code has expired or isn't valid. In the web app, open Devices -> Add device to get a new one."));
        }
        if e.endpoint.is_some_and(|id| id != endpoint) {
            return Err(err("conflict", "This join code was already used by another device. In the web app, open Devices -> Add device to get a new one."));
        }
        if sig::VerifyingKey::from_bytes(&sig_pk).is_err() || volery_crypto::xwing::PublicKey::from_bytes(&kem_pk).is_err() || mac.len() != MAC_LEN || info_ct.len() > 4096 {
            return Err(err("invalid", "The server couldn't accept this device's keys. Update voleryd and try again."));
        }
        self.st.db.fill_enrolment(&token, &endpoint, &sig_pk, &kem_pk, &mac, &info_ct).map_err(internal)?;
        self.st.push_clients(&e.account, Push::EnrolPending { token, endpoint, sig_pk, kem_pk, mac, info_ct }, None);
        Ok(Response::Ok)
    }

    fn enrol_status(&self, token: &str) -> Reply {
        let e = self.st.db.enrolment(token).map_err(internal)?.ok_or_else(|| err("not_found", "This join code isn't valid. In the web app, open Devices -> Add device to get a new one."))?;
        let approved = match (e.endpoint, self.st.roster(&e.account)) {
            (Some(ep), Some((r, _))) => r.entry(&ep).is_some_and(|x| x.role == Role::Device && x.sig_pk == e.sig_pk),
            _ => false,
        };
        if approved {
            Ok(Response::EnrolStatus { account: Some(e.account), roster: Some(self.st.db.rosters(&e.account).map_err(internal)?) })
        } else if e.expires < now() {
            Err(err("not_found", "This join code expired before it was approved. In the web app, open Devices -> Add device to get a new one."))
        } else {
            Ok(Response::EnrolStatus { account: Some(e.account), roster: None })
        }
    }

    fn hello(&mut self, account: Id, endpoint: Id) -> Reply {
        // A connection is one endpoint for its whole life: re-authenticating would
        // leave the first registration behind.
        if matches!(self.auth, Auth::Done { .. }) {
            return Err(err("conflict", "This connection is already signed in."));
        }
        let (r, _) = self.st.roster(&account).ok_or_else(|| err("unauthorized", "unknown account"))?;
        r.entry(&endpoint).ok_or_else(|| err("unauthorized", "This browser or device isn't part of the account (unknown or revoked)."))?;
        let nonce = volery_crypto::rng::random_array::<32>().map_err(internal)?.to_vec();
        self.auth = Auth::Challenged { account, endpoint, nonce: nonce.clone() };
        Ok(Response::Challenge { nonce, server_id: self.st.server_id })
    }

    fn auth(&mut self, signature: &[u8]) -> Reply {
        let Auth::Challenged { account, endpoint, ref nonce } = self.auth else {
            return Err(err("unauthorized", "Sign-in to the server was interrupted. Reconnect and try again."));
        };
        let (r, _) = self.st.roster(&account).ok_or_else(|| err("unauthorized", "unknown account"))?;
        let entry = r.entry(&endpoint).ok_or_else(|| err("unauthorized", "This browser or device isn't part of the account (unknown or revoked)."))?;
        let vk = sig::VerifyingKey::from_bytes(&entry.sig_pk).map_err(internal)?;
        let s = sig::Signature::from_bytes(signature).map_err(|_| err("unauthorized", "Sign-in to the server failed: this browser or device couldn't prove its identity."))?;
        vk.verify("ws-auth", &auth_message(&self.st.server_id, nonce, &account, &endpoint), &s)
            .map_err(|_| err("unauthorized", "Sign-in to the server failed: this browser or device couldn't prove its identity."))?;
        let role = entry.role;
        self.auth = Auth::Done { account, endpoint, role };
        // A device's pushes wait behind its inbox replay (set before it can get any).
        self.hold.store(role == Role::Device, Ordering::Release);
        if !self.st.register(endpoint, Online { account, role, tx: self.tx.clone(), kill: self.kill.clone() }) {
            self.auth = Auth::None;
            self.hold.store(false, Ordering::Release);
            return Err(err("too_many_connections", "Too many Volery tabs or connections are open from this browser or device. Close some, then try again."));
        }
        // Removed while this sign-in was under way: the kick for that came before we were listed.
        if self.st.roster(&account).is_none_or(|(now, _)| now.entry(&endpoint).is_none()) {
            self.st.unregister(&account, &endpoint, &self.tx);
            self.auth = Auth::None;
            self.hold.store(false, Ordering::Release);
            return Err(err("unauthorized", "This browser or device isn't part of the account (unknown or revoked)."));
        }
        tracing::debug!(endpoint = %hex::encode(endpoint), ?role, "authenticated");

        // Devices get their queued envelopes immediately; clients ask with Sync.
        if role == Role::Device {
            // Latest policy addressed to this device, then queued envelopes.
            // Browsers' push subscriptions (slot `push`, wrapped to devices) come too.
            let mut slots = self.st.db.slot_from_any(&account, &format!("policy:{}", hex::encode(endpoint))).map_err(internal)?;
            slots.extend(self.st.db.slot_from_any(&account, "push").map_err(internal)?);
            for bytes in slots {
                if let Ok(env) = Envelope::from_cbor(&bytes)
                    && env.header.to.endpoints.contains(&endpoint)
                {
                    self.queue(Push::Deliver { cursor: 0, index: None, env });
                }
            }
            self.replay = Some(Replay::Inbox { account, endpoint });
        } else {
            for (token, e) in self.st.db.pending_enrolments(&account).map_err(internal)? {
                if let Some(ep) = e.endpoint
                    && r.entry(&ep).is_none()
                {
                    self.queue(Push::EnrolPending { token, endpoint: ep, sig_pk: e.sig_pk, kem_pk: e.kem_pk, mac: e.mac, info_ct: e.info_ct });
                }
            }
        }
        Ok(Response::Ok)
    }

    fn send(&mut self, env: Envelope) -> Reply {
        let (account, endpoint, role) = self.authed()?;
        let h = &env.header;
        if h.account != account || h.from != endpoint {
            return Err(err("forbidden", "This message names a different sender or account, so the server refused it."));
        }
        let (r, _) = self.st.roster(&account).ok_or_else(|| err("unauthorized", "The server has no record of this account."))?;
        // The server checks signatures too, so it never stores or forwards forgeries.
        let vk = r.verifying_key(&endpoint).map_err(|_| err("unauthorized", "This browser or device was removed from the account (revoked)."))?;
        volery_protocol::verify(&env, &vk).map_err(|_| err("invalid", "This message didn't pass the server's signature check, so it was refused."))?;
        if h.to.endpoints.iter().any(|e| r.entry(e).is_none()) {
            return Err(err("invalid", "This message is addressed to a browser or device that isn't part of the account."));
        }
        if h.kind.in_session_log() != h.session.is_some() && h.kind != Kind::Live {
            return Err(err("invalid", "This message is malformed (it doesn't say which chat it belongs to correctly), so the server refused it."));
        }
        if matches!(h.kind, Kind::Live) && h.session.is_none() {
            return Err(err("invalid", "This live update doesn't say which chat it belongs to, so the server refused it."));
        }
        if (h.kind == Kind::Slot) != h.slot.is_some() {
            return Err(err("invalid", "This status update is malformed, so the server refused it."));
        }
        if h.slot.as_deref().is_some_and(|n| !slot_name_ok(n)) {
            return Err(err("invalid", "This status update has a name the server doesn't know, so it refused it."));
        }
        if h.slot.as_deref().is_some_and(|n| n.starts_with("policy:")) && role != Role::Client {
            return Err(err("forbidden", "Only a browser can change a device's settings."));
        }
        if matches!(h.kind, Kind::Rpc) && role != Role::Client {
            return Err(err("forbidden", "Only a browser can send requests to a device."));
        }
        let bytes = env.to_cbor();
        if bytes.len() > MAX_FRAME {
            return Err(err("too_large", "This message is too large for the server."));
        }
        // Who may write into an existing session: the account's clients, the session's
        // device, and the endpoint that opened it (an orchestrating device). Checked
        // before any quota is reserved.
        if matches!(h.kind, Kind::Record | Kind::Rekey) {
            let session = h.session.expect("checked");
            if let Some((acc, device, _)) = self.st.db.session_owner(&session).map_err(internal)? {
                if acc != account {
                    return Err(err("forbidden", "This chat belongs to another account."));
                }
                if role == Role::Device && device != Some(endpoint) {
                    // Sessions stored before openers were recorded have none: allowed, as before.
                    let opener = self.st.db.session_opener(&session).map_err(internal)?;
                    if opener.is_some_and(|o| o != endpoint) {
                        return Err(err("forbidden", "You don't have access to this chat."));
                    }
                }
            }
        }
        if h.kind == Kind::Slot && bytes.len() > MAX_SLOT_BYTES {
            return Err(err("too_large", "That status is too large for the server to keep."));
        }
        // Quota: replacing a slot only costs the difference from its old copy.
        let slot_name = h.slot.as_deref().unwrap_or_default();
        let existing_slot = if h.kind == Kind::Slot { self.st.db.slot_len(&account, &endpoint, slot_name).map_err(internal)? } else { None };
        if h.kind == Kind::Slot && existing_slot.is_none() && (slot_name.len() > 128 || self.st.db.slot_count(&account, &endpoint).map_err(internal)? >= MAX_SLOTS_PER_SENDER) {
            return Err(err("invalid", "This browser or device keeps too many kinds of status on the server."));
        }
        let old_slot = existing_slot.unwrap_or(0);
        let reserved = (bytes.len() as u64).saturating_sub(old_slot);
        if h.kind.stored() && !self.st.reserve(&account, reserved) {
            return Err(err("quota", "This account's storage on the server is full. Delete old chats to make room."));
        }
        let recipients: Vec<Id> = h.to.endpoints.iter().copied().filter(|e| e != &endpoint).collect();
        let stored = match h.kind {
            Kind::Open | Kind::Record | Kind::Rekey => {
                let kind = match h.kind {
                    Kind::Open => "open",
                    Kind::Record => "record",
                    _ => "rekey",
                };
                let session = h.session.expect("checked");
                let device = if h.kind == Kind::Open { h.to.endpoints.first().copied() } else { None };
                self.st.db.append_session(&account, &h.id, &session, &endpoint, kind, device, &recipients, &bytes).map(|(c, i)| (c, Some(i)))
            }
            Kind::Direct => self.st.db.append_direct(&account, &h.id, h.to.clients, &recipients, &bytes).map(|c| (c, None)),
            Kind::Slot => self.st.db.put_slot(&account, &endpoint, slot_name, &bytes).map(|()| (0, None)).map_err(StoreError::Db),
            Kind::Live | Kind::Rpc | Kind::RpcReply => Ok((0, None)),
        };
        let (cursor, index) = match stored {
            Ok(v) => v,
            Err(e) => {
                if h.kind.stored() {
                    self.st.release(&account, reserved);
                }
                return Err(match e {
                    StoreError::Duplicate => err("duplicate", "This message was already sent."),
                    StoreError::NoSession => err("not_found", "The server has no record of this chat."),
                    StoreError::SessionExists => err("conflict", "This chat already exists."),
                    StoreError::Db(e) => internal(e),
                });
            }
        };
        if h.kind == Kind::Slot {
            // A smaller copy frees the difference.
            self.st.release(&account, old_slot.saturating_sub(bytes.len() as u64));
        }
        let push = Push::Deliver { cursor, index, env: env.clone() };
        for e in &recipients {
            self.st.push_to(&account, e, push.clone());
        }
        if h.to.clients {
            for c in r.live(Role::Client) {
                if !recipients.contains(&c.id) {
                    self.st.push_to_except(&account, &c.id, push.clone(), &self.tx);
                }
            }
        }
        Ok(Response::Sent { cursor: index.unwrap_or(cursor) })
    }

    /// Relays a device's encrypted notification to a browser's push service.
    fn send_push(&mut self, url: String, body: Vec<u8>, urgency: String, topic: Option<String>) -> Reply {
        let (account, device, role) = self.authed()?;
        if role != Role::Device {
            return Err(err("forbidden", "Only a device can send notifications."));
        }
        let vapid_ok = self.st.vapid.is_some();
        // Only to endpoints a current browser of this account registered: no open relay.
        let client = self.st.db.push_endpoint_client(&account, &url).map_err(internal)?.ok_or_else(|| err("not_found", "That browser hasn't turned on notifications."))?;
        let (r, _) = self.st.roster(&account).ok_or_else(|| err("unauthorized", "The server has no record of this account."))?;
        if r.entry(&client).is_none() || !vapid_ok {
            return Err(err("not_found", "That browser's notifications are no longer available."));
        }
        if body.len() > 4096 || !self.st.push_allowed(&account, &device) {
            return Err(err("rate_limited", "Too many notifications, or one that's too large. Try again later."));
        }
        let urgency = if ["very-low", "low", "normal", "high"].contains(&urgency.as_str()) { urgency } else { "normal".into() };
        let topic = topic.filter(|t| t.len() <= 32 && t.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'));
        let st = self.st.clone();
        tokio::spawn(async move {
            let Some(v) = st.vapid.as_ref() else { return };
            let exp = crate::db::now() as u64 + 12 * 3600;
            let Ok(auth) = v.authorization(&url, &st.config.push_contact, exp) else { return };
            let mut headers = vec![("Authorization", auth.as_str()), ("TTL", "86400"), ("Content-Encoding", "aes128gcm"), ("Content-Type", "application/octet-stream"), ("Urgency", urgency.as_str())];
            if let Some(t) = &topic {
                headers.push(("Topic", t.as_str()));
            }
            let req = volery_net::http::Req { method: "POST", url: &url, headers: &headers, body: &body };
            // Push services answer with a status and a short body; never read more,
            // and never connect to private addresses (the URL came from a client).
            let opts = volery_net::http::Options { max_body: 16 * 1024, public_only: !st.config.allow_insecure_push };
            match volery_net::http::request_with(&req, std::time::Duration::from_secs(30), opts).await {
                Ok(r) if r.status == 404 || r.status == 410 => {
                    // The browser unsubscribed or the subscription expired.
                    let _ = st.db.remove_push_endpoint(&account, &url);
                }
                Ok(r) if r.status >= 300 => tracing::warn!(status = r.status, "push service refused a notification"),
                Ok(_) => {}
                Err(e) => tracing::warn!("push delivery failed: {e}"),
            }
        });
        Ok(Response::Ok)
    }

    /// Stored directs for clients after `after`, streamed before the reply
    /// (whose cursor is then the last one sent).
    fn sync(&mut self, after: u64) -> Reply {
        let (account, _) = self.client()?;
        self.replay = Some(Replay::Directs { account, after });
        Ok(Response::SyncDone { cursor: after })
    }

    fn list_sessions(&self, before: Option<u64>, limit: u32) -> Reply {
        let (account, _) = self.client()?;
        let (rows, more) = self.st.db.list_sessions(&account, before, limit.clamp(1, 500), PAGE_BUDGET).map_err(internal)?;
        let sessions = rows
            .into_iter()
            .filter_map(|r| {
                Some(SessionMeta { session: r.id, device: r.device, created: r.created, updated: r.updated, count: r.count, open: Envelope::from_cbor(&r.open).ok()? })
            })
            .collect();
        Ok(Response::Sessions { sessions, more: Some(more) })
    }

    fn get_records(&self, session: Id, before: Option<u64>, limit: u32) -> Reply {
        let (account, endpoint, role) = self.authed()?;
        let (acc, device, count) = self.st.db.session_owner(&session).map_err(internal)?.ok_or_else(|| err("not_found", "The server has no record of this chat."))?;
        if acc != account || (role == Role::Device && device != Some(endpoint)) {
            return Err(err("forbidden", "You don't have access to this chat."));
        }
        let (page, keys) = self.st.db.records(&session, before, limit.clamp(1, 1000), PAGE_BUDGET).map_err(internal)?;
        Ok(Response::Records {
            records: page.into_iter().filter_map(|(i, b)| Some((i, Envelope::from_cbor(&b).ok()?))).collect(),
            keys: keys.into_iter().filter_map(|b| Envelope::from_cbor(&b).ok()).collect(),
            count,
        })
    }

    fn publish_roster(&mut self, account: Id, signed: SignedRoster) -> Reply {
        let (prev, prev_signed) = self.st.roster(&account).ok_or_else(|| err("not_found", "The server has no record of this account."))?;
        let next = signed.verify_successor(&prev_signed, &prev).map_err(|e| {
            tracing::warn!("update to the list of devices and browsers refused: {e}");
            err("invalid", "This change to your list of devices and browsers didn't pass verification, so the server refused it.")
        })?;
        self.st.db.append_roster(&account, next.version, &signed).map_err(|_| err("conflict", "Someone else changed the list of devices and browsers at the same time. Try again."))?;
        let revoked: Vec<Id> = next.entries.iter().filter(|e| e.revoked).map(|e| e.id).collect();
        self.st.set_roster(account, next, signed.clone());
        self.st.push_all(&account, Push::Roster { roster: signed });
        for id in revoked {
            self.st.kick(&account, &id);
            match self.st.db.delete_slots_of(&account, &id) {
                Ok(0) => {}
                Ok(_) => self.st.recount(&account),
                Err(e) => tracing::warn!("couldn't delete a removed endpoint's status: {e}"),
            }
        }
        Ok(Response::Ok)
    }
}

#[cfg(test)]
mod tests {
    use super::push_url_allowed;

    #[test]
    fn push_urls() {
        for ok in [
            "https://fcm.googleapis.com/fcm/send/abc",
            "https://updates.push.services.mozilla.com/wpush/v2/x",
            "https://web.push.apple.com/QK",
            "https://wns2-par02p.notify.windows.com:443/w/?token=x",
        ] {
            assert!(push_url_allowed(ok, false), "{ok}");
        }
        for bad in [
            "http://fcm.googleapis.com/x",
            "https://10.0.0.5:8443/x",
            "https://127.0.0.1/x",
            "https://[::1]/x",
            "https://localhost/x",
            "https://printer.local/x",
            "https://intranet/x",
            "https://push.example.com:8443/x",
            "https://user@push.example.com/x",
            "https://0x7f.1/x",
            "ftp://push.example.com/x",
        ] {
            assert!(!push_url_allowed(bad, false), "{bad}");
        }
        assert!(push_url_allowed("http://127.0.0.1:9000/push", true));
    }
}
