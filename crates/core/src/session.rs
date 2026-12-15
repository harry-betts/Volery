//! Session key state and message sealing/opening (DESIGN.md §5.3, ADR 0006).
//!
//! A [`Session`] tracks, for one conversation as seen by one endpoint, the
//! epoch keys it knows and which envelopes it has already processed. Ordering
//! and gaps are the server's session index's job; integrity is the sender's
//! signature; replays are caught by envelope id.

use std::collections::{BTreeMap, HashSet};

use volery_crypto::{aead, rng, xwing};
use volery_protocol::{ACCOUNT_TARGET, Envelope, Header, Kind, Payload, Recipients, envelope, make_wrap, roster::Roster};

use crate::{Error, Id, Result, keys::Identity};

/// How an endpoint recovers payload keys from wraps.
pub enum Unwrapper<'a> {
    /// A device or orchestrator host: its own endpoint id + KEM secret.
    Endpoint(Id, &'a xwing::SecretKey),
    /// A client: the account KEM key(s), newest first.
    Account(Vec<&'a xwing::SecretKey>),
}

impl Unwrapper<'_> {
    fn unwrap(&self, env: &Envelope) -> Result<aead::Key> {
        match self {
            Unwrapper::Endpoint(id, sk) => Ok(volery_protocol::take_wrap(env, *id, sk)?),
            Unwrapper::Account(keys) => {
                for k in keys {
                    if let Ok(key) = volery_protocol::take_wrap(env, ACCOUNT_TARGET, k) {
                        return Ok(key);
                    }
                }
                Err(volery_protocol::Error::NoKey.into())
            }
        }
    }
}

/// A recipient of wrapped keys.
#[derive(Clone)]
pub struct WrapTarget {
    /// Endpoint id or [`ACCOUNT_TARGET`].
    pub id: Id,
    /// Its KEM public key.
    pub pk: xwing::PublicKey,
}

/// Wrap targets for the account's clients plus `endpoints`.
pub fn targets(roster: &Roster, endpoints: &[Id]) -> Result<Vec<WrapTarget>> {
    let mut t = vec![WrapTarget { id: ACCOUNT_TARGET, pk: roster.account_kem_key()? }];
    for e in endpoints {
        t.push(WrapTarget { id: *e, pk: roster.kem_key(e)? });
    }
    Ok(t)
}

/// Wrap targets for specific endpoints only (no account key).
pub fn endpoint_targets(roster: &Roster, endpoints: &[Id]) -> Result<Vec<WrapTarget>> {
    endpoints.iter().map(|e| Ok(WrapTarget { id: *e, pk: roster.kem_key(e)? })).collect()
}

/// Result of receiving an envelope.
// Returned and matched immediately, never stored in bulk, so the size gap is harmless.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, PartialEq)]
pub enum Received {
    /// A new message.
    New(Payload),
    /// Already processed (e.g. history re-fetch); safe to ignore.
    Duplicate,
}

/// One endpoint's view of one session.
pub struct Session {
    /// Account.
    pub account: Id,
    /// Session id.
    pub id: Id,
    /// Who this endpoint addresses its messages to in this session.
    pub recipients: Recipients,
    keys: BTreeMap<u32, aead::Key>,
    epoch: u32,
    seen: HashSet<Id>,
    sent_since_rekey: u32,
}

fn now_header(account: Id, me: Id, to: Recipients, session: Option<Id>, epoch: u32, kind: Kind) -> Result<Header> {
    let mut h = Header::new(crate::new_id()?, account, me, to, session, epoch, kind);
    h.ts = crate::now_ms();
    Ok(h)
}

impl Session {
    /// Starts a new session (the opener generates epoch 0's key).
    pub fn create(account: Id, id: Id, recipients: Recipients) -> Result<Self> {
        let mut keys = BTreeMap::new();
        keys.insert(0, rng::random_key()?);
        Ok(Self { account, id, recipients, keys, epoch: 0, seen: HashSet::new(), sent_since_rekey: 0 })
    }

