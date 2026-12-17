//! Task grants (ADR 0005): a person's browser signs which devices an
//! orchestrator host may use for a task, and until when. Each target device
//! checks the grant itself instead of trusting the host.

use volery_crypto::sig;
use volery_protocol::{
    Id,
    payload::{TaskGrant, TaskGrantBody},
    roster::{Role, Roster},
};

use crate::{Error, Result, keys::Identity};

const PURPOSE: &str = "task-grant";

/// Signs a grant with this client's identity.
pub fn sign(me: &Identity, body: &TaskGrantBody) -> Result<TaskGrant> {
    let json = serde_json::to_string(body).map_err(|e| Error::Invalid(e.to_string()))?;
    let s = me.sig.sign(PURPOSE, json.as_bytes())?;
    Ok(TaskGrant { signer: crate::id_hex(&me.id), body: json, sig: hex::encode(s.as_bytes()) })
}

/// Checks that `grant` lets `host` start a session on `device` for `task_id`
/// at time `now` (Unix seconds). Returns the grant body.
pub fn verify(grant: &TaskGrant, roster: &Roster, task_id: &str, host: &Id, device: &Id, now: u64) -> Result<TaskGrantBody> {
    let signer = crate::id_from_hex(&grant.signer)?;
    let entry = roster.entry(&signer).ok_or_else(|| Error::Invalid("task grant signed by an unknown or removed browser".into()))?;
    if entry.role != Role::Client {
        return Err(Error::Invalid("task grants must be signed by a person's browser".into()));
    }
    let vk = sig::VerifyingKey::from_bytes(&entry.sig_pk)?;
    let s = sig::Signature::from_bytes(&hex::decode(&grant.sig).map_err(|_| Error::Invalid("bad grant signature".into()))?)?;
    vk.verify(PURPOSE, grant.body.as_bytes(), &s)?;
    let body: TaskGrantBody = serde_json::from_str(&grant.body).map_err(|e| Error::Invalid(format!("bad grant: {e}")))?;
    if body.task_id != task_id {
        return Err(Error::Invalid("grant is for a different task".into()));
    }
    if body.host != crate::id_hex(host) {
        return Err(Error::Invalid("grant names a different orchestrator host".into()));
    }
    if !body.devices.iter().any(|d| d == &crate::id_hex(device)) {
        return Err(Error::Invalid("this device isn't part of the task".into()));
    }
    if now >= body.expires_at {
        return Err(Error::Invalid("the task's time limit has passed".into()));
    }
    Ok(body)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::account::{create_account, entry_for, next_roster};

    #[test]
    fn grants_bind_task_host_devices_and_time() {
        let a = create_account("browser").unwrap();
        let host = Identity::generate().unwrap();
        let dev = Identity::generate().unwrap();
        let other = Identity::generate().unwrap();
        let (r, _) = next_roster(a.identity.id, &a.identity.sig, &a.signed, &a.roster, |r| {
            for (i, n) in [(&host, "host"), (&dev, "dev"), (&other, "other")] {
                r.entries.push(entry_for(&a.keyring, Role::Device, i.id, i.sig_pk(), i.kem_pk_bytes(), n).unwrap());
            }
        })
        .unwrap();
        let body = TaskGrantBody { task_id: "t".into(), host: crate::id_hex(&host.id), devices: vec![crate::id_hex(&dev.id)], expires_at: 1000, read_only: None };
        let g = sign(&a.identity, &body).unwrap();
        assert_eq!(verify(&g, &r, "t", &host.id, &dev.id, 999).unwrap(), body);
        assert!(verify(&g, &r, "t", &host.id, &other.id, 999).is_err(), "device not in grant");
        assert!(verify(&g, &r, "t", &other.id, &dev.id, 999).is_err(), "different host");
        assert!(verify(&g, &r, "u", &host.id, &dev.id, 999).is_err(), "different task");
        assert!(verify(&g, &r, "t", &host.id, &dev.id, 1000).is_err(), "expired");
        // A device (e.g. the host itself) can't sign grants.
        let forged = sign(&host, &body).unwrap();
        assert!(verify(&forged, &r, "t", &host.id, &dev.id, 999).is_err());
        // Tampering with the body breaks the signature.
        let mut t = g.clone();
        t.body = t.body.replace("1000", "9999");
        assert!(verify(&t, &r, "t", &host.id, &dev.id, 999).is_err());
    }
}
