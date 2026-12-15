//! Round-trip, tamper and negative tests (DESIGN.md §6.7).

use volery_crypto::{Error, aead, fingerprint, pairing, rng, sig, wrap, xwing};

/// Flips one bit at each of a spread of positions and asserts `check` rejects it.
fn assert_every_flip_rejected(data: &[u8], check: impl Fn(&[u8]) -> bool) {
    let positions: Vec<usize> = (0..data.len()).step_by((data.len() / 64).max(1)).chain([data.len() - 1]).collect();
    for p in positions {
        let mut t = data.to_vec();
        t[p] ^= 0x01;
        assert!(!check(&t), "tampered byte {p} of {} was accepted", data.len());
    }
}

#[test]
fn aead_round_trip_and_tamper() {
    let k = rng::random_key().unwrap();
    let sealed = aead::seal(&k, b"aad", b"hello fleet").unwrap();
    assert_eq!(sealed.len(), b"hello fleet".len() + aead::OVERHEAD);
    assert_eq!(aead::open(&k, b"aad", &sealed).unwrap(), b"hello fleet");
    assert_eq!(aead::open(&k, b"other", &sealed), Err(Error::Unauthenticated));
    assert!(aead::open(&rng::random_key().unwrap(), b"aad", &sealed).is_err());
    assert_every_flip_rejected(&sealed, |t| aead::open(&k, b"aad", t).is_ok());
    // Nonces are random: same input seals differently.
    assert_ne!(sealed, aead::seal(&k, b"aad", b"hello fleet").unwrap());
}

#[test]
fn xwing_round_trip_and_wrong_key() {
    let (sk, pk) = xwing::SecretKey::generate().unwrap();
    let (ss, ct) = pk.encapsulate().unwrap();
    assert_eq!(sk.decapsulate(&ct).as_bytes(), ss.as_bytes());
    let (sk2, _) = xwing::SecretKey::generate().unwrap();
    assert_ne!(sk2.decapsulate(&ct).as_bytes(), ss.as_bytes());
    assert_eq!(xwing::PublicKey::from_bytes(&[0u8; 10]).unwrap_err(), Error::Malformed);
}

#[test]
fn wrap_round_trip_and_binding() {
    let (sk, pk) = xwing::SecretKey::generate().unwrap();
    let key = rng::random_key().unwrap();
    let ctx = b"session:0011/epoch:0";
    let w = wrap::wrap_key(&pk, ctx, &key).unwrap();
    assert_eq!(wrap::unwrap_key(&sk, ctx, &w).unwrap().as_bytes(), key.as_bytes());

    // Wrong context, wrong recipient, tampering, wrong suite.
    assert!(wrap::unwrap_key(&sk, b"session:0011/epoch:1", &w).is_err());
    let (sk2, _) = xwing::SecretKey::generate().unwrap();
    assert!(wrap::unwrap_key(&sk2, ctx, &w).is_err());
    assert_every_flip_rejected(&w, |t| wrap::unwrap_key(&sk, ctx, t).is_ok());
    let mut bad = w.clone();
    bad[0] = 0x02;
    assert_eq!(wrap::unwrap(&sk, ctx, &bad).unwrap_err(), Error::Malformed);
}

#[test]
fn composite_signature_round_trip() {
    let sk = sig::SigningKey::generate().unwrap();
    let vk = sk.verifying_key().clone();
    let s = sk.sign("envelope", b"payload").unwrap();
    assert_eq!(s.as_bytes().len(), sig::SIGNATURE_LEN);
    vk.verify("envelope", b"payload", &s).unwrap();

    // Purpose separation, message binding, wrong key.
    assert!(vk.verify("roster", b"payload", &s).is_err());
    assert!(vk.verify("envelope", b"payloaD", &s).is_err());
    let other = sig::SigningKey::generate().unwrap();
    assert!(other.verifying_key().verify("envelope", b"payload", &s).is_err());

    // Keys round-trip through bytes and seeds.
    let vk2 = sig::VerifyingKey::from_bytes(vk.as_bytes()).unwrap();
    vk2.verify("envelope", b"payload", &s).unwrap();
    let sk2 = sig::SigningKey::from_seed(sk.seed());
    assert_eq!(sk2.verifying_key(), &vk);
}

#[test]
fn composite_signature_requires_both_components() {
    let sk = sig::SigningKey::generate().unwrap();
    let vk = sk.verifying_key().clone();
    let s = sk.sign("envelope", b"payload").unwrap();
    // Any flip in the Ed25519 half *or* the ML-DSA half must be rejected.
    assert_every_flip_rejected(s.as_bytes(), |t| {
        vk.verify("envelope", b"payload", &sig::Signature::from_bytes(t).unwrap()).is_ok()
    });
    // Splicing a valid Ed25519 half onto another message's ML-DSA half fails.
    let s2 = sk.sign("envelope", b"other").unwrap();
    let mut spliced = s.as_bytes().to_vec();
    spliced[64..].copy_from_slice(&s2.as_bytes()[64..]);
    assert!(vk.verify("envelope", b"payload", &sig::Signature::from_bytes(&spliced).unwrap()).is_err());
}

#[test]
fn signing_is_hedged_but_deterministic_with_fixed_rnd() {
    let sk = sig::SigningKey::from_seed(&[7u8; 64]);
    let a = sk.sign_with_rnd("x", b"m", &[1u8; 32]).unwrap();
    let b = sk.sign_with_rnd("x", b"m", &[1u8; 32]).unwrap();
    assert_eq!(a, b);
    assert_ne!(sk.sign("x", b"m").unwrap(), sk.sign("x", b"m").unwrap());
}

#[test]
fn pairing_mac() {
    let ps = pairing::generate_secret().unwrap();
    let mac = pairing::enrolment_mac(&ps, b"tok", b"sigpk", b"kempk").unwrap();
    pairing::verify_enrolment_mac(&ps, b"tok", b"sigpk", b"kempk", &mac).unwrap();
    assert!(pairing::verify_enrolment_mac(&ps, b"tok", b"sigpk", b"KEMPK", &mac).is_err());
    assert!(pairing::verify_enrolment_mac(&ps, b"tok", b"sigpk", b"kempk", &mac[..10]).is_err());
    // Length prefixing: moving bytes between fields changes the MAC.
    let shifted = pairing::enrolment_mac(&ps, b"toks", b"igpk", b"kempk").unwrap();
    assert_ne!(mac, shifted);
    let ps2 = pairing::generate_secret().unwrap();
    assert!(pairing::verify_enrolment_mac(&ps2, b"tok", b"sigpk", b"kempk", &mac).is_err());
}

#[test]
fn fingerprints() {
    let f1 = fingerprint::fingerprint("sig", b"key-a");
    assert_ne!(f1, fingerprint::fingerprint("xwing", b"key-a"));
    assert_ne!(f1, fingerprint::fingerprint("sig", b"key-b"));
    let code = fingerprint::display_code(&f1);
    assert_eq!(code.len(), 19);
    assert_eq!(code.matches('-').count(), 3);
    assert!(code.chars().all(|c| c == '-' || "0123456789ABCDEFGHJKMNPQRSTVWXYZ".contains(c)));
}
