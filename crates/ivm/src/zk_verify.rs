//! Norito payloads and helpers for ZK verify syscalls using Halo2 (transparent IPA).
use iroha_zkp_halo2::{
    OpenVerifyEnvelope, Transcript,
    backend::{bn254, pallas},
    norito_helpers::{self as nh, DecodedEnvelope},
};
/// Verify a Halo2 IPA polynomial opening encoded as a Norito envelope (outer TLV payload).
pub fn verify_open_envelope(raw: &[u8]) -> Result<bool, iroha_zkp_halo2::Error> {
    // TODO: Return a node-local decode refusal instead of a verification failure
    // before a consensus path calls this helper; only tests call it today.
    let env: OpenVerifyEnvelope = ivm_abi::codec::decode_canonical_norito(raw)
        .map_err(|_| iroha_zkp_halo2::Error::VerificationFailed)?;
    let decoded = nh::decode_envelope(&env)?;
    let mut tr = Transcript::new(&env.transcript_label);
    let metadata = env.transcript_metadata();
    let result = match decoded {
        DecodedEnvelope::Pallas {
            params,
            proof,
            z,
            t,
            p_g,
        } => pallas::Polynomial::verify_open_with_metadata(
            params.as_ref(),
            &mut tr,
            z,
            p_g,
            t,
            proof.as_ref(),
            metadata,
        ),
        DecodedEnvelope::Bn254 {
            params,
            proof,
            z,
            t,
            p_g,
        } => bn254::Polynomial::verify_open_with_metadata(
            params.as_ref(),
            &mut tr,
            z,
            p_g,
            t,
            proof.as_ref(),
            metadata,
        ),
    };
    match result {
        Ok(()) => Ok(true),
        Err(e) => {
            // On verification failure signal false but keep error to allow callers to map to VMError.
            if matches!(e, iroha_zkp_halo2::Error::VerificationFailed) {
                Ok(false)
            } else {
                Err(e)
            }
        }
    }
}
/// Verify multiple envelopes and return per-envelope results.
pub fn batch_verify_open_envelopes(
    envs: &[iroha_zkp_halo2::OpenVerifyEnvelope],
) -> Vec<Result<bool, iroha_zkp_halo2::Error>> {
    iroha_zkp_halo2::batch::verify_open_batch(envs)
}
// Preserve the established runtime module paths while making the shared ABI
// crate the sole owner of these nominal wire types.
pub use ivm_abi::host_payload::{
    RootsGetRequest, RootsGetResponse, VoteGetTallyRequest, VoteGetTallyResponse,
};
