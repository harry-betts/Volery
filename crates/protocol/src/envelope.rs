//! Envelopes: the routing layer (DESIGN.md §8.2, ADR 0003).
//!
//! ```text
//! header_bytes = lp(version) || lp(suite) || lp(id) || lp(account) || lp(from) || lp(recipients)
//!             || lp(session) || lp(epoch) || lp(kind) || lp(slot) || lp(ts)
//! wraps_bytes  = lp(lp(target) || lp(data)) ...
//! ct  = XChaCha20-Poly1305.seal(K, aad = header_bytes, pad(cbor(payload)))
//! sig = Composite.Sign(sender, "envelope", header_bytes || lp(wraps_bytes) || lp(ct))
//! ```
//!
//! Every header field is authenticated twice: as AEAD associated data and under
//! the sender's signature. The server reads headers but can't change a bit.

use serde::{Deserialize, Serialize};
use volery_crypto::{
    aead,
    encoding::{lp_concat, put_lp},
    sig, wrap, xwing,
};

use crate::{Error, Id, Payload, Result, VERSION};

/// Wrap target meaning "the account KEM key" (readable by every client).
pub const ACCOUNT_TARGET: Id = [0xff; 16];

/// What kind of envelope this is, which decides how the server treats it
/// (ADR 0006). Visible to the server; the content isn't.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// Starts a session (index 0; carries wrapped session keys). Stored.
    Open,
    /// Durable, compacted session content. Stored; the server assigns its index.
    Record,
    /// Rotates a session's epoch key. Stored.
    Rekey,
    /// Streaming session content (ACP deltas). Forwarded, never stored.
    Live,
    /// Replaceable state: the server keeps only the latest per (sender, slot name).
    Slot,
    /// One-off stored message outside a session (key wrapped per envelope).
    Direct,
    /// Browser → device request. Forwarded, never stored.
    Rpc,
    /// Device → requesting browser reply. Forwarded, never stored.
    RpcReply,
}

impl Kind {
    fn tag(self) -> u8 {
        match self {
            Kind::Open => 1,
            Kind::Record => 2,
            Kind::Rekey => 3,
            Kind::Live => 4,
            Kind::Slot => 5,
            Kind::Direct => 6,
            Kind::Rpc => 7,
            Kind::RpcReply => 8,
        }
    }

    /// Does the server keep this kind?
    pub fn stored(self) -> bool {
        matches!(self, Kind::Open | Kind::Record | Kind::Rekey | Kind::Slot | Kind::Direct)
    }

    /// Does this kind belong to a session (and get a session index)?
    pub fn in_session_log(self) -> bool {
        matches!(self, Kind::Open | Kind::Record | Kind::Rekey)
    }
}

/// Who an envelope is for.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Recipients {
    /// Specific endpoints (devices or clients).
    pub endpoints: Vec<Id>,
    /// Also every client of the account.
    pub clients: bool,
}

impl Recipients {
    /// Only the account's clients.
    pub fn clients() -> Self {
        Self { endpoints: vec![], clients: true }
    }
    /// One endpoint plus the account's clients.
    pub fn endpoint_and_clients(id: Id) -> Self {
        Self { endpoints: vec![id], clients: true }
    }
    /// Specific endpoints only (no clients broadcast).
    pub fn only(ids: Vec<Id>) -> Self {
        Self { endpoints: ids, clients: false }
    }
}

/// The cleartext, authenticated part of an envelope.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Header {
    /// Protocol version ([`VERSION`]).
    pub v: u8,
    /// Crypto suite ([`volery_crypto::SUITE`]).
    pub suite: u8,
    /// Random envelope id.
    pub id: Id,
    /// Account the envelope belongs to.
    pub account: Id,
    /// Sending endpoint.
    pub from: Id,
    /// Recipients.
    pub to: Recipients,
    /// Session, if any.
    pub session: Option<Id>,
    /// Session key epoch.
    pub epoch: u32,
    /// Envelope kind.
    pub kind: Kind,
    /// Slot name for `Kind::Slot` (e.g. `"status"`, `"sessions"`, `"policy"`).
    #[serde(default)]
    pub slot: Option<String>,
    /// Sender's clock when sealed, Unix milliseconds (signed, so the server can't
    /// change it; a sender can lie about its own time).
    #[serde(default)]
    pub ts: u64,
}

