//! WebSocket frames between endpoints and the server (ADR 0003).
//!
//! One CBOR-encoded frame per binary WebSocket message. Requests carry a
//! `rid` chosen by the endpoint; the server answers with `Reply { rid, .. }`.
//! The server also sends unsolicited [`Push`] frames.

use serde::{Deserialize, Serialize};
use volery_crypto::encoding::lp_concat;

use crate::{Envelope, Error, Id, Result, roster::SignedRoster};

/// Largest envelope the server accepts, in bytes of CBOR (16 MiB). Prompts with
/// images must fit: images travel base64-encoded inside the encrypted payload,
/// so keep their total well under this (about 12 MB of base64).
pub const MAX_ENVELOPE: usize = 16 * 1024 * 1024;

/// Largest WebSocket message either side reads. Frames between
/// [`MAX_ENVELOPE`] and this get a `too_large` error reply instead of a dropped
/// connection; replies (history pages) stay below it too.
pub const MAX_MESSAGE: usize = MAX_ENVELOPE + 16 * 1024 * 1024;

/// Endpoint → server.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ClientFrame {
    /// Request id (echoed in the reply).
    pub rid: u32,
    /// The request.
    pub msg: Request,
}

/// Requests an endpoint can make.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum Request {
    // ---- unauthenticated -------------------------------------------------
    /// Server info (name, version, sign-up mode).
    Info,
    /// Create an account by uploading the genesis roster and the encrypted keyring backup.
    CreateAccount {
        /// Signed roster v1.
        roster: SignedRoster,
        /// `H(recovery secret)`; lets the kit holder find the backup.
        #[serde(with = "serde_bytes")]
        backup_id: Vec<u8>,
        /// Keyring sealed under a key derived from the recovery secret.
        #[serde(with = "serde_bytes")]
        backup: Vec<u8>,
        /// Sign-up token when the server requires one.
        signup_token: Option<String>,
    },
    /// Fetch an encrypted keyring backup by its id (recovery).
    FetchBackup {
        /// `H(recovery secret)`.
        #[serde(with = "serde_bytes")]
        backup_id: Vec<u8>,
    },
    /// Daemon asks to join an account.
    Enrol {
        /// Token from the install command.
        token: String,
        /// Daemon-chosen endpoint id.
        endpoint: Id,
        /// Device composite signature key.
        #[serde(with = "serde_bytes")]
        sig_pk: Vec<u8>,
        /// Device X-Wing key.
        #[serde(with = "serde_bytes")]
        kem_pk: Vec<u8>,
        /// Pairing MAC (proves possession of the install command's secret).
        #[serde(with = "serde_bytes")]
        mac: Vec<u8>,
        /// Hostname/OS sealed under a key derived from the pairing secret.
        #[serde(with = "serde_bytes")]
        info_ct: Vec<u8>,
    },
    /// Daemon polls whether its enrolment was approved.
    EnrolStatus {
        /// Token from the install command.
        token: String,
    },
    /// Start authenticating as an endpoint.
    Hello {
        /// Account.
        account: Id,
        /// Endpoint.
        endpoint: Id,
    },
    /// Answer the challenge from `Hello`.
    Auth {
        /// Composite signature over [`auth_message`].
        #[serde(with = "serde_bytes")]
        sig: Vec<u8>,
    },
    /// A new client offers itself for linking (shows a code to an existing client).
    LinkOffer {
        /// Random link id (part of the code).
        link_id: Id,
        /// The new client's endpoint id.
        endpoint: Id,
        /// Its signature key.
        #[serde(with = "serde_bytes")]
        sig_pk: Vec<u8>,
        /// Its KEM key.
        #[serde(with = "serde_bytes")]
        kem_pk: Vec<u8>,
        /// MAC under the link secret (like device pairing).
        #[serde(with = "serde_bytes")]
        mac: Vec<u8>,
    },
    /// The new client polls for the result of its link offer.
    LinkPoll {
        /// Link id.
        link_id: Id,
    },
    /// Roster chain of an account (recovery: the kit holder learned the account id
    /// from the backup). Contains only public keys and encrypted names.
    GetRosterFor {
        /// Account.
        account: Id,
    },
    /// Publish a roster without logging in (recovery). Authorised by the ARK
    /// signature on the roster itself, which only keyring holders can make.
    PublishRosterFor {
        /// Account.
        account: Id,
        /// Signed roster (must be the next version).
        roster: SignedRoster,
    },

    // ---- authenticated ---------------------------------------------------
    /// Route an envelope.
    Send {
        /// The envelope.
        env: Envelope,
    },
    /// Acknowledge delivery up to and including `cursor` (devices; frees their inbox).
    Ack {
        /// Highest processed cursor.
        cursor: u64,
    },
    /// Stored `Direct` envelopes for this client after `after` (clients only).
    Sync {
        /// Last cursor seen.
        after: u64,
    },
    /// Session index, newest activity first (clients only).
    ListSessions {
        /// Only sessions updated before this server time (ms); `None` = from the newest.
        before: Option<u64>,
        /// Max sessions.
        limit: u32,
    },
    /// A page of a session's records, oldest first in the reply (clients, and the session's device).
    GetRecords {
        /// Session.
        session: Id,
        /// Only records with index below this; `None` = the latest.
        before: Option<u64>,
        /// Max records.
        limit: u32,
    },
    /// Latest slot envelopes of the account (clients only).
    GetSlots,
    /// Account settings (clients only).
    GetSettings,
    /// Allow devices to send Web Push to this endpoint (clients only).
    RegisterPush {
        /// The browser's push service URL (`https://…`).
        endpoint: String,
    },
    /// Stop pushes to this endpoint (clients only).
    UnregisterPush {
        /// Push service URL.
        endpoint: String,
    },
    /// Relay an end-to-end encrypted notification (devices only). The server
    /// signs it with its VAPID key; the body is RFC 8291 ciphertext.
    SendPush {
        /// A push endpoint registered by one of the account's browsers.
        endpoint: String,
        /// `aes128gcm` body.
        #[serde(with = "serde_bytes")]
        body: Vec<u8>,
        /// `high` for approvals, `normal` otherwise.
        urgency: String,
        /// Replaces an earlier undelivered push with the same topic.
        topic: Option<String>,
    },
    /// Delete sessions with no activity for this many days; 0 keeps everything (admin clients only).
    SetRetention {
        /// Days.
        days: u32,
    },
    /// Delete a session and all its records (admin clients only).
    DeleteSession {
        /// Session.
        session: Id,
    },
    /// Full roster chain, oldest first.
    GetRoster,
    /// Publish the next roster version (clients only).
    PublishRoster {
        /// Signed roster.
        roster: SignedRoster,
    },
    /// Create a one-time enrolment token for a new device (clients only).
    CreateEnrolToken,
    /// Fetch a pending link offer (clients only).
    LinkGet {
        /// Link id from the new client's code.
        link_id: Id,
    },
    /// Approve a link offer by handing over the wrapped keyring (clients only).
    /// Must be preceded by publishing a roster that includes the new client.
    LinkComplete {
        /// Link id.
        link_id: Id,
        /// Keyring wrapped to the new client's KEM key.
        #[serde(with = "serde_bytes")]
        wrapped_keyring: Vec<u8>,
    },
    /// Replace the encrypted keyring backup (clients only; after key rotation).
    UpdateBackup {
        /// New backup id.
        #[serde(with = "serde_bytes")]
        backup_id: Vec<u8>,
        /// New backup.
        #[serde(with = "serde_bytes")]
        backup: Vec<u8>,
        /// The id it had before, when the recovery key was replaced (the id then changes).
        #[serde(default, skip_serializing_if = "Option::is_none", with = "serde_bytes")]
        replaces: Option<Vec<u8>>,
    },
    /// Who is online right now.
    Presence,
}

