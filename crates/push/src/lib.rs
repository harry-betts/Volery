//! Web Push for Volery (DESIGN.md §5.7).
//!
//! * Devices encrypt notifications end to end to a browser's push subscription
//!   (RFC 8291, `aes128gcm` content coding, RFC 8188): the server and the push
//!   service only ever see ciphertext.
//! * The server signs each request with its VAPID key (RFC 8292) and relays it.
//!
//! Web Push itself is defined over P-256, so this is classical cryptography: it
//! protects only the short notification text ("NAS needs approval: …"), and
//! everything sensitive stays in the post-quantum channel.

#![forbid(unsafe_code)]

use aws_lc_rs::{
    aead::{AES_128_GCM, Aad, LessSafeKey, Nonce, UnboundKey},
    agreement::{self, ECDH_P256, PrivateKey, UnparsedPublicKey},
    encoding::AsBigEndian,
    hmac,
    rand::{SecureRandom, SystemRandom},
    signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair, KeyPair},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};

/// Errors.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("invalid {0}")]
    Invalid(&'static str),
    #[error("crypto failure")]
    Crypto,
}

type Result<T> = core::result::Result<T, Error>;

/// Record size we declare (one record holds the whole message).
const RS: u32 = 4096;
/// Largest plaintext we encrypt (push services accept ~4 KB bodies).
pub const MAX_PLAINTEXT: usize = 3000;

fn hmac256(key: &[u8], parts: &[&[u8]]) -> [u8; 32] {
    let k = hmac::Key::new(hmac::HMAC_SHA256, key);
    let mut ctx = hmac::Context::with_key(&k);
    for p in parts {
        ctx.update(p);
    }
    ctx.sign().as_ref().try_into().expect("32 bytes")
}

/// A browser's push subscription, as `PushSubscription.toJSON()` gives it.
#[derive(Clone, Debug)]
pub struct Subscription {
    pub endpoint: String,
    /// `keys.p256dh`: uncompressed P-256 point (65 bytes), base64url.
    pub p256dh: String,
    /// `keys.auth`: 16-byte secret, base64url.
    pub auth: String,
}

/// Encrypts `plaintext` for `sub` (RFC 8291). Returns the request body.
pub fn encrypt(sub: &Subscription, plaintext: &[u8]) -> Result<Vec<u8>> {
    let rng = SystemRandom::new();
    let mut salt = [0u8; 16];
    rng.fill(&mut salt).map_err(|_| Error::Crypto)?;
    let mut key = [0u8; 32];
    rng.fill(&mut key).map_err(|_| Error::Crypto)?;
    // A fresh sender key per message (random P-256 scalar; rejected values are retried).
    let as_key = loop {
        if let Ok(k) = PrivateKey::from_private_key(&ECDH_P256, &key) {
            break k;
        }
        rng.fill(&mut key).map_err(|_| Error::Crypto)?;
    };
    encrypt_with(sub, plaintext, &as_key, &salt)
}

fn encrypt_with(sub: &Subscription, plaintext: &[u8], as_key: &PrivateKey, salt: &[u8; 16]) -> Result<Vec<u8>> {
    if plaintext.len() > MAX_PLAINTEXT {
        return Err(Error::Invalid("message (too long)"));
    }
    let ua_public = B64.decode(sub.p256dh.trim_end_matches('=')).map_err(|_| Error::Invalid("p256dh"))?;
    let auth = B64.decode(sub.auth.trim_end_matches('=')).map_err(|_| Error::Invalid("auth secret"))?;
    if ua_public.len() != 65 || auth.len() != 16 {
        return Err(Error::Invalid("subscription keys"));
    }
    let as_public = as_key.compute_public_key().map_err(|_| Error::Crypto)?;
    let as_public = as_public.as_ref().to_vec();
    let ecdh = agreement::agree(as_key, UnparsedPublicKey::new(&ECDH_P256, &ua_public), Error::Invalid("p256dh"), |s| Ok(s.to_vec()))?;
    // RFC 8291 §3.4
    let prk_key = hmac256(&auth, &[&ecdh]);
    let ikm = hmac256(&prk_key, &[b"WebPush: info\0", &ua_public, &as_public, &[1]]);
    let prk = hmac256(salt, &[&ikm]);
    let cek = &hmac256(&prk, &[b"Content-Encoding: aes128gcm\0", &[1]])[..16];
    let nonce: [u8; 12] = hmac256(&prk, &[b"Content-Encoding: nonce\0", &[1]])[..12].try_into().expect("12");
    // Single record: plaintext, then the last-record delimiter, no padding.
    let mut data = plaintext.to_vec();
    data.push(2);
    let k = LessSafeKey::new(UnboundKey::new(&AES_128_GCM, cek).map_err(|_| Error::Crypto)?);
    k.seal_in_place_append_tag(Nonce::assume_unique_for_key(nonce), Aad::empty(), &mut data).map_err(|_| Error::Crypto)?;
    let mut out = Vec::with_capacity(86 + data.len());
    out.extend_from_slice(salt);
    out.extend_from_slice(&RS.to_be_bytes());
    out.push(as_public.len() as u8);
    out.extend_from_slice(&as_public);
    out.extend_from_slice(&data);
    Ok(out)
}

