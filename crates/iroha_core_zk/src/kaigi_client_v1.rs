//! Client-side construction of final Kaigi authorization and usage artifacts.
//!
//! Core recomputes every public value from authenticated call state, so a client
//! must supply the original identities, ledger-owned sequence or segment and
//! the state specific to its action. Each proof passes local native verification.
//!
//! [`KaigiStatementV1`] carries those public values as one canonical Norito frame.
//! The mobile bridge, the Python extension and the Node host exchange only that
//! frame and fixed-width outputs with this module. They also derive media key IDs and sign
//! and verify the usage vouchers of typed calls here.

mod session;
mod statement;

pub use session::{
    KAIGI_PUBLIC_KEY_MAX_BYTES_V1, KAIGI_VOUCHER_MAX_BYTES_V1, kaigi_media_key_id_bytes_v1,
    kaigi_voucher_digest_bytes_v1, kaigi_voucher_key_bytes_v1, sign_kaigi_voucher_bytes_v1,
    verify_kaigi_voucher_bytes_v1,
};
pub use statement::{
    KAIGI_ARTIFACTS_MAX_BYTES_V1, KAIGI_OUTPUTS_BYTES_V1, KAIGI_STATEMENT_MAX_BYTES_V1,
    KaigiStatementActionV1, KaigiStatementArtifactsV1, KaigiStatementOutputsV1, KaigiStatementV1,
    derive_kaigi_outputs_bytes_v1, derive_kaigi_statement_v1, prove_kaigi_artifacts_bytes_v1,
    prove_kaigi_statement_v1, verify_kaigi_artifacts_bytes_v1, verify_kaigi_statement_v1,
};

use crate::{VerificationRefusal, ZK_BACKEND_NATIVE_PIPA_R, hash_vk, native_pipa_r};
use ff::{Field as _, PrimeField as _};
use iroha_crypto::Hash;
use iroha_data_model::{
    NetworkId,
    account::AccountId,
    confidential::ConfidentialStatus,
    kaigi::{
        KaigiId, KaigiParticipantCommitment, KaigiParticipantNullifier, KaigiRecord,
        authorization::KaigiAuthorizationIdentitiesV1, scalar::KaigiAuthorizationScalarV1,
        session::KaigiSessionError,
    },
    proof::{ProofBox, VerifyingKeyId, VerifyingKeyRecord},
    zk::{BackendTag, OpenVerifyEnvelope},
};
use kaigi_zk::{
    Scalar, authorization_v1::compute_authorization_v1, native::NativeRelationV1,
    usage_v1::compute_usage_v1,
};
pub use kaigi_zk::{
    authorization_v1::{
        KaigiAuthorizationActionV1, KaigiAuthorizationContextV1, KaigiAuthorizationWitnessV1,
    },
    usage_v1::KaigiUsageContextV1,
};
use rand::{rand_core::TryRng as _, rngs::SysRng};
use zeroize::Zeroizing;

/// Registry name of the governed Kaigi authorization verifying key.
pub const KAIGI_AUTHORIZATION_VK_NAME_V1: &str = "kaigi_authorization_current";
/// Registry name of the governed Kaigi usage verifying key.
pub const KAIGI_USAGE_VK_NAME_V1: &str = "kaigi_usage_current";
/// Governed proof-size bound of both Kaigi verifying-key records.
const KAIGI_MAX_PROOF_BYTES_V1: u32 = 64 * 1024;
/// Rejection-sampling bound. A working random source fails each attempt with
/// probability below one half, so reaching it means the source is broken.
const BLINDING_SAMPLE_ATTEMPTS: usize = 128;

