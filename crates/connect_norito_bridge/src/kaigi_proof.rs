//! Private Kaigi proofs, media key IDs and usage vouchers for C and JNI callers.
//!
//! A proof call takes one canonical `KaigiStatementV1` Norito frame, a voucher call
//! one `KaigiUsageVoucherBodyV1` or `KaigiUsageVoucherV1` frame. The logic lives in
//! [`iroha_core_zk::kaigi_client_v1`]; this module only bounds inputs, clears its
//! copies of the secret and reports stable codes with their text.

use std::{
    ffi::c_int,
    panic::{AssertUnwindSafe, catch_unwind},
    ptr, slice,
};

use iroha_core_zk::kaigi_client_v1::{
    KAIGI_ARTIFACTS_MAX_BYTES_V1 as ARTIFACTS, KAIGI_PUBLIC_KEY_MAX_BYTES_V1 as PUBLIC_KEY,
    KAIGI_STATEMENT_MAX_BYTES_V1 as STATEMENT, KAIGI_VOUCHER_MAX_BYTES_V1 as VOUCHER,
    KaigiClientErrorCodeV1 as Code, KaigiClientErrorV1 as Error, derive_kaigi_outputs_bytes_v1,
    generate_kaigi_blinding_v1, kaigi_media_key_id_bytes_v1, kaigi_verifying_key_hashes_v1,
    kaigi_voucher_digest_bytes_v1, kaigi_voucher_key_bytes_v1, prove_kaigi_artifacts_bytes_v1,
    sign_kaigi_voucher_bytes_v1, verify_kaigi_artifacts_bytes_v1, verify_kaigi_voucher_bytes_v1,
};
use zeroize::Zeroizing;

#[cfg(any(
    target_os = "android",
    target_os = "linux",
    target_os = "macos",
    windows
))]
mod java;

const WORD: usize = 32;

/// Stable code and text of one refused call.
struct Failure {
    code: c_int,
    text: String,
}

/// Contain panics and classify every refusal.
fn run<T>(action: impl FnOnce() -> Result<T, Error>) -> Result<T, Failure> {
    match catch_unwind(AssertUnwindSafe(action)) {
        Ok(result) => result.map_err(|error| Failure {
            code: error.code() as c_int,
            text: error.to_string(),
        }),
        Err(_) => Err(Failure {
            code: Code::Internal as c_int,
            text: "native Kaigi boundary failed".to_owned(),
        }),
    }
}

fn verifying_key_hashes() -> Result<Vec<u8>, Error> {
    Ok(kaigi_verifying_key_hashes_v1()?.concat())
}

fn derive(statement: &[u8], mut blinding: Zeroizing<Vec<u8>>) -> Result<Vec<u8>, Error> {
    derive_kaigi_outputs_bytes_v1(statement, &mut blinding).map(|outputs| outputs.to_vec())
}

fn prove(statement: &[u8], mut blinding: Zeroizing<Vec<u8>>) -> Result<Vec<u8>, Error> {
    prove_kaigi_artifacts_bytes_v1(statement, &mut blinding)
}

fn voucher_key(mut seed: Zeroizing<Vec<u8>>) -> Result<Vec<u8>, Error> {
    kaigi_voucher_key_bytes_v1(&mut seed).map(|key| key.to_vec())
}

fn sign_voucher(body: &[u8], mut seed: Zeroizing<Vec<u8>>) -> Result<Vec<u8>, Error> {
    sign_kaigi_voucher_bytes_v1(body, &mut seed)
}

/// # Safety
/// A non-null, in-bound input must be readable and immutable throughout the call.
unsafe fn borrow<'a>(p: *const u8, len: usize, max: usize) -> Result<&'a [u8], Error> {
    if p.is_null() || len == 0 || len > max {
        return Err(Error::Input("Kaigi input is null, empty or oversized"));
    }
    Ok(unsafe { slice::from_raw_parts(p, len) })
}

/// Publish the result, or the UTF-8 text of a refusal, into one owned buffer.
///
/// # Safety
/// The caller supplies disjoint, writable pointer and length slots.
unsafe fn publish(
    out: *mut *mut u8,
    out_len: *mut usize,
    action: impl FnOnce() -> Result<Vec<u8>, Error>,
) -> c_int {
    if out.is_null() || out_len.is_null() {
        return super::ERR_NULL_PTR;
    }
    unsafe {
        out.write(ptr::null_mut());
        out_len.write(0);
    }
    let (code, bytes) = match run(action) {
        Ok(bytes) => (0, bytes),
        Err(failure) => (failure.code, failure.text.into_bytes()),
    };
    unsafe { super::write_bytes_usize(out, out_len, &bytes) }.map_or_else(|error| error, |()| code)
}

/// Revision of the Kaigi contract of this module. The bridge ABI is checked separately.
#[unsafe(no_mangle)]
pub extern "C" fn connect_norito_kaigi_proof_revision_v1() -> u32 {
    1
}

/// Fill a caller-owned buffer with one fresh canonical nonzero blinding.
/// # Safety
/// `out` must be writable for `out_len` bytes, which must be exactly 32.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_kaigi_blinding_generate_v1(
    out: *mut u8,
    out_len: usize,
) -> c_int {
    if out.is_null() {
        return super::ERR_NULL_PTR;
    }
    if out_len != WORD {
        return Code::InvalidInput as c_int;
    }
    match run(generate_kaigi_blinding_v1) {
        Ok(blinding) => {
            unsafe { ptr::copy_nonoverlapping(blinding.as_ptr(), out, WORD) };
            0
        }
        Err(failure) => failure.code,
    }
}

