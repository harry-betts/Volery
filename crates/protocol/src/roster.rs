//! The roster: the account's signed list of trusted endpoints (DESIGN.md §5.2, ADR 0006).
//!
//! There's no shared account root key. Each roster version is signed by one
//! endpoint that was an unrevoked **admin** (or the **recovery** entry) in the
//! previous version. The genesis version is signed by its only admin client.
//! The **account fingerprint** is the digest of the genesis signed roster:
//! devices get it in their join code and verify the whole chain from there.
//! Endpoints and the server apply the same rules.

use serde::{Deserialize, Serialize};
use volery_crypto::{hash::digest32, sig, xwing};

use crate::{Error, Id, Result};

/// What an endpoint is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    /// A user-facing app (browser, later desktop/mobile). Holds the account keyring.
    Client,
    /// A machine running `voleryd`.
    Device,
    /// The recovery-kit key. Can only sign roster changes (to restore access).
    Recovery,
}

/// One trusted endpoint.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    /// Endpoint id.
    pub id: Id,
    /// Client, device or recovery.
    pub role: Role,
    /// Composite signature public key.
    #[serde(with = "serde_bytes")]
    pub sig_pk: Vec<u8>,
    /// X-Wing public key. For the recovery entry it seals the server-side
    /// backup so only the recovery kit can open it (empty in accounts created
    /// before that; the recovery key itself sets it once).
    #[serde(with = "serde_bytes")]
    pub kem_pk: Vec<u8>,
    /// Display name, sealed under the account storage key (server can't read it).
    #[serde(with = "serde_bytes")]
    pub name_ct: Vec<u8>,
    /// May sign roster changes and device policies (clients only).
    #[serde(default)]
    pub admin: bool,
    /// May run task orchestrators (devices only).
    #[serde(default)]
    pub orchestrator_host: bool,
    /// Revoked endpoints stay listed so their old signatures can't be replayed as new.
    #[serde(default)]
    pub revoked: bool,
    /// Unix seconds when added.
    pub added_at: u64,
}

/// Roster body (what gets signed).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Roster {
    /// Account id.
    pub account: Id,
    /// Starts at 1, increments by exactly 1.
    pub version: u64,
    /// Digest of the previous [`SignedRoster`] (zeros for version 1).
    pub prev: [u8; 32],
    /// Account KEM key (X-Wing). Rotates when a browser is removed.
    #[serde(with = "serde_bytes")]
    pub akk_pk: Vec<u8>,
    /// Endpoints.
    pub entries: Vec<Entry>,
}

/// A roster plus the signature of the admin who published it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignedRoster {
    /// CBOR of [`Roster`].
    #[serde(with = "serde_bytes")]
    pub body: Vec<u8>,
    /// Endpoint that signed (an admin or the recovery entry).
    pub signer: Id,
    /// `signer.sign("roster", body)`.
    #[serde(with = "serde_bytes")]
    pub sig: Vec<u8>,
}

impl Roster {
    /// Signs this roster as `signer` (whose key must be `key`).
    pub fn sign(&self, signer: Id, key: &sig::SigningKey) -> Result<SignedRoster> {
        let mut body = Vec::new();
        ciborium::into_writer(self, &mut body).map_err(|e| Error::Decode(e.to_string()))?;
        let s = key.sign("roster", &body)?;
        Ok(SignedRoster { body, signer, sig: s.as_bytes().to_vec() })
    }

    /// The live (non-revoked) entry for `id`.
    pub fn entry(&self, id: &Id) -> Option<&Entry> {
        self.entries.iter().find(|e| &e.id == id && !e.revoked)
    }

    /// Verifying key of a live endpoint.
    pub fn verifying_key(&self, id: &Id) -> Result<sig::VerifyingKey> {
        let e = self.entry(id).ok_or(Error::UnknownEndpoint)?;
        Ok(sig::VerifyingKey::from_bytes(&e.sig_pk)?)
    }

    /// Any entry, including removed ones (for reading history they wrote).
    pub fn any_entry(&self, id: &Id) -> Option<&Entry> {
        self.entries.iter().find(|e| &e.id == id)
    }

    /// Verifying key of an endpoint even if it was removed since: stored
    /// history it signed while it was a member stays readable. Never use this
    /// for live traffic (the server refuses removed endpoints' sends).
    pub fn historic_verifying_key(&self, id: &Id) -> Result<sig::VerifyingKey> {
        let e = self.any_entry(id).ok_or(Error::UnknownEndpoint)?;
        Ok(sig::VerifyingKey::from_bytes(&e.sig_pk)?)
    }

