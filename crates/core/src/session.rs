//! Session key state and message sealing/opening (DESIGN.md §6.5).
//!
//! A [`Session`] tracks, for one conversation as seen by one endpoint:
//! the epoch keys it knows, its own send chain, and every sender's receive
//! chain (seq + hash link), so dropped, reordered or replayed envelopes are
//! detected. The same type serves browsers, devices and orchestrator hosts;
//! what differs is which wrap target they unwrap with ([`Unwrapper`]).

use std::collections::{BTreeMap, HashMap, HashSet};

use volery_crypto::{aead, rng, xwing};
use volery_protocol::{
    ACCOUNT_TARGET, Envelope, Header, Kind, Payload, Recipients, envelope, make_wrap,
    roster::Roster,
};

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

/// Wrap targets for a session between the account's clients and `endpoints`.
pub fn targets(roster: &Roster, endpoints: &[Id]) -> Result<Vec<WrapTarget>> {
    let mut t = vec![WrapTarget { id: ACCOUNT_TARGET, pk: roster.account_kem_key()? }];
    for e in endpoints {
        t.push(WrapTarget { id: *e, pk: roster.kem_key(e)? });
    }
    Ok(t)
}

/// Result of receiving an envelope.
// Returned and matched immediately, never stored in bulk, so the size gap is harmless.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, PartialEq)]
pub enum Received {
    /// A new message.
    New(Payload),
    /// Already processed (e.g. history re-sync); safe to ignore.
    Duplicate,
}

#[derive(Clone, Copy)]
struct Chain {
    next: u64,
    prev: [u8; 32],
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
    chains: HashMap<Id, Chain>,
    seen: HashSet<Id>,
    sent_since_rekey: u32,
}

impl Session {
    /// Starts a new session (the opener generates epoch 0's key).
    pub fn create(account: Id, id: Id, recipients: Recipients) -> Result<Self> {
        let mut keys = BTreeMap::new();
        keys.insert(0, rng::random_key()?);
        Ok(Self { account, id, recipients, keys, epoch: 0, chains: HashMap::new(), seen: HashSet::new(), sent_since_rekey: 0 })
    }

