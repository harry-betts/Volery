//! One WebSocket connection: authentication, then request handling.

use std::sync::Arc;

use axum::extract::ws::{Message, WebSocket};
use futures_util::{SinkExt, StreamExt};
use tokio::sync::{Notify, mpsc};
use volery_crypto::sig;
use volery_protocol::{
    Envelope, Id,
    roster::{Role, SignedRoster},
    wire::{ClientFrame, Push, Request, Response, ServerFrame, WireError, auth_message},
};

use crate::{
    db::now,
    state::{Online, Shared, Signup},
};

/// Max envelope size accepted (bytes of CBOR).
pub const MAX_FRAME: usize = 4 * 1024 * 1024;
/// DESIGN.md §6.5: one-time, 15 minutes.
const ENROL_TTL: i64 = 15 * 60;
const LINK_TTL: i64 = 900;

type Reply = Result<Response, WireError>;

fn err(code: &str, msg: impl Into<String>) -> WireError {
    WireError::new(code, msg)
}

fn internal<E: std::fmt::Display>(e: E) -> WireError {
    tracing::error!("internal error: {e}");
    err("internal", "internal server error")
}

enum Auth {
    None,
    Challenged { account: Id, endpoint: Id, nonce: Vec<u8> },
    Done { account: Id, endpoint: Id, role: Role },
}

struct Conn {
    st: Shared,
    tx: mpsc::UnboundedSender<ServerFrame>,
    kill: Arc<Notify>,
    auth: Auth,
}

pub async fn handle(socket: WebSocket, st: Shared) {
    let (mut sink, mut stream) = socket.split();
    let (tx, mut rx) = mpsc::unbounded_channel::<ServerFrame>();
    let kill = Arc::new(Notify::new());

    let writer = tokio::spawn(async move {
        while let Some(f) = rx.recv().await {
            if sink.send(Message::Binary(f.encode().into())).await.is_err() {
                break;
            }
        }
        let _ = sink.close().await;
    });

    let mut c = Conn { st, tx: tx.clone(), kill: kill.clone(), auth: Auth::None };
    loop {
        tokio::select! {
            _ = kill.notified() => break,
            msg = stream.next() => {
                let msg = match msg {
                    Some(Ok(m)) => m,
                    Some(Err(e)) => { tracing::debug!("websocket error: {e}"); break }
                    None => break,
                };
                let bytes = match msg {
                    Message::Binary(b) => b,
                    Message::Close(_) => break,
                    _ => continue,
                };
                if bytes.len() > MAX_FRAME {
                    tracing::debug!("frame too large ({} bytes), closing", bytes.len());
                    break;
                }
                let frame = match ClientFrame::decode(&bytes) {
                    Ok(f) => f,
                    Err(e) => { tracing::debug!("undecodable frame, closing: {e}"); break }
                };
                let result = c.dispatch(frame.msg).await;
                if tx.send(ServerFrame::Reply { rid: frame.rid, result }).is_err() {
                    break;
                }
            }
        }
    }

    if let Auth::Done { endpoint, .. } = c.auth {
        c.st.unregister(&endpoint, &tx);
    }
    drop(c);
    drop(tx);
    let _ = writer.await;
}

impl Conn {
    fn authed(&self) -> Result<(Id, Id, Role), WireError> {
        match self.auth {
            Auth::Done { account, endpoint, role } => Ok((account, endpoint, role)),
            _ => Err(err("unauthorized", "authenticate first")),
        }
    }

    fn client(&self) -> Result<(Id, Id), WireError> {
        match self.authed()? {
            (a, e, Role::Client) => Ok((a, e)),
            _ => Err(err("forbidden", "only clients may do this")),
        }
    }

