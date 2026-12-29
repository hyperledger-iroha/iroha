//! Canonical first-release privacy governance and proof-admission handlers.
//!
//! Governance checks and all deterministic validation precede storage writes.
//! Proof admission is added only through the exhaustive native verifier
//! boundary; there is deliberately no generic or opaque fallback verifier.

use std::collections::BTreeSet;

use iroha_data_model::{
    isi::{
        error::{InstructionExecutionError as Error, InvalidParameterError},
        privacy::{
            BootstrapPrivacyOrchardPoolV1, BootstrapPrivacyPgcAccountsV1,
            BootstrapPrivacyProofManagedPoolV1, BootstrapPrivacyZkAmsRegistryV1,
            PublishPrivacyRootV1, RegisterPrivacyBootleLanternIssuerPolicyV1,
            RegisterPrivacyProtocolActivationV1, RegisterPrivacyVegaIssuerV1,
            RegisterPrivacyZkAcePolicyV1, RegisterPrivacyZkX509CertificatePolicyV1,
            RegisterPrivacyZkX509CrlV1, RegisterPrivacyZkX509TrustAnchorV1,
            RevokePrivacyBootleLanternIssuerPolicyV1, RevokePrivacyVegaIssuerV1,
            RevokePrivacyZkAcePolicyV1, RevokePrivacyZkX509CertificatePolicyV1,
            RevokePrivacyZkX509CrlV1, RevokePrivacyZkX509TrustAnchorV1,
            RotatePrivacyBootleLanternIssuerPolicyV1, RotatePrivacyVegaIssuerV1,
            RotatePrivacyZkAcePolicyV1, RotatePrivacyZkX509CertificatePolicyV1,
            RotatePrivacyZkX509CrlV1, RotatePrivacyZkX509TrustAnchorV1,
            SchedulePrivacyConsensusPolicyTighteningV1, SchedulePrivacyProtocolLimitsTighteningV1,
            SubmitPrivacyProofV1, TransitionPrivacyProtocolLifecycleV1,
        },
    },
    permission::Permission,
    prelude::{Account, AccountId, Quantity, Register, Transfer},
    privacy::{
        BOOTLE_LANTERN_MAX_ISSUER_POLICIES_V1, BootleLanternIssuerPolicyLifecycleV1,
        BootleLanternIssuerPolicyV1, IrohaBootleLanternAnoncredStatementV1,
        IrohaIvmPrivateNoteStarkStatementV1, PRIVACY_ZK_ACE_MAX_POLICIES_V1,
        PqMaspStarkStatementV1, PrivacyCommitmentV1, PrivacyConsensusPolicyTighteningV1,
        PrivacyFcmpInputPublicV1, PrivacyFcmpOutputTupleV1, PrivacyFcmpTreeRootV1,
        PrivacyNamespaceV1, PrivacyNullifierV1, PrivacyProtocolIdV1, PrivacyProtocolLifecycleV1,
        PrivacyProtocolLimitsTighteningV1, PrivacyRootManagementV1, PrivacyRootPublicationV1,
        PrivacyRootRoleV1, PrivacyStatementDigestV1, PrivacyStatementV1,
        PrivacyValueBalanceDirectionV1, PrivacyVegaIssuerRecordV1, PrivacyZkAcePolicyLifecycleV1,
        PrivacyZkAmsActionV1, PrivacyZkX509CrlRecordV1, PrivacyZkX509RecordLifecycleV1,
        PrivacyZkX509TrustAnchorRecordV1, TAIRA_PRIVACY_MAX_PGC_BOOTSTRAP_PROOF_BYTES_V1,
        VEGA_MAX_ISSUER_RECORD_REVISIONS_PER_LINEAGE_V1, VEGA_MAX_ISSUER_RECORDS_V1,
        ZK_X509_MAX_CERTIFICATE_POLICY_RECORDS_V1, ZK_X509_MAX_CRL_AGE_SECONDS_V1,
        ZK_X509_MAX_CRL_LINEAGES_V1, ZK_X509_MAX_RECORD_REVISIONS_PER_LINEAGE_V1,
        ZK_X509_MAX_TRUST_ANCHOR_RECORDS_V1, validate_vega_issuer_revocation_v1,
        validate_vega_issuer_rotation_v1, validate_zk_ace_policy_revocation_v1,
        validate_zk_ace_policy_rotation_v1, validate_zk_x509_certificate_policy_revocation_v1,
        validate_zk_x509_certificate_policy_rotation_v1, validate_zk_x509_crl_revocation_v1,
        validate_zk_x509_crl_rotation_v1, validate_zk_x509_trust_anchor_revocation_v1,
        validate_zk_x509_trust_anchor_rotation_v1, zk_ams_issuer_policy_record_digest_v1,
        zk_ams_registry_record_digest_v1,
    },
};
use iroha_executor_data_model::permission::governance::CanEnactGovernance;
use mv::storage::StorageReadOnly;

use super::Execute;
#[cfg(test)]
use crate::privacy_verifier::VerifiedProofManagedPoolLedgerEffectTestPartsV1;
use crate::{
    privacy::{validate_privacy_lifecycle_transition_v1, validate_privacy_registration_v1},
    privacy_engines::{
        anonymous_pgc::{
            AnonymousPgcParametersV1, TwistedElGamalCiphertextV1, TwistedElGamalPublicKeyV1,
            bootstrap::{
                AnonymousPgcBootstrapStatementV1, MAX_PGC_BOOTSTRAP_PROOF_BYTES_V1,
                verify_bootstrap_encoded,
            },
        },
        p256::{CompressedPointV1, TranscriptBindingV1},
        proof_managed_pool_initial_root_v1,
        zk_ams::zk_ams_registry_transition_root_v1,
    },
    privacy_profiles::validate_compiled_privacy_activation_v1,
    privacy_state::{
        PrivacyActivationKeyV1, PrivacyCommitmentKeyV1, PrivacyNullifierKeyV1,
        PrivacyOrchardPoolStateV1, PrivacyPgcAccountKeyV1, PrivacyPgcAccountProvenanceV1,
        PrivacyPgcAccountStateV1, PrivacyPgcPoolInvariantKeyV1, PrivacyPgcPoolInvariantV1,
        PrivacyProofManagedAccumulatorStateV1, PrivacyProofManagedPoolAccumulatorStateV1,
        PrivacyProofManagedPoolSnapshotV1, PrivacyRootHeadKeyV1, PrivacyRootHeadRecordV1,
        PrivacyRootKeyV1, PrivacyRootProvenanceV1, PrivacyRootRetentionAnchorV1,
        PrivacyStateItemRecordV1, PrivacyVegaIssuerRegistryFactsV1,
        compute_privacy_pgc_account_state_root_v1, load_privacy_bootle_lantern_issuer_policy_v1,
        load_privacy_orchard_pool_snapshot_v1, load_privacy_pgc_pool_snapshot_v1,
        load_privacy_proof_managed_pool_snapshot_v1, load_privacy_vega_issuer_v1,
        load_privacy_zk_ace_policy_v1, load_privacy_zk_ams_registry_snapshot_v1,
        load_privacy_zk_x509_authoritative_state_v1, load_privacy_zk_x509_certificate_policy_v1,
        load_privacy_zk_x509_trust_anchor_v1, plan_privacy_root_history_update_v1,
        privacy_bootle_lantern_issuer_policy_count_v1, privacy_vega_issuer_record_count_v1,
        privacy_vega_issuer_registry_facts_v1, privacy_zk_ace_policy_count_v1,
        privacy_zk_x509_ca_namespace_v1, privacy_zk_x509_crl_lineage_count_v1,
        privacy_zk_x509_governance_record_counts_v1, proof_managed_pool_root_role_v1,
        validate_privacy_zk_x509_policy_revocation_dependencies_v1,
        validate_privacy_zk_x509_trust_anchor_revocation_dependencies_v1,
        validate_privacy_zk_x509_trust_anchor_root_state_v1,
        validate_unanchored_privacy_root_retention_v1,
    },
    privacy_verifier::{
        PrivacyAnonymousPgcStateFailureCodeV1, PrivacyBootleLanternStateFailureCodeV1,
        PrivacyFcmpStateFailureCodeV1, PrivacyIvmPrivateNoteStateFailureCodeV1,
        PrivacyOrchardStateFailureCodeV1, PrivacyPgcVerificationStateV1,
        PrivacyPqMaspStateFailureCodeV1, PrivacyVegaStateFailureCodeV1,
        PrivacyVerificationContextFailureCodeV1, PrivacyVerificationContextV1,
        PrivacyVerificationErrorV1, PrivacyZkX509StateFailureCodeV1,
        PrivacyZkX509VerificationStateV1, VerifiedPrivacyLedgerEffectsV1,
        VerifiedProofManagedPoolLedgerEffectV1, VerifiedProofManagedPoolTransitionV1,
        verify_privacy_envelope_v1,
    },
    state::{StateTransaction, WorldReadOnly},
};

fn invalid_privacy_parameter(message: impl Into<String>) -> Error {
    Error::InvalidParameter(InvalidParameterError::SmartContract(message.into()))
}

fn has_exact_permission(
    state_transaction: &StateTransaction<'_, '_>,
    authority: &AccountId,
    required: &Permission,
) -> bool {
    if state_transaction
        .world
        .account_permissions
        .get(authority)
        .is_some_and(|permissions| permissions.contains(required))
    {
        return true;
    }

    state_transaction
        .world
        .account_roles
        .iter()
        .filter_map(|(role_key, ())| {
            if &role_key.account == authority {
                state_transaction.world.roles.get(&role_key.id)
            } else {
                None
            }
        })
        .any(|role| role.permissions().any(|permission| permission == required))
}

fn ensure_privacy_governance(
    authority: &AccountId,
    state_transaction: &StateTransaction<'_, '_>,
) -> Result<(), Error> {
    let required: Permission = CanEnactGovernance.into();
    if !has_exact_permission(state_transaction, authority, &required) {
        return Err(Error::InvariantViolation(
            "not permitted: CanEnactGovernance".into(),
        ));
    }
    Ok(())
}

fn privacy_verification_error(error: PrivacyVerificationErrorV1) -> Error {
    let message = format!("privacy proof admission rejected: {error}");
    let invariant = match &error {
        PrivacyVerificationErrorV1::CompiledActivation(_)
        | PrivacyVerificationErrorV1::CanonicalEncoding(_) => true,
        PrivacyVerificationErrorV1::Context(detail) => {
            detail.code == PrivacyVerificationContextFailureCodeV1::ZeroGenesisHash
        }
        PrivacyVerificationErrorV1::AnonymousPgcState(detail) => !matches!(
            detail.code,
            PrivacyAnonymousPgcStateFailureCodeV1::StaleHead
                | PrivacyAnonymousPgcStateFailureCodeV1::AccountTableMismatch
                | PrivacyAnonymousPgcStateFailureCodeV1::NextRootMismatch
        ),
        PrivacyVerificationErrorV1::OrchardState(detail) => matches!(
            detail.code,
            PrivacyOrchardStateFailureCodeV1::MissingTrustedState
                | PrivacyOrchardStateFailureCodeV1::SuccessorDerivation
        ),
        PrivacyVerificationErrorV1::BootleLanternState(detail) => matches!(
            detail.code,
            PrivacyBootleLanternStateFailureCodeV1::MissingTrustedPolicy
                | PrivacyBootleLanternStateFailureCodeV1::InvalidTrustedPolicy
        ),
        PrivacyVerificationErrorV1::VegaState(detail) => {
            detail.code == PrivacyVegaStateFailureCodeV1::InvalidTrustedIssuer
        }
        PrivacyVerificationErrorV1::FcmpState(detail) => matches!(
            detail.code,
            PrivacyFcmpStateFailureCodeV1::MissingTrustedState
                | PrivacyFcmpStateFailureCodeV1::MissingCurveFrontier
                | PrivacyFcmpStateFailureCodeV1::FrontierMismatch
                | PrivacyFcmpStateFailureCodeV1::CurrentRootNotRetained
                | PrivacyFcmpStateFailureCodeV1::CurrentTypedRootMismatch
                | PrivacyFcmpStateFailureCodeV1::SuccessorDerivation
        ),
        PrivacyVerificationErrorV1::IvmPrivateNoteState(detail) => matches!(
            detail.code,
            PrivacyIvmPrivateNoteStateFailureCodeV1::MissingTrustedState
                | PrivacyIvmPrivateNoteStateFailureCodeV1::MissingNoteFrontier
                | PrivacyIvmPrivateNoteStateFailureCodeV1::FrontierMismatch
                | PrivacyIvmPrivateNoteStateFailureCodeV1::CurrentRootNotRetained
                | PrivacyIvmPrivateNoteStateFailureCodeV1::SuccessorDerivation
        ),
        PrivacyVerificationErrorV1::PqMaspState(detail) => matches!(
            detail.code,
            PrivacyPqMaspStateFailureCodeV1::MissingTrustedState
                | PrivacyPqMaspStateFailureCodeV1::MissingNoteFrontier
                | PrivacyPqMaspStateFailureCodeV1::FrontierMismatch
                | PrivacyPqMaspStateFailureCodeV1::CurrentRootNotRetained
                | PrivacyPqMaspStateFailureCodeV1::SuccessorDerivation
        ),
        PrivacyVerificationErrorV1::ZkX509State(detail) => {
            detail.code == PrivacyZkX509StateFailureCodeV1::MissingTrustedState
        }
        #[cfg(not(feature = "zk-stark"))]
        PrivacyVerificationErrorV1::EngineUnavailable(_) => false,
        PrivacyVerificationErrorV1::Envelope(_)
        | PrivacyVerificationErrorV1::NativeVeRange(_)
        | PrivacyVerificationErrorV1::NativeVega(_)
        | PrivacyVerificationErrorV1::NativeJindo(_)
        | PrivacyVerificationErrorV1::NativeZkAms(_)
        | PrivacyVerificationErrorV1::NativeZkX509(_)
        | PrivacyVerificationErrorV1::NativeOrchard(_)
        | PrivacyVerificationErrorV1::NativeAnonymousPgc(_)
        | PrivacyVerificationErrorV1::NativeBootleLantern(_)
        | PrivacyVerificationErrorV1::NativeFcmp(_)
        | PrivacyVerificationErrorV1::NativeIvmPrivateNote(_)
        | PrivacyVerificationErrorV1::NativePqMasp(_) => false,
        #[cfg(feature = "zk-stark")]
        PrivacyVerificationErrorV1::NativeZkAce(_) => false,
    };
    if invariant {
        Error::InvariantViolation(message.into())
    } else {
        invalid_privacy_parameter(message)
    }
}

type PreparedProofManagedNoteApplyV1 = (
    Vec<PrivacyNullifierKeyV1>,
    Vec<(PrivacyCommitmentKeyV1, PrivacyStateItemRecordV1)>,
    PrivacyProofManagedPoolAccumulatorStateV1,
);

struct ProofManagedNoteApplyContextV1<'a, 'block, 'state> {
    effect: &'a VerifiedProofManagedPoolLedgerEffectV1,
    snapshot: &'a PrivacyProofManagedPoolSnapshotV1,
    statement_digest: PrivacyStatementDigestV1,
    block_height: u64,
    expected_action_index: u32,
    state_transaction: &'a StateTransaction<'block, 'state>,
}

enum TypedProofManagedNoteApplyV1<'a> {
    IvmPrivateNote {
        statement: &'a IrohaIvmPrivateNoteStarkStatementV1,
        nullifiers: &'a [PrivacyNullifierV1],
        output_commitments: &'a [PrivacyCommitmentV1],
        successor_state: &'a PrivacyProofManagedAccumulatorStateV1,
    },
    PqMasp {
        statement: &'a PqMaspStarkStatementV1,
        nullifiers: &'a [PrivacyNullifierV1],
        output_commitments: &'a [PrivacyCommitmentV1],
        successor_state: &'a PrivacyProofManagedAccumulatorStateV1,
    },
}

fn prepare_proof_managed_note_apply_v1(
    context: ProofManagedNoteApplyContextV1<'_, '_, '_>,
    transition: TypedProofManagedNoteApplyV1<'_>,
) -> Result<PreparedProofManagedNoteApplyV1, Error> {
    let ProofManagedNoteApplyContextV1 {
        effect,
        snapshot,
        statement_digest,
        block_height,
        expected_action_index,
        state_transaction,
    } = context;
    let (
        protocol_label,
        statement_nullifiers,
        statement_outputs,
        verified_nullifiers,
        verified_outputs,
        successor_state,
    ) = match transition {
        TypedProofManagedNoteApplyV1::IvmPrivateNote {
            statement,
            nullifiers,
            output_commitments,
            successor_state,
        } => (
            "private-IVM",
            statement.nullifiers.as_slice(),
            statement.output_commitments.as_slice(),
            nullifiers,
            output_commitments,
            successor_state,
        ),
        TypedProofManagedNoteApplyV1::PqMasp {
            statement,
            nullifiers,
            output_commitments,
            successor_state,
        } => (
            "PQ-MASP",
            statement.nullifiers.as_slice(),
            statement.output_commitments.as_slice(),
            nullifiers,
            output_commitments,
            successor_state,
        ),
    };
    let expected_successor =
        snapshot
            .derive_note_successor(statement_outputs)
            .map_err(|error| {
                Error::InvariantViolation(
                format!(
                    "trusted {protocol_label} note frontier could not derive its successor: {error}"
                )
                .into(),
            )
            })?;
    if verified_nullifiers != statement_nullifiers
        || verified_outputs != statement_outputs
        || successor_state != &expected_successor
        || effect.next_epoch() != expected_successor.epoch()
        || effect.next_root() != expected_successor.root()
    {
        return Err(Error::InvariantViolation(
            format!(
                "native {protocol_label} effect differs from its statement or validator-derived successor"
            )
            .into(),
        ));
    }
    let nullifier_count = u32::try_from(verified_nullifiers.len()).map_err(|_| {
        Error::InvariantViolation(
            format!("verified {protocol_label} nullifier count overflow").into(),
        )
    })?;
    let output_count = u32::try_from(verified_outputs.len()).map_err(|_| {
        Error::InvariantViolation(format!("verified {protocol_label} output count overflow").into())
    })?;

    let mut seen_nullifier_keys = BTreeSet::new();
    let mut nullifier_keys = Vec::new();
    nullifier_keys
        .try_reserve_exact(verified_nullifiers.len())
        .map_err(|_| {
            Error::InvariantViolation(
                format!("verified {protocol_label} nullifier allocation failed").into(),
            )
        })?;
    for nullifier in verified_nullifiers {
        let key = PrivacyNullifierKeyV1::proof_managed_nullifier(effect.namespace(), *nullifier)
            .map_err(|error| {
                Error::InvariantViolation(
                    format!("verified {protocol_label} nullifier is invalid: {error}").into(),
                )
            })?;
        if !seen_nullifier_keys.insert(key)
            || state_transaction
                .world
                .privacy_nullifiers
                .get(&key)
                .is_some()
        {
            return Err(invalid_privacy_parameter(format!(
                "verified {protocol_label} nullifier is duplicate or already consumed"
            )));
        }
        nullifier_keys.push(key);
    }

    let mut seen_commitment_keys = BTreeSet::new();
    let mut output_records = Vec::new();
    output_records
        .try_reserve_exact(verified_outputs.len())
        .map_err(|_| {
            Error::InvariantViolation(
                format!("verified {protocol_label} output allocation failed").into(),
            )
        })?;
    for (output_index, commitment) in verified_outputs.iter().copied().enumerate() {
        let key =
            PrivacyCommitmentKeyV1::proof_managed_pool_commitment(effect.namespace(), commitment)
                .map_err(|error| {
                Error::InvariantViolation(
                    format!("verified {protocol_label} commitment is invalid: {error}").into(),
                )
            })?;
        if !seen_commitment_keys.insert(key)
            || state_transaction
                .world
                .privacy_commitments
                .get(&key)
                .is_some()
        {
            return Err(invalid_privacy_parameter(format!(
                "verified {protocol_label} output is duplicate or already exists"
            )));
        }
        let output_index = u32::try_from(output_index).map_err(|_| {
            Error::InvariantViolation(
                format!("verified {protocol_label} output index overflow").into(),
            )
        })?;
        let append_position = snapshot
            .output_count()
            .checked_add(u64::from(output_index))
            .ok_or_else(|| {
                Error::InvariantViolation(
                    format!("verified {protocol_label} append position overflow").into(),
                )
            })?;
        let record = PrivacyStateItemRecordV1::proof_managed_pool_verified_commitment(
            effect.bootstrap_digest(),
            statement_digest,
            effect.next_epoch(),
            output_index,
            append_position,
            nullifier_count,
            output_count,
            block_height,
            expected_action_index,
        )
        .map_err(invalid_privacy_parameter)?;
        output_records.push((key, record));
    }

    Ok((
        nullifier_keys,
        output_records,
        PrivacyProofManagedPoolAccumulatorStateV1::PrivateNote(expected_successor),
    ))
}

impl Execute for RegisterPrivacyProtocolActivationV1 {
    fn execute(
        self,
        authority: &AccountId,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        ensure_privacy_governance(authority, state_transaction)?;

        let current_height = state_transaction._curr_block.height().get();
        let key = PrivacyActivationKeyV1::new(self.activation.protocol_id);
        validate_privacy_registration_v1(
            &state_transaction
                .world
                .privacy_consensus_policy
                .get()
                .current_limits,
            state_transaction.world.privacy_activations.get(&key),
            &self.activation,
            current_height,
        )
        .map_err(|error| {
            invalid_privacy_parameter(format!("privacy activation registration rejected: {error}"))
        })?;

        state_transaction
            .world
            .privacy_activations
            .insert(key, self.activation);
        Ok(())
    }
}

impl Execute for SchedulePrivacyConsensusPolicyTighteningV1 {
    fn execute(
        self,
        authority: &AccountId,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        ensure_privacy_governance(authority, state_transaction)?;

        let incoming_height = state_transaction.block_height();
        let current = *state_transaction.world.privacy_consensus_policy.get();
        current.validate().map_err(|error| {
            Error::InvariantViolation(
                format!("persisted privacy consensus policy is invalid: {error}").into(),
            )
        })?;
        if current.pending_tightening.is_some() {
            return Err(invalid_privacy_parameter(
                "privacy consensus policy already has a pending tightening",
            ));
        }
        let pending = PrivacyConsensusPolicyTighteningV1 {
            scheduled_at_height: incoming_height,
            effective_at_height: self.effective_at_height,
            next_limits: self.next_limits,
        };
        pending
            .validate_against(&current.current_limits)
            .map_err(|error| {
                invalid_privacy_parameter(format!(
                    "privacy consensus policy tightening rejected: {error}"
                ))
            })?;
        validate_unanchored_privacy_root_retention_v1(
            &state_transaction.world.privacy_roots,
            self.next_limits.retained_root_count,
        )
        .map_err(|error| {
            invalid_privacy_parameter(format!(
                "privacy consensus policy tightening rejected: {error}"
            ))
        })?;

        *state_transaction.world.privacy_consensus_policy.get_mut() =
            iroha_data_model::privacy::PrivacyConsensusPolicyV1 {
                current_limits: current.current_limits,
                pending_tightening: Some(pending),
            };
        Ok(())
    }
}

impl Execute for SchedulePrivacyProtocolLimitsTighteningV1 {
    fn execute(
        self,
        authority: &AccountId,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        ensure_privacy_governance(authority, state_transaction)?;

        let incoming_height = state_transaction.block_height();
        let key = PrivacyActivationKeyV1::new(self.protocol_id);
        let current = state_transaction
            .world
            .privacy_activations
            .get(&key)
            .copied()
            .ok_or_else(|| {
                invalid_privacy_parameter(format!(
                    "privacy protocol {:?} is not registered",
                    self.protocol_id
                ))
            })?;
        current.validate().map_err(|error| {
            Error::InvariantViolation(
                format!("persisted privacy activation is invalid: {error}").into(),
            )
        })?;
        if current.pending_protocol_limits_tightening.is_some() {
            return Err(invalid_privacy_parameter(format!(
                "privacy protocol {:?} already has a pending limit tightening",
                self.protocol_id
            )));
        }
        let pending = PrivacyProtocolLimitsTighteningV1 {
            scheduled_at_height: incoming_height,
            effective_at_height: self.effective_at_height,
            next_limits: self.next_limits,
        };
        pending
            .validate_against(&current.protocol_limits)
            .map_err(|error| {
                invalid_privacy_parameter(format!(
                    "privacy protocol-limit tightening rejected: {error}"
                ))
            })?;
        let mut executable_successor = current;
        executable_successor.protocol_limits = self.next_limits;
        executable_successor.pending_protocol_limits_tightening = None;
        validate_compiled_privacy_activation_v1(&executable_successor).map_err(|error| {
            invalid_privacy_parameter(format!(
                "privacy protocol-limit tightening is not executable: {error}"
            ))
        })?;

        let mut next = current;
        next.pending_protocol_limits_tightening = Some(pending);
        state_transaction
            .world
            .privacy_activations
            .insert(key, next);
        Ok(())
    }
}

