//! Known-answer tests against published vectors (DESIGN.md §6.7).
//!
//! * X-Wing: draft-connolly-cfrg-xwing-kem-11, Appendix C.
//! * ML-DSA-65: NIST ACVP-Server FIPS 204 keyGen + sigGen (external, pure).
//! * Ed25519: RFC 8032 §7.1 tests 1–2.

use volery_crypto::xwing;
use serde::Deserialize;

fn h(s: &str) -> Vec<u8> {
    hex::decode(s).expect("valid hex in vector file")
}
fn arr<const N: usize>(s: &str) -> [u8; N] {
    h(s).try_into().expect("vector field has expected length")
}

#[derive(Deserialize)]
struct XwingFile {
    vectors: Vec<XwingVec>,
}
#[derive(Deserialize)]
struct XwingVec {
    seed: String,
    pk: String,
    eseed: String,
    ct: String,
    ss: String,
}

#[test]
fn xwing_draft11_vectors() {
    let f: XwingFile = serde_json::from_str(include_str!("vectors/xwing.json")).unwrap();
    assert!(f.vectors.len() >= 3, "expected the draft's vectors");
    for (i, v) in f.vectors.iter().enumerate() {
        let (sk, pk) = xwing::SecretKey::from_seed(arr(&v.seed));
        assert_eq!(pk.as_bytes().as_slice(), h(&v.pk), "vector {i}: public key");
        // Public key also parses + passes the FIPS 203 §7.2 check.
        assert_eq!(xwing::PublicKey::from_bytes(&h(&v.pk)).unwrap(), pk);

        let (ss, ct) = pk.encapsulate_derand(&arr(&v.eseed)).unwrap();
        assert_eq!(ct.as_bytes().as_slice(), h(&v.ct), "vector {i}: ciphertext");
        assert_eq!(ss.as_bytes().as_slice(), h(&v.ss), "vector {i}: shared secret (encaps)");

        let ss2 = sk.decapsulate(&xwing::Ciphertext::from_bytes(&h(&v.ct)).unwrap());
        assert_eq!(ss2.as_bytes().as_slice(), h(&v.ss), "vector {i}: shared secret (decaps)");
    }
}

#[derive(Deserialize)]
struct MldsaFile {
    keygen: Vec<MldsaKeygen>,
    siggen: Vec<MldsaSiggen>,
}
#[derive(Deserialize)]
struct MldsaKeygen {
    #[serde(rename = "tcId")]
    tc_id: u32,
    seed: String,
    pk: String,
    sk: String,
}
#[derive(Deserialize)]
struct MldsaSiggen {
    #[serde(rename = "tcId")]
    tc_id: u32,
    rnd: String,
    message: String,
    context: String,
    pk: String,
    sk: String,
    signature: String,
}

#[test]
fn mldsa65_acvp_keygen() {
    use libcrux_ml_dsa::ml_dsa_65;
    let f: MldsaFile = serde_json::from_str(include_str!("vectors/mldsa65.json")).unwrap();
    assert!(!f.keygen.is_empty());
    for v in &f.keygen {
        let kp = ml_dsa_65::generate_key_pair(arr(&v.seed));
        assert_eq!(kp.verification_key.as_slice().to_vec(), h(&v.pk), "tcId {}: pk", v.tc_id);
        assert_eq!(kp.signing_key.as_slice().to_vec(), h(&v.sk), "tcId {}: sk", v.tc_id);
    }
}

#[test]
fn mldsa65_acvp_siggen_and_verify() {
    use libcrux_ml_dsa::ml_dsa_65::{self, MLDSA65Signature, MLDSA65SigningKey, MLDSA65VerificationKey};
    let f: MldsaFile = serde_json::from_str(include_str!("vectors/mldsa65.json")).unwrap();
    assert!(f.siggen.len() >= 8);
    for v in &f.siggen {
        let sk = MLDSA65SigningKey::new(arr(&v.sk));
        let sig = ml_dsa_65::sign(&sk, &h(&v.message), &h(&v.context), arr(&v.rnd)).unwrap();
        assert_eq!(sig.as_slice().to_vec(), h(&v.signature), "tcId {}: signature", v.tc_id);

        let vk = MLDSA65VerificationKey::new(arr(&v.pk));
        let expected = MLDSA65Signature::new(arr(&v.signature));
        ml_dsa_65::verify(&vk, &h(&v.message), &h(&v.context), &expected)
            .unwrap_or_else(|_| panic!("tcId {}: verify", v.tc_id));
        // Wrong context must fail.
        let mut ctx = h(&v.context);
        ctx.push(0);
        assert!(ml_dsa_65::verify(&vk, &h(&v.message), &ctx, &expected).is_err());
    }
}

#[test]
fn ed25519_rfc8032_vectors() {
    use ed25519_dalek::{Signer, SigningKey};
    let cases = [
        (
            "9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60",
            "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a",
            "",
            "e5564300c360ac729086e2cc806e828a84877f1eb8e5d974d873e065224901555fb8821590a33bacc61e39701cf9b46bd25bf5f0595bbe24655141438e7a100b",
        ),
        (
            "4ccd089b28ff96da9db6c346ec114e0f5b8a319f35aba624da8cf6ed4fb8a6fb",
            "3d4017c3e843895a92b70aa74d1b7ebc9c982ccf2ec4968cc0cd55f12af4660c",
            "72",
            "92a009a9f0d4cab8720e820b5f642540a2b27b5416503f8fb3762223ebdb69da085ac1e43e15996e458f3613d0f11d8c387b2eaeb4302aeeb00d291612bb0c00",
        ),
    ];
    for (sk, pk, msg, sig) in cases {
        let key = SigningKey::from_bytes(&arr(sk));
        assert_eq!(key.verifying_key().as_bytes().as_slice(), h(pk));
        assert_eq!(key.sign(&h(msg)).to_bytes().as_slice(), h(sig));
    }
}
