//! The roster: the account's signed list of trusted endpoints (DESIGN.md §6.4, ADR 0003).
//!
//! Both endpoints *and the server* verify rosters with the account root key
//! (ARK). The server uses the roster to decide which keys may log in; endpoints
//! use it to decide whose messages to believe. Neither trusts the other's copy.

use serde::{Deserialize, Serialize};
use volery_crypto::{fingerprint, hash::digest32, sig, xwing};

use crate::{Error, Id, Result};

/// What an endpoint is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    /// A user-facing app (browser, later desktop/mobile). Holds the account keyring.
    Client,
    /// A machine running `voleryd`.
    Device,
}

/// One trusted endpoint.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    /// Endpoint id.
    pub id: Id,
    /// Client or device.
    pub role: Role,
    /// Composite signature public key.
    #[serde(with = "serde_bytes")]
    pub sig_pk: Vec<u8>,
    /// X-Wing public key.
    #[serde(with = "serde_bytes")]
    pub kem_pk: Vec<u8>,
    /// Display name, sealed under the account storage key (server can't read it).
    #[serde(with = "serde_bytes")]
    pub name_ct: Vec<u8>,
    /// Runs the orchestrator for multi-device tasks.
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
    /// Account root key (composite signature). Never changes.
    #[serde(with = "serde_bytes")]
    pub ark_pk: Vec<u8>,
    /// Account KEM key (X-Wing). Rotates on client revocation.
    #[serde(with = "serde_bytes")]
    pub akk_pk: Vec<u8>,
    /// Endpoints.
    pub entries: Vec<Entry>,
}

/// A roster plus the ARK signature over its CBOR encoding.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignedRoster {
    /// CBOR of [`Roster`].
    #[serde(with = "serde_bytes")]
    pub body: Vec<u8>,
    /// `ARK.sign("roster", body)`.
    #[serde(with = "serde_bytes")]
    pub sig: Vec<u8>,
}

impl Roster {
    /// Signs this roster with the account root key.
    pub fn sign(&self, ark: &sig::SigningKey) -> Result<SignedRoster> {
        if ark.verifying_key().as_bytes().as_slice() != self.ark_pk.as_slice() {
            return Err(Error::Invalid("roster ark_pk does not match signing key"));
        }
        let mut body = Vec::new();
        ciborium::into_writer(self, &mut body).map_err(|e| Error::Decode(e.to_string()))?;
        let s = ark.sign("roster", &body)?;
        Ok(SignedRoster { body, sig: s.as_bytes().to_vec() })
    }

    /// Fingerprint of the ARK, as printed in install commands.
    pub fn ark_fingerprint(&self) -> [u8; 32] {
        fingerprint::fingerprint("ark", &self.ark_pk)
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

    /// KEM key of a live endpoint.
    pub fn kem_key(&self, id: &Id) -> Result<xwing::PublicKey> {
        let e = self.entry(id).ok_or(Error::UnknownEndpoint)?;
        Ok(xwing::PublicKey::from_bytes(&e.kem_pk)?)
    }

    /// The account KEM key.
    pub fn account_kem_key(&self) -> Result<xwing::PublicKey> {
        Ok(xwing::PublicKey::from_bytes(&self.akk_pk)?)
    }

    /// Live endpoints with the given role.
    pub fn live(&self, role: Role) -> impl Iterator<Item = &Entry> {
        self.entries.iter().filter(move |e| e.role == role && !e.revoked)
    }

    /// Basic structural checks.
    fn check(&self) -> Result<()> {
        let mut ids: Vec<&Id> = self.entries.iter().map(|e| &e.id).collect();
        ids.sort();
        ids.dedup();
        if ids.len() != self.entries.len() {
            return Err(Error::Invalid("duplicate endpoint id"));
        }
        for e in &self.entries {
            sig::VerifyingKey::from_bytes(&e.sig_pk)?;
            xwing::PublicKey::from_bytes(&e.kem_pk)?;
        }
        xwing::PublicKey::from_bytes(&self.akk_pk)?;
        if self.version == 0 {
            return Err(Error::Invalid("version starts at 1"));
        }
        Ok(())
    }
}

impl SignedRoster {
    /// Digest used as the next version's `prev`.
    pub fn digest(&self) -> [u8; 32] {
        digest32("roster", &[self.body.as_slice(), &self.sig].concat())
    }

    fn decode(&self) -> Result<Roster> {
        ciborium::from_reader(self.body.as_slice()).map_err(|e| Error::Decode(e.to_string()))
    }

    /// Verifies a first roster (version 1) and returns it. Trust-on-first-use
    /// for the ARK unless `expected_ark_fpr` is given (devices always give it).
    pub fn verify_genesis(&self, expected_ark_fpr: Option<&[u8; 32]>) -> Result<Roster> {
        let r = self.decode()?;
        if r.version != 1 || r.prev != [0; 32] {
            return Err(Error::Invalid("not a genesis roster"));
        }
        Self::verify_with(self, &r, expected_ark_fpr)?;
        Ok(r)
    }

    /// Verifies a roster against a known ARK fingerprint, any version (used when
    /// a device first joins an existing account and has no earlier roster).
    pub fn verify_standalone(&self, ark_fpr: &[u8; 32]) -> Result<Roster> {
        let r = self.decode()?;
        Self::verify_with(self, &r, Some(ark_fpr))?;
        Ok(r)
    }

    fn verify_with(&self, r: &Roster, expected_ark_fpr: Option<&[u8; 32]>) -> Result<()> {
        if let Some(fpr) = expected_ark_fpr
            && &r.ark_fingerprint() != fpr
        {
            return Err(Error::Invalid("account key fingerprint mismatch"));
        }
        let ark = sig::VerifyingKey::from_bytes(&r.ark_pk)?;
        ark.verify("roster", &self.body, &sig::Signature::from_bytes(&self.sig)?)?;
        r.check()
    }

