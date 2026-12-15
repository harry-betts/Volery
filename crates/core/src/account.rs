//! Accounts: creation, the roster, recovery kits, encrypted names, linking
//! (DESIGN.md §6.5).

use volery_crypto::{aead, encoding::lp_concat, kdf, pairing, rng, wrap, xwing};
use volery_protocol::roster::{Entry, Role, Roster, SignedRoster};
use zeroize::Zeroizing;

use crate::{
    Error, Id, Result,
    keys::{Identity, Keyring},
};

/// Everything produced when a user creates an account in their first client.
pub struct NewAccount {
    /// Shared keyring.
    pub keyring: Keyring,
    /// This client's identity.
    pub identity: Identity,
    /// Genesis roster.
    pub roster: Roster,
    /// Its signed form (uploaded).
    pub signed: SignedRoster,
    /// Backup locator (uploaded).
    pub backup_id: Vec<u8>,
    /// Encrypted keyring (uploaded).
    pub backup: Vec<u8>,
    /// Recovery kit text, shown to the user once. Never uploaded.
    pub recovery_kit: Zeroizing<String>,
}

/// Unix seconds now (0 if unavailable, e.g. some WASM hosts).
pub fn now() -> u64 {
    #[cfg(not(target_arch = "wasm32"))]
    {
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
    }
    #[cfg(target_arch = "wasm32")]
    {
        0
    }
}

/// Seals a display name so only the account's clients (and devices it's sent to) can read it.
pub fn seal_name(ask: &aead::Key, account: &Id, id: &Id, name: &str) -> Result<Vec<u8>> {
    Ok(aead::seal(ask, &lp_concat(&[b"name", account, id]), name.as_bytes())?)
}

/// Opens [`seal_name`] output.
pub fn open_name(ask: &aead::Key, account: &Id, id: &Id, ct: &[u8]) -> Result<String> {
    let b = aead::open(ask, &lp_concat(&[b"name", account, id]), ct)?;
    String::from_utf8(b).map_err(|_| Error::Invalid("name is not UTF-8".into()))
}

/// Builds a roster entry for an endpoint.
pub fn entry_for(keyring: &Keyring, role: Role, id: Id, sig_pk: Vec<u8>, kem_pk: Vec<u8>, name: &str) -> Result<Entry> {
    Ok(Entry {
        id,
        role,
        sig_pk,
        kem_pk,
        name_ct: seal_name(&keyring.ask, &keyring.account, &id, name)?,
        orchestrator_host: false,
        revoked: false,
        added_at: now(),
    })
}

/// Creates a new account with this client as its first endpoint.
pub fn create_account(client_name: &str) -> Result<NewAccount> {
    let account = crate::new_id()?;
    let keyring = Keyring::generate(account)?;
    let identity = Identity::generate()?;
    let roster = Roster {
        account,
        version: 1,
        prev: [0; 32],
        ark_pk: keyring.ark.verifying_key().as_bytes().to_vec(),
        akk_pk: keyring.akk_pk.as_bytes().to_vec(),
        entries: vec![entry_for(&keyring, Role::Client, identity.id, identity.sig_pk(), identity.kem_pk_bytes(), client_name)?],
    };
    let signed = roster.sign(&keyring.ark)?;
    let rs = Zeroizing::new(rng::random_array::<32>()?);
    let (backup_id, backup) = seal_backup(&rs, &keyring)?;
    Ok(NewAccount { keyring, identity, roster, signed, backup_id, backup, recovery_kit: Zeroizing::new(encode_kit(&rs)) })
}

/// `(backup_id, sealed keyring)` for a recovery secret.
pub fn seal_backup(rs: &[u8; 32], keyring: &Keyring) -> Result<(Vec<u8>, Vec<u8>)> {
    let id = kdf::derive::<32>(rs, None, "backup-id", b"")?.to_vec();
    let k = aead::Key::from_bytes(kdf::derive::<32>(rs, None, "backup-key", b"")?);
    let sealed = aead::seal(&k, b"keyring-backup", &Zeroizing::new(keyring.export()))?;
    Ok((id, sealed))
}

