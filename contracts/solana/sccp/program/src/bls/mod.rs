//! BLS12-381 `CommitQC` verification (`specs/sccp.md` §3.9.4, `BLS_SIG_BLS12381G2_XMD:SHA-256_SSWU_RO_POP_`).
pub mod constants;
pub mod curve;
pub mod fp;
pub mod h2c;
#[cfg(all(feature = "host", not(target_os = "solana")))]
pub mod host;

use curve::{G1, G2};

/// Bytes of the relayer hint that `verify` needs (`h2c::HINT_LEN`).
pub use h2c::HINT_LEN;

/// `e(apk, H(m)) == e(g1, sig)` for an aggregate key of validated committee members.
///
/// The hint only replaces square roots and one inversion; a wrong hint fails and never changes
/// the point that is hashed to.
pub fn verify(apk: &G1, message: &[u8; 32], signature: &G2, hint: &[u8; HINT_LEN]) -> bool {
    h2c::hash_to_g2(message, hint).is_some_and(|point| verify_point(apk, &point, signature))
}

/// The pairing check for a message that is already a point. The syscall checks every point for
/// the curve and the subgroup.
pub fn verify_point(apk: &G1, point: &G2, signature: &G2) -> bool {
    !curve::g1_is_identity(apk)
        && !curve::g2_is_identity(signature)
        && !curve::g2_is_identity(point)
        && curve::pairing_is_one(&[*apk, constants::NEG_G1_LE], &[*point, *signature])
}
