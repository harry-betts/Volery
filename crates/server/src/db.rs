//! SQLite storage (protocol v2, ADR 0006). Everything stored is either public
//! (keys, signed rosters) or ciphertext the server can't read.
//!
//! Postgres for the hosted service will implement the same methods (ADR 0004).

use std::{path::Path, sync::Mutex};

use rusqlite::{Connection, OptionalExtension, params};
use volery_protocol::{Id, roster::SignedRoster};

/// Raised when a change to the tables means an older server must not open the database.
const SCHEMA_VERSION: u32 = 1;

pub type DbResult<T> = Result<T, rusqlite::Error>;

/// Database totals.
pub struct Stats {
    pub accounts: u64,
    pub sessions: u64,
    pub bytes: u64,
}

pub struct Db {
    conn: Mutex<Connection>,
}

fn id(v: Vec<u8>) -> Id {
    v.try_into().unwrap_or([0; 16])
}

pub fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

pub fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

/// A pending or approved device enrolment.
pub struct Enrolment {
    pub account: Id,
    pub expires: i64,
    pub endpoint: Option<Id>,
    pub sig_pk: Vec<u8>,
    pub kem_pk: Vec<u8>,
    pub mac: Vec<u8>,
    pub info_ct: Vec<u8>,
}

/// A link offer from a new client.
pub struct Link {
    pub endpoint: Id,
    pub sig_pk: Vec<u8>,
    pub kem_pk: Vec<u8>,
    pub mac: Vec<u8>,
    pub account: Option<Id>,
    pub wrapped: Option<Vec<u8>>,
    pub created: i64,
}

/// Session index row.
pub struct SessionRow {
    pub id: Id,
    pub device: Option<Id>,
    pub created: u64,
    pub updated: u64,
    pub count: u64,
    pub open: Vec<u8>,
}

/// Why a store failed in a way the client should hear about.
#[derive(Debug)]
pub enum StoreError {
    Duplicate,
    NoSession,
    SessionExists,
    Db(rusqlite::Error),
}

impl From<rusqlite::Error> for StoreError {
    fn from(e: rusqlite::Error) -> Self {
        if let rusqlite::Error::SqliteFailure(f, _) = &e
            && f.code == rusqlite::ErrorCode::ConstraintViolation
        {
            return StoreError::Duplicate;
        }
        StoreError::Db(e)
    }
}

