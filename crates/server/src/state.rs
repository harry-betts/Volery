//! Shared server state: storage, verified roster cache, and who is online.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

use tokio::sync::{Notify, mpsc};
use volery_protocol::{
    Id,
    roster::{Role, Roster, SignedRoster},
    wire::{Push, ServerFrame},
};

use crate::db::Db;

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
}

/// An online endpoint.
pub struct Online {
    pub account: Id,
    pub role: Role,
    pub tx: mpsc::UnboundedSender<ServerFrame>,
    pub kill: Arc<Notify>,
}

pub struct AppState {
    pub db: Db,
    pub config: Config,
    pub server_id: Id,
    rosters: Mutex<HashMap<Id, (Roster, SignedRoster)>>,
    /// Endpoint → its live connections (a browser profile may have several tabs).
    online: Mutex<HashMap<Id, Vec<Online>>>,
}

pub type Shared = Arc<AppState>;

impl AppState {
    pub fn new(db: Db, config: Config) -> anyhow_like::Result<Shared> {
        let server_id = db.server_id()?;
        let s = Arc::new(Self { db, config, server_id, rosters: Mutex::new(HashMap::new()), online: Mutex::new(HashMap::new()) });
        // Re-verify every stored chain at startup: a tampered database is refused, not trusted.
        for account in s.db.accounts()? {
            let chain = s.db.rosters(&account)?;
            match SignedRoster::verify_chain(&chain, None) {
                Ok(r) => {
                    let last = chain.last().cloned().expect("non-empty chain verified");
                    s.rosters.lock().unwrap_or_else(|e| e.into_inner()).insert(account, (r, last));
                }
                Err(e) => tracing::error!(account = %hex::encode(account), "stored roster chain failed verification, account disabled: {e}"),
            }
        }
        Ok(s)
    }

    pub fn roster(&self, account: &Id) -> Option<(Roster, SignedRoster)> {
        self.rosters.lock().unwrap_or_else(|e| e.into_inner()).get(account).cloned()
    }

    pub fn set_roster(&self, account: Id, roster: Roster, signed: SignedRoster) {
        self.rosters.lock().unwrap_or_else(|e| e.into_inner()).insert(account, (roster, signed));
    }

    pub fn register(&self, endpoint: Id, online: Online) {
        let account = online.account;
        let first = {
            let mut m = self.online.lock().unwrap_or_else(|e| e.into_inner());
            let v = m.entry(endpoint).or_default();
            v.push(online);
            v.len() == 1
        };
        if first {
            self.push_clients(&account, Push::Presence { endpoint, online: true }, Some(endpoint));
        }
    }

    /// Removes the connection `tx` of `endpoint`.
    pub fn unregister(&self, endpoint: &Id, tx: &mpsc::UnboundedSender<ServerFrame>) {
        let gone = {
            let mut m = self.online.lock().unwrap_or_else(|e| e.into_inner());
            let Some(v) = m.get_mut(endpoint) else { return };
            let account = v.first().map(|o| o.account);
            v.retain(|o| !o.tx.same_channel(tx));
            if v.is_empty() {
                m.remove(endpoint);
                account
            } else {
                None
            }
        };
        if let Some(a) = gone {
            self.push_clients(&a, Push::Presence { endpoint: *endpoint, online: false }, None);
        }
    }

    /// Disconnects every connection of `endpoint` (after revocation).
    pub fn kick(&self, endpoint: &Id) {
        if let Some(v) = self.online.lock().unwrap_or_else(|e| e.into_inner()).remove(endpoint) {
            for o in v {
                o.kill.notify_one();
            }
        }
    }

    pub fn online_in(&self, account: &Id) -> Vec<Id> {
        self.online
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .filter(|(_, v)| v.first().is_some_and(|o| &o.account == account))
            .map(|(id, _)| *id)
            .collect()
    }

    pub fn push_to(&self, endpoint: &Id, push: Push) -> bool {
        match self.online.lock().unwrap_or_else(|e| e.into_inner()).get(endpoint) {
            Some(v) => {
                // Send to every connection (no short-circuit).
                let mut ok = false;
                for o in v {
                    ok |= o.tx.send(ServerFrame::Push { push: push.clone() }).is_ok();
                }
                ok
            }
            None => false,
        }
    }

    /// Push to every connection of `endpoint` except the one using `skip`.
    pub fn push_to_except(&self, endpoint: &Id, push: Push, skip: &mpsc::UnboundedSender<ServerFrame>) {
        if let Some(v) = self.online.lock().unwrap_or_else(|e| e.into_inner()).get(endpoint) {
            for o in v.iter().filter(|o| !o.tx.same_channel(skip)) {
                let _ = o.tx.send(ServerFrame::Push { push: push.clone() });
            }
        }
    }

    /// Push to every online client of `account` except `skip`.
    pub fn push_clients(&self, account: &Id, push: Push, skip: Option<Id>) {
        for (id, v) in self.online.lock().unwrap_or_else(|e| e.into_inner()).iter() {
            for o in v {
                if &o.account == account && o.role == Role::Client && Some(*id) != skip {
                    let _ = o.tx.send(ServerFrame::Push { push: push.clone() });
                }
            }
        }
    }

    /// Push to every online endpoint of `account`.
    pub fn push_all(&self, account: &Id, push: Push) {
        for o in self.online.lock().unwrap_or_else(|e| e.into_inner()).values().flatten() {
            if &o.account == account {
                let _ = o.tx.send(ServerFrame::Push { push: push.clone() });
            }
        }
    }
}

/// Minimal error plumbing without pulling in `anyhow`.
pub mod anyhow_like {
    pub type Result<T> = core::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;
}
