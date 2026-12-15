//! Endpoint identities and the shared account keyring (DESIGN.md §6.3).

use serde::{Deserialize, Serialize};
use volery_crypto::{aead, fingerprint, rng, sig, xwing};
use zeroize::{Zeroize, ZeroizeOnDrop};

use crate::{Id, Result, cbor, uncbor};

/// One endpoint's own keys (a browser profile or a device). Never leaves it.
#[derive(Clone, Serialize, Deserialize, Zeroize, ZeroizeOnDrop)]
pub struct IdentitySecrets {
    /// Endpoint id.
    #[zeroize(skip)]
    pub id: Id,
    #[serde(with = "serde_bytes")]
    sig_seed: Vec<u8>,
    #[serde(with = "serde_bytes")]
    kem_seed: Vec<u8>,
}

/// Expanded identity, ready to use.
pub struct Identity {
    /// Endpoint id.
    pub id: Id,
    /// Signing key.
    pub sig: sig::SigningKey,
    /// KEM secret.
    pub kem: xwing::SecretKey,
    /// KEM public key.
    pub kem_pk: xwing::PublicKey,
}

impl Identity {
    /// Generates a new identity with a fresh id.
    pub fn generate() -> Result<Self> {
        let s = IdentitySecrets {
            id: crate::new_id()?,
            sig_seed: rng::random_array::<64>()?.to_vec(),
            kem_seed: rng::random_array::<32>()?.to_vec(),
        };
        Self::from_secrets(&s)
    }

    /// Rebuilds from stored secrets.
    pub fn from_secrets(s: &IdentitySecrets) -> Result<Self> {
        let sig_seed: [u8; 64] = volery_crypto::encoding::array(&s.sig_seed)?;
        let kem_seed: [u8; 32] = volery_crypto::encoding::array(&s.kem_seed)?;
        let (kem, kem_pk) = xwing::SecretKey::from_seed(kem_seed);
        Ok(Self { id: s.id, sig: sig::SigningKey::from_seed(&sig_seed), kem, kem_pk })
    }

    /// Secrets for storage.
    pub fn secrets(&self) -> IdentitySecrets {
        IdentitySecrets { id: self.id, sig_seed: self.sig.seed().to_vec(), kem_seed: self.kem.as_bytes().to_vec() }
    }

    /// CBOR of the secrets (store encrypted at rest where possible).
    pub fn export(&self) -> Vec<u8> {
        cbor(&self.secrets())
    }

    /// Parses [`export`](Self::export) output.
    pub fn import(b: &[u8]) -> Result<Self> {
        Self::from_secrets(&uncbor(b)?)
    }

    /// Public signature key bytes.
    pub fn sig_pk(&self) -> Vec<u8> {
        self.sig.verifying_key().as_bytes().to_vec()
    }

    /// Public KEM key bytes.
    pub fn kem_pk_bytes(&self) -> Vec<u8> {
        self.kem_pk.as_bytes().to_vec()
    }

    /// Human-comparable safety code for this identity.
    pub fn safety_code(&self) -> String {
        fingerprint::display_code(&fingerprint::fingerprint("sig", self.sig.verifying_key().as_bytes()))
    }
}

/// Keys shared by all of a user's clients (never by devices). There's no shared
/// signing key: each browser signs with its own identity (ADR 0006).
#[derive(Clone, Serialize, Deserialize, Zeroize, ZeroizeOnDrop)]
pub struct KeyringSecrets {
    /// Account id.
    #[zeroize(skip)]
    pub account: Id,
    #[serde(with = "serde_bytes")]
    akk_seed: Vec<u8>,
    /// Legacy symmetric backup key (derived from the recovery secret) of
    /// accounts whose roster has no recovery KEM key yet; empty otherwise.
    /// Newer accounts seal the backup to the recovery kit's KEM key, so
    /// browsers can update the backup but never read it.
    #[serde(with = "serde_bytes", default)]
    backup_key: Vec<u8>,
    /// Locator of the backup on the server.
    #[serde(with = "serde_bytes")]
    backup_id: Vec<u8>,
    #[serde(with = "serde_bytes")]
    ask: Vec<u8>,
    /// Older AKK seeds, kept so history wrapped before a rotation stays readable.
    #[serde(default)]
    old_akk_seeds: Vec<Vec<u8>>,
    /// Account fingerprint (genesis roster digest), so linked and recovered
    /// browsers pin the same roster chain as the first one.
    #[serde(default)]
    #[zeroize(skip)]
    fpr: [u8; 32],
}

