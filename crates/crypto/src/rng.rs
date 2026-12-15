//! Randomness from the operating system (or `crypto.getRandomValues` under WASM).

use crate::{Error, Result};

/// Returns `N` bytes from the OS CSPRNG.
pub fn random_array<const N: usize>() -> Result<[u8; N]> {
    let mut out = [0u8; N];
    getrandom::fill(&mut out).map_err(|_| Error::Randomness)?;
    Ok(out)
}

/// Returns a fresh 256-bit symmetric key.
pub fn random_key() -> Result<crate::aead::Key> {
    Ok(crate::aead::Key::from_bytes(random_array()?))
}