/// Server → endpoint.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum ServerFrame {
    /// Answer to a request.
    Reply {
        /// Echoed request id.
        rid: u32,
        /// Result.
        result: core::result::Result<Response, WireError>,
    },
    /// Unsolicited event.
    Push {
        /// The event.
        push: Push,
    },
}

/// Successful responses.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum Response {
    /// Generic success.
    Ok,
    /// Server info.
    Info {
        /// Server name.
        name: String,
        /// Software version.
        version: String,
        /// `first`, `open` or `token`.
        signup: String,
        /// Whether any account exists yet.
        has_accounts: bool,
        /// Release signing public key (hex) this server's downloads are signed
        /// with, if the operator configured one. Join codes pin it.
        #[serde(default)]
        release_key: Option<String>,
        /// VAPID public key (base64url) for `PushManager.subscribe`, if push is available.
        #[serde(default)]
        push_key: Option<String>,
        /// The server's clock (ms since 1970), so a client can tell its own is wrong.
        #[serde(default)]
        time: Option<u64>,
    },
    /// Account settings.
    Settings {
        /// Retention in days (0 = keep forever).
        retention_days: u32,
    },
    /// Encrypted keyring backup.
    Backup {
        /// Account id.
        account: Id,
        /// Sealed keyring.
        #[serde(with = "serde_bytes")]
        backup: Vec<u8>,
    },
    /// Auth challenge.
    Challenge {
        /// Random nonce.
        #[serde(with = "serde_bytes")]
        nonce: Vec<u8>,
        /// Server instance id (bound into the signature).
        server_id: Id,
    },
    /// Enrolment status.
    EnrolStatus {
        /// Account id once known.
        account: Option<Id>,
        /// Roster chain once approved (oldest first).
        roster: Option<Vec<SignedRoster>>,
    },
    /// Envelope accepted.
    Sent {
        /// Its session index (for session envelopes), otherwise its log cursor, or 0 if not stored.
        cursor: u64,
    },
    /// Session index page.
    Sessions {
        /// Sessions, newest activity first.
        sessions: Vec<SessionMeta>,
        /// Whether older sessions remain. A page can be shorter than the limit
        /// asked for (the server caps a page's size), so only this says when
        /// the index ends. Missing from older servers: then a short page is the end.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        more: Option<bool>,
    },
    /// A page of records.
    Records {
        /// `(index, envelope)`, oldest first.
        records: Vec<(u64, Envelope)>,
        /// The session's `Open` and every `Rekey`, so the page can be decrypted.
        keys: Vec<Envelope>,
        /// Total records in the session.
        count: u64,
    },
    /// Latest slots.
    Slots {
        /// Envelopes.
        slots: Vec<Envelope>,
    },
    /// End of a sync stream.
    SyncDone {
        /// Highest cursor sent.
        cursor: u64,
    },
    /// Roster chain, oldest first.
    Roster {
        /// Chain.
        chain: Vec<SignedRoster>,
    },
    /// New enrolment token.
    EnrolToken {
        /// Token.
        token: String,
        /// Unix seconds.
        expires_at: u64,
    },
    /// A link offer.
    LinkOffer {
        /// New client endpoint.
        endpoint: Id,
        /// Signature key.
        #[serde(with = "serde_bytes")]
        sig_pk: Vec<u8>,
        /// KEM key.
        #[serde(with = "serde_bytes")]
        kem_pk: Vec<u8>,
        /// MAC.
        #[serde(with = "serde_bytes")]
        mac: Vec<u8>,
    },
    /// Link result for the new client.
    LinkResult {
        /// Account, once approved.
        account: Option<Id>,
        /// Keyring wrapped to the new client.
        #[serde(with = "serde_bytes")]
        wrapped_keyring: Option<Vec<u8>>,
    },
    /// Online endpoints.
    Presence {
        /// Endpoint ids.
        online: Vec<Id>,
    },
}

