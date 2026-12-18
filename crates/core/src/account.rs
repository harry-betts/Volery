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
    /// Opens the backup (sealed to `kem_pk`, which is in the roster).
    kem: xwing::SecretKey,
    kem_pk: xwing::PublicKey,
    /// Legacy symmetric backup key (accounts from before `kem`).
    backup_key: Zeroizing<[u8; 32]>,
    backup_id: Vec<u8>,
}

fn recovery_keys(rs: &[u8; 32]) -> Result<RecoveryKeys> {
    let id: Id = kdf::derive::<16>(rs, None, "recovery-id", b"")?;
    let seed = Zeroizing::new(kdf::derive::<64>(rs, None, "recovery-sig", b"")?);
    let (kem, kem_pk) = xwing::SecretKey::from_seed(kdf::derive::<32>(rs, None, "recovery-kem", b"")?);
    Ok(RecoveryKeys {
        id,
        sig: sig::SigningKey::from_seed(&seed),
        kem,
        kem_pk,
        backup_key: Zeroizing::new(kdf::derive::<32>(rs, None, "backup-key", b"")?),
        backup_id: kdf::derive::<32>(rs, None, "backup-id", b"")?.to_vec(),
    })
}

/// Creates a new account with this client as its first admin, plus the recovery key.
pub fn create_account(client_name: &str) -> Result<NewAccount> {
    let account = crate::new_id()?;
    let rs = Zeroizing::new(rng::random_array::<32>()?);
    let rk = recovery_keys(&rs)?;
    let mut keyring = Keyring::generate(account, rk.backup_id.clone())?;
    let identity = Identity::generate()?;
    let mut recovery = entry_for(&keyring, Role::Recovery, rk.id, rk.sig.verifying_key().as_bytes().to_vec(), rk.kem_pk.as_bytes().to_vec(), "Recovery key")?;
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
    let backup = seal_backup(&keyring, &roster)?;
    Ok(NewAccount { backup_id: keyring.backup_id.clone(), keyring, identity, roster, signed, backup, recovery_kit: Zeroizing::new(encode_kit(&rs)) })
}

const BACKUP_CONTEXT: &[u8] = b"keyring-backup";

/// Seals the keyring for the server-side backup (any client can re-seal after
/// rotation). It's wrapped to the recovery kit's KEM key from the roster, so
/// only the kit can open it: a removed browser can't read the re-sealed
/// keyring. Accounts from before recovery KEM keys fall back to their legacy
/// symmetric key until a recovery upgrades them.
pub fn seal_backup(keyring: &Keyring, roster: &Roster) -> Result<Vec<u8>> {
    let plain = Zeroizing::new(keyring.export());
    if let Some(pk) = roster.recovery_kem_key() {
        return Ok(wrap::wrap(&pk, BACKUP_CONTEXT, &plain)?);
    }
    let key = keyring.backup_key.as_ref().ok_or_else(|| Error::Invalid("this account has no key for its recovery backup".into()))?;
    Ok(aead::seal(key, BACKUP_CONTEXT, &plain)?)
}

/// A backup opened with the recovery kit.
pub struct Recovered {
    /// The account keyring.
    pub keyring: Keyring,
    /// Recovery signer id (may authorise a new browser in the roster).
    pub id: Id,
    /// Recovery signing key.
    pub sig: sig::SigningKey,
    /// The kit's backup KEM key, for upgrading accounts whose roster lacks it.
    pub kem_pk: Vec<u8>,
}

/// Backup locator for a recovery kit.
pub fn backup_id_from_kit(kit: &str) -> Result<Vec<u8>> {
    Ok(recovery_keys(&*decode_kit(kit)?)?.backup_id)
}

