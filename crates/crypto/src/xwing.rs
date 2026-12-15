//! X-Wing hybrid KEM (X25519 + ML-KEM-768), as specified in
//! draft-connolly-cfrg-xwing-kem-11 §5. Tested against the draft's Appendix C
//! vectors in `tests/kat.rs`.
//!
//! Implemented here (≈ the draft's pseudocode) on top of libcrux ML-KEM and
//! x25519-dalek, rather than taken from a crate, because the available X-Wing
//! crate tracked an older draft. See docs/decisions/0001.

use libcrux_ml_kem::mlkem768::{self, MlKem768Ciphertext, MlKem768PublicKey};
use sha3::{
    Sha3_256, Shake256,
    digest::{Digest, ExtendableOutput, Update, XofReader},
};
use x25519_dalek::{PublicKey as XPublic, StaticSecret};
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

use crate::{Error, Result, encoding::array};

/// Encapsulation (public) key length.
pub const PUBLIC_KEY_LEN: usize = 1216;
/// Decapsulation (secret) key length — a 32-byte seed.
pub const SECRET_KEY_LEN: usize = 32;
/// Ciphertext length.
pub const CIPHERTEXT_LEN: usize = 1120;
/// Shared-secret length.
pub const SHARED_SECRET_LEN: usize = 32;

const MLKEM_PK_LEN: usize = 1184;
const MLKEM_CT_LEN: usize = 1088;
/// `"\./" || "/^\"`
const XWING_LABEL: [u8; 6] = [0x5c, 0x2e, 0x2f, 0x2f, 0x5e, 0x5c];

/// X-Wing decapsulation key (the 32-byte seed). Zeroed on drop.
#[derive(Clone, Zeroize, ZeroizeOnDrop)]
pub struct SecretKey([u8; SECRET_KEY_LEN]);

/// X-Wing encapsulation key: `pk_M (1184) || pk_X (32)`.
#[derive(Clone, PartialEq, Eq)]
pub struct PublicKey([u8; PUBLIC_KEY_LEN]);

/// X-Wing ciphertext: `ct_M (1088) || ct_X (32)`.
#[derive(Clone, PartialEq, Eq)]
pub struct Ciphertext([u8; CIPHERTEXT_LEN]);

/// A 32-byte shared secret. Zeroed on drop.
#[derive(Zeroize, ZeroizeOnDrop)]
pub struct SharedSecret([u8; SHARED_SECRET_LEN]);

impl core::fmt::Debug for SecretKey {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("xwing::SecretKey(<redacted>)")
    }
}
impl core::fmt::Debug for SharedSecret {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("xwing::SharedSecret(<redacted>)")
    }
}
impl core::fmt::Debug for PublicKey {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "xwing::PublicKey({})", crate::fingerprint::short_hex(&self.0))
    }
}

struct Expanded {
    sk_m: mlkem768::MlKem768PrivateKey,
    sk_x: StaticSecret,
    pk_m: MlKem768PublicKey,
    pk_x: [u8; 32],
}

/// `expandDecapsulationKey` (§5.2).
fn expand(seed: &[u8; SECRET_KEY_LEN]) -> Expanded {
    let mut expanded = Zeroizing::new([0u8; 96]);
    let mut xof = Shake256::default();
    xof.update(seed);
    xof.finalize_xof().read(expanded.as_mut());

    // ML-KEM-768.KeyGen_internal(d, z) with d = expanded[0..32], z = expanded[32..64]
    let mut dz = [0u8; 64];
    dz.copy_from_slice(&expanded[0..64]);
    let kp = mlkem768::generate_key_pair(dz); // zeroizes its input copy

    let mut x = [0u8; 32];
    x.copy_from_slice(&expanded[64..96]);
    let sk_x = StaticSecret::from(x);
    x.zeroize();
    let pk_x = XPublic::from(&sk_x).to_bytes();

    let (sk_m, pk_m) = kp.into_parts();
    Expanded { sk_m, sk_x, pk_m, pk_x }
}

fn combiner(ss_m: &[u8], ss_x: &[u8], ct_x: &[u8], pk_x: &[u8]) -> SharedSecret {
    let mut h = Sha3_256::new();
    Digest::update(&mut h, ss_m);
    Digest::update(&mut h, ss_x);
    Digest::update(&mut h, ct_x);
    Digest::update(&mut h, pk_x);
    Digest::update(&mut h, XWING_LABEL);
    SharedSecret(h.finalize().into())
}

impl SecretKey {
    /// Generates a fresh key pair.
    pub fn generate() -> Result<(SecretKey, PublicKey)> {
        Ok(Self::from_seed(crate::rng::random_array()?))
    }