    /// An empty session state that learns its keys from `Open`/`Rekey`
    /// envelopes ([`learn_keys`](Self::learn_keys)) before decrypting records.
    pub fn empty(account: Id, id: Id, recipients: Recipients) -> Self {
        Self { account, id, recipients, keys: BTreeMap::new(), epoch: 0, seen: HashSet::new(), sent_since_rekey: 0 }
    }

    /// Joins a session from its `Open` envelope. Returns the session and the opening payload.
    pub fn join(env: &Envelope, unwrapper: &Unwrapper<'_>, roster: &Roster, recipients: Recipients) -> Result<(Self, Payload)> {
        if env.header.kind != Kind::Open {
            return Err(Error::Invalid("not an Open envelope".into()));
        }
        let id = env.header.session.ok_or_else(|| Error::Invalid("Open without session".into()))?;
        let mut s = Self::empty(env.header.account, id, recipients);
        match s.receive(env, unwrapper, roster)? {
            Received::New(p) => Ok((s, p)),
            Received::Duplicate => Err(Error::Invalid("duplicate Open".into())),
        }
    }

    /// Learns epoch keys from `Open`/`Rekey` envelopes without treating them as new messages.
    pub fn learn_keys(&mut self, envs: &[Envelope], unwrapper: &Unwrapper<'_>, roster: &Roster) {
        for env in envs {
            let h = &env.header;
            if h.session != Some(self.id) || !matches!(h.kind, Kind::Open | Kind::Rekey) || self.keys.contains_key(&h.epoch) {
                continue;
            }
            let Ok(sender) = roster.historic_verifying_key(&h.from) else { continue };
            if envelope::verify(env, &sender).is_ok()
                && let Ok(k) = unwrapper.unwrap(env)
            {
                self.keys.insert(h.epoch, k);
                self.epoch = self.epoch.max(h.epoch);
            }
        }
    }

    /// Current epoch.
    pub fn epoch(&self) -> u32 {
        self.epoch
    }

    /// Envelopes sent since the last key rotation.
    pub fn sent_since_rekey(&self) -> u32 {
        self.sent_since_rekey
    }

    fn key(&self) -> Result<aead::Key> {
        self.keys.get(&self.epoch).cloned().ok_or_else(|| Error::Invalid("no key for the current epoch".into()))
    }

    fn sealed(&mut self, env: Envelope) -> Envelope {
        self.seen.insert(env.header.id);
        self.sent_since_rekey += 1;
        env
    }

    /// Seals the `Open` envelope (first message), wrapping the key to `wrap_to`.
    pub fn seal_open(&mut self, me: &Identity, payload: &Payload, wrap_to: &[WrapTarget]) -> Result<Envelope> {
        let h = now_header(self.account, me.id, self.recipients.clone(), Some(self.id), self.epoch, Kind::Open)?;
        let key = self.key()?;
        let wraps = wrap_to.iter().map(|t| make_wrap(&h, t.id, &t.pk, &key)).collect::<volery_protocol::Result<Vec<_>>>()?;
        let env = volery_protocol::seal(h, wraps, payload, &key, &me.sig)?;
        Ok(self.sealed(env))
    }

    /// Seals a durable record.
    pub fn seal(&mut self, me: &Identity, payload: &Payload) -> Result<Envelope> {
        let h = now_header(self.account, me.id, self.recipients.clone(), Some(self.id), self.epoch, Kind::Record)?;
        let env = volery_protocol::seal(h, vec![], payload, &self.key()?, &me.sig)?;
        Ok(self.sealed(env))
    }

    /// Seals a live (unstored) event.
    pub fn seal_live(&mut self, me: &Identity, payload: &Payload) -> Result<Envelope> {
        let h = now_header(self.account, me.id, self.recipients.clone(), Some(self.id), self.epoch, Kind::Live)?;
        let env = volery_protocol::seal(h, vec![], payload, &self.key()?, &me.sig)?;
        self.seen.insert(env.header.id);
        Ok(env)
    }