/// Backup locator for a recovery kit.
pub fn backup_id_from_kit(kit: &str) -> Result<Vec<u8>> {
    let rs = decode_kit(kit)?;
    Ok(kdf::derive::<32>(rs.as_ref(), None, "backup-id", b"")?.to_vec())
}

/// Opens a backup with the recovery kit.
pub fn open_backup(kit: &str, sealed: &[u8]) -> Result<Keyring> {
    let rs = decode_kit(kit)?;
    let k = aead::Key::from_bytes(kdf::derive::<32>(rs.as_ref(), None, "backup-key", b"")?);
    let plain = Zeroizing::new(aead::open(&k, b"keyring-backup", sealed)?);
    Keyring::import(&plain)
}

const B32: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

/// 256-bit secret → 52 base32 chars + 4 checksum chars, in groups of 4.
fn encode_kit(rs: &[u8; 32]) -> String {
    let check = &volery_crypto::hash::digest32("kit-check", rs)[..3];
    let mut data = rs.to_vec();
    data.extend_from_slice(check); // 35 bytes = 280 bits = 56 chars
    let mut bits: u32 = 0;
    let mut n = 0;
    let mut chars = String::new();
    for b in data {
        bits = (bits << 8) | u32::from(b);
        n += 8;
        while n >= 5 {
            n -= 5;
            chars.push(B32[((bits >> n) & 31) as usize] as char);
        }
    }
    chars.as_bytes().chunks(4).map(|c| std::str::from_utf8(c).expect("ascii")).collect::<Vec<_>>().join("-")
}

fn decode_kit(kit: &str) -> Result<Zeroizing<[u8; 32]>> {
    let mut bits: u64 = 0;
    let mut n = 0;
    let mut out = Zeroizing::new(Vec::with_capacity(35));
    for c in kit.chars().filter(|c| !c.is_whitespace() && *c != '-') {
        let c = c.to_ascii_uppercase();
        let c = match c {
            'O' => '0',
            'I' | 'L' => '1',
            c => c,
        };
        let v = B32.iter().position(|x| *x as char == c).ok_or_else(|| Error::Invalid("recovery kit has an invalid character".into()))?;
        bits = (bits << 5) | v as u64;
        n += 5;
        if n >= 8 {
            n -= 8;
            out.push((bits >> n) as u8);
        }
    }
    if out.len() != 35 {
        return Err(Error::Invalid("recovery kit has the wrong length".into()));
    }
    let rs: [u8; 32] = out[..32].try_into().expect("len checked");
    if volery_crypto::hash::digest32("kit-check", &rs)[..3] != out[32..35] {
        return Err(Error::Invalid("recovery kit checksum failed — check for typos".into()));
    }
    Ok(Zeroizing::new(rs))
}

/// The next roster version: `edit` mutates a copy of `prev`.
pub fn next_roster(keyring: &Keyring, prev_signed: &SignedRoster, prev: &Roster, edit: impl FnOnce(&mut Roster)) -> Result<(Roster, SignedRoster)> {
    let mut r = prev.clone();
    r.version += 1;
    r.prev = prev_signed.digest();
    edit(&mut r);
    let s = r.sign(&keyring.ark)?;
    // Self-check: what we publish must pass the same rules everyone else applies.
    let verified = s.verify_successor(prev_signed, prev)?;
    Ok((verified, s))
}

// ---- linking a new client ------------------------------------------------

/// What a new client shows (as text/QR) to an existing client.
pub struct LinkCode {
    /// Link id.
    pub link_id: Id,
    /// Link secret (never sent to the server).
    pub secret: Zeroizing<[u8; 32]>,
}

impl LinkCode {
    /// Fresh code.
    pub fn generate() -> Result<Self> {
        Ok(Self { link_id: crate::new_id()?, secret: Zeroizing::new(rng::random_array()?) })
    }

    /// Compact text form.
    pub fn encode(&self) -> String {
        use base64::Engine;
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode([self.link_id.as_slice(), self.secret.as_ref()].concat())
    }

    /// Parses [`encode`](Self::encode) output.
    pub fn decode(s: &str) -> Result<Self> {
        use base64::Engine;
        let b = Zeroizing::new(
            base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(s.trim()).map_err(|_| Error::Invalid("bad link code".into()))?,
        );
        if b.len() != 48 {
            return Err(Error::Invalid("bad link code".into()));
        }
        Ok(Self { link_id: b[..16].try_into().expect("len"), secret: Zeroizing::new(b[16..].try_into().expect("len")) })
    }

