//! Composite signatures: Ed25519 + ML-DSA-65 (FIPS 204). Both component
//! signatures must verify (DESIGN.md §6.2).
//!
//! Construction (modelled on the IETF LAMPS composite-signature drafts):
//!
//! ```text
//! M' = lp("volery/v1/sig") || lp("MLDSA65-Ed25519") || lp(purpose) || lp(SHA-512(message))
//! sig_ed   = Ed25519.Sign(sk_ed, M')
//! sig_mldsa = ML-DSA-65.Sign(sk_mldsa, M', ctx = "volery/v1/sig/MLDSA65-Ed25519")   (hedged)
//! signature = sig_ed (64) || sig_mldsa (3309)
//! ```
//!
//! `purpose` is a short label naming what is being signed (e.g. `"envelope"`,
//! `"roster"`), so a signature made for one purpose can never verify for another.

use ed25519_dalek::{Signer, Verifier};
use libcrux_ml_dsa::ml_dsa_65::{self, MLDSA65Signature, MLDSA65SigningKey, MLDSA65VerificationKey};
use sha2::{Digest, Sha512};
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

use crate::{Error, Result, encoding::{array, lp_concat}};

/// Seed length: 32 bytes Ed25519 secret + 32 bytes ML-DSA ξ.
pub const SEED_LEN: usize = 64;
/// Ed25519 public key length.
const ED_PK_LEN: usize = 32;
/// ML-DSA-65 verification key length.
pub const MLDSA_PK_LEN: usize = 1952;
const MLDSA_SK_LEN: usize = 4032;
/// ML-DSA-65 signature length.
pub const MLDSA_SIG_LEN: usize = 3309;
/// Composite public key length.
pub const PUBLIC_KEY_LEN: usize = ED_PK_LEN + MLDSA_PK_LEN;
/// Composite signature length.
pub const SIGNATURE_LEN: usize = 64 + MLDSA_SIG_LEN;

const ALG: &[u8] = b"MLDSA65-Ed25519";
const MLDSA_CTX: &[u8] = b"volery/v1/sig/MLDSA65-Ed25519";

/// Composite signing key. Zeroed on drop.
#[derive(Zeroize, ZeroizeOnDrop)]
pub struct SigningKey {
    seed: [u8; SEED_LEN],
    #[zeroize(skip)] // public
    verifying: VerifyingKey,
    mldsa_sk: Zeroizing<Vec<u8>>,
}

/// Composite verifying key: `ed25519_pk (32) || mldsa65_pk (1952)`.
#[derive(Clone, PartialEq, Eq)]
pub struct VerifyingKey([u8; PUBLIC_KEY_LEN]);

/// Composite signature: `ed25519_sig (64) || mldsa65_sig (3309)`.
#[derive(Clone, PartialEq, Eq)]
pub struct Signature([u8; SIGNATURE_LEN]);

impl core::fmt::Debug for SigningKey {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "sig::SigningKey(<redacted>, {:?})", self.verifying)
    }
}
impl core::fmt::Debug for VerifyingKey {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "sig::VerifyingKey({})", crate::fingerprint::short_hex(&self.0))
    }
}
impl core::fmt::Debug for Signature {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "sig::Signature({}…)", crate::fingerprint::short_hex(&self.0))
    }
}

fn composite_message(purpose: &str, message: &[u8]) -> Vec<u8> {
    let digest = Sha512::digest(message);
    lp_concat(&[&crate::label("sig"), ALG, purpose.as_bytes(), &digest])
}

impl SigningKey {
    /// Generates a fresh key.
    pub fn generate() -> Result<Self> {
        let seed = Zeroizing::new(crate::rng::random_array::<SEED_LEN>()?);
        Ok(Self::from_seed(&seed))
    }

    /// Deterministically derives the key from a 64-byte seed.
    pub fn from_seed(seed: &[u8; SEED_LEN]) -> Self {
        let mut ed_seed = [0u8; 32];
        ed_seed.copy_from_slice(&seed[..32]);
        let ed = ed25519_dalek::SigningKey::from_bytes(&ed_seed);
        ed_seed.zeroize();

        let mut xi = [0u8; 32];
        xi.copy_from_slice(&seed[32..]);
        let kp = ml_dsa_65::generate_key_pair(xi);
        xi.zeroize();

        let mut pk = [0u8; PUBLIC_KEY_LEN];
        pk[..ED_PK_LEN].copy_from_slice(ed.verifying_key().as_bytes());
        pk[ED_PK_LEN..].copy_from_slice(kp.verification_key.as_slice());
        let mldsa_sk = Zeroizing::new(kp.signing_key.as_slice().to_vec());
        Self { seed: *seed, verifying: VerifyingKey(pk), mldsa_sk }
    }

