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

/// Keys shared by all of a user's clients (never by devices).
#[derive(Clone, Serialize, Deserialize, Zeroize, ZeroizeOnDrop)]
pub struct KeyringSecrets {
    /// Account id.
    #[zeroize(skip)]
    pub account: Id,
    #[serde(with = "serde_bytes")]
    ark_seed: Vec<u8>,
    #[serde(with = "serde_bytes")]
    akk_seed: Vec<u8>,
    #[serde(with = "serde_bytes")]
    ask: Vec<u8>,
    /// Older AKK seeds, kept so history wrapped before a rotation stays readable.
    #[serde(default)]
    old_akk_seeds: Vec<Vec<u8>>,
}

/// Expanded keyring.
pub struct Keyring {
    /// Account id.
    pub account: Id,
    /// Account root key: signs rosters and policies.
    pub ark: sig::SigningKey,
    /// Account KEM key: session keys are wrapped to it for history.
    pub akk: xwing::SecretKey,
    /// Account KEM public key.
    pub akk_pk: xwing::PublicKey,
    /// Older account KEM keys (after rotation), newest first.
    pub old_akks: Vec<xwing::SecretKey>,
    /// Account storage key: encrypts names and notes stored on the server.
    pub ask: aead::Key,
}

impl Keyring {
    /// Generates a keyring for a new account.
    pub fn generate(account: Id) -> Result<Self> {
        Self::from_secrets(&KeyringSecrets {
            account,
            ark_seed: rng::random_array::<64>()?.to_vec(),
            akk_seed: rng::random_array::<32>()?.to_vec(),
            ask: rng::random_array::<32>()?.to_vec(),
            old_akk_seeds: vec![],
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
            ark: sig::SigningKey::from_seed(&volery_crypto::encoding::array(&s.ark_seed)?),
            akk,
            akk_pk,
            old_akks,
            ask: aead::Key::from_bytes(volery_crypto::encoding::array(&s.ask)?),
        })
    }

    fn secrets(&self) -> KeyringSecrets {
        KeyringSecrets {
            account: self.account,
            ark_seed: self.ark.seed().to_vec(),
            akk_seed: self.akk.as_bytes().to_vec(),
            ask: self.ask.as_bytes().to_vec(),
            old_akk_seeds: self.old_akks.iter().map(|k| k.as_bytes().to_vec()).collect(),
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

    /// Replaces the AKK with a fresh one (after revoking a client), keeping the
    /// old one for reading history.
    pub fn rotate_akk(&mut self) -> Result<()> {
        let (new, new_pk) = xwing::SecretKey::generate()?;
        let old = core::mem::replace(&mut self.akk, new);
        self.old_akks.insert(0, old);
        self.akk_pk = new_pk;
        Ok(())
    }

    /// ARK fingerprint (what devices pin).
    pub fn ark_fingerprint(&self) -> [u8; 32] {
        fingerprint::fingerprint("ark", self.ark.verifying_key().as_bytes())
    }

    /// Every AKK secret, current first (for unwrapping history).
    pub fn all_akks(&self) -> impl Iterator<Item = &xwing::SecretKey> {
        core::iter::once(&self.akk).chain(self.old_akks.iter())
    }
}