impl Execute for TransitionPrivacyProtocolLifecycleV1 {
    fn execute(
        self,
        authority: &AccountId,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        ensure_privacy_governance(authority, state_transaction)?;

        let current_height = state_transaction._curr_block.height().get();
        let key = PrivacyActivationKeyV1::new(self.protocol_id);
        let current = state_transaction
            .world
            .privacy_activations
            .get(&key)
            .cloned()
            .ok_or_else(|| {
                invalid_privacy_parameter(format!(
                    "privacy protocol {:?} is not registered",
                    self.protocol_id
                ))
            })?;
        validate_privacy_lifecycle_transition_v1(&current, self.next_lifecycle, current_height)
            .map_err(|error| {
                invalid_privacy_parameter(format!("privacy lifecycle transition rejected: {error}"))
            })?;

        let mut next = current;
        next.lifecycle = self.next_lifecycle;
        state_transaction
            .world
            .privacy_activations
            .insert(key, next);
        Ok(())
    }
}

impl Execute for PublishPrivacyRootV1 {
    fn execute(
        self,
        authority: &AccountId,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        ensure_privacy_governance(authority, state_transaction)?;

        self.publication.validate().map_err(|error| {
            invalid_privacy_parameter(format!("privacy root publication rejected: {error}"))
        })?;
        if self.publication.role == PrivacyRootRoleV1::PgcAccountState {
            return Err(invalid_privacy_parameter(
                "PGC account-state roots require a complete typed account bootstrap",
            ));
        }
        if self.publication.role == PrivacyRootRoleV1::AccountRegistry {
            return Err(invalid_privacy_parameter(
                "ZK-AMS AccountRegistry roots require the typed registry bootstrap and verified proof successors",
            ));
        }
        if self.publication.namespace.protocol_id() == PrivacyProtocolIdV1::IrohaZkX509StarkP256V0 {
            return Err(invalid_privacy_parameter(
                "X.509 CA and CRL roots are derived atomically by their typed governance instructions and cannot be published generically",
            ));
        }
        let current_height = state_transaction._curr_block.height().get();
        let activation_key = PrivacyActivationKeyV1::new(self.publication.namespace.protocol_id());
        let activation = state_transaction
            .world
            .privacy_activations
            .get(&activation_key)
            .copied()
            .ok_or_else(|| {
                invalid_privacy_parameter(format!(
                    "privacy protocol {:?} is not registered",
                    self.publication.namespace.protocol_id()
                ))
            })?;
        activation.validate().map_err(|error| {
            invalid_privacy_parameter(format!("registered privacy activation is invalid: {error}"))
        })?;
        if matches!(activation.lifecycle, PrivacyProtocolLifecycleV1::Retired(_)) {
            return Err(invalid_privacy_parameter(
                "cannot publish a root for a retired privacy protocol",
            ));
        }
        if self.publication.role.management() == PrivacyRootManagementV1::ProofManaged {
            return Err(invalid_privacy_parameter(
                "proof-managed privacy roots require their protocol-specific typed bootstrap and cannot be published generically",
            ));
        }

        let head_key = PrivacyRootHeadKeyV1::new(self.publication.namespace, self.publication.role)
            .map_err(invalid_privacy_parameter)?;
        let current_head = state_transaction
            .world
            .privacy_root_heads
            .get(&head_key)
            .copied();
        match (self.publication.role.management(), current_head) {
            (PrivacyRootManagementV1::ProofManaged, Some(_)) => {
                return Err(invalid_privacy_parameter(
                    "governance may initialize but cannot advance a proof-managed privacy root",
                ));
            }
            (PrivacyRootManagementV1::GovernanceManaged, Some(head))
                if self.publication.epoch <= head.epoch() =>
            {
                return Err(invalid_privacy_parameter(format!(
                    "governance-managed privacy root epoch must advance current epoch {}",
                    head.epoch()
                )));
            }
            _ => {}
        }

        if let Some(head) = current_head {
            let retained_head = PrivacyRootKeyV1::new(
                head_key.namespace(),
                head_key.role(),
                head.epoch(),
                head.root(),
            )
            .map_err(invalid_privacy_parameter)?;
            if state_transaction.world.privacy_roots.get(&retained_head) != Some(&head.provenance())
            {
                return Err(Error::InvariantViolation(
                    "privacy root head is inconsistent with retained history".into(),
                ));
            }
        } else if state_transaction
            .world
            .privacy_roots
            .range(PrivacyRootKeyV1::history_range(
                head_key.namespace(),
                head_key.role(),
            ))
            .next()
            .is_some()
        {
            return Err(Error::InvariantViolation(
                "privacy root history exists without a current head".into(),
            ));
        }

        let root_key = PrivacyRootKeyV1::new(
            self.publication.namespace,
            self.publication.role,
            self.publication.epoch,
            self.publication.root,
        )
        .map_err(invalid_privacy_parameter)?;
        let publication_digest = self.publication.digest().map_err(|error| {
            invalid_privacy_parameter(format!("privacy root publication encoding failed: {error}"))
        })?;
        let provenance = PrivacyRootProvenanceV1::governance(publication_digest, current_height)
            .map_err(invalid_privacy_parameter)?;
        let removals = plan_privacy_root_history_update_v1(
            &state_transaction.world.privacy_roots,
            &[root_key],
            state_transaction
                .world
                .privacy_consensus_policy
                .get()
                .admission_retained_root_count(),
        )
        .map_err(|error| {
            invalid_privacy_parameter(format!("privacy root publication rejected: {error}"))
        })?;
        if !removals.is_empty() {
            return Err(invalid_privacy_parameter(
                "non-PGC privacy root retention rollover is unavailable without a typed anchor-chain validator",
            ));
        }
        let retention_anchor = removals
            .last()
            .map(|key| PrivacyRootRetentionAnchorV1::new(key.epoch(), key.root()))
            .transpose()
            .map_err(invalid_privacy_parameter)?
            .or_else(|| current_head.and_then(PrivacyRootHeadRecordV1::retention_anchor));
        let next_head = PrivacyRootHeadRecordV1::new(
            self.publication.epoch,
            self.publication.root,
            provenance,
            retention_anchor,
        )
        .map_err(invalid_privacy_parameter)?;

        for key in removals {
            state_transaction.world.privacy_roots.remove(key);
        }
        state_transaction
            .world
            .privacy_roots
            .insert(root_key, provenance);
        state_transaction
            .world
            .privacy_root_heads
            .insert(head_key, next_head);
        Ok(())
    }
}

impl Execute for BootstrapPrivacyOrchardPoolV1 {
    fn execute(
        self,
        authority: &AccountId,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        ensure_privacy_governance(authority, state_transaction)?;
        let (expected_action_index, encoded_action_bytes) =
            preflight_privacy_action_v1(&self, "Orchard pool bootstrap", state_transaction)?;
        self.bootstrap.validate().map_err(|error| {
            invalid_privacy_parameter(format!("Orchard pool bootstrap rejected: {error}"))
        })?;

        let current_height = state_transaction._curr_block.height().get();
        let activation_key =
            PrivacyActivationKeyV1::new(PrivacyProtocolIdV1::OrchardHalo2ActionsV1);
        let activation = state_transaction
            .world
            .privacy_activations
            .get(&activation_key)
            .copied()
            .ok_or_else(|| {
                invalid_privacy_parameter("Orchard privacy protocol is not registered")
            })?;
        validate_compiled_privacy_activation_v1(&activation).map_err(|error| {
            Error::InvariantViolation(
                format!("registered Orchard activation is not executable: {error}").into(),
            )
        })?;
        activation.validate().map_err(|error| {
            invalid_privacy_parameter(format!("registered Orchard activation is invalid: {error}"))
        })?;
        let PrivacyProtocolLifecycleV1::Active(active) = activation.lifecycle else {
            return Err(invalid_privacy_parameter(
                "cannot bootstrap a pool before Orchard is active",
            ));
        };
        if current_height < active.state_since_height {
            return Err(invalid_privacy_parameter(format!(
                "Orchard activation is not effective until block {}",
                active.state_since_height
            )));
        }

        state_transaction
            .world
            .asset_definition(&self.bootstrap.asset_definition_id)
            .map_err(Error::from)?;
        if state_transaction
            .world
            .accounts
            .get(&self.bootstrap.reserve_account)
            .is_none()
        {
            return Err(invalid_privacy_parameter(format!(
                "Orchard reserve account `{}` does not exist",
                self.bootstrap.reserve_account
            )));
        }

        let namespace = self.bootstrap.namespace();
        let state_key = PrivacyCommitmentKeyV1::orchard_pool_state(namespace)
            .map_err(invalid_privacy_parameter)?;
        let head_key =
            PrivacyRootHeadKeyV1::new(namespace, PrivacyRootRoleV1::NoteCommitmentAnchor)
                .map_err(invalid_privacy_parameter)?;
        if state_transaction
            .world
            .privacy_root_heads
            .get(&head_key)
            .is_some()
        {
            return Err(invalid_privacy_parameter(
                "Orchard pool is already initialized",
            ));
        }
        if state_transaction
            .world
            .privacy_commitments
            .get(&state_key)
            .is_some()
            || state_transaction
                .world
                .privacy_roots
                .range(PrivacyRootKeyV1::history_range(
                    namespace,
                    PrivacyRootRoleV1::NoteCommitmentAnchor,
                ))
                .next()
                .is_some()
            || state_transaction
                .world
                .privacy_nullifiers
                .range(PrivacyNullifierKeyV1::orchard_nullifier_range(namespace))
                .next()
                .is_some()
        {
            return Err(Error::InvariantViolation(
                "Orchard pool state exists without a current typed head".into(),
            ));
        }

        let bootstrap_digest = self.bootstrap.digest().map_err(|error| {
            Error::InvariantViolation(
                format!("Orchard pool bootstrap canonical encoding failed: {error}").into(),
            )
        })?;
        let pool_state = PrivacyOrchardPoolStateV1::bootstrap(
            bootstrap_digest,
            self.bootstrap.asset_definition_id.clone(),
            self.bootstrap.reserve_account.clone(),
        )
        .map_err(invalid_privacy_parameter)?;
        let state_record = PrivacyStateItemRecordV1::orchard_pool_state(pool_state.clone())
            .map_err(invalid_privacy_parameter)?;
        let root_provenance =
            PrivacyRootProvenanceV1::orchard_pool_bootstrap(bootstrap_digest, current_height)
                .map_err(invalid_privacy_parameter)?;
        let root_key = PrivacyRootKeyV1::new(
            namespace,
            PrivacyRootRoleV1::NoteCommitmentAnchor,
            pool_state.epoch(),
            pool_state.root(),
        )
        .map_err(invalid_privacy_parameter)?;
        let root_head = PrivacyRootHeadRecordV1::new(
            pool_state.epoch(),
            pool_state.root(),
            root_provenance,
            None,
        )
        .map_err(invalid_privacy_parameter)?;
        let removals = plan_privacy_root_history_update_v1(
            &state_transaction.world.privacy_roots,
            &[root_key],
            state_transaction
                .world
                .privacy_consensus_policy
                .get()
                .admission_retained_root_count(),
        )
        .map_err(|error| {
            invalid_privacy_parameter(format!("Orchard bootstrap root rejected: {error}"))
        })?;
        if !removals.is_empty() {
            return Err(Error::InvariantViolation(
                "new Orchard root history unexpectedly requires pruning".into(),
            ));
        }

        state_transaction.reserve_privacy_action(expected_action_index, encoded_action_bytes)?;
        state_transaction
            .world
            .privacy_commitments
            .insert(state_key, state_record);
        state_transaction
            .world
            .privacy_roots
            .insert(root_key, root_provenance);
        state_transaction
            .world
            .privacy_root_heads
            .insert(head_key, root_head);
        Ok(())
    }
}

impl Execute for BootstrapPrivacyProofManagedPoolV1 {
    fn execute(
        self,
        authority: &AccountId,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        ensure_privacy_governance(authority, state_transaction)?;
        let (expected_action_index, encoded_action_bytes) =
            preflight_privacy_action_v1(&self, "proof-managed pool bootstrap", state_transaction)?;
        self.bootstrap.validate().map_err(|error| {
            invalid_privacy_parameter(format!("proof-managed pool bootstrap rejected: {error}"))
        })?;

        let protocol_id = self.bootstrap.protocol_id();
        let namespace = self.bootstrap.namespace();
        let root_role =
            proof_managed_pool_root_role_v1(namespace).map_err(invalid_privacy_parameter)?;
        if root_role != self.bootstrap.root_role() {
            return Err(Error::InvariantViolation(
                "proof-managed bootstrap derived inconsistent root roles".into(),
            ));
        }
        let current_height = state_transaction._curr_block.height().get();
        let activation_key = PrivacyActivationKeyV1::new(protocol_id);
        let activation = state_transaction
            .world
            .privacy_activations
            .get(&activation_key)
            .copied()
            .ok_or_else(|| {
                invalid_privacy_parameter(format!(
                    "proof-managed privacy protocol {protocol_id:?} is not registered"
                ))
            })?;
        validate_compiled_privacy_activation_v1(&activation).map_err(|error| {
            Error::InvariantViolation(
                format!(
                    "registered proof-managed activation {protocol_id:?} is not executable: {error}"
                )
                .into(),
            )
        })?;
        activation.validate().map_err(|error| {
            invalid_privacy_parameter(format!(
                "registered proof-managed activation {protocol_id:?} is invalid: {error}"
            ))
        })?;
        let PrivacyProtocolLifecycleV1::Active(active) = activation.lifecycle else {
            return Err(invalid_privacy_parameter(format!(
                "cannot bootstrap a pool before {protocol_id:?} is active"
            )));
        };
        if current_height < active.state_since_height {
            return Err(invalid_privacy_parameter(format!(
                "{protocol_id:?} activation is not effective until block {}",
                active.state_since_height
            )));
        }

        state_transaction
            .world
            .asset_definition(self.bootstrap.asset_definition_id())
            .map_err(Error::from)?;
        if let Some(reserve_account) = self.bootstrap.reserve_account()
            && state_transaction
                .world
                .accounts
                .get(reserve_account)
                .is_none()
        {
            return Err(invalid_privacy_parameter(format!(
                "proof-managed pool reserve account `{reserve_account}` does not exist"
            )));
        }

        let config_key = PrivacyCommitmentKeyV1::proof_managed_pool_config(namespace)
            .map_err(invalid_privacy_parameter)?;
        let head_key =
            PrivacyRootHeadKeyV1::new(namespace, root_role).map_err(invalid_privacy_parameter)?;
        if state_transaction
            .world
            .privacy_root_heads
            .get(&head_key)
            .is_some()
        {
            return Err(invalid_privacy_parameter(format!(
                "proof-managed pool {namespace:?} is already initialized"
            )));
        }
        if state_transaction
            .world
            .privacy_commitments
            .get(&config_key)
            .is_some()
            || state_transaction
                .world
                .privacy_commitments
                .range(PrivacyCommitmentKeyV1::proof_managed_pool_commitment_range(
                    namespace,
                ))
                .next()
                .is_some()
            || state_transaction
                .world
                .privacy_commitments
                .range(PrivacyCommitmentKeyV1::fcmp_output_range(namespace))
                .next()
                .is_some()
            || state_transaction
                .world
                .privacy_nullifiers
                .range(PrivacyNullifierKeyV1::proof_managed_nullifier_range(
                    namespace,
                ))
                .next()
                .is_some()
            || state_transaction
                .world
                .privacy_nullifiers
                .range(PrivacyNullifierKeyV1::fcmp_key_image_range(namespace))
                .next()
                .is_some()
            || state_transaction
                .world
                .privacy_roots
                .range(PrivacyRootKeyV1::history_range(namespace, root_role))
                .next()
                .is_some()
        {
            return Err(Error::InvariantViolation(
                "proof-managed pool state exists without a current typed head".into(),
            ));
        }

        let bootstrap_digest = self.bootstrap.digest().map_err(|error| {
            Error::InvariantViolation(
                format!("proof-managed pool bootstrap canonical encoding failed: {error}").into(),
            )
        })?;
        let initial_root =
            proof_managed_pool_initial_root_v1(&self.bootstrap).map_err(|error| {
                Error::InvariantViolation(
                    format!("proof-managed pool native root derivation failed: {error}").into(),
                )
            })?;
        let config_record = PrivacyStateItemRecordV1::proof_managed_pool_bootstrap(
            self.bootstrap.clone(),
            bootstrap_digest,
            initial_root,
            current_height,
        )
        .map_err(invalid_privacy_parameter)?;
        let output_count = self.bootstrap.initial_fcmp_outputs().map_or_else(
            || {
                self.bootstrap
                    .initial_note_commitments()
                    .map_or(0, |values| values.len())
            },
            |values| values.len(),
        );
        let mut output_records = Vec::new();
        output_records
            .try_reserve_exact(output_count)
            .map_err(|_| {
                Error::InvariantViolation(
                    "proof-managed pool bootstrap output allocation failed".into(),
                )
            })?;
        if let Some(outputs) = self.bootstrap.initial_fcmp_outputs() {
            for (position, output) in outputs.iter().copied().enumerate() {
                let key = PrivacyCommitmentKeyV1::fcmp_output(namespace, output.output_id())
                    .map_err(invalid_privacy_parameter)?;
                if state_transaction
                    .world
                    .privacy_commitments
                    .get(&key)
                    .is_some()
                {
                    return Err(Error::InvariantViolation(
                        "FCMP++ genesis output exists without pool configuration".into(),
                    ));
                }
                let position = u64::try_from(position).map_err(|_| {
                    Error::InvariantViolation("FCMP++ genesis output position overflow".into())
                })?;
                let record = PrivacyStateItemRecordV1::fcmp_bootstrap_output(
                    bootstrap_digest,
                    output,
                    position,
                    current_height,
                )
                .map_err(invalid_privacy_parameter)?;
                output_records.push((key, record));
            }
        } else if let Some(commitments) = self.bootstrap.initial_note_commitments() {
            for (position, commitment) in commitments.iter().copied().enumerate() {
                let key =
                    PrivacyCommitmentKeyV1::proof_managed_pool_commitment(namespace, commitment)
                        .map_err(invalid_privacy_parameter)?;
                if state_transaction
                    .world
                    .privacy_commitments
                    .get(&key)
                    .is_some()
                {
                    return Err(Error::InvariantViolation(
                        "proof-managed genesis commitment exists without pool configuration".into(),
                    ));
                }
                let position = u64::try_from(position).map_err(|_| {
                    Error::InvariantViolation(
                        "proof-managed genesis commitment position overflow".into(),
                    )
                })?;
                let record = PrivacyStateItemRecordV1::proof_managed_pool_bootstrap_commitment(
                    bootstrap_digest,
                    position,
                    current_height,
                )
                .map_err(invalid_privacy_parameter)?;
                output_records.push((key, record));
            }
        } else {
            return Err(Error::InvariantViolation(
                "proof-managed bootstrap has no canonical output set".into(),
            ));
        }

        const INITIAL_EPOCH: u64 = 1;
        let root_provenance = PrivacyRootProvenanceV1::proof_managed_pool_bootstrap(
            bootstrap_digest,
            protocol_id,
            current_height,
        )
        .map_err(invalid_privacy_parameter)?;
        let root_key = PrivacyRootKeyV1::new(namespace, root_role, INITIAL_EPOCH, initial_root)
            .map_err(invalid_privacy_parameter)?;
        let root_head =
            PrivacyRootHeadRecordV1::new(INITIAL_EPOCH, initial_root, root_provenance, None)
                .map_err(invalid_privacy_parameter)?;
        let removals = plan_privacy_root_history_update_v1(
            &state_transaction.world.privacy_roots,
            &[root_key],
            state_transaction
                .world
                .privacy_consensus_policy
                .get()
                .admission_retained_root_count(),
        )
        .map_err(|error| {
            invalid_privacy_parameter(format!(
                "proof-managed pool bootstrap root rejected: {error}"
            ))
        })?;
        if !removals.is_empty() {
            return Err(Error::InvariantViolation(
                "new proof-managed root history unexpectedly requires pruning".into(),
            ));
        }

        state_transaction.reserve_privacy_action(expected_action_index, encoded_action_bytes)?;
        state_transaction
            .world
            .privacy_commitments
            .insert(config_key, config_record);
        for (key, record) in output_records {
            state_transaction
                .world
                .privacy_commitments
                .insert(key, record);
        }
        state_transaction
            .world
            .privacy_roots
            .insert(root_key, root_provenance);
        state_transaction
            .world
            .privacy_root_heads
            .insert(head_key, root_head);
        Ok(())
    }
}

impl Execute for BootstrapPrivacyZkAmsRegistryV1 {
    fn execute(
        self,
        authority: &AccountId,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        ensure_privacy_governance(authority, state_transaction)?;
        let (expected_action_index, encoded_action_bytes) =
            preflight_privacy_action_v1(&self, "ZK-AMS registry bootstrap", state_transaction)?;
        self.bootstrap.validate().map_err(|error| {
            invalid_privacy_parameter(format!("ZK-AMS registry bootstrap rejected: {error}"))
        })?;
        CompressedPointV1::from_slice(self.bootstrap.issuer_public_key.as_bytes()).map_err(
            |error| {
                invalid_privacy_parameter(format!(
                    "ZK-AMS registry bootstrap issuer key rejected: {error}"
                ))
            },
        )?;

        let current_height = state_transaction._curr_block.height().get();
        let namespace = self.bootstrap.namespace();
        let activation_key = PrivacyActivationKeyV1::new(PrivacyProtocolIdV1::IrohaZkAmsV1);
        let activation = state_transaction
            .world
            .privacy_activations
            .get(&activation_key)
            .copied()
            .ok_or_else(|| {
                invalid_privacy_parameter("ZK-AMS privacy protocol is not registered")
            })?;
        validate_compiled_privacy_activation_v1(&activation).map_err(|error| {
            Error::InvariantViolation(
                format!("registered ZK-AMS activation is not executable: {error}").into(),
            )
        })?;
        activation.validate().map_err(|error| {
            invalid_privacy_parameter(format!("registered ZK-AMS activation is invalid: {error}"))
        })?;
        let PrivacyProtocolLifecycleV1::Active(active) = activation.lifecycle else {
            return Err(invalid_privacy_parameter(
                "cannot bootstrap a registry before ZK-AMS is active",
            ));
        };
        if current_height < active.state_since_height {
            return Err(invalid_privacy_parameter(format!(
                "ZK-AMS activation is not effective until block {}",
                active.state_since_height
            )));
        }

        let head_key = PrivacyRootHeadKeyV1::new(namespace, PrivacyRootRoleV1::AccountRegistry)
            .map_err(invalid_privacy_parameter)?;
        if state_transaction
            .world
            .privacy_root_heads
            .get(&head_key)
            .is_some()
        {
            return Err(invalid_privacy_parameter(
                "ZK-AMS AccountRegistry is already initialized",
            ));
        }
        if state_transaction
            .world
            .privacy_roots
            .range(PrivacyRootKeyV1::history_range(
                namespace,
                PrivacyRootRoleV1::AccountRegistry,
            ))
            .next()
            .is_some()
        {
            return Err(Error::InvariantViolation(
                "ZK-AMS AccountRegistry history exists without a current head".into(),
            ));
        }
        if state_transaction
            .world
            .privacy_commitments
            .range(PrivacyCommitmentKeyV1::zk_ams_issuer_policy_record_range(
                namespace,
            ))
            .next()
            .is_some()
            || state_transaction
                .world
                .privacy_commitments
                .range(PrivacyCommitmentKeyV1::zk_ams_phc_range(namespace))
                .next()
                .is_some()
            || state_transaction
                .world
                .privacy_commitments
                .range(PrivacyCommitmentKeyV1::zk_ams_seed_key_range(namespace))
                .next()
                .is_some()
            || state_transaction
                .world
                .privacy_nullifiers
                .range(
                    crate::privacy_state::PrivacyNullifierKeyV1::zk_ams_key_image_range(namespace),
                )
                .next()
                .is_some()
        {
            return Err(Error::InvariantViolation(
                "ZK-AMS state items exist without a current registry head".into(),
            ));
        }

        let bootstrap_digest = self.bootstrap.digest();
        let issuer_record_key = PrivacyCommitmentKeyV1::zk_ams_issuer_policy_record(
            namespace,
            self.bootstrap.issuer_policy_record_digest(),
        )
        .map_err(invalid_privacy_parameter)?;
        let issuer_record =
            PrivacyStateItemRecordV1::zk_ams_governance(bootstrap_digest, current_height)
                .map_err(invalid_privacy_parameter)?;
        let root_key = PrivacyRootKeyV1::new(
            namespace,
            PrivacyRootRoleV1::AccountRegistry,
            self.bootstrap.initial_registry_epoch,
            self.bootstrap.initial_registry_root,
        )
        .map_err(invalid_privacy_parameter)?;
        let root_provenance =
            PrivacyRootProvenanceV1::zk_ams_registry_bootstrap(bootstrap_digest, current_height)
                .map_err(invalid_privacy_parameter)?;
        let root_head = PrivacyRootHeadRecordV1::new(
            self.bootstrap.initial_registry_epoch,
            self.bootstrap.initial_registry_root,
            root_provenance,
            None,
        )
        .map_err(invalid_privacy_parameter)?;
        let removals = plan_privacy_root_history_update_v1(
            &state_transaction.world.privacy_roots,
            &[root_key],
            state_transaction
                .world
                .privacy_consensus_policy
                .get()
                .current_limits
                .retained_root_count,
        )
        .map_err(|error| {
            invalid_privacy_parameter(format!("ZK-AMS registry bootstrap root rejected: {error}"))
        })?;
        if !removals.is_empty() {
            return Err(Error::InvariantViolation(
                "new ZK-AMS registry history unexpectedly requires pruning".into(),
            ));
        }

        state_transaction.reserve_privacy_action(expected_action_index, encoded_action_bytes)?;
        state_transaction
            .world
            .privacy_commitments
            .insert(issuer_record_key, issuer_record);
        state_transaction
            .world
            .privacy_roots
            .insert(root_key, root_provenance);
        state_transaction
            .world
            .privacy_root_heads
            .insert(head_key, root_head);
        Ok(())
    }
}