    /// The 64-byte seed. Handle with care.
    pub fn seed(&self) -> &[u8; SEED_LEN] {
        &self.seed
    }

    /// The matching verifying key.
    pub fn verifying_key(&self) -> &VerifyingKey {
        &self.verifying
    }

    /// Signs `message` for `purpose` (hedged ML-DSA signing).
    pub fn sign(&self, purpose: &str, message: &[u8]) -> Result<Signature> {
        let rnd = Zeroizing::new(crate::rng::random_array::<32>()?);
        self.sign_with_rnd(purpose, message, &rnd)
    }

    #[doc(hidden)]
    pub fn sign_with_rnd(&self, purpose: &str, message: &[u8], rnd: &[u8; 32]) -> Result<Signature> {
        let m = composite_message(purpose, message);

        let mut ed_seed = [0u8; 32];
        ed_seed.copy_from_slice(&self.seed[..32]);
        let ed = ed25519_dalek::SigningKey::from_bytes(&ed_seed);
        ed_seed.zeroize();
        let sig_ed = ed.sign(&m);

        let sk_bytes: [u8; MLDSA_SK_LEN] = self.mldsa_sk.as_slice().try_into().map_err(|_| Error::Internal)?;
        let sk = MLDSA65SigningKey::new(sk_bytes);
        let sig_ml = ml_dsa_65::sign(&sk, &m, MLDSA_CTX, *rnd).map_err(|_| Error::Internal)?;

        let mut out = [0u8; SIGNATURE_LEN];
        out[..64].copy_from_slice(&sig_ed.to_bytes());
        out[64..].copy_from_slice(sig_ml.as_slice());
        Ok(Signature(out))
    }
}

impl VerifyingKey {
    /// Parses a composite verifying key.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self> {
        let vk = VerifyingKey(array(bytes)?);
        ed25519_dalek::VerifyingKey::from_bytes(&vk.ed()).map_err(|_| Error::InvalidKey)?;
        Ok(vk)
    }

    /// Raw bytes.
    pub fn as_bytes(&self) -> &[u8; PUBLIC_KEY_LEN] {
        &self.0
    }

    fn ed(&self) -> [u8; 32] {
        self.0[..ED_PK_LEN].try_into().expect("fixed length")
    }

    /// Verifies `signature` over `message` for `purpose`. **Both** component
    /// signatures must be valid.
    pub fn verify(&self, purpose: &str, message: &[u8], signature: &Signature) -> Result<()> {
        let m = composite_message(purpose, message);

        let ed = ed25519_dalek::VerifyingKey::from_bytes(&self.ed()).map_err(|_| Error::InvalidKey)?;
        let sig_ed = ed25519_dalek::Signature::from_bytes(&signature.0[..64].try_into().expect("fixed length"));
        let ed_ok = ed.verify_strict(&m, &sig_ed).is_ok();

        let vk_bytes: [u8; MLDSA_PK_LEN] = self.0[ED_PK_LEN..].try_into().expect("fixed length");
        let sig_bytes: [u8; MLDSA_SIG_LEN] = signature.0[64..].try_into().expect("fixed length");
        let ml_ok = ml_dsa_65::verify(
            &MLDSA65VerificationKey::new(vk_bytes),
            &m,
            MLDSA_CTX,
            &MLDSA65Signature::new(sig_bytes),
        )
        .is_ok();

        // Evaluate both before deciding, so timing doesn't reveal which failed.
        if ed_ok & ml_ok { Ok(()) } else { Err(Error::Unauthenticated) }
    }
}

impl Signature {
    /// Parses a composite signature.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self> {
        Ok(Signature(array(bytes)?))
    }
    /// Raw bytes.
    pub fn as_bytes(&self) -> &[u8; SIGNATURE_LEN] {
        &self.0
    }
}

// Keep the trait import used even if dalek changes which trait `verify` lives on.
#[allow(dead_code)]
fn _assert_verifier<T: Verifier<ed25519_dalek::Signature>>() {}
