//! Error type. Deliberately coarse: callers learn *that* something failed, not
//! which internal check failed, so errors can't be used as an oracle.

/// Errors returned by this crate.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum Error {
    /// Input had the wrong length or an unknown suite byte.
    #[error("malformed input")]
    Malformed,
    /// A public key failed validation (e.g. the ML-KEM encapsulation-key check).
    #[error("invalid public key")]
    InvalidKey,
    /// Authentication failed: bad signature, bad MAC, or AEAD tag mismatch.
    #[error("authentication failed")]
    Unauthenticated,
    /// The operating system's random number generator failed.
    #[error("randomness unavailable")]
    Randomness,
    /// An internal operation failed that should not fail for valid inputs.
    #[error("internal cryptographic failure")]
    Internal,
}

/// Result alias for this crate.
pub type Result<T> = core::result::Result<T, Error>;