/// What the server knows about a session (no content).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SessionMeta {
    /// Session id.
    pub session: Id,
    /// Device it runs on (first endpoint recipient of its `Open`).
    pub device: Option<Id>,
    /// Server time of the `Open`, ms.
    pub created: u64,
    /// Server time of the latest stored envelope, ms.
    pub updated: u64,
    /// Stored envelopes in the session.
    pub count: u64,
    /// The `Open` envelope (title, agent, task are inside, encrypted).
    pub open: Envelope,
}

/// Unsolicited events.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum Push {
    /// An envelope for this endpoint.
    Deliver {
        /// Server log cursor (what devices `Ack`); 0 if not stored.
        cursor: u64,
        /// Session index, for `Open`/`Record`/`Rekey` (gap detection, paging).
        #[serde(default)]
        index: Option<u64>,
        /// The envelope.
        env: Envelope,
    },
    /// A newer roster was published.
    Roster {
        /// The new signed roster.
        roster: SignedRoster,
    },
    /// An endpoint came online or went offline.
    Presence {
        /// Endpoint.
        endpoint: Id,
        /// Online?
        online: bool,
    },
    /// A device is waiting for approval (to clients).
    EnrolPending {
        /// Token it used.
        token: String,
        /// Its endpoint id.
        endpoint: Id,
        /// Signature key.
        #[serde(with = "serde_bytes")]
        sig_pk: Vec<u8>,
        /// KEM key.
        #[serde(with = "serde_bytes")]
        kem_pk: Vec<u8>,
        /// Pairing MAC.
        #[serde(with = "serde_bytes")]
        mac: Vec<u8>,
        /// Sealed hostname/OS.
        #[serde(with = "serde_bytes")]
        info_ct: Vec<u8>,
    },
}

