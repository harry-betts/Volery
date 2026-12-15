//! Browser bindings for the Volery client core.
//!
//! Runs inside a Web Worker (`ui/src/core/worker.ts`). The design is
//! "sans-IO": the worker owns the WebSocket and storage; this module owns all
//! keys, verification and encryption. The worker passes raw frames in and gets
//! encoded frames and decrypted events back.

#![forbid(unsafe_code)]

mod frames;

use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use volery_core::{
    Id,
    account::{self, LinkCode},
    join::{self, JoinCode},
    keys::{Identity, Keyring},
    session::{self, Received, Session, Unwrapper},
};
use volery_crypto::{fingerprint, rng, sig, wrap, xwing};
use volery_protocol::{
    Envelope, Kind, Payload, Recipients,
    payload::{TaskGrantBody, TaskSpec},
    roster::{Role, Roster, SignedRoster},
    wire::{ClientFrame, Request, auth_message},
};
use wasm_bindgen::prelude::*;

pub use frames::decode_server_frame;

fn js<E: std::fmt::Display>(e: E) -> JsError {
    JsError::new(&e.to_string())
}

fn to_js<T: Serialize>(v: &T) -> Result<JsValue, JsError> {
    Ok(v.serialize(&serde_wasm_bindgen::Serializer::json_compatible())?)
}

fn id(hex: &str) -> Result<Id, JsError> {
    volery_core::id_from_hex(hex).map_err(js)
}

fn hex(id: &Id) -> String {
    volery_core::id_hex(id)
}

fn frame(rid: u32, msg: Request) -> Vec<u8> {
    ClientFrame { rid, msg }.encode()
}

fn cbor<T: Serialize>(v: &T) -> Vec<u8> {
    let mut out = Vec::new();
    ciborium::into_writer(v, &mut out).expect("in-memory");
    out
}

fn uncbor<T: for<'de> Deserialize<'de>>(b: &[u8]) -> Result<T, JsError> {
    ciborium::from_reader(b).map_err(js)
}

#[derive(Serialize, Deserialize)]
struct Stored {
    #[serde(with = "serde_bytes")]
    keyring: Vec<u8>,
    #[serde(with = "serde_bytes")]
    identity: Vec<u8>,
}