    /// MAC the new client attaches to its offer.
    pub fn mac(&self, endpoint: &Id, sig_pk: &[u8], kem_pk: &[u8]) -> Result<Vec<u8>> {
        Ok(pairing::enrolment_mac(&self.secret, &lp_concat(&[b"link", &self.link_id, endpoint]), sig_pk, kem_pk)?.to_vec())
    }

    /// Existing client checks the offer.
    pub fn verify(&self, endpoint: &Id, sig_pk: &[u8], kem_pk: &[u8], mac: &[u8]) -> Result<()> {
        Ok(pairing::verify_enrolment_mac(&self.secret, &lp_concat(&[b"link", &self.link_id, endpoint]), sig_pk, kem_pk, mac)?)
    }
}

/// Existing client: wrap the keyring for the new client.
pub fn wrap_keyring_for(keyring: &Keyring, link_id: &Id, new_client_kem_pk: &[u8]) -> Result<Vec<u8>> {
    let pk = xwing::PublicKey::from_bytes(new_client_kem_pk)?;
    Ok(wrap::wrap(&pk, &lp_concat(&[b"link-keyring", link_id]), &Zeroizing::new(keyring.export()))?)
}

/// New client: unwrap the keyring it was given.
pub fn unwrap_keyring(identity: &Identity, link_id: &Id, wrapped: &[u8]) -> Result<Keyring> {
    let plain = wrap::unwrap(&identity.kem, &lp_concat(&[b"link-keyring", link_id]), wrapped)?;
    Keyring::import(&plain)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn account_creation_and_recovery() {
        let a = create_account("Firefox on laptop").unwrap();
        let r = a.signed.verify_genesis(Some(&a.keyring.ark_fingerprint())).unwrap();
        assert_eq!(r.entries.len(), 1);
        assert_eq!(open_name(&a.keyring.ask, &r.account, &r.entries[0].id, &r.entries[0].name_ct).unwrap(), "Firefox on laptop");

        assert_eq!(backup_id_from_kit(&a.recovery_kit).unwrap(), a.backup_id);
        let k = open_backup(&a.recovery_kit, &a.backup).unwrap();
        assert_eq!(k.ark.verifying_key(), a.keyring.ark.verifying_key());
        // Lower-case and spacing are tolerated; typos are caught.
        let relaxed = a.recovery_kit.to_lowercase().replace('-', " ");
        assert!(open_backup(&relaxed, &a.backup).is_ok());
        let mut typo = a.recovery_kit.to_string();
        let c = if typo.starts_with('A') { "B" } else { "A" };
        typo.replace_range(0..1, c);
        assert!(backup_id_from_kit(&typo).is_err());
    }

    #[test]
    fn roster_updates_and_linking() {
        let a = create_account("first").unwrap();
        let new = Identity::generate().unwrap();
        let code = LinkCode::decode(&LinkCode::generate().unwrap().encode()).unwrap();
        let mac = code.mac(&new.id, &new.sig_pk(), &new.kem_pk_bytes()).unwrap();
        code.verify(&new.id, &new.sig_pk(), &new.kem_pk_bytes(), &mac).unwrap();
        assert!(code.verify(&new.id, &new.sig_pk(), &a.identity.kem_pk_bytes(), &mac).is_err());

        let e = entry_for(&a.keyring, Role::Client, new.id, new.sig_pk(), new.kem_pk_bytes(), "second").unwrap();
        let (r2, _s2) = next_roster(&a.keyring, &a.signed, &a.roster, |r| r.entries.push(e)).unwrap();
        assert_eq!(r2.version, 2);
        assert!(r2.entry(&new.id).is_some());

        let w = wrap_keyring_for(&a.keyring, &code.link_id, &new.kem_pk_bytes()).unwrap();
        let k = unwrap_keyring(&new, &code.link_id, &w).unwrap();
        assert_eq!(k.ask.as_bytes(), a.keyring.ask.as_bytes());
        assert!(unwrap_keyring(&a.identity, &code.link_id, &w).is_err());
    }
}
