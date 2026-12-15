//! Domain-separated hashing for chains and identifiers.

use sha2::{Digest, Sha256, Sha512};

use crate::encoding::lp_concat;

/// `SHA-512(lp("volery/v1/hash/<purpose>") || lp(data))`, truncated to 32 bytes.
pub fn digest32(purpose: &str, data: &[u8]) -> [u8; 32] {
    let label = crate::label(&format!("hash/{purpose}"));
    let d = Sha512::digest(lp_concat(&[&label, data]));
    d[..32].try_into().expect("fixed length")
}

/// Plain SHA-256 (for interoperating with `sha256sum` release checksums).
pub fn sha256(data: &[u8]) -> [u8; 32] {
    Sha256::digest(data).into()
}
