//! One canonical public statement for every private Kaigi action.
//!
//! An SDK encodes certified call state as a [`KaigiStatementV1`] frame. Deriving,
//! proving and verifying all start from that frame, so no SDK assembles circuit
//! inputs. The byte functions are the complete contract of the native boundaries.

use super::{
    KaigiAuthorizationContextV1, KaigiAuthorizationStateV1, KaigiAuthorizationWitnessV1,
    KaigiClientErrorV1, KaigiUsageContextV1, canonical_scalar, kaigi_authorization_context_v1,
    kaigi_usage_context_v1, prove_kaigi_authorization_artifacts_v1, prove_kaigi_usage_artifacts_v1,
    take_kaigi_blinding_v1,
};
use crate::{ZK_BACKEND_NATIVE_PIPA_R, hash_vk, native_pipa_r, verify_backend};
use ff::PrimeField as _;
use iroha_crypto::Hash;
use iroha_data_model::{
    NetworkId,
    account::AccountId,
    kaigi::{KaigiId, scalar::KaigiAuthorizationScalarV1},
    proof::ProofBox,
    zk::OpenVerifyEnvelope,
};
use kaigi_zk::{
    Scalar,
    authorization_v1::{
        KAIGI_AUTHORIZATION_INSTANCE_ROWS_V1, KaigiAuthorizationOutputsV1,
        KaigiAuthorizationPublicInputsV1, compute_authorization_v1,
    },
    native::NativeRelationV1,
    usage_v1::{KaigiUsageOutputsV1, KaigiUsagePublicInputsV1, compute_usage_v1},
};

/// Largest accepted statement frame. Every name in it is at most 255 bytes.
pub const KAIGI_STATEMENT_MAX_BYTES_V1: usize = 4 * 1024;
/// Fixed width of [`KaigiStatementOutputsV1`].
pub const KAIGI_OUTPUTS_BYTES_V1: usize = 96;
/// Largest accepted artifact: the outputs and one governed proof envelope.
pub const KAIGI_ARTIFACTS_MAX_BYTES_V1: usize =
    KAIGI_OUTPUTS_BYTES_V1 + super::KAIGI_MAX_PROOF_BYTES_V1 as usize;

/// One private Kaigi action and every public value its proof binds.
///
/// Fields come from certified call state. A stored commitment is present wherever
/// the call already has one, so a wrong secret fails before any proof work.
#[derive(Clone, Debug, PartialEq, Eq, norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_core_zk::kaigi_client_v1::KaigiStatementV1")]
pub struct KaigiStatementV1 {
    /// Exact network that executes the instruction.
    pub network_id: NetworkId,
    /// Call the action belongs to.
    pub call_id: KaigiId,
    /// Original host account of the call.
    pub host_id: AccountId,
    /// Action and its pre-state.
    pub action: KaigiStatementActionV1,
}

/// The five private actions with the state each one binds.
#[derive(Clone, Debug, PartialEq, Eq, norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_core_zk::kaigi_client_v1::KaigiStatementActionV1")]
pub enum KaigiStatementActionV1 {
    /// Create the call with an empty roster.
    HostCreate,
    /// Join at the next ledger-owned participation sequence.
    Join {
        /// Original account of the participant.
        subject_id: AccountId,
        /// Next participation sequence, at least one.
        participation_sequence: u64,
    },
    /// Leave the participation that owns the stored commitment.
    Leave {
        /// Original account of the participant.
        subject_id: AccountId,
        /// Current participation sequence.
        participation_sequence: u64,
        /// Commitment stored when the participant joined.
        active_commitment: KaigiAuthorizationScalarV1,
    },
    /// End the call as its host.
    HostEnd {
        /// Digest the ledger requires from the host: the current roster root of a call kept as
        /// a `KaigiRecord`, or the constant instance hash of a typed call.
        authorization_root: Hash,
        /// Commitment stored when the call was created.
        host_commitment: KaigiAuthorizationScalarV1,
    },
    /// Record the next usage segment as the host.
    Usage {
        /// Digest the ledger requires from the host: the current roster root of a call kept as
        /// a `KaigiRecord`, or the constant instance hash of a typed call.
        authorization_root: Hash,
        /// Number of segments already recorded.
        segment_index: u32,
        /// Nonzero segment duration in milliseconds.
        duration_ms: u64,
        /// Gas billed for the segment.
        billed_gas: u64,
        /// Commitment stored when the call was created.
        host_commitment: KaigiAuthorizationScalarV1,
    },
}

