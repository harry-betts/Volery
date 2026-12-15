# 0001 — Crypto libraries for suite 0x01

- **Status:** accepted, 2026-12-15 (M0)
- **Context:** DESIGN.md §6.2 requires one implementation of X-Wing, composite Ed25519+ML-DSA-65, XChaCha20-Poly1305 and HKDF-SHA-512 that runs natively and as `wasm32-unknown-unknown` with no C code.

## Decision

| Primitive | Crate | Version | Why |
|---|---|---|---|
| ML-KEM-768 | `libcrux-ml-kem` (Cryspen) | `=0.0.13`, pinned | Formally verified (hax/F*); deterministic APIs (`generate_key_pair(d‖z)`, `encapsulate(pk, m)`) make KATs straightforward; builds cleanly for wasm32. |
| ML-DSA-65 | `libcrux-ml-dsa` (Cryspen) | `=0.0.13`, pinned | Arithmetic, NTT and serialisation formally verified; deterministic keygen from ξ and explicit signing randomness. |
| X-Wing | **our own**, `crates/crypto/src/xwing.rs` | — | The `x-wing` crate (0.1.1) tracks draft-06. Ours follows draft-11 §5 line by line (~100 lines over libcrux + x25519-dalek + sha3) and passes the draft's Appendix C vectors. |
| X25519 / Ed25519 | `x25519-dalek` 3 / `ed25519-dalek` 3 | | Standard; `verify_strict` used. |
| AEAD | `chacha20poly1305` 0.11 (XChaCha20-Poly1305) | | RustCrypto. |
| Hash / KDF / MAC | `sha2`, `sha3`, `hkdf`, `hmac` 0.11–0.13 | | RustCrypto. |
| RNG | `getrandom` 0.4 (`wasm_js` feature in the browser) | | |

RustCrypto's `ml-kem` 0.3 / `ml-dsa` 0.1 were the alternative. Their READMEs state they have never been independently audited; libcrux's verification tipped the choice. Neither has a third-party audit of the whole crate; budget one for `crates/crypto` before public launch (DESIGN.md §6.7).

## Verification (all passing)

- `cargo test -p volery-crypto` — X-Wing draft-11 vectors (3), NIST ACVP ML-DSA-65 keyGen (10) and sigGen external/pure incl. hedged (16), RFC 8032 Ed25519 (2), plus tamper/negative property tests.
- `scripts/wasm-kat.sh` — the same X-Wing and ML-DSA vectors executed **inside WebAssembly** (Node), proving the browser build matches native.
- Vector provenance: `crates/crypto/tests/vectors/*.json` record their source.

## Revisit when

- X-Wing becomes an RFC (re-check vectors), or libcrux ships a 1.0 / X-Wing of its own.
- The IETF composite-signature draft is finalised: our construction (sig.rs) is modelled on it but not byte-compatible; that's fine while we're the only implementation, but switching would be a new suite (0x02), never an in-place change.