impl Execute for BootstrapPrivacyPgcAccountsV1 {
    fn execute(
        self,
        authority: &AccountId,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        ensure_privacy_governance(authority, state_transaction)?;

        let (expected_action_index, encoded_action_bytes) =
            preflight_privacy_action_v1(&self, "privacy PGC bootstrap", state_transaction)?;
        self.bootstrap.validate().map_err(|error| {
            invalid_privacy_parameter(format!("privacy PGC account bootstrap rejected: {error}"))
        })?;
        self.proof.validate().map_err(|error| {
            invalid_privacy_parameter(format!("privacy PGC bootstrap proof rejected: {error}"))
        })?;
        let native_proof_cap = u32::try_from(MAX_PGC_BOOTSTRAP_PROOF_BYTES_V1).map_err(|_| {
            Error::InvariantViolation(
                "native PGC bootstrap proof cap cannot be represented by consensus".into(),
            )
        })?;
        if native_proof_cap != TAIRA_PRIVACY_MAX_PGC_BOOTSTRAP_PROOF_BYTES_V1 {
            return Err(Error::InvariantViolation(
                "native and data-model PGC bootstrap proof caps differ".into(),
            ));
        }

        let current_height = state_transaction._curr_block.height().get();
        let activation_key = PrivacyActivationKeyV1::new(self.bootstrap.namespace.protocol_id());
        let activation = state_transaction
            .world
            .privacy_activations
            .get(&activation_key)
            .copied()
            .ok_or_else(|| {
                invalid_privacy_parameter("Anonymous PGC privacy protocol is not registered")
            })?;
        validate_compiled_privacy_activation_v1(&activation).map_err(|error| {
            Error::InvariantViolation(
                format!("registered Anonymous PGC activation is not executable: {error}").into(),
            )
        })?;
        activation.validate().map_err(|error| {
            invalid_privacy_parameter(format!(
                "registered Anonymous PGC activation is invalid: {error}"
            ))
        })?;
        let PrivacyProtocolLifecycleV1::Active(active) = activation.lifecycle else {
            return Err(invalid_privacy_parameter(
                "cannot bootstrap accounts before the Anonymous PGC protocol is active",
            ));
        };
        if current_height < active.state_since_height {
            return Err(invalid_privacy_parameter(format!(
                "Anonymous PGC activation is not effective until block {}",
                active.state_since_height
            )));
        }

        let head_key =
            PrivacyRootHeadKeyV1::new(self.bootstrap.namespace, PrivacyRootRoleV1::PgcAccountState)
                .map_err(invalid_privacy_parameter)?;
        let invariant_key = PrivacyPgcPoolInvariantKeyV1::new(self.bootstrap.namespace)
            .map_err(invalid_privacy_parameter)?;
        if state_transaction
            .world
            .privacy_root_heads
            .get(&head_key)
            .is_some()
        {
            return Err(invalid_privacy_parameter(
                "Anonymous PGC account state is already initialized",
            ));
        }
        if state_transaction
            .world
            .privacy_pgc_pool_invariants
            .get(&invariant_key)
            .is_some()
        {
            return Err(Error::InvariantViolation(
                "Anonymous PGC pool invariant exists without a current head".into(),
            ));
        }
        if state_transaction
            .world
            .privacy_roots
            .range(PrivacyRootKeyV1::history_range(
                self.bootstrap.namespace,
                PrivacyRootRoleV1::PgcAccountState,
            ))
            .next()
            .is_some()
        {
            return Err(Error::InvariantViolation(
                "Anonymous PGC root history exists without a current head".into(),
            ));
        }
        if state_transaction
            .world
            .privacy_pgc_accounts
            .range(PrivacyPgcAccountKeyV1::pool_range(self.bootstrap.namespace))
            .next()
            .is_some()
        {
            return Err(Error::InvariantViolation(
                "Anonymous PGC accounts exist without a current head".into(),
            ));
        }

        let computed_root = compute_privacy_pgc_account_state_root_v1(
            self.bootstrap.namespace,
            self.bootstrap.initial_epoch,
            self.bootstrap.total_supply,
            &self.bootstrap.accounts,
        )
        .map_err(invalid_privacy_parameter)?;
        if computed_root != self.bootstrap.initial_root {
            return Err(invalid_privacy_parameter(
                "privacy PGC bootstrap root does not match the canonical account table",
            ));
        }

        let bootstrap_digest = self.bootstrap.digest().map_err(|error| {
            Error::InvariantViolation(
                format!("privacy PGC bootstrap canonical encoding failed: {error}").into(),
            )
        })?;
        let namespace_encoding = norito::to_bytes(&self.bootstrap.namespace).map_err(|error| {
            Error::InvariantViolation(
                format!("privacy PGC namespace canonical encoding failed: {error}").into(),
            )
        })?;
        let native_public_keys = self
            .bootstrap
            .accounts
            .iter()
            .map(|account| {
                TwistedElGamalPublicKeyV1::from_sec1_bytes(account.public_key.as_bytes())
            })
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| {
                invalid_privacy_parameter(format!(
                    "privacy PGC bootstrap public key rejected: {error}"
                ))
            })?;
        let native_balances = self
            .bootstrap
            .accounts
            .iter()
            .map(|account| {
                TwistedElGamalCiphertextV1::from_sec1_bytes(
                    account.encrypted_balance.left.as_bytes(),
                    account.encrypted_balance.right.as_bytes(),
                )
            })
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| {
                invalid_privacy_parameter(format!(
                    "privacy PGC bootstrap ciphertext rejected: {error}"
                ))
            })?;
        let genesis_hash = state_transaction
            .block_hashes()
            .first()
            .map(|hash| *hash.as_ref())
            .ok_or_else(|| {
                Error::InvariantViolation(
                    "privacy PGC bootstrap requires a committed genesis block".into(),
                )
            })?;
        let parameters = AnonymousPgcParametersV1::get().map_err(|error| {
            Error::InvariantViolation(
                format!("native Anonymous PGC parameters are unavailable: {error}").into(),
            )
        })?;
        let native_statement = AnonymousPgcBootstrapStatementV1::new(
            &namespace_encoding,
            *self.bootstrap.initial_root.as_bytes(),
            self.bootstrap.initial_epoch,
            self.bootstrap.total_supply,
            &native_public_keys,
            &native_balances,
            TranscriptBindingV1 {
                chain_id: state_transaction.chain_id.as_str().as_bytes(),
                genesis_hash,
                action_index: expected_action_index,
                statement_digest: *bootstrap_digest.as_bytes(),
                parameter_id: *activation.parameter_id.as_bytes(),
                parameter_digest: *activation.parameter_digest.as_bytes(),
                verifier_digest: *activation.verifier_digest.as_bytes(),
                statement_schema_digest: *activation.statement_schema_digest.as_bytes(),
                engine_manifest_digest: *activation.engine_manifest_digest.as_bytes(),
                generator_digest: parameters.generator_digest(),
            },
        )
        .map_err(|error| {
            invalid_privacy_parameter(format!("privacy PGC bootstrap statement rejected: {error}"))
        })?;
        let verified = verify_bootstrap_encoded(&native_statement, self.proof.as_bytes()).map_err(
            |error| {
                invalid_privacy_parameter(format!(
                    "privacy PGC bootstrap proof verification failed: {error}"
                ))
            },
        )?;
        if verified.total_supply() != self.bootstrap.total_supply
            || verified.account_count() != self.bootstrap.accounts.len()
            || verified.bootstrap_table_digest() != native_statement.bootstrap_table_digest()
        {
            return Err(Error::InvariantViolation(
                "native PGC bootstrap verifier returned inconsistent effects".into(),
            ));
        }
        let bootstrap_proof_digest = self.proof.digest().map_err(|error| {
            Error::InvariantViolation(
                format!("verified PGC bootstrap proof digest failed: {error}").into(),
            )
        })?;
        let pool_invariant = PrivacyPgcPoolInvariantV1::new(
            self.bootstrap.total_supply,
            self.bootstrap.initial_root,
            bootstrap_digest,
            bootstrap_proof_digest,
        )
        .map_err(invalid_privacy_parameter)?;
        let account_provenance = PrivacyPgcAccountProvenanceV1::bootstrap(
            bootstrap_digest,
            bootstrap_proof_digest,
            current_height,
        )
        .map_err(invalid_privacy_parameter)?;
        let mut account_updates = Vec::with_capacity(self.bootstrap.accounts.len());
        for account in &self.bootstrap.accounts {
            let key = PrivacyPgcAccountKeyV1::new(self.bootstrap.namespace, account.public_key)
                .map_err(invalid_privacy_parameter)?;
            let state = PrivacyPgcAccountStateV1::new(
                account.encrypted_balance,
                self.bootstrap.initial_epoch,
                account_provenance,
            )
            .map_err(invalid_privacy_parameter)?;
            account_updates.push((key, state));
        }

        let root_provenance = PrivacyRootProvenanceV1::verified_bootstrap(
            bootstrap_digest,
            bootstrap_proof_digest,
            current_height,
        )
        .map_err(invalid_privacy_parameter)?;
        let root_key = PrivacyRootKeyV1::new(
            self.bootstrap.namespace,
            PrivacyRootRoleV1::PgcAccountState,
            self.bootstrap.initial_epoch,
            self.bootstrap.initial_root,
        )
        .map_err(invalid_privacy_parameter)?;
        let root_head = PrivacyRootHeadRecordV1::new(
            self.bootstrap.initial_epoch,
            self.bootstrap.initial_root,
            root_provenance,
            None,
        )
        .map_err(invalid_privacy_parameter)?;
        let removals = plan_privacy_root_history_update_v1(
            &state_transaction.world.privacy_roots,
            &[root_key],
            state_transaction
                .world
                .privacy_consensus_policy
                .get()
                .current_limits
                .retained_root_count,
        )
        .map_err(|error| {
            invalid_privacy_parameter(format!("privacy PGC bootstrap root rejected: {error}"))
        })?;
        if !removals.is_empty() {
            return Err(Error::InvariantViolation(
                "new Anonymous PGC root history unexpectedly requires pruning".into(),
            ));
        }
        state_transaction.reserve_privacy_action(expected_action_index, encoded_action_bytes)?;

        state_transaction
            .world
            .privacy_pgc_pool_invariants
            .insert(invariant_key, pool_invariant);
        for (key, state) in account_updates {
            state_transaction
                .world
                .privacy_pgc_accounts
                .insert(key, state);
        }
        state_transaction
            .world
            .privacy_roots
            .insert(root_key, root_provenance);
        state_transaction
            .world
            .privacy_root_heads
            .insert(head_key, root_head);
        Ok(())
    }
}

fn validate_zk_ace_policy_references(
    policy: &iroha_data_model::privacy::PrivacyZkAcePolicyRecordV1,
    state_transaction: &StateTransaction<'_, '_>,
) -> Result<(), Error> {
    state_transaction
        .world
        .asset_definition(&policy.asset_definition_id)
        .map_err(Error::from)?;
    for account_id in &policy.source_allowlist {
        if state_transaction.world.accounts.get(account_id).is_none() {
            return Err(invalid_privacy_parameter(format!(
                "ZK-ACE source account `{account_id}` does not exist"
            )));
        }
    }
    Ok(())
}

struct PlannedZkX509RootAppendV1 {
    root_key: PrivacyRootKeyV1,
    provenance: PrivacyRootProvenanceV1,
    head_key: PrivacyRootHeadKeyV1,
    next_head: PrivacyRootHeadRecordV1,
    removals: Vec<PrivacyRootKeyV1>,
}

fn plan_zk_x509_root_append_v1(
    publication: PrivacyRootPublicationV1,
    provenance: PrivacyRootProvenanceV1,
    state_transaction: &StateTransaction<'_, '_>,
) -> Result<PlannedZkX509RootAppendV1, Error> {
    publication.validate().map_err(|error| {
        invalid_privacy_parameter(format!("X.509 root publication rejected: {error}"))
    })?;
    provenance
        .validate()
        .map_err(|error| invalid_privacy_parameter(format!("invalid X.509 provenance: {error}")))?;
    let root_key = PrivacyRootKeyV1::new(
        publication.namespace,
        publication.role,
        publication.epoch,
        publication.root,
    )
    .map_err(invalid_privacy_parameter)?;
    let head_key = PrivacyRootHeadKeyV1::new(publication.namespace, publication.role)
        .map_err(invalid_privacy_parameter)?;
    let current_head = state_transaction
        .world
        .privacy_root_heads
        .get(&head_key)
        .copied();
    match current_head {
        None if publication.epoch != 1 => {
            return Err(invalid_privacy_parameter(
                "initial X.509 root publication must use epoch one",
            ));
        }
        Some(head) => {
            head.validate().map_err(|error| {
                Error::InvariantViolation(
                    format!("persisted X.509 root head is invalid: {error}").into(),
                )
            })?;
            let expected_epoch = head.epoch().checked_add(1).ok_or_else(|| {
                invalid_privacy_parameter("X.509 root epoch cannot advance past u64::MAX")
            })?;
            if publication.epoch != expected_epoch {
                return Err(invalid_privacy_parameter(format!(
                    "X.509 root epoch must advance exactly from {} to {expected_epoch}",
                    head.epoch()
                )));
            }
            let retained_head = PrivacyRootKeyV1::new(
                head_key.namespace(),
                head_key.role(),
                head.epoch(),
                head.root(),
            )
            .map_err(invalid_privacy_parameter)?;
            if state_transaction.world.privacy_roots.get(&retained_head) != Some(&head.provenance())
            {
                return Err(Error::InvariantViolation(
                    "X.509 root head is inconsistent with retained history".into(),
                ));
            }
        }
        None => {
            if state_transaction
                .world
                .privacy_roots
                .range(PrivacyRootKeyV1::history_range(
                    head_key.namespace(),
                    head_key.role(),
                ))
                .next()
                .is_some()
            {
                return Err(Error::InvariantViolation(
                    "X.509 root history exists without a current head".into(),
                ));
            }
        }
    }

    let removals = plan_privacy_root_history_update_v1(
        &state_transaction.world.privacy_roots,
        &[root_key],
        state_transaction
            .world
            .privacy_consensus_policy
            .get()
            .admission_retained_root_count(),
    )
    .map_err(|error| {
        invalid_privacy_parameter(format!("X.509 root publication rejected: {error}"))
    })?;
    let retention_anchor = removals
        .last()
        .map(|key| PrivacyRootRetentionAnchorV1::new(key.epoch(), key.root()))
        .transpose()
        .map_err(invalid_privacy_parameter)?
        .or_else(|| current_head.and_then(PrivacyRootHeadRecordV1::retention_anchor));
    let next_head = PrivacyRootHeadRecordV1::new(
        publication.epoch,
        publication.root,
        provenance,
        retention_anchor,
    )
    .map_err(invalid_privacy_parameter)?;
    Ok(PlannedZkX509RootAppendV1 {
        root_key,
        provenance,
        head_key,
        next_head,
        removals,
    })
}

fn plan_zk_x509_ca_root_append_v1(
    record: PrivacyZkX509TrustAnchorRecordV1,
    state_transaction: &StateTransaction<'_, '_>,
) -> Result<PlannedZkX509RootAppendV1, Error> {
    let namespace = privacy_zk_x509_ca_namespace_v1(record.trust_anchor_id)
        .map_err(invalid_privacy_parameter)?;
    let publication = PrivacyRootPublicationV1::new(
        namespace,
        PrivacyRootRoleV1::CertificateAuthorityMembership,
        record.ca_membership_root_epoch,
        record.ca_membership_root,
    )
    .map_err(|error| invalid_privacy_parameter(error.to_string()))?;
    let publication_digest = publication.digest().map_err(|error| {
        invalid_privacy_parameter(format!(
            "X.509 CA-root publication encoding failed: {error}"
        ))
    })?;
    let provenance = PrivacyRootProvenanceV1::zk_x509_ca_governance(
        publication_digest,
        publication.namespace,
        publication.epoch,
        publication.root,
        record,
        state_transaction.block_height(),
    )
    .map_err(invalid_privacy_parameter)?;
    plan_zk_x509_root_append_v1(publication, provenance, state_transaction)
}

fn apply_zk_x509_root_append_v1(
    plan: PlannedZkX509RootAppendV1,
    state_transaction: &mut StateTransaction<'_, '_>,
) {
    for key in plan.removals {
        state_transaction.world.privacy_roots.remove(key);
    }
    state_transaction
        .world
        .privacy_roots
        .insert(plan.root_key, plan.provenance);
    state_transaction
        .world
        .privacy_root_heads
        .insert(plan.head_key, plan.next_head);
}

fn validate_zk_x509_crl_freshness_v1(
    record: PrivacyZkX509CrlRecordV1,
    block_timestamp_ms: u64,
) -> Result<(), Error> {
    let block_unix_seconds = block_timestamp_ms / 1_000;
    if block_unix_seconds < record.this_update_unix_seconds
        || block_unix_seconds >= record.next_update_unix_seconds
    {
        return Err(invalid_privacy_parameter(
            "X.509 signed CRL is not current at the executing block timestamp",
        ));
    }
    let age = block_unix_seconds
        .checked_sub(record.this_update_unix_seconds)
        .ok_or_else(|| invalid_privacy_parameter("X.509 signed CRL begins in the future"))?;
    if age > ZK_X509_MAX_CRL_AGE_SECONDS_V1 {
        return Err(invalid_privacy_parameter(format!(
            "X.509 signed CRL age {age}s exceeds the {}s freshness limit",
            ZK_X509_MAX_CRL_AGE_SECONDS_V1
        )));
    }
    Ok(())
}

fn validate_current_zk_x509_ca_root_v1(
    trust_anchor: PrivacyZkX509TrustAnchorRecordV1,
    state_transaction: &StateTransaction<'_, '_>,
) -> Result<(), Error> {
    validate_privacy_zk_x509_trust_anchor_root_state_v1(
        trust_anchor,
        state_transaction
            .world
            .privacy_consensus_policy
            .get()
            .admission_retained_root_count(),
        &state_transaction.world.privacy_roots,
        &state_transaction.world.privacy_root_heads,
    )
    .map_err(|error| {
        Error::InvariantViolation(
            format!("persisted X.509 CA-root state is invalid: {error}").into(),
        )
    })
}

fn preflight_privacy_action_v1<T: norito::codec::Encode>(
    instruction: &T,
    label: &str,
    state_transaction: &StateTransaction<'_, '_>,
) -> Result<(u32, u64), Error> {
    let encoded_action_bytes = norito::to_bytes(instruction)
        .ok()
        .and_then(|bytes| u64::try_from(bytes.len()).ok())
        .ok_or_else(|| {
            Error::InvariantViolation(format!("{label} canonical encoding failed").into())
        })?;
    let expected_action_index = state_transaction.next_privacy_action_index();
    state_transaction.preflight_privacy_action(expected_action_index, encoded_action_bytes)?;
    Ok((expected_action_index, encoded_action_bytes))
}

fn commit_privacy_record_v1(
    action: (u32, u64),
    key: PrivacyCommitmentKeyV1,
    record: PrivacyStateItemRecordV1,
    state_transaction: &mut StateTransaction<'_, '_>,
) -> Result<(), Error> {
    let (expected_action_index, encoded_action_bytes) = action;
    state_transaction.reserve_privacy_action(expected_action_index, encoded_action_bytes)?;
    state_transaction
        .world
        .privacy_commitments
        .insert(key, record);
    Ok(())
}

fn x509_trust_anchor_lineage_revision_count_v1(
    trust_anchor_id: iroha_data_model::privacy::PrivacyIssuerIdV1,
    state_transaction: &StateTransaction<'_, '_>,
) -> Result<usize, Error> {
    let mut count = 0usize;
    for _ in state_transaction.world.privacy_commitments.range(
        PrivacyCommitmentKeyV1::zk_x509_trust_anchor_lineage_range(trust_anchor_id),
    ) {
        count = count.checked_add(1).ok_or_else(|| {
            Error::InvariantViolation("X.509 trust-anchor lineage count overflow".into())
        })?;
        if count > ZK_X509_MAX_RECORD_REVISIONS_PER_LINEAGE_V1 {
            return Err(Error::InvariantViolation(
                "persisted X.509 trust-anchor lineage exceeds its revision cap".into(),
            ));
        }
    }
    Ok(count)
}

fn x509_certificate_policy_lineage_revision_count_v1(
    trust_anchor_id: iroha_data_model::privacy::PrivacyIssuerIdV1,
    policy_id: iroha_data_model::privacy::PrivacyPolicyIdV1,
    state_transaction: &StateTransaction<'_, '_>,
) -> Result<usize, Error> {
    let mut count = 0usize;
    for _ in state_transaction.world.privacy_commitments.range(
        PrivacyCommitmentKeyV1::zk_x509_certificate_policy_lineage_range(
            trust_anchor_id,
            policy_id,
        ),
    ) {
        count = count.checked_add(1).ok_or_else(|| {
            Error::InvariantViolation("X.509 certificate-policy lineage count overflow".into())
        })?;
        if count > ZK_X509_MAX_RECORD_REVISIONS_PER_LINEAGE_V1 {
            return Err(Error::InvariantViolation(
                "persisted X.509 certificate-policy lineage exceeds its revision cap".into(),
            ));
        }
    }
    Ok(count)
}

fn require_registered_zk_ace_protocol(
    state_transaction: &StateTransaction<'_, '_>,
) -> Result<(), Error> {
    let activation_key = PrivacyActivationKeyV1::new(PrivacyProtocolIdV1::ZkAcePqAuthorizationV0);
    let activation = state_transaction
        .world
        .privacy_activations
        .get(&activation_key)
        .ok_or_else(|| invalid_privacy_parameter("ZK-ACE privacy protocol is not registered"))?;
    activation.validate().map_err(|error| {
        Error::InvariantViolation(
            format!("registered ZK-ACE activation is invalid: {error}").into(),
        )
    })?;
    validate_compiled_privacy_activation_v1(activation).map_err(|error| {
        Error::InvariantViolation(
            format!("registered ZK-ACE activation is not executable: {error}").into(),
        )
    })
}

fn require_registered_bootle_lantern_protocol(
    state_transaction: &StateTransaction<'_, '_>,
) -> Result<(), Error> {
    let protocol_id = PrivacyProtocolIdV1::IrohaBootleLanternAnoncredV1;
    let activation = state_transaction
        .world
        .privacy_activations
        .get(&PrivacyActivationKeyV1::new(protocol_id))
        .ok_or_else(|| {
            invalid_privacy_parameter("Bootle/Lantern privacy protocol is not registered")
        })?;
    if activation.protocol_id != protocol_id {
        return Err(Error::InvariantViolation(
            "registered Bootle/Lantern activation has a mismatched protocol id".into(),
        ));
    }
    activation.validate().map_err(|error| {
        Error::InvariantViolation(
            format!("registered Bootle/Lantern activation is invalid: {error}").into(),
        )
    })?;
    validate_compiled_privacy_activation_v1(activation).map_err(|error| {
        Error::InvariantViolation(
            format!("registered Bootle/Lantern activation is not executable: {error}").into(),
        )
    })
}

fn require_registered_vega_protocol(
    state_transaction: &StateTransaction<'_, '_>,
) -> Result<(), Error> {
    let protocol_id = PrivacyProtocolIdV1::VegaExistingCredentialZkV0;
    let activation = state_transaction
        .world
        .privacy_activations
        .get(&PrivacyActivationKeyV1::new(protocol_id))
        .ok_or_else(|| invalid_privacy_parameter("Vega privacy protocol is not registered"))?;
    if activation.protocol_id != protocol_id {
        return Err(Error::InvariantViolation(
            "registered Vega activation has a mismatched protocol id".into(),
        ));
    }
    activation.validate().map_err(|error| {
        Error::InvariantViolation(format!("registered Vega activation is invalid: {error}").into())
    })?;
    validate_compiled_privacy_activation_v1(activation).map_err(|error| {
        Error::InvariantViolation(
            format!("registered Vega activation is not executable: {error}").into(),
        )
    })
}

