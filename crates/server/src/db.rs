//! SQLite storage. Everything the server stores is either public (keys, signed
//! rosters) or ciphertext it cannot read (envelopes, keyring backups).
//!
//! Postgres for the hosted service is future work behind the same methods
//! (ADR 0004).

use std::{path::Path, sync::Mutex};

use rusqlite::{Connection, OptionalExtension, params};
use volery_protocol::{Id, roster::SignedRoster};

pub type DbResult<T> = Result<T, rusqlite::Error>;

pub struct Db {
    conn: Mutex<Connection>,
}

fn id(v: Vec<u8>) -> Id {
    v.try_into().unwrap_or([0; 16])
}

pub fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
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

impl Db {
    pub fn open(path: &Path) -> DbResult<Self> {
        let conn = Connection::open(path)?;
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             PRAGMA foreign_keys = ON;
             CREATE TABLE IF NOT EXISTS meta (k TEXT PRIMARY KEY, v BLOB NOT NULL);
             CREATE TABLE IF NOT EXISTS accounts (
                 id BLOB PRIMARY KEY, created INTEGER NOT NULL,
                 backup_id BLOB UNIQUE, backup BLOB);
             CREATE TABLE IF NOT EXISTS rosters (
                 account BLOB NOT NULL REFERENCES accounts(id), version INTEGER NOT NULL,
                 body BLOB NOT NULL, sig BLOB NOT NULL, PRIMARY KEY (account, version));
             CREATE TABLE IF NOT EXISTS log (
                 cursor INTEGER PRIMARY KEY AUTOINCREMENT, account BLOB NOT NULL,
                 env BLOB NOT NULL, for_clients INTEGER NOT NULL, created INTEGER NOT NULL);
             CREATE INDEX IF NOT EXISTS log_clients ON log (account, for_clients, cursor);
             CREATE TABLE IF NOT EXISTS inbox (
                 endpoint BLOB NOT NULL, cursor INTEGER NOT NULL REFERENCES log(cursor),
                 PRIMARY KEY (endpoint, cursor));
             CREATE TABLE IF NOT EXISTS enrolments (
                 token TEXT PRIMARY KEY, account BLOB NOT NULL, expires INTEGER NOT NULL,
                 endpoint BLOB, sig_pk BLOB, kem_pk BLOB, mac BLOB, info_ct BLOB);
             CREATE TABLE IF NOT EXISTS links (
                 link_id BLOB PRIMARY KEY, endpoint BLOB NOT NULL, sig_pk BLOB NOT NULL,
                 kem_pk BLOB NOT NULL, mac BLOB NOT NULL, account BLOB, wrapped BLOB,
                 created INTEGER NOT NULL);",
        )?;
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

    pub fn create_account(&self, account: &Id, roster: &SignedRoster, backup_id: &[u8], backup: &[u8]) -> DbResult<()> {
        let mut c = self.c();
        let tx = c.transaction()?;
        tx.execute(
            "INSERT INTO accounts (id, created, backup_id, backup) VALUES (?1, ?2, ?3, ?4)",
            params![account.to_vec(), now(), backup_id, backup],
        )?;
        tx.execute(
            "INSERT INTO rosters (account, version, body, sig) VALUES (?1, 1, ?2, ?3)",
            params![account.to_vec(), roster.body, roster.sig],
        )?;
        tx.commit()
    }

    pub fn accounts(&self) -> DbResult<Vec<Id>> {
        let c = self.c();
        let mut s = c.prepare("SELECT id FROM accounts")?;
        s.query_map([], |r| r.get::<_, Vec<u8>>(0).map(id))?.collect()
    }

    pub fn rosters(&self, account: &Id) -> DbResult<Vec<SignedRoster>> {
        let c = self.c();
        let mut s = c.prepare("SELECT body, sig FROM rosters WHERE account = ?1 ORDER BY version")?;
        s.query_map(params![account.to_vec()], |r| Ok(SignedRoster { body: r.get(0)?, sig: r.get(1)? }))?.collect()
    }

    pub fn append_roster(&self, account: &Id, version: u64, roster: &SignedRoster) -> DbResult<()> {
        self.c().execute(
            "INSERT INTO rosters (account, version, body, sig) VALUES (?1, ?2, ?3, ?4)",
            params![account.to_vec(), version as i64, roster.body, roster.sig],
        )?;
        Ok(())
    }

    pub fn backup(&self, backup_id: &[u8]) -> DbResult<Option<(Id, Vec<u8>)>> {
        self.c()
            .query_row("SELECT id, backup FROM accounts WHERE backup_id = ?1", params![backup_id], |r| Ok((id(r.get(0)?), r.get(1)?)))
            .optional()
    }

    pub fn update_backup(&self, account: &Id, backup_id: &[u8], backup: &[u8]) -> DbResult<()> {
        self.c().execute("UPDATE accounts SET backup_id = ?2, backup = ?3 WHERE id = ?1", params![account.to_vec(), backup_id, backup])?;
        Ok(())
    }