/// A payload key wrapped for one recipient.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Wrap {
    /// Endpoint id, or [`ACCOUNT_TARGET`].
    pub target: Id,
    /// Output of [`volery_crypto::wrap::wrap_key`].
    #[serde(with = "serde_bytes")]
    pub data: Vec<u8>,
}

/// A sealed, signed envelope as it travels over the wire.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Envelope {
    /// Authenticated cleartext header.
    pub header: Header,
    /// Wrapped payload keys (on `Open`, `Rekey` and `Direct` envelopes).
    #[serde(default)]
    pub wraps: Vec<Wrap>,
    /// Encrypted payload.
    #[serde(with = "serde_bytes")]
    pub ct: Vec<u8>,
    /// Composite signature.
    #[serde(with = "serde_bytes")]
    pub sig: Vec<u8>,
}

impl Header {
    /// Builds a header with the current version and suite.
    #[allow(clippy::too_many_arguments)]
    pub fn new(id: Id, account: Id, from: Id, to: Recipients, session: Option<Id>, epoch: u32, kind: Kind) -> Self {
        Self { v: VERSION, suite: volery_crypto::SUITE, id, account, from, to, session, epoch, kind, slot: None, ts: 0 }
    }

    /// Canonical, unambiguous header encoding used as AAD and signed data.
    pub fn bytes(&self) -> Vec<u8> {
        let mut to = vec![u8::from(self.to.clients)];
        for id in &self.to.endpoints {
            put_lp(&mut to, id);
        }
        let session = match &self.session {
            None => vec![0u8],
            Some(s) => [&[1u8][..], s].concat(),
        };
        lp_concat(&[
            &[self.v],
            &[self.suite],
            &self.id,
            &self.account,
            &self.from,
            &to,
            &session,
            &self.epoch.to_be_bytes(),
            &[self.kind.tag()],
            self.slot.as_deref().unwrap_or("").as_bytes(),
            &self.ts.to_be_bytes(),
        ])
    }

    /// The scope keys are wrapped for: the session, or this envelope for one-off messages.
    pub fn wrap_scope(&self) -> Id {
        self.session.unwrap_or(self.id)
    }
}

/// Context string binding a wrapped key to (account, scope, epoch).
pub fn wrap_context(account: &Id, scope: &Id, epoch: u32) -> Vec<u8> {
    lp_concat(&[b"payload-key", account, scope, &epoch.to_be_bytes()])
}

/// Wraps `key` for `target` (an endpoint KEM key or the account KEM key).
pub fn make_wrap(header: &Header, target: Id, recipient: &xwing::PublicKey, key: &aead::Key) -> Result<Wrap> {
    let ctx = wrap_context(&header.account, &header.wrap_scope(), header.epoch);
    Ok(Wrap { target, data: wrap::wrap_key(recipient, &ctx, key)? })
}

/// Finds and unwraps the payload key addressed to `target`.
pub fn take_wrap(env: &Envelope, target: Id, secret: &xwing::SecretKey) -> Result<aead::Key> {
    let w = env.wraps.iter().find(|w| w.target == target).ok_or(Error::NoKey)?;
    let ctx = wrap_context(&env.header.account, &env.header.wrap_scope(), env.header.epoch);
    Ok(wrap::unwrap_key(secret, &ctx, &w.data)?)
}

fn wraps_bytes(wraps: &[Wrap]) -> Vec<u8> {
    let mut b = Vec::new();
    for w in wraps {
        put_lp(&mut b, &lp_concat(&[&w.target, &w.data]));
    }
    b
}

fn signed_bytes(header_bytes: &[u8], wraps: &[Wrap], ct: &[u8]) -> Vec<u8> {
    let mut m = header_bytes.to_vec();
    put_lp(&mut m, &wraps_bytes(wraps));
    put_lp(&mut m, ct);
    m
}

/// Padding buckets (DESIGN.md §7, metadata minimisation).
const BUCKETS: [usize; 5] = [256, 1024, 4096, 16384, 65536];

