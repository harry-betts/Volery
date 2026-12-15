//! XChaCha20-Poly1305 with random 192-bit nonces.
//!
//! Sealed format: `suite (1) || nonce (24) || ciphertext+tag`.
//! The suite byte is also bound into the associated data.

use chacha20poly1305::{
    XChaCha20Poly1305, XNonce,
    aead::{Aead, KeyInit, Payload},
};
use zeroize::{Zeroize, ZeroizeOnDrop};

use crate::{Error, Result, SUITE};

/// Nonce length in bytes.
pub const NONCE_LEN: usize = 24;
/// Authentication tag length in bytes.
pub const TAG_LEN: usize = 16;
/// Bytes added to a plaintext by [`seal`].
pub const OVERHEAD: usize = 1 + NONCE_LEN + TAG_LEN;

/// A 256-bit symmetric key. Zeroed on drop.
#[derive(Clone, Zeroize, ZeroizeOnDrop)]
pub struct Key([u8; 32]);

impl Key {
    /// Wraps raw key bytes.
    pub fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }
    /// Raw key bytes. Handle with care.
    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

impl core::fmt::Debug for Key {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("Key(<redacted>)")
    }
}

fn full_aad(aad: &[u8]) -> Vec<u8> {
    let mut a = Vec::with_capacity(aad.len() + 1);
    a.push(SUITE);
    a.extend_from_slice(aad);
    a
}

/// Encrypts `plaintext`, authenticating it together with `aad`.
pub fn seal(key: &Key, aad: &[u8], plaintext: &[u8]) -> Result<Vec<u8>> {
    let nonce: [u8; NONCE_LEN] = crate::rng::random_array()?;
    seal_with_nonce(key, &nonce, aad, plaintext)
}

pub(crate) fn seal_with_nonce(key: &Key, nonce: &[u8; NONCE_LEN], aad: &[u8], plaintext: &[u8]) -> Result<Vec<u8>> {
    let cipher = XChaCha20Poly1305::new((&key.0).into());
    let aad = full_aad(aad);
    let ct = cipher
        .encrypt(&XNonce::from(*nonce), Payload { msg: plaintext, aad: &aad })
        .map_err(|_| Error::Internal)?;
    let mut out = Vec::with_capacity(1 + NONCE_LEN + ct.len());
    out.push(SUITE);
    out.extend_from_slice(nonce);
    out.extend_from_slice(&ct);
    Ok(out)
}

/// Decrypts output of [`seal`]. Fails if the key, `aad` or any byte differs.
pub fn open(key: &Key, aad: &[u8], sealed: &[u8]) -> Result<Vec<u8>> {
    if sealed.len() < OVERHEAD || sealed[0] != SUITE {
        return Err(Error::Malformed);
    }
    let (nonce, ct) = sealed[1..].split_at(NONCE_LEN);
    let cipher = XChaCha20Poly1305::new((&key.0).into());
    let aad = full_aad(aad);
    cipher
        .decrypt(&XNonce::try_from(nonce).map_err(|_| Error::Malformed)?, Payload { msg: ct, aad: &aad })
        .map_err(|_| Error::Unauthenticated)
}