    /// KEM key of a live endpoint.
    pub fn kem_key(&self, id: &Id) -> Result<xwing::PublicKey> {
        let e = self.entry(id).ok_or(Error::UnknownEndpoint)?;
        Ok(xwing::PublicKey::from_bytes(&e.kem_pk)?)
    }

    /// The account KEM key.
    pub fn account_kem_key(&self) -> Result<xwing::PublicKey> {
        Ok(xwing::PublicKey::from_bytes(&self.akk_pk)?)
    }

    /// The recovery kit's KEM key, if this account has one: the server-side
    /// backup is sealed to it, so browsers can update it but never read it.
    pub fn recovery_kem_key(&self) -> Option<xwing::PublicKey> {
        self.live(Role::Recovery).next().filter(|e| !e.kem_pk.is_empty()).and_then(|e| xwing::PublicKey::from_bytes(&e.kem_pk).ok())
    }

    /// Live endpoints with the given role.
    pub fn live(&self, role: Role) -> impl Iterator<Item = &Entry> {
        self.entries.iter().filter(move |e| e.role == role && !e.revoked)
    }

    /// Is `id` allowed to sign the next roster version?
    pub fn can_sign_next(&self, id: &Id) -> bool {
        self.entry(id).is_some_and(|e| (e.role == Role::Client && e.admin) || e.role == Role::Recovery)
    }

    /// Is `id` a live admin client (may sign policies)?
    pub fn is_admin(&self, id: &Id) -> bool {
        self.entry(id).is_some_and(|e| e.role == Role::Client && e.admin)
    }

    fn check(&self) -> Result<()> {
        let mut ids: Vec<&Id> = self.entries.iter().map(|e| &e.id).collect();
        ids.sort();
        ids.dedup();
        if ids.len() != self.entries.len() {
            return Err(Error::Invalid("duplicate endpoint id"));
        }
        for e in &self.entries {
            sig::VerifyingKey::from_bytes(&e.sig_pk)?;
            match e.role {
                Role::Recovery => {
                    if e.admin || e.orchestrator_host {
                        return Err(Error::Invalid("recovery entry can't have other roles"));
                    }
                    if !e.kem_pk.is_empty() {
                        xwing::PublicKey::from_bytes(&e.kem_pk)?;
                    }
                }
                Role::Client => {
                    xwing::PublicKey::from_bytes(&e.kem_pk)?;
                    if e.orchestrator_host {
                        return Err(Error::Invalid("only devices can host orchestrators"));
                    }
                }
                Role::Device => {
                    xwing::PublicKey::from_bytes(&e.kem_pk)?;
                    if e.admin {
                        return Err(Error::Invalid("devices can't be admins"));
                    }
                }
            }
        }
        if self.live(Role::Recovery).count() > 1 {
            return Err(Error::Invalid("at most one recovery entry"));
        }
        if self.live(Role::Client).filter(|e| e.admin).count() == 0 && self.live(Role::Recovery).count() == 0 {
            return Err(Error::Invalid("roster would have nobody able to change it"));
        }
        xwing::PublicKey::from_bytes(&self.akk_pk)?;
        if self.version == 0 {
            return Err(Error::Invalid("version starts at 1"));
        }
        Ok(())
    }
}

impl SignedRoster {
    /// Digest used as the next version's `prev` (and, for genesis, the account fingerprint).
    pub fn digest(&self) -> [u8; 32] {
        let mut m = self.body.clone();
        m.extend_from_slice(&self.signer);
        m.extend_from_slice(&self.sig);
        digest32("roster", &m)
    }

    fn decode(&self) -> Result<Roster> {
        ciborium::from_reader(self.body.as_slice()).map_err(|e| Error::Decode(e.to_string()))
    }

    fn verify_sig(&self, key_holder: &Roster) -> Result<()> {
        let vk = key_holder.verifying_key(&self.signer)?;
        vk.verify("roster", &self.body, &sig::Signature::from_bytes(&self.sig)?)?;
        Ok(())
    }

