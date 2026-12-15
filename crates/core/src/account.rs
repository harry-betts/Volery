//! Accounts: creation, the roster, recovery kits, encrypted names, linking,
//! key rotation (DESIGN.md §5, ADR 0006).

use volery_crypto::{aead, encoding::lp_concat, kdf, pairing, rng, sig, wrap, xwing};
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
    /// This client's identity (it's the first admin).
    pub identity: Identity,
    /// Genesis roster.
    pub roster: Roster,
    /// Its signed form (uploaded). Its digest is the account fingerprint.
    pub signed: SignedRoster,
    /// Backup locator (uploaded).
    pub backup_id: Vec<u8>,
    /// Encrypted keyring (uploaded).
    pub backup: Vec<u8>,
    /// Recovery kit text, shown to the user once. Never uploaded.
    pub recovery_kit: Zeroizing<String>,
}

/// Unix seconds now.
pub fn now() -> u64 {
    crate::now_ms() / 1000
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

/// Builds a roster entry for an endpoint. Clients are admins unless told otherwise.
pub fn entry_for(keyring: &Keyring, role: Role, id: Id, sig_pk: Vec<u8>, kem_pk: Vec<u8>, name: &str) -> Result<Entry> {
    Ok(Entry {
        id,
        role,
        sig_pk,
        kem_pk,
        name_ct: seal_name(&keyring.ask, &keyring.account, &id, name)?,
        admin: role == Role::Client,
        orchestrator_host: false,
        revoked: false,
        added_at: now(),
    })
}

// ---- recovery kit ---------------------------------------------------------------

/// What a recovery secret unlocks.
struct RecoveryKeys {
    id: Id,
    sig: sig::SigningKey,
    backup_key: [u8; 32],
    backup_id: Vec<u8>,
}

fn recovery_keys(rs: &[u8; 32]) -> Result<RecoveryKeys> {
    let id: Id = kdf::derive::<16>(rs, None, "recovery-id", b"")?;
    let seed = Zeroizing::new(kdf::derive::<64>(rs, None, "recovery-sig", b"")?);
    Ok(RecoveryKeys {
        id,
        sig: sig::SigningKey::from_seed(&seed),
        backup_key: kdf::derive::<32>(rs, None, "backup-key", b"")?,
        backup_id: kdf::derive::<32>(rs, None, "backup-id", b"")?.to_vec(),
    })
}

/// Creates a new account with this client as its first admin, plus the recovery key.
pub fn create_account(client_name: &str) -> Result<NewAccount> {
    let account = crate::new_id()?;
    let rs = Zeroizing::new(rng::random_array::<32>()?);
    let rk = recovery_keys(&rs)?;
    let mut keyring = Keyring::generate(account, rk.backup_key, rk.backup_id.clone())?;
    let identity = Identity::generate()?;
    let mut recovery = entry_for(&keyring, Role::Recovery, rk.id, rk.sig.verifying_key().as_bytes().to_vec(), vec![], "Recovery key")?;
    recovery.admin = false;
    let roster = Roster {
        account,
        version: 1,
        prev: [0; 32],
        akk_pk: keyring.akk_pk.as_bytes().to_vec(),
        entries: vec![entry_for(&keyring, Role::Client, identity.id, identity.sig_pk(), identity.kem_pk_bytes(), client_name)?, recovery],
    };
    let signed = roster.sign(identity.id, &identity.sig)?;
    signed.verify_genesis(None)?;
    keyring.fpr = signed.digest();
    let backup = seal_backup(&keyring)?;
    Ok(NewAccount { backup_id: keyring.backup_id.clone(), keyring, identity, roster, signed, backup, recovery_kit: Zeroizing::new(encode_kit(&rs)) })
}

/// Seals the keyring for the server-side backup (any client can re-seal after rotation).
pub fn seal_backup(keyring: &Keyring) -> Result<Vec<u8>> {
    Ok(aead::seal(&keyring.backup_key, b"keyring-backup", &Zeroizing::new(keyring.export()))?)
}

/// Backup locator for a recovery kit.
pub fn backup_id_from_kit(kit: &str) -> Result<Vec<u8>> {
    Ok(recovery_keys(&*decode_kit(kit)?)?.backup_id)
}

/// Opens a backup with the recovery kit. Returns the keyring and the recovery
/// signer (id + key) that may authorise a new browser in the roster.
pub fn open_backup(kit: &str, sealed: &[u8]) -> Result<(Keyring, Id, sig::SigningKey)> {
    let rk = recovery_keys(&*decode_kit(kit)?)?;
    let plain = Zeroizing::new(aead::open(&aead::Key::from_bytes(rk.backup_key), b"keyring-backup", sealed)?);
    Ok((Keyring::import(&plain)?, rk.id, rk.sig))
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

/// The next roster version, signed by `signer` (an admin or the recovery key).
pub fn next_roster(signer_id: Id, signer: &sig::SigningKey, prev_signed: &SignedRoster, prev: &Roster, edit: impl FnOnce(&mut Roster)) -> Result<(Roster, SignedRoster)> {
    let mut r = prev.clone();
    r.version += 1;
    r.prev = prev_signed.digest();
    edit(&mut r);
    let s = r.sign(signer_id, signer)?;
    // Self-check: what we publish must pass the same rules everyone else applies.
    let verified = s.verify_successor(prev_signed, prev)?;
    Ok((verified, s))
}

/// Removes a browser and rotates the account keys (ADR 0006). Returns the new
/// roster and the rotated keyring; the caller publishes the roster, sends
/// [`wrap_keyring_for`] output to each remaining browser and re-seals the backup.
pub fn remove_client(me: &Identity, keyring: &Keyring, prev_signed: &SignedRoster, prev: &Roster, removed: &Id) -> Result<(Roster, SignedRoster, Keyring)> {
    let mut kr = Keyring::import(&Zeroizing::new(keyring.export()))?;
    let old_ask = kr.rotate()?;
    // Re-seal every name under the new storage key.
    let mut names = vec![];
    for e in &prev.entries {
        let n = open_name(&old_ask, &prev.account, &e.id, &e.name_ct).unwrap_or_default();
        names.push((e.id, seal_name(&kr.ask, &prev.account, &e.id, &n)?));
    }
    let akk_pk = kr.akk_pk.as_bytes().to_vec();
    let (r, s) = next_roster(me.id, &me.sig, prev_signed, prev, |r| {
        r.akk_pk = akk_pk;
        for e in r.entries.iter_mut() {
            if let Some((_, ct)) = names.iter().find(|(id, _)| *id == e.id) {
                e.name_ct = ct.clone();
            }
            if &e.id == removed {
                e.revoked = true;
                e.admin = false;
            }
        }
    })?;
    Ok((r, s, kr))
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
        let b = Zeroizing::new(base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(s.trim()).map_err(|_| Error::Invalid("bad link code".into()))?);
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

/// Wraps the keyring for another browser (linking, or after rotation).
pub fn wrap_keyring_for(keyring: &Keyring, context: &[u8], client_kem_pk: &[u8]) -> Result<Vec<u8>> {
    let pk = xwing::PublicKey::from_bytes(client_kem_pk)?;
    Ok(wrap::wrap(&pk, &lp_concat(&[b"keyring", context]), &Zeroizing::new(keyring.export()))?)
}

/// Unwraps a keyring sent with [`wrap_keyring_for`].
pub fn unwrap_keyring(identity: &Identity, context: &[u8], wrapped: &[u8]) -> Result<Keyring> {
    let plain = wrap::unwrap(&identity.kem, &lp_concat(&[b"keyring", context]), wrapped)?;
    Keyring::import(&plain)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn account_creation_and_recovery() {
        let a = create_account("Firefox on laptop").unwrap();
        let r = a.signed.verify_genesis(Some(&a.signed.digest())).unwrap();
        assert_eq!(r.live(Role::Client).count(), 1);
        assert_eq!(r.live(Role::Recovery).count(), 1);
        assert_eq!(open_name(&a.keyring.ask, &r.account, &a.identity.id, &r.entry(&a.identity.id).unwrap().name_ct).unwrap(), "Firefox on laptop");

        assert_eq!(backup_id_from_kit(&a.recovery_kit).unwrap(), a.backup_id);
        let (k, rec_id, rec_key) = open_backup(&a.recovery_kit, &a.backup).unwrap();
        assert_eq!(k.ask.as_bytes(), a.keyring.ask.as_bytes());
        // The recovery key can add a new browser.
        let fresh = Identity::generate().unwrap();
        let e = entry_for(&k, Role::Client, fresh.id, fresh.sig_pk(), fresh.kem_pk_bytes(), "recovered").unwrap();
        assert!(next_roster(rec_id, &rec_key, &a.signed, &a.roster, |r| r.entries.push(e)).is_ok());

        let relaxed = a.recovery_kit.to_lowercase().replace('-', " ");
        assert!(open_backup(&relaxed, &a.backup).is_ok());
        let mut typo = a.recovery_kit.to_string();
        let c = if typo.starts_with('A') { "B" } else { "A" };
        typo.replace_range(0..1, c);
        assert!(backup_id_from_kit(&typo).is_err());
    }

    #[test]
    fn linking_and_removal_rotate_keys() {
        let a = create_account("first").unwrap();
        let second = Identity::generate().unwrap();
        let code = LinkCode::decode(&LinkCode::generate().unwrap().encode()).unwrap();
        let mac = code.mac(&second.id, &second.sig_pk(), &second.kem_pk_bytes()).unwrap();
        code.verify(&second.id, &second.sig_pk(), &second.kem_pk_bytes(), &mac).unwrap();

        let e = entry_for(&a.keyring, Role::Client, second.id, second.sig_pk(), second.kem_pk_bytes(), "second").unwrap();
        let (r2, s2) = next_roster(a.identity.id, &a.identity.sig, &a.signed, &a.roster, |r| r.entries.push(e)).unwrap();
        let w = wrap_keyring_for(&a.keyring, &code.link_id, &second.kem_pk_bytes()).unwrap();
        let k2 = unwrap_keyring(&second, &code.link_id, &w).unwrap();
        assert_eq!(k2.ask.as_bytes(), a.keyring.ask.as_bytes());

        // The second browser removes the first: keys rotate, names still readable, first can't sign.
        let (r3, s3, rotated) = remove_client(&second, &k2, &s2, &r2, &a.identity.id).unwrap();
        assert_ne!(rotated.akk_pk.as_bytes(), k2.akk_pk.as_bytes());
        assert_eq!(rotated.old_akks.len(), 1);
        assert_eq!(open_name(&rotated.ask, &r3.account, &second.id, &r3.entry(&second.id).unwrap().name_ct).unwrap(), "second");
        assert!(r3.entry(&a.identity.id).is_none());
        assert!(next_roster(a.identity.id, &a.identity.sig, &s3, &r3, |_| {}).is_err());
    }
}
