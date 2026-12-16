//! Signatures on desktop app updates. The signature covers the version and the
//! platform as well as the file, so a valid download can't be offered as a
//! different version or to a different system.

use sha2::{Digest, Sha256};

use crate::{
    Result,
    sig::{Signature, SigningKey, VerifyingKey},
};

const PURPOSE: &str = "volery/app-update/v1";

fn message(version: &str, target: &str, file: &[u8]) -> Vec<u8> {
    let mut m = format!("{version}\n{target}\n").into_bytes();
    m.extend_from_slice(&Sha256::digest(file));
    m
}

/// Signs `file` as the update to `version` for `target` (e.g. `linux-x86_64`).
pub fn sign(key: &SigningKey, version: &str, target: &str, file: &[u8]) -> Result<Signature> {
    key.sign(PURPOSE, &message(version, target, file))
}

/// Checks that `file` is the signed update to `version` for `target`.
pub fn verify(key: &VerifyingKey, version: &str, target: &str, file: &[u8], signature: &Signature) -> Result<()> {
    key.verify(PURPOSE, &message(version, target, file), signature)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn covers_file_version_and_target() {
        let k = SigningKey::generate().unwrap();
        let s = sign(&k, "1.2.3", "linux-x86_64", b"app").unwrap();
        let v = k.verifying_key();
        assert!(verify(v, "1.2.3", "linux-x86_64", b"app", &s).is_ok());
        assert!(verify(v, "1.2.4", "linux-x86_64", b"app", &s).is_err());
        assert!(verify(v, "1.2.3", "windows-x86_64", b"app", &s).is_err());
        assert!(verify(v, "1.2.3", "linux-x86_64", b"other", &s).is_err());
        let other = SigningKey::generate().unwrap();
        assert!(verify(other.verifying_key(), "1.2.3", "linux-x86_64", b"app", &s).is_err());
    }
}
