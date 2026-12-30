//! N-API error, secret and verification boundary shared by the final Kaigi V1 proofs,
//! and the media key IDs and usage vouchers of typed calls.

use iroha_core_zk::kaigi_client_v1::{
    KaigiAuthorizationWitnessV1, KaigiClientErrorCodeV1, KaigiClientErrorV1,
    kaigi_media_key_id_bytes_v1, kaigi_voucher_digest_bytes_v1, kaigi_voucher_key_bytes_v1,
    sign_kaigi_voucher_bytes_v1, take_kaigi_blinding_v1, verify_kaigi_artifacts_bytes_v1,
    verify_kaigi_voucher_bytes_v1,
};
use napi::{
    Env,
    bindgen_prelude::{Buffer, JsObjectValue as _, Uint8Array, Uint8ArraySlice},
};
use napi_derive::napi;
use zeroize::Zeroizing;

/// Stable failure class of a refused Kaigi call, read in JavaScript as `error.code`.
///
/// The names are those of the shared client, so every SDK reports the same class.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KaigiCodeV1(KaigiClientErrorCodeV1);

impl AsRef<str> for KaigiCodeV1 {
    fn as_ref(&self) -> &str {
        use KaigiClientErrorCodeV1 as Code;
        match self.0 {
            Code::InvalidInput => "INVALID_INPUT",
            Code::InvalidStatement => "INVALID_STATEMENT",
            Code::BlindingMismatch => "BLINDING_MISMATCH",
            Code::ProofRejected => "PROOF_REJECTED",
            Code::KeyMismatch => "KEY_MISMATCH",
            Code::Unavailable => "UNAVAILABLE",
            Code::Internal => "INTERNAL",
        }
    }
}

fn failure(code: KaigiClientErrorCodeV1, message: impl ToString) -> napi::Error<KaigiCodeV1> {
    napi::Error::new(KaigiCodeV1(code), message.to_string())
}

/// Report rejected caller input at the JavaScript boundary.
pub fn invalid(message: impl ToString) -> napi::Error<KaigiCodeV1> {
    failure(KaigiClientErrorCodeV1::InvalidInput, message)
}

/// Report caller input that a decoder shared with other exports rejected.
#[allow(clippy::needless_pass_by_value)] // Error adapters consume the failure at `map_err`.
pub fn invalid_argument(error: napi::Error) -> napi::Error<KaigiCodeV1> {
    invalid(&error.reason)
}

/// Report a shared client failure with its own class.
#[allow(clippy::needless_pass_by_value)] // Error adapters consume the failure at `map_err`.
pub fn client_error(error: KaigiClientErrorV1) -> napi::Error<KaigiCodeV1> {
    failure(error.code(), &error)
}

/// Consume the canonical blinding scalar and erase the supplied byte slice.
pub fn take_witness(bytes: &mut [u8]) -> napi::Result<KaigiAuthorizationWitnessV1, KaigiCodeV1> {
    take_kaigi_blinding_v1(bytes).map_err(client_error)
}

/// Copy the caller's scalar into native custody and erase its JavaScript buffer.
pub fn consume_blinding(
    env: Env,
    blinding: &mut Uint8ArraySlice<'_>,
) -> napi::Result<KaigiAuthorizationWitnessV1, KaigiCodeV1> {
    let length =
        u32::try_from(blinding.len()).map_err(|_| invalid("blinding exceeds JS index width"))?;
    let mut owned = [0; 32];
    if length == 32 {
        owned.copy_from_slice(blinding.as_ref());
    }
    let witness = take_witness(&mut owned);
    let internal = |error: napi::Error| failure(KaigiClientErrorCodeV1::Internal, &error.reason);
    let zero = env.create_uint32(0).map_err(internal)?;
    // Scoped VM writes avoid an aliased mutable Rust slice into JS memory.
    // No JavaScript callback runs; the owned witness is dropped on every error.
    for index in 0..length {
        blinding.set_element(index, zero).map_err(internal)?;
    }
    if length != 32 {
        return Err(invalid(
            "blinding must contain exactly 32 canonical Pasta Fp bytes",
        ));
    }
    witness
}

/// Verify Kaigi artifacts against their canonical statement frame and pinned key hash.
///
/// `artifacts` holds the commitment, the nullifier (or usage commitment) and the
/// pre-state digest, 32 bytes each, followed by the canonical proof envelope.
#[napi(js_name = "verifyKaigiProofV1")]
#[allow(clippy::needless_pass_by_value)] // N-API owns its typed-array views.
pub fn verify_kaigi_proof_v1(
    statement: Uint8Array,
    artifacts: Uint8Array,
    verifying_key_hash: Uint8Array,
) -> napi::Result<(), KaigiCodeV1> {
    verify_kaigi_artifacts_bytes_v1(
        statement.as_ref(),
        artifacts.as_ref(),
        verifying_key_hash.as_ref(),
    )
    .map_err(client_error)
}