/// Decrypts a body made by [`encrypt`] (the browser side; used in tests).
pub fn decrypt(ua_private: &[u8], auth: &[u8], body: &[u8]) -> Result<Vec<u8>> {
    if body.len() < 21 + 65 + 17 {
        return Err(Error::Invalid("body"));
    }
    let salt = &body[..16];
    let idlen = body[20] as usize;
    let as_public = &body[21..21 + idlen];
    let ct = &body[21 + idlen..];
    let ua = PrivateKey::from_private_key(&ECDH_P256, ua_private).map_err(|_| Error::Invalid("private key"))?;
    let ua_public = ua.compute_public_key().map_err(|_| Error::Crypto)?.as_ref().to_vec();
    let ecdh = agreement::agree(&ua, UnparsedPublicKey::new(&ECDH_P256, as_public), Error::Crypto, |s| Ok(s.to_vec()))?;
    let prk_key = hmac256(auth, &[&ecdh]);
    let ikm = hmac256(&prk_key, &[b"WebPush: info\0", &ua_public, as_public, &[1]]);
    let prk = hmac256(salt, &[&ikm]);
    let cek = &hmac256(&prk, &[b"Content-Encoding: aes128gcm\0", &[1]])[..16];
    let nonce: [u8; 12] = hmac256(&prk, &[b"Content-Encoding: nonce\0", &[1]])[..12].try_into().expect("12");
    let k = LessSafeKey::new(UnboundKey::new(&AES_128_GCM, cek).map_err(|_| Error::Crypto)?);
    let mut data = ct.to_vec();
    let plain = k.open_in_place(Nonce::assume_unique_for_key(nonce), Aad::empty(), &mut data).map_err(|_| Error::Crypto)?;
    let end = plain.iter().rposition(|b| *b != 0).ok_or(Error::Invalid("padding"))?;
    if plain[end] != 2 {
        return Err(Error::Invalid("record delimiter"));
    }
    Ok(plain[..end].to_vec())
}

/// The server's VAPID signing key (RFC 8292).
pub struct Vapid {
    key: EcdsaKeyPair,
}

impl Vapid {
    /// A new key, as PKCS#8 bytes for storage.
    pub fn generate() -> Result<Vec<u8>> {
        let doc = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &SystemRandom::new()).map_err(|_| Error::Crypto)?;
        Ok(doc.as_ref().to_vec())
    }

    pub fn from_pkcs8(pkcs8: &[u8]) -> Result<Self> {
        Ok(Self { key: EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, pkcs8).map_err(|_| Error::Invalid("VAPID key"))? })
    }

    /// Public key for `PushManager.subscribe({ applicationServerKey })`, base64url.
    pub fn public_key(&self) -> String {
        B64.encode(self.key.public_key().as_ref())
    }

    /// `Authorization` header value for a push to `endpoint`, valid until `exp` (Unix seconds).
    pub fn authorization(&self, endpoint: &str, contact: &str, exp: u64) -> Result<String> {
        let aud = origin(endpoint).ok_or(Error::Invalid("push endpoint"))?;
        let header = B64.encode(br#"{"typ":"JWT","alg":"ES256"}"#);
        let claims = B64.encode(serde_json::json!({ "aud": aud, "exp": exp, "sub": contact }).to_string());
        let input = format!("{header}.{claims}");
        let sig = self.key.sign(&SystemRandom::new(), input.as_bytes()).map_err(|_| Error::Crypto)?;
        Ok(format!("vapid t={input}.{}, k={}", B64.encode(sig.as_ref()), self.public_key()))
    }
}

/// `scheme://host[:port]` of an `https://` (or, for local tests, `http://`) URL.
pub fn origin(url: &str) -> Option<String> {
    let (scheme, rest) = url.split_once("://")?;
    if scheme != "https" && scheme != "http" {
        return None;
    }
    let host = rest.split('/').next()?;
    (!host.is_empty()).then(|| format!("{scheme}://{host}"))
}