    async fn dispatch(&mut self, req: Request) -> Reply {
        match req {
            Request::Info => Ok(Response::Info {
                name: self.st.config.name.clone(),
                version: env!("CARGO_PKG_VERSION").into(),
                signup: self.st.config.signup.label().into(),
                has_accounts: self.st.db.has_accounts().map_err(internal)?,
            }),
            Request::CreateAccount { roster, backup_id, backup, signup_token } => self.create_account(roster, backup_id, backup, signup_token),
            Request::FetchBackup { backup_id } => match self.st.db.backup(&backup_id).map_err(internal)? {
                Some((account, backup)) => Ok(Response::Backup { account, backup }),
                None => Err(err("not_found", "no backup for this recovery kit")),
            },
            Request::Enrol { token, endpoint, sig_pk, kem_pk, mac, info_ct } => self.enrol(token, endpoint, sig_pk, kem_pk, mac, info_ct),
            Request::EnrolStatus { token } => self.enrol_status(&token),
            Request::Hello { account, endpoint } => self.hello(account, endpoint),
            Request::Auth { sig } => self.auth(&sig),
            Request::LinkOffer { link_id, endpoint, sig_pk, kem_pk, mac } => {
                if sig::VerifyingKey::from_bytes(&sig_pk).is_err() || volery_crypto::xwing::PublicKey::from_bytes(&kem_pk).is_err() {
                    return Err(err("invalid", "bad keys"));
                }
                self.st.db.create_link(&link_id, &endpoint, &sig_pk, &kem_pk, &mac).map_err(|_| err("conflict", "link id in use"))?;
                Ok(Response::Ok)
            }
            Request::LinkPoll { link_id } => match self.st.db.link(&link_id).map_err(internal)? {
                Some(l) if now() - l.created < LINK_TTL => Ok(Response::LinkResult { account: l.account, wrapped_keyring: l.wrapped }),
                _ => Err(err("not_found", "link expired or unknown")),
            },
            Request::Send { env } => self.send(env),
            Request::Ack { cursor } => {
                let (_, endpoint, _) = self.authed()?;
                self.st.db.ack(&endpoint, cursor).map_err(internal)?;
                Ok(Response::Ok)
            }
            Request::Sync { after } => self.sync(after),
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
                    return Err(err("not_found", "unknown account"));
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
                    _ => Err(err("not_found", "link expired or unknown")),
                }
            }
            Request::LinkComplete { link_id, wrapped_keyring } => {
                let (account, _) = self.client()?;
                let l = self.st.db.link(&link_id).map_err(internal)?.ok_or_else(|| err("not_found", "unknown link"))?;
                let (r, _) = self.st.roster(&account).ok_or_else(|| err("not_found", "no roster"))?;
                if r.entry(&l.endpoint).map(|e| e.role) != Some(Role::Client) {
                    return Err(err("invalid", "publish a roster containing the new client first"));
                }
                self.st.db.complete_link(&link_id, &account, &wrapped_keyring).map_err(internal)?;
                Ok(Response::Ok)
            }
            Request::UpdateBackup { backup_id, backup } => {
                let (account, _) = self.client()?;
                self.st.db.update_backup(&account, &backup_id, &backup).map_err(internal)?;
                Ok(Response::Ok)
            }
            Request::Presence => {
                let (account, _, _) = self.authed()?;
                Ok(Response::Presence { online: self.st.online_in(&account) })
            }
        }
    }

    fn create_account(&mut self, roster: SignedRoster, backup_id: Vec<u8>, backup: Vec<u8>, token: Option<String>) -> Reply {
        let allowed = match &self.st.config.signup {
            Signup::Open => true,
            Signup::First => !self.st.db.has_accounts().map_err(internal)?,
            Signup::Token(t) => token.as_deref() == Some(t.as_str()),
        };
        if !allowed {
            return Err(err("signup_closed", "this server is not accepting new accounts"));
        }
        if backup_id.len() != 32 || backup.len() > 64 * 1024 {
            return Err(err("invalid", "bad backup"));
        }
        let r = roster.verify_genesis(None).map_err(|e| err("invalid", e.to_string()))?;
        if r.live(Role::Client).count() != 1 || r.live(Role::Device).count() != 0 {
            return Err(err("invalid", "genesis roster must contain exactly one client"));
        }
        self.st.db.create_account(&r.account, &roster, &backup_id, &backup).map_err(|_| err("conflict", "account exists"))?;
        tracing::info!(account = %hex::encode(r.account), "account created");
        self.st.set_roster(r.account, r, roster);
        Ok(Response::Ok)
    }

    fn enrol(&mut self, token: String, endpoint: Id, sig_pk: Vec<u8>, kem_pk: Vec<u8>, mac: Vec<u8>, info_ct: Vec<u8>) -> Reply {
        let e = self.st.db.enrolment(&token).map_err(internal)?.ok_or_else(|| err("not_found", "unknown or expired token"))?;
        if e.expires < now() {
            return Err(err("not_found", "unknown or expired token"));
        }
        if e.endpoint.is_some_and(|id| id != endpoint) {
            return Err(err("conflict", "token already used by another device"));
        }
        if sig::VerifyingKey::from_bytes(&sig_pk).is_err() || volery_crypto::xwing::PublicKey::from_bytes(&kem_pk).is_err() || info_ct.len() > 4096 {
            return Err(err("invalid", "bad keys"));
        }
        self.st.db.fill_enrolment(&token, &endpoint, &sig_pk, &kem_pk, &mac, &info_ct).map_err(internal)?;
        self.st.push_clients(&e.account, Push::EnrolPending { token, endpoint, sig_pk, kem_pk, mac, info_ct }, None);
        Ok(Response::Ok)
    }

    fn enrol_status(&self, token: &str) -> Reply {
        let e = self.st.db.enrolment(token).map_err(internal)?.ok_or_else(|| err("not_found", "unknown token"))?;
        let approved = match (e.endpoint, self.st.roster(&e.account)) {
            (Some(ep), Some((r, _))) => r.entry(&ep).is_some_and(|x| x.role == Role::Device && x.sig_pk == e.sig_pk),
            _ => false,
        };
        if approved {
            Ok(Response::EnrolStatus { account: Some(e.account), roster: Some(self.st.db.rosters(&e.account).map_err(internal)?) })
        } else if e.expires < now() {
            Err(err("not_found", "token expired"))
        } else {
            Ok(Response::EnrolStatus { account: Some(e.account), roster: None })
        }
    }

    fn hello(&mut self, account: Id, endpoint: Id) -> Reply {
        let (r, _) = self.st.roster(&account).ok_or_else(|| err("unauthorized", "unknown account"))?;
        r.entry(&endpoint).ok_or_else(|| err("unauthorized", "unknown or revoked endpoint"))?;
        let nonce = volery_crypto::rng::random_array::<32>().map_err(internal)?.to_vec();
        self.auth = Auth::Challenged { account, endpoint, nonce: nonce.clone() };
        Ok(Response::Challenge { nonce, server_id: self.st.server_id })
    }

    fn auth(&mut self, signature: &[u8]) -> Reply {
        let Auth::Challenged { account, endpoint, ref nonce } = self.auth else {
            return Err(err("unauthorized", "say hello first"));
        };
        let (r, _) = self.st.roster(&account).ok_or_else(|| err("unauthorized", "unknown account"))?;
        let entry = r.entry(&endpoint).ok_or_else(|| err("unauthorized", "unknown or revoked endpoint"))?;
        let vk = sig::VerifyingKey::from_bytes(&entry.sig_pk).map_err(internal)?;
        let s = sig::Signature::from_bytes(signature).map_err(|_| err("unauthorized", "bad signature"))?;
        vk.verify("ws-auth", &auth_message(&self.st.server_id, nonce, &account, &endpoint), &s)
            .map_err(|_| err("unauthorized", "bad signature"))?;
        let role = entry.role;
        self.auth = Auth::Done { account, endpoint, role };
        self.st.register(endpoint, Online { account, role, tx: self.tx.clone(), kill: self.kill.clone() });
        tracing::debug!(endpoint = %hex::encode(endpoint), ?role, "authenticated");

        // Devices get their queued envelopes immediately; clients ask with Sync.
        if role == Role::Device {
            for (cursor, bytes) in self.st.db.inbox(&endpoint).map_err(internal)? {
                if let Ok(env) = Envelope::from_cbor(&bytes) {
                    let _ = self.tx.send(ServerFrame::Push { push: Push::Deliver { cursor, env } });
                }
            }
        } else {
            for (token, e) in self.st.db.pending_enrolments(&account).map_err(internal)? {
                if let Some(ep) = e.endpoint
                    && r.entry(&ep).is_none()
                {
                    let _ = self.tx.send(ServerFrame::Push {
                        push: Push::EnrolPending { token, endpoint: ep, sig_pk: e.sig_pk, kem_pk: e.kem_pk, mac: e.mac, info_ct: e.info_ct },
                    });
                }
            }
        }
        Ok(Response::Ok)
    }

    fn send(&mut self, env: Envelope) -> Reply {
        let (account, endpoint, _) = self.authed()?;
        let h = &env.header;
        if h.account != account || h.from != endpoint {
            return Err(err("forbidden", "envelope account/sender mismatch"));
        }
        let (r, _) = self.st.roster(&account).ok_or_else(|| err("unauthorized", "no roster"))?;
        // The server checks signatures too, so it never stores or forwards forgeries.
        let vk = r.verifying_key(&endpoint).map_err(|_| err("unauthorized", "revoked"))?;
        volery_protocol::verify(&env, &vk).map_err(|_| err("invalid", "bad envelope signature"))?;
        if h.to.endpoints.iter().any(|e| r.entry(e).is_none()) {
            return Err(err("invalid", "unknown recipient"));
        }
        let bytes = env.to_cbor();
        if bytes.len() > MAX_FRAME {
            return Err(err("too_large", "envelope too large"));
        }
        let recipients: Vec<Id> = h.to.endpoints.iter().copied().filter(|e| e != &endpoint).collect();
        // Ephemeral envelopes (status updates) go to whoever is online and are never stored.
        let cursor = if h.to.ephemeral { 0 } else { self.st.db.append(&account, &bytes, h.to.clients, &recipients).map_err(internal)? };
        let push = Push::Deliver { cursor, env: env.clone() };
        for e in &recipients {
            self.st.push_to(e, push.clone());
        }
        if env.header.to.clients {
            // Clients already listed explicitly got it above.
            for c in r.live(Role::Client) {
                if !recipients.contains(&c.id) {
                    self.st.push_to_except(&c.id, push.clone(), &self.tx);
                }
            }
        }
        Ok(Response::Sent { cursor })
    }

    fn sync(&mut self, mut after: u64) -> Reply {
        let (account, _) = self.client()?;
        loop {
            let batch = self.st.db.client_log(&account, after, 500).map_err(internal)?;
            if batch.is_empty() {
                return Ok(Response::SyncDone { cursor: after });
            }
            for (cursor, bytes) in batch {
                after = cursor;
                if let Ok(env) = Envelope::from_cbor(&bytes) {
                    let _ = self.tx.send(ServerFrame::Push { push: Push::Deliver { cursor, env } });
                }
            }
        }
    }

    fn publish_roster(&mut self, account: Id, signed: SignedRoster) -> Reply {
        let (prev, prev_signed) = self.st.roster(&account).ok_or_else(|| err("not_found", "no roster"))?;
        let next = signed.verify_successor(&prev_signed, &prev).map_err(|e| err("invalid", e.to_string()))?;
        self.st.db.append_roster(&account, next.version, &signed).map_err(|_| err("conflict", "roster version already exists"))?;
        let revoked: Vec<Id> = next.entries.iter().filter(|e| e.revoked).map(|e| e.id).collect();
        self.st.set_roster(account, next, signed.clone());
        self.st.push_all(&account, Push::Roster { roster: signed });
        for id in revoked {
            self.st.kick(&id);
        }
        Ok(Response::Ok)
    }
}