impl Execute for RegisterPrivacyZkX509TrustAnchorV1 {
    fn execute(
        self,
        authority: &AccountId,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        ensure_privacy_governance(authority, state_transaction)?;
        let action = preflight_privacy_action_v1(
            &self,
            "X.509 trust-anchor registration",
            state_transaction,
        )?;
        self.record.validate_initial().map_err(|error| {
            invalid_privacy_parameter(format!("X.509 trust-anchor registration rejected: {error}"))
        })?;
        let (trust_anchor_count, _) = privacy_zk_x509_governance_record_counts_v1(
            &state_transaction.world.privacy_commitments,
        )
        .map_err(|error| {
            Error::InvariantViolation(
                format!("persisted X.509 governance state is invalid: {error}").into(),
            )
        })?;
        if trust_anchor_count >= ZK_X509_MAX_TRUST_ANCHOR_RECORDS_V1 {
            return Err(invalid_privacy_parameter(format!(
                "X.509 trust-anchor registry is full at {} revisions",
                ZK_X509_MAX_TRUST_ANCHOR_RECORDS_V1
            )));
        }
        if x509_trust_anchor_lineage_revision_count_v1(
            self.record.trust_anchor_id,
            state_transaction,
        )? != 0
        {
            return Err(invalid_privacy_parameter(
                "X.509 trust-anchor lineage is already registered",
            ));
        }
        let key = PrivacyCommitmentKeyV1::zk_x509_trust_anchor_revision(
            self.record.trust_anchor_id,
            self.record.record_epoch,
        )
        .map_err(invalid_privacy_parameter)?;
        let state_record = PrivacyStateItemRecordV1::zk_x509_trust_anchor_governance(
            self.record,
            state_transaction.block_height(),
        )
        .map_err(invalid_privacy_parameter)?;
        let root_plan = plan_zk_x509_ca_root_append_v1(self.record, state_transaction)?;

        commit_privacy_record_v1(action, key, state_record, state_transaction)?;
        apply_zk_x509_root_append_v1(root_plan, state_transaction);
        Ok(())
    }
}

impl Execute for RotatePrivacyZkX509TrustAnchorV1 {
    fn execute(
        self,
        authority: &AccountId,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        ensure_privacy_governance(authority, state_transaction)?;
        let action =
            preflight_privacy_action_v1(&self, "X.509 trust-anchor rotation", state_transaction)?;
        if self.expected_current_record_digest.is_zero() {
            return Err(invalid_privacy_parameter(
                "X.509 expected current trust-anchor digest must be non-zero",
            ));
        }
        let (trust_anchor_count, _) = privacy_zk_x509_governance_record_counts_v1(
            &state_transaction.world.privacy_commitments,
        )
        .map_err(|error| {
            Error::InvariantViolation(
                format!("persisted X.509 governance state is invalid: {error}").into(),
            )
        })?;
        if trust_anchor_count >= ZK_X509_MAX_TRUST_ANCHOR_RECORDS_V1 {
            return Err(invalid_privacy_parameter(format!(
                "X.509 trust-anchor registry is full at {} revisions",
                ZK_X509_MAX_TRUST_ANCHOR_RECORDS_V1
            )));
        }
        let lineage_count = x509_trust_anchor_lineage_revision_count_v1(
            self.successor.trust_anchor_id,
            state_transaction,
        )?;
        if lineage_count >= ZK_X509_MAX_RECORD_REVISIONS_PER_LINEAGE_V1 {
            return Err(invalid_privacy_parameter(format!(
                "X.509 trust-anchor lineage is full at {} revisions",
                ZK_X509_MAX_RECORD_REVISIONS_PER_LINEAGE_V1
            )));
        }
        let current = load_privacy_zk_x509_trust_anchor_v1(
            self.successor.trust_anchor_id,
            &state_transaction.world.privacy_commitments,
        )
        .map_err(|error| {
            invalid_privacy_parameter(format!("X.509 trust-anchor rotation rejected: {error}"))
        })?;
        if current.record_digest != self.expected_current_record_digest {
            return Err(invalid_privacy_parameter(
                "X.509 trust-anchor rotation expected a stale or substituted current revision",
            ));
        }
        validate_zk_x509_trust_anchor_rotation_v1(&current, &self.successor).map_err(|error| {
            invalid_privacy_parameter(format!("X.509 trust-anchor rotation rejected: {error}"))
        })?;
        let key = PrivacyCommitmentKeyV1::zk_x509_trust_anchor_revision(
            self.successor.trust_anchor_id,
            self.successor.record_epoch,
        )
        .map_err(invalid_privacy_parameter)?;
        if state_transaction
            .world
            .privacy_commitments
            .get(&key)
            .is_some()
        {
            return Err(invalid_privacy_parameter(
                "X.509 trust-anchor successor revision already exists",
            ));
        }
        let state_record = PrivacyStateItemRecordV1::zk_x509_trust_anchor_governance(
            self.successor,
            state_transaction.block_height(),
        )
        .map_err(invalid_privacy_parameter)?;
        let root_plan = plan_zk_x509_ca_root_append_v1(self.successor, state_transaction)?;

        commit_privacy_record_v1(action, key, state_record, state_transaction)?;
        apply_zk_x509_root_append_v1(root_plan, state_transaction);
        Ok(())
    }
}

impl Execute for RevokePrivacyZkX509TrustAnchorV1 {
    fn execute(
        self,
        authority: &AccountId,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        ensure_privacy_governance(authority, state_transaction)?;
        let action =
            preflight_privacy_action_v1(&self, "X.509 trust-anchor revocation", state_transaction)?;
        if self.expected_current_record_digest.is_zero() {
            return Err(invalid_privacy_parameter(
                "X.509 expected current trust-anchor digest must be non-zero",
            ));
        }
        let (trust_anchor_count, _) = privacy_zk_x509_governance_record_counts_v1(
            &state_transaction.world.privacy_commitments,
        )
        .map_err(|error| {
            Error::InvariantViolation(
                format!("persisted X.509 governance state is invalid: {error}").into(),
            )
        })?;
        if trust_anchor_count >= ZK_X509_MAX_TRUST_ANCHOR_RECORDS_V1 {
            return Err(invalid_privacy_parameter(format!(
                "X.509 trust-anchor registry is full at {} revisions",
                ZK_X509_MAX_TRUST_ANCHOR_RECORDS_V1
            )));
        }
        let lineage_count = x509_trust_anchor_lineage_revision_count_v1(
            self.successor.trust_anchor_id,
            state_transaction,
        )?;
        if lineage_count >= ZK_X509_MAX_RECORD_REVISIONS_PER_LINEAGE_V1 {
            return Err(invalid_privacy_parameter(format!(
                "X.509 trust-anchor lineage is full at {} revisions",
                ZK_X509_MAX_RECORD_REVISIONS_PER_LINEAGE_V1
            )));
        }
        let current = load_privacy_zk_x509_trust_anchor_v1(
            self.successor.trust_anchor_id,
            &state_transaction.world.privacy_commitments,
        )
        .map_err(|error| {
            invalid_privacy_parameter(format!("X.509 trust-anchor revocation rejected: {error}"))
        })?;
        if current.record_digest != self.expected_current_record_digest {
            return Err(invalid_privacy_parameter(
                "X.509 trust-anchor revocation expected a stale or substituted current revision",
            ));
        }
        validate_zk_x509_trust_anchor_revocation_v1(&current, &self.successor).map_err(
            |error| {
                invalid_privacy_parameter(format!(
                    "X.509 trust-anchor revocation rejected: {error}"
                ))
            },
        )?;
        validate_privacy_zk_x509_trust_anchor_revocation_dependencies_v1(
            self.successor.trust_anchor_id,
            &state_transaction.world.privacy_commitments,
        )
        .map_err(|error| {
            invalid_privacy_parameter(format!("X.509 trust-anchor revocation rejected: {error}"))
        })?;
        let key = PrivacyCommitmentKeyV1::zk_x509_trust_anchor_revision(
            self.successor.trust_anchor_id,
            self.successor.record_epoch,
        )
        .map_err(invalid_privacy_parameter)?;
        if state_transaction
            .world
            .privacy_commitments
            .get(&key)
            .is_some()
        {
            return Err(invalid_privacy_parameter(
                "X.509 trust-anchor successor revision already exists",
            ));
        }
        let state_record = PrivacyStateItemRecordV1::zk_x509_trust_anchor_governance(
            self.successor,
            state_transaction.block_height(),
        )
        .map_err(invalid_privacy_parameter)?;

        commit_privacy_record_v1(action, key, state_record, state_transaction)?;
        Ok(())
    }
}

impl Execute for RegisterPrivacyZkX509CertificatePolicyV1 {
    fn execute(
        self,
        authority: &AccountId,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        ensure_privacy_governance(authority, state_transaction)?;
        let action = preflight_privacy_action_v1(
            &self,
            "X.509 certificate-policy registration",
            state_transaction,
        )?;
        self.record.validate_initial().map_err(|error| {
            invalid_privacy_parameter(format!(
                "X.509 certificate-policy registration rejected: {error}"
            ))
        })?;
        let (_, policy_count) = privacy_zk_x509_governance_record_counts_v1(
            &state_transaction.world.privacy_commitments,
        )
        .map_err(|error| {
            Error::InvariantViolation(
                format!("persisted X.509 governance state is invalid: {error}").into(),
            )
        })?;
        if policy_count >= ZK_X509_MAX_CERTIFICATE_POLICY_RECORDS_V1 {
            return Err(invalid_privacy_parameter(format!(
                "X.509 certificate-policy registry is full at {} revisions",
                ZK_X509_MAX_CERTIFICATE_POLICY_RECORDS_V1
            )));
        }
        let trust_anchor = load_privacy_zk_x509_trust_anchor_v1(
            self.record.trust_anchor_id,
            &state_transaction.world.privacy_commitments,
        )
        .map_err(|error| {
            invalid_privacy_parameter(format!(
                "X.509 certificate-policy registration requires a trust anchor: {error}"
            ))
        })?;
        if trust_anchor.lifecycle != PrivacyZkX509RecordLifecycleV1::Active {
            return Err(invalid_privacy_parameter(
                "X.509 certificate-policy registration requires an active trust anchor",
            ));
        }
        validate_current_zk_x509_ca_root_v1(trust_anchor, state_transaction)?;
        if x509_certificate_policy_lineage_revision_count_v1(
            self.record.trust_anchor_id,
            self.record.policy_id,
            state_transaction,
        )? != 0
        {
            return Err(invalid_privacy_parameter(
                "X.509 certificate-policy lineage is already registered",
            ));
        }
        let key = PrivacyCommitmentKeyV1::zk_x509_certificate_policy_revision(
            self.record.trust_anchor_id,
            self.record.policy_id,
            self.record.record_epoch,
        )
        .map_err(invalid_privacy_parameter)?;
        let state_record = PrivacyStateItemRecordV1::zk_x509_certificate_policy_governance(
            self.record,
            state_transaction.block_height(),
        )
        .map_err(invalid_privacy_parameter)?;

        commit_privacy_record_v1(action, key, state_record, state_transaction)?;
        Ok(())
    }
}

impl Execute for RotatePrivacyZkX509CertificatePolicyV1 {
    fn execute(
        self,
        authority: &AccountId,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        ensure_privacy_governance(authority, state_transaction)?;
        let action = preflight_privacy_action_v1(
            &self,
            "X.509 certificate-policy rotation",
            state_transaction,
        )?;
        if self.expected_current_record_digest.is_zero() {
            return Err(invalid_privacy_parameter(
                "X.509 expected current certificate-policy digest must be non-zero",
            ));
        }
        let (_, policy_count) = privacy_zk_x509_governance_record_counts_v1(
            &state_transaction.world.privacy_commitments,
        )
        .map_err(|error| {
            Error::InvariantViolation(
                format!("persisted X.509 governance state is invalid: {error}").into(),
            )
        })?;
        if policy_count >= ZK_X509_MAX_CERTIFICATE_POLICY_RECORDS_V1 {
            return Err(invalid_privacy_parameter(format!(
                "X.509 certificate-policy registry is full at {} revisions",
                ZK_X509_MAX_CERTIFICATE_POLICY_RECORDS_V1
            )));
        }
        let trust_anchor = load_privacy_zk_x509_trust_anchor_v1(
            self.successor.trust_anchor_id,
            &state_transaction.world.privacy_commitments,
        )
        .map_err(|error| {
            invalid_privacy_parameter(format!(
                "X.509 certificate-policy rotation requires a trust anchor: {error}"
            ))
        })?;
        if trust_anchor.lifecycle != PrivacyZkX509RecordLifecycleV1::Active {
            return Err(invalid_privacy_parameter(
                "X.509 certificate-policy rotation requires an active trust anchor",
            ));
        }
        validate_current_zk_x509_ca_root_v1(trust_anchor, state_transaction)?;
        let lineage_count = x509_certificate_policy_lineage_revision_count_v1(
            self.successor.trust_anchor_id,
            self.successor.policy_id,
            state_transaction,
        )?;
        if lineage_count >= ZK_X509_MAX_RECORD_REVISIONS_PER_LINEAGE_V1 {
            return Err(invalid_privacy_parameter(format!(
                "X.509 certificate-policy lineage is full at {} revisions",
                ZK_X509_MAX_RECORD_REVISIONS_PER_LINEAGE_V1
            )));
        }
        let current = load_privacy_zk_x509_certificate_policy_v1(
            self.successor.trust_anchor_id,
            self.successor.policy_id,
            &state_transaction.world.privacy_commitments,
        )
        .map_err(|error| {
            invalid_privacy_parameter(format!(
                "X.509 certificate-policy rotation rejected: {error}"
            ))
        })?;
        if current.record_digest != self.expected_current_record_digest {
            return Err(invalid_privacy_parameter(
                "X.509 certificate-policy rotation expected a stale or substituted current revision",
            ));
        }
        validate_zk_x509_certificate_policy_rotation_v1(&current, &self.successor).map_err(
            |error| {
                invalid_privacy_parameter(format!(
                    "X.509 certificate-policy rotation rejected: {error}"
                ))
            },
        )?;
        let key = PrivacyCommitmentKeyV1::zk_x509_certificate_policy_revision(
            self.successor.trust_anchor_id,
            self.successor.policy_id,
            self.successor.record_epoch,
        )
        .map_err(invalid_privacy_parameter)?;
        if state_transaction
            .world
            .privacy_commitments
            .get(&key)
            .is_some()
        {
            return Err(invalid_privacy_parameter(
                "X.509 certificate-policy successor revision already exists",
            ));
        }
        let state_record = PrivacyStateItemRecordV1::zk_x509_certificate_policy_governance(
            self.successor,
            state_transaction.block_height(),
        )
        .map_err(invalid_privacy_parameter)?;

        commit_privacy_record_v1(action, key, state_record, state_transaction)?;
        Ok(())
    }
}

impl Execute for RevokePrivacyZkX509CertificatePolicyV1 {
    fn execute(
        self,
        authority: &AccountId,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        ensure_privacy_governance(authority, state_transaction)?;
        let action = preflight_privacy_action_v1(
            &self,
            "X.509 certificate-policy revocation",
            state_transaction,
        )?;
        if self.expected_current_record_digest.is_zero() {
            return Err(invalid_privacy_parameter(
                "X.509 expected current certificate-policy digest must be non-zero",
            ));
        }
        let (_, policy_count) = privacy_zk_x509_governance_record_counts_v1(
            &state_transaction.world.privacy_commitments,
        )
        .map_err(|error| {
            Error::InvariantViolation(
                format!("persisted X.509 governance state is invalid: {error}").into(),
            )
        })?;
        if policy_count >= ZK_X509_MAX_CERTIFICATE_POLICY_RECORDS_V1 {
            return Err(invalid_privacy_parameter(format!(
                "X.509 certificate-policy registry is full at {} revisions",
                ZK_X509_MAX_CERTIFICATE_POLICY_RECORDS_V1
            )));
        }
        load_privacy_zk_x509_trust_anchor_v1(
            self.successor.trust_anchor_id,
            &state_transaction.world.privacy_commitments,
        )
        .map_err(|error| {
            invalid_privacy_parameter(format!(
                "X.509 certificate-policy revocation requires a trust anchor: {error}"
            ))
        })?;
        let lineage_count = x509_certificate_policy_lineage_revision_count_v1(
            self.successor.trust_anchor_id,
            self.successor.policy_id,
            state_transaction,
        )?;
        if lineage_count >= ZK_X509_MAX_RECORD_REVISIONS_PER_LINEAGE_V1 {
            return Err(invalid_privacy_parameter(format!(
                "X.509 certificate-policy lineage is full at {} revisions",
                ZK_X509_MAX_RECORD_REVISIONS_PER_LINEAGE_V1
            )));
        }
        let current = load_privacy_zk_x509_certificate_policy_v1(
            self.successor.trust_anchor_id,
            self.successor.policy_id,
            &state_transaction.world.privacy_commitments,
        )
        .map_err(|error| {
            invalid_privacy_parameter(format!(
                "X.509 certificate-policy revocation rejected: {error}"
            ))
        })?;
        if current.record_digest != self.expected_current_record_digest {
            return Err(invalid_privacy_parameter(
                "X.509 certificate-policy revocation expected a stale or substituted current revision",
            ));
        }
        validate_zk_x509_certificate_policy_revocation_v1(&current, &self.successor).map_err(
            |error| {
                invalid_privacy_parameter(format!(
                    "X.509 certificate-policy revocation rejected: {error}"
                ))
            },
        )?;
        validate_privacy_zk_x509_policy_revocation_dependencies_v1(
            self.successor.trust_anchor_id,
            self.successor.policy_id,
            &state_transaction.world.privacy_commitments,
        )
        .map_err(|error| {
            invalid_privacy_parameter(format!(
                "X.509 certificate-policy revocation rejected: {error}"
            ))
        })?;
        let key = PrivacyCommitmentKeyV1::zk_x509_certificate_policy_revision(
            self.successor.trust_anchor_id,
            self.successor.policy_id,
            self.successor.record_epoch,
        )
        .map_err(invalid_privacy_parameter)?;
        if state_transaction
            .world
            .privacy_commitments
            .get(&key)
            .is_some()
        {
            return Err(invalid_privacy_parameter(
                "X.509 certificate-policy successor revision already exists",
            ));
        }
        let state_record = PrivacyStateItemRecordV1::zk_x509_certificate_policy_governance(
            self.successor,
            state_transaction.block_height(),
        )
        .map_err(invalid_privacy_parameter)?;

        commit_privacy_record_v1(action, key, state_record, state_transaction)?;
        Ok(())
    }
}

impl Execute for RegisterPrivacyZkX509CrlV1 {
    fn execute(
        self,
        authority: &AccountId,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        ensure_privacy_governance(authority, state_transaction)?;
        let action =
            preflight_privacy_action_v1(&self, "X.509 signed-CRL registration", state_transaction)?;
        self.record.validate_initial().map_err(|error| {
            invalid_privacy_parameter(format!("X.509 signed-CRL registration rejected: {error}"))
        })?;
        let crl_lineage_count =
            privacy_zk_x509_crl_lineage_count_v1(&state_transaction.world.privacy_commitments)
                .map_err(|error| {
                    Error::InvariantViolation(
                        format!("persisted X.509 governance state is invalid: {error}").into(),
                    )
                })?;
        if crl_lineage_count >= ZK_X509_MAX_CRL_LINEAGES_V1 {
            return Err(invalid_privacy_parameter(format!(
                "X.509 signed-CRL registry is full at {} lineages",
                ZK_X509_MAX_CRL_LINEAGES_V1
            )));
        }
        let trust_anchor = load_privacy_zk_x509_trust_anchor_v1(
            self.record.trust_anchor_id,
            &state_transaction.world.privacy_commitments,
        )
        .map_err(|error| {
            invalid_privacy_parameter(format!(
                "X.509 signed-CRL registration requires a trust anchor: {error}"
            ))
        })?;
        if trust_anchor.lifecycle != PrivacyZkX509RecordLifecycleV1::Active {
            return Err(invalid_privacy_parameter(
                "X.509 signed-CRL registration requires an active trust anchor",
            ));
        }
        validate_current_zk_x509_ca_root_v1(trust_anchor, state_transaction)?;
        let certificate_policy = load_privacy_zk_x509_certificate_policy_v1(
            self.record.trust_anchor_id,
            self.record.certificate_policy_id,
            &state_transaction.world.privacy_commitments,
        )
        .map_err(|error| {
            invalid_privacy_parameter(format!(
                "X.509 signed-CRL registration requires a certificate policy: {error}"
            ))
        })?;
        if certificate_policy.lifecycle != PrivacyZkX509RecordLifecycleV1::Active {
            return Err(invalid_privacy_parameter(
                "X.509 signed-CRL registration requires an active certificate policy",
            ));
        }
        validate_zk_x509_crl_freshness_v1(
            self.record,
            state_transaction.block_unix_timestamp_ms(),
        )?;
        let key = PrivacyCommitmentKeyV1::zk_x509_crl_current(
            self.record.trust_anchor_id,
            self.record.certificate_policy_id,
        )
        .map_err(invalid_privacy_parameter)?;
        if state_transaction
            .world
            .privacy_commitments
            .get(&key)
            .is_some()
        {
            return Err(invalid_privacy_parameter(
                "X.509 signed-CRL lineage is already registered",
            ));
        }
        let state_record = PrivacyStateItemRecordV1::zk_x509_crl_governance(
            self.record,
            state_transaction.block_height(),
        )
        .map_err(invalid_privacy_parameter)?;
        commit_privacy_record_v1(action, key, state_record, state_transaction)?;
        Ok(())
    }
}

impl Execute for RotatePrivacyZkX509CrlV1 {
    fn execute(
        self,
        authority: &AccountId,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        ensure_privacy_governance(authority, state_transaction)?;
        let action =
            preflight_privacy_action_v1(&self, "X.509 signed-CRL rotation", state_transaction)?;
        if self.expected_current_record_digest.is_zero() {
            return Err(invalid_privacy_parameter(
                "X.509 expected current signed-CRL digest must be non-zero",
            ));
        }
        let retained_root_count = state_transaction
            .world
            .privacy_consensus_policy
            .get()
            .admission_retained_root_count();
        let authoritative = load_privacy_zk_x509_authoritative_state_v1(
            self.successor.trust_anchor_id,
            self.successor.certificate_policy_id,
            retained_root_count,
            &state_transaction.world.privacy_commitments,
            &state_transaction.world.privacy_roots,
            &state_transaction.world.privacy_root_heads,
        )
        .map_err(|error| {
            invalid_privacy_parameter(format!("X.509 signed-CRL rotation rejected: {error}"))
        })?;
        let current = authoritative.crl_record();
        if current.record_digest != self.expected_current_record_digest {
            return Err(invalid_privacy_parameter(
                "X.509 signed-CRL rotation expected a stale or substituted current revision",
            ));
        }
        validate_zk_x509_crl_rotation_v1(&current, &self.successor).map_err(|error| {
            invalid_privacy_parameter(format!("X.509 signed-CRL rotation rejected: {error}"))
        })?;
        validate_zk_x509_crl_freshness_v1(
            self.successor,
            state_transaction.block_unix_timestamp_ms(),
        )?;
        let key = PrivacyCommitmentKeyV1::zk_x509_crl_current(
            self.successor.trust_anchor_id,
            self.successor.certificate_policy_id,
        )
        .map_err(invalid_privacy_parameter)?;
        let state_record = PrivacyStateItemRecordV1::zk_x509_crl_governance(
            self.successor,
            state_transaction.block_height(),
        )
        .map_err(invalid_privacy_parameter)?;
        commit_privacy_record_v1(action, key, state_record, state_transaction)?;
        Ok(())
    }
}

impl Execute for RevokePrivacyZkX509CrlV1 {
    fn execute(
        self,
        authority: &AccountId,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        ensure_privacy_governance(authority, state_transaction)?;
        let action =
            preflight_privacy_action_v1(&self, "X.509 signed-CRL revocation", state_transaction)?;
        if self.expected_current_record_digest.is_zero() {
            return Err(invalid_privacy_parameter(
                "X.509 expected current signed-CRL digest must be non-zero",
            ));
        }
        let retained_root_count = state_transaction
            .world
            .privacy_consensus_policy
            .get()
            .admission_retained_root_count();
        let authoritative = load_privacy_zk_x509_authoritative_state_v1(
            self.successor.trust_anchor_id,
            self.successor.certificate_policy_id,
            retained_root_count,
            &state_transaction.world.privacy_commitments,
            &state_transaction.world.privacy_roots,
            &state_transaction.world.privacy_root_heads,
        )
        .map_err(|error| {
            invalid_privacy_parameter(format!("X.509 signed-CRL revocation rejected: {error}"))
        })?;
        let current = authoritative.crl_record();
        if current.record_digest != self.expected_current_record_digest {
            return Err(invalid_privacy_parameter(
                "X.509 signed-CRL revocation expected a stale or substituted current revision",
            ));
        }
        validate_zk_x509_crl_revocation_v1(&current, &self.successor).map_err(|error| {
            invalid_privacy_parameter(format!("X.509 signed-CRL revocation rejected: {error}"))
        })?;
        let key = PrivacyCommitmentKeyV1::zk_x509_crl_current(
            self.successor.trust_anchor_id,
            self.successor.certificate_policy_id,
        )
        .map_err(invalid_privacy_parameter)?;
        let state_record = PrivacyStateItemRecordV1::zk_x509_crl_governance(
            self.successor,
            state_transaction.block_height(),
        )
        .map_err(invalid_privacy_parameter)?;

        commit_privacy_record_v1(action, key, state_record, state_transaction)?;
        Ok(())
    }
}