    /// `GenerateKeyPairDerand(seed)` (§5.2.1).
    pub fn from_seed(seed: [u8; SECRET_KEY_LEN]) -> (SecretKey, PublicKey) {
        let sk = SecretKey(seed);
        let pk = sk.public_key();
        (sk, pk)
    }

    /// Recomputes the public key.
    pub fn public_key(&self) -> PublicKey {
        let e = expand(&self.0);
        let mut pk = [0u8; PUBLIC_KEY_LEN];
        pk[..MLKEM_PK_LEN].copy_from_slice(e.pk_m.as_slice());
        pk[MLKEM_PK_LEN..].copy_from_slice(&e.pk_x);
        PublicKey(pk)
    }

    /// The 32-byte seed. Handle with care.
    pub fn as_bytes(&self) -> &[u8; SECRET_KEY_LEN] {
        &self.0
    }

    /// `Decapsulate(ct, sk)` (§5.5).
    pub fn decapsulate(&self, ct: &Ciphertext) -> SharedSecret {
        let e = expand(&self.0);
        let ct_m: [u8; MLKEM_CT_LEN] = ct.0[..MLKEM_CT_LEN].try_into().expect("fixed length");
        let ct_x: [u8; 32] = ct.0[MLKEM_CT_LEN..].try_into().expect("fixed length");
        let ss_m = mlkem768::decapsulate(&e.sk_m, &MlKem768Ciphertext::from(ct_m));
        let ss_x = Zeroizing::new(e.sk_x.diffie_hellman(&XPublic::from(ct_x)).to_bytes());
        combiner(&ss_m, ss_x.as_ref(), &ct_x, &e.pk_x)
    }
}

impl PublicKey {
    /// Parses a 1216-byte encapsulation key and runs the FIPS 203 §7.2
    /// encapsulation-key check, as X-Wing requires.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self> {
        let pk = PublicKey(array(bytes)?);
        if !mlkem768::validate_public_key(&pk.mlkem()) {
            return Err(Error::InvalidKey);
        }
        Ok(pk)
    }

    /// Raw bytes.
    pub fn as_bytes(&self) -> &[u8; PUBLIC_KEY_LEN] {
        &self.0
    }

    fn mlkem(&self) -> MlKem768PublicKey {
        let b: [u8; MLKEM_PK_LEN] = self.0[..MLKEM_PK_LEN].try_into().expect("fixed length");
        MlKem768PublicKey::from(b)
    }

    /// `Encapsulate(pk)` (§5.4).
    pub fn encapsulate(&self) -> Result<(SharedSecret, Ciphertext)> {
        let eseed = Zeroizing::new(crate::rng::random_array::<64>()?);
        self.encapsulate_derand(&eseed)
    }

    /// `EncapsulateDerand(pk, eseed)` (§5.4.1). Only for tests; use
    /// [`encapsulate`](Self::encapsulate) otherwise.
    #[doc(hidden)]
    pub fn encapsulate_derand(&self, eseed: &[u8; 64]) -> Result<(SharedSecret, Ciphertext)> {
        let pk_m = self.mlkem();
        // Re-check: keys may have been built without `from_bytes` (e.g. from_seed).
        if !mlkem768::validate_public_key(&pk_m) {
            return Err(Error::InvalidKey);
        }
        let pk_x: [u8; 32] = self.0[MLKEM_PK_LEN..].try_into().expect("fixed length");

        let mut ek = [0u8; 32];
        ek.copy_from_slice(&eseed[32..64]);
        let ek_x = StaticSecret::from(ek);
        ek.zeroize();
        let ct_x = XPublic::from(&ek_x).to_bytes();
        let ss_x = Zeroizing::new(ek_x.diffie_hellman(&XPublic::from(pk_x)).to_bytes());

        let mut m = [0u8; 32];
        m.copy_from_slice(&eseed[0..32]);
        let (ct_m, ss_m) = mlkem768::encapsulate(&pk_m, m);

        let ss = combiner(&ss_m, ss_x.as_ref(), &ct_x, &pk_x);
        let mut ct = [0u8; CIPHERTEXT_LEN];
        ct[..MLKEM_CT_LEN].copy_from_slice(ct_m.as_slice());
        ct[MLKEM_CT_LEN..].copy_from_slice(&ct_x);
        Ok((ss, Ciphertext(ct)))
    }
}

impl Ciphertext {
    /// Parses a 1120-byte ciphertext.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self> {
        Ok(Ciphertext(array(bytes)?))
    }
    /// Raw bytes.
    pub fn as_bytes(&self) -> &[u8; CIPHERTEXT_LEN] {
        &self.0
    }
}

impl SharedSecret {
    /// Raw bytes. Feed into a KDF; never use directly as a key.
    pub fn as_bytes(&self) -> &[u8; SHARED_SECRET_LEN] {
        &self.0
    }
}