/// Error reply.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WireError {
    /// Machine-readable code, e.g. `unauthorized`, `not_found`, `invalid`.
    pub code: String,
    /// Human-readable message.
    pub message: String,
}

impl WireError {
    /// Builds an error.
    pub fn new(code: &str, message: impl Into<String>) -> Self {
        Self { code: code.into(), message: message.into() }
    }
}

/// The bytes an endpoint signs (purpose `"ws-auth"`) to log in.
pub fn auth_message(server_id: &Id, nonce: &[u8], account: &Id, endpoint: &Id) -> Vec<u8> {
    lp_concat(&[server_id, nonce, account, endpoint])
}

fn to_cbor<T: Serialize>(v: &T) -> Vec<u8> {
    let mut out = Vec::new();
    ciborium::into_writer(v, &mut out).expect("in-memory write cannot fail");
    out
}

fn from_cbor<T: for<'de> Deserialize<'de>>(b: &[u8]) -> Result<T> {
    ciborium::from_reader(b).map_err(|e| Error::Decode(e.to_string()))
}

impl ClientFrame {
    /// Encodes for the wire.
    pub fn encode(&self) -> Vec<u8> {
        to_cbor(self)
    }
    /// Decodes from the wire.
    pub fn decode(b: &[u8]) -> Result<Self> {
        from_cbor(b)
    }
}

impl ServerFrame {
    /// Encodes for the wire.
    pub fn encode(&self) -> Vec<u8> {
        to_cbor(self)
    }
    /// Decodes from the wire.
    pub fn decode(b: &[u8]) -> Result<Self> {
        from_cbor(b)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_round_trip() {
        let f = ClientFrame { rid: 7, msg: Request::Sync { after: 42 } };
        assert_eq!(ClientFrame::decode(&f.encode()).unwrap(), f);
        let s = ServerFrame::Reply { rid: 7, result: Err(WireError::new("unauthorized", "nope")) };
        assert_eq!(ServerFrame::decode(&s.encode()).unwrap(), s);
        let p = ServerFrame::Push { push: Push::Presence { endpoint: [1; 16], online: true } };
        assert_eq!(ServerFrame::decode(&p.encode()).unwrap(), p);
    }
}

#[cfg(test)]
mod roundtrip_all {
    use super::*;

    #[test]
    fn every_request_with_bytes_round_trips() {
        let b = vec![1u8; 40];
        let reqs = vec![
            Request::LinkComplete { link_id: [3; 16], wrapped_keyring: b.clone() },
            Request::LinkOffer { link_id: [1; 16], endpoint: [2; 16], sig_pk: b.clone(), kem_pk: b.clone(), mac: b.clone() },
            Request::UpdateBackup { backup_id: b.clone(), backup: b.clone(), replaces: None },
            Request::FetchBackup { backup_id: b.clone() },
            Request::Auth { sig: b.clone() },
        ];
        for r in reqs {
            let f = ClientFrame { rid: 1, msg: r.clone() };
            assert_eq!(ClientFrame::decode(&f.encode()).map(|f| f.msg).map_err(|e| e.to_string()), Ok(r));
        }
    }
}