/// Identify a media key by the hash of its canonical multihash text.
#[napi(js_name = "kaigiMediaKeyIdV1")]
#[allow(clippy::needless_pass_by_value)] // N-API owns its string.
pub fn kaigi_media_key_id_v1(public_key: String) -> napi::Result<Buffer, KaigiCodeV1> {
    kaigi_media_key_id_bytes_v1(public_key.as_bytes())
        .map(|id| id.to_vec().into())
        .map_err(client_error)
}

/// Return the public half of a voucher key. The caller keeps the key for later vouchers.
#[napi(js_name = "kaigiVoucherPublicKeyV1")]
#[allow(clippy::needless_pass_by_value)] // N-API owns its typed-array views.
pub fn kaigi_voucher_public_key_v1(voucher_key: Uint8Array) -> napi::Result<Buffer, KaigiCodeV1> {
    let mut seed = Zeroizing::new(voucher_key.to_vec());
    kaigi_voucher_key_bytes_v1(&mut seed)
        .map(|key| key.to_vec().into())
        .map_err(client_error)
}

/// Return the digest that a voucher body frame is signed over.
#[napi(js_name = "kaigiVoucherDigestV1")]
#[allow(clippy::needless_pass_by_value)] // N-API owns its typed-array views.
pub fn kaigi_voucher_digest_v1(body: Uint8Array) -> napi::Result<Buffer, KaigiCodeV1> {
    kaigi_voucher_digest_bytes_v1(body.as_ref())
        .map(|digest| digest.to_vec().into())
        .map_err(client_error)
}

/// Sign a voucher body frame. The caller keeps the key for later vouchers.
#[napi(js_name = "signKaigiVoucherV1")]
#[allow(clippy::needless_pass_by_value)] // N-API owns its typed-array views.
pub fn sign_kaigi_voucher_v1(
    body: Uint8Array,
    voucher_key: Uint8Array,
) -> napi::Result<Buffer, KaigiCodeV1> {
    let mut seed = Zeroizing::new(voucher_key.to_vec());
    sign_kaigi_voucher_bytes_v1(body.as_ref(), &mut seed)
        .map(Into::into)
        .map_err(client_error)
}

/// Verify a voucher frame under the voucher key of a deposit.
#[napi(js_name = "verifyKaigiVoucherV1")]
#[allow(clippy::needless_pass_by_value)] // N-API owns its typed-array views.
pub fn verify_kaigi_voucher_v1(
    voucher: Uint8Array,
    voucher_public_key: Uint8Array,
) -> napi::Result<(), KaigiCodeV1> {
    verify_kaigi_voucher_bytes_v1(voucher.as_ref(), voucher_public_key.as_ref())
        .map_err(client_error)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failure_carries_the_shared_class_and_text() {
        for (error, code) in [
            (
                KaigiClientErrorV1::BlindingMismatch("hostCommitment"),
                "BLINDING_MISMATCH",
            ),
            (
                KaigiClientErrorV1::Rejected("envelope proves a different statement"),
                "PROOF_REJECTED",
            ),
            (KaigiClientErrorV1::KeyMismatch, "KEY_MISMATCH"),
            (KaigiClientErrorV1::GeneratedProofRejected, "INTERNAL"),
        ] {
            let text = error.to_string();
            let mapped = client_error(error);
            assert_eq!(mapped.status.as_ref(), code);
            assert_eq!(mapped.reason, text);
        }
        let argument = invalid_argument(napi::Error::from_reason("unknown account"));
        assert_eq!(argument.status.as_ref(), "INVALID_INPUT");
        assert_eq!(argument.reason, "unknown account");
    }

    #[test]
    fn every_class_has_its_own_name() {
        use KaigiClientErrorCodeV1 as Code;
        let names = [
            Code::InvalidInput,
            Code::InvalidStatement,
            Code::BlindingMismatch,
            Code::ProofRejected,
            Code::KeyMismatch,
            Code::Unavailable,
            Code::Internal,
        ]
        .map(|code| KaigiCodeV1(code).as_ref().to_owned());
        assert_eq!(
            names
                .iter()
                .collect::<std::collections::BTreeSet<_>>()
                .len(),
            names.len()
        );
    }
}
