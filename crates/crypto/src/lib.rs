//! Volery cryptography, suite `0x01`.
//!
//! This crate is the **only** place cryptography lives (DESIGN.md §6). Every
//! asymmetric primitive is a classical + post-quantum hybrid:
//!
//! | Purpose    | Construction                                   |
//! |------------|------------------------------------------------|
//! | KEM        | X-Wing (X25519 + ML-KEM-768), draft-connolly-cfrg-xwing-kem-11 |
//! | Signatures | Composite Ed25519 + ML-DSA-65 (both must verify) |
//! | AEAD       | XChaCha20-Poly1305                             |
//! | KDF        | HKDF-SHA-512                                   |
//!
//! Higher layers should use [`wrap`], [`seal`](aead::seal)/[`open`](aead::open),
//! [`sig`] and [`pairing`] rather than the primitives directly.

#![forbid(unsafe_code)]
#![deny(missing_docs)]

pub mod aead;
pub mod app_update;
pub mod encoding;
pub mod hash;
pub mod error;
pub mod fingerprint;
pub mod kdf;
pub mod pairing;
pub mod rng;
pub mod sig;
pub mod wrap;
pub mod xwing;

pub use error::{Error, Result};

/// Identifier of the cryptographic suite defined in DESIGN.md §6.2.
///
/// Carried on every key, ciphertext and signature. Suites are never mixed.
pub const SUITE: u8 = 0x01;

/// Prefix for every domain-separation label in suite `0x01`.
pub(crate) const LABEL_PREFIX: &[u8] = b"volery/v1/";

/// Builds a domain-separation label: `"volery/v1/" || purpose`.
pub(crate) fn label(purpose: &str) -> Vec<u8> {
    let mut l = Vec::with_capacity(LABEL_PREFIX.len() + purpose.len());
    l.extend_from_slice(LABEL_PREFIX);
    l.extend_from_slice(purpose.as_bytes());
    l
}