impl Execute for RegisterPrivacyZkAcePolicyV1 {
    fn execute(
        self,
        authority: &AccountId,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        ensure_privacy_governance(authority, state_transaction)?;
        let action =
            preflight_privacy_action_v1(&self, "ZK-ACE policy registration", state_transaction)?;
        require_registered_zk_ace_protocol(state_transaction)?;
        self.policy.validate_initial().map_err(|error| {
            invalid_privacy_parameter(format!("ZK-ACE policy registration rejected: {error}"))
        })?;
        validate_zk_ace_policy_references(&self.policy, state_transaction)?;
        let policy_count = privacy_zk_ace_policy_count_v1(
            &state_transaction.world.privacy_commitments,
        )
        .map_err(|error| {
            Error::InvariantViolation(
                format!("persisted ZK-ACE policy registry is invalid: {error}").into(),
            )
        })?;
        if policy_count >= PRIVACY_ZK_ACE_MAX_POLICIES_V1 {
            return Err(invalid_privacy_parameter(format!(
                "ZK-ACE policy registry is full at {} policies",
                PRIVACY_ZK_ACE_MAX_POLICIES_V1
            )));
        }
        let key = PrivacyCommitmentKeyV1::zk_ace_policy(self.policy.policy_id)
            .map_err(invalid_privacy_parameter)?;
        if state_transaction
            .world
            .privacy_commitments
            .get(&key)
            .is_some()
        {
            return Err(invalid_privacy_parameter(
                "ZK-ACE policy id is already registered",
            ));
        }
        let record = PrivacyStateItemRecordV1::zk_ace_policy_governance(
            self.policy,
            state_transaction.block_height(),
        )
        .map_err(invalid_privacy_parameter)?;

        commit_privacy_record_v1(action, key, record, state_transaction)?;
        Ok(())
    }
}

impl Execute for RotatePrivacyZkAcePolicyV1 {
    fn execute(
        self,
        authority: &AccountId,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        ensure_privacy_governance(authority, state_transaction)?;
        let action =
            preflight_privacy_action_v1(&self, "ZK-ACE policy rotation", state_transaction)?;
        require_registered_zk_ace_protocol(state_transaction)?;
        if self.expected_current_record_digest.is_zero() {
            return Err(invalid_privacy_parameter(
                "ZK-ACE expected current policy digest must be non-zero",
            ));
        }
        let current = load_privacy_zk_ace_policy_v1(
            self.successor.policy_id,
            &state_transaction.world.privacy_commitments,
        )
        .map_err(|error| {
            Error::InvariantViolation(
                format!("trusted ZK-ACE policy state failed validation: {error}").into(),
            )
        })?;
        if current.record_digest != self.expected_current_record_digest {
            return Err(invalid_privacy_parameter(
                "ZK-ACE policy rotation expected a stale or substituted current record",
            ));
        }
        validate_zk_ace_policy_rotation_v1(&current, &self.successor).map_err(|error| {
            invalid_privacy_parameter(format!("ZK-ACE policy rotation rejected: {error}"))
        })?;
        validate_zk_ace_policy_references(&self.successor, state_transaction)?;
        let key = PrivacyCommitmentKeyV1::zk_ace_policy(current.policy_id)
            .map_err(invalid_privacy_parameter)?;
        let record = PrivacyStateItemRecordV1::zk_ace_policy_governance(
            self.successor,
            state_transaction.block_height(),
        )
        .map_err(invalid_privacy_parameter)?;

        commit_privacy_record_v1(action, key, record, state_transaction)?;
        Ok(())
    }
}

impl Execute for RevokePrivacyZkAcePolicyV1 {
    fn execute(
        self,
        authority: &AccountId,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        ensure_privacy_governance(authority, state_transaction)?;
        let action =
            preflight_privacy_action_v1(&self, "ZK-ACE policy revocation", state_transaction)?;
        require_registered_zk_ace_protocol(state_transaction)?;
        if self.expected_current_record_digest.is_zero() {
            return Err(invalid_privacy_parameter(
                "ZK-ACE expected current policy digest must be non-zero",
            ));
        }
        let current = load_privacy_zk_ace_policy_v1(
            self.successor.policy_id,
            &state_transaction.world.privacy_commitments,
        )
        .map_err(|error| {
            Error::InvariantViolation(
                format!("trusted ZK-ACE policy state failed validation: {error}").into(),
            )
        })?;
        if current.record_digest != self.expected_current_record_digest {
            return Err(invalid_privacy_parameter(
                "ZK-ACE policy revocation expected a stale or substituted current record",
            ));
        }
        validate_zk_ace_policy_revocation_v1(&current, &self.successor).map_err(|error| {
            invalid_privacy_parameter(format!("ZK-ACE policy revocation rejected: {error}"))
        })?;
        if self.successor.lifecycle != PrivacyZkAcePolicyLifecycleV1::Revoked {
            return Err(invalid_privacy_parameter(
                "ZK-ACE policy revocation successor must be revoked",
            ));
        }
        let key = PrivacyCommitmentKeyV1::zk_ace_policy(current.policy_id)
            .map_err(invalid_privacy_parameter)?;
        let record = PrivacyStateItemRecordV1::zk_ace_policy_governance(
            self.successor,
            state_transaction.block_height(),
        )
        .map_err(invalid_privacy_parameter)?;

        commit_privacy_record_v1(action, key, record, state_transaction)?;
        Ok(())
    }
}

impl Execute for RegisterPrivacyBootleLanternIssuerPolicyV1 {
    fn execute(
        self,
        authority: &AccountId,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        ensure_privacy_governance(authority, state_transaction)?;
        let action = preflight_privacy_action_v1(
            &self,
            "Bootle/Lantern issuer-policy registration",
            state_transaction,
        )?;
        require_registered_bootle_lantern_protocol(state_transaction)?;
        self.policy.validate_initial().map_err(|error| {
            invalid_privacy_parameter(format!(
                "Bootle/Lantern issuer-policy registration rejected: {error}"
            ))
        })?;
        let policy_count = privacy_bootle_lantern_issuer_policy_count_v1(
            &state_transaction.world.privacy_commitments,
        )
        .map_err(|error| {
            Error::InvariantViolation(
                format!("persisted Bootle/Lantern issuer-policy registry is invalid: {error}")
                    .into(),
            )
        })?;
        if policy_count >= BOOTLE_LANTERN_MAX_ISSUER_POLICIES_V1 {
            return Err(invalid_privacy_parameter(format!(
                "Bootle/Lantern issuer-policy registry is full at {} policies",
                BOOTLE_LANTERN_MAX_ISSUER_POLICIES_V1
            )));
        }
        let key = PrivacyCommitmentKeyV1::bootle_lantern_issuer_policy(
            self.policy.issuer_id,
            self.policy.policy_id,
        )
        .map_err(invalid_privacy_parameter)?;
        if state_transaction
            .world
            .privacy_commitments
            .get(&key)
            .is_some()
        {
            return Err(invalid_privacy_parameter(
                "Bootle/Lantern issuer policy is already registered",
            ));
        }
        let record = PrivacyStateItemRecordV1::bootle_lantern_issuer_policy_governance(
            self.policy,
            state_transaction.block_height(),
        )
        .map_err(invalid_privacy_parameter)?;

        commit_privacy_record_v1(action, key, record, state_transaction)?;
        Ok(())
    }
}

impl Execute for RotatePrivacyBootleLanternIssuerPolicyV1 {
    fn execute(
        self,
        authority: &AccountId,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        ensure_privacy_governance(authority, state_transaction)?;
        let action = preflight_privacy_action_v1(
            &self,
            "Bootle/Lantern issuer-policy rotation",
            state_transaction,
        )?;
        require_registered_bootle_lantern_protocol(state_transaction)?;
        if self.expected_current_record_digest.is_zero() {
            return Err(invalid_privacy_parameter(
                "Bootle/Lantern expected current issuer-policy digest must be non-zero",
            ));
        }
        let key = PrivacyCommitmentKeyV1::bootle_lantern_issuer_policy(
            self.successor.issuer_id,
            self.successor.policy_id,
        )
        .map_err(invalid_privacy_parameter)?;
        if state_transaction
            .world
            .privacy_commitments
            .get(&key)
            .is_none()
        {
            return Err(invalid_privacy_parameter(
                "Bootle/Lantern issuer policy is not registered",
            ));
        }
        let current = load_privacy_bootle_lantern_issuer_policy_v1(
            self.successor.issuer_id,
            self.successor.policy_id,
            &state_transaction.world.privacy_commitments,
        )
        .map_err(|error| {
            Error::InvariantViolation(
                format!("trusted Bootle/Lantern issuer-policy state failed validation: {error}")
                    .into(),
            )
        })?;
        if current.record_digest != self.expected_current_record_digest {
            return Err(invalid_privacy_parameter(
                "Bootle/Lantern issuer-policy rotation expected a stale or substituted current record",
            ));
        }
        self.successor
            .validate_rotation_successor(&current)
            .map_err(|error| {
                invalid_privacy_parameter(format!(
                    "Bootle/Lantern issuer-policy rotation rejected: {error}"
                ))
            })?;
        let record = PrivacyStateItemRecordV1::bootle_lantern_issuer_policy_governance(
            self.successor,
            state_transaction.block_height(),
        )
        .map_err(invalid_privacy_parameter)?;

        commit_privacy_record_v1(action, key, record, state_transaction)?;
        Ok(())
    }
}

impl Execute for RevokePrivacyBootleLanternIssuerPolicyV1 {
    fn execute(
        self,
        authority: &AccountId,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        ensure_privacy_governance(authority, state_transaction)?;
        let action = preflight_privacy_action_v1(
            &self,
            "Bootle/Lantern issuer-policy revocation",
            state_transaction,
        )?;
        require_registered_bootle_lantern_protocol(state_transaction)?;
        if self.expected_current_record_digest.is_zero() {
            return Err(invalid_privacy_parameter(
                "Bootle/Lantern expected current issuer-policy digest must be non-zero",
            ));
        }
        let key = PrivacyCommitmentKeyV1::bootle_lantern_issuer_policy(
            self.successor.issuer_id,
            self.successor.policy_id,
        )
        .map_err(invalid_privacy_parameter)?;
        if state_transaction
            .world
            .privacy_commitments
            .get(&key)
            .is_none()
        {
            return Err(invalid_privacy_parameter(
                "Bootle/Lantern issuer policy is not registered",
            ));
        }
        let current = load_privacy_bootle_lantern_issuer_policy_v1(
            self.successor.issuer_id,
            self.successor.policy_id,
            &state_transaction.world.privacy_commitments,
        )
        .map_err(|error| {
            Error::InvariantViolation(
                format!("trusted Bootle/Lantern issuer-policy state failed validation: {error}")
                    .into(),
            )
        })?;
        if current.record_digest != self.expected_current_record_digest {
            return Err(invalid_privacy_parameter(
                "Bootle/Lantern issuer-policy revocation expected a stale or substituted current record",
            ));
        }
        self.successor
            .validate_revocation_successor(&current)
            .map_err(|error| {
                invalid_privacy_parameter(format!(
                    "Bootle/Lantern issuer-policy revocation rejected: {error}"
                ))
            })?;
        let record = PrivacyStateItemRecordV1::bootle_lantern_issuer_policy_governance(
            self.successor,
            state_transaction.block_height(),
        )
        .map_err(invalid_privacy_parameter)?;

        commit_privacy_record_v1(action, key, record, state_transaction)?;
        Ok(())
    }
}

fn vega_issuer_lineage_revision_count_v1(
    issuer_id: iroha_data_model::privacy::PrivacyIssuerIdV1,
    state_transaction: &StateTransaction<'_, '_>,
) -> Result<usize, Error> {
    let mut count = 0usize;
    for _ in state_transaction
        .world
        .privacy_commitments
        .range(PrivacyCommitmentKeyV1::vega_issuer_lineage_range(issuer_id))
    {
        count = count.checked_add(1).ok_or_else(|| {
            Error::InvariantViolation("Vega issuer lineage count overflow".into())
        })?;
        if count > VEGA_MAX_ISSUER_RECORD_REVISIONS_PER_LINEAGE_V1 {
            return Err(Error::InvariantViolation(
                "persisted Vega issuer lineage exceeds its revision cap".into(),
            ));
        }
    }
    Ok(count)
}

fn validate_vega_issuer_candidate_key_v1(
    record: &PrivacyVegaIssuerRecordV1,
    state_transaction: &StateTransaction<'_, '_>,
) -> Result<PrivacyVegaIssuerRegistryFactsV1, Error> {
    CompressedPointV1::from_slice(record.issuer_public_key.as_bytes()).map_err(|error| {
        invalid_privacy_parameter(format!(
            "Vega issuer revision has an invalid P-256 key: {error}"
        ))
    })?;
    let facts = privacy_vega_issuer_registry_facts_v1(
        record.issuer_public_key,
        &state_transaction.world.privacy_commitments,
    )
    .map_err(|error| {
        Error::InvariantViolation(
            format!("persisted Vega issuer registry is invalid: {error}").into(),
        )
    })?;
    if facts
        .key_owner()
        .is_some_and(|owner| owner != record.issuer_id)
    {
        return Err(invalid_privacy_parameter(
            "Vega issuer public key is permanently owned by another issuer lineage",
        ));
    }
    Ok(facts)
}

impl Execute for RegisterPrivacyVegaIssuerV1 {
    fn execute(
        self,
        authority: &AccountId,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        ensure_privacy_governance(authority, state_transaction)?;
        let action =
            preflight_privacy_action_v1(&self, "Vega issuer registration", state_transaction)?;
        require_registered_vega_protocol(state_transaction)?;
        self.record.validate_initial().map_err(|error| {
            invalid_privacy_parameter(format!("Vega issuer registration rejected: {error}"))
        })?;
        let registry_facts =
            validate_vega_issuer_candidate_key_v1(&self.record, state_transaction)?;
        let record_count = registry_facts.record_count();
        if record_count >= VEGA_MAX_ISSUER_RECORDS_V1 {
            return Err(invalid_privacy_parameter(format!(
                "Vega issuer registry is full at {} revisions",
                VEGA_MAX_ISSUER_RECORDS_V1
            )));
        }
        if vega_issuer_lineage_revision_count_v1(self.record.issuer_id, state_transaction)? != 0 {
            return Err(invalid_privacy_parameter(
                "Vega issuer lineage is already registered",
            ));
        }
        let key = PrivacyCommitmentKeyV1::vega_issuer_revision(
            self.record.issuer_id,
            self.record.record_epoch,
        )
        .map_err(invalid_privacy_parameter)?;
        let record = PrivacyStateItemRecordV1::vega_issuer_governance(
            self.record,
            state_transaction.block_height(),
        )
        .map_err(invalid_privacy_parameter)?;

        commit_privacy_record_v1(action, key, record, state_transaction)?;
        Ok(())
    }
}

impl Execute for RotatePrivacyVegaIssuerV1 {
    fn execute(
        self,
        authority: &AccountId,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        ensure_privacy_governance(authority, state_transaction)?;
        let action = preflight_privacy_action_v1(&self, "Vega issuer rotation", state_transaction)?;
        require_registered_vega_protocol(state_transaction)?;
        if self.expected_current_record_digest.is_zero() {
            return Err(invalid_privacy_parameter(
                "Vega expected current issuer-record digest must be non-zero",
            ));
        }
        let registry_facts =
            validate_vega_issuer_candidate_key_v1(&self.successor, state_transaction)?;
        let record_count = registry_facts.record_count();
        if record_count >= VEGA_MAX_ISSUER_RECORDS_V1 {
            return Err(invalid_privacy_parameter(format!(
                "Vega issuer registry is full at {} revisions",
                VEGA_MAX_ISSUER_RECORDS_V1
            )));
        }
        let lineage_count =
            vega_issuer_lineage_revision_count_v1(self.successor.issuer_id, state_transaction)?;
        if lineage_count == 0 {
            return Err(invalid_privacy_parameter(
                "Vega issuer lineage is not registered",
            ));
        }
        if lineage_count >= VEGA_MAX_ISSUER_RECORD_REVISIONS_PER_LINEAGE_V1 {
            return Err(invalid_privacy_parameter(format!(
                "Vega issuer lineage is full at {} revisions",
                VEGA_MAX_ISSUER_RECORD_REVISIONS_PER_LINEAGE_V1
            )));
        }
        let current = load_privacy_vega_issuer_v1(
            self.successor.issuer_id,
            &state_transaction.world.privacy_commitments,
        )
        .map_err(|error| {
            Error::InvariantViolation(
                format!("trusted Vega issuer state failed validation: {error}").into(),
            )
        })?;
        if current.record_digest != self.expected_current_record_digest {
            return Err(invalid_privacy_parameter(
                "Vega issuer rotation expected a stale or substituted current record",
            ));
        }
        if self.successor.issuer_public_key != current.issuer_public_key
            && registry_facts.key_owner() == Some(self.successor.issuer_id)
        {
            return Err(invalid_privacy_parameter(
                "Vega issuer rotation cannot reactivate a retired P-256 key",
            ));
        }
        validate_vega_issuer_rotation_v1(&current, &self.successor).map_err(|error| {
            invalid_privacy_parameter(format!("Vega issuer rotation rejected: {error}"))
        })?;
        let key = PrivacyCommitmentKeyV1::vega_issuer_revision(
            self.successor.issuer_id,
            self.successor.record_epoch,
        )
        .map_err(invalid_privacy_parameter)?;
        if state_transaction
            .world
            .privacy_commitments
            .get(&key)
            .is_some()
        {
            return Err(Error::InvariantViolation(
                "Vega issuer successor revision key already exists".into(),
            ));
        }
        let record = PrivacyStateItemRecordV1::vega_issuer_governance(
            self.successor,
            state_transaction.block_height(),
        )
        .map_err(invalid_privacy_parameter)?;

        commit_privacy_record_v1(action, key, record, state_transaction)?;
        Ok(())
    }
}

impl Execute for RevokePrivacyVegaIssuerV1 {
    fn execute(
        self,
        authority: &AccountId,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        ensure_privacy_governance(authority, state_transaction)?;
        let action =
            preflight_privacy_action_v1(&self, "Vega issuer revocation", state_transaction)?;
        require_registered_vega_protocol(state_transaction)?;
        if self.expected_current_record_digest.is_zero() {
            return Err(invalid_privacy_parameter(
                "Vega expected current issuer-record digest must be non-zero",
            ));
        }
        let registry_facts =
            validate_vega_issuer_candidate_key_v1(&self.successor, state_transaction)?;
        let record_count = registry_facts.record_count();
        if record_count >= VEGA_MAX_ISSUER_RECORDS_V1 {
            return Err(invalid_privacy_parameter(format!(
                "Vega issuer registry is full at {} revisions",
                VEGA_MAX_ISSUER_RECORDS_V1
            )));
        }
        let lineage_count =
            vega_issuer_lineage_revision_count_v1(self.successor.issuer_id, state_transaction)?;
        if lineage_count == 0 {
            return Err(invalid_privacy_parameter(
                "Vega issuer lineage is not registered",
            ));
        }
        if lineage_count >= VEGA_MAX_ISSUER_RECORD_REVISIONS_PER_LINEAGE_V1 {
            return Err(invalid_privacy_parameter(format!(
                "Vega issuer lineage is full at {} revisions",
                VEGA_MAX_ISSUER_RECORD_REVISIONS_PER_LINEAGE_V1
            )));
        }
        let current = load_privacy_vega_issuer_v1(
            self.successor.issuer_id,
            &state_transaction.world.privacy_commitments,
        )
        .map_err(|error| {
            Error::InvariantViolation(
                format!("trusted Vega issuer state failed validation: {error}").into(),
            )
        })?;
        if current.record_digest != self.expected_current_record_digest {
            return Err(invalid_privacy_parameter(
                "Vega issuer revocation expected a stale or substituted current record",
            ));
        }
        validate_vega_issuer_revocation_v1(&current, &self.successor).map_err(|error| {
            invalid_privacy_parameter(format!("Vega issuer revocation rejected: {error}"))
        })?;
        let key = PrivacyCommitmentKeyV1::vega_issuer_revision(
            self.successor.issuer_id,
            self.successor.record_epoch,
        )
        .map_err(invalid_privacy_parameter)?;
        if state_transaction
            .world
            .privacy_commitments
            .get(&key)
            .is_some()
        {
            return Err(Error::InvariantViolation(
                "Vega issuer successor revision key already exists".into(),
            ));
        }
        let record = PrivacyStateItemRecordV1::vega_issuer_governance(
            self.successor,
            state_transaction.block_height(),
        )
        .map_err(invalid_privacy_parameter)?;

        commit_privacy_record_v1(action, key, record, state_transaction)?;
        Ok(())
    }
}

fn load_active_bootle_lantern_policy_v1(
    statement: &IrohaBootleLanternAnoncredStatementV1,
    commitments: &impl StorageReadOnly<PrivacyCommitmentKeyV1, PrivacyStateItemRecordV1>,
) -> Result<BootleLanternIssuerPolicyV1, Error> {
    let key = PrivacyCommitmentKeyV1::bootle_lantern_issuer_policy(
        statement.issuer_id,
        statement.policy_id,
    )
    .map_err(invalid_privacy_parameter)?;
    if commitments.get(&key).is_none() {
        return Err(invalid_privacy_parameter(
            "Bootle/Lantern authoritative issuer policy is not registered",
        ));
    }
    let policy = load_privacy_bootle_lantern_issuer_policy_v1(
        statement.issuer_id,
        statement.policy_id,
        commitments,
    )
    .map_err(|error| {
        Error::InvariantViolation(
            format!("trusted Bootle/Lantern issuer-policy state failed validation: {error}").into(),
        )
    })?;
    if policy.lifecycle != BootleLanternIssuerPolicyLifecycleV1::Active {
        return Err(invalid_privacy_parameter(
            "Bootle/Lantern authoritative issuer policy is revoked",
        ));
    }
    if policy.issuer_id != statement.issuer_id
        || policy.policy_id != statement.policy_id
        || policy.epoch != statement.issuer_policy_epoch
        || policy.record_digest != statement.issuer_policy_record_digest
        || policy.issuer_parameter_id != statement.issuer_parameter_id
        || policy.issuer_parameter_digest != statement.issuer_parameter_digest
    {
        return Err(invalid_privacy_parameter(
            "Bootle/Lantern statement does not exactly match authoritative issuer-policy state",
        ));
    }
    Ok(policy)
}

fn load_vega_issuer_for_statement_v1(
    statement: &iroha_data_model::privacy::VegaExistingCredentialStatementV1,
    commitments: &impl StorageReadOnly<PrivacyCommitmentKeyV1, PrivacyStateItemRecordV1>,
) -> Result<Option<PrivacyVegaIssuerRecordV1>, Error> {
    privacy_vega_issuer_record_count_v1(commitments).map_err(|error| {
        Error::InvariantViolation(
            format!("trusted Vega issuer registry failed validation: {error}").into(),
        )
    })?;
    if commitments
        .range(PrivacyCommitmentKeyV1::vega_issuer_lineage_range(
            statement.issuer_id,
        ))
        .next()
        .is_none()
    {
        return Ok(None);
    }
    load_privacy_vega_issuer_v1(statement.issuer_id, commitments)
        .map(Some)
        .map_err(|error| {
            Error::InvariantViolation(
                format!("trusted Vega issuer state failed validation: {error}").into(),
            )
        })
}