/// A subscription's browser-side keys, for tests: (private key, p256dh, auth).
pub fn test_subscription_keys() -> Result<(Vec<u8>, String, String)> {
    let rng = SystemRandom::new();
    let mut k = [0u8; 32];
    let key = loop {
        rng.fill(&mut k).map_err(|_| Error::Crypto)?;
        if let Ok(key) = PrivateKey::from_private_key(&ECDH_P256, &k) {
            break key;
        }
    };
    let mut auth = [0u8; 16];
    rng.fill(&mut auth).map_err(|_| Error::Crypto)?;
    let public = key.compute_public_key().map_err(|_| Error::Crypto)?;
    let private: aws_lc_rs::encoding::EcPrivateKeyBin = key.as_be_bytes().map_err(|_| Error::Crypto)?;
    Ok((private.as_ref().to_vec(), B64.encode(public.as_ref()), B64.encode(auth)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn b(s: &str) -> Vec<u8> {
        B64.decode(s).unwrap()
    }

    /// RFC 8291 Appendix A.
    #[test]
    fn rfc8291_vector() {
        let as_key = PrivateKey::from_private_key(&ECDH_P256, &b("yfWPiYE-n46HLnH0KqZOF1fJJU3MYrct3AELtAQ-oRw")).unwrap();
        let sub = Subscription {
            endpoint: "https://push.example.net/push/JzLQ3raZJfFBR0aqvOMsLrt54w4rJUsV".into(),
            p256dh: "BCVxsr7N_eNgVRqvHtD0zTZsEc6-VV-JvLexhqUzORcxaOzi6-AYWXvTBHm4bjyPjs7Vd8pZGH6SRpkNtoIAiw4".into(),
            auth: "BTBZMqHH6r4Tts7J_aSIgg".into(),
        };
        let salt: [u8; 16] = b("DGv6ra1nlYgDCS1FRnbzlw").try_into().unwrap();
        let body = encrypt_with(&sub, b"When I grow up, I want to be a watermelon", &as_key, &salt).unwrap();
        assert_eq!(
            B64.encode(&body),
            "DGv6ra1nlYgDCS1FRnbzlwAAEABBBP4z9KsN6nGRTbVYI_c7VJSPQTBtkgcy27mlmlMoZIIgDll6e3vCYLocInmYWAmS6TlzAC8wEqKK6PBru3jl7A_yl95bQpu6cVPTpK4Mqgkf1CXztLVBSt2Ks3oZwbuwXPXLWyouBWLVWGNWQexSgSxsj_Qulcy4a-fN"
        );
        let plain = decrypt(&b("q1dXpw3UpT5VOmu_cf_v6ih07Aems3njxI-JWgLcM94"), &b("BTBZMqHH6r4Tts7J_aSIgg"), &body).unwrap();
        assert_eq!(plain, b"When I grow up, I want to be a watermelon");
    }

    #[test]
    fn round_trip_and_vapid() {
        let (private, p256dh, auth) = test_subscription_keys().unwrap();
        let sub = Subscription { endpoint: "https://fcm.googleapis.com/fcm/send/abc".into(), p256dh, auth: auth.clone() };
        let body = encrypt(&sub, b"NAS needs approval").unwrap();
        assert_eq!(decrypt(&private, &b(&auth), &body).unwrap(), b"NAS needs approval");

        let v = Vapid::from_pkcs8(&Vapid::generate().unwrap()).unwrap();
        let h = v.authorization(&sub.endpoint, "mailto:ops@example.com", 1_900_000_000).unwrap();
        let jwt = h.strip_prefix("vapid t=").unwrap().split(", k=").next().unwrap();
        let mut parts = jwt.split('.');
        let (hd, cl, sig) = (parts.next().unwrap(), parts.next().unwrap(), parts.next().unwrap());
        let claims: serde_json::Value = serde_json::from_slice(&b(cl)).unwrap();
        assert_eq!(claims["aud"], "https://fcm.googleapis.com");
        let pk = aws_lc_rs::signature::UnparsedPublicKey::new(&aws_lc_rs::signature::ECDSA_P256_SHA256_FIXED, b(&v.public_key()));
        pk.verify(format!("{hd}.{cl}").as_bytes(), &b(sig)).unwrap();
        assert_eq!(origin("ftp://x.example/a"), None);
    }
}
