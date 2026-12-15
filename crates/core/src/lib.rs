//! Endpoint logic shared by clients (browser via WASM, later Tauri) and devices
//! (`voleryd`). Pure: no I/O, no async, compiles to wasm32.
//!
//! * [`keys`] — endpoint identities and the account keyring.
//! * [`account`] — creating an account, recovery backups, encrypted names.
//! * [`join`] — device enrolment: join codes, pairing MAC, sealed device info.
//! * [`session`] — per-session key state, sealing/opening with chain checks.

#![forbid(unsafe_code)]

pub mod account;
pub mod grant;
pub mod join;
pub mod keys;
pub mod release;
pub mod session;

pub use volery_protocol::Id;

/// Errors from core operations.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// Crypto failure.
    #[error("crypto: {0}")]
    Crypto(#[from] volery_crypto::Error),
    /// Protocol failure.
    #[error("protocol: {0}")]
    Protocol(#[from] volery_protocol::Error),
    /// Malformed input.
    #[error("{0}")]
    Invalid(String),
    /// Out-of-order or replayed message.
    #[error("message out of order from sender (expected seq {expected}, got {got})")]
    OutOfOrder {
        /// Expected sequence number.
        expected: u64,
        /// Received sequence number.
        got: u64,
    },
}

/// Result alias.
pub type Result<T> = core::result::Result<T, Error>;

/// Unix time in milliseconds (browser clock under WASM).
pub fn now_ms() -> u64 {
    #[cfg(target_arch = "wasm32")]
    {
        js_sys::Date::now() as u64
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
    }
}

/// Fresh random 128-bit id.
pub fn new_id() -> Result<Id> {
    Ok(volery_crypto::rng::random_array()?)
}

/// Lowercase hex of an id.
pub fn id_hex(id: &Id) -> String {
    hex::encode(id)
}

/// Parses a hex id.
pub fn id_from_hex(s: &str) -> Result<Id> {
    hex::decode(s).ok().and_then(|v| v.try_into().ok()).ok_or_else(|| Error::Invalid("bad id".into()))
}

pub(crate) fn cbor<T: serde::Serialize>(v: &T) -> Vec<u8> {
    let mut out = Vec::new();
    ciborium::into_writer(v, &mut out).expect("in-memory write cannot fail");
    out
}

pub(crate) fn uncbor<T: for<'de> serde::Deserialize<'de>>(b: &[u8]) -> Result<T> {
    ciborium::from_reader(b).map_err(|e| Error::Invalid(format!("decode: {e}")))
}