    /// Joins a session from its `Open` envelope. Returns the session and the
    /// opening payload. `recipients` is who *this* endpoint will address.
    pub fn join(env: &Envelope, unwrapper: &Unwrapper<'_>, roster: &Roster, recipients: Recipients) -> Result<(Self, Payload)> {
        if env.header.kind != Kind::Open {
            return Err(Error::Invalid("not an Open envelope".into()));
        }
        let id = env.header.session.ok_or_else(|| Error::Invalid("Open without session".into()))?;
        let key = unwrapper.unwrap(env)?;
        let mut keys = BTreeMap::new();
        keys.insert(env.header.epoch, key);
        let mut s = Self {
            account: env.header.account,
            id,
            recipients,
            keys,
            epoch: env.header.epoch,
            chains: HashMap::new(),
            seen: HashSet::new(),
            sent_since_rekey: 0,
        };
        match s.receive(env, unwrapper, roster)? {
            Received::New(p) => Ok((s, p)),
            Received::Duplicate => Err(Error::Invalid("duplicate Open".into())),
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

    fn header(&mut self, me: &Identity, kind: Kind) -> Result<Header> {
        let c = self.chains.get(&me.id).copied().unwrap_or(Chain { next: 0, prev: [0; 32] });
        let mut h = Header::new(crate::new_id()?, self.account, me.id, self.recipients.clone(), Some(self.id), self.epoch, c.next, c.prev, kind);
        h.ts = crate::now_ms();
        Ok(h)
    }

    fn record_own(&mut self, me: &Identity, env: &Envelope) {
        self.chains.insert(me.id, Chain { next: env.header.seq + 1, prev: env.digest() });
        self.seen.insert(env.header.id);
        self.sent_since_rekey += 1;
    }

    /// Seals the `Open` envelope (first message), wrapping the key to `wrap_to`.
    pub fn seal_open(&mut self, me: &Identity, payload: &Payload, wrap_to: &[WrapTarget]) -> Result<Envelope> {
        let h = self.header(me, Kind::Open)?;
        let key = self.keys.get(&self.epoch).ok_or_else(|| Error::Invalid("no key".into()))?.clone();
        let wraps = wrap_to.iter().map(|t| make_wrap(&h, t.id, &t.pk, &key)).collect::<volery_protocol::Result<Vec<_>>>()?;
        let env = volery_protocol::seal(h, wraps, payload, &key, &me.sig)?;
        self.record_own(me, &env);
        Ok(env)
    }

    /// Seals an ordinary message.
    pub fn seal(&mut self, me: &Identity, payload: &Payload) -> Result<Envelope> {
        let h = self.header(me, Kind::Msg)?;
        let key = self.keys.get(&self.epoch).ok_or_else(|| Error::Invalid("no key for epoch".into()))?.clone();
        let env = volery_protocol::seal(h, vec![], payload, &key, &me.sig)?;
        self.record_own(me, &env);
        Ok(env)
    }

    /// Rotates to a new epoch key, wrapped to `wrap_to` (DESIGN.md §6.5 "Epoch rotation").
    pub fn rekey(&mut self, me: &Identity, wrap_to: &[WrapTarget]) -> Result<Envelope> {
        self.epoch += 1;
        let key = rng::random_key()?;
        self.keys.insert(self.epoch, key.clone());
        let h = self.header(me, Kind::Rekey)?;
        let wraps = wrap_to.iter().map(|t| make_wrap(&h, t.id, &t.pk, &key)).collect::<volery_protocol::Result<Vec<_>>>()?;
        let env = volery_protocol::seal(h, wraps, &Payload::Rekey, &key, &me.sig)?;
        self.record_own(me, &env);
        self.sent_since_rekey = 0;
        Ok(env)
    }

    /// Forgets epoch keys older than the current one (devices do this for
    /// forward secrecy; clients keep them to read history).
    pub fn forget_old_keys(&mut self) {
        let cur = self.epoch;
        self.keys.retain(|e, _| *e >= cur);
    }

    /// Verifies, chain-checks and decrypts an envelope from any participant.
    pub fn receive(&mut self, env: &Envelope, unwrapper: &Unwrapper<'_>, roster: &Roster) -> Result<Received> {
        let h = &env.header;
        if h.account != self.account || h.session != Some(self.id) {
            return Err(Error::Invalid("envelope for another session".into()));
        }
        if self.seen.contains(&h.id) {
            return Ok(Received::Duplicate);
        }
        let sender = roster.verifying_key(&h.from)?;
        // Signature first: never touch unauthenticated wraps or ciphertext.
        volery_protocol::verify(env, &sender)?;

        let chain = self.chains.get(&h.from).copied().unwrap_or(Chain { next: 0, prev: [0; 32] });
        if h.seq < chain.next {
            return Ok(Received::Duplicate);
        }
        if h.seq != chain.next || h.prev != chain.prev {
            return Err(Error::OutOfOrder { expected: chain.next, got: h.seq });
        }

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
        self.chains.insert(h.from, Chain { next: h.seq + 1, prev: env.digest() });
        self.seen.insert(h.id);
        Ok(Received::New(payload))
    }
}

/// Seals a one-off message outside any session (device info, policy updates):
/// a fresh key wrapped to each target.
pub fn seal_direct(account: Id, me: &Identity, to: Recipients, kind: Kind, wrap_to: &[WrapTarget], payload: &Payload) -> Result<Envelope> {
    let mut h = Header::new(crate::new_id()?, account, me.id, to, None, 0, 0, [0; 32], kind);
    h.ts = crate::now_ms();
    let key = rng::random_key()?;
    let wraps = wrap_to.iter().map(|t| make_wrap(&h, t.id, &t.pk, &key)).collect::<volery_protocol::Result<Vec<_>>>()?;
    Ok(volery_protocol::seal(h, wraps, payload, &key, &me.sig)?)
}

/// Opens a one-off message. Returns the sender and payload.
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
        let (roster, _) = next_roster(&a.keyring, &a.signed, &a.roster, |r| r.entries.push(e)).unwrap();
        World { a, dev, roster }
    }

