//! Device enrolment MAC (DESIGN.md §6.5, "Enrolling a device").
//!
//! The web client generates a 256-bit pairing secret `PS` that is shown only in
//! the install command, never sent to the server. The daemon proves its public
//! keys came from the machine that ran the command:
//!
//! ```text
//! mac = HMAC-SHA-512(HKDF-SHA-512(PS, "volery/v1/enrol"), lp(token) || lp(device_sig_pk) || lp(device_kem_pk))
//! ```

use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha512;
use subtle::ConstantTimeEq;
use zeroize::Zeroizing;

use crate::{Error, Result, encoding::lp_concat};

/// Pairing-secret length.
pub const SECRET_LEN: usize = 32;
/// MAC length.
pub const MAC_LEN: usize = 64;

/// Generates a fresh pairing secret.
pub fn generate_secret() -> Result<Zeroizing<[u8; SECRET_LEN]>> {
    Ok(Zeroizing::new(crate::rng::random_array()?))
}

fn compute(secret: &[u8; SECRET_LEN], token: &[u8], sig_pk: &[u8], kem_pk: &[u8]) -> Result<[u8; MAC_LEN]> {
    let k = Zeroizing::new(crate::kdf::derive::<64>(secret, None, "enrol", b"")?);
    let mut mac = <Hmac<Sha512> as KeyInit>::new_from_slice(k.as_ref()).map_err(|_| Error::Internal)?;
    mac.update(&lp_concat(&[token, sig_pk, kem_pk]));
    Ok(mac.finalize().into_bytes().into())
}

/// Computes the enrolment MAC (daemon side).
pub fn enrolment_mac(secret: &[u8; SECRET_LEN], token: &[u8], sig_pk: &[u8], kem_pk: &[u8]) -> Result<[u8; MAC_LEN]> {
    compute(secret, token, sig_pk, kem_pk)
}

/// Verifies the enrolment MAC in constant time (client side).
pub fn verify_enrolment_mac(secret: &[u8; SECRET_LEN], token: &[u8], sig_pk: &[u8], kem_pk: &[u8], mac: &[u8]) -> Result<()> {
    let expected = compute(secret, token, sig_pk, kem_pk)?;
    if mac.len() == MAC_LEN && bool::from(expected.ct_eq(mac)) {
        Ok(())
    } else {
        Err(Error::Unauthenticated)
    }
}