impl Execute for SubmitPrivacyProofV1 {
    fn execute(
        self,
        authority: &AccountId,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        let transaction_intent_digest = self.envelope.statement.context().transaction_intent_digest;
        let signed_submission_hash = crate::privacy::privacy_signed_submission_hash_v1(&self)
            .map_err(|error| {
                Error::InvariantViolation(
                    format!("privacy submission canonical encoding failed: {error}").into(),
                )
            })?;
        state_transaction
            .consume_privacy_transaction_intent_v1(
                transaction_intent_digest,
                signed_submission_hash,
            )
            .map_err(|error| {
                invalid_privacy_parameter(format!(
                    "privacy transaction-intent binding rejected: {error}"
                ))
            })?;
        let encoded_action_bytes = norito::to_bytes(&self.envelope)
            .ok()
            .and_then(|bytes| u64::try_from(bytes.len()).ok())
            .ok_or_else(|| {
                Error::InvariantViolation("privacy proof envelope canonical encoding failed".into())
            })?;
        let expected_action_index = state_transaction.next_privacy_action_index();
        state_transaction.preflight_privacy_action(expected_action_index, encoded_action_bytes)?;
        let activation_key = PrivacyActivationKeyV1::new(self.envelope.protocol_id);
        let activation = state_transaction
            .world
            .privacy_activations
            .get(&activation_key)
            .copied()
            .ok_or_else(|| {
                invalid_privacy_parameter(format!(
                    "privacy protocol {:?} is not registered",
                    self.envelope.protocol_id
                ))
            })?;
        let genesis_hash = state_transaction
            .block_hashes()
            .first()
            .map(|hash| *hash.as_ref())
            .ok_or_else(|| {
                Error::InvariantViolation(
                    "privacy proof admission requires a committed genesis block".into(),
                )
            })?;
        let pgc_snapshot =
            if self.envelope.protocol_id == PrivacyProtocolIdV1::AnonymousPgcKOutOfNV1 {
                let namespace = PrivacyNamespaceV1::from_statement(&self.envelope.statement);
                Some(
                    load_privacy_pgc_pool_snapshot_v1(
                        namespace,
                        state_transaction
                            .world
                            .privacy_consensus_policy
                            .get()
                            .current_limits
                            .retained_root_count,
                        &state_transaction.world.privacy_pgc_accounts,
                        &state_transaction.world.privacy_pgc_pool_invariants,
                        &state_transaction.world.privacy_roots,
                        &state_transaction.world.privacy_root_heads,
                    )
                    .map_err(|error| {
                        Error::InvariantViolation(
                            format!("trusted Anonymous PGC pool state failed validation: {error}")
                                .into(),
                        )
                    })?,
                )
            } else {
                None
            };
        let orchard_snapshot = if self.envelope.protocol_id
            == PrivacyProtocolIdV1::OrchardHalo2ActionsV1
        {
            let PrivacyStatementV1::OrchardHalo2ActionsV1(statement) = &self.envelope.statement
            else {
                return Err(invalid_privacy_parameter(
                    "Orchard protocol envelope carries a different statement type",
                ));
            };
            let namespace = PrivacyNamespaceV1::from_statement(&self.envelope.statement);
            let snapshot = load_privacy_orchard_pool_snapshot_v1(
                namespace,
                state_transaction
                    .world
                    .privacy_consensus_policy
                    .get()
                    .admission_retained_root_count(),
                &state_transaction.world.privacy_commitments,
                &state_transaction.world.privacy_roots,
                &state_transaction.world.privacy_root_heads,
            )
            .map_err(|error| {
                Error::InvariantViolation(
                    format!("trusted Orchard pool state failed validation: {error}").into(),
                )
            })?;
            if snapshot.state().asset_definition_id() != &statement.asset_definition_id {
                return Err(invalid_privacy_parameter(
                    "Orchard statement asset differs from the governed pool asset",
                ));
            }
            state_transaction
                .world
                .asset_definition(snapshot.state().asset_definition_id())
                .map_err(Error::from)?;
            if state_transaction
                .world
                .accounts
                .get(snapshot.state().reserve_account())
                .is_none()
            {
                return Err(Error::InvariantViolation(
                    "Orchard governed reserve account no longer exists".into(),
                ));
            }
            if authority == snapshot.state().reserve_account()
                && statement.value_balance.direction != PrivacyValueBalanceDirectionV1::Balanced
            {
                return Err(invalid_privacy_parameter(
                    "Orchard reserve account cannot submit a directional public bridge",
                ));
            }
            for action in &statement.actions {
                let nullifier_key =
                    PrivacyNullifierKeyV1::orchard_nullifier(namespace, action.nullifier)
                        .map_err(invalid_privacy_parameter)?;
                if let Some(record) = state_transaction
                    .world
                    .privacy_nullifiers
                    .get(&nullifier_key)
                {
                    record.validate().map_err(|error| {
                        Error::InvariantViolation(
                            format!("persisted Orchard nullifier provenance is invalid: {error}")
                                .into(),
                        )
                    })?;
                    if !matches!(
                        record,
                        PrivacyStateItemRecordV1::OrchardVerifiedNullifier {
                            bootstrap_digest,
                            ..
                        } if *bootstrap_digest == snapshot.bootstrap_digest()
                    ) {
                        return Err(Error::InvariantViolation(
                            "persisted Orchard nullifier has cross-bootstrap provenance".into(),
                        ));
                    }
                    return Err(invalid_privacy_parameter(
                        "Orchard nullifier was already consumed",
                    ));
                }
            }
            Some(snapshot)
        } else {
            None
        };
        let proof_managed_snapshot = if matches!(
            self.envelope.protocol_id,
            PrivacyProtocolIdV1::MoneroFcmpPlusPlusV1
                | PrivacyProtocolIdV1::IrohaIvmPrivateNoteStarkV1
                | PrivacyProtocolIdV1::PqMaspStarkV0
        ) {
            let (
                asset_definition_id,
                current_root,
                current_epoch,
                nullifiers,
                output_commitments,
                fcmp_root,
                fcmp_inputs,
                fcmp_outputs,
                program_id,
                value_balance,
                bound_execution_epoch,
            ) = {
                let empty_nullifiers: &[PrivacyNullifierV1] = &[];
                let empty_commitments: &[PrivacyCommitmentV1] = &[];
                match &self.envelope.statement {
                    PrivacyStatementV1::MoneroFcmpPlusPlusV1(statement) => (
                        &statement.asset_definition_id,
                        statement.output_set_root.history_commitment(),
                        statement.root_epoch,
                        empty_nullifiers,
                        empty_commitments,
                        Some(statement.output_set_root),
                        Some(statement.inputs.as_slice()),
                        Some(statement.outputs.as_slice()),
                        None,
                        None,
                        None,
                    ),
                    PrivacyStatementV1::IrohaIvmPrivateNoteStarkV1(statement) => (
                        &statement.asset_definition_id,
                        statement.state_root,
                        statement.root_epoch,
                        statement.nullifiers.as_slice(),
                        statement.output_commitments.as_slice(),
                        None::<PrivacyFcmpTreeRootV1>,
                        None::<&[PrivacyFcmpInputPublicV1]>,
                        None::<&[PrivacyFcmpOutputTupleV1]>,
                        Some(statement.program_id),
                        Some(statement.value_balance),
                        Some(statement.execution_epoch),
                    ),
                    PrivacyStatementV1::PqMaspStarkV0(statement) => (
                        &statement.asset_definition_id,
                        statement.anchor,
                        statement.anchor_epoch,
                        statement.nullifiers.as_slice(),
                        statement.output_commitments.as_slice(),
                        None::<PrivacyFcmpTreeRootV1>,
                        None::<&[PrivacyFcmpInputPublicV1]>,
                        None::<&[PrivacyFcmpOutputTupleV1]>,
                        None,
                        None,
                        Some(statement.authorization_epoch),
                    ),
                    _ => {
                        return Err(invalid_privacy_parameter(
                            "proof-managed protocol envelope carries a different statement type",
                        ));
                    }
                }
            };
            let namespace = PrivacyNamespaceV1::from_statement(&self.envelope.statement);
            let snapshot = load_privacy_proof_managed_pool_snapshot_v1(
                namespace,
                state_transaction
                    .world
                    .privacy_consensus_policy
                    .get()
                    .admission_retained_root_count(),
                &state_transaction.world.privacy_commitments,
                &state_transaction.world.privacy_roots,
                &state_transaction.world.privacy_root_heads,
            )
            .map_err(|error| {
                Error::InvariantViolation(
                    format!("trusted proof-managed pool state failed validation: {error}").into(),
                )
            })?;
            if snapshot.namespace() != namespace
                || snapshot.bootstrap().asset_definition_id() != asset_definition_id
            {
                return Err(invalid_privacy_parameter(
                    "proof-managed statement differs from its governed pool asset or namespace",
                ));
            }
            state_transaction
                .world
                .asset_definition(asset_definition_id)
                .map_err(Error::from)?;
            if snapshot.retained_current_root()
                != Some((snapshot.current_epoch(), snapshot.current_root()))
            {
                return Err(Error::InvariantViolation(
                    "trusted proof-managed current root is not retained".into(),
                ));
            }
            if !snapshot.contains_retained_root(current_epoch, current_root) {
                return Err(invalid_privacy_parameter(
                    "proof-managed statement anchor is not in the exact retained root window",
                ));
            }
            if let Some(root) = fcmp_root
                && current_epoch == snapshot.current_epoch()
                && current_root == snapshot.current_root()
                && snapshot.fcmp_accumulator_state().map(|state| state.root()) != Some(root)
            {
                return Err(invalid_privacy_parameter(
                    "FCMP++ statement typed root differs from the authoritative curve frontier",
                ));
            }
            if program_id != snapshot.bootstrap().program_id() {
                return Err(invalid_privacy_parameter(
                    "private-IVM statement program differs from its governed pool program",
                ));
            }
            if bound_execution_epoch.is_some_and(|epoch| epoch != current_epoch) {
                return Err(invalid_privacy_parameter(
                    "proof-managed execution/authorization epoch differs from its statement anchor",
                ));
            }
            if let Some(reserve_account) = snapshot.bootstrap().reserve_account() {
                if state_transaction
                    .world
                    .accounts
                    .get(reserve_account)
                    .is_none()
                {
                    return Err(Error::InvariantViolation(
                        "private-IVM governed reserve account no longer exists".into(),
                    ));
                }
                if authority == reserve_account
                    && value_balance.is_some_and(|balance| {
                        balance.direction != PrivacyValueBalanceDirectionV1::Balanced
                    })
                {
                    return Err(invalid_privacy_parameter(
                        "private-IVM reserve account cannot submit a directional public bridge",
                    ));
                }
            } else if value_balance.is_some() {
                return Err(Error::InvariantViolation(
                    "proof-managed value balance has no governed reserve account".into(),
                ));
            }

            let mut seen_nullifier_keys = BTreeSet::new();
            for nullifier in nullifiers {
                let key = PrivacyNullifierKeyV1::proof_managed_nullifier(namespace, *nullifier)
                    .map_err(invalid_privacy_parameter)?;
                if !seen_nullifier_keys.insert(key) {
                    return Err(invalid_privacy_parameter(
                        "proof-managed statement contains duplicate nullifiers",
                    ));
                }
                if let Some(record) = state_transaction.world.privacy_nullifiers.get(&key) {
                    record.validate().map_err(|error| {
                        Error::InvariantViolation(
                            format!(
                                "persisted proof-managed nullifier provenance is invalid: {error}"
                            )
                            .into(),
                        )
                    })?;
                    if record.proof_managed_pool_bootstrap_digest()
                        != Some(snapshot.bootstrap_digest())
                    {
                        return Err(Error::InvariantViolation(
                            "persisted proof-managed nullifier has cross-bootstrap provenance"
                                .into(),
                        ));
                    }
                    return Err(invalid_privacy_parameter(
                        "proof-managed nullifier was already consumed",
                    ));
                }
            }
            if let Some(inputs) = fcmp_inputs {
                for input in inputs {
                    let key = PrivacyNullifierKeyV1::fcmp_key_image(namespace, input.key_image)
                        .map_err(invalid_privacy_parameter)?;
                    if !seen_nullifier_keys.insert(key) {
                        return Err(invalid_privacy_parameter(
                            "FCMP++ statement contains duplicate key images",
                        ));
                    }
                    if let Some(record) = state_transaction.world.privacy_nullifiers.get(&key) {
                        record.validate().map_err(|error| {
                            Error::InvariantViolation(
                                format!(
                                    "persisted FCMP++ key-image provenance is invalid: {error}"
                                )
                                .into(),
                            )
                        })?;
                        if record.proof_managed_pool_bootstrap_digest()
                            != Some(snapshot.bootstrap_digest())
                        {
                            return Err(Error::InvariantViolation(
                                "persisted FCMP++ key image has cross-bootstrap provenance".into(),
                            ));
                        }
                        return Err(invalid_privacy_parameter(
                            "FCMP++ key image was already consumed",
                        ));
                    }
                }
            }
            let mut seen_commitment_keys = BTreeSet::new();
            for commitment in output_commitments {
                let key =
                    PrivacyCommitmentKeyV1::proof_managed_pool_commitment(namespace, *commitment)
                        .map_err(invalid_privacy_parameter)?;
                if !seen_commitment_keys.insert(key) {
                    return Err(invalid_privacy_parameter(
                        "proof-managed statement contains duplicate output commitments",
                    ));
                }
                if let Some(record) = state_transaction.world.privacy_commitments.get(&key) {
                    record.validate().map_err(|error| {
                        Error::InvariantViolation(
                            format!(
                                "persisted proof-managed commitment provenance is invalid: {error}"
                            )
                            .into(),
                        )
                    })?;
                    if record.proof_managed_pool_bootstrap_digest()
                        != Some(snapshot.bootstrap_digest())
                    {
                        return Err(Error::InvariantViolation(
                            "persisted proof-managed commitment has cross-bootstrap provenance"
                                .into(),
                        ));
                    }
                    return Err(invalid_privacy_parameter(
                        "proof-managed output commitment already exists",
                    ));
                }
            }
            if let Some(outputs) = fcmp_outputs {
                for output in outputs {
                    let key = PrivacyCommitmentKeyV1::fcmp_output(namespace, output.output_id())
                        .map_err(invalid_privacy_parameter)?;
                    if !seen_commitment_keys.insert(key) {
                        return Err(invalid_privacy_parameter(
                            "FCMP++ statement contains duplicate output ids",
                        ));
                    }
                    if let Some(record) = state_transaction.world.privacy_commitments.get(&key) {
                        record.validate().map_err(|error| {
                            Error::InvariantViolation(
                                format!("persisted FCMP++ output provenance is invalid: {error}")
                                    .into(),
                            )
                        })?;
                        if record.proof_managed_pool_bootstrap_digest()
                            != Some(snapshot.bootstrap_digest())
                        {
                            return Err(Error::InvariantViolation(
                                "persisted FCMP++ output has cross-bootstrap provenance".into(),
                            ));
                        }
                        return Err(invalid_privacy_parameter("FCMP++ output already exists"));
                    }
                }
                snapshot.derive_fcmp_successor(outputs).map_err(|error| {
                    Error::InvariantViolation(
                        format!(
                            "trusted FCMP++ curve frontier could not derive its successor: {error}"
                        )
                        .into(),
                    )
                })?;
            } else {
                snapshot
                    .derive_note_successor(output_commitments)
                    .map_err(|error| {
                        Error::InvariantViolation(
                            format!(
                                "trusted proof-managed frontier could not derive its successor: {error}"
                            )
                            .into(),
                        )
                    })?;
            }
            Some(snapshot)
        } else {
            None
        };
        let zk_ams_snapshot = if self.envelope.protocol_id == PrivacyProtocolIdV1::IrohaZkAmsV1 {
            let PrivacyStatementV1::IrohaZkAmsV1(statement) = &self.envelope.statement else {
                return Err(invalid_privacy_parameter(
                    "ZK-AMS protocol envelope carries a different statement type",
                ));
            };
            let namespace = PrivacyNamespaceV1::from_statement(&self.envelope.statement);
            let snapshot = load_privacy_zk_ams_registry_snapshot_v1(
                namespace,
                state_transaction
                    .world
                    .privacy_consensus_policy
                    .get()
                    .admission_retained_root_count(),
                &state_transaction.world.privacy_commitments,
                &state_transaction.world.privacy_roots,
                &state_transaction.world.privacy_root_heads,
            )
            .map_err(|error| {
                Error::InvariantViolation(
                    format!("trusted ZK-AMS registry state failed validation: {error}").into(),
                )
            })?;
            if snapshot.retained_current_root()
                != Some((snapshot.current_epoch(), snapshot.current_root()))
            {
                return Err(Error::InvariantViolation(
                    "trusted ZK-AMS current root is not retained".into(),
                ));
            }
            let expected_issuer_record = zk_ams_issuer_policy_record_digest_v1(
                statement.issuer_id,
                statement.policy_id,
                statement.issuer_public_key,
                statement.policy_digest,
            );
            if statement.issuer_policy_record_digest != expected_issuer_record
                || expected_issuer_record != snapshot.issuer_policy_record_digest()
            {
                return Err(invalid_privacy_parameter(
                    "ZK-AMS statement issuer key/policy does not match governed state",
                ));
            }
            let expected_registry_record = zk_ams_registry_record_digest_v1(
                statement.issuer_id,
                statement.registry_id,
                statement.policy_id,
                expected_issuer_record,
                statement.policy_digest,
                snapshot.current_root(),
                snapshot.current_epoch(),
            );
            if statement.registry_record_digest != expected_registry_record {
                return Err(invalid_privacy_parameter(
                    "ZK-AMS statement registry record does not match the authoritative head",
                ));
            }

            match &statement.action {
                PrivacyZkAmsActionV1::BatchAdmission(batch) => {
                    if batch.account_registry_root != snapshot.current_root()
                        || batch.account_registry_root_epoch != snapshot.current_epoch()
                    {
                        return Err(invalid_privacy_parameter(
                            "ZK-AMS batch admission references a stale or future registry head",
                        ));
                    }
                    let expected_next_epoch =
                        snapshot.current_epoch().checked_add(1).ok_or_else(|| {
                            Error::InvariantViolation("ZK-AMS registry epoch overflow".into())
                        })?;
                    if batch.next_account_registry_root_epoch != expected_next_epoch {
                        return Err(invalid_privacy_parameter(
                            "ZK-AMS batch admission does not advance exactly one epoch",
                        ));
                    }
                    let batch_size = u32::try_from(batch.anchors.len()).map_err(|_| {
                        invalid_privacy_parameter("ZK-AMS batch anchor count cannot be represented")
                    })?;
                    let mut computed_root = snapshot.current_root();
                    for (index, anchor) in batch.anchors.iter().copied().enumerate() {
                        let anchor_index = u32::try_from(index).map_err(|_| {
                            invalid_privacy_parameter(
                                "ZK-AMS batch anchor index cannot be represented",
                            )
                        })?;
                        computed_root = zk_ams_registry_transition_root_v1(
                            statement.registry_id,
                            computed_root,
                            snapshot.current_epoch(),
                            expected_next_epoch,
                            batch_size,
                            anchor_index,
                            anchor,
                        );
                        let phc_key =
                            PrivacyCommitmentKeyV1::zk_ams_phc(namespace, anchor.phc_hash)
                                .map_err(invalid_privacy_parameter)?;
                        if let Some(record) =
                            state_transaction.world.privacy_commitments.get(&phc_key)
                        {
                            record.validate().map_err(|error| {
                                Error::InvariantViolation(
                                    format!("persisted ZK-AMS PHC provenance is invalid: {error}")
                                        .into(),
                                )
                            })?;
                            if !matches!(
                                record,
                                PrivacyStateItemRecordV1::ZkAmsVerifiedProof {
                                    bootstrap_digest,
                                    ..
                                } if *bootstrap_digest == snapshot.bootstrap_digest()
                            ) {
                                return Err(Error::InvariantViolation(
                                    "persisted ZK-AMS PHC has cross-bootstrap provenance".into(),
                                ));
                            }
                            return Err(invalid_privacy_parameter(
                                "ZK-AMS PHC hash was already admitted",
                            ));
                        }
                        let seed_key = PrivacyCommitmentKeyV1::zk_ams_seed_key(
                            namespace,
                            anchor.seed_public_key,
                        )
                        .map_err(invalid_privacy_parameter)?;
                        if let Some(record) =
                            state_transaction.world.privacy_commitments.get(&seed_key)
                        {
                            record.validate().map_err(|error| {
                                Error::InvariantViolation(
                                    format!(
                                        "persisted ZK-AMS seed-key provenance is invalid: {error}"
                                    )
                                    .into(),
                                )
                            })?;
                            if !matches!(
                                record,
                                PrivacyStateItemRecordV1::ZkAmsVerifiedProof {
                                    bootstrap_digest,
                                    ..
                                } if *bootstrap_digest == snapshot.bootstrap_digest()
                            ) {
                                return Err(Error::InvariantViolation(
                                    "persisted ZK-AMS seed key has cross-bootstrap provenance"
                                        .into(),
                                ));
                            }
                            return Err(invalid_privacy_parameter(
                                "ZK-AMS seed key was already admitted",
                            ));
                        }
                    }
                    if computed_root != batch.next_account_registry_root {
                        return Err(invalid_privacy_parameter(
                            "ZK-AMS batch successor root is not the canonical ordered transition",
                        ));
                    }
                }
                PrivacyZkAmsActionV1::ProvisionAccount(provision) => {
                    if provision.account_registry_root != snapshot.current_root()
                        || provision.account_registry_root_epoch != snapshot.current_epoch()
                    {
                        return Err(invalid_privacy_parameter(
                            "ZK-AMS provisioning references a stale or future registry head",
                        ));
                    }
                    for seed_public_key in &provision.admitted_seed_key_ring {
                        let seed_key =
                            PrivacyCommitmentKeyV1::zk_ams_seed_key(namespace, *seed_public_key)
                                .map_err(invalid_privacy_parameter)?;
                        let record = state_transaction
                            .world
                            .privacy_commitments
                            .get(&seed_key)
                            .ok_or_else(|| {
                                invalid_privacy_parameter(
                                    "ZK-AMS provisioning ring contains an unadmitted seed key",
                                )
                            })?;
                        record.validate().map_err(|error| {
                            Error::InvariantViolation(
                                format!("persisted ZK-AMS seed-key provenance is invalid: {error}")
                                    .into(),
                            )
                        })?;
                        if !matches!(
                            record,
                            PrivacyStateItemRecordV1::ZkAmsVerifiedProof {
                                bootstrap_digest,
                                ..
                            } if *bootstrap_digest == snapshot.bootstrap_digest()
                        ) {
                            return Err(Error::InvariantViolation(
                                "persisted ZK-AMS seed key has cross-bootstrap provenance".into(),
                            ));
                        }
                    }
                    let image_key =
                        PrivacyNullifierKeyV1::zk_ams_key_image(namespace, provision.key_image)
                            .map_err(invalid_privacy_parameter)?;
                    if let Some(record) = state_transaction.world.privacy_nullifiers.get(&image_key)
                    {
                        record.validate().map_err(|error| {
                            Error::InvariantViolation(
                                format!(
                                    "persisted ZK-AMS key-image provenance is invalid: {error}"
                                )
                                .into(),
                            )
                        })?;
                        if !matches!(
                            record,
                            PrivacyStateItemRecordV1::ZkAmsVerifiedProof {
                                bootstrap_digest,
                                ..
                            } if *bootstrap_digest == snapshot.bootstrap_digest()
                        ) {
                            return Err(Error::InvariantViolation(
                                "persisted ZK-AMS key image has cross-bootstrap provenance".into(),
                            ));
                        }
                        return Err(invalid_privacy_parameter(
                            "ZK-AMS provisioning key image was already consumed",
                        ));
                    }
                    if state_transaction
                        .world
                        .accounts
                        .get(&provision.account_id)
                        .is_some()
                    {
                        return Err(invalid_privacy_parameter(
                            "ZK-AMS provisioning target account already exists",
                        ));
                    }
                }
            }
            Some(snapshot)
        } else {
            None
        };
        let (zk_x509_snapshot, zk_x509_nullifier_key, zk_x509_nullifier_consumed) = if self
            .envelope
            .protocol_id
            == PrivacyProtocolIdV1::IrohaZkX509StarkP256V0
        {
            let PrivacyStatementV1::IrohaZkX509StarkP256V0(statement) = &self.envelope.statement
            else {
                return Err(invalid_privacy_parameter(
                    "X.509 protocol envelope carries a different statement type",
                ));
            };
            if authority != &statement.wallet_account {
                return Err(invalid_privacy_parameter(
                    "X.509 certificate proof must be submitted by its bound wallet account",
                ));
            }
            if state_transaction
                .world
                .accounts
                .get(&statement.wallet_account)
                .is_none()
            {
                return Err(invalid_privacy_parameter(
                    "X.509 statement wallet account does not exist",
                ));
            }
            let snapshot = load_privacy_zk_x509_authoritative_state_v1(
                statement.trust_anchor_id,
                statement.certificate_policy_id,
                state_transaction
                    .world
                    .privacy_consensus_policy
                    .get()
                    .admission_retained_root_count(),
                &state_transaction.world.privacy_commitments,
                &state_transaction.world.privacy_roots,
                &state_transaction.world.privacy_root_heads,
            )
            .map_err(|error| {
                Error::InvariantViolation(
                    format!("trusted X.509 authoritative state failed validation: {error}").into(),
                )
            })?;
            let nullifier_key = PrivacyNullifierKeyV1::zk_x509_certificate_nullifier(
                snapshot.namespace(),
                statement.certificate_nullifier,
            )
            .map_err(invalid_privacy_parameter)?;
            let consumed = if let Some(record) = state_transaction
                .world
                .privacy_nullifiers
                .get(&nullifier_key)
            {
                record.validate().map_err(|error| {
                    Error::InvariantViolation(
                        format!(
                            "persisted X.509 certificate-nullifier provenance is invalid: {error}"
                        )
                        .into(),
                    )
                })?;
                if !matches!(
                    record,
                    PrivacyStateItemRecordV1::ZkX509VerifiedCertificateNullifier { .. }
                ) {
                    return Err(Error::InvariantViolation(
                        "persisted X.509 certificate nullifier has wrong-role provenance".into(),
                    ));
                }
                true
            } else {
                false
            };
            (Some(snapshot), Some(nullifier_key), consumed)
        } else {
            (None, None, false)
        };
        let bootle_lantern_policy =
            if self.envelope.protocol_id == PrivacyProtocolIdV1::IrohaBootleLanternAnoncredV1 {
                let PrivacyStatementV1::IrohaBootleLanternAnoncredV1(statement) =
                    &self.envelope.statement
                else {
                    return Err(invalid_privacy_parameter(
                        "Bootle/Lantern protocol envelope carries a different statement type",
                    ));
                };
                Some(load_active_bootle_lantern_policy_v1(
                    statement,
                    &state_transaction.world.privacy_commitments,
                )?)
            } else {
                None
            };
        let vega_issuer_record =
            if self.envelope.protocol_id == PrivacyProtocolIdV1::VegaExistingCredentialZkV0 {
                let PrivacyStatementV1::VegaExistingCredentialZkV0(statement) =
                    &self.envelope.statement
                else {
                    return Err(invalid_privacy_parameter(
                        "Vega protocol envelope carries a different statement type",
                    ));
                };
                load_vega_issuer_for_statement_v1(
                    statement,
                    &state_transaction.world.privacy_commitments,
                )?
            } else {
                None
            };
        let (zk_ace_policy, zk_ace_replay_key) = if self.envelope.protocol_id
            == PrivacyProtocolIdV1::ZkAcePqAuthorizationV0
        {
            let PrivacyStatementV1::ZkAcePqAuthorizationV0(statement) = &self.envelope.statement
            else {
                return Err(invalid_privacy_parameter(
                    "ZK-ACE protocol envelope carries a different statement type",
                ));
            };
            let policy_key = PrivacyCommitmentKeyV1::zk_ace_policy(statement.policy_id)
                .map_err(invalid_privacy_parameter)?;
            if state_transaction
                .world
                .privacy_commitments
                .get(&policy_key)
                .is_none()
            {
                return Err(invalid_privacy_parameter(
                    "ZK-ACE authoritative policy is not registered",
                ));
            }
            let policy = load_privacy_zk_ace_policy_v1(
                statement.policy_id,
                &state_transaction.world.privacy_commitments,
            )
            .map_err(|error| {
                Error::InvariantViolation(
                    format!("trusted ZK-ACE policy state failed validation: {error}").into(),
                )
            })?;
            if policy.lifecycle != PrivacyZkAcePolicyLifecycleV1::Active {
                return Err(invalid_privacy_parameter(
                    "ZK-ACE authoritative policy is revoked",
                ));
            }
            if policy.policy_id != statement.policy_id
                || policy.policy_digest != statement.policy_digest
                || policy.identity_commitment != statement.identity_commitment
                || policy.authorization_epoch != statement.authorization_epoch
                || policy.asset_definition_id != statement.asset_definition_id
            {
                return Err(invalid_privacy_parameter(
                    "ZK-ACE statement does not exactly match authoritative policy state",
                ));
            }
            if policy
                .source_allowlist
                .binary_search(&statement.source)
                .is_err()
            {
                return Err(invalid_privacy_parameter(
                    "ZK-ACE source account is not authorized by policy",
                ));
            }
            if state_transaction
                .world
                .accounts
                .get(&statement.source)
                .is_none()
            {
                return Err(invalid_privacy_parameter(
                    "ZK-ACE source account does not exist",
                ));
            }
            if state_transaction
                .world
                .accounts
                .get(&statement.destination)
                .is_none()
            {
                return Err(invalid_privacy_parameter(
                    "ZK-ACE destination account does not exist",
                ));
            }
            state_transaction
                .world
                .asset_definition(&statement.asset_definition_id)
                .map_err(Error::from)?;
            let replay_key = PrivacyNullifierKeyV1::zk_ace_replay(
                statement.policy_id,
                statement.replay_nullifier,
            )
            .map_err(invalid_privacy_parameter)?;
            if let Some(record) = state_transaction.world.privacy_nullifiers.get(&replay_key) {
                record.validate().map_err(|error| {
                    Error::InvariantViolation(
                        format!("persisted ZK-ACE replay provenance is invalid: {error}").into(),
                    )
                })?;
                if !matches!(
                    record,
                    PrivacyStateItemRecordV1::ZkAceVerifiedAuthorization {
                        policy_id,
                        ..
                    } if *policy_id == statement.policy_id
                ) {
                    return Err(Error::InvariantViolation(
                        "persisted ZK-ACE replay marker has wrong-policy provenance".into(),
                    ));
                }
                return Err(invalid_privacy_parameter(
                    "ZK-ACE replay nullifier was already consumed",
                ));
            }
            (Some(policy), Some(replay_key))
        } else {
            (None, None)
        };
        let pgc_verification_state =
            pgc_snapshot
                .as_ref()
                .map(|snapshot| PrivacyPgcVerificationStateV1 {
                    namespace: snapshot.namespace(),
                    total_supply: snapshot.invariant().total_supply(),
                    bootstrap_digest: snapshot.invariant().bootstrap_digest(),
                    bootstrap_proof_digest: snapshot.invariant().bootstrap_proof_digest(),
                    current_root: snapshot.current_root(),
                    current_epoch: snapshot.current_epoch(),
                    retained_current_root: snapshot.retained_current_root(),
                    accounts: snapshot.accounts(),
                });
        let effects = verify_privacy_envelope_v1(
            &self.envelope,
            PrivacyVerificationContextV1 {
                activation: &activation,
                consensus_limits: &state_transaction
                    .world
                    .privacy_consensus_policy
                    .get()
                    .current_limits,
                chain_id: &state_transaction.chain_id,
                genesis_hash,
                current_height: state_transaction.block_height(),
                expected_action_index,
                block_timestamp_ms: state_transaction.block_unix_timestamp_ms(),
                pgc_state: pgc_verification_state,
                orchard_state: orchard_snapshot.as_ref(),
                proof_managed_state: proof_managed_snapshot.as_ref(),
                zk_x509_state: zk_x509_snapshot.as_ref().map(|authoritative_state| {
                    PrivacyZkX509VerificationStateV1 {
                        authoritative_state,
                        certificate_nullifier_consumed: zk_x509_nullifier_consumed,
                    }
                }),
                bootle_lantern_policy: bootle_lantern_policy.as_ref(),
                vega_issuer_record: vega_issuer_record.as_ref(),
            },
        )
        .map_err(privacy_verification_error)?;

        if effects.protocol_id() != self.envelope.protocol_id
            || effects.statement_digest() != self.envelope.statement_digest
            || effects.action_index() != expected_action_index
            || effects.encoded_action_bytes() != encoded_action_bytes
        {
            return Err(Error::InvariantViolation(
                "native privacy verifier returned effects inconsistent with its envelope".into(),
            ));
        }

        match effects.into_ledger() {
            VerifiedPrivacyLedgerEffectsV1::None => state_transaction
                .reserve_privacy_action(expected_action_index, encoded_action_bytes),
            VerifiedPrivacyLedgerEffectsV1::ZkX509Certificate(effect) => {
                let snapshot = zk_x509_snapshot.as_ref().ok_or_else(|| {
                    Error::InvariantViolation(
                        "native X.509 effect has no trusted authoritative snapshot".into(),
                    )
                })?;
                let PrivacyStatementV1::IrohaZkX509StarkP256V0(statement) =
                    &self.envelope.statement
                else {
                    return Err(Error::InvariantViolation(
                        "native X.509 effect has a different statement type".into(),
                    ));
                };
                let trust_anchor = snapshot.trust_anchor();
                let certificate_policy = snapshot.certificate_policy();
                let crl = snapshot.crl_record();
                if effect.namespace != snapshot.namespace()
                    || effect.certificate_nullifier != statement.certificate_nullifier
                    || effect.trust_anchor_record_digest != trust_anchor.record_digest
                    || effect.trust_anchor_record_epoch != trust_anchor.record_epoch
                    || effect.certificate_policy_record_digest != certificate_policy.record_digest
                    || effect.certificate_policy_record_epoch != certificate_policy.record_epoch
                    || effect.crl_record_digest != crl.record_digest
                    || effect.crl_record_epoch != crl.record_epoch
                {
                    return Err(Error::InvariantViolation(
                        "native X.509 effect is inconsistent with trusted state or its statement"
                            .into(),
                    ));
                }
                let nullifier_key = PrivacyNullifierKeyV1::zk_x509_certificate_nullifier(
                    effect.namespace,
                    effect.certificate_nullifier,
                )
                .map_err(|error| {
                    Error::InvariantViolation(
                        format!("verified X.509 certificate nullifier is invalid: {error}").into(),
                    )
                })?;
                if zk_x509_nullifier_key != Some(nullifier_key) {
                    return Err(Error::InvariantViolation(
                        "native X.509 effect selected a different replay key".into(),
                    ));
                }
                if let Some(record) = state_transaction
                    .world
                    .privacy_nullifiers
                    .get(&nullifier_key)
                {
                    record.validate().map_err(|error| {
                        Error::InvariantViolation(
                            format!(
                                "persisted X.509 certificate-nullifier provenance is invalid: {error}"
                            )
                            .into(),
                        )
                    })?;
                    if !matches!(
                        record,
                        PrivacyStateItemRecordV1::ZkX509VerifiedCertificateNullifier { .. }
                    ) {
                        return Err(Error::InvariantViolation(
                            "persisted X.509 certificate nullifier has wrong-role provenance"
                                .into(),
                        ));
                    }
                    return Err(invalid_privacy_parameter(
                        "X.509 certificate nullifier was already consumed",
                    ));
                }
                let provenance = PrivacyStateItemRecordV1::zk_x509_verified_certificate_nullifier(
                    effect.trust_anchor_record_digest,
                    effect.trust_anchor_record_epoch,
                    effect.certificate_policy_record_digest,
                    effect.certificate_policy_record_epoch,
                    effect.crl_record_digest,
                    effect.crl_record_epoch,
                    self.envelope.statement_digest,
                    state_transaction.block_height(),
                    expected_action_index,
                )
                .map_err(invalid_privacy_parameter)?;

                state_transaction
                    .reserve_privacy_action(expected_action_index, encoded_action_bytes)?;
                state_transaction
                    .world
                    .privacy_nullifiers
                    .insert(nullifier_key, provenance);
                Ok(())
            }
            VerifiedPrivacyLedgerEffectsV1::OrchardActions(effect) => {
                let snapshot = orchard_snapshot.as_ref().ok_or_else(|| {
                    Error::InvariantViolation(
                        "native Orchard effect has no trusted pool snapshot".into(),
                    )
                })?;
                let PrivacyStatementV1::OrchardHalo2ActionsV1(statement) = &self.envelope.statement
                else {
                    return Err(Error::InvariantViolation(
                        "native Orchard effect has a different statement type".into(),
                    ));
                };
                let note_commitments = statement
                    .actions
                    .iter()
                    .map(|action| action.note_commitment)
                    .collect::<Vec<_>>();
                let expected_successor =
                    snapshot
                        .derive_successor(&note_commitments)
                        .map_err(|error| {
                            Error::InvariantViolation(
                            format!(
                                "trusted Orchard frontier could not derive its successor: {error}"
                            )
                            .into(),
                        )
                        })?;
                if effect.namespace() != snapshot.namespace()
                    || effect.bootstrap_digest() != snapshot.bootstrap_digest()
                    || effect.asset_definition_id() != snapshot.state().asset_definition_id()
                    || effect.asset_definition_id() != &statement.asset_definition_id
                    || effect.reserve_account() != snapshot.state().reserve_account()
                    || effect.anchor() != statement.anchor
                    || effect.anchor_epoch() != statement.anchor_epoch
                    || !snapshot.contains_retained_anchor(effect.anchor_epoch(), effect.anchor())
                    || effect.current_root() != snapshot.current_root()
                    || effect.current_epoch() != snapshot.current_epoch()
                    || effect.successor_state() != &expected_successor
                    || effect.nullifiers().len() != statement.actions.len()
                    || effect
                        .nullifiers()
                        .iter()
                        .zip(&statement.actions)
                        .any(|(nullifier, action)| *nullifier != action.nullifier)
                    || effect.value_balance() != statement.value_balance
                    || effect.expiry_height() != statement.expiry_height
                    || state_transaction.block_height() > effect.expiry_height()
                {
                    return Err(Error::InvariantViolation(
                        "native Orchard effect is inconsistent with trusted state or its statement"
                            .into(),
                    ));
                }
                if authority == effect.reserve_account()
                    && effect.value_balance().direction != PrivacyValueBalanceDirectionV1::Balanced
                {
                    return Err(invalid_privacy_parameter(
                        "Orchard reserve account cannot submit a directional public bridge",
                    ));
                }

                let mut seen_nullifiers = BTreeSet::new();
                let mut nullifier_keys = Vec::with_capacity(effect.nullifiers().len());
                for nullifier in effect.nullifiers() {
                    let key =
                        PrivacyNullifierKeyV1::orchard_nullifier(effect.namespace(), *nullifier)
                            .map_err(|error| {
                                Error::InvariantViolation(
                                    format!("verified Orchard nullifier is invalid: {error}")
                                        .into(),
                                )
                            })?;
                    if !seen_nullifiers.insert(key) {
                        return Err(Error::InvariantViolation(
                            "native Orchard effect contains duplicate nullifier keys".into(),
                        ));
                    }
                    if state_transaction
                        .world
                        .privacy_nullifiers
                        .get(&key)
                        .is_some()
                    {
                        return Err(invalid_privacy_parameter(
                            "verified Orchard nullifier was already consumed",
                        ));
                    }
                    nullifier_keys.push(key);
                }
                let nullifier_record = PrivacyStateItemRecordV1::orchard_verified_nullifier(
                    effect.bootstrap_digest(),
                    self.envelope.statement_digest,
                    state_transaction.block_height(),
                    expected_action_index,
                )
                .map_err(invalid_privacy_parameter)?;
                let state_key = PrivacyCommitmentKeyV1::orchard_pool_state(effect.namespace())
                    .map_err(invalid_privacy_parameter)?;
                let state_record =
                    PrivacyStateItemRecordV1::orchard_pool_state(effect.successor_state().clone())
                        .map_err(invalid_privacy_parameter)?;
                let root_provenance = PrivacyRootProvenanceV1::orchard_pool_successor(
                    effect.bootstrap_digest(),
                    self.envelope.statement_digest,
                    state_transaction.block_height(),
                    expected_action_index,
                    snapshot.current_epoch(),
                    snapshot.current_root(),
                )
                .map_err(invalid_privacy_parameter)?;
                let root_key = PrivacyRootKeyV1::new(
                    effect.namespace(),
                    PrivacyRootRoleV1::NoteCommitmentAnchor,
                    effect.successor_state().epoch(),
                    effect.successor_state().root(),
                )
                .map_err(invalid_privacy_parameter)?;
                let head_key = PrivacyRootHeadKeyV1::new(
                    effect.namespace(),
                    PrivacyRootRoleV1::NoteCommitmentAnchor,
                )
                .map_err(invalid_privacy_parameter)?;
                let removals = plan_privacy_root_history_update_v1(
                    &state_transaction.world.privacy_roots,
                    &[root_key],
                    state_transaction
                        .world
                        .privacy_consensus_policy
                        .get()
                        .admission_retained_root_count(),
                )
                .map_err(|error| {
                    invalid_privacy_parameter(format!("Orchard successor root rejected: {error}"))
                })?;
                let retention_anchor = removals
                    .last()
                    .map(|key| PrivacyRootRetentionAnchorV1::new(key.epoch(), key.root()))
                    .transpose()
                    .map_err(invalid_privacy_parameter)?
                    .or(snapshot.retention_anchor());
                let root_head = PrivacyRootHeadRecordV1::new(
                    effect.successor_state().epoch(),
                    effect.successor_state().root(),
                    root_provenance,
                    retention_anchor,
                )
                .map_err(invalid_privacy_parameter)?;

                state_transaction
                    .reserve_privacy_action(expected_action_index, encoded_action_bytes)?;
                let balance = effect.value_balance();
                if balance.direction != PrivacyValueBalanceDirectionV1::Balanced {
                    let amount = Quantity::from(balance.amount);
                    match balance.direction {
                        PrivacyValueBalanceDirectionV1::IntoPool => {
                            let source_asset_id =
                                crate::smartcontracts::world::isi::privacy_public_asset_id(
                                    state_transaction,
                                    effect.asset_definition_id(),
                                    authority,
                                )?;
                            Transfer::asset_quantity(
                                source_asset_id,
                                amount,
                                effect.reserve_account().clone(),
                            )
                            .execute(authority, state_transaction)?;
                        }
                        PrivacyValueBalanceDirectionV1::OutOfPool => {
                            let source_asset_id =
                                crate::smartcontracts::world::isi::privacy_public_asset_id(
                                    state_transaction,
                                    effect.asset_definition_id(),
                                    effect.reserve_account(),
                                )?;
                            Transfer::asset_quantity(source_asset_id, amount, authority.clone())
                                .execute(effect.reserve_account(), state_transaction)?;
                        }
                        PrivacyValueBalanceDirectionV1::Balanced => unreachable!(
                            "directional Orchard bridge checked before transfer dispatch"
                        ),
                    }
                }
                for key in removals {
                    state_transaction.world.privacy_roots.remove(key);
                }
                for key in nullifier_keys {
                    state_transaction
                        .world
                        .privacy_nullifiers
                        .insert(key, nullifier_record.clone());
                }
                state_transaction
                    .world
                    .privacy_commitments
                    .insert(state_key, state_record);
                state_transaction
                    .world
                    .privacy_roots
                    .insert(root_key, root_provenance);
                state_transaction
                    .world
                    .privacy_root_heads
                    .insert(head_key, root_head);
                Ok(())
            }
            VerifiedPrivacyLedgerEffectsV1::ProofManagedPool(effect) => {
                let snapshot = proof_managed_snapshot.as_ref().ok_or_else(|| {
                    Error::InvariantViolation(
                        "native proof-managed effect has no trusted pool snapshot".into(),
                    )
                })?;
                let (asset_definition_id, statement_anchor_is_valid, value_balance) = match &self
                    .envelope
                    .statement
                {
                    PrivacyStatementV1::MoneroFcmpPlusPlusV1(statement) => (
                        &statement.asset_definition_id,
                        snapshot.contains_retained_root(
                            statement.root_epoch,
                            statement.output_set_root.history_commitment(),
                        ),
                        None,
                    ),
                    PrivacyStatementV1::IrohaIvmPrivateNoteStarkV1(statement) => (
                        &statement.asset_definition_id,
                        snapshot.contains_retained_root(statement.root_epoch, statement.state_root),
                        Some(statement.value_balance),
                    ),
                    PrivacyStatementV1::PqMaspStarkV0(statement) => (
                        &statement.asset_definition_id,
                        snapshot.contains_retained_root(statement.anchor_epoch, statement.anchor),
                        None,
                    ),
                    _ => {
                        return Err(Error::InvariantViolation(
                            "native proof-managed effect has a different statement type".into(),
                        ));
                    }
                };
                if effect.namespace() != snapshot.namespace()
                    || effect.bootstrap_digest() != snapshot.bootstrap_digest()
                    || effect.asset_definition_id() != asset_definition_id
                    || effect.asset_definition_id() != snapshot.bootstrap().asset_definition_id()
                    || !statement_anchor_is_valid
                    || effect.current_root() != snapshot.current_root()
                    || effect.current_epoch() != snapshot.current_epoch()
                    || effect.next_epoch()
                        != effect.current_epoch().checked_add(1).ok_or_else(|| {
                            Error::InvariantViolation("proof-managed pool epoch overflow".into())
                        })?
                    || effect.next_root() == effect.current_root()
                    || effect.value_balance() != value_balance
                {
                    return Err(Error::InvariantViolation(
                        "native proof-managed effect is inconsistent with trusted state or its statement"
                            .into(),
                    ));
                }

                let reserve_account = snapshot.bootstrap().reserve_account();
                match (effect.value_balance(), reserve_account) {
                    (Some(balance), Some(reserve_account)) => {
                        if authority == reserve_account
                            && balance.direction != PrivacyValueBalanceDirectionV1::Balanced
                        {
                            return Err(invalid_privacy_parameter(
                                "proof-managed reserve account cannot submit a directional public bridge",
                            ));
                        }
                    }
                    (None, None) => {}
                    _ => {
                        return Err(Error::InvariantViolation(
                            "native proof-managed public balance differs from governed reserve state"
                                .into(),
                        ));
                    }
                }

                let (nullifier_len, output_len) = match effect.transition() {
                    VerifiedProofManagedPoolTransitionV1::Fcmp {
                        key_images,
                        outputs,
                        ..
                    } => (key_images.len(), outputs.len()),
                    VerifiedProofManagedPoolTransitionV1::IvmPrivateNote {
                        nullifiers,
                        output_commitments,
                        ..
                    }
                    | VerifiedProofManagedPoolTransitionV1::PqMasp {
                        nullifiers,
                        output_commitments,
                        ..
                    } => (nullifiers.len(), output_commitments.len()),
                };
                let nullifier_count = u32::try_from(nullifier_len).map_err(|_| {
                    Error::InvariantViolation(
                        "proof-managed verified nullifier count overflow".into(),
                    )
                })?;
                let output_count = u32::try_from(output_len).map_err(|_| {
                    Error::InvariantViolation("proof-managed verified output count overflow".into())
                })?;
                let verified_nullifier =
                    PrivacyStateItemRecordV1::proof_managed_pool_verified_nullifier(
                        effect.bootstrap_digest(),
                        self.envelope.statement_digest,
                        nullifier_count,
                        output_count,
                        state_transaction.block_height(),
                        expected_action_index,
                    )
                    .map_err(invalid_privacy_parameter)?;
                let (nullifier_keys, output_records, accumulator_state) = match effect.transition()
                {
                    VerifiedProofManagedPoolTransitionV1::Fcmp {
                        key_images,
                        outputs,
                        successor_state,
                    } => {
                        let mut seen_nullifier_keys = BTreeSet::new();
                        let mut nullifier_keys = Vec::new();
                        let mut seen_commitment_keys = BTreeSet::new();
                        let mut output_records = Vec::new();
                        let PrivacyStatementV1::MoneroFcmpPlusPlusV1(statement) =
                            &self.envelope.statement
                        else {
                            return Err(Error::InvariantViolation(
                                "native FCMP++ effect has a different statement type".into(),
                            ));
                        };
                        let expected_key_images = statement
                            .inputs
                            .iter()
                            .map(|input| input.key_image)
                            .collect::<Vec<_>>();
                        let expected_successor = snapshot
                            .derive_fcmp_successor(&statement.outputs)
                            .map_err(|error| {
                                Error::InvariantViolation(
                                    format!(
                                        "trusted FCMP++ curve frontier could not derive its successor: {error}"
                                    )
                                    .into(),
                                )
                            })?;
                        if key_images != &expected_key_images
                            || outputs != &statement.outputs
                            || successor_state != &expected_successor
                            || effect.next_epoch() != expected_successor.epoch()
                            || effect.next_root() != expected_successor.root().history_commitment()
                        {
                            return Err(Error::InvariantViolation(
                                "native FCMP++ effect differs from its statement or validator-derived successor"
                                    .into(),
                            ));
                        }
                        nullifier_keys
                            .try_reserve_exact(key_images.len())
                            .map_err(|_| {
                                Error::InvariantViolation(
                                    "verified FCMP++ key-image allocation failed".into(),
                                )
                            })?;
                        for key_image in key_images {
                            let key = PrivacyNullifierKeyV1::fcmp_key_image(
                                effect.namespace(),
                                *key_image,
                            )
                            .map_err(|error| {
                                Error::InvariantViolation(
                                    format!("verified FCMP++ key image is invalid: {error}").into(),
                                )
                            })?;
                            if !seen_nullifier_keys.insert(key)
                                || state_transaction
                                    .world
                                    .privacy_nullifiers
                                    .get(&key)
                                    .is_some()
                            {
                                return Err(invalid_privacy_parameter(
                                    "verified FCMP++ key image is duplicate or already consumed",
                                ));
                            }
                            nullifier_keys.push(key);
                        }
                        output_records
                            .try_reserve_exact(outputs.len())
                            .map_err(|_| {
                                Error::InvariantViolation(
                                    "verified FCMP++ output allocation failed".into(),
                                )
                            })?;
                        for (output_index, output) in outputs.iter().copied().enumerate() {
                            let key = PrivacyCommitmentKeyV1::fcmp_output(
                                effect.namespace(),
                                output.output_id(),
                            )
                            .map_err(|error| {
                                Error::InvariantViolation(
                                    format!("verified FCMP++ output is invalid: {error}").into(),
                                )
                            })?;
                            if !seen_commitment_keys.insert(key)
                                || state_transaction
                                    .world
                                    .privacy_commitments
                                    .get(&key)
                                    .is_some()
                            {
                                return Err(invalid_privacy_parameter(
                                    "verified FCMP++ output is duplicate or already exists",
                                ));
                            }
                            let output_index = u32::try_from(output_index).map_err(|_| {
                                Error::InvariantViolation(
                                    "verified FCMP++ output index overflow".into(),
                                )
                            })?;
                            let append_position = snapshot
                                .output_count()
                                .checked_add(u64::from(output_index))
                                .ok_or_else(|| {
                                    Error::InvariantViolation(
                                        "verified FCMP++ append position overflow".into(),
                                    )
                                })?;
                            let record = PrivacyStateItemRecordV1::fcmp_verified_output(
                                effect.bootstrap_digest(),
                                output,
                                self.envelope.statement_digest,
                                effect.next_epoch(),
                                output_index,
                                append_position,
                                nullifier_count,
                                output_count,
                                state_transaction.block_height(),
                                expected_action_index,
                            )
                            .map_err(invalid_privacy_parameter)?;
                            output_records.push((key, record));
                        }
                        (
                            nullifier_keys,
                            output_records,
                            PrivacyProofManagedPoolAccumulatorStateV1::Fcmp(expected_successor),
                        )
                    }
                    VerifiedProofManagedPoolTransitionV1::IvmPrivateNote {
                        nullifiers,
                        output_commitments,
                        successor_state,
                    } => {
                        let PrivacyStatementV1::IrohaIvmPrivateNoteStarkV1(statement) =
                            &self.envelope.statement
                        else {
                            return Err(Error::InvariantViolation(
                                "native private-IVM effect has a different statement type".into(),
                            ));
                        };
                        prepare_proof_managed_note_apply_v1(
                            ProofManagedNoteApplyContextV1 {
                                effect: &effect,
                                snapshot,
                                statement_digest: self.envelope.statement_digest,
                                block_height: state_transaction.block_height(),
                                expected_action_index,
                                state_transaction,
                            },
                            TypedProofManagedNoteApplyV1::IvmPrivateNote {
                                statement,
                                nullifiers,
                                output_commitments,
                                successor_state,
                            },
                        )?
                    }
                    VerifiedProofManagedPoolTransitionV1::PqMasp {
                        nullifiers,
                        output_commitments,
                        successor_state,
                    } => {
                        let PrivacyStatementV1::PqMaspStarkV0(statement) = &self.envelope.statement
                        else {
                            return Err(Error::InvariantViolation(
                                "native PQ-MASP effect has a different statement type".into(),
                            ));
                        };
                        prepare_proof_managed_note_apply_v1(
                            ProofManagedNoteApplyContextV1 {
                                effect: &effect,
                                snapshot,
                                statement_digest: self.envelope.statement_digest,
                                block_height: state_transaction.block_height(),
                                expected_action_index,
                                state_transaction,
                            },
                            TypedProofManagedNoteApplyV1::PqMasp {
                                statement,
                                nullifiers,
                                output_commitments,
                                successor_state,
                            },
                        )?
                    }
                };

                let config_key =
                    PrivacyCommitmentKeyV1::proof_managed_pool_config(effect.namespace())
                        .map_err(invalid_privacy_parameter)?;
                let config_record = PrivacyStateItemRecordV1::proof_managed_pool_state(
                    snapshot.bootstrap().clone(),
                    snapshot.bootstrap_digest(),
                    snapshot.initial_root(),
                    accumulator_state,
                    snapshot.bootstrap_admitted_at_height(),
                )
                .map_err(|error| {
                    Error::InvariantViolation(
                        format!("verified proof-managed successor state is invalid: {error}")
                            .into(),
                    )
                })?;
                let root_provenance = PrivacyRootProvenanceV1::proof_managed_pool_successor(
                    effect.bootstrap_digest(),
                    self.envelope.protocol_id,
                    self.envelope.statement_digest,
                    nullifier_count,
                    output_count,
                    state_transaction.block_height(),
                    expected_action_index,
                    snapshot.current_epoch(),
                    snapshot.current_root(),
                )
                .map_err(invalid_privacy_parameter)?;
                let root_key = PrivacyRootKeyV1::new(
                    effect.namespace(),
                    snapshot.root_role(),
                    effect.next_epoch(),
                    effect.next_root(),
                )
                .map_err(invalid_privacy_parameter)?;
                let head_key = PrivacyRootHeadKeyV1::new(effect.namespace(), snapshot.root_role())
                    .map_err(invalid_privacy_parameter)?;
                let removals = plan_privacy_root_history_update_v1(
                    &state_transaction.world.privacy_roots,
                    &[root_key],
                    state_transaction
                        .world
                        .privacy_consensus_policy
                        .get()
                        .admission_retained_root_count(),
                )
                .map_err(|error| {
                    invalid_privacy_parameter(format!(
                        "proof-managed successor root rejected: {error}"
                    ))
                })?;
                let retention_anchor = removals
                    .last()
                    .map(|key| PrivacyRootRetentionAnchorV1::new(key.epoch(), key.root()))
                    .transpose()
                    .map_err(invalid_privacy_parameter)?
                    .or(snapshot.retention_anchor());
                let root_head = PrivacyRootHeadRecordV1::new(
                    effect.next_epoch(),
                    effect.next_root(),
                    root_provenance,
                    retention_anchor,
                )
                .map_err(invalid_privacy_parameter)?;

                state_transaction
                    .reserve_privacy_action(expected_action_index, encoded_action_bytes)?;
                if let (Some(balance), Some(reserve_account)) =
                    (effect.value_balance(), reserve_account)
                    && balance.direction != PrivacyValueBalanceDirectionV1::Balanced
                {
                    let amount = Quantity::from(balance.amount);
                    match balance.direction {
                        PrivacyValueBalanceDirectionV1::IntoPool => {
                            let source_asset_id =
                                crate::smartcontracts::world::isi::privacy_public_asset_id(
                                    state_transaction,
                                    effect.asset_definition_id(),
                                    authority,
                                )?;
                            Transfer::asset_quantity(
                                source_asset_id,
                                amount,
                                reserve_account.clone(),
                            )
                            .execute(authority, state_transaction)?;
                        }
                        PrivacyValueBalanceDirectionV1::OutOfPool => {
                            let source_asset_id =
                                crate::smartcontracts::world::isi::privacy_public_asset_id(
                                    state_transaction,
                                    effect.asset_definition_id(),
                                    reserve_account,
                                )?;
                            Transfer::asset_quantity(source_asset_id, amount, authority.clone())
                                .execute(reserve_account, state_transaction)?;
                        }
                        PrivacyValueBalanceDirectionV1::Balanced => unreachable!(
                            "directional proof-managed bridge checked before transfer dispatch"
                        ),
                    }
                }
                for key in removals {
                    state_transaction.world.privacy_roots.remove(key);
                }
                for key in nullifier_keys {
                    state_transaction
                        .world
                        .privacy_nullifiers
                        .insert(key, verified_nullifier.clone());
                }
                for (key, record) in output_records {
                    state_transaction
                        .world
                        .privacy_commitments
                        .insert(key, record);
                }
                state_transaction
                    .world
                    .privacy_commitments
                    .insert(config_key, config_record);
                state_transaction
                    .world
                    .privacy_roots
                    .insert(root_key, root_provenance);
                state_transaction
                    .world
                    .privacy_root_heads
                    .insert(head_key, root_head);
                Ok(())
            }
            VerifiedPrivacyLedgerEffectsV1::ZkAceAuthorization(effect) => {
                let policy = zk_ace_policy.as_ref().ok_or_else(|| {
                    Error::InvariantViolation(
                        "native ZK-ACE effect has no trusted policy state".into(),
                    )
                })?;
                let replay_key = zk_ace_replay_key.ok_or_else(|| {
                    Error::InvariantViolation(
                        "native ZK-ACE effect has no trusted replay key".into(),
                    )
                })?;
                let PrivacyStatementV1::ZkAcePqAuthorizationV0(statement) =
                    &self.envelope.statement
                else {
                    return Err(Error::InvariantViolation(
                        "native ZK-ACE effect has a different statement type".into(),
                    ));
                };
                if effect.policy_id != statement.policy_id
                    || effect.policy_digest != statement.policy_digest
                    || effect.identity_commitment != statement.identity_commitment
                    || effect.authorization_epoch != statement.authorization_epoch
                    || effect.source != statement.source
                    || effect.destination != statement.destination
                    || effect.asset_definition_id != statement.asset_definition_id
                    || effect.amount != statement.amount
                    || effect.replay_nullifier != statement.replay_nullifier
                    || effect.policy_id != policy.policy_id
                    || effect.policy_digest != policy.policy_digest
                    || effect.identity_commitment != policy.identity_commitment
                    || effect.authorization_epoch != policy.authorization_epoch
                    || effect.asset_definition_id != policy.asset_definition_id
                    || policy
                        .source_allowlist
                        .binary_search(&effect.source)
                        .is_err()
                {
                    return Err(Error::InvariantViolation(
                        "native ZK-ACE effect is inconsistent with trusted state or its statement"
                            .into(),
                    ));
                }
                let expected_replay_key =
                    PrivacyNullifierKeyV1::zk_ace_replay(effect.policy_id, effect.replay_nullifier)
                        .map_err(|error| {
                            Error::InvariantViolation(
                                format!("verified ZK-ACE replay key is invalid: {error}").into(),
                            )
                        })?;
                if replay_key != expected_replay_key {
                    return Err(Error::InvariantViolation(
                        "native ZK-ACE effect changed its replay key".into(),
                    ));
                }
                if state_transaction
                    .world
                    .privacy_nullifiers
                    .get(&replay_key)
                    .is_some()
                {
                    return Err(invalid_privacy_parameter(
                        "verified ZK-ACE replay nullifier was already consumed",
                    ));
                }
                let replay_record = PrivacyStateItemRecordV1::zk_ace_verified_authorization(
                    policy.policy_id,
                    policy.record_digest,
                    self.envelope.statement_digest,
                    state_transaction.block_height(),
                    expected_action_index,
                )
                .map_err(invalid_privacy_parameter)?;
                let source_asset_id = crate::smartcontracts::world::isi::privacy_public_asset_id(
                    state_transaction,
                    &effect.asset_definition_id,
                    &effect.source,
                )?;
                let amount = Quantity::from(effect.amount);

                state_transaction
                    .reserve_privacy_action(expected_action_index, encoded_action_bytes)?;
                Transfer::asset_quantity(source_asset_id, amount, effect.destination)
                    .execute(&effect.source, state_transaction)?;
                state_transaction
                    .world
                    .privacy_nullifiers
                    .insert(replay_key, replay_record);
                Ok(())
            }
            VerifiedPrivacyLedgerEffectsV1::ZkAmsBatchAdmission(effect) => {
                let snapshot = zk_ams_snapshot.as_ref().ok_or_else(|| {
                    Error::InvariantViolation(
                        "native ZK-AMS batch effect has no trusted registry snapshot".into(),
                    )
                })?;
                let PrivacyStatementV1::IrohaZkAmsV1(statement) = &self.envelope.statement else {
                    return Err(Error::InvariantViolation(
                        "native ZK-AMS batch effect has a different statement type".into(),
                    ));
                };
                let PrivacyZkAmsActionV1::BatchAdmission(batch) = &statement.action else {
                    return Err(Error::InvariantViolation(
                        "native ZK-AMS batch effect has a provisioning statement".into(),
                    ));
                };
                let expected_next_epoch =
                    snapshot.current_epoch().checked_add(1).ok_or_else(|| {
                        Error::InvariantViolation("ZK-AMS registry epoch overflow".into())
                    })?;
                if effect.issuer_id != statement.issuer_id
                    || effect.policy_id != statement.policy_id
                    || effect.policy_digest != statement.policy_digest
                    || effect.issuer_policy_record_digest != snapshot.issuer_policy_record_digest()
                    || effect.registry_id != statement.registry_id
                    || effect.registry_record_digest != statement.registry_record_digest
                    || effect.current_root != snapshot.current_root()
                    || effect.current_epoch != snapshot.current_epoch()
                    || effect.next_root != batch.next_account_registry_root
                    || effect.next_epoch != expected_next_epoch
                    || effect.anchors != batch.anchors
                {
                    return Err(Error::InvariantViolation(
                        "native ZK-AMS batch effect is inconsistent with trusted state or its statement"
                            .into(),
                    ));
                }
                let expected_registry_record = zk_ams_registry_record_digest_v1(
                    effect.issuer_id,
                    effect.registry_id,
                    effect.policy_id,
                    effect.issuer_policy_record_digest,
                    effect.policy_digest,
                    snapshot.current_root(),
                    snapshot.current_epoch(),
                );
                if expected_registry_record != effect.registry_record_digest {
                    return Err(Error::InvariantViolation(
                        "native ZK-AMS batch effect carries a non-authoritative registry record"
                            .into(),
                    ));
                }
                let batch_size = u32::try_from(effect.anchors.len()).map_err(|_| {
                    Error::InvariantViolation(
                        "verified ZK-AMS anchor count cannot be represented".into(),
                    )
                })?;
                let mut computed_next_root = snapshot.current_root();
                let mut item_keys = Vec::with_capacity(effect.anchors.len().saturating_mul(2));
                let mut seen_item_keys = BTreeSet::new();
                for (index, anchor) in effect.anchors.iter().copied().enumerate() {
                    let anchor_index = u32::try_from(index).map_err(|_| {
                        Error::InvariantViolation(
                            "verified ZK-AMS anchor index cannot be represented".into(),
                        )
                    })?;
                    computed_next_root = zk_ams_registry_transition_root_v1(
                        effect.registry_id,
                        computed_next_root,
                        snapshot.current_epoch(),
                        expected_next_epoch,
                        batch_size,
                        anchor_index,
                        anchor,
                    );
                    let phc_key =
                        PrivacyCommitmentKeyV1::zk_ams_phc(snapshot.namespace(), anchor.phc_hash)
                            .map_err(|error| {
                            Error::InvariantViolation(
                                format!("verified ZK-AMS PHC key is invalid: {error}").into(),
                            )
                        })?;
                    let seed_key = PrivacyCommitmentKeyV1::zk_ams_seed_key(
                        snapshot.namespace(),
                        anchor.seed_public_key,
                    )
                    .map_err(|error| {
                        Error::InvariantViolation(
                            format!("verified ZK-AMS seed key is invalid: {error}").into(),
                        )
                    })?;
                    if !seen_item_keys.insert(phc_key) || !seen_item_keys.insert(seed_key) {
                        return Err(Error::InvariantViolation(
                            "verified ZK-AMS batch contains duplicate typed state keys".into(),
                        ));
                    }
                    if state_transaction
                        .world
                        .privacy_commitments
                        .get(&phc_key)
                        .is_some()
                        || state_transaction
                            .world
                            .privacy_commitments
                            .get(&seed_key)
                            .is_some()
                    {
                        return Err(invalid_privacy_parameter(
                            "verified ZK-AMS batch attempts to re-admit existing state",
                        ));
                    }
                    item_keys.push(phc_key);
                    item_keys.push(seed_key);
                }
                if computed_next_root != effect.next_root {
                    return Err(Error::InvariantViolation(
                        "verified ZK-AMS successor root is inconsistent".into(),
                    ));
                }

                let item_provenance = PrivacyStateItemRecordV1::zk_ams_verified_proof(
                    snapshot.bootstrap_digest(),
                    self.envelope.statement_digest,
                    state_transaction.block_height(),
                    expected_action_index,
                )
                .map_err(invalid_privacy_parameter)?;
                let root_provenance = PrivacyRootProvenanceV1::zk_ams_registry_successor(
                    snapshot.bootstrap_digest(),
                    self.envelope.statement_digest,
                    state_transaction.block_height(),
                    expected_action_index,
                    snapshot.current_epoch(),
                    snapshot.current_root(),
                )
                .map_err(invalid_privacy_parameter)?;
                let root_key = PrivacyRootKeyV1::new(
                    snapshot.namespace(),
                    PrivacyRootRoleV1::AccountRegistry,
                    expected_next_epoch,
                    computed_next_root,
                )
                .map_err(invalid_privacy_parameter)?;
                let head_key = PrivacyRootHeadKeyV1::new(
                    snapshot.namespace(),
                    PrivacyRootRoleV1::AccountRegistry,
                )
                .map_err(invalid_privacy_parameter)?;
                let removals = plan_privacy_root_history_update_v1(
                    &state_transaction.world.privacy_roots,
                    &[root_key],
                    state_transaction
                        .world
                        .privacy_consensus_policy
                        .get()
                        .admission_retained_root_count(),
                )
                .map_err(|error| {
                    invalid_privacy_parameter(format!(
                        "ZK-AMS AccountRegistry successor rejected: {error}"
                    ))
                })?;
                let retention_anchor = removals
                    .last()
                    .map(|key| PrivacyRootRetentionAnchorV1::new(key.epoch(), key.root()))
                    .transpose()
                    .map_err(invalid_privacy_parameter)?
                    .or(snapshot.retention_anchor());
                let root_head = PrivacyRootHeadRecordV1::new(
                    expected_next_epoch,
                    computed_next_root,
                    root_provenance,
                    retention_anchor,
                )
                .map_err(invalid_privacy_parameter)?;

                state_transaction
                    .reserve_privacy_action(expected_action_index, encoded_action_bytes)?;
                for key in removals {
                    state_transaction.world.privacy_roots.remove(key);
                }
                for key in item_keys {
                    state_transaction
                        .world
                        .privacy_commitments
                        .insert(key, item_provenance.clone());
                }
                state_transaction
                    .world
                    .privacy_roots
                    .insert(root_key, root_provenance);
                state_transaction
                    .world
                    .privacy_root_heads
                    .insert(head_key, root_head);
                Ok(())
            }
            VerifiedPrivacyLedgerEffectsV1::ZkAmsProvisionAccount(effect) => {
                let snapshot = zk_ams_snapshot.as_ref().ok_or_else(|| {
                    Error::InvariantViolation(
                        "native ZK-AMS provisioning effect has no trusted registry snapshot".into(),
                    )
                })?;
                let PrivacyStatementV1::IrohaZkAmsV1(statement) = &self.envelope.statement else {
                    return Err(Error::InvariantViolation(
                        "native ZK-AMS provisioning effect has a different statement type".into(),
                    ));
                };
                let PrivacyZkAmsActionV1::ProvisionAccount(provision) = &statement.action else {
                    return Err(Error::InvariantViolation(
                        "native ZK-AMS provisioning effect has a batch statement".into(),
                    ));
                };
                if effect.issuer_id != statement.issuer_id
                    || effect.policy_id != statement.policy_id
                    || effect.policy_digest != statement.policy_digest
                    || effect.issuer_policy_record_digest != snapshot.issuer_policy_record_digest()
                    || effect.registry_id != statement.registry_id
                    || effect.registry_record_digest != statement.registry_record_digest
                    || effect.current_root != snapshot.current_root()
                    || effect.current_epoch != snapshot.current_epoch()
                    || effect.ring != provision.admitted_seed_key_ring
                    || effect.account_id != provision.account_id
                    || effect.key_image != provision.key_image
                {
                    return Err(Error::InvariantViolation(
                        "native ZK-AMS provisioning effect is inconsistent with trusted state or its statement"
                            .into(),
                    ));
                }
                let expected_registry_record = zk_ams_registry_record_digest_v1(
                    effect.issuer_id,
                    effect.registry_id,
                    effect.policy_id,
                    effect.issuer_policy_record_digest,
                    effect.policy_digest,
                    snapshot.current_root(),
                    snapshot.current_epoch(),
                );
                if expected_registry_record != effect.registry_record_digest {
                    return Err(Error::InvariantViolation(
                        "native ZK-AMS provisioning effect carries a non-authoritative registry record"
                            .into(),
                    ));
                }
                for seed_public_key in &effect.ring {
                    let seed_key = PrivacyCommitmentKeyV1::zk_ams_seed_key(
                        snapshot.namespace(),
                        *seed_public_key,
                    )
                    .map_err(|error| {
                        Error::InvariantViolation(
                            format!("verified ZK-AMS ring key is invalid: {error}").into(),
                        )
                    })?;
                    let record = state_transaction
                        .world
                        .privacy_commitments
                        .get(&seed_key)
                        .ok_or_else(|| {
                            invalid_privacy_parameter(
                                "verified ZK-AMS ring contains an unadmitted seed key",
                            )
                        })?;
                    record.validate().map_err(|error| {
                        Error::InvariantViolation(
                            format!("persisted ZK-AMS ring provenance is invalid: {error}").into(),
                        )
                    })?;
                    if !matches!(
                        record,
                        PrivacyStateItemRecordV1::ZkAmsVerifiedProof {
                            bootstrap_digest,
                            ..
                        } if *bootstrap_digest == snapshot.bootstrap_digest()
                    ) {
                        return Err(Error::InvariantViolation(
                            "verified ZK-AMS ring contains cross-bootstrap state".into(),
                        ));
                    }
                }
                let image_key =
                    PrivacyNullifierKeyV1::zk_ams_key_image(snapshot.namespace(), effect.key_image)
                        .map_err(|error| {
                            Error::InvariantViolation(
                                format!("verified ZK-AMS key image is invalid: {error}").into(),
                            )
                        })?;
                if state_transaction
                    .world
                    .privacy_nullifiers
                    .get(&image_key)
                    .is_some()
                {
                    return Err(invalid_privacy_parameter(
                        "verified ZK-AMS provisioning key image was already consumed",
                    ));
                }
                if state_transaction
                    .world
                    .accounts
                    .get(&effect.account_id)
                    .is_some()
                {
                    return Err(invalid_privacy_parameter(
                        "verified ZK-AMS provisioning target account already exists",
                    ));
                }
                super::domain::isi::ensure_controller_capabilities(
                    effect.account_id.controller(),
                    &state_transaction.crypto.allowed_signing,
                    &state_transaction.crypto.allowed_curve_ids,
                )?;
                let item_provenance = PrivacyStateItemRecordV1::zk_ams_verified_proof(
                    snapshot.bootstrap_digest(),
                    self.envelope.statement_digest,
                    state_transaction.block_height(),
                    expected_action_index,
                )
                .map_err(invalid_privacy_parameter)?;

                state_transaction
                    .reserve_privacy_action(expected_action_index, encoded_action_bytes)?;
                Register::account(Account::new(effect.account_id.clone()))
                    .execute(authority, state_transaction)?;
                state_transaction
                    .world
                    .privacy_nullifiers
                    .insert(image_key, item_provenance);
                Ok(())
            }
            VerifiedPrivacyLedgerEffectsV1::AnonymousPgcPayment(effect) => {
                let snapshot = pgc_snapshot.as_ref().ok_or_else(|| {
                    Error::InvariantViolation(
                        "native Anonymous PGC effect has no trusted pool snapshot".into(),
                    )
                })?;
                let expected_next_epoch =
                    snapshot.current_epoch().checked_add(1).ok_or_else(|| {
                        Error::InvariantViolation(
                            "Anonymous PGC account-state epoch overflow".into(),
                        )
                    })?;
                if effect.namespace() != snapshot.namespace()
                    || effect.total_supply() != snapshot.invariant().total_supply()
                    || effect.current_root() != snapshot.current_root()
                    || effect.current_epoch() != snapshot.current_epoch()
                    || effect.next_epoch() != expected_next_epoch
                    || effect.accounts().len() != snapshot.accounts().len()
                    || effect
                        .accounts()
                        .iter()
                        .zip(snapshot.accounts())
                        .any(|(next, current)| next.public_key != current.public_key)
                {
                    return Err(Error::InvariantViolation(
                        "native Anonymous PGC verifier returned effects inconsistent with trusted state"
                            .into(),
                    ));
                }
                let computed_next_root = compute_privacy_pgc_account_state_root_v1(
                    effect.namespace(),
                    effect.next_epoch(),
                    effect.total_supply(),
                    effect.accounts(),
                )
                .map_err(|error| {
                    Error::InvariantViolation(
                        format!("verified Anonymous PGC successor table is not canonical: {error}")
                            .into(),
                    )
                })?;
                if computed_next_root != effect.next_root() {
                    return Err(Error::InvariantViolation(
                        "verified Anonymous PGC successor root is inconsistent".into(),
                    ));
                }

                let account_provenance = PrivacyPgcAccountProvenanceV1::verified_proof(
                    self.envelope.statement_digest,
                    state_transaction.block_height(),
                    expected_action_index,
                )
                .map_err(invalid_privacy_parameter)?;
                let pool_invariant_digest = snapshot
                    .invariant()
                    .digest(effect.namespace())
                    .map_err(|error| {
                        Error::InvariantViolation(
                            format!("verified Anonymous PGC pool invariant digest failed: {error}")
                                .into(),
                        )
                    })?;
                let root_provenance = PrivacyRootProvenanceV1::verified_pgc_successor(
                    self.envelope.statement_digest,
                    state_transaction.block_height(),
                    expected_action_index,
                    snapshot.current_epoch(),
                    snapshot.current_root(),
                    pool_invariant_digest,
                )
                .map_err(invalid_privacy_parameter)?;
                let mut seen_keys = BTreeSet::new();
                let mut account_updates = Vec::with_capacity(effect.accounts().len());
                for account in effect.accounts() {
                    let key = PrivacyPgcAccountKeyV1::new(effect.namespace(), account.public_key)
                        .map_err(invalid_privacy_parameter)?;
                    if !seen_keys.insert(key) {
                        return Err(Error::InvariantViolation(
                            "native Anonymous PGC successor contains duplicate account keys".into(),
                        ));
                    }
                    let state = PrivacyPgcAccountStateV1::new(
                        account.encrypted_balance,
                        effect.next_epoch(),
                        account_provenance,
                    )
                    .map_err(invalid_privacy_parameter)?;
                    account_updates.push((key, state));
                }
                let root_key = PrivacyRootKeyV1::new(
                    effect.namespace(),
                    PrivacyRootRoleV1::PgcAccountState,
                    effect.next_epoch(),
                    effect.next_root(),
                )
                .map_err(invalid_privacy_parameter)?;
                let head_key = PrivacyRootHeadKeyV1::new(
                    effect.namespace(),
                    PrivacyRootRoleV1::PgcAccountState,
                )
                .map_err(invalid_privacy_parameter)?;
                let removals = plan_privacy_root_history_update_v1(
                    &state_transaction.world.privacy_roots,
                    &[root_key],
                    state_transaction
                        .world
                        .privacy_consensus_policy
                        .get()
                        .current_limits
                        .retained_root_count,
                )
                .map_err(|error| {
                    invalid_privacy_parameter(format!(
                        "Anonymous PGC successor root rejected: {error}"
                    ))
                })?;
                let retention_anchor = removals
                    .last()
                    .map(|key| PrivacyRootRetentionAnchorV1::new(key.epoch(), key.root()))
                    .transpose()
                    .map_err(invalid_privacy_parameter)?
                    .or(snapshot.retention_anchor());
                let root_head = PrivacyRootHeadRecordV1::new(
                    effect.next_epoch(),
                    effect.next_root(),
                    root_provenance,
                    retention_anchor,
                )
                .map_err(invalid_privacy_parameter)?;

                state_transaction
                    .reserve_privacy_action(expected_action_index, encoded_action_bytes)?;
                for key in removals {
                    state_transaction.world.privacy_roots.remove(key);
                }
                for (key, state) in account_updates {
                    state_transaction
                        .world
                        .privacy_pgc_accounts
                        .insert(key, state);
                }
                state_transaction
                    .world
                    .privacy_roots
                    .insert(root_key, root_provenance);
                state_transaction
                    .world
                    .privacy_root_heads
                    .insert(head_key, root_head);
                Ok(())
            }
        }
    }
}

#[cfg(test)]
mod tests;
