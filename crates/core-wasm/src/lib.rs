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

/// The browser has no verified list of devices and browsers yet (not connected since it loaded).
fn no_list() -> JsError {
    JsError::new("This browser hasn't loaded your list of devices and browsers yet. Wait until Volery is connected, then try again.")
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
    /// Newest roster version accepted so far and its digest: after a reload
    /// the server can't roll the roster back (reinstating a removed browser,
    /// or an account key the removed browser still holds).
    #[serde(default)]
    roster_version: u64,
    #[serde(default, with = "serde_bytes")]
    roster_digest: Vec<u8>,
    /// Rotated keyring (removing a browser) whose roster may or may not have
    /// reached the server; settled against the roster on the next connect.
    #[serde(default, with = "serde_bytes")]
    pending_keyring: Vec<u8>,
    /// Roster version that carries `pending_keyring`'s key.
    #[serde(default)]
    pending_version: u64,
    /// The other browsers and the recovery backup still need the current keyring.
    #[serde(default)]
    handoff: bool,
    /// The backup's id before the recovery key was replaced, until the server has the new one.
    #[serde(default, with = "serde_bytes")]
    backup_replaces: Vec<u8>,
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
    /// Rotated keyring waiting for its roster (removing a browser) to be accepted.
    pending_keyring: Option<Keyring>,
    /// Version of the roster that carries `pending_keyring`'s key.
    pending_version: u64,
    /// Recovery signer, set by `recoverClient` until this browser is in the roster.
    recovery: Option<(Id, sig::SigningKey)>,
    /// The recovery kit's backup KEM key, set by `recoverClient` (upgrades old accounts).
    recovery_kem: Option<Vec<u8>>,
    /// Newest accepted roster (version, digest), persisted: see [`Stored`].
    roster_mark: Option<(u64, [u8; 32])>,
    /// The keyring slot and the backup still have to be sent (after a rotation
    /// or a recovery that upgraded the backup). Retried on every connect.
    handoff: bool,
    /// Bumped whenever `handoff` is set: a handoff that started before a newer
    /// rotation doesn't clear the flag for it (see `handoffDone`).
    handoff_seq: u32,
    /// See [`Stored`].
    backup_replaces: Vec<u8>,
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
    admin: bool,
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
    /// This browser may change the roster (add/remove devices and browsers).
    i_am_admin: bool,
    /// False while another browser rotated the account keys and we haven't got them yet.
    keys_current: bool,
    /// The account predates recovery KEM keys: its backup is sealed with a key
    /// every browser holds, so removing a browser doesn't lock it out until
    /// the recovery key upgrades it (`upgradeRecovery`).
    recovery_upgrade_needed: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Event {
    /// "session" | "live" | "slot" | "direct" | "rpc_reply" | "keyring" | "unknown_session"
    kind: &'static str,
    session: Option<String>,
    /// Server-assigned index of a stored session envelope.
    index: Option<u64>,
    /// Slot name, for slots.
    slot: Option<String>,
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
            pending_keyring: None,
            pending_version: 0,
            recovery: None,
            recovery_kem: None,
            roster_mark: Some((a.roster.version, a.signed.digest())),
            handoff: false,
            handoff_seq: 0,
            backup_replaces: vec![],
        })
    }

    /// Restores from [`export`](Self::export) output.
    #[wasm_bindgen(js_name = load)]
    pub fn load(bytes: &[u8]) -> Result<Client, JsError> {
        let s: Stored = uncbor(bytes)?;
        let roster_mark = match <[u8; 32]>::try_from(s.roster_digest.as_slice()) {
            Ok(d) if s.roster_version > 0 => Some((s.roster_version, d)),
            _ => None,
        };
        Ok(Client {
            keyring: Keyring::import(&s.keyring).map_err(js)?,
            me: Identity::import(&s.identity).map_err(js)?,
            chain: vec![],
            roster: None,
            sessions: HashMap::new(),
            join_codes: HashMap::new(),
            pending: None,
            pending_keyring: if s.pending_keyring.is_empty() { None } else { Some(Keyring::import(&s.pending_keyring).map_err(js)?) },
            pending_version: s.pending_version,
            recovery: None,
            recovery_kem: None,
            roster_mark,
            handoff: s.handoff,
            handoff_seq: 0,
            backup_replaces: s.backup_replaces,
            genesis: None,
            recovery_kit: None,
        })
    }

    /// Secrets for local storage (the worker encrypts them at rest).
    pub fn export(&self) -> Vec<u8> {
        let (roster_version, roster_digest) = self.roster_mark.map_or((0, vec![]), |(v, d)| (v, d.to_vec()));
        cbor(&Stored {
            keyring: self.keyring.export(),
            identity: self.me.export(),
            roster_version,
            roster_digest,
            pending_keyring: self.pending_keyring.as_ref().map(|k| k.export()).unwrap_or_default(),
            pending_version: self.pending_version,
            handoff: self.handoff,
            backup_replaces: self.backup_replaces.clone(),
        })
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
        let (backup_id, backup, roster) = self.genesis.clone().ok_or_else(|| JsError::new("There's no new account to create. Reload the page and start again."))?;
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
        let sid: Id = server_id.try_into().map_err(|_| JsError::new("The server sent an invalid reply while connecting. Reload the page to try again."))?;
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
            "get_slots" => Request::GetSlots,
            "get_settings" => Request::GetSettings,
            _ => return Err(JsError::new("unknown frame kind")),
        };
        Ok(frame(rid, msg))
    }

    #[wasm_bindgen(js_name = frameSync)]
    pub fn frame_sync(rid: u32, after: f64) -> Vec<u8> {
        frame(rid, Request::Sync { after: after as u64 })
    }

    #[wasm_bindgen(js_name = frameListSessions)]
    pub fn frame_list_sessions(rid: u32, before: Option<f64>, limit: u32) -> Vec<u8> {
        frame(rid, Request::ListSessions { before: before.map(|b| b as u64), limit })
    }

    #[wasm_bindgen(js_name = frameGetRecords)]
    pub fn frame_get_records(rid: u32, session: &str, before: Option<f64>, limit: u32) -> Result<Vec<u8>, JsError> {
        Ok(frame(rid, Request::GetRecords { session: id(session)?, before: before.map(|b| b as u64), limit }))
    }

    #[wasm_bindgen(js_name = frameRegisterPush)]
    pub fn frame_register_push(rid: u32, endpoint: &str, register: bool) -> Vec<u8> {
        let endpoint = endpoint.to_owned();
        frame(rid, if register { Request::RegisterPush { endpoint } } else { Request::UnregisterPush { endpoint } })
    }

    /// This browser's push subscription for all its devices (slot `push`, wrapped
    /// to each device's own key). An empty endpoint withdraws it.
    #[wasm_bindgen(js_name = sealPushSlot)]
    pub fn seal_push_slot(&self, endpoint: &str, p256dh: &str, auth: &str) -> Result<Vec<u8>, JsError> {
        let roster = self.roster.as_ref().ok_or_else(no_list)?;
        let devices: Vec<Id> = roster.live(Role::Device).map(|e| e.id).collect();
        let p = Payload::PushSubscription { endpoint: endpoint.into(), p256dh: p256dh.into(), auth: auth.into() };
        let to = Recipients { endpoints: devices.clone(), clients: false };
        let env = session::seal_slot(self.keyring.account, &self.me, to, "push", &session::endpoint_targets(roster, &devices).map_err(js)?, &p).map_err(js)?;
        Ok(env.to_cbor())
    }

    /// This browser's device notes for the account's other browsers (slot `notes`).
    #[wasm_bindgen(js_name = sealNotesSlot)]
    pub fn seal_notes_slot(&self, notes: JsValue) -> Result<Vec<u8>, JsError> {
        let roster = self.roster.as_ref().ok_or_else(no_list)?;
        let notes: Vec<volery_protocol::payload::NoteEntry> = serde_wasm_bindgen::from_value(notes)?;
        let p = Payload::DeviceNotes { notes };
        let env = session::seal_slot(self.keyring.account, &self.me, Recipients::clients(), "notes", &self.targets(roster, &[])?, &p).map_err(js)?;
        Ok(env.to_cbor())
    }

    #[wasm_bindgen(js_name = frameSetRetention)]
    pub fn frame_set_retention(rid: u32, days: u32) -> Vec<u8> {
        frame(rid, Request::SetRetention { days })
    }

    #[wasm_bindgen(js_name = frameDeleteSession)]
    pub fn frame_delete_session(rid: u32, session: &str) -> Result<Vec<u8>, JsError> {
        Ok(frame(rid, Request::DeleteSession { session: id(session)? }))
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
        let r = SignedRoster::verify_chain(&chain, Some(&self.keyring.fpr)).map_err(js)?;
        if r.account != self.keyring.account {
            return Err(JsError::new("The server sent the list of devices and browsers of a different account, so it was ignored."));
        }
        if let Some(cur) = &self.roster
            && r.version < cur.version
        {
            return Err(JsError::new("The server sent an older list of devices and browsers than this browser has already seen, so it was ignored."));
        }
        // The chain must extend the newest roster this browser ever accepted
        // (persisted, so a reload doesn't reset it). Versions count from 1.
        account::check_chain_extends(&chain, self.roster_mark).map_err(js)?;
        self.adopt(r, chain)?;
        self.roster_view()
    }

    /// Takes a verified roster (and its chain) that extends the current one.
    fn adopt(&mut self, r: Roster, chain: Vec<SignedRoster>) -> Result<(), JsError> {
        self.settle_pending_keyring(&r);
        if self.keyring.is_old_akk(&r.akk_pk) {
            // We hold a newer account key than this roster names: it predates
            // a rotation we know about, so it's a rollback.
            return Err(JsError::new("The server sent a list of devices and browsers from before your account keys last changed, so it was ignored."));
        }
        let head = chain.last().ok_or_else(|| JsError::new("The server sent an empty list of devices and browsers, so it was ignored."))?;
        self.roster_mark = Some((r.version, head.digest()));
        if self.pending.as_ref().is_some_and(|(p, _)| p.version <= r.version) {
            // Our proposal was accepted or overtaken: the server's chain decides.
            self.pending = None;
        }
        self.roster = Some(r);
        self.chain = chain;
        Ok(())
    }

    /// A rotated keyring from a removal whose outcome we didn't see (the tab
    /// closed, or the connection dropped while publishing): keep it if the
    /// roster now names its key, drop it once the roster has moved on without it.
    fn settle_pending_keyring(&mut self, r: &Roster) {
        let Some(k) = &self.pending_keyring else { return };
        if k.akk_pk.as_bytes().as_slice() == r.akk_pk.as_slice() {
            self.keyring = self.pending_keyring.take().expect("checked");
            self.start_handoff();
        } else if r.version >= self.pending_version {
            // That version went out with a different key: ours was never published.
            self.pending_keyring = None;
        }
    }

    /// Call right after `applyChain` on a new connection, with no roster change
    /// in flight: the server's current roster is known then, so a removal it
    /// doesn't include never reached it. Drops that removal's proposal and
    /// rotated keys (otherwise they'd block every later roster change).
    #[wasm_bindgen(js_name = dropUnpublishedRemoval)]
    pub fn drop_unpublished_removal(&mut self) {
        let Some(r) = &self.roster else { return };
        if self.pending_keyring.is_some() && r.version < self.pending_version {
            self.pending_keyring = None;
            self.pending = None;
            self.backup_replaces.clear();
        }
    }

    /// Newest roster version this browser has accepted (0: none yet). It's
    /// part of `export`: the worker saves when it changes.
    #[wasm_bindgen(js_name = rosterMark)]
    pub fn roster_mark(&self) -> f64 {
        self.roster_mark.map_or(0.0, |(v, _)| v as f64)
    }

    fn start_handoff(&mut self) {
        self.handoff = true;
        self.handoff_seq = self.handoff_seq.wrapping_add(1);
    }

    /// The other browsers and the recovery backup still need this browser's
    /// keyring: note `handoffSeq`, send `sealKeyringSlot` and
    /// `frameUpdateBackup`, then `handoffDone(seq)`. False while this browser
    /// isn't an admin: the others refuse its keyring and the server its backup
    /// (the flag stays, in case it's made an admin again).
    #[wasm_bindgen(js_name = handoffPending)]
    pub fn handoff_pending(&self) -> bool {
        self.handoff && self.roster.as_ref().is_none_or(|r| r.is_admin(&self.me.id))
    }

    /// Identifies the keyring a handoff is about to deliver.
    #[wasm_bindgen(js_name = handoffSeq)]
    pub fn handoff_seq(&self) -> u32 {
        self.handoff_seq
    }

    /// Marks the handoff that started at `seq` delivered. Returns false (and
    /// keeps the flag) if the keys rotated again meanwhile: hand off again.
    #[wasm_bindgen(js_name = handoffDone)]
    pub fn handoff_done(&mut self, seq: u32) -> bool {
        if seq != self.handoff_seq {
            return false;
        }
        self.handoff = false;
        self.backup_replaces.clear();
        true
    }

    /// The roster has been loaded (after a page load, not until the first connect).
    #[wasm_bindgen(js_name = hasRoster)]
    pub fn has_roster(&self) -> bool {
        self.roster.is_some()
    }

    /// Adopts a single pushed roster update.
    #[wasm_bindgen(js_name = applyRoster)]
    pub fn apply_roster(&mut self, signed: &[u8]) -> Result<JsValue, JsError> {
        let s: SignedRoster = uncbor(signed)?;
        let (Some(prev), Some(prev_s)) = (&self.roster, self.chain.last()) else { return Err(no_list()) };
        if s == *prev_s {
            return self.roster_view();
        }
        let r = s.verify_successor(prev_s, prev).map_err(js)?;
        let mut chain = self.chain.clone();
        chain.push(s);
        self.adopt(r, chain)?;
        self.roster_view()
    }

    #[wasm_bindgen(js_name = rosterView)]
    pub fn roster_view(&self) -> Result<JsValue, JsError> {
        let r = self.roster.as_ref().ok_or_else(no_list)?;
        let endpoints = r
            .entries
            .iter()
            .map(|e| EndpointView {
                id: hex(&e.id),
                role: match e.role {
                    Role::Client => "client",
                    Role::Device => "device",
                    Role::Recovery => "recovery",
                },
                admin: e.admin,
                name: account::open_name(&self.keyring.ask, &r.account, &e.id, &e.name_ct).unwrap_or_else(|_| "(unnamed)".into()),
                orchestrator_host: e.orchestrator_host,
                revoked: e.revoked,
                added_at: e.added_at,
                safety_code: fingerprint::display_code(&fingerprint::fingerprint("sig", &e.sig_pk)),
                is_me: e.id == self.me.id,
            })
            .collect();
        to_js(&RosterView {
            version: r.version,
            account: hex(&r.account),
            endpoints,
            i_am_admin: r.is_admin(&self.me.id),
            keys_current: r.akk_pk == self.keyring.akk_pk.as_bytes().to_vec(),
            recovery_upgrade_needed: r.live(Role::Recovery).next().is_some_and(|e| e.kem_pk.is_empty()),
        })
    }

    /// A browser removal whose outcome the server hasn't confirmed yet holds
    /// the only copy of the rotated keys: nothing may replace it until the
    /// next roster from the server settles it.
    fn check_no_unsettled_removal(&self) -> Result<(), JsError> {
        if self.pending_keyring.is_some() {
            return Err(JsError::new("the last browser removal hasn't been confirmed by the server yet; wait until Volery is connected, then try again"));
        }
        Ok(())
    }

    fn propose(&mut self, rid: u32, edit: impl FnOnce(&mut Roster)) -> Result<Vec<u8>, JsError> {
        self.check_no_unsettled_removal()?;
        let (prev, prev_s) = (self.roster.as_ref().ok_or_else(no_list)?, self.chain.last().ok_or_else(no_list)?);
        let (signer, key) = match &self.recovery {
            Some((rid_, k)) => (*rid_, k),
            None => (self.me.id, &self.me.sig),
        };
        let (r, s) = account::next_roster(signer, key, prev_s, prev, edit).map_err(js)?;
        self.pending = Some((r, s.clone()));
        Ok(frame(rid, Request::PublishRoster { roster: s }))
    }

    /// Call after the server accepted the last proposed roster.
    #[wasm_bindgen(js_name = commitRoster)]
    pub fn commit_roster(&mut self) -> Result<JsValue, JsError> {
        if let Some((r, s)) = self.pending.take() {
            self.roster_mark = Some((r.version, s.digest()));
            self.roster = Some(r);
            self.chain.push(s);
        }
        if let Some(r) = &self.roster {
            // Only the roster that names the rotated key installs it.
            let rotated = self.pending_keyring.as_ref().is_some_and(|k| k.akk_pk.as_bytes().as_slice() == r.akk_pk.as_slice());
            let upgraded = r.recovery_kem_key().is_some();
            if rotated {
                self.keyring = self.pending_keyring.take().expect("checked");
                self.start_handoff();
            }
            if upgraded && self.keyring.backup_key.is_some() {
                // The account was just upgraded (a recovery, or `upgradeRecovery`):
                // re-seal the backup to the kit and hand the others a keyring
                // without the legacy key.
                self.keyring.backup_key = None;
                self.start_handoff();
            }
        }
        self.roster_view()
    }

    /// Upgrades an account from before recovery KEM keys with the recovery
    /// kit (without recovering): publish, then `commitRoster`, which starts
    /// the handoff that re-seals the backup to the kit.
    #[wasm_bindgen(js_name = frameUpgradeRecovery)]
    pub fn frame_upgrade_recovery(&mut self, rid: u32, kit: &str) -> Result<Vec<u8>, JsError> {
        self.check_no_unsettled_removal()?;
        let (prev, prev_s) = (self.roster.as_ref().ok_or_else(no_list)?, self.chain.last().ok_or_else(no_list)?);
        let (r, s) = account::upgrade_recovery(kit, prev_s, prev).map_err(js)?;
        self.pending = Some((r, s.clone()));
        Ok(frame(rid, Request::PublishRoster { roster: s }))
    }

    /// Checks a recovery kit against this account's device list. Nothing is sent.
    #[wasm_bindgen(js_name = checkRecoveryKit)]
    pub fn check_recovery_kit(&self, kit: &str) -> Result<(), JsError> {
        account::check_recovery_kit(kit, self.roster.as_ref().ok_or_else(no_list)?).map_err(js)
    }

    /// The server refused the last proposal (or it was never sent): forget it,
    /// and the rotated keys if it was the roster carrying them.
    #[wasm_bindgen(js_name = discardRoster)]
    pub fn discard_roster(&mut self) {
        if let Some((r, _)) = self.pending.take()
            && self.pending_keyring.as_ref().is_some_and(|k| k.akk_pk.as_bytes().as_slice() == r.akk_pk.as_slice())
        {
            self.pending_keyring = None;
            self.backup_replaces.clear();
        }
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

    /// Removing a browser, step 1: rotates the account keys (ADR 0006) into a
    /// pending roster and keyring, without sending anything. The worker saves
    /// (`export` includes the pending keyring, so it survives a closed tab),
    /// then publishes with `framePendingRoster`, then `commitRoster`; the
    /// handoff (`handoffPending`) delivers the new keys afterwards.
    #[wasm_bindgen(js_name = prepareRemoveBrowser)]
    pub fn prepare_remove_browser(&mut self, endpoint: &str) -> Result<(), JsError> {
        let eid = id(endpoint)?;
        if eid == self.me.id {
            return Err(JsError::new("you can't remove the browser you're using"));
        }
        let (prev, prev_s) = (self.roster.as_ref().ok_or_else(no_list)?, self.chain.last().ok_or_else(no_list)?);
        if prev.entry(&eid).map(|e| e.role) != Some(Role::Client) {
            return Err(JsError::new("that isn't a browser in this account"));
        }
        self.check_no_unsettled_removal()?;
        let (r, s, kr) = account::remove_client(&self.me, &self.keyring, prev_s, prev, &eid).map_err(js)?;
        self.pending_version = r.version;
        self.pending = Some((r, s));
        self.pending_keyring = Some(kr);
        Ok(())
    }

    /// Replacing the recovery key, step 1 (like `prepareRemoveBrowser`): the current kit
    /// retires itself and names a new one, and the account keys rotate. Returns the new
    /// kit's text: show it, make sure it's saved, then `framePendingRoster` and `commitRoster`.
    #[wasm_bindgen(js_name = prepareReplaceRecovery)]
    pub fn prepare_replace_recovery(&mut self, old_kit: &str) -> Result<String, JsError> {
        self.check_no_unsettled_removal()?;
        let (prev, prev_s) = (self.roster.as_ref().ok_or_else(no_list)?, self.chain.last().ok_or_else(no_list)?);
        if !prev.is_admin(&self.me.id) {
            return Err(JsError::new("Only an admin browser can replace the recovery key."));
        }
        let (r, s, kr, kit) = account::replace_recovery(old_kit, &self.keyring, prev_s, prev).map_err(js)?;
        self.backup_replaces = self.keyring.backup_id.clone();
        self.pending_version = r.version;
        self.pending = Some((r, s));
        self.pending_keyring = Some(kr);
        Ok(kit.to_string())
    }

    /// Publishes the roster prepared by `prepareRemoveBrowser`.
    #[wasm_bindgen(js_name = framePendingRoster)]
    pub fn frame_pending_roster(&self, rid: u32) -> Result<Vec<u8>, JsError> {
        let (_, s) = self.pending.as_ref().ok_or_else(|| JsError::new("There's no pending change to save."))?;
        Ok(frame(rid, Request::PublishRoster { roster: s.clone() }))
    }

    #[wasm_bindgen(js_name = frameRevoke)]
    pub fn frame_revoke(&mut self, rid: u32, endpoint: &str) -> Result<Vec<u8>, JsError> {
        let eid = id(endpoint)?;
        if eid == self.me.id {
            return Err(JsError::new("you can't remove the browser you're using"));
        }
        let prev = self.roster.as_ref().ok_or_else(no_list)?;
        if prev.entry(&eid).map(|e| e.role) == Some(Role::Client) {
            // Browsers rotate the account keys: see `prepareRemoveBrowser`.
            self.prepare_remove_browser(endpoint)?;
            return self.frame_pending_roster(rid);
        }
        self.propose(rid, |r| {
            if let Some(e) = r.entries.iter_mut().find(|e| e.id == eid) {
                e.revoked = true;
                e.orchestrator_host = false;
            }
        })
    }

    /// Lets `endpoint` host tasks (run orchestrators), or stops it. Several
    /// devices may; each task picks one.
    #[wasm_bindgen(js_name = frameSetOrchestrator)]
    pub fn frame_set_orchestrator(&mut self, rid: u32, endpoint: &str, on: bool) -> Result<Vec<u8>, JsError> {
        let eid = id(endpoint)?;
        self.propose(rid, |r| {
            if let Some(e) = r.entries.iter_mut().find(|e| e.id == eid && e.role == Role::Device && !e.revoked) {
                e.orchestrator_host = on;
            }
        })
    }

    // ---- devices ---------------------------------------------------------------

    /// Builds the join code for an enrolment token (remembers the pairing secret).
    #[wasm_bindgen(js_name = makeJoinCode)]
    pub fn make_join_code(&mut self, server: &str, token: &str, release_key: Option<String>) -> Result<String, JsError> {
        let mut code = JoinCode::new(server, token, self.keyring.fpr).map_err(js)?;
        // The device pins the server's advertised release key for verifying updates.
        if let Some(k) = release_key.filter(|k| !k.is_empty()) {
            let k = ::hex::decode(&k).map_err(js)?;
            volery_crypto::sig::VerifyingKey::from_bytes(&k).map_err(|_| JsError::new("The server's key for signing voleryd updates is invalid, so no join code was made. Check the server's release key setting."))?;
            code.release_key = Some(k);
        }
        let s = code.encode();
        self.join_codes.insert(token.to_owned(), code);
        Ok(s)
    }

    /// Checks a pending enrolment came from the machine that ran our command.
    /// Returns `{hostname, os, safetyCode}`; errors if it didn't.
    #[wasm_bindgen(js_name = verifyEnrolment)]
    pub fn verify_enrolment(&self, token: &str, endpoint: &str, sig_pk: &[u8], kem_pk: &[u8], mac: &[u8], info_ct: &[u8]) -> Result<JsValue, JsError> {
        let code = self.join_codes.get(token).ok_or_else(|| JsError::new("This device's join code was made in another browser. Approve the device there, or get a new code here."))?;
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
        let code = self.join_codes.get(token).ok_or_else(|| JsError::new("This device's join code was made in another browser. Approve the device there, or get a new code here."))?;
        let eid = id(endpoint)?;
        join::verify_enrolment(code, &eid, sig_pk, kem_pk, mac, info_ct).map_err(js)?;
        let entry = account::entry_for(&self.keyring, Role::Device, eid, sig_pk.to_vec(), kem_pk.to_vec(), name).map_err(js)?;
        self.propose(rid, |r| r.entries.push(entry))
    }

    // ---- sessions ----------------------------------------------------------------

    /// Opens a session on `device`. Returns `{session, envelope}`.
    #[wasm_bindgen(js_name = openSession)]
    #[allow(clippy::too_many_arguments)]
    pub fn open_session(&mut self, device: &str, agent: &str, cwd: &str, title: Option<String>, prompt: &str, task: JsValue, workspace: JsValue, start: JsValue, read_only: Option<bool>) -> Result<JsValue, JsError> {
        let start: Option<volery_protocol::payload::StartChoices> = if start.is_null() || start.is_undefined() { None } else { Some(serde_wasm_bindgen::from_value(start)?) };
        let workspace: Option<volery_protocol::payload::WorkspaceRequest> = if workspace.is_null() || workspace.is_undefined() { None } else { Some(serde_wasm_bindgen::from_value(workspace)?) };
        let roster = self.roster.as_ref().ok_or_else(no_list)?;
        let dev = id(device)?;
        let mut task: Option<TaskSpec> = if task.is_null() || task.is_undefined() { None } else { Some(serde_wasm_bindgen::from_value(task)?) };
        // Sign the task grant: which devices this host may use, until when (ADR 0005).
        if let Some(t) = task.as_mut() {
            let body = TaskGrantBody {
                task_id: t.task_id.clone(),
                host: hex(&dev),
                devices: t.devices.iter().map(|d| d.id.clone()).collect(),
                expires_at: volery_core::now_ms() / 1000 + u64::from(t.max_minutes) * 60,
                read_only: t.read_only.filter(|r| *r),
            };
            t.grant = Some(volery_core::grant::sign(&self.me, &body).map_err(js)?);
        }
        let sid = volery_core::new_id().map_err(js)?;
        let mut s = Session::create(self.keyring.account, sid, Recipients::endpoint_and_clients(dev)).map_err(js)?;
        let p = Payload::SessionOpen { agent: agent.into(), cwd: cwd.into(), title, prompt: prompt.into(), origin: None, task, workspace, start, read_only: read_only.filter(|r| *r), schedule: None };
        let env = s.seal_open(&self.me, &p, &self.targets(roster, &[dev])?).map_err(js)?;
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
        let s = self.sessions.get_mut(&id(session)?).ok_or_else(|| JsError::new("This chat isn't loaded in this browser. Reload the page and try again."))?;
        Ok(s.seal(&self.me, &p).map_err(js)?.to_cbor())
    }

    /// Seals `payload` as a live event in `session`: delivered to whoever is
    /// connected, never stored (terminal keystrokes). Returns envelope bytes.
    #[wasm_bindgen(js_name = sealLiveInSession)]
    pub fn seal_live_in_session(&mut self, session: &str, payload: JsValue) -> Result<Vec<u8>, JsError> {
        let p: Payload = serde_wasm_bindgen::from_value(payload)?;
        let s = self.sessions.get_mut(&id(session)?).ok_or_else(|| JsError::new("This chat isn't loaded in this browser. Reload the page and try again."))?;
        Ok(s.seal_live(&self.me, &p).map_err(js)?.to_cbor())
    }

    /// Seals a policy update for `device`. Returns envelope bytes.
    #[wasm_bindgen(js_name = sealPolicy)]
    pub fn seal_policy(&self, device: &str, policy: JsValue) -> Result<Vec<u8>, JsError> {
        let roster = self.roster.as_ref().ok_or_else(no_list)?;
        let dev = id(device)?;
        let p = Payload::PolicyUpdate { policy: serde_wasm_bindgen::from_value(policy)? };
        let name = format!("policy:{}", hex(&dev));
        let env = session::seal_slot(self.keyring.account, &self.me, Recipients::endpoint_and_clients(dev), &name, &self.targets(roster, &[dev])?, &p).map_err(js)?;
        Ok(env.to_cbor())
    }

    /// Seals an RPC request to `device` (`fs.list`, `git.status`, `git.diff`, `agents.list`).
    #[wasm_bindgen(js_name = sealRpc)]
    pub fn seal_rpc(&self, device: &str, request_id: &str, method: &str, params: JsValue) -> Result<Vec<u8>, JsError> {
        let roster = self.roster.as_ref().ok_or_else(no_list)?;
        let dev = id(device)?;
        let params: serde_json::Value = if params.is_null() || params.is_undefined() { serde_json::Value::Null } else { serde_wasm_bindgen::from_value(params)? };
        let p = Payload::RpcRequest { id: request_id.into(), method: method.into(), params };
        let to = Recipients { endpoints: vec![dev], clients: false };
        let env = session::seal_direct(self.keyring.account, &self.me, to, Kind::Rpc, &session::endpoint_targets(roster, &[dev]).map_err(js)?, &p).map_err(js)?;
        Ok(env.to_cbor())
    }

    /// After a key rotation: the re-sealed backup for the recovery kit (sealed
    /// to the kit's KEM key, so no browser can read it back).
    #[wasm_bindgen(js_name = frameUpdateBackup)]
    pub fn frame_update_backup(&self, rid: u32) -> Result<Vec<u8>, JsError> {
        let roster = self.roster.as_ref().ok_or_else(no_list)?;
        let replaces = (!self.backup_replaces.is_empty()).then(|| self.backup_replaces.clone());
        Ok(frame(rid, Request::UpdateBackup { backup_id: self.keyring.backup_id.clone(), backup: account::seal_backup(&self.keyring, roster).map_err(js)?, replaces }))
    }

    /// After a key rotation: the new keyring for the other (remaining) browsers,
    /// wrapped to each of their own keys — never to the old account key.
    #[wasm_bindgen(js_name = sealKeyringSlot)]
    pub fn seal_keyring_slot(&self) -> Result<Vec<u8>, JsError> {
        let roster = self.roster.as_ref().ok_or_else(no_list)?;
        let others: Vec<Id> = roster.live(Role::Client).filter(|e| e.id != self.me.id).map(|e| e.id).collect();
        let p = Payload::KeyringUpdate { keyring: ::hex::encode(self.keyring.export()) };
        let to = Recipients { endpoints: others.clone(), clients: false };
        let env = session::seal_slot(self.keyring.account, &self.me, to, "keyring", &session::endpoint_targets(roster, &others).map_err(js)?, &p).map_err(js)?;
        Ok(env.to_cbor())
    }

    /// Wrap targets for the account's browsers plus `endpoints`. Refuses a
    /// roster whose account key is one we already rotated away from: the
    /// removed browser still holds it.
    fn targets(&self, roster: &Roster, endpoints: &[Id]) -> Result<Vec<session::WrapTarget>, JsError> {
        if self.keyring.is_old_akk(&roster.akk_pk) {
            return Err(JsError::new("This browser's list of devices and browsers is out of date. Reload the page, then try again."));
        }
        session::targets(roster, endpoints).map_err(js)
    }

    /// Prepares to page a session's history: learns its keys from the `Open`
    /// and `Rekey` envelopes the server returned with the page.
    #[wasm_bindgen(js_name = learnKeys)]
    pub fn learn_keys(&mut self, session: &str, keys: Vec<js_sys::Uint8Array>) -> Result<(), JsError> {
        let roster = self.roster.as_ref().ok_or_else(no_list)?;
        let sid = id(session)?;
        let envs: Vec<Envelope> = keys.iter().map(|b| Envelope::from_cbor(&b.to_vec())).collect::<Result<_, _>>().map_err(js)?;
        let unwrap = Unwrapper::Account(self.keyring.all_akks().collect());
        let s = self.sessions.entry(sid).or_insert_with(|| {
            let endpoints = envs.iter().find(|e| e.header.kind == Kind::Open).map(|e| e.header.to.endpoints.clone()).unwrap_or_default();
            Session::empty(self.keyring.account, sid, Recipients { endpoints, clients: true })
        });
        s.learn_keys(&envs, &unwrap, roster);
        Ok(())
    }

    /// Verifies and decrypts a delivered envelope (`index`: its session index,
    /// if known). Returns an event object, or `null` for duplicates. Throws if
    /// the envelope fails verification.
    pub fn receive(&mut self, envelope: &[u8], index: Option<f64>) -> Result<JsValue, JsError> {
        let env = Envelope::from_cbor(envelope).map_err(js)?;
        let roster = self.roster.as_ref().ok_or_else(no_list)?;
        let Some(sender) = roster.any_entry(&env.header.from) else { return Err(JsError::new("This message came from a browser or device that isn't part of your account.")) };
        if sender.revoked && !env.header.kind.in_session_log() {
            // Leftover state (slots, notices) from a removed browser or device: ignore.
            return Ok(JsValue::NULL);
        }
        let from_role = match sender.role {
            Role::Client => "client",
            Role::Device => "device",
            Role::Recovery => "recovery",
        };
        let unwrap = Unwrapper::Account(self.keyring.all_akks().collect());
        let h = &env.header;
        let mine = h.from == self.me.id;
        let mut kind = match h.kind {
            Kind::Live => "live",
            Kind::Slot => "slot",
            Kind::RpcReply => "rpc_reply",
            Kind::Direct | Kind::Rpc => "direct",
            Kind::Open | Kind::Record | Kind::Rekey => "session",
        };
        let (payload, is_open) = match h.session {
            // Browsers' push subscriptions are for devices only.
            None if h.slot.as_deref() == Some("push") => return Ok(JsValue::NULL),
            None if h.slot.as_deref() == Some("keyring") => {
                // New account keys after another browser was removed: wrapped to us.
                // Only an admin's count. Slots stay on the server, so one left by a
                // browser that was an admin then and is a member now comes back on
                // every connect: ignore it rather than warn each time.
                if !roster.is_admin(&h.from) {
                    return Ok(JsValue::NULL);
                }
                let mine_unwrap = Unwrapper::Endpoint(self.me.id, &self.me.kem);
                match session::open_direct(&env, &mine_unwrap, roster) {
                    Ok((_, Payload::KeyringUpdate { keyring })) => {
                        let kr = Keyring::import(&::hex::decode(&keyring).map_err(js)?).map_err(js)?;
                        if kr.account != self.keyring.account || kr.akk_pk.as_bytes().to_vec() != roster.akk_pk {
                            // An older rotation (or not ours): the roster names the current key.
                            return Ok(JsValue::NULL);
                        }
                        self.keyring = kr;
                        kind = "keyring";
                        (Payload::KeyringUpdate { keyring: String::new() }, false)
                    }
                    // Not wrapped to us (we were added later, or it's stale).
                    _ => return Ok(JsValue::NULL),
                }
            }
            // A device's answer to this browser alone (newer devices), or to the account.
            None if h.kind == Kind::RpcReply => {
                let mine_unwrap = Unwrapper::Endpoint(self.me.id, &self.me.kem);
                match session::open_direct(&env, &mine_unwrap, roster) {
                    Ok((_, p)) => (p, false),
                    Err(_) => match session::open_direct(&env, &unwrap, roster) {
                        Ok((_, p)) => (p, false),
                        // An answer meant for another browser.
                        Err(_) if !h.to.endpoints.contains(&self.me.id) => return Ok(JsValue::NULL),
                        Err(e) => return Err(js(e)),
                    },
                }
            }
            None => (session::open_direct(&env, &unwrap, roster).map_err(js)?.1, false),
            Some(sid) => {
                if let Some(s) = self.sessions.get_mut(&sid) {
                    match s.receive(&env, &unwrap, roster) {
                        Ok(Received::New(p)) => (p, h.kind == Kind::Open),
                        Ok(Received::Duplicate) => return Ok(JsValue::NULL),
                        // A later key we haven't loaded yet (the session was rekeyed
                        // while we only had its opening): fetch its history instead.
                        Err(volery_core::Error::Invalid(m)) if m.starts_with("no key for epoch") => {
                            kind = "unknown_session";
                            (Payload::Cancel, false)
                        }
                        Err(e) => return Err(js(e)),
                    }
                } else if h.kind == Kind::Open {
                    let recipients = Recipients { endpoints: h.to.endpoints.clone(), clients: true };
                    let (s, p) = Session::join(&env, &unwrap, roster, recipients).map_err(js)?;
                    self.sessions.insert(sid, s);
                    (p, true)
                } else {
                    // A session we haven't loaded yet: the UI fetches it.
                    kind = "unknown_session";
                    (Payload::Cancel, false)
                }
            }
        };
        let device = h.session.and(h.to.endpoints.first().map(hex));
        to_js(&Event {
            kind,
            session: h.session.map(|s| hex(&s)),
            index: index.map(|i| i as u64),
            slot: h.slot.clone(),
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

    /// The safety code of the browser asking to join with `code`, once its
    /// offer is verified against the code: shown before approving, to compare
    /// with the code that browser displays.
    #[wasm_bindgen(js_name = linkOfferSafetyCode)]
    pub fn link_offer_safety_code(code: &str, endpoint: &str, sig_pk: &[u8], kem_pk: &[u8], mac: &[u8]) -> Result<String, JsError> {
        let c = LinkCode::decode(code).map_err(js)?;
        c.verify(&id(endpoint)?, sig_pk, kem_pk, mac).map_err(|_| JsError::new("That code doesn't match the browser asking to join. Get a new code on that browser and try again."))?;
        Ok(fingerprint::display_code(&fingerprint::fingerprint("sig", sig_pk)))
    }

    /// Verifies the new browser's offer and proposes a roster including it.
    #[wasm_bindgen(js_name = frameApproveLink)]
    #[allow(clippy::too_many_arguments)]
    pub fn frame_approve_link(&mut self, rid: u32, code: &str, endpoint: &str, sig_pk: &[u8], kem_pk: &[u8], mac: &[u8], name: &str, admin: bool) -> Result<Vec<u8>, JsError> {
        let c = LinkCode::decode(code).map_err(js)?;
        let eid = id(endpoint)?;
        c.verify(&eid, sig_pk, kem_pk, mac).map_err(|_| JsError::new("that code doesn't match the browser asking to join"))?;
        let mut entry = account::entry_for(&self.keyring, Role::Client, eid, sig_pk.to_vec(), kem_pk.to_vec(), name).map_err(js)?;
        // A member (e.g. a teammate) can chat, approve and run things, but not
        // add or remove devices and browsers, change policies or delete history.
        entry.admin = admin;
        self.propose(rid, |r| r.entries.push(entry))
    }

    /// Makes a linked browser an admin, or a member.
    #[wasm_bindgen(js_name = frameSetAdmin)]
    pub fn frame_set_admin(&mut self, rid: u32, endpoint: &str, admin: bool) -> Result<Vec<u8>, JsError> {
        let eid = id(endpoint)?;
        if eid == self.me.id && !admin {
            return Err(JsError::new("you can't take admin rights from the browser you're using"));
        }
        self.propose(rid, |r| {
            if let Some(e) = r.entries.iter_mut().find(|e| e.id == eid && e.role == Role::Client && !e.revoked) {
                e.admin = admin;
            }
        })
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
            pending_keyring: None,
            pending_version: 0,
            recovery: None,
            recovery_kem: None,
            roster_mark: None,
            handoff: false,
            handoff_seq: 0,
            backup_replaces: vec![],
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
    let rec = account::open_backup(kit, backup).map_err(js)?;
    Ok(Client {
        keyring: rec.keyring,
        me: Identity::generate().map_err(js)?,
        chain: vec![],
        roster: None,
        sessions: HashMap::new(),
        join_codes: HashMap::new(),
        pending: None,
        pending_keyring: None,
        pending_version: 0,
        recovery: Some((rec.id, rec.sig)),
        recovery_kem: Some(rec.kem_pk),
        roster_mark: None,
        handoff: false,
        handoff_seq: 0,
        backup_replaces: vec![],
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
        // The backup is only refreshed after a key rotation's handoff: if that
        // never happened, it holds keys the account no longer uses, and this
        // browser would join unable to read anything new.
        let roster = self.roster.as_ref().ok_or_else(no_list)?;
        if roster.akk_pk != self.keyring.akk_pk.as_bytes().as_slice() {
            return Err(JsError::new(
                "The recovery backup is older than the account's current keys, so it can't restore access. Open Volery on another browser of this account: it brings the backup up to date.",
            ));
        }
        let entry = account::entry_for(&self.keyring, Role::Client, self.me.id, self.me.sig_pk(), self.me.kem_pk_bytes(), name).map_err(js)?;
        // An account from before recovery KEM keys gets one now (only the
        // recovery key may set it), so the backup can be re-sealed to the kit.
        // (`commitRoster` then re-seals the backup to the kit and hands the
        // keyring, without the legacy backup key, to the others.)
        let kem = self.recovery_kem.take();
        // Signed by the recovery key from the kit; afterwards this browser is an admin.
        self.propose(rid, |r| {
            r.entries.push(entry);
            if let Some(k) = &kem {
                account::set_recovery_kem(r, k);
            }
        })?;
        self.recovery = None;
        let Some((_, s)) = &self.pending else { return Err(no_list()) };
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