/// Public values that accompany a proof in its instruction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KaigiStatementOutputsV1 {
    /// Commitment the private blinding opens: the participant's, or the host's.
    pub commitment: KaigiAuthorizationScalarV1,
    /// Action nullifier, or the usage commitment of a usage segment.
    pub nullifier: KaigiAuthorizationScalarV1,
    /// Pre-state digest: a participation digest for join and leave, the empty roster root for
    /// create, else the authorization root.
    pub pre_roster_root: Hash,
}

/// Outputs and the verified canonical `OpenVerifyEnvelope` of one statement.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KaigiStatementArtifactsV1 {
    /// Public values of the statement.
    pub outputs: KaigiStatementOutputsV1,
    /// Canonical Norito proof envelope.
    pub proof: Vec<u8>,
}

enum Context {
    Authorization(KaigiAuthorizationContextV1),
    Usage(KaigiUsageContextV1),
}

impl Context {
    fn relation(&self) -> NativeRelationV1 {
        match self {
            Self::Authorization(_) => NativeRelationV1::Authorization,
            Self::Usage(_) => NativeRelationV1::Usage,
        }
    }

    fn pre_roster_root(&self) -> Result<Hash, KaigiClientErrorV1> {
        let bytes = match self {
            Self::Authorization(context) => context.pre_roster_root,
            Self::Usage(context) => context.pre_roster_root,
        };
        Hash::from_marked_bytes(bytes)
            .ok_or_else(|| KaigiClientErrorV1::Context("invalid Kaigi pre-state hash".into()))
    }

    /// The exact public column of a proof with these outputs. The authorization
    /// scalar is the one row only the prover knows, so it comes from the proof.
    fn matches(&self, outputs: &KaigiStatementOutputsV1, column: &[Scalar]) -> bool {
        let scalar = |value: KaigiAuthorizationScalarV1| {
            Option::<Scalar>::from(Scalar::from_repr(value.to_le_bytes()))
        };
        let (Some(commitment), Some(nullifier)) =
            (scalar(outputs.commitment), scalar(outputs.nullifier))
        else {
            return false;
        };
        match self {
            Self::Authorization(context) => {
                column.len() == KAIGI_AUTHORIZATION_INSTANCE_ROWS_V1
                    && KaigiAuthorizationPublicInputsV1 {
                        context: *context,
                        outputs: KaigiAuthorizationOutputsV1 {
                            commitment,
                            nullifier,
                            authorization: column[KAIGI_AUTHORIZATION_INSTANCE_ROWS_V1 - 1],
                        },
                    }
                    .instance()
                    .as_slice()
                        == column
            }
            Self::Usage(context) => {
                KaigiUsagePublicInputsV1 {
                    context: *context,
                    outputs: KaigiUsageOutputsV1 {
                        host_commitment: commitment,
                        usage_commitment: nullifier,
                    },
                }
                .instance()
                .as_slice()
                    == column
            }
        }
    }
}

impl KaigiStatementV1 {
    /// Decode one exact canonical frame of bounded size.
    ///
    /// # Errors
    /// Fails on an oversized, malformed or non-canonical frame.
    pub fn from_frame(frame: &[u8]) -> Result<Self, KaigiClientErrorV1> {
        if frame.is_empty() || frame.len() > KAIGI_STATEMENT_MAX_BYTES_V1 {
            return Err(KaigiClientErrorV1::Input(
                "Kaigi statement frame must contain 1..4096 bytes",
            ));
        }
        norito::decode_canonical(frame).map_err(KaigiClientErrorV1::Statement)
    }

