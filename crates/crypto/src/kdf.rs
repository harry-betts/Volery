//! HKDF-SHA-512 (RFC 5869).

use hkdf::Hkdf;
use sha2::Sha512;

use crate::{Error, Result};

/// Derives `N` bytes from `ikm` with an optional `salt` and a domain-separated
/// `info`. `purpose` becomes `"volery/v1/<purpose>"` and is prepended to
/// `info`, so keys derived for different purposes can never collide.
pub fn derive<const N: usize>(ikm: &[u8], salt: Option<&[u8]>, purpose: &str, info: &[u8]) -> Result<[u8; N]> {
    let hk = Hkdf::<Sha512>::new(salt, ikm);
    let full_info = crate::encoding::lp_concat(&[&crate::label(purpose), info]);
    let mut out = [0u8; N];
    hk.expand(&full_info, &mut out).map_err(|_| Error::Internal)?;
    Ok(out)
}