/// Expanded keyring.
pub struct Keyring {
    /// Account id.
    pub account: Id,
    /// Account KEM key: session keys are wrapped to it for history.
    pub akk: xwing::SecretKey,
    /// Account KEM public key.
    pub akk_pk: xwing::PublicKey,
    /// Older account KEM keys (after rotation), newest first.
    pub old_akks: Vec<xwing::SecretKey>,
    /// Account storage key: encrypts names and notes stored on the server.
    pub ask: aead::Key,
    /// Legacy key sealing the server-side backup (accounts without a recovery
    /// KEM key in the roster only). See [`KeyringSecrets`].
    pub backup_key: Option<aead::Key>,
    /// Backup locator.
    pub backup_id: Vec<u8>,
    /// Account fingerprint: digest of the genesis roster.
    pub fpr: [u8; 32],
}

impl Keyring {
    /// Generates a keyring for a new account; the backup locator comes from the recovery secret.
    pub fn generate(account: Id, backup_id: Vec<u8>) -> Result<Self> {
        Self::from_secrets(&KeyringSecrets {
            account,
            akk_seed: rng::random_array::<32>()?.to_vec(),
            backup_key: vec![],
            backup_id,
            ask: rng::random_array::<32>()?.to_vec(),
            old_akk_seeds: vec![],
            fpr: [0; 32],
        })
    }

    /// Rebuilds from stored secrets.
    pub fn from_secrets(s: &KeyringSecrets) -> Result<Self> {
        let (akk, akk_pk) = xwing::SecretKey::from_seed(volery_crypto::encoding::array(&s.akk_seed)?);
        let mut old_akks = Vec::new();
        for o in &s.old_akk_seeds {
            old_akks.push(xwing::SecretKey::from_seed(volery_crypto::encoding::array(o)?).0);
        }
        Ok(Self {
            account: s.account,
            akk,
            akk_pk,
            old_akks,
            ask: aead::Key::from_bytes(volery_crypto::encoding::array(&s.ask)?),
            backup_key: if s.backup_key.is_empty() { None } else { Some(aead::Key::from_bytes(volery_crypto::encoding::array(&s.backup_key)?)) },
            backup_id: s.backup_id.clone(),
            fpr: s.fpr,
        })
    }

    fn secrets(&self) -> KeyringSecrets {
        KeyringSecrets {
            account: self.account,
            akk_seed: self.akk.as_bytes().to_vec(),
            backup_key: self.backup_key.as_ref().map(|k| k.as_bytes().to_vec()).unwrap_or_default(),
            backup_id: self.backup_id.clone(),
            ask: self.ask.as_bytes().to_vec(),
            old_akk_seeds: self.old_akks.iter().map(|k| k.as_bytes().to_vec()).collect(),
            fpr: self.fpr,
        }
    }

    /// CBOR of the secrets.
    pub fn export(&self) -> Vec<u8> {
        cbor(&self.secrets())
    }

    /// Parses [`export`](Self::export) output.
    pub fn import(b: &[u8]) -> Result<Self> {
        Self::from_secrets(&uncbor(b)?)
    }

    /// Replaces the AKK and ASK with fresh ones (after removing a browser),
    /// keeping the old AKK for reading history. Names sealed under the old ASK
    /// must be re-sealed by the caller (it gets the old ASK back).
    pub fn rotate(&mut self) -> Result<aead::Key> {
        let (new, new_pk) = xwing::SecretKey::generate()?;
        let old = core::mem::replace(&mut self.akk, new);
        self.old_akks.insert(0, old);
        self.akk_pk = new_pk;
        Ok(core::mem::replace(&mut self.ask, rng::random_key()?))
    }

    /// Does this keyring hold the secret for `akk_pk` as an *older* key? Then
    /// a roster naming it is out of date (rolled back by the server).
    pub fn is_old_akk(&self, akk_pk: &[u8]) -> bool {
        self.akk_pk.as_bytes().as_slice() != akk_pk && self.old_akks.iter().any(|k| k.public_key().as_bytes().as_slice() == akk_pk)
    }

    /// Every AKK secret, current first (for unwrapping history).
    pub fn all_akks(&self) -> impl Iterator<Item = &xwing::SecretKey> {
        core::iter::once(&self.akk).chain(self.old_akks.iter())
    }
}