    /// Verifies a genesis roster. If `expected_fpr` is given (devices always give
    /// it), the roster's digest must match it.
    pub fn verify_genesis(&self, expected_fpr: Option<&[u8; 32]>) -> Result<Roster> {
        let r = self.decode()?;
        if r.version != 1 || r.prev != [0; 32] {
            return Err(Error::Invalid("not a genesis roster"));
        }
        if let Some(f) = expected_fpr
            && &self.digest() != f
        {
            return Err(Error::Invalid("account fingerprint mismatch"));
        }
        let signer = r.entry(&self.signer).ok_or(Error::Invalid("genesis signer not in roster"))?;
        if !(signer.role == Role::Client && signer.admin) {
            return Err(Error::Invalid("genesis must be signed by its admin client"));
        }
        if r.live(Role::Recovery).count() != 1 {
            return Err(Error::Invalid("genesis must include the recovery key"));
        }
        self.verify_sig(&r)?;
        r.check()?;
        Ok(r)
    }

    /// Verifies `self` as the direct successor of `(prev_signed, prev)`.
    pub fn verify_successor(&self, prev_signed: &SignedRoster, prev: &Roster) -> Result<Roster> {
        let r = self.decode()?;
        if r.account != prev.account {
            return Err(Error::Invalid("roster for a different account"));
        }
        if r.version != prev.version + 1 || r.prev != prev_signed.digest() {
            return Err(Error::Invalid("roster is not the next version"));
        }
        if !prev.can_sign_next(&self.signer) {
            return Err(Error::Invalid("roster signed by someone who isn't an admin"));
        }
        // The signer's key comes from the *previous* version: a new key can't vouch for itself.
        self.verify_sig(prev)?;
        for old in prev.entries.iter().filter(|e| e.revoked) {
            match r.entries.iter().find(|e| e.id == old.id) {
                Some(e) if e.revoked => {}
                _ => return Err(Error::Invalid("revoked endpoint reinstated or dropped")),
            }
        }
        // Keys of existing endpoints never change. One exception: an account
        // from before recovery KEM keys may get one, set by the recovery key
        // itself (an admin browser must not be able to plant its own key there).
        for old in &prev.entries {
            if let Some(e) = r.entries.iter().find(|e| e.id == old.id) {
                let kem_set_by_recovery = old.role == Role::Recovery && old.kem_pk.is_empty() && self.signer == old.id;
                if e.sig_pk != old.sig_pk || (e.kem_pk != old.kem_pk && !kem_set_by_recovery) || e.role != old.role {
                    return Err(Error::Invalid("an endpoint's keys or role changed"));
                }
            }
        }
        if prev.entries.iter().any(|old| !r.entries.iter().any(|e| e.id == old.id)) {
            return Err(Error::Invalid("endpoints can be revoked but not removed"));
        }
        // The recovery entry is the account's: it comes with the genesis and
        // only the kit can retire it. Otherwise an admin browser could swap in
        // a recovery key it holds, read every later backup and sign itself back in.
        // The one way to get a new one: the current kit retires itself in the same version
        // and names its successor (a replaced kit). An admin browser can't.
        let retired_by_itself = prev.live(Role::Recovery).any(|old| self.signer == old.id && r.entries.iter().any(|e| e.id == old.id && e.revoked));
        if r.entries.iter().any(|e| e.role == Role::Recovery && !prev.entries.iter().any(|old| old.id == e.id)) && !retired_by_itself {
            return Err(Error::Invalid("a recovery key can't be added after the account was created"));
        }
        if r.live(Role::Recovery).count() > 1 {
            return Err(Error::Invalid("an account has one recovery key"));
        }
        for old in prev.live(Role::Recovery) {
            if r.entries.iter().any(|e| e.id == old.id && e.revoked) && self.signer != old.id {
                return Err(Error::Invalid("only the recovery key itself can retire the recovery key"));
            }
        }
        r.check()?;
        Ok(r)
    }

    /// Verifies a whole chain (oldest first), returning the latest roster.
    pub fn verify_chain(chain: &[SignedRoster], expected_fpr: Option<&[u8; 32]>) -> Result<Roster> {
        let (first, rest) = chain.split_first().ok_or(Error::Invalid("empty roster chain"))?;
        let mut cur = first.verify_genesis(expected_fpr)?;
        let mut cur_signed = first;
        for next in rest {
            cur = next.verify_successor(cur_signed, &cur)?;
            cur_signed = next;
        }
        Ok(cur)
    }

