//! Shared server state: storage, verified roster cache, who is online (indexed
//! by account), and per-account storage use.

use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex, MutexGuard},
};

use tokio::sync::{Notify, mpsc};
use volery_protocol::{
    Id,
    roster::{Role, Roster, SignedRoster},
    wire::{Push, ServerFrame},
};

use crate::db::Db;

/// Frames queued for one connection before it counts as too slow. A client
/// that falls this far behind is disconnected; it catches up from storage
/// when it reconnects (live events are best-effort by design).
pub const OUTBOX: usize = 2048;
/// Anonymous link offers one client address may make per link lifetime.
pub const LINK_OFFERS_PER_SOURCE: u32 = 30;
/// Simultaneous connections per endpoint (browser tabs, reconnect overlap).
pub const MAX_CONNECTIONS_PER_ENDPOINT: usize = 16;

/// Sign-up policy for creating accounts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Signup {
    /// Only while no account exists (default for self-hosting).
    First,
    /// Anyone.
    Open,
    /// Anyone with this token.
    Token(String),
}

impl Signup {
    pub fn label(&self) -> &'static str {
        match self {
            Signup::First => "first",
            Signup::Open => "open",
            Signup::Token(_) => "token",
        }
    }
}

pub struct Config {
    pub name: String,
    pub signup: Signup,
    /// Stored bytes allowed per account; 0 = unlimited (self-hosting default).
    pub quota_bytes: u64,
    /// Release signing public key (hex), advertised so join codes can pin it.
    pub release_key: Option<String>,
    /// VAPID `sub` claim: how push services can reach the operator.
    pub push_contact: String,
    /// Tests only: allow `http://` push endpoints (real ones are always https).
    pub allow_insecure_push: bool,
    /// Bearer token for `/metrics`; none = metrics off.
    pub metrics_token: Option<String>,
}

impl Config {
    /// Unlimited storage: the self-hosting default.
    pub fn new(name: impl Into<String>, signup: Signup) -> Self {
        Self { name: name.into(), signup, quota_bytes: 0, release_key: None, push_contact: "mailto:push@volery.invalid".into(), allow_insecure_push: false, metrics_token: None }
    }
}

pub type Outbox = mpsc::Sender<ServerFrame>;

/// An online endpoint's connection.
pub struct Online {
    pub account: Id,
    pub role: Role,
    pub tx: Outbox,
    pub kill: Arc<Notify>,
}

impl Online {
    /// Queues a push; a connection that can't keep up is disconnected.
    fn push(&self, push: Push) {
        if let Err(mpsc::error::TrySendError::Full(_)) = self.tx.try_send(ServerFrame::Push { push }) {
            tracing::warn!("client too slow, disconnecting it");
            self.kill.notify_one();
        }
    }
}

/// An endpoint of one account. Ids are chosen by clients, so another account
/// can name the same one: nothing is looked up by endpoint id alone.
type Key = (Id, Id);

#[derive(Default)]
struct OnlineIndex {
    /// (Account, endpoint) → its live connections (a browser may have several tabs).
    by_endpoint: HashMap<Key, Vec<Online>>,
    /// Account → its online endpoints, so pushes never scan other accounts.
    by_account: HashMap<Id, HashSet<Id>>,
}

pub struct AppState {
    pub db: Db,
    pub config: Config,
    pub server_id: Id,
    rosters: Mutex<HashMap<Id, (Roster, SignedRoster)>>,
    online: Mutex<OnlineIndex>,
    /// Stored bytes per account (loaded lazily from the database).
    usage: Mutex<HashMap<Id, u64>>,
    /// Signs Web Push requests (RFC 8292); `None` if the key couldn't be loaded.
    pub vapid: Option<volery_push::Vapid>,
    /// Pushes per device in the current minute.
    push_rate: Mutex<HashMap<Key, (u64, u32)>>,
    /// Link offers per source address in the current window: (window, count).
    link_offers: Mutex<HashMap<String, (u64, u32)>>,
    /// Token bucket for failed sign-ups: (tokens, last update).
    signup_failures: Mutex<(f64, std::time::Instant)>,
}