    /// Rotates to a new epoch key, wrapped to `wrap_to`.
    pub fn rekey(&mut self, me: &Identity, wrap_to: &[WrapTarget]) -> Result<Envelope> {
        self.epoch = self.keys.keys().max().map_or(0, |e| e + 1);
        let key = rng::random_key()?;
        self.keys.insert(self.epoch, key.clone());
        let h = now_header(self.account, me.id, self.recipients.clone(), Some(self.id), self.epoch, Kind::Rekey)?;
        let wraps = wrap_to.iter().map(|t| make_wrap(&h, t.id, &t.pk, &key)).collect::<volery_protocol::Result<Vec<_>>>()?;
        let env = volery_protocol::seal(h, wraps, &Payload::Rekey, &key, &me.sig)?;
        let env = self.sealed(env);
        self.sent_since_rekey = 0;
        Ok(env)
    }

    /// Forgets epoch keys older than the previous one (devices, for forward
    /// secrecy). The previous epoch stays readable for one more rotation: a
    /// browser may still be sending with it before it has seen the `Rekey`.
    pub fn forget_old_keys(&mut self) {
        let mut epochs: Vec<u32> = self.keys.keys().copied().collect();
        epochs.sort_unstable();
        let keep_from = epochs.iter().rev().nth(1).copied().unwrap_or(self.epoch);
        self.keys.retain(|e, _| *e >= keep_from);
    }

    /// Epoch keys, for persisting device-side session state.
    pub fn export_keys(&self) -> Vec<(u32, [u8; 32])> {
        self.keys.iter().map(|(e, k)| (*e, *k.as_bytes())).collect()
    }

    /// Restores persisted state.
    pub fn restore(account: Id, id: Id, recipients: Recipients, keys: &[(u32, [u8; 32])]) -> Self {
        let mut s = Self::empty(account, id, recipients);
        for (e, k) in keys {
            s.keys.insert(*e, aead::Key::from_bytes(*k));
            s.epoch = s.epoch.max(*e);
        }
        s
    }

    /// Verifies and decrypts an envelope from any participant.
    pub fn receive(&mut self, env: &Envelope, unwrapper: &Unwrapper<'_>, roster: &Roster) -> Result<Received> {
        let h = &env.header;
        if h.account != self.account || h.session != Some(self.id) {
            return Err(Error::Invalid("envelope for another session".into()));
        }
        if self.seen.contains(&h.id) {
            return Ok(Received::Duplicate);
        }
        // Stored history stays readable after its author was removed; live
        // traffic must come from a current member.
        let sender = if h.kind.in_session_log() { roster.historic_verifying_key(&h.from)? } else { roster.verifying_key(&h.from)? };
        // Signature first: never touch unauthenticated wraps or ciphertext.
        envelope::verify(env, &sender)?;
        if matches!(h.kind, Kind::Open | Kind::Rekey) && !self.keys.contains_key(&h.epoch) {
            let key = unwrapper.unwrap(env)?;
            self.keys.insert(h.epoch, key);
        }
        let key = self.keys.get(&h.epoch).ok_or_else(|| Error::Invalid(format!("no key for epoch {}", h.epoch)))?;
        let payload = volery_protocol::open(env, key, &sender)?;
        if h.epoch > self.epoch {
            self.epoch = h.epoch;
            self.sent_since_rekey = 0;
        }
        self.seen.insert(h.id);
        Ok(Received::New(payload))
    }
}

/// Seals a one-off stored message outside any session: a fresh key wrapped to each target.
pub fn seal_direct(account: Id, me: &Identity, to: Recipients, kind: Kind, wrap_to: &[WrapTarget], payload: &Payload) -> Result<Envelope> {
    let h = now_header(account, me.id, to, None, 0, kind)?;
    let key = rng::random_key()?;
    let wraps = wrap_to.iter().map(|t| make_wrap(&h, t.id, &t.pk, &key)).collect::<volery_protocol::Result<Vec<_>>>()?;
    Ok(volery_protocol::seal(h, wraps, payload, &key, &me.sig)?)
}