    /// Encode the canonical frame.
    ///
    /// # Errors
    /// Fails if the frame cannot be encoded.
    pub fn to_frame(&self) -> Result<Vec<u8>, KaigiClientErrorV1> {
        norito::encode_canonical(self).map_err(KaigiClientErrorV1::Encoding)
    }

    fn context(&self) -> Result<Context, KaigiClientErrorV1> {
        use KaigiStatementActionV1 as Action;
        let authorization = |subject: &AccountId, sequence, state| {
            kaigi_authorization_context_v1(
                self.network_id,
                &self.call_id,
                &self.host_id,
                subject,
                sequence,
                state,
            )
            .map(Context::Authorization)
        };
        match &self.action {
            Action::HostCreate => {
                authorization(&self.host_id, 0, KaigiAuthorizationStateV1::HostCreate)
            }
            Action::Join {
                subject_id,
                participation_sequence,
            } => authorization(
                subject_id,
                *participation_sequence,
                KaigiAuthorizationStateV1::Join,
            ),
            Action::Leave {
                subject_id,
                participation_sequence,
                active_commitment,
            } => authorization(
                subject_id,
                *participation_sequence,
                KaigiAuthorizationStateV1::Leave(*active_commitment),
            ),
            Action::HostEnd {
                authorization_root, ..
            } => authorization(
                &self.host_id,
                0,
                KaigiAuthorizationStateV1::HostEnd(*authorization_root),
            ),
            Action::Usage {
                authorization_root,
                segment_index,
                duration_ms,
                billed_gas,
                ..
            } => kaigi_usage_context_v1(
                self.network_id,
                &self.call_id,
                &self.host_id,
                authorization_root,
                *segment_index,
                *duration_ms,
                *billed_gas,
            )
            .map(Context::Usage),
        }
    }

    /// Name and value of the commitment the call already stores for this action.
    fn stored_commitment(&self) -> Option<(&'static str, KaigiAuthorizationScalarV1)> {
        match &self.action {
            KaigiStatementActionV1::HostCreate | KaigiStatementActionV1::Join { .. } => None,
            KaigiStatementActionV1::Leave {
                active_commitment, ..
            } => Some(("activeCommitment", *active_commitment)),
            KaigiStatementActionV1::HostEnd {
                host_commitment, ..
            }
            | KaigiStatementActionV1::Usage {
                host_commitment, ..
            } => Some(("hostCommitment", *host_commitment)),
        }
    }
}

impl KaigiStatementOutputsV1 {
    /// Concatenate the commitment, the nullifier and the pre-state digest.
    #[must_use]
    pub fn to_bytes(self) -> [u8; KAIGI_OUTPUTS_BYTES_V1] {
        let mut bytes = [0; KAIGI_OUTPUTS_BYTES_V1];
        bytes[..32].copy_from_slice(self.commitment.as_bytes());
        bytes[32..64].copy_from_slice(self.nullifier.as_bytes());
        bytes[64..].copy_from_slice(self.pre_roster_root.as_ref());
        bytes
    }

    fn from_bytes(bytes: &[u8; KAIGI_OUTPUTS_BYTES_V1]) -> Option<Self> {
        let ([commitment, nullifier, root], []) = bytes.as_chunks::<32>() else {
            return None;
        };
        Some(Self {
            commitment: KaigiAuthorizationScalarV1::from_le_bytes(*commitment)?,
            nullifier: KaigiAuthorizationScalarV1::from_le_bytes(*nullifier)?,
            pre_roster_root: Hash::from_marked_bytes(*root)?,
        })
    }
}

