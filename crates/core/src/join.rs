//! Device enrolment (DESIGN.md §6.5, ADR 0003).
//!
//! The browser builds a **join code**: server URL + one-time token + pairing
//! secret + account fingerprint, base64url-encoded so the install command stays one
//! short line: `voleryd join <code>`. The pairing secret never reaches the server.

use serde::{Deserialize, Serialize};
use volery_crypto::{aead, kdf, pairing, rng};
use zeroize::Zeroizing;

use crate::{Error, Result, cbor, keys::Identity, uncbor};

/// Contents of a join code.
#[derive(Clone, Serialize, Deserialize)]
pub struct JoinCode {
    /// Server base URL, e.g. `https://volery.example.com`.
    pub server: String,
    /// One-time enrolment token.
    pub token: String,
    /// Pairing secret.
    #[serde(with = "serde_bytes")]
    pub secret: Vec<u8>,
    /// Account fingerprint (digest of the genesis roster) the device must pin.
    #[serde(with = "serde_bytes")]
    pub account_fpr: Vec<u8>,
    /// Release signing public key the device pins for verifying updates.
    #[serde(default, skip_serializing_if = "Option::is_none", with = "opt_bytes")]
    pub release_key: Option<Vec<u8>>,
}

mod opt_bytes {
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(v: &Option<Vec<u8>>, s: S) -> Result<S::Ok, S::Error> {
        match v {
            Some(b) => serde_bytes::serialize(b, s),
            None => s.serialize_none(),
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Vec<u8>>, D::Error> {
        Ok(Option::<serde_bytes::ByteBuf>::deserialize(d)?.map(|b| b.into_vec()))
    }
}

impl JoinCode {
    /// New code with a fresh pairing secret.
    pub fn new(server: &str, token: &str, account_fpr: [u8; 32]) -> Result<Self> {
        Ok(Self { server: server.trim_end_matches('/').to_owned(), token: token.to_owned(), secret: rng::random_array::<32>()?.to_vec(), account_fpr: account_fpr.to_vec(), release_key: None })
    }

    /// Text form: `v1.` + base64url(CBOR).
    pub fn encode(&self) -> String {
        use base64::Engine;
        format!("v1.{}", base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(cbor(self)))
    }

    /// Parses [`encode`](Self::encode) output.
    pub fn decode(s: &str) -> Result<Self> {
        use base64::Engine;
        let body = s.trim().strip_prefix("v1.").ok_or_else(|| Error::Invalid("unknown join code version".into()))?;
        let b = base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(body).map_err(|_| Error::Invalid("bad join code".into()))?;
        let c: JoinCode = uncbor(&b)?;
        if c.secret.len() != 32 || c.account_fpr.len() != 32 {
            return Err(Error::Invalid("bad join code".into()));
        }
        Ok(c)
    }

    fn secret(&self) -> Zeroizing<[u8; 32]> {
        Zeroizing::new(self.secret.as_slice().try_into().expect("checked in decode/new"))
    }

    /// Account fingerprint as an array.
    pub fn account_fpr(&self) -> [u8; 32] {
        self.account_fpr.as_slice().try_into().expect("checked in decode/new")
    }

    fn info_key(&self) -> Result<aead::Key> {
        Ok(aead::Key::from_bytes(kdf::derive::<32>(self.secret().as_ref(), None, "enrol-info", self.token.as_bytes())?))
    }
}

/// Hostname/OS a device reveals to the approving client (sealed from the server).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceHello {
    /// Hostname.
    pub hostname: String,
    /// OS description.
    pub os: String,
}

/// What the daemon sends in `Request::Enrol`.
pub struct EnrolRequest {
    /// Pairing MAC.
    pub mac: Vec<u8>,
    /// Sealed [`DeviceHello`].
    pub info_ct: Vec<u8>,
}

/// Daemon side: build the enrolment proof.
pub fn enrol_request(code: &JoinCode, device: &Identity, hello: &DeviceHello) -> Result<EnrolRequest> {
    let mac = pairing::enrolment_mac(&code.secret(), &enrol_bound(code, &device.id), &device.sig_pk(), &device.kem_pk_bytes())?.to_vec();
    let info_ct = aead::seal(&code.info_key()?, &device.id, &cbor(hello))?;
    Ok(EnrolRequest { mac, info_ct })
}

fn enrol_bound(code: &JoinCode, endpoint: &[u8; 16]) -> Vec<u8> {
    volery_crypto::encoding::lp_concat(&[code.token.as_bytes(), endpoint])
}

/// Client side: verify a pending enrolment and reveal the device's hostname/OS.
pub fn verify_enrolment(code: &JoinCode, endpoint: &[u8; 16], sig_pk: &[u8], kem_pk: &[u8], mac: &[u8], info_ct: &[u8]) -> Result<DeviceHello> {
    pairing::verify_enrolment_mac(&code.secret(), &enrol_bound(code, endpoint), sig_pk, kem_pk, mac)?;
    let plain = aead::open(&code.info_key()?, endpoint, info_ct)?;
    uncbor(&plain)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn join_flow() {
        let code = JoinCode::new("https://v.example/", "tok123", [9; 32]).unwrap();
        let parsed = JoinCode::decode(&code.encode()).unwrap();
        assert_eq!(parsed.server, "https://v.example");
        let dev = Identity::generate().unwrap();
        let hello = DeviceHello { hostname: "tank".into(), os: "Debian 13".into() };
        let req = enrol_request(&parsed, &dev, &hello).unwrap();
        assert_eq!(verify_enrolment(&code, &dev.id, &dev.sig_pk(), &dev.kem_pk_bytes(), &req.mac, &req.info_ct).unwrap(), hello);

        // A server substituting its own keys fails the MAC.
        let evil = Identity::generate().unwrap();
        assert!(verify_enrolment(&code, &dev.id, &evil.sig_pk(), &dev.kem_pk_bytes(), &req.mac, &req.info_ct).is_err());
        // Wrong secret (different code) fails.
        let other = JoinCode::new("https://v.example", "tok123", [9; 32]).unwrap();
        assert!(verify_enrolment(&other, &dev.id, &dev.sig_pk(), &dev.kem_pk_bytes(), &req.mac, &req.info_ct).is_err());
    }

    #[test]
    fn release_key_round_trips_and_is_optional() {
        let mut c = JoinCode::new("https://v.example", "tok", [7; 32]).unwrap();
        let plain = c.encode();
        assert_eq!(JoinCode::decode(&plain).unwrap().release_key, None);
        c.release_key = Some(vec![9; 40]);
        let with = c.encode();
        assert!(with.len() > plain.len());
        assert_eq!(JoinCode::decode(&with).unwrap().release_key, Some(vec![9; 40]));
    }
}