/// Seals a slot (replaceable state; the server keeps the latest per sender and name).
pub fn seal_slot(account: Id, me: &Identity, to: Recipients, name: &str, wrap_to: &[WrapTarget], payload: &Payload) -> Result<Envelope> {
    let mut h = now_header(account, me.id, to, None, 0, Kind::Slot)?;
    h.slot = Some(name.to_owned());
    let key = rng::random_key()?;
    let wraps = wrap_to.iter().map(|t| make_wrap(&h, t.id, &t.pk, &key)).collect::<volery_protocol::Result<Vec<_>>>()?;
    Ok(volery_protocol::seal(h, wraps, payload, &key, &me.sig)?)
}

/// Opens a non-session envelope (direct, slot, RPC). Returns the sender and payload.
pub fn open_direct(env: &Envelope, unwrapper: &Unwrapper<'_>, roster: &Roster) -> Result<(Id, Payload)> {
    if env.header.session.is_some() {
        return Err(Error::Invalid("session envelope passed to open_direct".into()));
    }
    let sender = roster.verifying_key(&env.header.from)?;
    envelope::verify(env, &sender)?;
    let key = unwrapper.unwrap(env)?;
    Ok((env.header.from, volery_protocol::open(env, &key, &sender)?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::account::{create_account, entry_for, next_roster};
    use volery_protocol::roster::Role;

    struct World {
        a: crate::account::NewAccount,
        dev: Identity,
        roster: Roster,
    }

    fn world() -> World {
        let a = create_account("laptop browser").unwrap();
        let dev = Identity::generate().unwrap();
        let e = entry_for(&a.keyring, Role::Device, dev.id, dev.sig_pk(), dev.kem_pk_bytes(), "nas").unwrap();
        let (roster, _) = next_roster(a.identity.id, &a.identity.sig, &a.signed, &a.roster, |r| r.entries.push(e)).unwrap();
        World { a, dev, roster }
    }

    #[test]
    fn client_device_conversation_and_paged_history() {
        let w = world();
        let me = &w.a.identity;
        let sid = crate::new_id().unwrap();
        let mut client = Session::create(w.a.keyring.account, sid, Recipients::endpoint_and_clients(w.dev.id)).unwrap();
        let open = Payload::SessionOpen { agent: "mock".into(), cwd: "".into(), title: None, prompt: "hi".into(), origin: None, task: None, workspace: None, start: None };
        let env = client.seal_open(me, &open, &targets(&w.roster, &[w.dev.id]).unwrap()).unwrap();
        assert_eq!(env.header.kind, Kind::Open);

        let dev_unwrap = Unwrapper::Endpoint(w.dev.id, &w.dev.kem);
        let (mut device, p) = Session::join(&env, &dev_unwrap, &w.roster, Recipients::clients()).unwrap();
        assert_eq!(p, open);

        let live = device.seal_live(&w.dev, &Payload::AgentUpdate { updates: vec![] }).unwrap();
        assert_eq!(live.header.kind, Kind::Live);
        let rec = device.seal(&w.dev, &Payload::AgentMessage { text: "done".into() }).unwrap();
        let acct = Unwrapper::Account(w.a.keyring.all_akks().collect());
        assert_eq!(client.receive(&rec, &acct, &w.roster).unwrap(), Received::New(Payload::AgentMessage { text: "done".into() }));
        assert_eq!(client.receive(&rec, &acct, &w.roster).unwrap(), Received::Duplicate);

        // Rotation, then a fresh browser view decrypts a page using only Open + Rekey.
        let rk = device.rekey(&w.dev, &targets(&w.roster, &[]).unwrap()).unwrap();
        device.forget_old_keys();
        let late = device.seal(&w.dev, &Payload::AgentMessage { text: "after rotation".into() }).unwrap();
        let mut fresh = Session::empty(w.a.keyring.account, sid, Recipients::endpoint_and_clients(w.dev.id));
        fresh.learn_keys(&[env.clone(), rk], &acct, &w.roster);
        assert!(matches!(fresh.receive(&rec, &acct, &w.roster).unwrap(), Received::New(_)));
        assert!(matches!(fresh.receive(&late, &acct, &w.roster).unwrap(), Received::New(_)));

        // Device state persists and restores.
        let restored = Session::restore(w.a.keyring.account, sid, Recipients::clients(), &device.export_keys());
        assert_eq!(restored.epoch(), 1);
    }

    #[test]
    fn rejects_strangers_and_tampering() {
        let w = world();
        let me = &w.a.identity;
        let sid = crate::new_id().unwrap();
        let mut client = Session::create(w.a.keyring.account, sid, Recipients::endpoint_and_clients(w.dev.id)).unwrap();
        let env = client.seal_open(me, &Payload::Prompt { text: "x".into(), images: vec![] }, &targets(&w.roster, &[w.dev.id]).unwrap()).unwrap();
        let dev_unwrap = Unwrapper::Endpoint(w.dev.id, &w.dev.kem);
        let (mut device, _) = Session::join(&env, &dev_unwrap, &w.roster, Recipients::clients()).unwrap();

        let stranger = Identity::generate().unwrap();
        let mut s2 = Session::create(w.a.keyring.account, sid, Recipients::clients()).unwrap();
        let fake = s2.seal(&stranger, &Payload::Cancel).unwrap();
        assert!(device.receive(&fake, &dev_unwrap, &w.roster).is_err());

        let mut m = client.seal(me, &Payload::Prompt { text: "y".into(), images: vec![] }).unwrap();
        m.header.ts += 1;
        assert!(device.receive(&m, &dev_unwrap, &w.roster).is_err(), "tampered header accepted");
    }

    #[test]
    fn direct_and_slot_messages() {
        let w = world();
        let info = Payload::Error { message: "hello clients".into() };
        let env = seal_direct(w.a.keyring.account, &w.dev, Recipients::clients(), Kind::Direct, &targets(&w.roster, &[]).unwrap(), &info).unwrap();
        let acct = Unwrapper::Account(w.a.keyring.all_akks().collect());
        assert_eq!(open_direct(&env, &acct, &w.roster).unwrap(), (w.dev.id, info.clone()));
        assert!(open_direct(&env, &Unwrapper::Endpoint(w.dev.id, &w.dev.kem), &w.roster).is_err());
        let slot = seal_slot(w.a.keyring.account, &w.dev, Recipients::clients(), "status", &targets(&w.roster, &[]).unwrap(), &info).unwrap();
        assert_eq!(slot.header.slot.as_deref(), Some("status"));
        assert_eq!(open_direct(&slot, &acct, &w.roster).unwrap().1, info);
    }

    #[test]
    fn history_by_a_removed_author_stays_readable_but_live_does_not() {
        let w = world();
        let sid = crate::new_id().unwrap();
        let mut device = Session::create(w.a.keyring.account, sid, Recipients::clients()).unwrap();
        let open = device.seal_open(&w.dev, &Payload::Prompt { text: "x".into(), images: vec![] }, &targets(&w.roster, &[]).unwrap()).unwrap();
        let rec = device.seal(&w.dev, &Payload::AgentMessage { text: "before removal".into() }).unwrap();
        let live = device.seal_live(&w.dev, &Payload::Cancel).unwrap();
        let mut removed = w.roster.clone();
        removed.entries.iter_mut().find(|e| e.id == w.dev.id).unwrap().revoked = true;
        let acct = Unwrapper::Account(w.a.keyring.all_akks().collect());
        let mut view = Session::empty(w.a.keyring.account, sid, Recipients::clients());
        view.learn_keys(&[open], &acct, &removed);
        assert!(matches!(view.receive(&rec, &acct, &removed).unwrap(), Received::New(_)));
        assert!(view.receive(&live, &acct, &removed).is_err(), "live traffic from a removed endpoint");
    }
}