    /// Verifies `self` as the direct successor of `(prev_signed, prev)`.
    /// Rejects rollbacks, forks, skipped versions and ARK changes.
    pub fn verify_successor(&self, prev_signed: &SignedRoster, prev: &Roster) -> Result<Roster> {
        let r = self.decode()?;
        if r.account != prev.account {
            return Err(Error::Invalid("roster for a different account"));
        }
        if r.version != prev.version + 1 || r.prev != prev_signed.digest() {
            return Err(Error::Invalid("roster is not the next version"));
        }
        if r.ark_pk != prev.ark_pk {
            return Err(Error::Invalid("account root key changed"));
        }
        // Revocation is permanent.
        for old in prev.entries.iter().filter(|e| e.revoked) {
            match r.entries.iter().find(|e| e.id == old.id) {
                Some(e) if e.revoked => {}
                _ => return Err(Error::Invalid("revoked endpoint reinstated or dropped")),
            }
        }
        let ark = sig::VerifyingKey::from_bytes(&r.ark_pk)?;
        ark.verify("roster", &self.body, &sig::Signature::from_bytes(&self.sig)?)?;
        r.check()?;
        Ok(r)
    }

    /// Verifies a whole chain (oldest first), returning the latest roster.
    pub fn verify_chain(chain: &[SignedRoster], expected_ark_fpr: Option<&[u8; 32]>) -> Result<Roster> {
        let (first, rest) = chain.split_first().ok_or(Error::Invalid("empty roster chain"))?;
        let mut cur = first.verify_genesis(expected_ark_fpr)?;
        let mut cur_signed = first;
        for next in rest {
            cur = next.verify_successor(cur_signed, &cur)?;
            cur_signed = next;
        }
        Ok(cur)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(id: u8, role: Role) -> Entry {
        let s = sig::SigningKey::generate().unwrap();
        let (_, k) = xwing::SecretKey::generate().unwrap();
        Entry {
            id: [id; 16],
            role,
            sig_pk: s.verifying_key().as_bytes().to_vec(),
            kem_pk: k.as_bytes().to_vec(),
            name_ct: vec![],
            orchestrator_host: false,
            revoked: false,
            added_at: 0,
        }
    }

    fn genesis(ark: &sig::SigningKey) -> (Roster, SignedRoster) {
        let (_, akk) = xwing::SecretKey::generate().unwrap();
        let r = Roster {
            account: [7; 16],
            version: 1,
            prev: [0; 32],
            ark_pk: ark.verifying_key().as_bytes().to_vec(),
            akk_pk: akk.as_bytes().to_vec(),
            entries: vec![entry(1, Role::Client)],
        };
        let s = r.sign(ark).unwrap();
        (r, s)
    }

    #[test]
    fn chain_verifies_and_rejects_tampering() {
        let ark = sig::SigningKey::generate().unwrap();
        let (r1, s1) = genesis(&ark);
        let fpr = r1.ark_fingerprint();
        assert_eq!(s1.verify_genesis(Some(&fpr)).unwrap(), r1);
        assert!(s1.verify_genesis(Some(&[0; 32])).is_err(), "wrong pinned ARK accepted");

        let mut r2 = r1.clone();
        r2.version = 2;
        r2.prev = s1.digest();
        r2.entries.push(entry(2, Role::Device));
        let s2 = r2.sign(&ark).unwrap();
        assert_eq!(SignedRoster::verify_chain(&[s1.clone(), s2.clone()], Some(&fpr)).unwrap(), r2);

        // Skipped version, wrong prev, re-signed by another key, body tampering.
        let mut bad = r2.clone();
        bad.version = 3;
        assert!(bad.sign(&ark).unwrap().verify_successor(&s1, &r1).is_err());
        let mut bad = r2.clone();
        bad.prev = [1; 32];
        assert!(bad.sign(&ark).unwrap().verify_successor(&s1, &r1).is_err());
        let other = sig::SigningKey::generate().unwrap();
        let mut bad = r2.clone();
        bad.ark_pk = other.verifying_key().as_bytes().to_vec();
        assert!(bad.sign(&other).unwrap().verify_successor(&s1, &r1).is_err());
        let mut t = s2.clone();
        let n = t.body.len();
        t.body[n - 1] ^= 1;
        assert!(t.verify_successor(&s1, &r1).is_err());
    }

    #[test]
    fn revocation_is_permanent_and_hides_entry() {
        let ark = sig::SigningKey::generate().unwrap();
        let (r1, s1) = genesis(&ark);
        let mut r2 = r1.clone();
        r2.version = 2;
        r2.prev = s1.digest();
        r2.entries.push(entry(2, Role::Device));
        r2.entries[1].revoked = true;
        let s2 = r2.sign(&ark).unwrap();
        let v2 = s2.verify_successor(&s1, &r1).unwrap();
        assert!(v2.entry(&[2; 16]).is_none());
        assert!(v2.verifying_key(&[2; 16]).is_err());

        let mut r3 = v2.clone();
        r3.version = 3;
        r3.prev = s2.digest();
        r3.entries[1].revoked = false;
        assert!(r3.sign(&ark).unwrap().verify_successor(&s2, &v2).is_err(), "un-revocation accepted");
        let mut r3 = v2.clone();
        r3.version = 3;
        r3.prev = s2.digest();
        r3.entries.remove(1);
        assert!(r3.sign(&ark).unwrap().verify_successor(&s2, &v2).is_err(), "dropping revoked entry accepted");
    }
}