fn pad(mut data: Vec<u8>) -> Vec<u8> {
    // data || 0x80 || 0x00*   (ISO/IEC 7816-4 style)
    let min = data.len() + 1;
    let target = BUCKETS.iter().copied().find(|b| *b >= min).unwrap_or(min.div_ceil(65536) * 65536);
    data.push(0x80);
    data.resize(target, 0);
    data
}

fn unpad(mut data: Vec<u8>) -> Result<Vec<u8>> {
    while let Some(&b) = data.last() {
        data.pop();
        match b {
            0x00 => continue,
            0x80 => return Ok(data),
            _ => break,
        }
    }
    Err(Error::Decode("bad padding".into()))
}

/// Encrypts and signs `payload` under `header`, with `key`, attaching `wraps`.
pub fn seal(header: Header, wraps: Vec<Wrap>, payload: &Payload, key: &aead::Key, signer: &sig::SigningKey) -> Result<Envelope> {
    if header.v != VERSION || header.suite != volery_crypto::SUITE {
        return Err(Error::Unsupported);
    }
    let mut plain = Vec::new();
    ciborium::into_writer(payload, &mut plain).map_err(|e| Error::Decode(e.to_string()))?;
    let hb = header.bytes();
    let ct = aead::seal(key, &hb, &pad(plain))?;
    let sig = signer.sign("envelope", &signed_bytes(&hb, &wraps, &ct))?;
    Ok(Envelope { header, wraps, ct, sig: sig.as_bytes().to_vec() })
}

/// Verifies only the sender's signature (what the server can also check).
pub fn verify(env: &Envelope, sender: &sig::VerifyingKey) -> Result<()> {
    if env.header.v != VERSION || env.header.suite != volery_crypto::SUITE {
        return Err(Error::Unsupported);
    }
    let s = sig::Signature::from_bytes(&env.sig)?;
    sender.verify("envelope", &signed_bytes(&env.header.bytes(), &env.wraps, &env.ct), &s)?;
    Ok(())
}

/// Verifies the sender's signature, then decrypts with `key`.
///
/// The caller must look `sender` up in the pinned roster (rejecting revoked
/// endpoints) and de-duplicate by envelope id.
pub fn open(env: &Envelope, key: &aead::Key, sender: &sig::VerifyingKey) -> Result<Payload> {
    verify(env, sender)?;
    decrypt_verified(env, key)
}

/// Decrypts an envelope whose signature the caller has *already* checked with
/// [`verify`] (saves a second ML-DSA + Ed25519 verification). Never call it on
/// an unverified envelope.
pub fn decrypt_verified(env: &Envelope, key: &aead::Key) -> Result<Payload> {
    if env.header.v != VERSION || env.header.suite != volery_crypto::SUITE {
        return Err(Error::Unsupported);
    }
    let plain = unpad(aead::open(key, &env.header.bytes(), &env.ct)?)?;
    ciborium::from_reader(plain.as_slice()).map_err(|e| Error::Decode(e.to_string()))
}

impl Envelope {
    /// CBOR wire encoding.
    pub fn to_cbor(&self) -> Vec<u8> {
        let mut out = Vec::new();
        ciborium::into_writer(self, &mut out).expect("in-memory write cannot fail");
        out
    }