    /// The account fingerprint of a chain (digest of its genesis).
    pub fn account_fingerprint(chain: &[SignedRoster]) -> Option<[u8; 32]> {
        chain.first().map(SignedRoster::digest)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Key {
        id: Id,
        sk: sig::SigningKey,
    }

    fn key(id: u8) -> Key {
        Key { id: [id; 16], sk: sig::SigningKey::generate().unwrap() }
    }

    fn entry(k: &Key, role: Role, admin: bool) -> Entry {
        let (_, kem) = xwing::SecretKey::generate().unwrap();
        Entry {
            id: k.id,
            role,
            sig_pk: k.sk.verifying_key().as_bytes().to_vec(),
            kem_pk: if role == Role::Recovery { vec![] } else { kem.as_bytes().to_vec() },
            name_ct: vec![],
            admin,
            orchestrator_host: false,
            revoked: false,
            added_at: 0,
        }
    }

    fn genesis(admin: &Key, rec: &Key) -> (Roster, SignedRoster) {
        let (_, akk) = xwing::SecretKey::generate().unwrap();
        let r = Roster {
            account: [7; 16],
            version: 1,
            prev: [0; 32],
            akk_pk: akk.as_bytes().to_vec(),
            entries: vec![entry(admin, Role::Client, true), entry(rec, Role::Recovery, false)],
        };
        let s = r.sign(admin.id, &admin.sk).unwrap();
        (r, s)
    }

    fn next(prev: &Roster, prev_s: &SignedRoster, signer: &Key, edit: impl FnOnce(&mut Roster)) -> (Roster, SignedRoster) {
        let mut r = prev.clone();
        r.version += 1;
        r.prev = prev_s.digest();
        edit(&mut r);
        let s = r.sign(signer.id, &signer.sk).unwrap();
        (r, s)
    }

    #[test]
    fn admins_sign_chain_and_fingerprint_pins_genesis() {
        let (a, rec) = (key(1), key(9));
        let (r1, s1) = genesis(&a, &rec);
        let fpr = s1.digest();
        assert_eq!(s1.verify_genesis(Some(&fpr)).unwrap(), r1);
        assert!(s1.verify_genesis(Some(&[0; 32])).is_err());

        let b = key(2);
        let (r2, s2) = next(&r1, &s1, &a, |r| r.entries.push(entry(&b, Role::Client, true)));
        assert_eq!(SignedRoster::verify_chain(&[s1.clone(), s2.clone()], Some(&fpr)).unwrap(), r2);

        // The new admin can sign the next version…
        let d = key(3);
        let (_r3, s3) = next(&r2, &s2, &b, |r| r.entries.push(entry(&d, Role::Device, false)));
        assert!(s3.verify_successor(&s2, &r2).is_ok());
        // …but a device can't, and neither can a stranger.
        let (_x, bad) = next(&r2, &s2, &d, |_| {});
        assert!(bad.verify_successor(&s2, &r2).is_err());
        let stranger = key(4);
        let (_x, bad) = next(&r2, &s2, &stranger, |_| {});
        assert!(bad.verify_successor(&s2, &r2).is_err());
        // A key can't vouch for itself in the same version it's added.
        let (_x, bad) = next(&r2, &s2, &stranger, |r| r.entries.push(entry(&stranger, Role::Client, true)));
        assert!(bad.verify_successor(&s2, &r2).is_err());
    }

    #[test]
    fn revoked_admin_loses_signing_and_recovery_can_sign() {
        let (a, b, rec) = (key(1), key(2), key(9));
        let (r1, s1) = genesis(&a, &rec);
        let (r2, s2) = next(&r1, &s1, &a, |r| r.entries.push(entry(&b, Role::Client, true)));
        // b removes a.
        let (r3, s3) = next(&r2, &s2, &b, |r| r.entries.iter_mut().find(|e| e.id == a.id).unwrap().revoked = true);
        let v3 = s3.verify_successor(&s2, &r2).unwrap();
        assert_eq!(v3, r3);
        // a can no longer sign anything.
        let (_x, bad) = next(&r3, &s3, &a, |_| {});
        assert!(bad.verify_successor(&s3, &r3).is_err());
        // Revocation is permanent.
        let (_x, bad) = next(&r3, &s3, &b, |r| r.entries.iter_mut().find(|e| e.id == a.id).unwrap().revoked = false);
        assert!(bad.verify_successor(&s3, &r3).is_err());
        // The recovery key can add a new browser.
        let c = key(5);
        let (_r4, s4) = next(&r3, &s3, &rec, |r| r.entries.push(entry(&c, Role::Client, true)));
        assert!(s4.verify_successor(&s3, &r3).is_ok());
    }

    #[test]
    fn only_the_recovery_key_sets_its_kem_key_once() {
        let (a, rec) = (key(1), key(9));
        let (r1, s1) = genesis(&a, &rec);
        assert!(r1.recovery_kem_key().is_none());
        let (_, kem) = xwing::SecretKey::generate().unwrap();
        let set = |r: &mut Roster| r.entries.iter_mut().find(|e| e.role == Role::Recovery).unwrap().kem_pk = kem.as_bytes().to_vec();
        // An admin can't plant a key there (it would read every later backup).
        let (_x, bad) = next(&r1, &s1, &a, set);
        assert!(bad.verify_successor(&s1, &r1).is_err());
        // The recovery key can, once.
        let (r2, s2) = next(&r1, &s1, &rec, set);
        let v2 = s2.verify_successor(&s1, &r1).unwrap();
        assert_eq!(v2.recovery_kem_key().unwrap().as_bytes(), kem.as_bytes());
        let (_, other) = xwing::SecretKey::generate().unwrap();
        let (_x, bad) = next(&r2, &s2, &rec, |r| r.entries.iter_mut().find(|e| e.role == Role::Recovery).unwrap().kem_pk = other.as_bytes().to_vec());
        assert!(bad.verify_successor(&s2, &r2).is_err());
        // Garbage is refused.
        let (_x, bad) = next(&r1, &s1, &rec, |r| r.entries.iter_mut().find(|e| e.role == Role::Recovery).unwrap().kem_pk = vec![1, 2, 3]);
        assert!(bad.verify_successor(&s1, &r1).is_err());
    }

    #[test]
    fn an_admin_cant_replace_the_recovery_key() {
        let (a, rec) = (key(1), key(9));
        let (r1, s1) = genesis(&a, &rec);
        let mine = key(8);
        let mut planted = entry(&mine, Role::Recovery, false);
        let (_, kem) = xwing::SecretKey::generate().unwrap();
        planted.kem_pk = kem.as_bytes().to_vec();
        let retire = |r: &mut Roster| r.entries.iter_mut().find(|e| e.id == rec.id).unwrap().revoked = true;
        // Swapping in a recovery key the admin holds.
        let (_x, bad) = next(&r1, &s1, &a, |r| {
            retire(r);
            r.entries.push(planted.clone());
        });
        assert!(bad.verify_successor(&s1, &r1).is_err());
        // Retiring the recovery key, then adding one in the next version.
        let (_x, bad) = next(&r1, &s1, &a, retire);
        assert!(bad.verify_successor(&s1, &r1).is_err());
        let (r2, s2) = next(&r1, &s1, &a, |_| {});
        let (_x, bad) = next(&r2, &s2, &a, |r| r.entries.push(planted.clone()));
        assert!(bad.verify_successor(&s2, &r2).is_err());
        // The recovery key may retire itself.
        let (_x, ok) = next(&r1, &s1, &rec, retire);
        assert!(ok.verify_successor(&s1, &r1).is_ok());
    }

    #[test]
    fn structural_rules() {
        let (a, rec) = (key(1), key(9));
        let (r1, s1) = genesis(&a, &rec);
        // Keys of an existing endpoint can't be swapped.
        let (_x, bad) = next(&r1, &s1, &a, |r| r.entries[0].sig_pk = key(8).sk.verifying_key().as_bytes().to_vec());
        assert!(bad.verify_successor(&s1, &r1).is_err());
        // Endpoints can't be deleted.
        let (_x, bad) = next(&r1, &s1, &a, |r| {
            r.entries.pop();
        });
        assert!(bad.verify_successor(&s1, &r1).is_err());
        // Devices can't be admins.
        let d = key(3);
        let (_x, bad) = next(&r1, &s1, &a, |r| r.entries.push(entry(&d, Role::Device, true)));
        assert!(bad.verify_successor(&s1, &r1).is_err());
        // Genesis without a recovery entry is refused.
        let (_, akk) = xwing::SecretKey::generate().unwrap();
        let g = Roster { account: [7; 16], version: 1, prev: [0; 32], akk_pk: akk.as_bytes().to_vec(), entries: vec![entry(&a, Role::Client, true)] };
        assert!(g.sign(a.id, &a.sk).unwrap().verify_genesis(None).is_err());
    }
}
