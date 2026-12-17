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
    /// Id of the session's `Open` once known: a second, different `Open` is refused.
    open_id: Option<Id>,
    /// Who may hand out epoch keys (`Rekey`): the opener and the session's
    /// device(s), from the `Open`. `None` until the `Open` is known.
    issuers: Option<Vec<Id>>,
}

/// `open_id` of a restored session: its real `Open` isn't kept, and no
/// envelope has this id (ids are random), so every `Open` is refused.
const RESTORED_OPEN: Id = [0; 16];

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
        Ok(Self { account, id, recipients, keys, epoch: 0, seen: HashSet::new(), sent_since_rekey: 0, open_id: None, issuers: None })
    }

    /// An empty session state that learns its keys from `Open`/`Rekey`
    /// envelopes ([`learn_keys`](Self::learn_keys)) before decrypting records.
    pub fn empty(account: Id, id: Id, recipients: Recipients) -> Self {
        Self { account, id, recipients, keys: BTreeMap::new(), epoch: 0, seen: HashSet::new(), sent_since_rekey: 0, open_id: None, issuers: None }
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
            if h.account != self.account || h.session != Some(self.id) || !matches!(h.kind, Kind::Open | Kind::Rekey) || self.keys.contains_key(&h.epoch) {
                continue;
            }
            let Ok(sender) = roster.historic_verifying_key(&h.from) else { continue };
            if envelope::verify(env, &sender).is_ok()
                && self.check_key_envelope(env).is_ok()
                && let Ok(k) = unwrapper.unwrap(env)
            {
                self.note_open(env);
                self.keys.insert(h.epoch, k);
                self.epoch = self.epoch.max(h.epoch);
            }
        }
    }

    /// Checks an `Open`/`Rekey` may hand out a key for this session: only one
    /// `Open` (at epoch 0) per session, and `Rekey`s only from the opener or
    /// the session's device. Without this any enrolled endpoint could push
    /// its own key into someone else's session and read what is sealed next.
    fn check_key_envelope(&self, env: &Envelope) -> Result<()> {
        let h = &env.header;
        match h.kind {
            Kind::Open => {
                if h.epoch != 0 {
                    return Err(Error::Invalid("an opening must be at epoch 0".into()));
                }
                if self.open_id.is_some_and(|o| o != h.id) {
                    return Err(Error::Invalid("a second opening for this session".into()));
                }
            }
            Kind::Rekey => {
                if h.epoch == 0 {
                    return Err(Error::Invalid("a key rotation can't replace epoch 0".into()));
                }
                match &self.issuers {
                    Some(ids) if ids.contains(&h.from) => {}
                    Some(_) => return Err(Error::Invalid("key rotation from an endpoint that isn't part of this session".into())),
                    None => return Err(Error::Invalid("key rotation before the session's opening".into())),
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// Remembers the `Open` (its id, and who may rotate keys from now on).
    fn note_open(&mut self, env: &Envelope) {
        let h = &env.header;
        if h.kind == Kind::Open && self.open_id.is_none() {
            self.open_id = Some(h.id);
            let mut ids = vec![h.from];
            ids.extend(h.to.endpoints.iter().copied().filter(|e| *e != h.from));
            self.issuers = Some(ids);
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
        self.note_open(&env);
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
        self.epoch = match self.keys.keys().max() {
            Some(e) => e.checked_add(1).ok_or_else(|| Error::Invalid("this session has run out of key epochs".into()))?,
            None => 0,
        };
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

    /// Restores persisted endpoint-side state (a device's own sessions, or the
    /// child sessions an orchestrator opened on other devices). The `Open` is
    /// long past, so a new one is refused; key rotations are taken only from
    /// the endpoints this side addresses: none for a session opened by a
    /// browser (only the device itself rotates it), the opening orchestrator
    /// for an orchestrated session, the child's device for an orchestrator's
    /// child session (it rotates after every turn).
    pub fn restore(account: Id, id: Id, recipients: Recipients, keys: &[(u32, [u8; 32])]) -> Self {
        let issuers = recipients.endpoints.clone();
        let mut s = Self::empty(account, id, recipients);
        s.issuers = Some(issuers);
        s.open_id = Some(RESTORED_OPEN);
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
        self.check_key_envelope(env)?;
        let mut learned = None;
        if matches!(h.kind, Kind::Open | Kind::Rekey) && !self.keys.contains_key(&h.epoch) {
            learned = Some(unwrapper.unwrap(env)?);
        }
        let key = match &learned {
            Some(k) => k,
            None => self.keys.get(&h.epoch).ok_or_else(|| Error::Invalid(format!("no key for epoch {}", h.epoch)))?,
        };
        // Already verified above: decrypt without checking the signature again.
        let payload = volery_protocol::envelope::decrypt_verified(env, key)?;
        // Keep a new key only once its envelope decrypted under it.
        if let Some(k) = learned {
            self.keys.insert(h.epoch, k);
        }
        self.note_open(env);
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
    Ok((env.header.from, volery_protocol::envelope::decrypt_verified(env, &key)?))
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
        let open = Payload::SessionOpen { agent: "mock".into(), cwd: "".into(), title: None, prompt: "hi".into(), origin: None, task: None, workspace: None, start: None, read_only: None, schedule: None };
        let env = client.seal_open(me, &open, &targets(&w.roster, &[w.dev.id]).unwrap()).unwrap();
        assert_eq!(env.header.kind, Kind::Open);

        let dev_unwrap = Unwrapper::Endpoint(w.dev.id, &w.dev.kem);
        let (mut device, p) = Session::join(&env, &dev_unwrap, &w.roster, Recipients::clients()).unwrap();
        assert_eq!(p, open);

        let live = device.seal_live(&w.dev, &Payload::AgentUpdate { updates: vec![] }).unwrap();
        assert_eq!(live.header.kind, Kind::Live);
        let rec = device.seal(&w.dev, &Payload::AgentMessage { parent: None, text: "done".into() }).unwrap();
        let acct = Unwrapper::Account(w.a.keyring.all_akks().collect());
        assert_eq!(client.receive(&rec, &acct, &w.roster).unwrap(), Received::New(Payload::AgentMessage { parent: None, text: "done".into() }));
        assert_eq!(client.receive(&rec, &acct, &w.roster).unwrap(), Received::Duplicate);

        // Rotation, then a fresh browser view decrypts a page using only Open + Rekey.
        let rk = device.rekey(&w.dev, &targets(&w.roster, &[]).unwrap()).unwrap();
        device.forget_old_keys();
        let late = device.seal(&w.dev, &Payload::AgentMessage { parent: None, text: "after rotation".into() }).unwrap();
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
        let rec = device.seal(&w.dev, &Payload::AgentMessage { parent: None, text: "before removal".into() }).unwrap();
        let live = device.seal_live(&w.dev, &Payload::Cancel).unwrap();
        let mut removed = w.roster.clone();
        removed.entries.iter_mut().find(|e| e.id == w.dev.id).unwrap().revoked = true;
        let acct = Unwrapper::Account(w.a.keyring.all_akks().collect());
        let mut view = Session::empty(w.a.keyring.account, sid, Recipients::clients());
        view.learn_keys(&[open], &acct, &removed);
        assert!(matches!(view.receive(&rec, &acct, &removed).unwrap(), Received::New(_)));
        assert!(view.receive(&live, &acct, &removed).is_err(), "live traffic from a removed endpoint");
    }

    #[test]
    fn only_the_sessions_own_endpoints_can_hand_out_keys() {
        let w = world();
        // A second device, enrolled in the same account but not part of the session.
        let x = Identity::generate().unwrap();
        let e = entry_for(&w.a.keyring, Role::Device, x.id, x.sig_pk(), x.kem_pk_bytes(), "other").unwrap();
        let signed = w.roster.sign(w.a.identity.id, &w.a.identity.sig).unwrap();
        let (roster, _) = next_roster(w.a.identity.id, &w.a.identity.sig, &signed, &w.roster, |r| r.entries.push(e)).unwrap();

        let sid = crate::new_id().unwrap();
        let mut client = Session::create(w.a.keyring.account, sid, Recipients::endpoint_and_clients(w.dev.id)).unwrap();
        let open = client.seal_open(&w.a.identity, &Payload::Prompt { text: "x".into(), images: vec![] }, &targets(&roster, &[w.dev.id]).unwrap()).unwrap();
        let dev_unwrap = Unwrapper::Endpoint(w.dev.id, &w.dev.kem);
        let (mut device, _) = Session::join(&open, &dev_unwrap, &roster, Recipients::clients()).unwrap();
        let acct = Unwrapper::Account(w.a.keyring.all_akks().collect());

        // X forges a rotation into the session, wrapped to everyone.
        let mut forged = Session::create(w.a.keyring.account, sid, Recipients::endpoint_and_clients(w.dev.id)).unwrap();
        let rk = forged.rekey(&x, &targets(&roster, &[w.dev.id]).unwrap()).unwrap();
        assert!(device.receive(&rk, &dev_unwrap, &roster).is_err(), "device took a key from a stranger");
        assert!(client.receive(&rk, &acct, &roster).is_err(), "browser took a key from a stranger");
        assert_eq!(client.epoch(), 0);
        let mut view = Session::empty(w.a.keyring.account, sid, Recipients::clients());
        view.learn_keys(&[open.clone(), rk.clone()], &acct, &roster);
        assert_eq!(view.epoch(), 0);

        // A second Open for a known session is refused too.
        let mut other = Session::create(w.a.keyring.account, sid, Recipients::endpoint_and_clients(w.dev.id)).unwrap();
        let fake_open = other.seal_open(&x, &Payload::Prompt { text: "y".into(), images: vec![] }, &targets(&roster, &[w.dev.id]).unwrap()).unwrap();
        assert!(client.receive(&fake_open, &acct, &roster).is_err());

        // The session's own device still rotates normally.
        let real = device.rekey(&w.dev, &targets(&roster, &[]).unwrap()).unwrap();
        assert!(matches!(client.receive(&real, &acct, &roster).unwrap(), Received::New(_)));
        assert_eq!(client.epoch(), 1);

        // A restored device session takes no keys from anyone else, nor a new opening.
        let mut restored = Session::restore(w.a.keyring.account, sid, Recipients::clients(), &device.export_keys());
        assert!(restored.receive(&rk, &dev_unwrap, &roster).is_err());
        assert!(restored.receive(&fake_open, &dev_unwrap, &roster).is_err());
    }

    #[test]
    fn restored_orchestrator_child_still_takes_the_devices_rotations() {
        let w = world();
        // The orchestrator host O opens a child session on device D.
        let o = Identity::generate().unwrap();
        let e = entry_for(&w.a.keyring, Role::Device, o.id, o.sig_pk(), o.kem_pk_bytes(), "orchestrator").unwrap();
        let signed = w.roster.sign(w.a.identity.id, &w.a.identity.sig).unwrap();
        let (roster, _) = next_roster(w.a.identity.id, &w.a.identity.sig, &signed, &w.roster, |r| r.entries.push(e)).unwrap();
        let sid = crate::new_id().unwrap();
        let mut child = Session::create(w.a.keyring.account, sid, Recipients::endpoint_and_clients(w.dev.id)).unwrap();
        let open = child.seal_open(&o, &Payload::Prompt { text: "x".into(), images: vec![] }, &targets(&roster, &[w.dev.id, o.id]).unwrap()).unwrap();
        let dev_unwrap = Unwrapper::Endpoint(w.dev.id, &w.dev.kem);
        let mut on_dev = Recipients::clients();
        on_dev.endpoints.push(o.id);
        let (mut device, _) = Session::join(&open, &dev_unwrap, &roster, on_dev.clone()).unwrap();

        // O restarts and restores the child the way the daemon does.
        let o_unwrap = Unwrapper::Endpoint(o.id, &o.kem);
        let mut restored = Session::restore(w.a.keyring.account, sid, Recipients::endpoint_and_clients(w.dev.id), &child.export_keys());
        let rk = device.rekey(&w.dev, &targets(&roster, &[o.id]).unwrap()).unwrap();
        assert!(matches!(restored.receive(&rk, &o_unwrap, &roster).unwrap(), Received::New(_)));
        let after = device.seal(&w.dev, &Payload::AgentMessage { parent: None, text: "after".into() }).unwrap();
        assert!(matches!(restored.receive(&after, &o_unwrap, &roster).unwrap(), Received::New(_)));
        assert_eq!(restored.epoch(), 1);
        // A second opening for the child is still refused.
        let mut other = Session::create(w.a.keyring.account, sid, Recipients::endpoint_and_clients(w.dev.id)).unwrap();
        let fake = other.seal_open(&w.dev, &Payload::Cancel, &targets(&roster, &[o.id]).unwrap()).unwrap();
        assert!(restored.receive(&fake, &o_unwrap, &roster).is_err());

        // D restarts too: its restored copy takes O's rotations but nobody else's.
        let mut dev_restored = Session::restore(w.a.keyring.account, sid, on_dev, &device.export_keys());
        let rk2 = restored.rekey(&o, &targets(&roster, &[w.dev.id]).unwrap()).unwrap();
        assert!(matches!(dev_restored.receive(&rk2, &dev_unwrap, &roster).unwrap(), Received::New(_)));
        let mut stranger = Session::create(w.a.keyring.account, sid, Recipients::clients()).unwrap();
        stranger.keys.insert(5, rng::random_key().unwrap());
        stranger.epoch = 5;
        let forged = stranger.rekey(&w.a.identity, &targets(&roster, &[w.dev.id]).unwrap()).unwrap();
        assert!(dev_restored.receive(&forged, &dev_unwrap, &roster).is_err());
    }

    #[test]
    fn rekey_never_wraps_around() {
        let sid = crate::new_id().unwrap();
        let dev = Identity::generate().unwrap();
        let mut s = Session::restore([1; 16], sid, Recipients::clients(), &[(u32::MAX, [7; 32])]);
        assert!(s.rekey(&dev, &[]).is_err());
        assert_eq!(s.epoch(), u32::MAX);
    }
}
