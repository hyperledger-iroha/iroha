//! Application trust belongs to the native host. Installation originals cannot select it.
use super::{Algorithm, PublicKey};
use std::sync::OnceLock;

/// An independently selected native application issuer, never a foreign input.
pub(super) struct ApplicationReleaseV1 {
    pub(super) issuer: PublicKey,
}

pub(super) static INSTALLED: OnceLock<ApplicationReleaseV1> = OnceLock::new();

/// Bind this bridge instance to the native application's independently authenticated
/// release issuer. Call once during trusted Rust startup, before accepting any wallet
/// requests. Never obtain the key from a wallet offer, account or platform callback.
/// This has no C or JNI export. An unprovisioned bridge refuses installation.
///
/// # Errors
/// Returns the supplied key if it is not a nonzero Ed25519 key or an issuer is
/// already bound. A failed call never changes an existing binding.
pub fn bind_native_wallet_issuer(issuer: PublicKey) -> Result<(), PublicKey> {
    let (algorithm, bytes) = issuer.to_bytes();
    if algorithm != Algorithm::Ed25519 || bytes == [0; 32] {
        return Err(issuer);
    }
    INSTALLED
        .set(ApplicationReleaseV1 { issuer })
        .map_err(|app| app.issuer)
}
