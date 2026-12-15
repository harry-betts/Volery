//! Unambiguous byte encodings for hash / KDF / signature inputs.
#![allow(missing_docs)]

/// Appends `len(bytes)` as a big-endian u32 followed by `bytes`.
///
/// Every variable-length field fed into a hash, KDF or signature goes through
/// this so that no two different field lists can encode to the same bytes.
pub fn put_lp(out: &mut Vec<u8>, bytes: &[u8]) {
    let len = u32::try_from(bytes.len()).expect("field longer than 4 GiB");
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(bytes);
}

/// Concatenates length-prefixed fields.
pub fn lp_concat(fields: &[&[u8]]) -> Vec<u8> {
    let mut out = Vec::with_capacity(fields.iter().map(|f| f.len() + 4).sum());
    for f in fields {
        put_lp(&mut out, f);
    }
    out
}

/// Copies a slice into a fixed-size array, or fails with `Malformed`.
pub fn array<const N: usize>(bytes: &[u8]) -> crate::Result<[u8; N]> {
    bytes.try_into().map_err(|_| crate::Error::Malformed)
}