    /// Appends an envelope; queues it for each endpoint recipient. Returns its cursor.
    pub fn append(&self, account: &Id, env: &[u8], for_clients: bool, endpoints: &[Id]) -> DbResult<u64> {
        let mut c = self.c();
        let tx = c.transaction()?;
        tx.execute(
            "INSERT INTO log (account, env, for_clients, created) VALUES (?1, ?2, ?3, ?4)",
            params![account.to_vec(), env, for_clients, now()],
        )?;
        let cursor = tx.last_insert_rowid();
        for e in endpoints {
            tx.execute("INSERT OR IGNORE INTO inbox (endpoint, cursor) VALUES (?1, ?2)", params![e.to_vec(), cursor])?;
        }
        tx.commit()?;
        Ok(cursor as u64)
    }

    pub fn inbox(&self, endpoint: &Id) -> DbResult<Vec<(u64, Vec<u8>)>> {
        let c = self.c();
        let mut s = c.prepare("SELECT l.cursor, l.env FROM inbox i JOIN log l ON l.cursor = i.cursor WHERE i.endpoint = ?1 ORDER BY l.cursor")?;
        s.query_map(params![endpoint.to_vec()], |r| Ok((r.get::<_, i64>(0)? as u64, r.get(1)?)))?.collect()
    }

    pub fn ack(&self, endpoint: &Id, cursor: u64) -> DbResult<()> {
        self.c().execute("DELETE FROM inbox WHERE endpoint = ?1 AND cursor <= ?2", params![endpoint.to_vec(), cursor as i64])?;
        Ok(())
    }

    pub fn client_log(&self, account: &Id, after: u64, limit: u32) -> DbResult<Vec<(u64, Vec<u8>)>> {
        let c = self.c();
        let mut s = c.prepare("SELECT cursor, env FROM log WHERE account = ?1 AND for_clients = 1 AND cursor > ?2 ORDER BY cursor LIMIT ?3")?;
        s.query_map(params![account.to_vec(), after as i64, limit], |r| Ok((r.get::<_, i64>(0)? as u64, r.get(1)?)))?.collect()
    }

    pub fn create_enrolment(&self, token: &str, account: &Id, expires: i64) -> DbResult<()> {
        self.c().execute("INSERT INTO enrolments (token, account, expires) VALUES (?1, ?2, ?3)", params![token, account.to_vec(), expires])?;
        Ok(())
    }

    pub fn enrolment(&self, token: &str) -> DbResult<Option<Enrolment>> {
        self.c()
            .query_row(
                "SELECT account, expires, endpoint, sig_pk, kem_pk, mac, info_ct FROM enrolments WHERE token = ?1",
                params![token],
                |r| {
                    Ok(Enrolment {
                        account: id(r.get(0)?),
                        expires: r.get(1)?,
                        endpoint: r.get::<_, Option<Vec<u8>>>(2)?.map(id),
                        sig_pk: r.get::<_, Option<Vec<u8>>>(3)?.unwrap_or_default(),
                        kem_pk: r.get::<_, Option<Vec<u8>>>(4)?.unwrap_or_default(),
                        mac: r.get::<_, Option<Vec<u8>>>(5)?.unwrap_or_default(),
                        info_ct: r.get::<_, Option<Vec<u8>>>(6)?.unwrap_or_default(),
                    })
                },
            )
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

    pub fn create_link(&self, link_id: &Id, endpoint: &Id, sig_pk: &[u8], kem_pk: &[u8], mac: &[u8]) -> DbResult<()> {
        let c = self.c();
        c.execute("DELETE FROM links WHERE created < ?1", params![now() - 3600])?;
        c.execute(
            "INSERT INTO links (link_id, endpoint, sig_pk, kem_pk, mac, created) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![link_id.to_vec(), endpoint.to_vec(), sig_pk, kem_pk, mac, now()],
        )?;
        Ok(())
    }

    pub fn link(&self, link_id: &Id) -> DbResult<Option<Link>> {
        self.c()
            .query_row(
                "SELECT endpoint, sig_pk, kem_pk, mac, account, wrapped, created FROM links WHERE link_id = ?1",
                params![link_id.to_vec()],
                |r| {
                    Ok(Link {
                        endpoint: id(r.get(0)?),
                        sig_pk: r.get(1)?,
                        kem_pk: r.get(2)?,
                        mac: r.get(3)?,
                        account: r.get::<_, Option<Vec<u8>>>(4)?.map(id),
                        wrapped: r.get(5)?,
                        created: r.get(6)?,
                    })
                },
            )
            .optional()
    }

    pub fn complete_link(&self, link_id: &Id, account: &Id, wrapped: &[u8]) -> DbResult<()> {
        self.c().execute("UPDATE links SET account = ?2, wrapped = ?3 WHERE link_id = ?1", params![link_id.to_vec(), account.to_vec(), wrapped])?;
        Ok(())
    }
}