/// Failure to build Kaigi artifacts on the client.
#[derive(Debug, thiserror::Error)]
pub enum KaigiClientErrorV1 {
    /// The canonical identities could not be framed for hashing.
    #[error("cannot bind canonical Kaigi identities: {0}")]
    Identity(norito::core::Error),
    /// The context violates the relation, for example a wrong role or sequence.
    #[error("invalid Kaigi proof context: {0}")]
    Context(String),
    /// Native key preparation or proving did not complete.
    #[error(transparent)]
    Proof(#[from] native_pipa_r::NativeProofProductionError),
    /// The verifying key could not be prepared or packaged.
    #[error("cannot prepare the Kaigi verifying key: {0}")]
    Key(String),
    /// The generated envelope could not be encoded.
    #[error("cannot encode the Kaigi proof envelope: {0}")]
    Encoding(norito::Error),
    /// A circuit output was not a canonical field encoding.
    #[error("Kaigi circuit produced a non-canonical scalar")]
    NonCanonicalOutput,
    /// The random source failed or never produced a usable scalar.
    #[error("cannot sample a Kaigi blinding: {0}")]
    Randomness(String),
    /// A fixed-width or bounded input has the wrong size or value.
    #[error("{0}")]
    Input(&'static str),
    /// The statement is not one canonical Norito frame.
    #[error("invalid Kaigi statement frame: {0}")]
    Statement(norito::Error),
    /// The voucher, or its body, is not one canonical Norito frame.
    #[error("invalid Kaigi usage voucher frame: {0}")]
    Voucher(norito::Error),
    /// A value of a typed call was refused, for example a voucher that its key did not sign.
    #[error(transparent)]
    Session(#[from] KaigiSessionError),
    /// The private opening does not match the commitment stored for the call.
    #[error("blinding does not open the stored {0} for this network, call and original account")]
    BlindingMismatch(&'static str),
    /// A supplied proof does not establish its statement under the pinned key.
    #[error("Kaigi proof rejected: {0}")]
    Rejected(&'static str),
    /// The pinned verifying key is not the one this build proves and verifies with.
    #[error("pinned Kaigi verifying key differs from the key of this build")]
    KeyMismatch,
    /// Local verification completed and refused a proof generated by this process.
    #[error("generated Kaigi proof failed canonical native verification")]
    GeneratedProofRejected,
    /// Local verification could not complete, so it gives no verdict on the proof.
    #[error("native_verification_unavailable: {0}")]
    VerificationUnavailable(VerificationRefusal),
}

/// Stable failure class returned across every SDK boundary beside the error text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i32)]
pub enum KaigiClientErrorCodeV1 {
    /// A blinding, key, key hash or buffer has the wrong size or value.
    InvalidInput = -701,
    /// The statement or voucher frame, the role, the sequence or the metrics are invalid.
    InvalidStatement = -702,
    /// The private opening does not match the stored commitment.
    BlindingMismatch = -703,
    /// The proof does not establish its statement, or the key did not sign the voucher.
    ProofRejected = -704,
    /// The pinned verifying key is not the key of this build.
    KeyMismatch = -705,
    /// Randomness, key preparation, proving or verification could not complete.
    Unavailable = -706,
    /// An internal invariant failed.
    Internal = -707,
}

impl KaigiClientErrorV1 {
    /// The stable class of this failure.
    #[must_use]
    pub const fn code(&self) -> KaigiClientErrorCodeV1 {
        use KaigiClientErrorCodeV1 as Code;
        match self {
            Self::Input(_) => Code::InvalidInput,
            Self::Session(KaigiSessionError::Voucher) => Code::ProofRejected,
            Self::Identity(_)
            | Self::Context(_)
            | Self::Statement(_)
            | Self::Voucher(_)
            | Self::Session(_) => Code::InvalidStatement,
            Self::BlindingMismatch(_) => Code::BlindingMismatch,
            Self::Rejected(_) => Code::ProofRejected,
            Self::KeyMismatch => Code::KeyMismatch,
            Self::Proof(_)
            | Self::Key(_)
            | Self::Randomness(_)
            | Self::VerificationUnavailable(_) => Code::Unavailable,
            Self::Encoding(_) | Self::NonCanonicalOutput | Self::GeneratedProofRejected => {
                Code::Internal
            }
        }
    }
}

/// Public carriers of one authorization action, ready for its instruction.
#[derive(Clone, Debug)]
pub struct KaigiAuthorizationArtifactsV1 {
    /// Commitment to the private opening, stable within one participation.
    pub commitment: KaigiParticipantCommitment,
    /// Action-separated nullifier.
    pub nullifier: KaigiParticipantNullifier,
    /// Subject-specific pre-state digest for Join/Leave, global root for host actions.
    pub roster_root: Hash,
    /// Canonical Norito `OpenVerifyEnvelope`.
    pub proof: Vec<u8>,
}

/// Public carriers of one usage segment, ready for its instruction.
#[derive(Clone, Debug)]
pub struct KaigiUsageArtifactsV1 {
    /// Commitment to the complete usage context.
    pub usage_commitment: KaigiAuthorizationScalarV1,
    /// Canonical Norito `OpenVerifyEnvelope`.
    pub proof: Vec<u8>,
}

fn canonical_scalar(bytes: [u8; 32]) -> Result<KaigiAuthorizationScalarV1, KaigiClientErrorV1> {
    KaigiAuthorizationScalarV1::from_le_bytes(bytes).ok_or(KaigiClientErrorV1::NonCanonicalOutput)
}

/// Sample a uniform nonzero Pasta Fp blinding by rejection.
///
/// `fill` must draw from a cryptographically secure source. Store the result
/// under owner-only custody: leaving or ending a call needs the same opening.
///
/// # Errors
/// Returns [`KaigiClientErrorV1::Randomness`] if `fill` fails or the source
/// keeps producing values outside the field.
pub fn sample_kaigi_blinding_v1<E: std::fmt::Display>(
    mut fill: impl FnMut(&mut [u8; 32]) -> Result<(), E>,
) -> Result<Zeroizing<[u8; 32]>, KaigiClientErrorV1> {
    let mut candidate = Zeroizing::new([0_u8; 32]);
    for _ in 0..BLINDING_SAMPLE_ATTEMPTS {
        fill(&mut candidate).map_err(|error| KaigiClientErrorV1::Randomness(error.to_string()))?;
        // The modulus lies just above 2^254, so masking the top bit makes most
        // draws canonical while rejection keeps the result uniform over the field.
        candidate[31] &= 0x7f;
        let scalar = Option::<Scalar>::from(Scalar::from_repr(*candidate));
        if scalar.is_some_and(|value| !bool::from(value.is_zero())) {
            return Ok(candidate);
        }
    }
    Err(KaigiClientErrorV1::Randomness(
        "the random source never produced a canonical nonzero scalar".to_owned(),
    ))
}

/// Sample a blinding from the operating system's random source.
///
/// # Errors
/// Returns [`KaigiClientErrorV1::Randomness`] if the source fails.
pub fn generate_kaigi_blinding_v1() -> Result<Zeroizing<[u8; 32]>, KaigiClientErrorV1> {
    sample_kaigi_blinding_v1(|bytes| SysRng.try_fill_bytes(bytes))
}

/// Take one canonical nonzero blinding and clear the supplied bytes on every path.
///
/// # Errors
/// Fails unless the input is exactly 32 canonical nonzero Pasta Fp bytes.
pub fn take_kaigi_blinding_v1(
    bytes: &mut [u8],
) -> Result<KaigiAuthorizationWitnessV1, KaigiClientErrorV1> {
    let mut owned = Zeroizing::new([0; 32]);
    let exact = bytes.len() == owned.len();
    if exact {
        owned.copy_from_slice(bytes);
    }
    iroha_crypto::zeroize_value_for_confidential_discard(bytes);
    if !exact {
        return Err(KaigiClientErrorV1::Input(
            "blinding must contain exactly 32 canonical Pasta Fp bytes",
        ));
    }
    KaigiAuthorizationWitnessV1::take_blinding(&mut owned)
        .map_err(|_| KaigiClientErrorV1::Input("blinding must be canonical nonzero Pasta Fp"))
}

/// The complete pre-state an action needs, in addition to the identities and sequence.
/// Independent members can prove against the same call snapshot. Core still enforces
/// call status, the live capacity and the exact owner of each active commitment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KaigiAuthorizationStateV1 {
    /// The deterministic empty roster.
    HostCreate,
    /// The subject has no live commitment at this sequence.
    Join,
    /// The subject owns this exact live commitment at this sequence.
    Leave(KaigiAuthorizationScalarV1),
    /// The complete current roster root.
    HostEnd(Hash),
}

impl KaigiAuthorizationStateV1 {
    /// Select the pre-state from an authenticated record and original subject.
    ///
    /// # Errors
    /// Fails if a participant's standing does not permit the requested transition.
    pub fn from_record(
        record: &KaigiRecord,
        subject: &AccountId,
        action: KaigiAuthorizationActionV1,
    ) -> Result<Self, KaigiClientErrorV1> {
        match action {
            KaigiAuthorizationActionV1::HostCreate => Ok(Self::HostCreate),
            KaigiAuthorizationActionV1::HostEnd => Ok(Self::HostEnd(record.roster_root())),
            KaigiAuthorizationActionV1::Join => {
                record
                    .private_participation
                    .prepare_join(subject)
                    .map_err(|error| KaigiClientErrorV1::Context(error.to_string()))?;
                Ok(Self::Join)
            }
            KaigiAuthorizationActionV1::Leave => record
                .private_participation
                .entries()
                .iter()
                .find(|entry| entry.original_account() == subject)
                .and_then(|entry| entry.active_commitment())
                .map(Self::Leave)
                .ok_or_else(|| KaigiClientErrorV1::Context("missing live Kaigi commitment".into())),
        }
    }
}

// Each digest is a complete fixed-width input, including the network. The
// presence byte distinguishes a vacant slot from a valid zero commitment.
fn participation_root(
    [network, call, host, subject]: [&[u8; 32]; 4],
    sequence: u64,
    action: KaigiAuthorizationActionV1,
    active: Option<KaigiAuthorizationScalarV1>,
) -> Hash {
    Hash::new_from_chunks(&[
        b"iroha:kaigi:participation:v1\0",
        network,
        call,
        host,
        subject,
        &sequence.to_le_bytes(),
        &(action as u64).to_le_bytes(),
        &[u8::from(active.is_some())],
        active
            .as_ref()
            .map_or(&[][..], |value| value.as_bytes().as_slice()),
    ])
}

/// Project explicit ledger values into the authorization relation's public context.
///
/// # Errors
/// Fails if the identities cannot be framed, or if the role, sequence and action
/// are inconsistent with the relation.
pub fn kaigi_authorization_context_v1(
    network: NetworkId,
    call: &KaigiId,
    host: &AccountId,
    subject: &AccountId,
    sequence: u64,
    state: KaigiAuthorizationStateV1,
) -> Result<KaigiAuthorizationContextV1, KaigiClientErrorV1> {
    use KaigiAuthorizationActionV1 as Action;
    let identities = KaigiAuthorizationIdentitiesV1::new(network, call, host, subject)
        .map_err(KaigiClientErrorV1::Identity)?;
    let ids = [
        network.as_bytes(),
        identities.call_id.as_bytes(),
        identities.host_id.as_bytes(),
        identities.subject_id.as_bytes(),
    ];
    let (action, pre_roster_root) = match state {
        KaigiAuthorizationStateV1::HostCreate => {
            (Action::HostCreate, KaigiRecord::compute_roster_root(&[]))
        }
        KaigiAuthorizationStateV1::HostEnd(root) => (Action::HostEnd, root),
        KaigiAuthorizationStateV1::Join => (
            Action::Join,
            participation_root(ids, sequence, Action::Join, None),
        ),
        KaigiAuthorizationStateV1::Leave(stored) => (
            Action::Leave,
            participation_root(ids, sequence, Action::Leave, Some(stored)),
        ),
    };
    let context = KaigiAuthorizationContextV1 {
        network_id: *network.as_bytes(),
        call_id: identities.call_id.words(),
        host_id: identities.host_id.words(),
        subject_id: identities.subject_id.words(),
        participation_sequence: sequence,
        action,
        pre_roster_root: pre_roster_root.into(),
    };
    context
        .validate()
        .map_err(|error| KaigiClientErrorV1::Context(error.to_string()))?;
    Ok(context)
}

/// Compute the commitment a witness opens, without the cost of proving.
///
/// Clients compare this with the stored commitment so a wrong secret fails
/// locally, before any proof work or transaction fee.
///
/// # Errors
/// Fails if the context is invalid for the witness.
pub fn kaigi_authorization_commitment_v1(
    context: &KaigiAuthorizationContextV1,
    witness: &KaigiAuthorizationWitnessV1,
) -> Result<KaigiAuthorizationScalarV1, KaigiClientErrorV1> {
    let outputs = compute_authorization_v1(context, witness)
        .map_err(|error| KaigiClientErrorV1::Context(error.to_string()))?;
    canonical_scalar(outputs.commitment.to_repr())
}

/// Encode only a proof envelope accepted by the native verifier of its own relation.
fn encode_verified_envelope(
    envelope: &OpenVerifyEnvelope,
    relation: NativeRelationV1,
) -> Result<Vec<u8>, KaigiClientErrorV1> {
    let key = native_pipa_r::kaigi_verifying_key(relation)
        .map_err(|error| KaigiClientErrorV1::Key(error.to_string()))?;
    let encoded = norito::encode_canonical(envelope).map_err(KaigiClientErrorV1::Encoding)?;
    let proof = ProofBox::new(ZK_BACKEND_NATIVE_PIPA_R.to_owned(), encoded.clone());
    finish_verified_envelope(
        encoded,
        crate::verify_backend(ZK_BACKEND_NATIVE_PIPA_R, &proof, Some(&key)),
    )
}

// No proof bytes leave this module unless the verifier completed successfully.
// A local refusal stays distinct from a completed false verdict.
fn finish_verified_envelope(
    encoded: Vec<u8>,
    attempt: Result<bool, VerificationRefusal>,
) -> Result<Vec<u8>, KaigiClientErrorV1> {
    match attempt {
        Ok(true) => Ok(encoded),
        Ok(false) => Err(KaigiClientErrorV1::GeneratedProofRejected),
        Err(refusal) => Err(KaigiClientErrorV1::VerificationUnavailable(refusal)),
    }
}

/// Prove one authorization action, consuming its private witness.
///
/// # Errors
/// Fails on an invalid context, or if proving or local verification does not complete.
pub fn prove_kaigi_authorization_artifacts_v1(
    context: KaigiAuthorizationContextV1,
    witness: KaigiAuthorizationWitnessV1,
) -> Result<KaigiAuthorizationArtifactsV1, KaigiClientErrorV1> {
    let outputs = compute_authorization_v1(&context, &witness)
        .map_err(|error| KaigiClientErrorV1::Context(error.to_string()))?;
    let pre_roster_root = Hash::from_marked_bytes(context.pre_roster_root)
        .ok_or_else(|| KaigiClientErrorV1::Context("invalid Kaigi pre-state hash".into()))?;
    let envelope = native_pipa_r::prove_kaigi_authorization(context, witness)?;
    Ok(KaigiAuthorizationArtifactsV1 {
        commitment: KaigiParticipantCommitment {
            commitment: canonical_scalar(outputs.commitment.to_repr())?,
        },
        nullifier: KaigiParticipantNullifier {
            digest: canonical_scalar(outputs.nullifier.to_repr())?,
        },
        roster_root: pre_roster_root,
        proof: encode_verified_envelope(&envelope, NativeRelationV1::Authorization)?,
    })
}

/// Project explicit ledger values into the usage relation's public context.
///
/// # Errors
/// Fails if the identities cannot be framed or the metrics violate the relation.
pub fn kaigi_usage_context_v1(
    network: NetworkId,
    call: &KaigiId,
    host: &AccountId,
    pre_roster_root: &Hash,
    segment_index: u32,
    duration_ms: u64,
    billed_gas: u64,
) -> Result<KaigiUsageContextV1, KaigiClientErrorV1> {
    let identities = KaigiAuthorizationIdentitiesV1::new(network, call, host, host)
        .map_err(KaigiClientErrorV1::Identity)?;
    let context = KaigiUsageContextV1 {
        network_id: *network.as_bytes(),
        call_id: identities.call_id.words(),
        host_id: identities.host_id.words(),
        pre_roster_root: (*pre_roster_root).into(),
        segment_index,
        duration_ms,
        billed_gas,
    };
    context
        .validate()
        .map_err(|error| KaigiClientErrorV1::Context(error.to_string()))?;
    Ok(context)
}

/// Compute the host commitment a usage witness opens, without the cost of proving.
///
/// # Errors
/// Fails if the context is invalid for the witness.
pub fn kaigi_usage_host_commitment_v1(
    context: &KaigiUsageContextV1,
    witness: &KaigiAuthorizationWitnessV1,
) -> Result<KaigiAuthorizationScalarV1, KaigiClientErrorV1> {
    let outputs = compute_usage_v1(context, witness)
        .map_err(|error| KaigiClientErrorV1::Context(error.to_string()))?;
    canonical_scalar(outputs.host_commitment.to_repr())
}

/// Prove one usage segment, consuming the host's private witness.
///
/// # Errors
/// Fails on an invalid context, or if proving or local verification does not complete.
pub fn prove_kaigi_usage_artifacts_v1(
    context: KaigiUsageContextV1,
    witness: KaigiAuthorizationWitnessV1,
) -> Result<KaigiUsageArtifactsV1, KaigiClientErrorV1> {
    let outputs = compute_usage_v1(&context, &witness)
        .map_err(|error| KaigiClientErrorV1::Context(error.to_string()))?;
    let envelope = native_pipa_r::prove_kaigi_usage(context, witness)?;
    Ok(KaigiUsageArtifactsV1 {
        usage_commitment: canonical_scalar(outputs.usage_commitment.to_repr())?,
        proof: encode_verified_envelope(&envelope, NativeRelationV1::Usage)?,
    })
}

/// Hashes of the authorization and usage verifying keys of this build, in that order.
///
/// A client compares them with the keys its network's certified ZK policy selects.
///
/// # Errors
/// Fails if a compiled key cannot be prepared.
pub fn kaigi_verifying_key_hashes_v1() -> Result<[[u8; 32]; 2], KaigiClientErrorV1> {
    let hash = |relation| {
        native_pipa_r::kaigi_verifying_key(relation)
            .map(|key| hash_vk(&key))
            .map_err(|error| KaigiClientErrorV1::Key(error.to_string()))
    };
    Ok([
        hash(NativeRelationV1::Authorization)?,
        hash(NativeRelationV1::Usage)?,
    ])
}

fn verifying_key_registration(
    kind: NativeRelationV1,
    name: &str,
) -> Result<(VerifyingKeyId, VerifyingKeyRecord), KaigiClientErrorV1> {
    let carrier = native_pipa_r::kaigi_verifying_key(kind)
        .map_err(|error| KaigiClientErrorV1::Key(error.to_string()))?;
    let mut record = VerifyingKeyRecord::new(
        1,
        kind.circuit_id(),
        BackendTag::NativePipaRPasta,
        "vesta",
        Hash::new(native_pipa_r::public_schema(kind.into())).into(),
        hash_vk(&carrier),
    );
    record.vk_len = u32::try_from(carrier.bytes.len())
        .map_err(|_| KaigiClientErrorV1::Key("key length exceeds u32".to_owned()))?;
    record.max_proof_bytes = KAIGI_MAX_PROOF_BYTES_V1;
    record.gas_schedule_id = Some("native_pipa_r_default".to_owned());
    record.key = Some(carrier);
    record.status = ConfidentialStatus::Active;
    name.clone_into(&mut record.namespace);
    Ok((VerifyingKeyId::new(ZK_BACKEND_NATIVE_PIPA_R, name), record))
}

/// Active registry records of the authorization and usage verifying keys, in that order.
///
/// A chain enables private calls by installing these in genesis and selecting them
/// through its committed ZK validity policy; the default executor refuses registration
/// after genesis until a governed verifying-key lifecycle exists.
///
/// # Errors
/// Fails if a compiled key cannot be prepared.
pub fn kaigi_verifying_key_registrations_v1()
-> Result<[(VerifyingKeyId, VerifyingKeyRecord); 2], KaigiClientErrorV1> {
    Ok([
        verifying_key_registration(
            NativeRelationV1::Authorization,
            KAIGI_AUTHORIZATION_VK_NAME_V1,
        )?,
        verifying_key_registration(NativeRelationV1::Usage, KAIGI_USAGE_VK_NAME_V1)?,
    ])
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_crypto::{Algorithm, HashOf, KeyPair};
    use std::convert::Infallible;

    fn account(seed: u8) -> AccountId {
        AccountId::new(
            KeyPair::from_seed(vec![seed; 32], Algorithm::Ed25519)
                .public_key()
                .clone(),
        )
    }

    fn network() -> NetworkId {
        NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new([7; 32])))
    }

    fn call() -> KaigiId {
        norito::json::from_str(r#"{"domain_id":"kaigi.universal","call_name":"client-proof"}"#)
            .unwrap()
    }

    fn witness(seed: u8) -> KaigiAuthorizationWitnessV1 {
        let mut bytes = [0_u8; 32];
        bytes[0] = seed;
        KaigiAuthorizationWitnessV1::take_blinding(&mut bytes).unwrap()
    }

    fn verifies(proof: &[u8]) -> bool {
        let [(_, authorization), (_, usage)] = kaigi_verifying_key_registrations_v1().unwrap();
        let proof_box = ProofBox::new(ZK_BACKEND_NATIVE_PIPA_R.to_owned(), proof.to_vec());
        [authorization, usage].into_iter().any(|record| {
            crate::verify_backend(ZK_BACKEND_NATIVE_PIPA_R, &proof_box, record.key.as_ref())
                .unwrap_or(false)
        })
    }

    #[test]
    fn sampled_blindings_are_canonical_nonzero_witnesses() {
        let mut counter = 0_u8;
        for _ in 0..16 {
            let sampled = sample_kaigi_blinding_v1(|bytes| {
                counter = counter.wrapping_add(0x5b);
                bytes.fill(counter);
                Ok::<(), Infallible>(())
            })
            .unwrap();
            let mut copy = *sampled;
            KaigiAuthorizationWitnessV1::take_blinding(&mut copy).unwrap();
        }
    }

    #[test]
    fn sampling_rejects_zero_and_reports_a_broken_source() {
        let mut draws = 0;
        let sampled = sample_kaigi_blinding_v1(|bytes| {
            draws += 1;
            *bytes = [0; 32];
            if draws == 3 {
                bytes[0] = 1;
            }
            Ok::<(), Infallible>(())
        })
        .unwrap();
        assert_eq!(draws, 3);
        assert_eq!(sampled[0], 1);
        assert!(matches!(
            sample_kaigi_blinding_v1(|bytes| {
                *bytes = [0; 32];
                Ok::<(), Infallible>(())
            }),
            Err(KaigiClientErrorV1::Randomness(_))
        ));
        assert!(matches!(
            sample_kaigi_blinding_v1(|_| Err("no entropy")),
            Err(KaigiClientErrorV1::Randomness(message)) if message == "no entropy"
        ));
    }

    #[test]
    fn generated_blindings_are_distinct_canonical_witnesses() {
        let first = generate_kaigi_blinding_v1().unwrap();
        let second = generate_kaigi_blinding_v1().unwrap();
        assert_ne!(*first, *second);
        for blinding in [first, second] {
            let mut copy = *blinding;
            take_kaigi_blinding_v1(&mut copy).unwrap();
        }
    }

    #[test]
    fn taking_a_blinding_clears_valid_invalid_and_wrong_length_buffers() {
        let mut valid = [0; 32];
        valid[0] = 1;
        let witness = take_kaigi_blinding_v1(&mut valid).unwrap();
        assert_eq!(valid, [0; 32]);
        assert!(!format!("{witness:?}").contains("[1,"));
        for mut invalid in [
            vec![0; 32],
            vec![0xff; 32],
            vec![1; 31],
            vec![1; 33],
            vec![],
        ] {
            let error = take_kaigi_blinding_v1(&mut invalid).unwrap_err();
            assert_eq!(error.code(), KaigiClientErrorCodeV1::InvalidInput);
            assert!(invalid.iter().all(|&byte| byte == 0));
        }
    }

    #[test]
    fn only_completed_native_success_returns_the_original_encoded_envelope() {
        let bytes = vec![17, 29, 43];
        let pointer = bytes.as_ptr();
        let complete = finish_verified_envelope(bytes, Ok(true)).unwrap();
        assert_eq!(complete, [17, 29, 43]);
        assert_eq!(complete.as_ptr(), pointer);
        let false_verdict = finish_verified_envelope(vec![17, 29, 43], Ok(false)).unwrap_err();
        assert_eq!(false_verdict.code(), KaigiClientErrorCodeV1::Internal);
        assert_eq!(
            false_verdict.to_string(),
            "generated Kaigi proof failed canonical native verification"
        );
    }

    #[test]
    fn actual_decoder_refusal_cannot_become_a_false_verdict_or_return_proof_bytes() {
        let frame = norito::encode_canonical(&vec![1_u8; 32]).unwrap();
        let limits = norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, 0, usize::MAX);
        let attempt = norito::with_decode_limits_scope(limits, || {
            norito::core::classify_decode_attempt(|| norito::decode_canonical::<Vec<u8>>(&frame))
        })
        .unwrap_err();
        let refusal =
            VerificationRefusal::from_decode_refusal(attempt.into_local_refusal().unwrap());
        let error = finish_verified_envelope(vec![17, 29, 43], Err(refusal)).unwrap_err();
        assert_eq!(error.code(), KaigiClientErrorCodeV1::Unavailable);
        let text = error.to_string();
        assert!(text.starts_with("native_verification_unavailable:"));
        assert!(!text.contains("failed canonical native verification"));
        assert_eq!(
            norito::decode_canonical::<Vec<u8>>(&frame).unwrap(),
            vec![1_u8; 32]
        );
    }

    #[test]
    fn generated_envelope_verification_fails_closed_without_returning_bytes() {
        let relation = NativeRelationV1::Authorization;
        let key = native_pipa_r::kaigi_verifying_key(relation).unwrap();
        let envelope = OpenVerifyEnvelope {
            backend: BackendTag::NativePipaRPasta,
            circuit_id: relation.circuit_id().to_owned(),
            vk_hash: hash_vk(&key),
            public_inputs: native_pipa_r::public_schema(relation.into()).to_vec(),
            proof_bytes: Vec::new(),
            aux: Vec::new(),
        };
        assert!(matches!(
            encode_verified_envelope(&envelope, relation),
            Err(KaigiClientErrorV1::GeneratedProofRejected)
        ));
    }

    #[test]
    fn membership_root_binds_every_original_identity_and_the_exact_live_opening() {
        use KaigiAuthorizationActionV1::{Join, Leave};
        let ids = [&[1; 32], &[2; 32], &[3; 32], &[4; 32]];
        let vacant = participation_root(ids, 5, Join, None);
        let zero = KaigiAuthorizationScalarV1::default();
        let live = participation_root(ids, 5, Leave, Some(zero));
        // Independent BLAKE2b-256 vectors with the Iroha hash marker.
        assert_eq!(
            hex::encode(vacant.as_ref()),
            "8a23d1851dd077206fa7a9eed76bb983e5a5ce25b88e71147b0914936d379f15"
        );
        assert_eq!(
            hex::encode(live.as_ref()),
            "1f202a6e00d073a77cc9f57ae410f333bd5d07fb7372b77f66baa9efe0f976fd"
        );
        for index in 0..4 {
            let mut changed = ids;
            changed[index] = &[9; 32];
            assert_ne!(participation_root(changed, 5, Join, None), vacant);
        }
        assert_ne!(participation_root(ids, 6, Join, None), vacant);
        assert_ne!(participation_root(ids, 5, Leave, None), vacant);
        assert_ne!(participation_root(ids, 5, Leave, None), live);
        assert_ne!(
            participation_root(
                ids,
                5,
                Leave,
                KaigiAuthorizationScalarV1::from_le_bytes([1; 32])
            ),
            live
        );
    }

    #[test]
    fn record_projection_tracks_one_subject_across_other_roster_changes() {
        use KaigiAuthorizationActionV1::{Join, Leave};
        use iroha_data_model::kaigi::{KaigiPrivacyMode, KaigiRoomPolicy, NewKaigi};
        let host = account(1);
        let subject = account(2);
        let mut template = NewKaigi::with_defaults(call(), host);
        template.privacy_mode = KaigiPrivacyMode::ZkRosterV1;
        template.room_policy = KaigiRoomPolicy::Public;
        let mut record = KaigiRecord::from_new(&template, 0);
        let project = |record: &KaigiRecord, action| {
            KaigiAuthorizationStateV1::from_record(record, &subject, action)
        };
        assert_eq!(
            project(&record, Join).unwrap(),
            KaigiAuthorizationStateV1::Join
        );
        assert!(project(&record, Leave).is_err());
        let stored = KaigiAuthorizationScalarV1::default();
        record
            .private_participation
            .commit_join(&subject, 1, stored)
            .unwrap();
        record.push_commitment(KaigiParticipantCommitment { commitment: stored });
        assert!(project(&record, Join).is_err());
        let before = project(&record, Leave).unwrap();
        assert_eq!(before, KaigiAuthorizationStateV1::Leave(stored));
        let other = KaigiAuthorizationScalarV1::from_le_bytes([1; 32]).unwrap();
        record
            .private_participation
            .commit_join(&account(3), 1, other)
            .unwrap();
        record.push_commitment(KaigiParticipantCommitment { commitment: other });
        assert_eq!(project(&record, Leave).unwrap(), before);
    }

    #[test]
    fn host_lifecycle_artifacts_verify_and_bind_the_stored_opening() {
        let host = account(1);
        let empty_root = KaigiRecord::compute_roster_root(&[]);
        let create = kaigi_authorization_context_v1(
            network(),
            &call(),
            &host,
            &host,
            0,
            KaigiAuthorizationStateV1::HostCreate,
        )
        .unwrap();
        let created = prove_kaigi_authorization_artifacts_v1(create, witness(9)).unwrap();
        assert_eq!(created.roster_root, empty_root);
        assert!(verifies(&created.proof));
        assert_eq!(
            kaigi_authorization_commitment_v1(&create, &witness(9)).unwrap(),
            created.commitment.commitment
        );
        // A different secret produces a different opening, which clients detect locally.
        assert_ne!(
            kaigi_authorization_commitment_v1(&create, &witness(10)).unwrap(),
            created.commitment.commitment
        );
        let usage =
            kaigi_usage_context_v1(network(), &call(), &host, &empty_root, 0, 1_200, 345).unwrap();
        assert_eq!(
            kaigi_usage_host_commitment_v1(&usage, &witness(9)).unwrap(),
            created.commitment.commitment
        );
        let used = prove_kaigi_usage_artifacts_v1(usage, witness(9)).unwrap();
        assert!(verifies(&used.proof));
    }

    #[test]
    fn inconsistent_roles_fail_before_any_proving() {
        let host = account(1);
        let root = KaigiRecord::compute_roster_root(&[]);
        for (subject, sequence, action) in [
            (account(2), 0, KaigiAuthorizationStateV1::HostCreate),
            (account(2), 0, KaigiAuthorizationStateV1::Join),
            (host.clone(), 1, KaigiAuthorizationStateV1::Join),
            (host.clone(), 1, KaigiAuthorizationStateV1::HostEnd(root)),
        ] {
            assert!(matches!(
                kaigi_authorization_context_v1(
                    network(),
                    &call(),
                    &host,
                    &subject,
                    sequence,
                    action,
                ),
                Err(KaigiClientErrorV1::Context(_))
            ));
        }
        assert!(matches!(
            kaigi_usage_context_v1(network(), &call(), &host, &root, 0, 0, 1),
            Err(KaigiClientErrorV1::Context(_))
        ));
    }

    #[test]
    fn registrations_select_the_two_distinct_compiled_keys() {
        let [(authorization_id, authorization), (usage_id, usage)] =
            kaigi_verifying_key_registrations_v1().unwrap();
        assert_eq!(authorization_id.name, KAIGI_AUTHORIZATION_VK_NAME_V1);
        assert_eq!(usage_id.name, KAIGI_USAGE_VK_NAME_V1);
        assert_ne!(authorization.commitment, usage.commitment);
        assert_eq!(
            kaigi_verifying_key_hashes_v1().unwrap(),
            [authorization.commitment, usage.commitment]
        );
        for record in [&authorization, &usage] {
            assert_eq!(record.status, ConfidentialStatus::Active);
            assert!(record.max_proof_bytes > 0 && record.gas_schedule_id.is_some());
            assert_eq!(
                record.vk_len as usize,
                record.key.as_ref().unwrap().bytes.len()
            );
        }
    }
}