impl KaigiStatementArtifactsV1 {
    /// Concatenate the fixed-width outputs and the proof envelope.
    #[must_use]
    pub fn to_bytes(&self) -> Vec<u8> {
        [self.outputs.to_bytes().as_slice(), &self.proof].concat()
    }

    /// Split the outputs from the proof envelope.
    ///
    /// # Errors
    /// Rejects a missing envelope, an oversized input or a non-canonical output.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, KaigiClientErrorV1> {
        let (outputs, proof) = bytes
            .split_first_chunk::<KAIGI_OUTPUTS_BYTES_V1>()
            .filter(|(_, proof)| !proof.is_empty() && bytes.len() <= KAIGI_ARTIFACTS_MAX_BYTES_V1)
            .ok_or(KaigiClientErrorV1::Rejected(
                "artifacts need three 32-byte outputs and one bounded envelope",
            ))?;
        let outputs = KaigiStatementOutputsV1::from_bytes(outputs).ok_or(
            KaigiClientErrorV1::Rejected("artifacts contain a non-canonical output"),
        )?;
        Ok(Self {
            outputs,
            proof: proof.to_vec(),
        })
    }
}

/// Compute the public outputs of a statement without proving it.
///
/// # Errors
/// Fails on an invalid statement, or if the witness does not open the stored commitment.
pub fn derive_kaigi_statement_v1(
    statement: &KaigiStatementV1,
    witness: &KaigiAuthorizationWitnessV1,
) -> Result<KaigiStatementOutputsV1, KaigiClientErrorV1> {
    let context = statement.context()?;
    let [commitment, nullifier] = match &context {
        Context::Authorization(context) => {
            let [commitment, nullifier, _] = compute_authorization_v1(context, witness)
                .map_err(|error| KaigiClientErrorV1::Context(error.to_string()))?
                .canonical_bytes();
            [commitment, nullifier]
        }
        Context::Usage(context) => compute_usage_v1(context, witness)
            .map_err(|error| KaigiClientErrorV1::Context(error.to_string()))?
            .canonical_bytes(),
    };
    let outputs = KaigiStatementOutputsV1 {
        commitment: canonical_scalar(commitment)?,
        nullifier: canonical_scalar(nullifier)?,
        pre_roster_root: context.pre_roster_root()?,
    };
    match statement.stored_commitment() {
        Some((name, stored)) if stored != outputs.commitment => {
            Err(KaigiClientErrorV1::BlindingMismatch(name))
        }
        _ => Ok(outputs),
    }
}

/// Prove a statement, consuming its private witness. The proof has passed local
/// native verification when this returns.
///
/// # Errors
/// Fails on an invalid statement, a witness that does not open the stored
/// commitment, or if proving or local verification does not complete.
pub fn prove_kaigi_statement_v1(
    statement: &KaigiStatementV1,
    witness: KaigiAuthorizationWitnessV1,
) -> Result<KaigiStatementArtifactsV1, KaigiClientErrorV1> {
    let outputs = derive_kaigi_statement_v1(statement, &witness)?;
    let proof = match statement.context()? {
        Context::Authorization(context) => {
            prove_kaigi_authorization_artifacts_v1(context, witness)?.proof
        }
        Context::Usage(context) => prove_kaigi_usage_artifacts_v1(context, witness)?.proof,
    };
    Ok(KaigiStatementArtifactsV1 { outputs, proof })
}