pub type Shared = Arc<AppState>;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl AppState {
    pub fn new(db: Db, config: Config) -> anyhow_like::Result<Shared> {
        let server_id = db.server_id()?;
        let vapid = db
            .secret("vapid", || volery_push::Vapid::generate().unwrap_or_default())
            .ok()
            .and_then(|k| volery_push::Vapid::from_pkcs8(&k).map_err(|e| tracing::error!("VAPID key unusable, push disabled: {e}")).ok());
        let s = Arc::new(Self { db, config, server_id, rosters: Mutex::default(), online: Mutex::default(), usage: Mutex::default(), vapid, push_rate: Mutex::default(), link_offers: Mutex::default(), signup_failures: Mutex::new((20.0, std::time::Instant::now())) });
        // Re-verify every stored chain at startup: a tampered database is refused, not trusted.
        for account in s.db.accounts()? {
            let chain = s.db.rosters(&account)?;
            match SignedRoster::verify_chain(&chain, None) {
                Ok(r) => {
                    let last = chain.last().cloned().expect("non-empty chain verified");
                    lock(&s.rosters).insert(account, (r, last));
                }
                Err(e) => tracing::error!(account = %hex::encode(account), "stored roster chain failed verification, account disabled: {e}"),
            }
        }
        Ok(s)
    }

    pub fn roster(&self, account: &Id) -> Option<(Roster, SignedRoster)> {
        lock(&self.rosters).get(account).cloned()
    }

    pub fn set_roster(&self, account: Id, roster: Roster, signed: SignedRoster) {
        lock(&self.rosters).insert(account, (roster, signed));
    }

    // ---- quota ---------------------------------------------------------------

    /// Reserves `bytes` of the account's quota; false if it would go over.
    pub fn reserve(&self, account: &Id, bytes: u64) -> bool {
        let quota = self.config.quota_bytes;
        if quota == 0 {
            return true;
        }
        let mut u = lock(&self.usage);
        let used = match u.get(account) {
            Some(v) => *v,
            None => self.db.account_bytes(account).unwrap_or(0),
        };
        if used + bytes > quota {
            u.insert(*account, used);
            return false;
        }
        u.insert(*account, used + bytes);
        true
    }

    /// Gives back `bytes` reserved with [`reserve`](Self::reserve) (a store that
    /// failed, or the old copy of a replaced slot).
    pub fn release(&self, account: &Id, bytes: u64) {
        if self.config.quota_bytes == 0 {
            return;
        }
        if let Some(v) = lock(&self.usage).get_mut(account) {
            *v = v.saturating_sub(bytes);
        }
    }

    /// Failed sign-up attempts are limited server-wide (1 per second, burst 20),
    /// so sign-up tokens can't be guessed by opening many connections. True if
    /// another attempt may be checked now.
    pub fn signup_attempt_allowed(&self) -> bool {
        self.signup_bucket(false)
    }

    /// Records a failed sign-up attempt.
    pub fn signup_failed(&self) {
        self.signup_bucket(true);
    }

    fn signup_bucket(&self, take: bool) -> bool {
        let mut b = lock(&self.signup_failures);
        let now = std::time::Instant::now();
        let tokens = (b.0 + now.duration_since(b.1).as_secs_f64()).min(20.0);
        *b = (if take { (tokens - 1.0).max(0.0) } else { tokens }, now);
        tokens >= 1.0
    }

    /// Allows a device another push this minute (30 per minute).
    pub fn push_allowed(&self, account: &Id, device: &Id) -> bool {
        let minute = crate::db::now_ms() as u64 / 60_000;
        let mut m = lock(&self.push_rate);
        let e = m.entry((*account, *device)).or_insert((minute, 0));
        if e.0 != minute {
            *e = (minute, 0);
        }
        e.1 += 1;
        e.1 <= 30
    }

    /// Allows another anonymous link offer from `source` (a client address):
    /// [`LINK_OFFERS_PER_SOURCE`] per window of `window_secs`.
    pub fn link_offer_allowed(&self, source: &str, window_secs: u64) -> bool {
        let window = crate::db::now() as u64 / window_secs.max(1);
        let mut m = lock(&self.link_offers);
        if m.len() > 100_000 {
            m.retain(|_, (w, _)| *w == window);
        }
        let e = m.entry(source.to_owned()).or_insert((window, 0));
        if e.0 != window {
            *e = (window, 0);
        }
        if e.1 >= LINK_OFFERS_PER_SOURCE {
            return false;
        }
        e.1 += 1;
        true
    }

    /// Deletes sessions past their account's retention. Returns how many.
    pub fn sweep_retention(&self) -> usize {
        self.sweep_retention_at(crate::db::now_ms() as u64)
    }

    /// [`sweep_retention`](Self::sweep_retention) as if it were `now_ms`.
    pub fn sweep_retention_at(&self, now_ms: u64) -> usize {
        if let Err(e) = self.db.delete_old_enrolments() {
            tracing::warn!("couldn't delete old install codes: {e}");
        }
        let Ok(expired) = self.db.expired_sessions(now_ms) else { return 0 };
        for (account, session) in &expired {
            if let Err(e) = self.db.delete_session(account, session) {
                tracing::error!("retention sweep: {e}");
            }
            self.recount(account);
        }
        expired.len()
    }

    /// Forget cached usage (after deletions); it's recounted on next use.
    pub fn recount(&self, account: &Id) {
        lock(&self.usage).remove(account);
    }

    // ---- online endpoints ----------------------------------------------------------

    /// Registers a connection; false if the endpoint has too many already.
    pub fn register(&self, endpoint: Id, online: Online) -> bool {
        let account = online.account;
        let first = {
            let mut m = lock(&self.online);
            let v = m.by_endpoint.entry((account, endpoint)).or_default();
            if v.len() >= MAX_CONNECTIONS_PER_ENDPOINT {
                return false;
            }
            v.push(online);
            let first = v.len() == 1;
            m.by_account.entry(account).or_default().insert(endpoint);
            first
        };
        if first {
            self.push_clients(&account, Push::Presence { endpoint, online: true }, Some(endpoint));
        }
        true
    }

    /// Removes the connection `tx` of `endpoint`.
    pub fn unregister(&self, account: &Id, endpoint: &Id, tx: &Outbox) {
        let gone = {
            let mut m = lock(&self.online);
            let key = (*account, *endpoint);
            let Some(v) = m.by_endpoint.get_mut(&key) else { return };
            v.retain(|o| !o.tx.same_channel(tx));
            if v.is_empty() {
                m.by_endpoint.remove(&key);
                if let Some(set) = m.by_account.get_mut(account) {
                    set.remove(endpoint);
                    if set.is_empty() {
                        m.by_account.remove(account);
                    }
                }
                Some(*account)
            } else {
                None
            }
        };
        if let Some(a) = gone {
            self.push_clients(&a, Push::Presence { endpoint: *endpoint, online: false }, None);
        }
    }

    /// Disconnects every connection of `endpoint` (after revocation).
    pub fn kick(&self, account: &Id, endpoint: &Id) {
        let m = lock(&self.online);
        if let Some(v) = m.by_endpoint.get(&(*account, *endpoint)) {
            for o in v {
                o.kill.notify_one();
            }
        }
    }

    /// Closes every authenticated connection (server shutdown).
    pub fn kick_all(&self) {
        for o in lock(&self.online).by_endpoint.values().flatten() {
            o.kill.notify_one();
        }
    }

    /// Disconnects accounts that were deleted from the database (by `delete-account`,
    /// run while this server was up) and forgets what it cached for them.
    pub fn drop_deleted_accounts(&self) -> usize {
        let Ok(existing) = self.db.accounts() else { return 0 };
        let gone: Vec<Id> = lock(&self.online).by_account.keys().filter(|a| !existing.contains(a)).copied().collect();
        for account in &gone {
            tracing::info!(account = %hex::encode(account), "account deleted: closing its connections");
            for o in lock(&self.online).by_endpoint.iter().filter(|(k, _)| k.0 == *account).flat_map(|(_, v)| v) {
                o.kill.notify_one();
            }
            lock(&self.rosters).remove(account);
            lock(&self.usage).remove(account);
        }
        gone.len()
    }

    /// Open connections, for metrics.
    pub fn online_count(&self) -> usize {
        lock(&self.online).by_endpoint.values().map(Vec::len).sum()
    }

    pub fn online_in(&self, account: &Id) -> Vec<Id> {
        lock(&self.online).by_account.get(account).map(|s| s.iter().copied().collect()).unwrap_or_default()
    }

    pub fn push_to(&self, account: &Id, endpoint: &Id, push: Push) {
        if let Some(v) = lock(&self.online).by_endpoint.get(&(*account, *endpoint)) {
            for o in v {
                o.push(push.clone());
            }
        }
    }

    /// Push to every connection of `endpoint` except the one using `skip`.
    pub fn push_to_except(&self, account: &Id, endpoint: &Id, push: Push, skip: &Outbox) {
        if let Some(v) = lock(&self.online).by_endpoint.get(&(*account, *endpoint)) {
            for o in v.iter().filter(|o| !o.tx.same_channel(skip)) {
                o.push(push.clone());
            }
        }
    }

    fn each_in_account(&self, account: &Id, mut f: impl FnMut(&Id, &Online)) {
        let m = lock(&self.online);
        let Some(eps) = m.by_account.get(account) else { return };
        for ep in eps {
            for o in m.by_endpoint.get(&(*account, *ep)).into_iter().flatten() {
                f(ep, o);
            }
        }
    }

    /// Push to every online client of `account` except `skip`.
    pub fn push_clients(&self, account: &Id, push: Push, skip: Option<Id>) {
        self.each_in_account(account, |id, o| {
            if o.role == Role::Client && Some(*id) != skip {
                o.push(push.clone());
            }
        });
    }

    /// Push to every online endpoint of `account`.
    pub fn push_all(&self, account: &Id, push: Push) {
        self.each_in_account(account, |_, o| o.push(push.clone()));
    }
}

/// Minimal error plumbing without pulling in `anyhow`.
pub mod anyhow_like {
    pub type Result<T> = core::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;
}
