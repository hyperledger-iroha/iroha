//! Fixed ABI allowing the two one-shot implementation images to share a benchmark process.

use soranet_pq::{MlDsaSuite, verify_mldsa};
use std::slice;

/// Verify borrowed FIPS 204 inputs through the one-shot public API.
///
/// # Safety
///
/// Each pointer must be nonnull and readable for its stated length until this call returns.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn verify_distinct(
    suite: u8,
    pk: *const u8,
    pk_len: usize,
    context: *const u8,
    context_len: usize,
    message: *const u8,
    message_len: usize,
    sig: *const u8,
    sig_len: usize,
) -> bool {
    let suite = match suite {
        44 => MlDsaSuite::MlDsa44,
        65 => MlDsaSuite::MlDsa65,
        87 => MlDsaSuite::MlDsa87,
        _ => return false,
    };
    // The benchmark owns nonnull slices through the duration of this call.
    unsafe {
        verify_mldsa(
            suite,
            slice::from_raw_parts(pk, pk_len),
            slice::from_raw_parts(context, context_len),
            slice::from_raw_parts(message, message_len),
            slice::from_raw_parts(sig, sig_len),
        )
        .is_ok()
    }
}
