//! Key wrapping to an X-Wing public key (DESIGN.md §6.5, "Starting a session").
//!
//! ```text
//! (ss, ct) = X-Wing.Encapsulate(recipient_pk)
//! k        = HKDF-SHA-512(ss, info = lp("volery/v1/wrap") || lp(lp(context) || lp(fpr(recipient_pk)) || lp(ct)))
//! wrapped  = suite (1) || ct (1120) || XChaCha20-Poly1305.seal(k, aad = context, secret)
//! ```
//!
//! `context` must identify *what* is being wrapped and *where* it belongs
//! (e.g. session id + epoch), so a wrapped key can't be replayed elsewhere.

use zeroize::Zeroizing;

use crate::{
    Error, Result, SUITE,
    aead::{self, Key},
    encoding::lp_concat,
    fingerprint::fingerprint,
    xwing::{self, CIPHERTEXT_LEN, Ciphertext, PublicKey, SecretKey},
};

fn derive_key(ss: &xwing::SharedSecret, context: &[u8], recipient: &PublicKey, ct: &Ciphertext) -> Result<Key> {
    let fpr = fingerprint("xwing", recipient.as_bytes());
    let info = lp_concat(&[context, &fpr, ct.as_bytes()]);
    Ok(Key::from_bytes(crate::kdf::derive::<32>(ss.as_bytes(), None, "wrap", &info)?))
}

/// Encrypts `secret` so only the holder of `recipient`'s secret key can read it.
pub fn wrap(recipient: &PublicKey, context: &[u8], secret: &[u8]) -> Result<Vec<u8>> {
    let (ss, ct) = recipient.encapsulate()?;
    let k = derive_key(&ss, context, recipient, &ct)?;
    let sealed = aead::seal(&k, context, secret)?;
    let mut out = Vec::with_capacity(1 + CIPHERTEXT_LEN + sealed.len());
    out.push(SUITE);
    out.extend_from_slice(ct.as_bytes());
    out.extend_from_slice(&sealed);
    Ok(out)
}

/// Reverses [`wrap`]. Fails if the key, context or any byte is wrong.
pub fn unwrap(recipient: &SecretKey, context: &[u8], wrapped: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
    if wrapped.len() < 1 + CIPHERTEXT_LEN + aead::OVERHEAD || wrapped[0] != SUITE {
        return Err(Error::Malformed);
    }
    let ct = Ciphertext::from_bytes(&wrapped[1..1 + CIPHERTEXT_LEN])?;
    let ss = recipient.decapsulate(&ct);
    let k = derive_key(&ss, context, &recipient.public_key(), &ct)?;
    Ok(Zeroizing::new(aead::open(&k, context, &wrapped[1 + CIPHERTEXT_LEN..])?))
}

/// Convenience: wrap a symmetric [`Key`].
pub fn wrap_key(recipient: &PublicKey, context: &[u8], key: &Key) -> Result<Vec<u8>> {
    wrap(recipient, context, key.as_bytes())
}

/// Convenience: unwrap a symmetric [`Key`].
pub fn unwrap_key(recipient: &SecretKey, context: &[u8], wrapped: &[u8]) -> Result<Key> {
    let bytes = unwrap(recipient, context, wrapped)?;
    Ok(Key::from_bytes(crate::encoding::array(&bytes)?))
}
