//! One WebSocket connection: authentication, then request handling.

use std::{sync::Arc, time::Instant};

use axum::extract::ws::{Message, WebSocket};
use futures_util::{SinkExt, StreamExt};
use tokio::sync::{Notify, mpsc};
use volery_crypto::sig;
use volery_protocol::{
    Envelope, Id, Kind,
    roster::{Role, SignedRoster},
    wire::{ClientFrame, Push, Request, Response, ServerFrame, SessionMeta, WireError, auth_message},
};

use crate::{
    db::{StoreError, now},
    state::{OUTBOX, Online, Outbox, Shared, Signup},
};

/// Max envelope size accepted (bytes of CBOR).
pub const MAX_FRAME: usize = 4 * 1024 * 1024;
/// DESIGN.md §6.5: one-time, 15 minutes.
const ENROL_TTL: i64 = 15 * 60;
const LINK_TTL: i64 = 900;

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
    tx: Outbox,
    kill: Arc<Notify>,
    auth: Auth,
    /// Pushes produced while handling a request, sent before its reply.
    queued: Vec<ServerFrame>,
}

pub async fn handle(socket: WebSocket, st: Shared) {
    let (mut sink, mut stream) = socket.split();
    let (tx, mut rx) = mpsc::channel::<ServerFrame>(OUTBOX);
    let kill = Arc::new(Notify::new());

    let writer = tokio::spawn(async move {
        while let Some(f) = rx.recv().await {
            if sink.send(Message::Binary(f.encode().into())).await.is_err() {
                break;
            }
        }
        let _ = sink.close().await;
    });

    let mut c = Conn { st, tx: tx.clone(), kill: kill.clone(), auth: Auth::None, queued: Vec::new() };
    let mut bucket = Bucket { tokens: RATE_ANON.1, at: Instant::now() };
    let mut rejected = 0u32;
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
                let rate = if matches!(c.auth, Auth::Done { .. }) { RATE_AUTHED } else { RATE_ANON };
                let result = if bucket.take(rate) {
                    rejected = 0;
                    blocking(|| c.dispatch(frame.msg))
                } else {
                    rejected += 1;
                    if rejected > MAX_REJECTED {
                        tracing::debug!("client ignores rate limits, closing");
                        break;
                    }
                    Err(err("rate_limited", "too many requests; slow down"))
                };
                // Waiting here (not dropping) applies backpressure to this client only.
                let mut closed = false;
                for f in c.queued.drain(..) {
                    closed |= tx.send(f).await.is_err();
                }
                if closed || tx.send(ServerFrame::Reply { rid: frame.rid, result }).await.is_err() {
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

    fn queue(&mut self, push: Push) {
        self.queued.push(ServerFrame::Push { push });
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
            }),
            Request::RegisterPush { endpoint: url } => {
                let (account, client) = self.client()?;
                let secure = url.starts_with("https://") || (self.st.config.allow_insecure_push && url.starts_with("http://"));
                if !secure || volery_push::origin(&url).is_none() || url.len() > 2048 {
                    return Err(err("invalid", "push endpoints must be https:// URLs"));
                }
                if self.st.db.add_push_endpoint(&account, &client, &url).map_err(internal)? > 50 {
                    self.st.db.remove_push_endpoint(&account, &url).map_err(internal)?;
                    return Err(err("too_many", "too many push subscriptions on this account"));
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
                let (r, _) = self.st.roster(&account).ok_or_else(|| err("not_found", "no roster"))?;
                if !r.is_admin(&endpoint) {
                    return Err(err("forbidden", "only admins can change retention"));
                }
                self.st.db.set_retention_days(&account, days.min(36_500)).map_err(internal)?;
                Ok(Response::Ok)
            }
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
            Request::ListSessions { before, limit } => self.list_sessions(before, limit),
            Request::GetRecords { session, before, limit } => self.get_records(session, before, limit),
            Request::GetSlots => {
                let (account, _) = self.client()?;
                Ok(Response::Slots { slots: self.st.db.slots(&account).map_err(internal)?.iter().filter_map(|b| Envelope::from_cbor(b).ok()).collect() })
            }
            Request::DeleteSession { session } => {
                let (account, endpoint) = self.client()?;
                let (r, _) = self.st.roster(&account).ok_or_else(|| err("not_found", "no roster"))?;
                if !r.is_admin(&endpoint) {
                    return Err(err("forbidden", "only admins can delete history"));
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
            return Err(err("invalid", "genesis roster must contain exactly one client and the recovery key"));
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
        if !self.st.register(endpoint, Online { account, role, tx: self.tx.clone(), kill: self.kill.clone() }) {
            self.auth = Auth::None;
            return Err(err("too_many_connections", "this endpoint has too many open connections"));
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
            for (cursor, bytes) in self.st.db.inbox(&endpoint).map_err(internal)? {
                if let Ok(env) = Envelope::from_cbor(&bytes) {
                    self.queue(Push::Deliver { cursor, index: None, env });
                }
            }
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
            return Err(err("forbidden", "envelope account/sender mismatch"));
        }
        let (r, _) = self.st.roster(&account).ok_or_else(|| err("unauthorized", "no roster"))?;
        // The server checks signatures too, so it never stores or forwards forgeries.
        let vk = r.verifying_key(&endpoint).map_err(|_| err("unauthorized", "revoked"))?;
        volery_protocol::verify(&env, &vk).map_err(|_| err("invalid", "bad envelope signature"))?;
        if h.to.endpoints.iter().any(|e| r.entry(e).is_none()) {
            return Err(err("invalid", "unknown recipient"));
        }
        if h.kind.in_session_log() != h.session.is_some() && h.kind != Kind::Live {
            return Err(err("invalid", "session envelopes need a session; others mustn't have one"));
        }
        if matches!(h.kind, Kind::Live) && h.session.is_none() {
            return Err(err("invalid", "live envelopes belong to a session"));
        }
        if (h.kind == Kind::Slot) != h.slot.is_some() {
            return Err(err("invalid", "slot name missing or misplaced"));
        }
        if h.slot.as_deref().is_some_and(|n| n.starts_with("policy:")) && role != Role::Client {
            return Err(err("forbidden", "only browsers set device policy"));
        }
        if matches!(h.kind, Kind::Rpc) && role != Role::Client {
            return Err(err("forbidden", "only clients send requests"));
        }
        let bytes = env.to_cbor();
        if bytes.len() > MAX_FRAME {
            return Err(err("too_large", "envelope too large"));
        }
        if h.kind.stored() && !self.st.reserve(&account, bytes.len() as u64) {
            return Err(err("quota", "this account's storage is full; delete old sessions or upgrade"));
        }
        let recipients: Vec<Id> = h.to.endpoints.iter().copied().filter(|e| e != &endpoint).collect();
        let store_err = |e: StoreError| match e {
            StoreError::Duplicate => err("duplicate", "envelope id already used"),
            StoreError::NoSession => err("not_found", "unknown session"),
            StoreError::SessionExists => err("conflict", "session already exists"),
            StoreError::Db(e) => internal(e),
        };
        let (cursor, index) = match h.kind {
            Kind::Open | Kind::Record | Kind::Rekey => {
                let kind = match h.kind {
                    Kind::Open => "open",
                    Kind::Record => "record",
                    _ => "rekey",
                };
                let session = h.session.expect("checked");
                if h.kind != Kind::Open {
                    // Only the session's device, its opener's side (clients) or the orchestrator that opened it may write.
                    if let Some((acc, _, _)) = self.st.db.session_owner(&session).map_err(internal)?
                        && acc != account
                    {
                        return Err(err("forbidden", "session belongs to another account"));
                    }
                }
                let device = if h.kind == Kind::Open { h.to.endpoints.first().copied() } else { None };
                let (c, i) = self.st.db.append_session(&account, &h.id, &session, kind, device, &recipients, &bytes).map_err(store_err)?;
                (c, Some(i))
            }
            Kind::Direct => (self.st.db.append_direct(&account, &h.id, h.to.clients, &recipients, &bytes).map_err(store_err)?, None),
            Kind::Slot => {
                self.st.db.put_slot(&account, &endpoint, h.slot.as_deref().unwrap_or_default(), &bytes).map_err(internal)?;
                (0, None)
            }
            Kind::Live | Kind::Rpc | Kind::RpcReply => (0, None),
        };
        let push = Push::Deliver { cursor, index, env: env.clone() };
        for e in &recipients {
            self.st.push_to(e, push.clone());
        }
        if h.to.clients {
            for c in r.live(Role::Client) {
                if !recipients.contains(&c.id) {
                    self.st.push_to_except(&c.id, push.clone(), &self.tx);
                }
            }
        }
        Ok(Response::Sent { cursor: index.unwrap_or(cursor) })
    }

    /// Relays a device's encrypted notification to a browser's push service.
    fn send_push(&mut self, url: String, body: Vec<u8>, urgency: String, topic: Option<String>) -> Reply {
        let (account, device, role) = self.authed()?;
        if role != Role::Device {
            return Err(err("forbidden", "only devices send notifications"));
        }
        let vapid_ok = self.st.vapid.is_some();
        // Only to endpoints a current browser of this account registered: no open relay.
        let client = self.st.db.push_endpoint_client(&account, &url).map_err(internal)?.ok_or_else(|| err("not_found", "unknown push endpoint"))?;
        let (r, _) = self.st.roster(&account).ok_or_else(|| err("unauthorized", "no roster"))?;
        if r.entry(&client).is_none() || !vapid_ok {
            return Err(err("not_found", "push endpoint no longer valid"));
        }
        if body.len() > 4096 || !self.st.push_allowed(&device) {
            return Err(err("rate_limited", "too many or too large notifications"));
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
            match volery_net::http::request(&req, std::time::Duration::from_secs(30)).await {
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

    fn sync(&mut self, mut after: u64) -> Reply {
        let (account, _) = self.client()?;
        loop {
            let batch = self.st.db.client_directs(&account, after, 500).map_err(internal)?;
            if batch.is_empty() {
                return Ok(Response::SyncDone { cursor: after });
            }
            for (cursor, bytes) in batch {
                after = cursor;
                if let Ok(env) = Envelope::from_cbor(&bytes) {
                    self.queue(Push::Deliver { cursor, index: None, env });
                }
            }
        }
    }

    fn list_sessions(&self, before: Option<u64>, limit: u32) -> Reply {
        let (account, _) = self.client()?;
        let rows = self.st.db.list_sessions(&account, before, limit.clamp(1, 500)).map_err(internal)?;
        let sessions = rows
            .into_iter()
            .filter_map(|r| {
                Some(SessionMeta { session: r.id, device: r.device, created: r.created, updated: r.updated, count: r.count, open: Envelope::from_cbor(&r.open).ok()? })
            })
            .collect();
        Ok(Response::Sessions { sessions })
    }

    fn get_records(&self, session: Id, before: Option<u64>, limit: u32) -> Reply {
        let (account, endpoint, role) = self.authed()?;
        let (acc, device, count) = self.st.db.session_owner(&session).map_err(internal)?.ok_or_else(|| err("not_found", "unknown session"))?;
        if acc != account || (role == Role::Device && device != Some(endpoint)) {
            return Err(err("forbidden", "not your session"));
        }
        let (page, keys) = self.st.db.records(&session, before, limit.clamp(1, 1000)).map_err(internal)?;
        Ok(Response::Records {
            records: page.into_iter().filter_map(|(i, b)| Some((i, Envelope::from_cbor(&b).ok()?))).collect(),
            keys: keys.into_iter().filter_map(|b| Envelope::from_cbor(&b).ok()).collect(),
            count,
        })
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
