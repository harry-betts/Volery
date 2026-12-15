//! Known-answer tests run *inside WebAssembly* (DESIGN.md §6.7 cross-runtime test).
//! Only compiled with `--features kat`; see `scripts/wasm-kat.sh`.

use serde_json::Value;
use volery_crypto::xwing;
use wasm_bindgen::prelude::*;

fn h(v: &Value) -> Vec<u8> {
    hex::decode(v.as_str().expect("hex string")).expect("valid hex")
}
fn a<const N: usize>(v: &Value) -> [u8; N] {
    h(v).try_into().expect("length")
}

#[wasm_bindgen(js_name = runKats)]
pub fn run_kats() -> Result<String, JsError> {
    let x: Value = serde_json::from_str(include_str!("../../crypto/tests/vectors/xwing.json"))?;
    let mut n_x = 0;
    for v in x["vectors"].as_array().expect("array") {
        let (sk, pk) = xwing::SecretKey::from_seed(a(&v["seed"]));
        if pk.as_bytes().to_vec() != h(&v["pk"]) {
            return Err(JsError::new("X-Wing public key mismatch"));
        }
        let (ss, ct) = pk.encapsulate_derand(&a(&v["eseed"])).map_err(|e| JsError::new(&e.to_string()))?;
        if ct.as_bytes().to_vec() != h(&v["ct"]) || ss.as_bytes().to_vec() != h(&v["ss"]) {
            return Err(JsError::new("X-Wing encapsulation mismatch"));
        }
        if sk.decapsulate(&ct).as_bytes().to_vec() != h(&v["ss"]) {
            return Err(JsError::new("X-Wing decapsulation mismatch"));
        }
        n_x += 1;
    }
    let m: Value = serde_json::from_str(include_str!("../../crypto/tests/vectors/mldsa65.json"))?;
    let mut n_k = 0;
    for v in m["keygen"].as_array().expect("array") {
        let kp = libcrux_ml_dsa::ml_dsa_65::generate_key_pair(a(&v["seed"]));
        if kp.verification_key.as_slice().to_vec() != h(&v["pk"]) {
            return Err(JsError::new("ML-DSA keygen mismatch"));
        }
        n_k += 1;
    }
    let mut n_s = 0;
    for v in m["siggen"].as_array().expect("array") {
        use libcrux_ml_dsa::ml_dsa_65::*;
        let sk = MLDSA65SigningKey::new(a(&v["sk"]));
        let sig = sign(&sk, &h(&v["message"]), &h(&v["context"]), a(&v["rnd"])).map_err(|_| JsError::new("sign failed"))?;
        if sig.as_slice().to_vec() != h(&v["signature"]) {
            return Err(JsError::new("ML-DSA signature mismatch"));
        }
        n_s += 1;
    }
    Ok(format!("wasm KATs passed: X-Wing {n_x}, ML-DSA-65 keygen {n_k}, sigGen {n_s}"))
}