    /// Parses the CBOR wire encoding.
    pub fn from_cbor(bytes: &[u8]) -> Result<Self> {
        ciborium::from_reader(bytes).map_err(|e| Error::Decode(e.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::payload::Payload;
    use volery_crypto::rng;

    fn header(seq: u64) -> Header {
        { let _ = seq; Header::new([1; 16], [2; 16], [3; 16], Recipients::endpoint_and_clients([4; 16]), Some([5; 16]), 0, Kind::Record) }
    }

    fn prompt() -> Payload {
        Payload::Prompt { text: "df -h on the NAS please".into(), images: vec![] }
    }

    #[test]
    fn round_trip_over_cbor() {
        let k = rng::random_key().unwrap();
        let sk = sig::SigningKey::generate().unwrap();
        let env = seal(header(0), vec![], &prompt(), &k, &sk).unwrap();
        let wire = Envelope::from_cbor(&env.to_cbor()).unwrap();
        assert_eq!(open(&wire, &k, sk.verifying_key()).unwrap(), prompt());
        assert_eq!(env.ct.len(), 256 + aead::OVERHEAD);
    }

    #[test]
    fn wraps_deliver_the_key_and_are_signed() {
        let sk = sig::SigningKey::generate().unwrap();
        let (dev_sk, dev_pk) = xwing::SecretKey::generate().unwrap();
        let (acct_sk, acct_pk) = xwing::SecretKey::generate().unwrap();
        let k = rng::random_key().unwrap();
        let mut h = header(0);
        h.kind = Kind::Open;
        let wraps = vec![make_wrap(&h, [4; 16], &dev_pk, &k).unwrap(), make_wrap(&h, ACCOUNT_TARGET, &acct_pk, &k).unwrap()];
        let env = seal(h, wraps, &prompt(), &k, &sk).unwrap();

        let k_dev = take_wrap(&env, [4; 16], &dev_sk).unwrap();
        let k_acct = take_wrap(&env, ACCOUNT_TARGET, &acct_sk).unwrap();
        assert_eq!(open(&env, &k_dev, sk.verifying_key()).unwrap(), prompt());
        assert_eq!(k_acct.as_bytes(), k.as_bytes());
        assert!(matches!(take_wrap(&env, [9; 16], &dev_sk), Err(Error::NoKey)));

        // Dropping or swapping a wrap breaks the signature.
        let mut e = env.clone();
        e.wraps.pop();
        assert!(verify(&e, sk.verifying_key()).is_err());
        let mut e = env.clone();
        e.wraps.swap(0, 1);
        assert!(verify(&e, sk.verifying_key()).is_err());
        // A wrap is bound to its (account, session, epoch).
        let mut e = env.clone();
        e.header.epoch = 1;
        assert!(take_wrap(&e, [4; 16], &dev_sk).is_err());
    }

    #[test]
    fn any_header_change_is_rejected() {
        let k = rng::random_key().unwrap();
        let sk = sig::SigningKey::generate().unwrap();
        let env = seal(header(7), vec![], &prompt(), &k, &sk).unwrap();
        type Mutation = Box<dyn Fn(&mut Header)>;
        let mutations: Vec<Mutation> = vec![
            Box::new(|h| h.id[0] ^= 1),
            Box::new(|h| h.account[0] ^= 1),
            Box::new(|h| h.from[0] ^= 1),
            Box::new(|h| h.to = Recipients::clients()),
            Box::new(|h| h.to.endpoints.push([9; 16])),
            Box::new(|h| h.session = None),
            Box::new(|h| h.epoch += 1),
            Box::new(|h| h.kind = Kind::Live),
            Box::new(|h| h.slot = Some("status".into())),
            Box::new(|h| h.ts += 1),
        ];
        for (i, m) in mutations.iter().enumerate() {
            let mut e = env.clone();
            m(&mut e.header);
            assert!(open(&e, &k, sk.verifying_key()).is_err(), "mutation {i} accepted");
        }
    }

    #[test]
    fn wrong_sender_or_key_or_ciphertext_rejected() {
        let k = rng::random_key().unwrap();
        let sk = sig::SigningKey::generate().unwrap();
        let env = seal(header(0), vec![], &prompt(), &k, &sk).unwrap();
        let impostor = sig::SigningKey::generate().unwrap();
        assert!(open(&env, &k, impostor.verifying_key()).is_err());
        assert!(open(&env, &rng::random_key().unwrap(), sk.verifying_key()).is_err());
        let mut e = env.clone();
        e.ct[40] ^= 1;
        assert!(open(&e, &k, sk.verifying_key()).is_err());
    }

    #[test]
    fn padding_round_trips_at_bucket_edges() {
        for n in [0usize, 1, 254, 255, 256, 1023, 1024, 70_000] {
            let data: Vec<u8> = (0..n).map(|i| (i % 251) as u8).collect();
            let p = pad(data.clone());
            assert!(BUCKETS.contains(&p.len()) || p.len().is_multiple_of(65536), "len {n} -> {}", p.len());
            assert_eq!(unpad(p).unwrap(), data);
        }
    }
}