/// One browser profile's view of the account.
#[wasm_bindgen]
pub struct Client {
    keyring: Keyring,
    me: Identity,
    chain: Vec<SignedRoster>,
    roster: Option<Roster>,
    sessions: HashMap<Id, Session>,
    join_codes: HashMap<String, JoinCode>,
    pending: Option<(Roster, SignedRoster)>,
    /// Set right after account creation until the server confirms.
    genesis: Option<(Vec<u8>, Vec<u8>, SignedRoster)>,
    recovery_kit: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct EndpointView {
    id: String,
    role: &'static str,
    name: String,
    orchestrator_host: bool,
    revoked: bool,
    added_at: u64,
    safety_code: String,
    is_me: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RosterView {
    version: u64,
    account: String,
    endpoints: Vec<EndpointView>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Event {
    /// "session" | "direct"
    kind: &'static str,
    session: Option<String>,
    envelope_id: String,
    from: String,
    from_role: &'static str,
    /// Session's device (first endpoint recipient), for sessions.
    device: Option<String>,
    is_open: bool,
    mine: bool,
    /// Sender's timestamp, Unix ms.
    ts: u64,
    payload: Payload,
}

#[wasm_bindgen]
impl Client {
    /// New account with this browser as its first client.
    #[wasm_bindgen(js_name = create)]
    pub fn create(client_name: &str) -> Result<Client, JsError> {
        let a = account::create_account(client_name).map_err(js)?;
        Ok(Client {
            roster: Some(a.roster.clone()),
            chain: vec![a.signed.clone()],
            genesis: Some((a.backup_id.clone(), a.backup.clone(), a.signed.clone())),
            recovery_kit: Some(a.recovery_kit.to_string()),
            keyring: a.keyring,
            me: a.identity,
            sessions: HashMap::new(),
            join_codes: HashMap::new(),
            pending: None,
        })
    }

    /// Restores from [`export`](Self::export) output.
    #[wasm_bindgen(js_name = load)]
    pub fn load(bytes: &[u8]) -> Result<Client, JsError> {
        let s: Stored = uncbor(bytes)?;
        Ok(Client {
            keyring: Keyring::import(&s.keyring).map_err(js)?,
            me: Identity::import(&s.identity).map_err(js)?,
            chain: vec![],
            roster: None,
            sessions: HashMap::new(),
            join_codes: HashMap::new(),
            pending: None,
            genesis: None,
            recovery_kit: None,
        })
    }

    /// Secrets for local storage (the worker encrypts them at rest).
    pub fn export(&self) -> Vec<u8> {
        cbor(&Stored { keyring: self.keyring.export(), identity: self.me.export() })
    }

    #[wasm_bindgen(js_name = accountId)]
    pub fn account_id(&self) -> String {
        hex(&self.keyring.account)
    }

    #[wasm_bindgen(js_name = endpointId)]
    pub fn endpoint_id(&self) -> String {
        hex(&self.me.id)
    }

    #[wasm_bindgen(js_name = safetyCode)]
    pub fn safety_code(&self) -> String {
        self.me.safety_code()
    }

    /// Recovery kit text, available once right after `create`.
    #[wasm_bindgen(js_name = takeRecoveryKit)]
    pub fn take_recovery_kit(&mut self) -> Option<String> {
        self.recovery_kit.take()
    }

    // ---- frames ------------------------------------------------------------

    #[wasm_bindgen(js_name = frameCreateAccount)]
    pub fn frame_create_account(&self, rid: u32, signup_token: Option<String>) -> Result<Vec<u8>, JsError> {
        let (backup_id, backup, roster) = self.genesis.clone().ok_or_else(|| JsError::new("not a new account"))?;
        Ok(frame(rid, Request::CreateAccount { roster, backup_id, backup, signup_token }))
    }

    #[wasm_bindgen(js_name = accountCreated)]
    pub fn account_created(&mut self) {
        self.genesis = None;
    }

    #[wasm_bindgen(js_name = frameHello)]
    pub fn frame_hello(&self, rid: u32) -> Vec<u8> {
        frame(rid, Request::Hello { account: self.keyring.account, endpoint: self.me.id })
    }

    #[wasm_bindgen(js_name = frameAuth)]
    pub fn frame_auth(&self, rid: u32, nonce: &[u8], server_id: &[u8]) -> Result<Vec<u8>, JsError> {
        let sid: Id = server_id.try_into().map_err(|_| JsError::new("bad server id"))?;
        let s = self.me.sig.sign("ws-auth", &auth_message(&sid, nonce, &self.keyring.account, &self.me.id)).map_err(js)?;
        Ok(frame(rid, Request::Auth { sig: s.as_bytes().to_vec() }))
    }

    #[wasm_bindgen(js_name = frameSimple)]
    /// `kind`: info | get_roster | create_enrol_token | presence.
    pub fn frame_simple(rid: u32, kind: &str) -> Result<Vec<u8>, JsError> {
        let msg = match kind {
            "info" => Request::Info,
            "get_roster" => Request::GetRoster,
            "create_enrol_token" => Request::CreateEnrolToken,
            "presence" => Request::Presence,
            _ => return Err(JsError::new("unknown frame kind")),
        };
        Ok(frame(rid, msg))
    }

    #[wasm_bindgen(js_name = frameSync)]
    pub fn frame_sync(rid: u32, after: f64) -> Vec<u8> {
        frame(rid, Request::Sync { after: after as u64 })
    }

    #[wasm_bindgen(js_name = frameSend)]
    pub fn frame_send(rid: u32, envelope: &[u8]) -> Result<Vec<u8>, JsError> {
        Ok(frame(rid, Request::Send { env: Envelope::from_cbor(envelope).map_err(js)? }))
    }

    // ---- roster --------------------------------------------------------------

    /// Verifies and adopts a roster chain (oldest first, each CBOR-encoded).
    #[wasm_bindgen(js_name = applyChain)]
    pub fn apply_chain(&mut self, chain: Vec<js_sys::Uint8Array>) -> Result<JsValue, JsError> {
        let chain: Vec<SignedRoster> = chain.iter().map(|b| uncbor(&b.to_vec())).collect::<Result<_, _>>()?;
        let r = SignedRoster::verify_chain(&chain, Some(&self.keyring.ark_fingerprint())).map_err(js)?;
        if r.account != self.keyring.account {
            return Err(JsError::new("roster belongs to a different account"));
        }
        if let Some(cur) = &self.roster
            && r.version < cur.version
        {
            return Err(JsError::new("server offered an older roster"));
        }
        self.roster = Some(r);
        self.chain = chain;
        self.roster_view()
    }

    /// Adopts a single pushed roster update.
    #[wasm_bindgen(js_name = applyRoster)]
    pub fn apply_roster(&mut self, signed: &[u8]) -> Result<JsValue, JsError> {
        let s: SignedRoster = uncbor(signed)?;
        let (Some(prev), Some(prev_s)) = (&self.roster, self.chain.last()) else { return Err(JsError::new("no roster yet")) };
        if s == *prev_s {
            return self.roster_view();
        }
        let r = s.verify_successor(prev_s, prev).map_err(js)?;
        self.roster = Some(r);
        self.chain.push(s);
        self.roster_view()
    }

    #[wasm_bindgen(js_name = rosterView)]
    pub fn roster_view(&self) -> Result<JsValue, JsError> {
        let r = self.roster.as_ref().ok_or_else(|| JsError::new("no roster yet"))?;
        let endpoints = r
            .entries
            .iter()
            .map(|e| EndpointView {
                id: hex(&e.id),
                role: match e.role {
                    Role::Client => "client",
                    Role::Device => "device",
                },
                name: account::open_name(&self.keyring.ask, &r.account, &e.id, &e.name_ct).unwrap_or_else(|_| "(unnamed)".into()),
                orchestrator_host: e.orchestrator_host,
                revoked: e.revoked,
                added_at: e.added_at,
                safety_code: fingerprint::display_code(&fingerprint::fingerprint("sig", &e.sig_pk)),
                is_me: e.id == self.me.id,
            })
            .collect();
        to_js(&RosterView { version: r.version, account: hex(&r.account), endpoints })
    }

    fn propose(&mut self, rid: u32, edit: impl FnOnce(&mut Roster)) -> Result<Vec<u8>, JsError> {
        let (prev, prev_s) = (self.roster.as_ref().ok_or_else(|| JsError::new("no roster"))?, self.chain.last().ok_or_else(|| JsError::new("no roster"))?);
        let (r, s) = account::next_roster(&self.keyring, prev_s, prev, edit).map_err(js)?;
        self.pending = Some((r, s.clone()));
        Ok(frame(rid, Request::PublishRoster { roster: s }))
    }

    /// Call after the server accepted the last proposed roster.
    #[wasm_bindgen(js_name = commitRoster)]
    pub fn commit_roster(&mut self) -> Result<JsValue, JsError> {
        if let Some((r, s)) = self.pending.take() {
            self.roster = Some(r);
            self.chain.push(s);
        }
        self.roster_view()
    }

    #[wasm_bindgen(js_name = discardRoster)]
    pub fn discard_roster(&mut self) {
        self.pending = None;
    }

    #[wasm_bindgen(js_name = frameRename)]
    pub fn frame_rename(&mut self, rid: u32, endpoint: &str, name: &str) -> Result<Vec<u8>, JsError> {
        let eid = id(endpoint)?;
        let ct = account::seal_name(&self.keyring.ask, &self.keyring.account, &eid, name).map_err(js)?;
        self.propose(rid, |r| {
            if let Some(e) = r.entries.iter_mut().find(|e| e.id == eid) {
                e.name_ct = ct;
            }
        })
    }

    #[wasm_bindgen(js_name = frameRevoke)]
    pub fn frame_revoke(&mut self, rid: u32, endpoint: &str) -> Result<Vec<u8>, JsError> {
        let eid = id(endpoint)?;
        if eid == self.me.id {
            return Err(JsError::new("you can't remove the browser you're using"));
        }
        self.propose(rid, |r| {
            if let Some(e) = r.entries.iter_mut().find(|e| e.id == eid) {
                e.revoked = true;
                e.orchestrator_host = false;
            }
        })
    }

    /// Makes `endpoint` the only orchestrator host (empty string: none).
    #[wasm_bindgen(js_name = frameSetOrchestrator)]
    pub fn frame_set_orchestrator(&mut self, rid: u32, endpoint: &str) -> Result<Vec<u8>, JsError> {
        let eid = if endpoint.is_empty() { None } else { Some(id(endpoint)?) };
        self.propose(rid, |r| {
            for e in r.entries.iter_mut() {
                e.orchestrator_host = Some(e.id) == eid && e.role == Role::Device && !e.revoked;
            }
        })
    }

    // ---- devices ---------------------------------------------------------------

    /// Builds the join code for an enrolment token (remembers the pairing secret).
    #[wasm_bindgen(js_name = makeJoinCode)]
    pub fn make_join_code(&mut self, server: &str, token: &str) -> Result<String, JsError> {
        let code = JoinCode::new(server, token, self.keyring.ark_fingerprint()).map_err(js)?;
        let s = code.encode();
        self.join_codes.insert(token.to_owned(), code);
        Ok(s)
    }

    /// Checks a pending enrolment came from the machine that ran our command.
    /// Returns `{hostname, os, safetyCode}`; errors if it didn't.
    #[wasm_bindgen(js_name = verifyEnrolment)]
    pub fn verify_enrolment(&self, token: &str, endpoint: &str, sig_pk: &[u8], kem_pk: &[u8], mac: &[u8], info_ct: &[u8]) -> Result<JsValue, JsError> {
        let code = self.join_codes.get(token).ok_or_else(|| JsError::new("this enrolment wasn't started from this browser"))?;
        let h = join::verify_enrolment(code, &id(endpoint)?, sig_pk, kem_pk, mac, info_ct).map_err(js)?;
        #[derive(Serialize)]
        #[serde(rename_all = "camelCase")]
        struct V {
            hostname: String,
            os: String,
            safety_code: String,
        }
        to_js(&V { hostname: h.hostname, os: h.os, safety_code: fingerprint::display_code(&fingerprint::fingerprint("sig", sig_pk)) })
    }

    /// Approves a verified enrolment: proposes a roster adding the device.
    #[wasm_bindgen(js_name = frameApproveDevice)]
    #[allow(clippy::too_many_arguments)]
    pub fn frame_approve_device(&mut self, rid: u32, token: &str, endpoint: &str, sig_pk: &[u8], kem_pk: &[u8], mac: &[u8], info_ct: &[u8], name: &str) -> Result<Vec<u8>, JsError> {
        let code = self.join_codes.get(token).ok_or_else(|| JsError::new("unknown enrolment"))?;
        let eid = id(endpoint)?;
        join::verify_enrolment(code, &eid, sig_pk, kem_pk, mac, info_ct).map_err(js)?;
        let entry = account::entry_for(&self.keyring, Role::Device, eid, sig_pk.to_vec(), kem_pk.to_vec(), name).map_err(js)?;
        self.propose(rid, |r| r.entries.push(entry))
    }

    // ---- sessions ----------------------------------------------------------------

    /// Opens a session on `device`. Returns `{session, envelope}`.
    #[wasm_bindgen(js_name = openSession)]
    pub fn open_session(&mut self, device: &str, agent: &str, cwd: &str, title: Option<String>, prompt: &str, task: JsValue) -> Result<JsValue, JsError> {
        let roster = self.roster.as_ref().ok_or_else(|| JsError::new("no roster"))?;
        let dev = id(device)?;
        let mut task: Option<TaskSpec> = if task.is_null() || task.is_undefined() { None } else { Some(serde_wasm_bindgen::from_value(task)?) };
        // Sign the task grant: which devices this host may use, until when (ADR 0005).
        if let Some(t) = task.as_mut() {
            let body = TaskGrantBody {
                task_id: t.task_id.clone(),
                host: hex(&dev),
                devices: t.devices.iter().map(|d| d.id.clone()).collect(),
                expires_at: volery_core::now_ms() / 1000 + u64::from(t.max_minutes) * 60,
            };
            t.grant = Some(volery_core::grant::sign(&self.me, &body).map_err(js)?);
        }
        let sid = volery_core::new_id().map_err(js)?;
        let mut s = Session::create(self.keyring.account, sid, Recipients::endpoint_and_clients(dev)).map_err(js)?;
        let p = Payload::SessionOpen { agent: agent.into(), cwd: cwd.into(), title, prompt: prompt.into(), origin: None, task };
        let env = s.seal_open(&self.me, &p, &session::targets(roster, &[dev]).map_err(js)?).map_err(js)?;
        self.sessions.insert(sid, s);
        #[derive(Serialize)]
        struct R {
            session: String,
            #[serde(with = "serde_bytes")]
            envelope: Vec<u8>,
            /// The task as sent (with its signed grant), for showing locally.
            task: Option<TaskSpec>,
        }
        let task = match &p {
            Payload::SessionOpen { task, .. } => task.clone(),
            _ => None,
        };
        Ok(R { session: hex(&sid), envelope: env.to_cbor(), task }.serialize(&serde_wasm_bindgen::Serializer::new().serialize_maps_as_objects(true))?)
    }

    /// Seals `payload` (a `Payload` object) into an existing session. Returns envelope bytes.
    #[wasm_bindgen(js_name = sealInSession)]
    pub fn seal_in_session(&mut self, session: &str, payload: JsValue) -> Result<Vec<u8>, JsError> {
        let p: Payload = serde_wasm_bindgen::from_value(payload)?;
        let s = self.sessions.get_mut(&id(session)?).ok_or_else(|| JsError::new("unknown session"))?;
        Ok(s.seal(&self.me, &p).map_err(js)?.to_cbor())
    }

    /// Seals a policy update for `device`. Returns envelope bytes.
    #[wasm_bindgen(js_name = sealPolicy)]
    pub fn seal_policy(&self, device: &str, policy: JsValue) -> Result<Vec<u8>, JsError> {
        let roster = self.roster.as_ref().ok_or_else(|| JsError::new("no roster"))?;
        let dev = id(device)?;
        let p = Payload::PolicyUpdate { policy: serde_wasm_bindgen::from_value(policy)? };
        let env = session::seal_direct(self.keyring.account, &self.me, Recipients::endpoint_and_clients(dev), Kind::Policy, &session::targets(roster, &[dev]).map_err(js)?, &p)
            .map_err(js)?;
        Ok(env.to_cbor())
    }

    /// Verifies and decrypts a delivered envelope. Returns an event object, or
    /// `null` for duplicates. Throws if the envelope fails verification.
    pub fn receive(&mut self, envelope: &[u8]) -> Result<JsValue, JsError> {
        let env = Envelope::from_cbor(envelope).map_err(js)?;
        let roster = self.roster.as_ref().ok_or_else(|| JsError::new("no roster"))?;
        let from_role = match roster.entry(&env.header.from).map(|e| e.role) {
            Some(Role::Client) => "client",
            Some(Role::Device) => "device",
            None => return Err(JsError::new("sender is not in the roster (or was removed)")),
        };
        let unwrap = Unwrapper::Account(self.keyring.all_akks().collect());
        let h = &env.header;
        let mine = h.from == self.me.id;
        let (kind, payload, is_open) = match h.session {
            None => ("direct", session::open_direct(&env, &unwrap, roster).map_err(js)?.1, false),
            Some(sid) => {
                if let Some(s) = self.sessions.get_mut(&sid) {
                    match s.receive(&env, &unwrap, roster).map_err(js)? {
                        Received::New(p) => ("session", p, h.kind == Kind::Open),
                        Received::Duplicate => return Ok(JsValue::NULL),
                    }
                } else if h.kind == Kind::Open {
                    let recipients = Recipients { endpoints: h.to.endpoints.clone(), clients: true, ephemeral: false };
                    let (s, p) = Session::join(&env, &unwrap, roster, recipients).map_err(js)?;
                    self.sessions.insert(sid, s);
                    ("session", p, true)
                } else {
                    return Err(JsError::new("message for a session whose start we never saw"));
                }
            }
        };
        let device = h.session.and(h.to.endpoints.first().map(hex));
        to_js(&Event {
            kind,
            session: h.session.map(|s| hex(&s)),
            envelope_id: hex(&h.id),
            from: hex(&h.from),
            from_role,
            device,
            is_open,
            mine,
            ts: h.ts,
            payload,
        })
    }

    // ---- linking another browser (existing side) -----------------------------------

    #[wasm_bindgen(js_name = frameLinkGet)]
    pub fn frame_link_get(rid: u32, code: &str) -> Result<Vec<u8>, JsError> {
        let c = LinkCode::decode(code).map_err(js)?;
        Ok(frame(rid, Request::LinkGet { link_id: c.link_id }))
    }

    /// Verifies the new browser's offer and proposes a roster including it.
    #[wasm_bindgen(js_name = frameApproveLink)]
    pub fn frame_approve_link(&mut self, rid: u32, code: &str, endpoint: &str, sig_pk: &[u8], kem_pk: &[u8], mac: &[u8], name: &str) -> Result<Vec<u8>, JsError> {
        let c = LinkCode::decode(code).map_err(js)?;
        let eid = id(endpoint)?;
        c.verify(&eid, sig_pk, kem_pk, mac).map_err(|_| JsError::new("that code doesn't match the browser asking to join"))?;
        let entry = account::entry_for(&self.keyring, Role::Client, eid, sig_pk.to_vec(), kem_pk.to_vec(), name).map_err(js)?;
        self.propose(rid, |r| r.entries.push(entry))
    }

    /// After the roster is committed: hand the keyring to the new browser.
    #[wasm_bindgen(js_name = frameLinkComplete)]
    pub fn frame_link_complete(&self, rid: u32, code: &str, kem_pk: &[u8]) -> Result<Vec<u8>, JsError> {
        let c = LinkCode::decode(code).map_err(js)?;
        let wrapped = account::wrap_keyring_for(&self.keyring, &c.link_id, kem_pk).map_err(js)?;
        Ok(frame(rid, Request::LinkComplete { link_id: c.link_id, wrapped_keyring: wrapped }))
    }
}

/// A browser asking to join an existing account (new side of linking).
#[wasm_bindgen]
pub struct LinkRequest {
    code: LinkCode,
    me: Identity,
}

#[wasm_bindgen]
impl LinkRequest {
    #[wasm_bindgen(constructor)]
    pub fn new() -> Result<LinkRequest, JsError> {
        Ok(LinkRequest { code: LinkCode::generate().map_err(js)?, me: Identity::generate().map_err(js)? })
    }

    /// Code to type or scan on an existing browser.
    pub fn code(&self) -> String {
        self.code.encode()
    }

    #[wasm_bindgen(js_name = safetyCode)]
    pub fn safety_code(&self) -> String {
        self.me.safety_code()
    }

    #[wasm_bindgen(js_name = frameOffer)]
    pub fn frame_offer(&self, rid: u32) -> Result<Vec<u8>, JsError> {
        let mac = self.code.mac(&self.me.id, &self.me.sig_pk(), &self.me.kem_pk_bytes()).map_err(js)?;
        Ok(frame(rid, Request::LinkOffer { link_id: self.code.link_id, endpoint: self.me.id, sig_pk: self.me.sig_pk(), kem_pk: self.me.kem_pk_bytes(), mac }))
    }

    #[wasm_bindgen(js_name = framePoll)]
    pub fn frame_poll(&self, rid: u32) -> Vec<u8> {
        frame(rid, Request::LinkPoll { link_id: self.code.link_id })
    }

    /// Turns the approved link into a full client.
    pub fn finish(self, wrapped_keyring: &[u8]) -> Result<Client, JsError> {
        let keyring = account::unwrap_keyring(&self.me, &self.code.link_id, wrapped_keyring).map_err(js)?;
        Ok(Client {
            keyring,
            me: self.me,
            chain: vec![],
            roster: None,
            sessions: HashMap::new(),
            join_codes: HashMap::new(),
            pending: None,
            genesis: None,
            recovery_kit: None,
        })
    }
}

/// Recovery with the kit: step 1, find the backup.
#[wasm_bindgen(js_name = frameFetchBackup)]
pub fn frame_fetch_backup(rid: u32, kit: &str) -> Result<Vec<u8>, JsError> {
    Ok(frame(rid, Request::FetchBackup { backup_id: account::backup_id_from_kit(kit).map_err(js)? }))
}

/// Recovery step 2: open the backup into a client with a *new* identity.
/// Then: `frameGetRosterFor` → `applyChain` → `frameAddSelf` → `commitRoster`.
#[wasm_bindgen(js_name = recoverClient)]
pub fn recover_client(kit: &str, backup: &[u8]) -> Result<Client, JsError> {
    let keyring = account::open_backup(kit, backup).map_err(js)?;
    Ok(Client {
        keyring,
        me: Identity::generate().map_err(js)?,
        chain: vec![],
        roster: None,
        sessions: HashMap::new(),
        join_codes: HashMap::new(),
        pending: None,
        genesis: None,
        recovery_kit: None,
    })
}

#[wasm_bindgen]
impl Client {
    #[wasm_bindgen(js_name = frameGetRosterFor)]
    pub fn frame_get_roster_for(&self, rid: u32) -> Vec<u8> {
        frame(rid, Request::GetRosterFor { account: self.keyring.account })
    }

    /// Recovery: add this (new) browser to the roster without logging in.
    #[wasm_bindgen(js_name = frameAddSelf)]
    pub fn frame_add_self(&mut self, rid: u32, name: &str) -> Result<Vec<u8>, JsError> {
        let entry = account::entry_for(&self.keyring, Role::Client, self.me.id, self.me.sig_pk(), self.me.kem_pk_bytes(), name).map_err(js)?;
        let f = self.propose(rid, |r| r.entries.push(entry))?;
        let Some((_, s)) = &self.pending else { return Err(JsError::new("no roster")) };
        let _ = f;
        Ok(frame(rid, Request::PublishRosterFor { account: self.keyring.account, roster: s.clone() }))
    }
}

// ---- diagnostics -------------------------------------------------------------

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SelfTest {
    suite: u8,
    kem: &'static str,
    signature: &'static str,
    aead: &'static str,
    passed: bool,
    checks: Vec<(String, bool)>,
}

fn check(name: &str, f: impl FnOnce() -> Result<bool, volery_crypto::Error>) -> (String, bool) {
    (name.to_owned(), f().unwrap_or(false))
}

/// Runs a round-trip of every primitive in this browser.
#[wasm_bindgen(js_name = selfTest)]
pub fn self_test() -> Result<JsValue, JsError> {
    let checks = vec![
        check("X-Wing encapsulate/decapsulate", || {
            let (sk, pk) = xwing::SecretKey::generate()?;
            let (ss, ct) = pk.encapsulate()?;
            Ok(sk.decapsulate(&ct).as_bytes() == ss.as_bytes())
        }),
        check("Ed25519 + ML-DSA-65 sign/verify", || {
            let k = sig::SigningKey::generate()?;
            let s = k.sign("selftest", b"hello")?;
            Ok(k.verifying_key().verify("selftest", b"hello", &s).is_ok() && k.verifying_key().verify("selftest", b"hellO", &s).is_err())
        }),
        check("Key wrap (X-Wing + XChaCha20-Poly1305)", || {
            let (sk, pk) = xwing::SecretKey::generate()?;
            let key = rng::random_key()?;
            let w = wrap::wrap_key(&pk, b"selftest", &key)?;
            Ok(wrap::unwrap_key(&sk, b"selftest", &w)?.as_bytes() == key.as_bytes())
        }),
    ];
    let passed = checks.iter().all(|(_, ok)| *ok);
    to_js(&SelfTest { suite: volery_crypto::SUITE, kem: "X-Wing (X25519 + ML-KEM-768)", signature: "Ed25519 + ML-DSA-65", aead: "XChaCha20-Poly1305", passed, checks })
}

#[cfg(feature = "kat")]
mod kat;
#[cfg(feature = "kat")]
pub use kat::run_kats;