/// Verify a proof against its public statement under a pinned verifying-key hash.
///
/// The hash comes from the network's certified ZK policy. Success means that the
/// envelope proves exactly this statement and these outputs. Call state, sequence
/// ownership and nullifier freshness remain Core's decision.
///
/// # Errors
/// Separates a foreign key, a completed rejection and a verification that could
/// not complete.
pub fn verify_kaigi_statement_v1(
    statement: &KaigiStatementV1,
    artifacts: &KaigiStatementArtifactsV1,
    pinned_key_hash: &[u8; 32],
) -> Result<(), KaigiClientErrorV1> {
    let context = statement.context()?;
    let key = native_pipa_r::kaigi_verifying_key(context.relation())
        .map_err(|error| KaigiClientErrorV1::Key(error.to_string()))?;
    if hash_vk(&key) != *pinned_key_hash {
        return Err(KaigiClientErrorV1::KeyMismatch);
    }
    let outputs = &artifacts.outputs;
    if outputs.pre_roster_root != context.pre_roster_root()? {
        return Err(KaigiClientErrorV1::Rejected(
            "pre-state digest differs from the statement",
        ));
    }
    if statement
        .stored_commitment()
        .is_some_and(|(_, stored)| stored != outputs.commitment)
    {
        return Err(KaigiClientErrorV1::Rejected(
            "commitment differs from the one the call stores",
        ));
    }
    let proof = ProofBox::new(ZK_BACKEND_NATIVE_PIPA_R.to_owned(), artifacts.proof.clone());
    if !verify_backend(ZK_BACKEND_NATIVE_PIPA_R, &proof, Some(&key))
        .map_err(KaigiClientErrorV1::VerificationUnavailable)?
    {
        return Err(KaigiClientErrorV1::Rejected(
            "envelope failed native verification",
        ));
    }
    let rejected = KaigiClientErrorV1::Rejected("envelope proves a different statement");
    let Ok(envelope) = norito::decode_canonical::<OpenVerifyEnvelope>(&artifacts.proof) else {
        return Err(rejected);
    };
    match native_pipa_r::public_instances(ZK_BACKEND_NATIVE_PIPA_R, &envelope).as_deref() {
        Ok([column]) if context.matches(outputs, column) => Ok(()),
        _ => Err(rejected),
    }
}

/// Byte form of [`derive_kaigi_statement_v1`]. The blinding is always cleared.
///
/// # Errors
/// As [`derive_kaigi_statement_v1`], and on an invalid frame or blinding.
pub fn derive_kaigi_outputs_bytes_v1(
    statement: &[u8],
    blinding: &mut [u8],
) -> Result<[u8; KAIGI_OUTPUTS_BYTES_V1], KaigiClientErrorV1> {
    let witness = take_kaigi_blinding_v1(blinding)?;
    derive_kaigi_statement_v1(&KaigiStatementV1::from_frame(statement)?, &witness)
        .map(KaigiStatementOutputsV1::to_bytes)
}

/// Byte form of [`prove_kaigi_statement_v1`]. The blinding is always cleared.
///
/// # Errors
/// As [`prove_kaigi_statement_v1`], and on an invalid frame or blinding.
pub fn prove_kaigi_artifacts_bytes_v1(
    statement: &[u8],
    blinding: &mut [u8],
) -> Result<Vec<u8>, KaigiClientErrorV1> {
    let witness = take_kaigi_blinding_v1(blinding)?;
    prove_kaigi_statement_v1(&KaigiStatementV1::from_frame(statement)?, witness)
        .map(|artifacts| artifacts.to_bytes())
}

/// Byte form of [`verify_kaigi_statement_v1`].
///
/// # Errors
/// As [`verify_kaigi_statement_v1`], and on an invalid frame, artifact or key hash.
pub fn verify_kaigi_artifacts_bytes_v1(
    statement: &[u8],
    artifacts: &[u8],
    pinned_key_hash: &[u8],
) -> Result<(), KaigiClientErrorV1> {
    let pinned_key_hash: &[u8; 32] = pinned_key_hash.try_into().map_err(|_| {
        KaigiClientErrorV1::Input("pinned verifying-key hash must contain exactly 32 bytes")
    })?;
    verify_kaigi_statement_v1(
        &KaigiStatementV1::from_frame(statement)?,
        &KaigiStatementArtifactsV1::from_bytes(artifacts)?,
        pinned_key_hash,
    )
}

#[cfg(test)]
#[path = "statement_tests.rs"]
mod tests;