impl Db {
    pub fn open(path: &Path) -> DbResult<Self> {
        let conn = Connection::open(path)?;
        let version: u32 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        if version > SCHEMA_VERSION {
            return Err(rusqlite::Error::SqliteFailure(
                rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_ERROR),
                Some(format!("{} was last used by a newer Volery server (database version {version}; this one knows {SCHEMA_VERSION}). Update the server, or restore a backup made before the newer one ran.", path.display())),
            ));
        }
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             PRAGMA foreign_keys = ON;
             PRAGMA busy_timeout = 5000;
             CREATE TABLE IF NOT EXISTS meta (k TEXT PRIMARY KEY, v BLOB NOT NULL);
             CREATE TABLE IF NOT EXISTS accounts (
                 id BLOB PRIMARY KEY, created INTEGER NOT NULL,
                 backup_id BLOB UNIQUE, backup BLOB);
             CREATE TABLE IF NOT EXISTS rosters (
                 account BLOB NOT NULL REFERENCES accounts(id), version INTEGER NOT NULL,
                 body BLOB NOT NULL, signer BLOB NOT NULL, sig BLOB NOT NULL,
                 PRIMARY KEY (account, version));
             CREATE TABLE IF NOT EXISTS envs (
                 cursor INTEGER PRIMARY KEY AUTOINCREMENT, account BLOB NOT NULL,
                 env_id BLOB NOT NULL UNIQUE, session BLOB, idx INTEGER, kind TEXT NOT NULL,
                 for_clients INTEGER NOT NULL, created INTEGER NOT NULL, env BLOB NOT NULL);
             CREATE INDEX IF NOT EXISTS envs_session ON envs (session, idx);
             CREATE INDEX IF NOT EXISTS envs_direct ON envs (account, for_clients, cursor) WHERE session IS NULL;
             CREATE TABLE IF NOT EXISTS sessions (
                 id BLOB PRIMARY KEY, account BLOB NOT NULL, device BLOB,
                 created INTEGER NOT NULL, updated INTEGER NOT NULL, count INTEGER NOT NULL);
             CREATE INDEX IF NOT EXISTS sessions_account ON sessions (account, updated);
             CREATE TABLE IF NOT EXISTS slots (
                 account BLOB NOT NULL, sender BLOB NOT NULL, name TEXT NOT NULL,
                 updated INTEGER NOT NULL, env BLOB NOT NULL, PRIMARY KEY (account, sender, name));
             CREATE TABLE IF NOT EXISTS inbox (
                 endpoint BLOB NOT NULL, cursor INTEGER NOT NULL REFERENCES envs(cursor) ON DELETE CASCADE,
                 PRIMARY KEY (endpoint, cursor));
             CREATE TABLE IF NOT EXISTS enrolments (
                 token TEXT PRIMARY KEY, account BLOB NOT NULL, expires INTEGER NOT NULL,
                 endpoint BLOB, sig_pk BLOB, kem_pk BLOB, mac BLOB, info_ct BLOB);
             CREATE TABLE IF NOT EXISTS links (
                 link_id BLOB PRIMARY KEY, endpoint BLOB NOT NULL, sig_pk BLOB NOT NULL,
                 kem_pk BLOB NOT NULL, mac BLOB NOT NULL, account BLOB, wrapped BLOB,
                 created INTEGER NOT NULL);",
        )?;
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS push_endpoints (
                 account BLOB NOT NULL, client BLOB NOT NULL, url TEXT NOT NULL, created INTEGER NOT NULL,
                 PRIMARY KEY (account, url));
             CREATE TABLE IF NOT EXISTS server_secrets (name TEXT PRIMARY KEY, value BLOB NOT NULL);",
        )?;
        // Added after v2's first release: ignore "duplicate column" on existing databases.
        let _ = conn.execute("ALTER TABLE accounts ADD COLUMN retention_days INTEGER NOT NULL DEFAULT 0", []);
        // Who opened each session (NULL on older rows): devices may write only to their own sessions or those they opened.
        let _ = conn.execute("ALTER TABLE sessions ADD COLUMN opener BLOB", []);
        conn.execute_batch("CREATE INDEX IF NOT EXISTS links_created ON links (created);")?;
        conn.pragma_update(None, "user_version", SCHEMA_VERSION)?;
        Ok(Self { conn: Mutex::new(conn) })
    }

    fn c(&self) -> std::sync::MutexGuard<'_, Connection> {
        self.conn.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn server_id(&self) -> DbResult<Id> {
        let c = self.c();
        if let Some(v) = c.query_row("SELECT v FROM meta WHERE k = 'server_id'", [], |r| r.get::<_, Vec<u8>>(0)).optional()? {
            return Ok(id(v));
        }
        let new: Id = volery_crypto::rng::random_array().expect("OS randomness");
        c.execute("INSERT INTO meta (k, v) VALUES ('server_id', ?1)", params![new.to_vec()])?;
        Ok(new)
    }

    pub fn has_accounts(&self) -> DbResult<bool> {
        self.c().query_row("SELECT EXISTS (SELECT 1 FROM accounts)", [], |r| r.get(0))
    }

    /// Creates an account with its genesis roster. With `only_if_first`, refuses
    /// (returns `Ok(false)`) if any account exists, checked in the same transaction.
    pub fn create_account(&self, account: &Id, roster: &SignedRoster, backup_id: &[u8], backup: &[u8], only_if_first: bool) -> DbResult<bool> {
        let mut c = self.c();
        let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if only_if_first && tx.query_row("SELECT EXISTS (SELECT 1 FROM accounts)", [], |r| r.get::<_, bool>(0))? {
            return Ok(false);
        }
        tx.execute("INSERT INTO accounts (id, created, backup_id, backup) VALUES (?1, ?2, ?3, ?4)", params![account.to_vec(), now(), backup_id, backup])?;
        tx.execute(
            "INSERT INTO rosters (account, version, body, signer, sig) VALUES (?1, 1, ?2, ?3, ?4)",
            params![account.to_vec(), roster.body, roster.signer.to_vec(), roster.sig],
        )?;
        tx.commit()?;
        Ok(true)
    }

    pub fn accounts(&self) -> DbResult<Vec<Id>> {
        let c = self.c();
        let mut s = c.prepare("SELECT id FROM accounts")?;
        s.query_map([], |r| r.get::<_, Vec<u8>>(0).map(id))?.collect()
    }

    pub fn rosters(&self, account: &Id) -> DbResult<Vec<SignedRoster>> {
        let c = self.c();
        let mut s = c.prepare("SELECT body, signer, sig FROM rosters WHERE account = ?1 ORDER BY version")?;
        s.query_map(params![account.to_vec()], |r| Ok(SignedRoster { body: r.get(0)?, signer: id(r.get(1)?), sig: r.get(2)? }))?.collect()
    }

    pub fn append_roster(&self, account: &Id, version: u64, roster: &SignedRoster) -> DbResult<()> {
        self.c().execute(
            "INSERT INTO rosters (account, version, body, signer, sig) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![account.to_vec(), version as i64, roster.body, roster.signer.to_vec(), roster.sig],
        )?;
        Ok(())
    }

    pub fn backup(&self, backup_id: &[u8]) -> DbResult<Option<(Id, Vec<u8>)>> {
        self.c().query_row("SELECT id, backup FROM accounts WHERE backup_id = ?1", params![backup_id], |r| Ok((id(r.get(0)?), r.get(1)?))).optional()
    }

    /// Replaces the account's backup blob. The backup id comes from the recovery
    /// kit and changes only with a replaced kit: returns false (nothing written) if it differs.
    pub fn update_backup(&self, account: &Id, backup_id: &[u8], backup: &[u8], replaces: Option<&[u8]>) -> DbResult<bool> {
        // A replaced recovery key brings a new id; sending it again after it took is fine.
        let n = match replaces {
            Some(old) => self.c().execute("UPDATE accounts SET backup = ?3, backup_id = ?2 WHERE id = ?1 AND (backup_id = ?4 OR backup_id = ?2)", params![account.to_vec(), backup_id, backup, old])?,
            None => self.c().execute("UPDATE accounts SET backup = ?3 WHERE id = ?1 AND backup_id = ?2", params![account.to_vec(), backup_id, backup])?,
        };
        Ok(n == 1)
    }

    /// Stores a session envelope (`open`, `record`, `rekey`). Returns `(cursor, index)`.
    #[allow(clippy::too_many_arguments)]
    pub fn append_session(&self, account: &Id, env_id: &Id, session: &Id, opener: &Id, kind: &str, device: Option<Id>, recipients: &[Id], bytes: &[u8]) -> Result<(u64, u64), StoreError> {
        let mut c = self.c();
        let tx = c.transaction()?;
        // `updated` is unique within an account (bumped past the newest), so
        // paging the session index by `updated < before` never skips a tie.
        let newest: Option<i64> = tx.query_row("SELECT MAX(updated) FROM sessions WHERE account = ?1", params![account.to_vec()], |r| r.get(0))?;
        let t = now_ms().max(newest.map_or(0, |n| n + 1));
        let idx: i64 = if kind == "open" {
            let exists: bool = tx.query_row("SELECT EXISTS (SELECT 1 FROM sessions WHERE id = ?1)", params![session.to_vec()], |r| r.get(0))?;
            if exists {
                return Err(StoreError::SessionExists);
            }
            tx.execute(
                "INSERT INTO sessions (id, account, device, created, updated, count, opener) VALUES (?1, ?2, ?3, ?4, ?4, 1, ?5)",
                params![session.to_vec(), account.to_vec(), device.map(|d| d.to_vec()), t, opener.to_vec()],
            )?;
            0
        } else {
            let n: Option<i64> =
                tx.query_row("SELECT count FROM sessions WHERE id = ?1 AND account = ?2", params![session.to_vec(), account.to_vec()], |r| r.get(0)).optional()?;
            let n = n.ok_or(StoreError::NoSession)?;
            tx.execute("UPDATE sessions SET count = count + 1, updated = ?2 WHERE id = ?1", params![session.to_vec(), t])?;
            n
        };
        tx.execute(
            "INSERT INTO envs (account, env_id, session, idx, kind, for_clients, created, env) VALUES (?1, ?2, ?3, ?4, ?5, 1, ?6, ?7)",
            params![account.to_vec(), env_id.to_vec(), session.to_vec(), idx, kind, t, bytes],
        )?;
        let cursor = tx.last_insert_rowid();
        for e in recipients {
            tx.execute("INSERT OR IGNORE INTO inbox (endpoint, cursor) VALUES (?1, ?2)", params![e.to_vec(), cursor])?;
        }
        tx.commit()?;
        Ok((cursor as u64, idx as u64))
    }

    /// Stores a one-off envelope. Returns its cursor.
    pub fn append_direct(&self, account: &Id, env_id: &Id, for_clients: bool, recipients: &[Id], bytes: &[u8]) -> Result<u64, StoreError> {
        let mut c = self.c();
        let tx = c.transaction()?;
        tx.execute(
            "INSERT INTO envs (account, env_id, kind, for_clients, created, env) VALUES (?1, ?2, 'direct', ?3, ?4, ?5)",
            params![account.to_vec(), env_id.to_vec(), for_clients, now_ms(), bytes],
        )?;
        let cursor = tx.last_insert_rowid();
        for e in recipients {
            tx.execute("INSERT OR IGNORE INTO inbox (endpoint, cursor) VALUES (?1, ?2)", params![e.to_vec(), cursor])?;
        }
        tx.commit()?;
        Ok(cursor as u64)
    }

    /// Size of a slot's current envelope, if it exists (for quotas: replacing a slot
    /// only costs the difference).
    pub fn slot_len(&self, account: &Id, sender: &Id, name: &str) -> DbResult<Option<u64>> {
        self.c()
            .query_row("SELECT LENGTH(env) FROM slots WHERE account = ?1 AND sender = ?2 AND name = ?3", params![account.to_vec(), sender.to_vec(), name], |r| {
                r.get::<_, i64>(0)
            })
            .optional()
            .map(|n| n.map(|n| n as u64))
    }

    /// Replaces a slot.
    pub fn put_slot(&self, account: &Id, sender: &Id, name: &str, bytes: &[u8]) -> DbResult<()> {
        self.c().execute(
            "INSERT INTO slots (account, sender, name, updated, env) VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT (account, sender, name) DO UPDATE SET updated = excluded.updated, env = excluded.env",
            params![account.to_vec(), sender.to_vec(), name, now_ms(), bytes],
        )?;
        Ok(())
    }

    pub fn slots(&self, account: &Id) -> DbResult<Vec<Vec<u8>>> {
        let c = self.c();
        let mut s = c.prepare("SELECT env FROM slots WHERE account = ?1 ORDER BY updated")?;
        s.query_map(params![account.to_vec()], |r| r.get(0))?.collect()
    }

    /// Slots addressed to a device (its policy), for delivery on connect.
    pub fn slot_from_any(&self, account: &Id, name: &str) -> DbResult<Vec<Vec<u8>>> {
        let c = self.c();
        let mut s = c.prepare("SELECT env FROM slots WHERE account = ?1 AND name = ?2 ORDER BY updated")?;
        s.query_map(params![account.to_vec(), name], |r| r.get(0))?.collect()
    }

    /// A page of an endpoint's undelivered envelopes after `after`, oldest first,
    /// at most `limit` rows or about `budget` bytes (always at least one row).
    pub fn inbox(&self, account: &Id, endpoint: &Id, after: u64, limit: u32, budget: usize) -> DbResult<Vec<(u64, Vec<u8>)>> {
        let c = self.c();
        let mut s = c.prepare("SELECT e.cursor, e.env FROM inbox i JOIN envs e ON e.cursor = i.cursor WHERE i.endpoint = ?1 AND e.account = ?4 AND i.cursor > ?2 ORDER BY i.cursor LIMIT ?3")?;
        let rows = s.query_map(params![endpoint.to_vec(), after as i64, limit, account.to_vec()], |r| Ok((r.get::<_, i64>(0)? as u64, r.get::<_, Vec<u8>>(1)?)))?;
        Ok(take_budget(rows, budget, |(_, b)| b.len())?.0)
    }

    pub fn ack(&self, account: &Id, endpoint: &Id, cursor: u64) -> DbResult<()> {
        self.c().execute("DELETE FROM inbox WHERE endpoint = ?1 AND cursor <= ?2 AND cursor IN (SELECT cursor FROM envs WHERE account = ?3)", params![endpoint.to_vec(), cursor as i64, account.to_vec()])?;
        Ok(())
    }

    /// Stored `direct` envelopes for clients after `after`: at most `limit` rows or
    /// about `budget` bytes (always at least one row).
    pub fn client_directs(&self, account: &Id, after: u64, limit: u32, budget: usize) -> DbResult<Vec<(u64, Vec<u8>)>> {
        let c = self.c();
        let mut s = c.prepare("SELECT cursor, env FROM envs WHERE account = ?1 AND session IS NULL AND for_clients = 1 AND cursor > ?2 ORDER BY cursor LIMIT ?3")?;
        let rows = s.query_map(params![account.to_vec(), after as i64, limit], |r| Ok((r.get::<_, i64>(0)? as u64, r.get::<_, Vec<u8>>(1)?)))?;
        Ok(take_budget(rows, budget, |(_, b)| b.len())?.0)
    }

    /// The session index, newest activity first: at most `limit` rows or about
    /// `budget` bytes of opening envelopes (always at least one row), and
    /// whether older sessions remain.
    pub fn list_sessions(&self, account: &Id, before: Option<u64>, limit: u32, budget: usize) -> DbResult<(Vec<SessionRow>, bool)> {
        let c = self.c();
        let mut s = c.prepare(
            "SELECT s.id, s.device, s.created, s.updated, s.count, e.env FROM sessions s
             JOIN envs e ON e.session = s.id AND e.idx = 0
             WHERE s.account = ?1 AND s.updated < ?2 ORDER BY s.updated DESC, s.id DESC LIMIT ?3",
        )?;
        // One row more than asked tells whether there are more.
        let rows = s.query_map(params![account.to_vec(), before.map_or(i64::MAX, |b| b as i64), limit.saturating_add(1)], |r| {
            Ok(SessionRow {
                id: id(r.get(0)?),
                device: r.get::<_, Option<Vec<u8>>>(1)?.map(id),
                created: r.get::<_, i64>(2)? as u64,
                updated: r.get::<_, i64>(3)? as u64,
                count: r.get::<_, i64>(4)? as u64,
                open: r.get(5)?,
            })
        })?;
        let (mut page, mut more) = take_budget(rows, budget, |r| r.open.len())?;
        if page.len() > limit as usize {
            page.truncate(limit as usize);
            more = true;
        }
        Ok((page, more))
    }

    /// The session's account and device, if it exists.
    pub fn session_owner(&self, session: &Id) -> DbResult<Option<(Id, Option<Id>, u64)>> {
        self.c()
            .query_row("SELECT account, device, count FROM sessions WHERE id = ?1", params![session.to_vec()], |r| {
                Ok((id(r.get(0)?), r.get::<_, Option<Vec<u8>>>(1)?.map(id), r.get::<_, i64>(2)? as u64))
            })
            .optional()
    }

    /// Who opened the session (`None` for sessions stored before this was recorded).
    pub fn session_opener(&self, session: &Id) -> DbResult<Option<Id>> {
        Ok(self.c().query_row("SELECT opener FROM sessions WHERE id = ?1", params![session.to_vec()], |r| r.get::<_, Option<Vec<u8>>>(0)).optional()?.flatten().map(id))
    }

    /// A page of a session's records, oldest first, plus the `Open`/`Rekey`
    /// envelopes needed to decrypt it.
    #[allow(clippy::type_complexity)]
    /// The page holds at most `limit` records or about `budget` bytes (always at
    /// least one); the client pages on with `before`.
    pub fn records(&self, session: &Id, before: Option<u64>, limit: u32, budget: usize) -> DbResult<(Vec<(u64, Vec<u8>)>, Vec<Vec<u8>>)> {
        let c = self.c();
        let mut s = c.prepare("SELECT idx, env FROM envs WHERE session = ?1 AND idx < ?2 ORDER BY idx DESC LIMIT ?3")?;
        let rows = s.query_map(params![session.to_vec(), before.map_or(i64::MAX, |b| b as i64), limit], |r| Ok((r.get::<_, i64>(0)? as u64, r.get::<_, Vec<u8>>(1)?)))?;
        let (mut page, _) = take_budget(rows, budget, |(_, b)| b.len())?;
        page.reverse();
        // Only the keys this page needs: the opening, those within it, and the last two changes before it
        // (a message sealed with the previous key can be stored just after a change).
        let (first, last) = (page.first().map_or(0, |(i, _)| *i as i64), page.last().map_or(i64::MAX, |(i, _)| *i as i64));
        let mut k = c.prepare(
            "SELECT env FROM envs WHERE session = ?1 AND (kind = 'open' OR (kind = 'rekey' AND idx <= ?3 AND idx >= COALESCE((SELECT MIN(idx) FROM (SELECT idx FROM envs WHERE session = ?1 AND kind = 'rekey' AND idx <= ?2 ORDER BY idx DESC LIMIT 2)), 0))) ORDER BY idx",
        )?;
        let keys = k.query_map(params![session.to_vec(), first, last], |r| r.get(0))?.collect::<DbResult<_>>()?;
        Ok((page, keys))
    }

    /// Bytes this account stores (envelopes and slots), for quotas.
    pub fn account_bytes(&self, account: &Id) -> DbResult<u64> {
        let c = self.c();
        let envs: i64 = c.query_row("SELECT COALESCE(SUM(LENGTH(env)), 0) FROM envs WHERE account = ?1", params![account.to_vec()], |r| r.get(0))?;
        let slots: i64 = c.query_row("SELECT COALESCE(SUM(LENGTH(env)), 0) FROM slots WHERE account = ?1", params![account.to_vec()], |r| r.get(0))?;
        Ok((envs + slots) as u64)
    }

    /// A server secret, created with `make` the first time.
    pub fn secret(&self, name: &str, make: impl FnOnce() -> Vec<u8>) -> DbResult<Vec<u8>> {
        let c = self.c();
        if let Some(v) = c.query_row("SELECT value FROM server_secrets WHERE name = ?1", params![name], |r| r.get(0)).optional()? {
            return Ok(v);
        }
        let v = make();
        c.execute("INSERT INTO server_secrets (name, value) VALUES (?1, ?2)", params![name, v])?;
        Ok(v)
    }

    pub fn add_push_endpoint(&self, account: &Id, client: &Id, url: &str) -> DbResult<usize> {
        let c = self.c();
        c.execute(
            "INSERT INTO push_endpoints (account, client, url, created) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT (account, url) DO UPDATE SET client = excluded.client",
            params![account.to_vec(), client.to_vec(), url, now_ms()],
        )?;
        c.query_row("SELECT COUNT(*) FROM push_endpoints WHERE account = ?1", params![account.to_vec()], |r| r.get::<_, i64>(0)).map(|n| n as usize)
    }

    pub fn remove_push_endpoint(&self, account: &Id, url: &str) -> DbResult<()> {
        self.c().execute("DELETE FROM push_endpoints WHERE account = ?1 AND url = ?2", params![account.to_vec(), url])?;
        Ok(())
    }

    /// The browser that registered `url` for `account`, if any.
    pub fn push_endpoint_client(&self, account: &Id, url: &str) -> DbResult<Option<Id>> {
        let v: Option<Vec<u8>> = self.c().query_row("SELECT client FROM push_endpoints WHERE account = ?1 AND url = ?2", params![account.to_vec(), url], |r| r.get(0)).optional()?;
        Ok(v.and_then(|b| b.try_into().ok()))
    }

    /// Whether the database answers at all. Cheap enough for an unauthenticated health check.
    pub fn ping(&self) -> DbResult<()> {
        self.c().query_row("SELECT 1", [], |_| Ok(()))
    }

    /// Forgets what a removed browser or device left behind in replaceable state.
    pub fn delete_slots_of(&self, account: &Id, sender: &Id) -> DbResult<usize> {
        self.c().execute("DELETE FROM slots WHERE account = ?1 AND sender = ?2", params![account.to_vec(), sender.to_vec()])
    }

    /// How many differently named slots `sender` keeps.
    pub fn slot_count(&self, account: &Id, sender: &Id) -> DbResult<u32> {
        self.c().query_row("SELECT COUNT(*) FROM slots WHERE account = ?1 AND sender = ?2", params![account.to_vec(), sender.to_vec()], |r| r.get(0))
    }

    pub fn delete_old_enrolments(&self) -> DbResult<usize> {
        self.c().execute("DELETE FROM enrolments WHERE expires < ?1", params![now() - 86_400])
    }

    /// Accounts with what they store: (id, created, sessions, bytes).
    pub fn account_summaries(&self) -> DbResult<Vec<(Id, i64, u64, u64)>> {
        let c = self.c();
        let mut s = c.prepare(
            "SELECT a.id, a.created, (SELECT COUNT(*) FROM sessions WHERE account = a.id),
                    (SELECT COALESCE(SUM(LENGTH(env)), 0) FROM envs WHERE account = a.id) + (SELECT COALESCE(SUM(LENGTH(env)), 0) FROM slots WHERE account = a.id)
             FROM accounts a ORDER BY a.created",
        )?;
        s.query_map([], |r| Ok((id(r.get(0)?), r.get(1)?, r.get::<_, i64>(2)? as u64, r.get::<_, i64>(3)? as u64)))?.collect()
    }

    /// Deletes an account and everything stored for it. False if there was none.
    pub fn delete_account(&self, account: &Id) -> DbResult<bool> {
        let mut c = self.c();
        let tx = c.transaction()?;
        let a = account.to_vec();
        for t in ["envs", "sessions", "slots", "enrolments", "links", "push_endpoints", "rosters"] {
            tx.execute(&format!("DELETE FROM {t} WHERE account = ?1"), params![a])?;
        }
        let n = tx.execute("DELETE FROM accounts WHERE id = ?1", params![a])?;
        tx.commit()?;
        Ok(n == 1)
    }

    /// Totals for metrics and health checks.
    pub fn stats(&self) -> DbResult<Stats> {
        let c = self.c();
        let n = |q: &str| c.query_row(q, [], |r| r.get::<_, i64>(0)).map(|v| v as u64);
        Ok(Stats {
            accounts: n("SELECT COUNT(*) FROM accounts")?,
            sessions: n("SELECT COUNT(*) FROM sessions")?,
            bytes: n("SELECT COALESCE(SUM(LENGTH(env)), 0) FROM envs")? + n("SELECT COALESCE(SUM(LENGTH(env)), 0) FROM slots")?,
        })
    }

    /// A consistent copy of the database at `dest`, taken while the server runs.
    pub fn backup_to(&self, dest: &Path) -> DbResult<()> {
        self.c().execute("VACUUM INTO ?1", params![dest.to_string_lossy()])?;
        Ok(())
    }

    pub fn retention_days(&self, account: &Id) -> DbResult<u32> {
        self.c().query_row("SELECT retention_days FROM accounts WHERE id = ?1", params![account.to_vec()], |r| r.get(0))
    }

    pub fn set_retention_days(&self, account: &Id, days: u32) -> DbResult<()> {
        self.c().execute("UPDATE accounts SET retention_days = ?2 WHERE id = ?1", params![account.to_vec(), days])?;
        Ok(())
    }

    /// Sessions past their account's retention at server time `now_ms`.
    pub fn expired_sessions(&self, now_ms: u64) -> DbResult<Vec<(Id, Id)>> {
        let c = self.c();
        let mut s = c.prepare(
            "SELECT s.account, s.id FROM sessions s JOIN accounts a ON a.id = s.account
             WHERE a.retention_days > 0 AND s.updated < ?1 - a.retention_days * 86400000",
        )?;
        let rows = s.query_map(params![now_ms as i64], |r| Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, Vec<u8>>(1)?)))?;
        let mut out = vec![];
        for r in rows {
            let (a, id) = r?;
            if let (Ok(a), Ok(id)) = (a.try_into(), id.try_into()) {
                out.push((a, id));
            }
        }
        Ok(out)
    }

    pub fn delete_session(&self, account: &Id, session: &Id) -> DbResult<()> {
        let mut c = self.c();
        let tx = c.transaction()?;
        tx.execute("DELETE FROM envs WHERE session = ?1 AND account = ?2", params![session.to_vec(), account.to_vec()])?;
        tx.execute("DELETE FROM sessions WHERE id = ?1 AND account = ?2", params![session.to_vec(), account.to_vec()])?;
        tx.commit()
    }

    pub fn create_enrolment(&self, token: &str, account: &Id, expires: i64) -> DbResult<()> {
        self.c().execute("INSERT INTO enrolments (token, account, expires) VALUES (?1, ?2, ?3)", params![token, account.to_vec(), expires])?;
        Ok(())
    }

    pub fn enrolment(&self, token: &str) -> DbResult<Option<Enrolment>> {
        self.c()
            .query_row("SELECT account, expires, endpoint, sig_pk, kem_pk, mac, info_ct FROM enrolments WHERE token = ?1", params![token], |r| {
                Ok(Enrolment {
                    account: id(r.get(0)?),
                    expires: r.get(1)?,
                    endpoint: r.get::<_, Option<Vec<u8>>>(2)?.map(id),
                    sig_pk: r.get::<_, Option<Vec<u8>>>(3)?.unwrap_or_default(),
                    kem_pk: r.get::<_, Option<Vec<u8>>>(4)?.unwrap_or_default(),
                    mac: r.get::<_, Option<Vec<u8>>>(5)?.unwrap_or_default(),
                    info_ct: r.get::<_, Option<Vec<u8>>>(6)?.unwrap_or_default(),
                })
            })
            .optional()
    }

    pub fn fill_enrolment(&self, token: &str, endpoint: &Id, sig_pk: &[u8], kem_pk: &[u8], mac: &[u8], info_ct: &[u8]) -> DbResult<()> {
        self.c().execute(
            "UPDATE enrolments SET endpoint = ?2, sig_pk = ?3, kem_pk = ?4, mac = ?5, info_ct = ?6 WHERE token = ?1",
            params![token, endpoint.to_vec(), sig_pk, kem_pk, mac, info_ct],
        )?;
        Ok(())
    }

    pub fn pending_enrolments(&self, account: &Id) -> DbResult<Vec<(String, Enrolment)>> {
        let tokens: Vec<String> = {
            let c = self.c();
            let mut s = c.prepare("SELECT token FROM enrolments WHERE account = ?1 AND endpoint IS NOT NULL AND expires > ?2")?;
            s.query_map(params![account.to_vec(), now()], |r| r.get(0))?.collect::<DbResult<_>>()?
        };
        let mut out = vec![];
        for t in tokens {
            if let Some(e) = self.enrolment(&t)? {
                out.push((t, e));
            }
        }
        Ok(out)
    }

    /// Stores a link offer, first forgetting offers older than `ttl` seconds
    /// (they can no longer be completed or polled). Returns false (nothing
    /// stored) if `max_live` offers are still waiting to be completed.
    #[allow(clippy::too_many_arguments)]
    pub fn create_link(&self, link_id: &Id, endpoint: &Id, sig_pk: &[u8], kem_pk: &[u8], mac: &[u8], max_live: u32, ttl: i64) -> DbResult<bool> {
        let c = self.c();
        c.execute("DELETE FROM links WHERE created <= ?1", params![now() - ttl])?;
        let live: i64 = c.query_row("SELECT COUNT(*) FROM links WHERE account IS NULL", [], |r| r.get(0))?;
        if live >= max_live as i64 {
            return Ok(false);
        }
        c.execute(
            "INSERT INTO links (link_id, endpoint, sig_pk, kem_pk, mac, created) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![link_id.to_vec(), endpoint.to_vec(), sig_pk, kem_pk, mac, now()],
        )?;
        Ok(true)
    }

    pub fn link(&self, link_id: &Id) -> DbResult<Option<Link>> {
        self.c()
            .query_row("SELECT endpoint, sig_pk, kem_pk, mac, account, wrapped, created FROM links WHERE link_id = ?1", params![link_id.to_vec()], |r| {
                Ok(Link {
                    endpoint: id(r.get(0)?),
                    sig_pk: r.get(1)?,
                    kem_pk: r.get(2)?,
                    mac: r.get(3)?,
                    account: r.get::<_, Option<Vec<u8>>>(4)?.map(id),
                    wrapped: r.get(5)?,
                    created: r.get(6)?,
                })
            })
            .optional()
    }

    /// Completes a link offer made after `not_before`. Completing it again for
    /// the same account succeeds and keeps the first keyring (a retry whose
    /// first reply was lost); returns false (nothing changed) if the offer
    /// expired, is unknown, or another account completed it.
    pub fn complete_link(&self, link_id: &Id, account: &Id, wrapped: &[u8], not_before: i64) -> DbResult<bool> {
        let c = self.c();
        let n = c.execute(
            "UPDATE links SET account = ?2, wrapped = ?3 WHERE link_id = ?1 AND account IS NULL AND created > ?4",
            params![link_id.to_vec(), account.to_vec(), wrapped, not_before],
        )?;
        if n == 1 {
            return Ok(true);
        }
        c.query_row(
            "SELECT EXISTS (SELECT 1 FROM links WHERE link_id = ?1 AND account = ?2 AND created > ?3)",
            params![link_id.to_vec(), account.to_vec(), not_before],
            |r| r.get(0),
        )
    }
}

