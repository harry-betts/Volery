//! Volery wire protocol (DESIGN.md §8).
//!
//! Two layers:
//! * [`Envelope`] — what the server routes. Header fields in the clear, payload
//!   encrypted, whole thing signed by the sender.
//! * [`Payload`] — what endpoints actually say to each other, inside the
//!   encrypted part. The server never sees it.
//!
//! [`seal`] and [`open`] are the only way to go between the two.

#![forbid(unsafe_code)]

pub mod envelope;
pub mod payload;
pub mod roster;
pub mod wire;

pub use envelope::{ACCOUNT_TARGET, Envelope, Header, Kind, Recipients, Wrap, make_wrap, open, seal, take_wrap, verify};
pub use payload::Payload;

/// Protocol major version carried in every envelope.
pub const VERSION: u8 = 2;

/// 128-bit random identifier (accounts, endpoints, sessions, envelopes).
pub type Id = [u8; 16];

/// Errors from sealing / opening envelopes.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// Cryptographic failure (bad signature, wrong key, tampering…).
    #[error("crypto: {0}")]
    Crypto(#[from] volery_crypto::Error),
    /// The envelope or payload could not be decoded.
    #[error("decode: {0}")]
    Decode(String),
    /// Unsupported version or suite.
    #[error("unsupported version or suite")]
    Unsupported,
    /// No wrapped key for us in this envelope.
    #[error("no key for this endpoint")]
    NoKey,
    /// Endpoint not in the roster (or revoked).
    #[error("unknown or revoked endpoint")]
    UnknownEndpoint,
    /// Structurally invalid.
    #[error("invalid: {0}")]
    Invalid(&'static str),
}

/// Result alias.
pub type Result<T> = core::result::Result<T, Error>;
