//! Release verification (DESIGN.md §5.6): `SHA256SUMS` signed with the offline
//! post-quantum release key, pinned by devices from their join code.

use volery_crypto::sig::{Signature, VerifyingKey};

use crate::{Error, Result};

/// Signature purpose label for release checksum files.
pub const PURPOSE: &str = "volery-release-v1";

/// Verifies `sums` (the `SHA256SUMS` file) against its hex signature.
pub fn verify_sums(release_key: &[u8], sums: &[u8], sig_hex: &str) -> Result<()> {
    let vk = VerifyingKey::from_bytes(release_key)?;
    let sig = Signature::from_bytes(&hex::decode(sig_hex.trim()).map_err(|_| Error::Invalid("bad signature encoding".into()))?)?;
    vk.verify(PURPOSE, sums, &sig).map_err(|_| Error::Invalid("release signature does not verify".into()))
}

/// A short, readable name for a release key, for comparing by eye:
/// `ABCD-EF01-2345-6789` (the first 8 bytes of its SHA-256).
pub fn fingerprint(release_key: &[u8]) -> String {
    let h = hex::encode_upper(&volery_crypto::hash::sha256(release_key)[..8]);
    h.as_bytes().chunks(4).map(|c| String::from_utf8_lossy(c).into_owned()).collect::<Vec<_>>().join("-")
}

/// Checks `file`'s bytes against its line in a verified `SHA256SUMS`.
pub fn check_file(sums: &[u8], name: &str, data: &[u8]) -> Result<()> {
    let text = String::from_utf8_lossy(sums);
    let want = text
        .lines()
        .find_map(|l| {
            let mut it = l.split_whitespace();
            let (h, f) = (it.next()?, it.next()?);
            (f.trim_start_matches('*') == name).then(|| h.to_owned())
        })
        .ok_or_else(|| Error::Invalid(format!("{name} is not in the release checksums")))?;
    if hex::encode(volery_crypto::hash::sha256(data)) != want.to_lowercase() {
        return Err(Error::Invalid(format!("{name} doesn't match the release checksums")));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use volery_crypto::sig::SigningKey;

    #[test]
    fn fingerprints_are_short_and_stable() {
        let a = SigningKey::generate().unwrap();
        let f = fingerprint(a.verifying_key().as_bytes());
        assert_eq!(f.len(), 19);
        assert_eq!(f.matches('-').count(), 3);
        assert_eq!(f, fingerprint(a.verifying_key().as_bytes()));
        assert_ne!(f, fingerprint(SigningKey::generate().unwrap().verifying_key().as_bytes()));
    }

    #[test]
    fn signed_checksums() {
        let k = SigningKey::generate().unwrap();
        let bin = b"\x7fELF pretend";
        let sums = format!("{}  voleryd-linux-x86_64\n", hex::encode(volery_crypto::hash::sha256(bin)));
        let sig = hex::encode(k.sign(PURPOSE, sums.as_bytes()).unwrap().as_bytes());
        verify_sums(k.verifying_key().as_bytes(), sums.as_bytes(), &sig).unwrap();
        check_file(sums.as_bytes(), "voleryd-linux-x86_64", bin).unwrap();
        assert!(check_file(sums.as_bytes(), "voleryd-linux-x86_64", b"tampered").is_err());
        assert!(check_file(sums.as_bytes(), "voleryd-darwin-aarch64", bin).is_err());
        let other = SigningKey::generate().unwrap();
        assert!(verify_sums(other.verifying_key().as_bytes(), sums.as_bytes(), &sig).is_err());
        assert!(verify_sums(k.verifying_key().as_bytes(), b"edited", &sig).is_err());
    }
}