/// Collects rows until `budget` bytes are reached, always keeping the first row
/// (so a page never comes back empty while rows remain). True if the budget
/// left rows out.
fn take_budget<T>(rows: impl Iterator<Item = DbResult<T>>, budget: usize, size: impl Fn(&T) -> usize) -> DbResult<(Vec<T>, bool)> {
    let mut out = Vec::new();
    let mut used = 0usize;
    for r in rows {
        let r = r?;
        let n = size(&r);
        if !out.is_empty() && used + n > budget {
            return Ok((out, true));
        }
        used += n;
        out.push(r);
    }
    Ok((out, false))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn db() -> Db {
        Db::open(Path::new(":memory:")).unwrap()
    }

    fn offer(d: &Db, n: u8, max_live: u32, ttl: i64) -> bool {
        d.create_link(&[n; 16], &[n; 16], b"sig", b"kem", b"mac", max_live, ttl).unwrap()
    }

    #[test]
    fn link_cap_counts_only_waiting_offers() {
        let d = db();
        assert!(offer(&d, 1, 2, 900));
        assert!(offer(&d, 2, 2, 900));
        assert!(!offer(&d, 3, 2, 900), "cap reached");
        // A completed offer no longer counts against the cap.
        assert!(d.complete_link(&[1; 16], &[7; 16], b"w", now() - 900).unwrap());
        assert!(offer(&d, 3, 2, 900));
        // Expired offers are forgotten.
        assert!(offer(&d, 4, 2, 0));
        assert!(d.link(&[2; 16]).unwrap().is_none());
    }

    #[test]
    fn completing_a_link_again_is_idempotent_for_its_account() {
        let d = db();
        assert!(offer(&d, 1, 10, 900));
        let since = now() - 900;
        assert!(d.complete_link(&[1; 16], &[7; 16], b"first", since).unwrap());
        assert!(d.complete_link(&[1; 16], &[7; 16], b"retry", since).unwrap(), "a retry succeeds");
        assert_eq!(d.link(&[1; 16]).unwrap().unwrap().wrapped.as_deref(), Some(&b"first"[..]), "the first keyring stays");
        assert!(!d.complete_link(&[1; 16], &[8; 16], b"other", since).unwrap(), "another account can't take it");
        assert!(!d.complete_link(&[2; 16], &[7; 16], b"x", since).unwrap(), "unknown link");
        assert!(!d.complete_link(&[1; 16], &[7; 16], b"x", now() + 1).unwrap(), "expired");
    }

    #[test]
    fn budget_reports_rows_left_out() {
        let rows = || (0..5).map(|i| Ok::<_, rusqlite::Error>(vec![0u8; 10 * (i + 1)]));
        let (page, more) = take_budget(rows(), 35, Vec::len).unwrap();
        assert_eq!((page.len(), more), (2, true));
        let (page, more) = take_budget(rows(), 1000, Vec::len).unwrap();
        assert_eq!((page.len(), more), (5, false));
        let (page, more) = take_budget(rows(), 1, Vec::len).unwrap();
        assert_eq!((page.len(), more), (1, true), "one row always fits");
    }
}
