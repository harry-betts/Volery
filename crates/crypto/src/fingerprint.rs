//! Public-key fingerprints: stable 32-byte identifiers for keys, plus a short
//! human-comparable code for the "compare these on both screens" step.

use sha2::{Digest, Sha512};

use crate::encoding::lp_concat;

/// 32-byte fingerprint of a public key of the given `kind` (e.g. `"xwing"`, `"sig"`).
pub fn fingerprint(kind: &str, public_key: &[u8]) -> [u8; 32] {
    let d = Sha512::digest(lp_concat(&[&crate::label("fpr"), kind.as_bytes(), public_key]));
    d[..32].try_into().expect("fixed length")
}

/// Short code for humans to compare, e.g. `"K7QM-2XRD-9FTA-HC4P"` (80 bits).
///
/// Crockford base32 without ambiguous characters.
pub fn display_code(fpr: &[u8; 32]) -> String {
    const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
    let mut bits: u128 = 0;
    for b in &fpr[..10] {
        bits = (bits << 8) | u128::from(*b);
    }
    let mut out = String::with_capacity(19);
    for i in 0..16 {
        if i > 0 && i % 4 == 0 {
            out.push('-');
        }
        let shift = 80 - 5 * (i + 1);
        out.push(ALPHABET[((bits >> shift) & 0x1f) as usize] as char);
    }
    out
}

/// First 8 bytes as hex, for logs and Debug output.
pub(crate) fn short_hex(bytes: &[u8]) -> String {
    bytes.iter().take(8).map(|b| format!("{b:02x}")).collect()
}