    #[test]
    fn client_device_conversation() {
        let w = world();
        let me = &w.a.identity;
        let sid = crate::new_id().unwrap();
        let mut client = Session::create(w.a.keyring.account, sid, Recipients::endpoint_and_clients(w.dev.id)).unwrap();
        let open = Payload::SessionOpen { agent: "mock".into(), cwd: "".into(), title: None, prompt: "hi".into(), origin: None, task: None };
        let env = client.seal_open(me, &open, &targets(&w.roster, &[w.dev.id]).unwrap()).unwrap();

        // Device joins via its own key.
        let dev_unwrap = Unwrapper::Endpoint(w.dev.id, &w.dev.kem);
        let (mut device, p) = Session::join(&env, &dev_unwrap, &w.roster, Recipients::clients()).unwrap();
        assert_eq!(p, open);

        // Device replies; client reads it.
        let reply = Payload::AgentUpdate { updates: vec![serde_json::json!({"sessionUpdate":"agent_message_chunk"})] };
        let r = device.seal(&w.dev, &reply).unwrap();
        let acct = Unwrapper::Account(w.a.keyring.all_akks().collect());
        assert_eq!(client.receive(&r, &acct, &w.roster).unwrap(), Received::New(reply.clone()));
        assert_eq!(client.receive(&r, &acct, &w.roster).unwrap(), Received::Duplicate);

        // A second client (fresh state, same account keys) can replay the whole history.
        let mut other = None;
        for e in [&env, &r] {
            match other.as_mut() {
                None => other = Some(Session::join(e, &acct, &w.roster, Recipients::endpoint_and_clients(w.dev.id)).unwrap().0),
                Some(s) => assert!(matches!(s.receive(e, &acct, &w.roster).unwrap(), Received::New(_))),
            }
        }

        // Rekey: device rotates, client follows, device forgets old key.
        let rk = device.rekey(&w.dev, &targets(&w.roster, &[]).unwrap()).unwrap();
        assert_eq!(client.receive(&rk, &acct, &w.roster).unwrap(), Received::New(Payload::Rekey));
        device.forget_old_keys();
        let m = client.seal(me, &Payload::Prompt { text: "next".into() }).unwrap();
        assert_eq!(m.header.epoch, 1);
        // Device got the client's new-epoch message? It must know epoch 1 (it created it).
        assert!(matches!(device.receive(&m, &dev_unwrap, &w.roster).unwrap(), Received::New(_)));
    }

    #[test]
    fn rejects_gaps_strangers_and_revoked() {
        let w = world();
        let me = &w.a.identity;
        let sid = crate::new_id().unwrap();
        let mut client = Session::create(w.a.keyring.account, sid, Recipients::endpoint_and_clients(w.dev.id)).unwrap();
        let open = Payload::Prompt { text: "x".into() };
        let env = client.seal_open(me, &open, &targets(&w.roster, &[w.dev.id]).unwrap()).unwrap();
        let dev_unwrap = Unwrapper::Endpoint(w.dev.id, &w.dev.kem);
        let (mut device, _) = Session::join(&env, &dev_unwrap, &w.roster, Recipients::clients()).unwrap();

        let m1 = client.seal(me, &open).unwrap();
        let m2 = client.seal(me, &open).unwrap();
        assert!(matches!(device.receive(&m2, &dev_unwrap, &w.roster), Err(Error::OutOfOrder { expected: 1, got: 2 })), "gap accepted");
        assert!(matches!(device.receive(&m1, &dev_unwrap, &w.roster).unwrap(), Received::New(_)));

        // Someone not in the roster signs a well-formed envelope.
        let stranger = Identity::generate().unwrap();
        let mut s2 = Session::create(w.a.keyring.account, sid, Recipients::clients()).unwrap();
        let fake = s2.seal(&stranger, &open).unwrap();
        assert!(device.receive(&fake, &dev_unwrap, &w.roster).is_err());

        // After revoking the client, its messages are refused.
        let signed2 = w.roster.sign(&w.a.keyring.ark).unwrap();
        let (revoked, _) = next_roster(&w.a.keyring, &signed2, &w.roster, |r| {
            r.entries.iter_mut().find(|e| e.id == me.id).unwrap().revoked = true;
        })
        .unwrap();
        let m3 = client.seal(me, &open).unwrap();
        assert!(device.receive(&m2, &dev_unwrap, &revoked).is_err());
        assert!(device.receive(&m3, &dev_unwrap, &revoked).is_err());
    }

    #[test]
    fn direct_messages() {
        let w = world();
        let info = Payload::Error { message: "hello clients".into() };
        let env = seal_direct(w.a.keyring.account, &w.dev, Recipients::clients(), Kind::Direct, &targets(&w.roster, &[]).unwrap(), &info).unwrap();
        let acct = Unwrapper::Account(w.a.keyring.all_akks().collect());
        assert_eq!(open_direct(&env, &acct, &w.roster).unwrap(), (w.dev.id, info));
        // The device itself can't read it back (not a wrap target).
        assert!(open_direct(&env, &Unwrapper::Endpoint(w.dev.id, &w.dev.kem), &w.roster).is_err());
    }
}