/// Opens a backup with the recovery kit (either format).
pub fn open_backup(kit: &str, sealed: &[u8]) -> Result<Recovered> {
    let rk = recovery_keys(&*decode_kit(kit)?)?;
    let plain = match wrap::unwrap(&rk.kem, BACKUP_CONTEXT, sealed) {
        Ok(p) => p,
        Err(_) => Zeroizing::new(aead::open(&aead::Key::from_bytes(*rk.backup_key), BACKUP_CONTEXT, sealed).map_err(|_| Error::Invalid("this recovery key doesn't open the backup".into()))?),
    };
    Ok(Recovered { keyring: Keyring::import(&plain)?, id: rk.id, sig: rk.sig, kem_pk: rk.kem_pk.as_bytes().to_vec() })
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

/// Checks a roster chain (already verified, oldest first) extends the newest
/// roster this endpoint accepted before, `(version, digest)`: a server can't
/// roll it back to an older version, or swap in a fork, after a restart.
pub fn check_chain_extends(chain: &[SignedRoster], mark: Option<(u64, [u8; 32])>) -> Result<()> {
    let Some((v, d)) = mark else { return Ok(()) };
    // Versions count from 1, one per chain entry.
    match usize::try_from(v).ok().and_then(|v| v.checked_sub(1)).and_then(|i| chain.get(i)) {
        None => Err(Error::Invalid("the server offered an older roster than this browser has seen".into())),
        Some(s) if s.digest() != d => Err(Error::Invalid("the server offered a roster that conflicts with one this browser has seen".into())),
        Some(_) => Ok(()),
    }
}

/// Removes a browser and rotates the account keys (ADR 0006). Returns the new
/// roster and the rotated keyring; the caller publishes the roster, sends
/// [`wrap_keyring_for`] output to each remaining browser and re-seals the backup.
pub fn remove_client(me: &Identity, keyring: &Keyring, prev_signed: &SignedRoster, prev: &Roster, removed: &Id) -> Result<(Roster, SignedRoster, Keyring)> {
    let mut kr = Keyring::import(&Zeroizing::new(keyring.export()))?;
    let old_ask = kr.rotate()?;
    if prev.recovery_kem_key().is_some() {
        // The backup is sealed to the kit's KEM key: nothing needs the legacy key.
        kr.backup_key = None;
    }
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

/// Replaces the recovery key. The current kit retires itself in a roster it signs,
/// naming the new kit; the account keys rotate too (so a copy of the old backup
/// opens nothing current) and the backup moves to the new kit's id. Returns the
/// roster, the rotated keyring and the new kit's text, which the person must save
/// before the roster is published.
pub fn replace_recovery(old_kit: &str, keyring: &Keyring, prev_signed: &SignedRoster, prev: &Roster) -> Result<(Roster, SignedRoster, Keyring, Zeroizing<String>)> {
    let old = recovery_keys(&*decode_kit(old_kit)?)?;
    let entry = prev.live(Role::Recovery).next().ok_or_else(|| Error::Invalid("this account has no recovery key".into()))?;
    if entry.id != old.id {
        return Err(Error::Invalid("that isn't this account's current recovery key".into()));
    }
    let rs = Zeroizing::new(rng::random_array::<32>()?);
    let new = recovery_keys(&rs)?;
    let mut kr = Keyring::import(&Zeroizing::new(keyring.export()))?;
    let old_ask = kr.rotate()?;
    kr.backup_key = None;
    kr.backup_id = new.backup_id.clone();
    let mut names = vec![];
    for e in &prev.entries {
        let n = open_name(&old_ask, &prev.account, &e.id, &e.name_ct).unwrap_or_default();
        names.push((e.id, seal_name(&kr.ask, &prev.account, &e.id, &n)?));
    }
    let akk_pk = kr.akk_pk.as_bytes().to_vec();
    let mut successor = entry_for(&kr, Role::Recovery, new.id, new.sig.verifying_key().as_bytes().to_vec(), new.kem_pk.as_bytes().to_vec(), "Recovery key")?;
    successor.admin = false;
    let (r, s) = next_roster(old.id, &old.sig, prev_signed, prev, |r| {
        r.akk_pk = akk_pk;
        for e in r.entries.iter_mut() {
            if let Some((_, ct)) = names.iter().find(|(id, _)| *id == e.id) {
                e.name_ct = ct.clone();
            }
            if e.id == old.id {
                e.revoked = true;
            }
        }
        r.entries.push(successor);
    })?;
    Ok((r, s, kr, Zeroizing::new(encode_kit(&rs))))
}

/// Upgrades an account from before recovery KEM keys: records the kit's KEM
/// key in the roster's recovery entry (only valid in a roster the recovery key
/// signs). A no-op when the entry already has one.
pub fn set_recovery_kem(r: &mut Roster, kem_pk: &[u8]) {
    if let Some(e) = r.entries.iter_mut().find(|e| e.role == Role::Recovery && !e.revoked && e.kem_pk.is_empty()) {
        e.kem_pk = kem_pk.to_vec();
    }
}

/// Upgrades an account from before recovery KEM keys without a full
/// recovery: the kit signs a roster that records its KEM key, so the backup
/// can be sealed to the kit instead of the symmetric key every browser holds
/// (a removed browser could otherwise read the re-sealed keyring).
pub fn upgrade_recovery(kit: &str, prev_signed: &SignedRoster, prev: &Roster) -> Result<(Roster, SignedRoster)> {
    let rk = recovery_keys(&*decode_kit(kit)?)?;
    let entry = prev.live(Role::Recovery).next().ok_or_else(|| Error::Invalid("this account has no recovery key".into()))?;
    if entry.id != rk.id {
        return Err(Error::Invalid("that recovery key belongs to a different account".into()));
    }
    if !entry.kem_pk.is_empty() {
        return Err(Error::Invalid("the recovery backup is already up to date".into()));
    }
    let kem_pk = rk.kem_pk.as_bytes().to_vec();
    next_roster(rk.id, &rk.sig, prev_signed, prev, |r| set_recovery_kem(r, &kem_pk))
}

/// Whether `kit` is the recovery key of this account, as the roster has it.
/// Changes nothing.
pub fn check_recovery_kit(kit: &str, roster: &Roster) -> Result<()> {
    let rk = recovery_keys(&*decode_kit(kit)?)?;
    let entry = roster.live(Role::Recovery).next().ok_or_else(|| Error::Invalid("this account has no recovery key".into()))?;
    if entry.id != rk.id {
        return Err(Error::Invalid("that isn't this account's current recovery key (it may be another account's, or one that was replaced)".into()));
    }
    Ok(())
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
        let Recovered { keyring: k, id: rec_id, sig: rec_key, .. } = open_backup(&a.recovery_kit, &a.backup).unwrap();
        assert_eq!(k.ask.as_bytes(), a.keyring.ask.as_bytes());
        // Browsers hold nothing that opens the backup.
        assert!(k.backup_key.is_none());
        assert!(r.recovery_kem_key().is_some());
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

        // Rollback protection: once v3 was seen, v1..v2 is refused, and so is a fork of v3.
        let mark = Some((3, s3.digest()));
        assert!(check_chain_extends(&[a.signed.clone(), s2.clone(), s3.clone()], mark).is_ok());
        assert!(check_chain_extends(&[a.signed.clone(), s2.clone()], mark).is_err());
        let (_, fork) = next_roster(second.id, &second.sig, &s2, &r2, |_| {}).unwrap();
        assert!(check_chain_extends(&[a.signed.clone(), s2.clone(), fork], mark).is_err());
        assert!(check_chain_extends(std::slice::from_ref(&a.signed), None).is_ok());
        // And a keyring that rotated knows a roster naming its old key is stale.
        assert!(rotated.is_old_akk(&r2.akk_pk));
        assert!(!rotated.is_old_akk(&r3.akk_pk));
    }

    #[test]
    fn removed_browser_cannot_open_the_resealed_backup() {
        let a = create_account("first").unwrap();
        let second = Identity::generate().unwrap();
        let e = entry_for(&a.keyring, Role::Client, second.id, second.sig_pk(), second.kem_pk_bytes(), "second").unwrap();
        let (r2, s2) = next_roster(a.identity.id, &a.identity.sig, &a.signed, &a.roster, |r| r.entries.push(e)).unwrap();
        let (r3, _s3, rotated) = remove_client(&a.identity, &a.keyring, &s2, &r2, &second.id).unwrap();
        let backup = seal_backup(&rotated, &r3).unwrap();
        // Everything the removed browser held: the old keyring (no backup key in it).
        assert!(a.keyring.backup_key.is_none());
        assert!(aead::open(&aead::Key::from_bytes([0; 32]), BACKUP_CONTEXT, &backup).is_err());
        for k in a.keyring.all_akks() {
            assert!(wrap::unwrap(k, BACKUP_CONTEXT, &backup).is_err());
        }
        // The kit opens it and gets the new keys.
        let rec = open_backup(&a.recovery_kit, &backup).unwrap();
        assert_eq!(rec.keyring.akk_pk.as_bytes(), rotated.akk_pk.as_bytes());
    }

    #[test]
    fn legacy_backups_open_and_recovery_upgrades_them() {
        // An account from before recovery KEM keys: symmetric backup key in every keyring.
        let rs = Zeroizing::new(rng::random_array::<32>().unwrap());
        let rk = recovery_keys(&rs).unwrap();
        let kit = encode_kit(&rs);
        let mut keyring = Keyring::generate(crate::new_id().unwrap(), rk.backup_id.clone()).unwrap();
        keyring.backup_key = Some(aead::Key::from_bytes(*rk.backup_key));
        let admin = Identity::generate().unwrap();
        let mut recovery = entry_for(&keyring, Role::Recovery, rk.id, rk.sig.verifying_key().as_bytes().to_vec(), vec![], "Recovery key").unwrap();
        recovery.admin = false;
        let roster = Roster {
            account: keyring.account,
            version: 1,
            prev: [0; 32],
            akk_pk: keyring.akk_pk.as_bytes().to_vec(),
            entries: vec![entry_for(&keyring, Role::Client, admin.id, admin.sig_pk(), admin.kem_pk_bytes(), "old").unwrap(), recovery],
        };
        let signed = roster.sign(admin.id, &admin.sig).unwrap();
        let legacy = seal_backup(&keyring, &roster).unwrap();
        let rec = open_backup(&kit, &legacy).unwrap();
        assert_eq!(rec.keyring.akk_pk.as_bytes(), keyring.akk_pk.as_bytes());

        // Recovery adds a browser and, in the same roster, the kit's KEM key.
        let fresh = Identity::generate().unwrap();
        let e = entry_for(&rec.keyring, Role::Client, fresh.id, fresh.sig_pk(), fresh.kem_pk_bytes(), "recovered").unwrap();
        let (r2, _) = next_roster(rec.id, &rec.sig, &signed, &roster, |r| {
            r.entries.push(e);
            set_recovery_kem(r, &rec.kem_pk);
        })
        .unwrap();
        let upgraded = seal_backup(&rec.keyring, &r2).unwrap();
        // The legacy key every old browser holds no longer opens it; the kit does.
        assert!(aead::open(keyring.backup_key.as_ref().unwrap(), BACKUP_CONTEXT, &upgraded).is_err());
        assert!(open_backup(&kit, &upgraded).is_ok());
    }

    #[test]
    fn the_kit_upgrades_a_legacy_account_in_place() {
        let rs = Zeroizing::new(rng::random_array::<32>().unwrap());
        let rk = recovery_keys(&rs).unwrap();
        let kit = encode_kit(&rs);
        let mut keyring = Keyring::generate(crate::new_id().unwrap(), rk.backup_id.clone()).unwrap();
        keyring.backup_key = Some(aead::Key::from_bytes(*rk.backup_key));
        let admin = Identity::generate().unwrap();
        let mut recovery = entry_for(&keyring, Role::Recovery, rk.id, rk.sig.verifying_key().as_bytes().to_vec(), vec![], "Recovery key").unwrap();
        recovery.admin = false;
        let roster = Roster {
            account: keyring.account,
            version: 1,
            prev: [0; 32],
            akk_pk: keyring.akk_pk.as_bytes().to_vec(),
            entries: vec![entry_for(&keyring, Role::Client, admin.id, admin.sig_pk(), admin.kem_pk_bytes(), "old").unwrap(), recovery],
        };
        let signed = roster.sign(admin.id, &admin.sig).unwrap();
        // Another account's kit is refused.
        let other = create_account("other").unwrap();
        assert!(upgrade_recovery(&other.recovery_kit, &signed, &roster).is_err());
        let (r2, s2) = upgrade_recovery(&kit, &signed, &roster).unwrap();
        assert!(r2.recovery_kem_key().is_some());
        assert_eq!(r2.live(Role::Client).count(), 1);
        // Once is enough.
        assert!(upgrade_recovery(&kit, &s2, &r2).is_err());
        // From now on a removal seals the backup to the kit, not the legacy key.
        keyring.backup_key = None;
        let backup = seal_backup(&keyring, &r2).unwrap();
        assert!(aead::open(&aead::Key::from_bytes(*rk.backup_key), BACKUP_CONTEXT, &backup).is_err());
        assert_eq!(open_backup(&kit, &backup).unwrap().keyring.akk_pk.as_bytes(), keyring.akk_pk.as_bytes());
    }

    #[test]
    fn replacing_the_recovery_key_retires_the_old_one() {
        let a = create_account("first").unwrap();
        // Another account's kit, or a made-up one, can't replace it.
        let other = create_account("other").unwrap();
        assert!(replace_recovery(&other.recovery_kit, &a.keyring, &a.signed, &a.roster).is_err());
        let (r2, s2, kr, new_kit) = replace_recovery(&a.recovery_kit, &a.keyring, &a.signed, &a.roster).unwrap();
        // The chain a device or server checks accepts it, and exactly one recovery key is live.
        let chain = vec![a.signed.clone(), s2.clone()];
        let latest = SignedRoster::verify_chain(&chain, Some(&a.signed.digest())).unwrap();
        assert_eq!(latest.live(Role::Recovery).count(), 1);
        assert_ne!(latest.live(Role::Recovery).next().unwrap().id, a.roster.live(Role::Recovery).next().unwrap().id);
        // The account keys rotated, the backup moved to the new kit and only it opens it.
        assert_ne!(kr.akk_pk.as_bytes(), a.keyring.akk_pk.as_bytes());
        assert_eq!(backup_id_from_kit(&new_kit).unwrap(), kr.backup_id);
        assert_ne!(kr.backup_id, a.backup_id);
        let backup = seal_backup(&kr, &r2).unwrap();
        assert!(open_backup(&new_kit, &backup).is_ok());
        assert!(open_backup(&a.recovery_kit, &backup).is_err());
        // The old kit can no longer sign anything, nor replace again.
        let old = recovery_keys(&decode_kit(&a.recovery_kit).unwrap()).unwrap();
        let fresh = Identity::generate().unwrap();
        let e = entry_for(&kr, Role::Client, fresh.id, fresh.sig_pk(), fresh.kem_pk_bytes(), "intruder").unwrap();
        assert!(next_roster(old.id, &old.sig, &s2, &r2, |r| r.entries.push(e)).is_err());
        assert!(replace_recovery(&a.recovery_kit, &kr, &s2, &r2).is_err());
        // The new kit replaces it in turn.
        assert!(replace_recovery(&new_kit, &kr, &s2, &r2).is_ok());
    }

    #[test]
    fn an_admin_browser_cannot_swap_in_a_recovery_key() {
        let a = create_account("first").unwrap();
        let mine = recovery_keys(&Zeroizing::new(rng::random_array::<32>().unwrap())).unwrap();
        let mut planted = entry_for(&a.keyring, Role::Recovery, mine.id, mine.sig.verifying_key().as_bytes().to_vec(), mine.kem_pk.as_bytes().to_vec(), "Recovery key").unwrap();
        planted.admin = false;
        let old = a.roster.live(Role::Recovery).next().unwrap().id;
        // Retiring the old one and adding its own, signed by the admin: refused.
        let swap = next_roster(a.identity.id, &a.identity.sig, &a.signed, &a.roster, |r| {
            r.entries.iter_mut().find(|e| e.id == old).unwrap().revoked = true;
            r.entries.push(planted.clone());
        });
        assert!(swap.is_err());
        // Adding a second one beside it: refused.
        assert!(next_roster(a.identity.id, &a.identity.sig, &a.signed, &a.roster, |r| r.entries.push(planted)).is_err());
    }
}