/// Return the authorization and usage verifying-key hashes of this build, 64 bytes.
/// # Safety
/// Both output slots must be writable and disjoint.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_kaigi_verifying_key_hashes_v1(
    out: *mut *mut u8,
    out_len: *mut usize,
) -> c_int {
    unsafe { publish(out, out_len, verifying_key_hashes) }
}

/// Derive the commitment, nullifier and pre-state digest of a statement, 96 bytes.
/// # Safety
/// Inputs must be readable for their lengths; output slots writable and disjoint.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_kaigi_derive_v1(
    statement: *const u8,
    statement_len: usize,
    blinding: *const u8,
    blinding_len: usize,
    out: *mut *mut u8,
    out_len: *mut usize,
) -> c_int {
    unsafe {
        publish(out, out_len, || {
            let blinding = Zeroizing::new(borrow(blinding, blinding_len, WORD)?.to_vec());
            derive(borrow(statement, statement_len, STATEMENT)?, blinding)
        })
    }
}

/// Prove and self-verify a statement. Returns the 96 derived bytes and the envelope.
/// # Safety
/// Inputs must be readable for their lengths; output slots writable and disjoint.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_kaigi_prove_v1(
    statement: *const u8,
    statement_len: usize,
    blinding: *const u8,
    blinding_len: usize,
    out: *mut *mut u8,
    out_len: *mut usize,
) -> c_int {
    unsafe {
        publish(out, out_len, || {
            let blinding = Zeroizing::new(borrow(blinding, blinding_len, WORD)?.to_vec());
            prove(borrow(statement, statement_len, STATEMENT)?, blinding)
        })
    }
}

/// Verify artifacts of a statement under a pinned verifying-key hash. Success
/// publishes an empty buffer.
/// # Safety
/// Inputs must be readable for their lengths; output slots writable and disjoint.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_kaigi_verify_v1(
    statement: *const u8,
    statement_len: usize,
    artifacts: *const u8,
    artifacts_len: usize,
    verifying_key_hash: *const u8,
    verifying_key_hash_len: usize,
    out: *mut *mut u8,
    out_len: *mut usize,
) -> c_int {
    unsafe {
        publish(out, out_len, || {
            verify_kaigi_artifacts_bytes_v1(
                borrow(statement, statement_len, STATEMENT)?,
                borrow(artifacts, artifacts_len, ARTIFACTS)?,
                borrow(verifying_key_hash, verifying_key_hash_len, WORD)?,
            )?;
            Ok(Vec::new())
        })
    }
}

/// Identify a media key by the hash of its canonical multihash text, 32 bytes.
/// # Safety
/// The input must be readable for its length; output slots writable and disjoint.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_kaigi_media_key_id_v1(
    public_key: *const u8,
    public_key_len: usize,
    out: *mut *mut u8,
    out_len: *mut usize,
) -> c_int {
    unsafe {
        publish(out, out_len, || {
            let public_key = borrow(public_key, public_key_len, PUBLIC_KEY)?;
            kaigi_media_key_id_bytes_v1(public_key).map(|id| id.to_vec())
        })
    }
}

/// Return the public half of a 32-byte Ed25519 voucher key, 32 bytes.
/// # Safety
/// The input must be readable for its length; output slots writable and disjoint.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_kaigi_voucher_key_v1(
    seed: *const u8,
    seed_len: usize,
    out: *mut *mut u8,
    out_len: *mut usize,
) -> c_int {
    unsafe {
        publish(out, out_len, || {
            voucher_key(Zeroizing::new(borrow(seed, seed_len, WORD)?.to_vec()))
        })
    }
}

/// Return the digest that a voucher body frame is signed over, 32 bytes.
/// # Safety
/// The input must be readable for its length; output slots writable and disjoint.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_kaigi_voucher_digest_v1(
    body: *const u8,
    body_len: usize,
    out: *mut *mut u8,
    out_len: *mut usize,
) -> c_int {
    unsafe {
        publish(out, out_len, || {
            kaigi_voucher_digest_bytes_v1(borrow(body, body_len, VOUCHER)?)
                .map(|digest| digest.to_vec())
        })
    }
}

/// Sign a voucher body frame and return the canonical voucher frame.
/// # Safety
/// Inputs must be readable for their lengths; output slots writable and disjoint.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_kaigi_voucher_sign_v1(
    body: *const u8,
    body_len: usize,
    seed: *const u8,
    seed_len: usize,
    out: *mut *mut u8,
    out_len: *mut usize,
) -> c_int {
    unsafe {
        publish(out, out_len, || {
            let seed = Zeroizing::new(borrow(seed, seed_len, WORD)?.to_vec());
            sign_voucher(borrow(body, body_len, VOUCHER)?, seed)
        })
    }
}

/// Verify a voucher frame under the voucher key of a deposit. Success publishes an
/// empty buffer.
/// # Safety
/// Inputs must be readable for their lengths; output slots writable and disjoint.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_kaigi_voucher_verify_v1(
    voucher: *const u8,
    voucher_len: usize,
    voucher_key: *const u8,
    voucher_key_len: usize,
    out: *mut *mut u8,
    out_len: *mut usize,
) -> c_int {
    unsafe {
        publish(out, out_len, || {
            verify_kaigi_voucher_bytes_v1(
                borrow(voucher, voucher_len, VOUCHER)?,
                borrow(voucher_key, voucher_key_len, WORD)?,
            )?;
            Ok(Vec::new())
        })
    }
}

#[cfg(test)]
mod tests;
