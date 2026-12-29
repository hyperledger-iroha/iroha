//! Exhaustive native privacy proof verification boundary.
//!
//! An admitted envelope must pass the locally compiled governance manifest,
//! intrinsic typed validation, execution-context binding, strict native wire
//! decoding, and the protocol's cryptographic verifier in that order. Only
//! this module can construct [`VerifiedPrivacyEffectsV1`], so state handlers
//! cannot derive ledger effects from unverified caller-controlled bytes.

#[cfg(feature = "zk-stark")]
use iroha_data_model::zk::ZkAcePrivacyPublicInputsV1;
use iroha_data_model::{
    ChainId,
    account::AccountId,
    asset::AssetDefinitionId,
    privacy::{
        AnonymousPgcKOutOfNStatementV1, BootleLanternIssuerPolicyLifecycleV1,
        BootleLanternIssuerPolicyV1, IrohaBootleLanternAnoncredStatementV1,
        IrohaIvmPrivateNoteStarkStatementV1, IrohaJindoPolynomialCommitmentStatementV1,
        IrohaZkAmsStatementV1, MoneroFcmpPlusPlusStatementV1, OrchardHalo2ActionsStatementV1,
        PqMaspStarkStatementV1, PrivacyCommitmentV1, PrivacyConsensusLimitsV1,
        PrivacyFcmpKeyImageV1, PrivacyFcmpOutputTupleV1, PrivacyNamespaceV1,
        PrivacyNativeConsensusBindingV1, PrivacyNativeConsensusBindingValidationErrorV1,
        PrivacyNullifierV1, PrivacyP256CiphertextV1, PrivacyP256PointV1,
        PrivacyPgcAccountBootstrapDigestV1, PrivacyPgcAccountV1, PrivacyPgcBootstrapProofDigestV1,
        PrivacyPolicyDigestV1, PrivacyPolicyIdV1, PrivacyProofBytesV1, PrivacyProofEnvelopeV1,
        PrivacyProofEnvelopeValidationError, PrivacyProtocolActivationRecordV1,
        PrivacyProtocolIdV1, PrivacyRootRoleV1, PrivacyRootV1, PrivacyStatementDigestV1,
        PrivacyStatementV1, PrivacyValueBalanceDirectionV1, PrivacyValueBalanceV1,
        PrivacyVeRangeBitLengthV1, PrivacyVegaIssuerRecordLifecycleV1, PrivacyVegaIssuerRecordV1,
        PrivacyZkAmsActionV1, VegaExistingCredentialStatementV1,
    },
};
use thiserror::Error;

#[cfg(feature = "zk-stark")]
use crate::privacy_engines::zk_ace::{ZkAceNativeErrorV1, verify_zk_ace_privacy_v1};
#[cfg(feature = "privacy-release-evidence")]
use crate::privacy_profiles::{
    validate_compiled_privacy_activation_against_profile_v1,
    zk_x509_release_candidate_profile_material_v1,
};
use crate::{
    privacy_engines::{
        anonymous_pgc::{
            AnonymousPgcError, AnonymousPgcParametersV1, AnonymousPgcPoolInvariantV1,
            TwistedElGamalCiphertextV1, TwistedElGamalPublicKeyV1,
            payment::{AnonymousPgcPaymentStatementV1, verify_payment_encoded},
        },
        bootle_lantern::{
            BoundPresentationEncodedErrorV1, BoundPresentationErrorV1, codec::ProofCodecErrorV1,
            proof::PresentationProofErrorV1, relation::RelationErrorV1,
            transcript::TranscriptErrorV1, verify_bound_presentation_encoded_v1,
        },
        fcmp_plus_plus::{
            FcmpNativeErrorV1, FcmpOutputTupleV1, FcmpProofInputPublicV1,
            FcmpRuntimeContextBindingV1, FcmpTreeRootV1, derive_fcmp_runtime_context_hash_v1,
            validate_fcmp_encrypted_output_v1, verify_fcmp_transaction_v1,
        },
        ivm_private_note::{
            IvmPrivateNoteWalletErrorV1, validate_ivm_private_encrypted_output_v1,
            verify_private_note_stark_v1,
        },
        jindo::{JindoErrorV1, jindo_crs_digest_v1, verify_batched_evaluation_v1},
        orchard::{
            OrchardActionPublicV1, OrchardBundlePublicV1, OrchardNativeErrorV1,
            verify_orchard_bundle_v1,
        },
        p256::{CompressedPointV1, TranscriptBindingV1},
        pq_masp::{
            stark::verify_pq_masp_stark_v1,
            wire::{
                PqMaspWireErrorV1, validate_pq_masp_note_encryption_key_digest_v1,
                verify_pq_masp_authorization_v1,
            },
        },
        proof_managed_note_stark::ProofManagedNoteStarkErrorV1,
        vega::{VegaMdlConsensusBindingV1, VegaMdlError, verify_mdl_figure9_v1},
        verange::{
            VeRangeBitLengthV1, VeRangeError, VeRangeParametersV1, VeRangeType1BatchStatementV1,
            verify_batch_encoded,
        },
        zk_ams::{
            VerifiedZkAmsBatchAdmissionV1, VerifiedZkAmsProvisionAccountV1, ZkAmsErrorV1,
            verify_zk_ams_batch_admission_v1, verify_zk_ams_provision_statement_v1,
            zk_ams_generator_digest_v1,
        },
        zk_x509::engine::{ZkX509EngineErrorV1, verify_zk_x509_credential_proof_v1},
    },
    privacy_profiles::{
        CompiledPrivacyProfileValidationErrorV1, validate_compiled_privacy_activation_v1,
    },
    privacy_state::{
        PrivacyFcmpAccumulatorStateV1, PrivacyOrchardPoolSnapshotV1, PrivacyOrchardPoolStateV1,
        PrivacyProofManagedAccumulatorStateV1, PrivacyProofManagedPoolSnapshotV1,
        PrivacyZkX509AuthoritativeStateV1, compute_privacy_pgc_account_state_root_v1,
        validate_privacy_zk_x509_statement_state_v1,
    },
};

/// Complete trusted PGC pool state selected before native verification.
///
/// The submit handler constructs this only after its bounded state loader has
/// validated the persisted invariant, head, retained history, account epochs,
/// provenance, and complete strict account order.
#[derive(Clone, Copy, Debug)]
pub(crate) struct PrivacyPgcVerificationStateV1<'a> {
    /// Exact protocol/pool namespace selected by the statement.
    pub(crate) namespace: PrivacyNamespaceV1,
    /// Immutable public supply established by bootstrap.
    pub(crate) total_supply: u32,
    /// Digest of the canonical bootstrap public input.
    pub(crate) bootstrap_digest: PrivacyPgcAccountBootstrapDigestV1,
    /// Digest of the exact canonical bootstrap proof admitted by core.
    pub(crate) bootstrap_proof_digest: PrivacyPgcBootstrapProofDigestV1,
    /// Current account-state root from the persisted head.
    pub(crate) current_root: PrivacyRootV1,
    /// Current account-state epoch from the persisted head.
    pub(crate) current_epoch: u64,
    /// Exact retained-history membership record for the current head.
    pub(crate) retained_current_root: Option<(u64, PrivacyRootV1)>,
    /// Complete account table in strict public-key order.
    pub(crate) accounts: &'a [PrivacyPgcAccountV1],
}

/// Trusted X.509 governance/root snapshot and replay status selected by core.
///
/// The replay bit is derived from the role-separated nullifier map before
/// native proof verification, so an already consumed certificate cannot force
/// another H20 proof verification.
#[derive(Clone, Copy, Debug)]
pub(crate) struct PrivacyZkX509VerificationStateV1<'a> {
    /// Fully joined active trust-anchor, policy, CRL, and root-head state.
    pub(crate) authoritative_state: &'a PrivacyZkX509AuthoritativeStateV1,
    /// Whether the exact policy-scoped certificate nullifier already exists.
    pub(crate) certificate_nullifier_consumed: bool,
}

/// Consensus context not supplied by the proof submitter.
#[derive(Clone, Copy, Debug)]
pub(crate) struct PrivacyVerificationContextV1<'a> {
    /// Exact locally stored active record selected by protocol id.
    pub(crate) activation: &'a PrivacyProtocolActivationRecordV1,
    /// Singleton chain-wide limits effective for this incoming block.
    pub(crate) consensus_limits: &'a PrivacyConsensusLimitsV1,
    /// Exact node-configured chain identity.
    pub(crate) chain_id: &'a ChainId,
    /// Hash of the committed genesis block.
    pub(crate) genesis_hash: [u8; 32],
    /// Height of the block executing this proof.
    pub(crate) current_height: u64,
    /// Next zero-based privacy action index in this transaction.
    pub(crate) expected_action_index: u32,
    /// Canonical current block timestamp in Unix milliseconds.
    ///
    /// VeRange does not use time, but credential profiles consume this same
    /// trusted field rather than accepting a prover-selected clock.
    pub(crate) block_timestamp_ms: u64,
    /// Complete trusted PGC state, required only by Anonymous-PGC payments.
    pub(crate) pgc_state: Option<PrivacyPgcVerificationStateV1<'a>>,
    /// Complete trusted Orchard pool state, required only by Orchard bundles.
    pub(crate) orchard_state: Option<&'a PrivacyOrchardPoolSnapshotV1>,
    /// Complete trusted FCMP++/IVM/PQ pool state.
    pub(crate) proof_managed_state: Option<&'a PrivacyProofManagedPoolSnapshotV1>,
    /// Complete trusted X.509 state and pre-proof replay lookup.
    pub(crate) zk_x509_state: Option<PrivacyZkX509VerificationStateV1<'a>>,
    /// Exact current governed Bootle/Lantern issuer policy.
    pub(crate) bootle_lantern_policy: Option<&'a BootleLanternIssuerPolicyV1>,
    /// Exact current governed Vega issuer-key/policy revision.
    pub(crate) vega_issuer_record: Option<&'a PrivacyVegaIssuerRecordV1>,
}

/// Complete successor account-table transition derived by the native verifier.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct VerifiedAnonymousPgcLedgerEffectV1 {
    namespace: PrivacyNamespaceV1,
    total_supply: u32,
    current_root: PrivacyRootV1,
    current_epoch: u64,
    next_root: PrivacyRootV1,
    next_epoch: u64,
    accounts: Vec<PrivacyPgcAccountV1>,
}

impl VerifiedAnonymousPgcLedgerEffectV1 {
    /// Exact pool namespace whose complete table must change.
    #[must_use]
    pub(crate) const fn namespace(&self) -> PrivacyNamespaceV1 {
        self.namespace
    }

    /// Immutable verified total supply.
    #[must_use]
    pub(crate) const fn total_supply(&self) -> u32 {
        self.total_supply
    }

    /// Persisted head root consumed by this transition.
    #[must_use]
    pub(crate) const fn current_root(&self) -> PrivacyRootV1 {
        self.current_root
    }

    /// Persisted head epoch consumed by this transition.
    #[must_use]
    pub(crate) const fn current_epoch(&self) -> u64 {
        self.current_epoch
    }

    /// Canonical successor root derived from every successor ciphertext.
    #[must_use]
    pub(crate) const fn next_root(&self) -> PrivacyRootV1 {
        self.next_root
    }

    /// Canonical successor epoch.
    #[must_use]
    pub(crate) const fn next_epoch(&self) -> u64 {
        self.next_epoch
    }

    /// Complete successor account table in unchanged strict key order.
    #[must_use]
    pub(crate) fn accounts(&self) -> &[PrivacyPgcAccountV1] {
        &self.accounts
    }
}

/// Exact transparent mutation authorized by the direct native ZK-ACE engine.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct VerifiedZkAceAuthorizationV1 {
    pub(crate) policy_id: PrivacyPolicyIdV1,
    pub(crate) policy_digest: PrivacyPolicyDigestV1,
    pub(crate) identity_commitment: PrivacyCommitmentV1,
    pub(crate) authorization_epoch: u64,
    pub(crate) source: AccountId,
    pub(crate) destination: AccountId,
    pub(crate) asset_definition_id: AssetDefinitionId,
    pub(crate) amount: u128,
    pub(crate) replay_nullifier: PrivacyNullifierV1,
}

/// Exact durable replay effect authorized by one native X.509 proof.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct VerifiedZkX509CertificateEffectV1 {
    /// Exact trust-anchor/policy namespace selected by trusted state.
    pub(crate) namespace: PrivacyNamespaceV1,
    /// Certificate-and-policy-derived nonzero replay nullifier.
    pub(crate) certificate_nullifier: PrivacyNullifierV1,
    /// Exact authoritative trust-anchor revision used by verification.
    pub(crate) trust_anchor_record_digest:
        iroha_data_model::privacy::PrivacyZkX509TrustAnchorRecordDigestV1,
    /// Exact authoritative trust-anchor revision epoch.
    pub(crate) trust_anchor_record_epoch: u64,
    /// Exact authoritative certificate-policy revision used by verification.
    pub(crate) certificate_policy_record_digest:
        iroha_data_model::privacy::PrivacyZkX509CertificatePolicyRecordDigestV1,
    /// Exact authoritative certificate-policy revision epoch.
    pub(crate) certificate_policy_record_epoch: u64,
    /// Exact authoritative signed-CRL revision used by verification.
    pub(crate) crl_record_digest: iroha_data_model::privacy::PrivacyZkX509CrlRecordDigestV1,
    /// Exact authoritative signed-CRL revision epoch.
    pub(crate) crl_record_epoch: u64,
}

/// Complete Orchard state transition and public bridge authorized by one proof.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct VerifiedOrchardLedgerEffectV1 {
    namespace: PrivacyNamespaceV1,
    bootstrap_digest: iroha_data_model::privacy::PrivacyOrchardPoolBootstrapDigestV1,
    asset_definition_id: AssetDefinitionId,
    reserve_account: AccountId,
    anchor: PrivacyRootV1,
    anchor_epoch: u64,
    current_root: PrivacyRootV1,
    current_epoch: u64,
    successor_state: PrivacyOrchardPoolStateV1,
    nullifiers: Vec<[u8; 32]>,
    value_balance: PrivacyValueBalanceV1,
    expiry_height: u64,
}

impl VerifiedOrchardLedgerEffectV1 {
    #[must_use]
    pub(crate) const fn namespace(&self) -> PrivacyNamespaceV1 {
        self.namespace
    }

    #[must_use]
    pub(crate) const fn bootstrap_digest(
        &self,
    ) -> iroha_data_model::privacy::PrivacyOrchardPoolBootstrapDigestV1 {
        self.bootstrap_digest
    }

    #[must_use]
    pub(crate) const fn asset_definition_id(&self) -> &AssetDefinitionId {
        &self.asset_definition_id
    }

    #[must_use]
    pub(crate) const fn reserve_account(&self) -> &AccountId {
        &self.reserve_account
    }

    #[must_use]
    pub(crate) const fn anchor(&self) -> PrivacyRootV1 {
        self.anchor
    }

    #[must_use]
    pub(crate) const fn anchor_epoch(&self) -> u64 {
        self.anchor_epoch
    }

    #[must_use]
    pub(crate) const fn current_root(&self) -> PrivacyRootV1 {
        self.current_root
    }

    #[must_use]
    pub(crate) const fn current_epoch(&self) -> u64 {
        self.current_epoch
    }

    #[must_use]
    pub(crate) const fn successor_state(&self) -> &PrivacyOrchardPoolStateV1 {
        &self.successor_state
    }

    #[must_use]
    pub(crate) fn nullifiers(&self) -> &[[u8; 32]] {
        &self.nullifiers
    }

    #[must_use]
    pub(crate) const fn value_balance(&self) -> PrivacyValueBalanceV1 {
        self.value_balance
    }

    #[must_use]
    pub(crate) const fn expiry_height(&self) -> u64 {
        self.expiry_height
    }
}

/// Complete proof-managed pool mutation authorized by a native verifier.
///
/// The closed transition enum carries exactly one protocol-native successor,
/// so an FCMP++ curve frontier cannot be confused with an IVM/PQ note
/// frontier and the handler never reconstructs effects from caller-controlled
/// roots.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum VerifiedProofManagedPoolTransitionV1 {
    /// FCMP++ key images, complete output tuples, and curve-tree successor.
    Fcmp {
        key_images: Vec<PrivacyFcmpKeyImageV1>,
        outputs: Vec<PrivacyFcmpOutputTupleV1>,
        successor_state: PrivacyFcmpAccumulatorStateV1,
    },
    /// Private-IVM nullifiers, note commitments, and SHA-256 successor.
    IvmPrivateNote {
        nullifiers: Vec<PrivacyNullifierV1>,
        output_commitments: Vec<PrivacyCommitmentV1>,
        successor_state: PrivacyProofManagedAccumulatorStateV1,
    },
    /// PQ-MASP nullifiers, note commitments, and SHA-256 successor.
    PqMasp {
        nullifiers: Vec<PrivacyNullifierV1>,
        output_commitments: Vec<PrivacyCommitmentV1>,
        successor_state: PrivacyProofManagedAccumulatorStateV1,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct VerifiedProofManagedPoolLedgerEffectV1 {
    namespace: PrivacyNamespaceV1,
    bootstrap_digest: iroha_data_model::privacy::PrivacyProofManagedPoolBootstrapDigestV1,
    asset_definition_id: AssetDefinitionId,
    current_root: PrivacyRootV1,
    current_epoch: u64,
    next_root: PrivacyRootV1,
    next_epoch: u64,
    transition: VerifiedProofManagedPoolTransitionV1,
    value_balance: Option<PrivacyValueBalanceV1>,
}

#[cfg(test)]
pub(crate) struct VerifiedProofManagedPoolLedgerEffectTestPartsV1 {
    pub(crate) namespace: PrivacyNamespaceV1,
    pub(crate) bootstrap_digest:
        iroha_data_model::privacy::PrivacyProofManagedPoolBootstrapDigestV1,
    pub(crate) asset_definition_id: AssetDefinitionId,
    pub(crate) current_root: PrivacyRootV1,
    pub(crate) current_epoch: u64,
    pub(crate) next_root: PrivacyRootV1,
    pub(crate) next_epoch: u64,
    pub(crate) transition: VerifiedProofManagedPoolTransitionV1,
    pub(crate) value_balance: Option<PrivacyValueBalanceV1>,
}

impl VerifiedProofManagedPoolLedgerEffectV1 {
    #[cfg(test)]
    pub(crate) fn from_test_parts(parts: VerifiedProofManagedPoolLedgerEffectTestPartsV1) -> Self {
        let VerifiedProofManagedPoolLedgerEffectTestPartsV1 {
            namespace,
            bootstrap_digest,
            asset_definition_id,
            current_root,
            current_epoch,
            next_root,
            next_epoch,
            transition,
            value_balance,
        } = parts;
        Self {
            namespace,
            bootstrap_digest,
            asset_definition_id,
            current_root,
            current_epoch,
            next_root,
            next_epoch,
            transition,
            value_balance,
        }
    }

    #[must_use]
    pub(crate) const fn namespace(&self) -> PrivacyNamespaceV1 {
        self.namespace
    }

    #[must_use]
    pub(crate) const fn bootstrap_digest(
        &self,
    ) -> iroha_data_model::privacy::PrivacyProofManagedPoolBootstrapDigestV1 {
        self.bootstrap_digest
    }

    #[must_use]
    pub(crate) const fn asset_definition_id(&self) -> &AssetDefinitionId {
        &self.asset_definition_id
    }

    #[must_use]
    pub(crate) const fn current_root(&self) -> PrivacyRootV1 {
        self.current_root
    }

    #[must_use]
    pub(crate) const fn current_epoch(&self) -> u64 {
        self.current_epoch
    }

    #[must_use]
    pub(crate) const fn next_root(&self) -> PrivacyRootV1 {
        self.next_root
    }

    #[must_use]
    pub(crate) const fn next_epoch(&self) -> u64 {
        self.next_epoch
    }

    #[must_use]
    pub(crate) const fn transition(&self) -> &VerifiedProofManagedPoolTransitionV1 {
        &self.transition
    }

    #[must_use]
    pub(crate) const fn value_balance(&self) -> Option<PrivacyValueBalanceV1> {
        self.value_balance
    }
}

/// Ledger mutation class produced only after successful native verification.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum VerifiedPrivacyLedgerEffectsV1 {
    /// Reusable proof component with no replay marker, output, or root update.
    None,
    /// Complete Anonymous-PGC encrypted account-table transition.
    AnonymousPgcPayment(VerifiedAnonymousPgcLedgerEffectV1),
    /// Atomic Orchard nullifier, compact-frontier, root, and public bridge transition.
    OrchardActions(VerifiedOrchardLedgerEffectV1),
    /// Atomic FCMP++/private-IVM/PQ-MASP nullifier, commitment, and root transition.
    ProofManagedPool(VerifiedProofManagedPoolLedgerEffectV1),
    /// Atomic ZK-AMS PHC/seed admission and AccountRegistry successor.
    ZkAmsBatchAdmission(VerifiedZkAmsBatchAdmissionV1),
    /// Atomic ZK-AMS provisioning key image and fresh account creation.
    ZkAmsProvisionAccount(VerifiedZkAmsProvisionAccountV1),
    /// Atomic policy-scoped replay insertion and transparent asset transfer.
    ZkAceAuthorization(VerifiedZkAceAuthorizationV1),
    /// Atomic policy-scoped certificate-nullifier insertion.
    ZkX509Certificate(VerifiedZkX509CertificateEffectV1),
}

/// Fully verified, statement-derived effects ready for atomic admission.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct VerifiedPrivacyEffectsV1 {
    protocol_id: PrivacyProtocolIdV1,
    statement_digest: PrivacyStatementDigestV1,
    action_index: u32,
    encoded_action_bytes: u64,
    ledger: VerifiedPrivacyLedgerEffectsV1,
}

impl VerifiedPrivacyEffectsV1 {
    /// Return the cryptographically verified protocol.
    #[must_use]
    pub(crate) const fn protocol_id(&self) -> PrivacyProtocolIdV1 {
        self.protocol_id
    }

    /// Return the digest of the exact verified typed statement.
    #[must_use]
    pub(crate) const fn statement_digest(&self) -> PrivacyStatementDigestV1 {
        self.statement_digest
    }

    /// Return the verified transaction-local privacy action index.
    #[must_use]
    pub(crate) const fn action_index(&self) -> u32 {
        self.action_index
    }

    /// Return the canonical envelope byte charge.
    #[must_use]
    pub(crate) const fn encoded_action_bytes(&self) -> u64 {
        self.encoded_action_bytes
    }

    /// Return the exact verified ledger mutation class.
    #[cfg(test)]
    #[must_use]
    pub(crate) const fn ledger(&self) -> &VerifiedPrivacyLedgerEffectsV1 {
        &self.ledger
    }

    /// Consume this verified action and return its opaque ledger transition.
    #[must_use]
    pub(crate) fn into_ledger(self) -> VerifiedPrivacyLedgerEffectsV1 {
        self.ledger
    }
}

/// Verify one envelope and derive its exact atomic effects.
///
/// # Errors
///
/// Rejects a missing/altered compiled profile, malformed or inactive
/// activation, envelope inconsistency, wrong execution context, unsupported
/// engine, non-canonical native wire value, or failed proof equation.
///
/// Failure precedence is consensus-critical: compiled activation is checked
/// first, governed and intrinsic envelope validity second, trusted execution
/// context third, canonical byte charging fourth, and the selected native
/// verifier last.
pub(crate) fn verify_privacy_envelope_v1(
    envelope: &PrivacyProofEnvelopeV1,
    context: PrivacyVerificationContextV1<'_>,
) -> Result<VerifiedPrivacyEffectsV1, PrivacyVerificationErrorV1> {
    validate_compiled_privacy_activation_v1(context.activation).map_err(|source| {
        PrivacyVerificationErrorV1::CompiledActivation(Box::new(
            PrivacyCompiledActivationFailureV1 { source },
        ))
    })?;
    verify_privacy_envelope_after_compiled_activation_v1(envelope, context)
}

/// Verify an X.509 release candidate through the production envelope path
/// before governance availability is enabled.
///
/// This entry point exists only in release-evidence builds. It derives the
/// pinned candidate profile internally, applies the same exact activation
/// binding comparison as consensus admission, and then joins the common
/// verifier below. It cannot expose a compiled profile to governance.
#[cfg(feature = "privacy-release-evidence")]
pub(crate) fn verify_zk_x509_release_candidate_envelope_v1(
    envelope: &PrivacyProofEnvelopeV1,
    context: PrivacyVerificationContextV1<'_>,
) -> Result<VerifiedPrivacyEffectsV1, PrivacyVerificationErrorV1> {
    let candidate = zk_x509_release_candidate_profile_material_v1().map_err(|source| {
        PrivacyVerificationErrorV1::CompiledActivation(Box::new(
            PrivacyCompiledActivationFailureV1 {
                source: CompiledPrivacyProfileValidationErrorV1::Profile(source),
            },
        ))
    })?;
    validate_compiled_privacy_activation_against_profile_v1(context.activation, &candidate)
        .map_err(|source| {
            PrivacyVerificationErrorV1::CompiledActivation(Box::new(
                PrivacyCompiledActivationFailureV1 { source },
            ))
        })?;
    verify_privacy_envelope_after_compiled_activation_v1(envelope, context)
}

fn verify_privacy_envelope_after_compiled_activation_v1(
    envelope: &PrivacyProofEnvelopeV1,
    context: PrivacyVerificationContextV1<'_>,
) -> Result<VerifiedPrivacyEffectsV1, PrivacyVerificationErrorV1> {
    envelope
        .validate_against_activation(
            context.activation,
            context.consensus_limits,
            context.current_height,
        )
        .map_err(|source| {
            PrivacyVerificationErrorV1::Envelope(Box::new(PrivacyEnvelopeFailureV1 { source }))
        })?;

    if context.genesis_hash == [0; 32] {
        return Err(PrivacyVerificationErrorV1::Context(Box::new(
            PrivacyVerificationContextFailureV1::new(
                PrivacyVerificationContextFailureCodeV1::ZeroGenesisHash,
                "non-zero committed genesis hash",
                "all-zero digest",
            ),
        )));
    }

    let statement_context = envelope.statement.context();
    if statement_context.chain_id != *context.chain_id {
        return Err(PrivacyVerificationErrorV1::Context(Box::new(
            PrivacyVerificationContextFailureV1::new(
                PrivacyVerificationContextFailureCodeV1::ChainIdMismatch,
                context.chain_id.as_str(),
                statement_context.chain_id.as_str(),
            ),
        )));
    }
    if statement_context.action_index != context.expected_action_index {
        return Err(PrivacyVerificationErrorV1::Context(Box::new(
            PrivacyVerificationContextFailureV1::new(
                PrivacyVerificationContextFailureCodeV1::ActionIndexMismatch,
                context.expected_action_index.to_string(),
                statement_context.action_index.to_string(),
            ),
        )));
    }

    // Canonical encoding is repeated here deliberately: the validated exact
    // bytes become the rollback-safe budget charge returned with the effects.
    let encoded_action_bytes = norito::to_bytes(envelope)
        .ok()
        .and_then(|bytes| u64::try_from(bytes.len()).ok())
        .ok_or_else(|| {
            PrivacyVerificationErrorV1::CanonicalEncoding(Box::new(
                PrivacyCanonicalEncodingFailureV1,
            ))
        })?;

    // Envelope admission above established an exact protocol match between
    // the envelope, statement, and proof (including the ZK-AMS action tag).
    // Route only on the closed statement enum so adding a protocol cannot
    // compile until this dispatcher has an explicit native-verifier arm.
    let proof = envelope.proof.bytes();
    let ledger = match &envelope.statement {
        #[cfg(feature = "zk-stark")]
        PrivacyStatementV1::ZkAcePqAuthorizationV0(statement) => {
            let public_inputs =
                ZkAcePrivacyPublicInputsV1::new(statement.clone(), context.genesis_hash);
            verify_zk_ace_privacy_v1(
                &public_inputs,
                proof.as_bytes(),
                context.consensus_limits.max_proof_bytes_per_action,
            )
            .map_err(|source| {
                PrivacyVerificationErrorV1::NativeZkAce(Box::new(
                    PrivacyZkAceVerificationFailureV1 { source },
                ))
            })?;
            VerifiedPrivacyLedgerEffectsV1::ZkAceAuthorization(VerifiedZkAceAuthorizationV1 {
                policy_id: statement.policy_id,
                policy_digest: statement.policy_digest,
                identity_commitment: statement.identity_commitment,
                authorization_epoch: statement.authorization_epoch,
                source: statement.source.clone(),
                destination: statement.destination.clone(),
                asset_definition_id: statement.asset_definition_id.clone(),
                amount: statement.amount,
                replay_nullifier: statement.replay_nullifier,
            })
        }
        #[cfg(not(feature = "zk-stark"))]
        PrivacyStatementV1::ZkAcePqAuthorizationV0(_) => {
            return Err(PrivacyVerificationErrorV1::EngineUnavailable(Box::new(
                PrivacyEngineUnavailableFailureV1 {
                    protocol_id: envelope.protocol_id,
                },
            )));
        }
        PrivacyStatementV1::AnonymousPgcKOutOfNV1(statement) => {
            verify_anonymous_pgc_payment_v1(statement, proof, envelope, &context)?
        }
        PrivacyStatementV1::VeRangeTransparentRangeV1(statement) => {
            let profile = match statement.bit_length {
                PrivacyVeRangeBitLengthV1::Bits32 => VeRangeBitLengthV1::Bits32,
                PrivacyVeRangeBitLengthV1::Bits64 => VeRangeBitLengthV1::Bits64,
            };
            let parameters = VeRangeParametersV1::for_profile(profile).map_err(|source| {
                PrivacyVerificationErrorV1::NativeVeRange(Box::new(
                    PrivacyVeRangeVerificationFailureV1 { source },
                ))
            })?;
            let commitments = statement
                .value_commitments
                .iter()
                .map(|point| CompressedPointV1::from_slice(point.as_bytes()))
                .collect::<Result<Vec<_>, _>>()
                .map_err(|source| {
                    PrivacyVerificationErrorV1::NativeVeRange(Box::new(
                        PrivacyVeRangeVerificationFailureV1 {
                            source: source.into(),
                        },
                    ))
                })?;
            let transcript = TranscriptBindingV1 {
                chain_id: context.chain_id.as_str().as_bytes(),
                genesis_hash: context.genesis_hash,
                action_index: context.expected_action_index,
                statement_digest: *envelope.statement_digest.as_bytes(),
                parameter_id: *envelope.parameter_id.as_bytes(),
                parameter_digest: *envelope.parameter_digest.as_bytes(),
                verifier_digest: *envelope.verifier_digest.as_bytes(),
                statement_schema_digest: *envelope.statement_schema_digest.as_bytes(),
                engine_manifest_digest: *envelope.engine_manifest_digest.as_bytes(),
                generator_digest: parameters.generator_digest(),
            };
            let native_statement =
                VeRangeType1BatchStatementV1::new(profile, commitments, transcript).map_err(
                    |source| {
                        PrivacyVerificationErrorV1::NativeVeRange(Box::new(
                            PrivacyVeRangeVerificationFailureV1 { source },
                        ))
                    },
                )?;
            verify_batch_encoded(&native_statement, proof.as_bytes()).map_err(|source| {
                PrivacyVerificationErrorV1::NativeVeRange(Box::new(
                    PrivacyVeRangeVerificationFailureV1 { source },
                ))
            })?;
            VerifiedPrivacyLedgerEffectsV1::None
        }
        PrivacyStatementV1::IrohaZkAmsV1(statement) => {
            verify_zk_ams_v1(statement, proof, envelope, &context)?
        }
        PrivacyStatementV1::VegaExistingCredentialZkV0(statement) => {
            verify_vega_existing_credential_v1(statement, proof, &context)?
        }
        PrivacyStatementV1::IrohaZkX509StarkP256V0(statement) => {
            verify_zk_x509_certificate_v1(statement, proof, &context)?
        }
        PrivacyStatementV1::IrohaJindoPolynomialCommitmentV0(statement) => {
            verify_jindo_batched_evaluation_v1(statement, proof, envelope, &context)?
        }
        PrivacyStatementV1::IrohaBootleLanternAnoncredV1(statement) => {
            verify_bootle_lantern_presentation_v1(statement, proof, &context)?
        }
        PrivacyStatementV1::OrchardHalo2ActionsV1(statement) => {
            verify_orchard_actions_v1(statement, proof, envelope, &context)?
        }
        PrivacyStatementV1::MoneroFcmpPlusPlusV1(statement) => {
            verify_fcmp_plus_plus_action_v1(statement, proof, envelope, &context)?
        }
        PrivacyStatementV1::IrohaIvmPrivateNoteStarkV1(statement) => {
            verify_ivm_private_note_action_v1(statement, proof, envelope, &context)?
        }
        PrivacyStatementV1::PqMaspStarkV0(statement) => {
            verify_pq_masp_action_v1(statement, proof, envelope, &context)?
        }
    };

    let _trusted_block_timestamp_ms = context.block_timestamp_ms;
    Ok(VerifiedPrivacyEffectsV1 {
        protocol_id: envelope.protocol_id,
        statement_digest: envelope.statement_digest,
        action_index: context.expected_action_index,
        encoded_action_bytes,
        ledger,
    })
}

fn verify_zk_x509_certificate_v1(
    statement: &iroha_data_model::privacy::IrohaZkX509StarkP256StatementV1,
    proof: &PrivacyProofBytesV1,
    context: &PrivacyVerificationContextV1<'_>,
) -> Result<VerifiedPrivacyLedgerEffectsV1, PrivacyVerificationErrorV1> {
    let verification_state = context
        .zk_x509_state
        .ok_or_else(|| zk_x509_state_error(PrivacyZkX509StateFailureCodeV1::MissingTrustedState))?;
    validate_privacy_zk_x509_statement_state_v1(
        statement,
        verification_state.authoritative_state,
        context.block_timestamp_ms,
        context.consensus_limits,
    )
    .map_err(|_| {
        zk_x509_state_error(PrivacyZkX509StateFailureCodeV1::AuthoritativeStateMismatch)
    })?;
    if verification_state.certificate_nullifier_consumed {
        return Err(zk_x509_state_error(
            PrivacyZkX509StateFailureCodeV1::DuplicateCertificateNullifier,
        ));
    }

    verify_zk_x509_credential_proof_v1(
        statement,
        verification_state.authoritative_state,
        context.genesis_hash,
        proof.as_bytes(),
    )
    .map_err(|source| {
        PrivacyVerificationErrorV1::NativeZkX509(Box::new(PrivacyZkX509VerificationFailureV1 {
            source,
        }))
    })?;

    let authoritative_state = verification_state.authoritative_state;
    let trust_anchor = authoritative_state.trust_anchor();
    let certificate_policy = authoritative_state.certificate_policy();
    let crl = authoritative_state.crl_record();
    Ok(VerifiedPrivacyLedgerEffectsV1::ZkX509Certificate(
        VerifiedZkX509CertificateEffectV1 {
            namespace: authoritative_state.namespace(),
            certificate_nullifier: statement.certificate_nullifier,
            trust_anchor_record_digest: trust_anchor.record_digest,
            trust_anchor_record_epoch: trust_anchor.record_epoch,
            certificate_policy_record_digest: certificate_policy.record_digest,
            certificate_policy_record_epoch: certificate_policy.record_epoch,
            crl_record_digest: crl.record_digest,
            crl_record_epoch: crl.record_epoch,
        },
    ))
}

fn zk_x509_state_error(code: PrivacyZkX509StateFailureCodeV1) -> PrivacyVerificationErrorV1 {
    PrivacyVerificationErrorV1::ZkX509State(Box::new(PrivacyZkX509StateFailureV1 { code }))
}

fn verify_bootle_lantern_presentation_v1(
    statement: &IrohaBootleLanternAnoncredStatementV1,
    proof: &PrivacyProofBytesV1,
    context: &PrivacyVerificationContextV1<'_>,
) -> Result<VerifiedPrivacyLedgerEffectsV1, PrivacyVerificationErrorV1> {
    let policy = context.bootle_lantern_policy.ok_or_else(|| {
        PrivacyVerificationErrorV1::BootleLanternState(Box::new(
            PrivacyBootleLanternStateFailureV1 {
                code: PrivacyBootleLanternStateFailureCodeV1::MissingTrustedPolicy,
            },
        ))
    })?;
    policy.validate().map_err(|_| {
        PrivacyVerificationErrorV1::BootleLanternState(Box::new(
            PrivacyBootleLanternStateFailureV1 {
                code: PrivacyBootleLanternStateFailureCodeV1::InvalidTrustedPolicy,
            },
        ))
    })?;
    if policy.lifecycle != BootleLanternIssuerPolicyLifecycleV1::Active {
        return Err(PrivacyVerificationErrorV1::BootleLanternState(Box::new(
            PrivacyBootleLanternStateFailureV1 {
                code: PrivacyBootleLanternStateFailureCodeV1::PolicyRevoked,
            },
        )));
    }

    verify_bound_presentation_encoded_v1(
        statement,
        policy,
        context.genesis_hash,
        proof.as_bytes(),
        context.consensus_limits.max_proof_bytes_per_action,
    )
    .map_err(|source| match source {
        BoundPresentationEncodedErrorV1::Codec(source) => {
            PrivacyBootleLanternNativeFailureSourceV1::Codec(source)
        }
        BoundPresentationEncodedErrorV1::Presentation(
            BoundPresentationErrorV1::EngineUnavailable,
        ) => PrivacyBootleLanternNativeFailureSourceV1::EngineUnavailable,
        BoundPresentationEncodedErrorV1::Presentation(
            BoundPresentationErrorV1::StatementDigest,
        ) => PrivacyBootleLanternNativeFailureSourceV1::StatementDigest,
        BoundPresentationEncodedErrorV1::Presentation(BoundPresentationErrorV1::Relation(
            source,
        )) => PrivacyBootleLanternNativeFailureSourceV1::Relation(source),
        BoundPresentationEncodedErrorV1::Presentation(BoundPresentationErrorV1::Transcript(
            source,
        )) => PrivacyBootleLanternNativeFailureSourceV1::Transcript(source),
        BoundPresentationEncodedErrorV1::Presentation(BoundPresentationErrorV1::Proof(source)) => {
            PrivacyBootleLanternNativeFailureSourceV1::Proof(source)
        }
    })
    .map_err(native_bootle_lantern_error)?;
    Ok(VerifiedPrivacyLedgerEffectsV1::None)
}

fn native_bootle_lantern_error(
    source: PrivacyBootleLanternNativeFailureSourceV1,
) -> PrivacyVerificationErrorV1 {
    PrivacyVerificationErrorV1::NativeBootleLantern(Box::new(
        PrivacyBootleLanternVerificationFailureV1 { source },
    ))
}

fn orchard_state_error(code: PrivacyOrchardStateFailureCodeV1) -> PrivacyVerificationErrorV1 {
    PrivacyVerificationErrorV1::OrchardState(Box::new(PrivacyOrchardStateFailureV1 { code }))
}

fn fcmp_state_error(code: PrivacyFcmpStateFailureCodeV1) -> PrivacyVerificationErrorV1 {
    PrivacyVerificationErrorV1::FcmpState(Box::new(PrivacyFcmpStateFailureV1 { code }))
}

fn native_fcmp_error(source: FcmpNativeErrorV1) -> PrivacyVerificationErrorV1 {
    PrivacyVerificationErrorV1::NativeFcmp(Box::new(PrivacyFcmpVerificationFailureV1 { source }))
}

fn ivm_private_note_state_error(
    code: PrivacyIvmPrivateNoteStateFailureCodeV1,
) -> PrivacyVerificationErrorV1 {
    PrivacyVerificationErrorV1::IvmPrivateNoteState(Box::new(PrivacyIvmPrivateNoteStateFailureV1 {
        code,
    }))
}

fn native_ivm_private_note_error(
    source: PrivacyIvmPrivateNoteNativeFailureSourceV1,
) -> PrivacyVerificationErrorV1 {
    PrivacyVerificationErrorV1::NativeIvmPrivateNote(Box::new(
        PrivacyIvmPrivateNoteVerificationFailureV1 { source },
    ))
}

fn pq_masp_state_error(code: PrivacyPqMaspStateFailureCodeV1) -> PrivacyVerificationErrorV1 {
    PrivacyVerificationErrorV1::PqMaspState(Box::new(PrivacyPqMaspStateFailureV1 { code }))
}

fn native_pq_masp_error(source: PrivacyPqMaspNativeFailureSourceV1) -> PrivacyVerificationErrorV1 {
    PrivacyVerificationErrorV1::NativePqMasp(Box::new(PrivacyPqMaspVerificationFailureV1 {
        source,
    }))
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct PreparedIvmPrivateNoteTransitionV1 {
    namespace: PrivacyNamespaceV1,
    bootstrap_digest: iroha_data_model::privacy::PrivacyProofManagedPoolBootstrapDigestV1,
    asset_definition_id: AssetDefinitionId,
    current_root: PrivacyRootV1,
    current_epoch: u64,
    successor_state: PrivacyProofManagedAccumulatorStateV1,
}

fn prepare_ivm_private_note_transition_v1(
    statement: &IrohaIvmPrivateNoteStarkStatementV1,
    expected_namespace: PrivacyNamespaceV1,
    snapshot: Option<&PrivacyProofManagedPoolSnapshotV1>,
) -> Result<PreparedIvmPrivateNoteTransitionV1, PrivacyVerificationErrorV1> {
    let snapshot = snapshot.ok_or_else(|| {
        ivm_private_note_state_error(PrivacyIvmPrivateNoteStateFailureCodeV1::MissingTrustedState)
    })?;
    if snapshot.namespace() != expected_namespace {
        return Err(ivm_private_note_state_error(
            PrivacyIvmPrivateNoteStateFailureCodeV1::NamespaceMismatch,
        ));
    }
    if snapshot.bootstrap().protocol_id() != PrivacyProtocolIdV1::IrohaIvmPrivateNoteStarkV1
        || snapshot.root_role() != PrivacyRootRoleV1::ProgramState
    {
        return Err(ivm_private_note_state_error(
            PrivacyIvmPrivateNoteStateFailureCodeV1::ProtocolOrRoleMismatch,
        ));
    }
    if snapshot.bootstrap().asset_definition_id() != &statement.asset_definition_id {
        return Err(ivm_private_note_state_error(
            PrivacyIvmPrivateNoteStateFailureCodeV1::AssetMismatch,
        ));
    }
    if snapshot.bootstrap().program_id() != Some(statement.program_id) {
        return Err(ivm_private_note_state_error(
            PrivacyIvmPrivateNoteStateFailureCodeV1::ProgramMismatch,
        ));
    }
    let accumulator = snapshot.accumulator_state().ok_or_else(|| {
        ivm_private_note_state_error(PrivacyIvmPrivateNoteStateFailureCodeV1::MissingNoteFrontier)
    })?;
    if accumulator.namespace() != snapshot.namespace()
        || accumulator.epoch() != snapshot.current_epoch()
        || accumulator.root() != snapshot.current_root()
        || accumulator.tree_size() != snapshot.output_count()
    {
        return Err(ivm_private_note_state_error(
            PrivacyIvmPrivateNoteStateFailureCodeV1::FrontierMismatch,
        ));
    }
    if snapshot.retained_current_root().is_none() {
        return Err(ivm_private_note_state_error(
            PrivacyIvmPrivateNoteStateFailureCodeV1::CurrentRootNotRetained,
        ));
    }

    // Membership may use any exactly retained append-only note root. Mutation
    // always starts from the current trusted compact frontier above.
    if !snapshot.contains_retained_root(statement.root_epoch, statement.state_root) {
        return Err(ivm_private_note_state_error(
            PrivacyIvmPrivateNoteStateFailureCodeV1::AnchorNotRetained,
        ));
    }
    if statement.encrypted_outputs.len() != statement.output_commitments.len() {
        return Err(native_ivm_private_note_error(
            PrivacyIvmPrivateNoteNativeFailureSourceV1::Ciphertext(
                IvmPrivateNoteWalletErrorV1::Binding,
            ),
        ));
    }
    for (commitment, encrypted) in statement
        .output_commitments
        .iter()
        .copied()
        .zip(&statement.encrypted_outputs)
    {
        validate_ivm_private_encrypted_output_v1(
            statement.pool_id,
            statement.program_id,
            commitment,
            encrypted,
        )
        .map_err(PrivacyIvmPrivateNoteNativeFailureSourceV1::Ciphertext)
        .map_err(native_ivm_private_note_error)?;
    }
    let successor_state = snapshot
        .derive_note_successor(&statement.output_commitments)
        .map_err(|_| {
            ivm_private_note_state_error(
                PrivacyIvmPrivateNoteStateFailureCodeV1::SuccessorDerivation,
            )
        })?;
    Ok(PreparedIvmPrivateNoteTransitionV1 {
        namespace: snapshot.namespace(),
        bootstrap_digest: snapshot.bootstrap_digest(),
        asset_definition_id: statement.asset_definition_id.clone(),
        current_root: snapshot.current_root(),
        current_epoch: snapshot.current_epoch(),
        successor_state,
    })
}

fn verify_ivm_private_note_action_v1(
    statement: &IrohaIvmPrivateNoteStarkStatementV1,
    proof: &PrivacyProofBytesV1,
    envelope: &PrivacyProofEnvelopeV1,
    context: &PrivacyVerificationContextV1<'_>,
) -> Result<VerifiedPrivacyLedgerEffectsV1, PrivacyVerificationErrorV1> {
    let prepared = prepare_ivm_private_note_transition_v1(
        statement,
        PrivacyNamespaceV1::from_statement(&envelope.statement),
        context.proof_managed_state,
    )?;
    let consensus_binding = PrivacyNativeConsensusBindingV1::new(
        &statement.context,
        context.genesis_hash,
        context.consensus_limits,
    )
    .map_err(PrivacyIvmPrivateNoteNativeFailureSourceV1::ConsensusBinding)
    .map_err(native_ivm_private_note_error)?;
    verify_private_note_stark_v1(
        statement,
        &consensus_binding,
        context.consensus_limits,
        proof.as_bytes(),
    )
    .map_err(PrivacyIvmPrivateNoteNativeFailureSourceV1::Proof)
    .map_err(native_ivm_private_note_error)?;
    Ok(VerifiedPrivacyLedgerEffectsV1::ProofManagedPool(
        VerifiedProofManagedPoolLedgerEffectV1 {
            namespace: prepared.namespace,
            bootstrap_digest: prepared.bootstrap_digest,
            asset_definition_id: prepared.asset_definition_id,
            current_root: prepared.current_root,
            current_epoch: prepared.current_epoch,
            next_root: prepared.successor_state.root(),
            next_epoch: prepared.successor_state.epoch(),
            transition: VerifiedProofManagedPoolTransitionV1::IvmPrivateNote {
                nullifiers: statement.nullifiers.clone(),
                output_commitments: statement.output_commitments.clone(),
                successor_state: prepared.successor_state,
            },
            value_balance: Some(statement.value_balance),
        },
    ))
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct PreparedPqMaspTransitionV1 {
    namespace: PrivacyNamespaceV1,
    bootstrap_digest: iroha_data_model::privacy::PrivacyProofManagedPoolBootstrapDigestV1,
    asset_definition_id: AssetDefinitionId,
    current_root: PrivacyRootV1,
    current_epoch: u64,
    successor_state: PrivacyProofManagedAccumulatorStateV1,
}

fn prepare_pq_masp_transition_v1(
    statement: &PqMaspStarkStatementV1,
    expected_namespace: PrivacyNamespaceV1,
    snapshot: Option<&PrivacyProofManagedPoolSnapshotV1>,
) -> Result<PreparedPqMaspTransitionV1, PrivacyVerificationErrorV1> {
    let snapshot = snapshot
        .ok_or_else(|| pq_masp_state_error(PrivacyPqMaspStateFailureCodeV1::MissingTrustedState))?;
    if snapshot.namespace() != expected_namespace {
        return Err(pq_masp_state_error(
            PrivacyPqMaspStateFailureCodeV1::NamespaceMismatch,
        ));
    }
    if snapshot.bootstrap().protocol_id() != PrivacyProtocolIdV1::PqMaspStarkV0
        || snapshot.root_role() != PrivacyRootRoleV1::NoteCommitmentAnchor
    {
        return Err(pq_masp_state_error(
            PrivacyPqMaspStateFailureCodeV1::ProtocolOrRoleMismatch,
        ));
    }
    if snapshot.bootstrap().asset_definition_id() != &statement.asset_definition_id {
        return Err(pq_masp_state_error(
            PrivacyPqMaspStateFailureCodeV1::AssetMismatch,
        ));
    }
    let accumulator = snapshot
        .accumulator_state()
        .ok_or_else(|| pq_masp_state_error(PrivacyPqMaspStateFailureCodeV1::MissingNoteFrontier))?;
    if accumulator.namespace() != snapshot.namespace()
        || accumulator.epoch() != snapshot.current_epoch()
        || accumulator.root() != snapshot.current_root()
        || accumulator.tree_size() != snapshot.output_count()
    {
        return Err(pq_masp_state_error(
            PrivacyPqMaspStateFailureCodeV1::FrontierMismatch,
        ));
    }
    if snapshot.retained_current_root().is_none() {
        return Err(pq_masp_state_error(
            PrivacyPqMaspStateFailureCodeV1::CurrentRootNotRetained,
        ));
    }

    // Membership is valid under any exactly retained append-only root. The
    // successor is nevertheless derived only from the trusted current
    // frontier above, never from a prover-selected anchor.
    if !snapshot.contains_retained_root(statement.anchor_epoch, statement.anchor) {
        return Err(pq_masp_state_error(
            PrivacyPqMaspStateFailureCodeV1::AnchorNotRetained,
        ));
    }
    if statement.encrypted_outputs.len() != statement.output_commitments.len()
        || statement
            .encrypted_outputs
            .iter()
            .zip(&statement.output_commitments)
            .any(|(encrypted, commitment)| encrypted.commitment != *commitment)
    {
        return Err(native_pq_masp_error(
            PrivacyPqMaspNativeFailureSourceV1::Ciphertext(
                PqMaspWireErrorV1::EncryptedOutputBinding,
            ),
        ));
    }
    validate_pq_masp_note_encryption_key_digest_v1(statement)
        .map_err(PrivacyPqMaspNativeFailureSourceV1::Ciphertext)
        .map_err(native_pq_masp_error)?;
    let successor_state = snapshot
        .derive_note_successor(&statement.output_commitments)
        .map_err(|_| pq_masp_state_error(PrivacyPqMaspStateFailureCodeV1::SuccessorDerivation))?;
    Ok(PreparedPqMaspTransitionV1 {
        namespace: snapshot.namespace(),
        bootstrap_digest: snapshot.bootstrap_digest(),
        asset_definition_id: statement.asset_definition_id.clone(),
        current_root: snapshot.current_root(),
        current_epoch: snapshot.current_epoch(),
        successor_state,
    })
}

fn verify_pq_masp_action_v1(
    statement: &PqMaspStarkStatementV1,
    proof: &PrivacyProofBytesV1,
    envelope: &PrivacyProofEnvelopeV1,
    context: &PrivacyVerificationContextV1<'_>,
) -> Result<VerifiedPrivacyLedgerEffectsV1, PrivacyVerificationErrorV1> {
    let prepared = prepare_pq_masp_transition_v1(
        statement,
        PrivacyNamespaceV1::from_statement(&envelope.statement),
        context.proof_managed_state,
    )?;
    let consensus_binding = PrivacyNativeConsensusBindingV1::new(
        &statement.context,
        context.genesis_hash,
        context.consensus_limits,
    )
    .map_err(PrivacyPqMaspNativeFailureSourceV1::ConsensusBinding)
    .map_err(native_pq_masp_error)?;
    let consensus_binding_digest = consensus_binding
        .digest()
        .map_err(|_| PrivacyPqMaspNativeFailureSourceV1::ConsensusBindingEncoding)
        .map_err(native_pq_masp_error)?;
    let authorization = verify_pq_masp_authorization_v1(
        envelope.statement_digest,
        consensus_binding_digest,
        statement.authorization_key_digest,
        proof.as_bytes(),
    )
    .map_err(PrivacyPqMaspNativeFailureSourceV1::Authorization)
    .map_err(native_pq_masp_error)?;
    verify_pq_masp_stark_v1(
        statement,
        &consensus_binding,
        context.consensus_limits,
        authorization.stark_proof,
    )
    .map_err(PrivacyPqMaspNativeFailureSourceV1::Proof)
    .map_err(native_pq_masp_error)?;
    Ok(VerifiedPrivacyLedgerEffectsV1::ProofManagedPool(
        VerifiedProofManagedPoolLedgerEffectV1 {
            namespace: prepared.namespace,
            bootstrap_digest: prepared.bootstrap_digest,
            asset_definition_id: prepared.asset_definition_id,
            current_root: prepared.current_root,
            current_epoch: prepared.current_epoch,
            next_root: prepared.successor_state.root(),
            next_epoch: prepared.successor_state.epoch(),
            transition: VerifiedProofManagedPoolTransitionV1::PqMasp {
                nullifiers: statement.nullifiers.clone(),
                output_commitments: statement.output_commitments.clone(),
                successor_state: prepared.successor_state,
            },
            value_balance: None,
        },
    ))
}

fn fcmp_runtime_context_hash_v1(
    envelope: &PrivacyProofEnvelopeV1,
    context: &PrivacyVerificationContextV1<'_>,
) -> Result<[u8; 32], PrivacyVerificationErrorV1> {
    Ok(derive_fcmp_runtime_context_hash_v1(
        &FcmpRuntimeContextBindingV1 {
            chain_id: context.chain_id,
            genesis_hash: context.genesis_hash,
            action_index: context.expected_action_index,
            statement_digest: envelope.statement_digest,
            parameter_id: envelope.parameter_id,
            parameter_digest: envelope.parameter_digest,
            verifier_digest: envelope.verifier_digest,
            statement_schema_digest: envelope.statement_schema_digest,
            engine_manifest_digest: envelope.engine_manifest_digest,
        },
    ))
}

fn verify_fcmp_plus_plus_action_v1(
    statement: &MoneroFcmpPlusPlusStatementV1,
    proof: &PrivacyProofBytesV1,
    envelope: &PrivacyProofEnvelopeV1,
    context: &PrivacyVerificationContextV1<'_>,
) -> Result<VerifiedPrivacyLedgerEffectsV1, PrivacyVerificationErrorV1> {
    let snapshot = context
        .proof_managed_state
        .ok_or_else(|| fcmp_state_error(PrivacyFcmpStateFailureCodeV1::MissingTrustedState))?;
    let expected_namespace = PrivacyNamespaceV1::from_statement(&envelope.statement);
    if snapshot.namespace() != expected_namespace {
        return Err(fcmp_state_error(
            PrivacyFcmpStateFailureCodeV1::NamespaceMismatch,
        ));
    }
    if snapshot.bootstrap().protocol_id() != PrivacyProtocolIdV1::MoneroFcmpPlusPlusV1
        || snapshot.root_role() != PrivacyRootRoleV1::OutputSet
    {
        return Err(fcmp_state_error(
            PrivacyFcmpStateFailureCodeV1::ProtocolOrRoleMismatch,
        ));
    }
    if snapshot.bootstrap().asset_definition_id() != &statement.asset_definition_id {
        return Err(fcmp_state_error(
            PrivacyFcmpStateFailureCodeV1::AssetMismatch,
        ));
    }
    let accumulator = snapshot
        .fcmp_accumulator_state()
        .ok_or_else(|| fcmp_state_error(PrivacyFcmpStateFailureCodeV1::MissingCurveFrontier))?;
    if accumulator.namespace() != snapshot.namespace()
        || accumulator.epoch() != snapshot.current_epoch()
        || accumulator.root().history_commitment() != snapshot.current_root()
        || accumulator.tree_size() != snapshot.output_count()
    {
        return Err(fcmp_state_error(
            PrivacyFcmpStateFailureCodeV1::FrontierMismatch,
        ));
    }
    if snapshot.retained_current_root().is_none() {
        return Err(fcmp_state_error(
            PrivacyFcmpStateFailureCodeV1::CurrentRootNotRetained,
        ));
    }

    // The proof anchor and mutation head are deliberately distinct. FCMP++'s
    // output set is append-only, so membership under any exactly retained
    // historical root remains sound. Key-image uniqueness prevents replay,
    // while newly created outputs are always appended to the current trusted
    // frontier below.
    let statement_root = statement.output_set_root.history_commitment();
    if !snapshot.contains_retained_root(statement.root_epoch, statement_root) {
        return Err(fcmp_state_error(
            PrivacyFcmpStateFailureCodeV1::AnchorNotRetained,
        ));
    }
    if statement.root_epoch == snapshot.current_epoch()
        && statement_root == snapshot.current_root()
        && statement.output_set_root != accumulator.root()
    {
        return Err(fcmp_state_error(
            PrivacyFcmpStateFailureCodeV1::CurrentTypedRootMismatch,
        ));
    }

    let native_root = FcmpTreeRootV1::new(
        statement.output_set_root.layers,
        statement.output_set_root.point,
    )
    .map_err(native_fcmp_error)?;
    let native_inputs = statement
        .inputs
        .iter()
        .map(|input| {
            FcmpProofInputPublicV1::new(
                input.output_key_tilde,
                input.linking_tag_generator_tilde,
                input.rerandomization_commitment,
                input.pseudo_out,
                input.key_image.into_bytes(),
            )
        })
        .collect::<Result<Vec<_>, _>>()
        .map_err(native_fcmp_error)?;
    let native_outputs = statement
        .outputs
        .iter()
        .map(|output| {
            FcmpOutputTupleV1::new(
                output.output_key,
                output.linking_tag_generator,
                output.amount_commitment,
            )
        })
        .collect::<Result<Vec<_>, _>>()
        .map_err(native_fcmp_error)?;
    for (output, encrypted) in statement
        .outputs
        .iter()
        .copied()
        .zip(&statement.encrypted_outputs)
    {
        validate_fcmp_encrypted_output_v1(statement.pool_id, output, encrypted)
            .map_err(native_fcmp_error)?;
    }
    let successor_state = snapshot
        .derive_fcmp_successor(&statement.outputs)
        .map_err(|_| fcmp_state_error(PrivacyFcmpStateFailureCodeV1::SuccessorDerivation))?;
    let runtime_context = fcmp_runtime_context_hash_v1(envelope, context)?;
    verify_fcmp_transaction_v1(
        runtime_context,
        proof.as_bytes(),
        &native_inputs,
        &native_outputs,
        native_root,
    )
    .map_err(native_fcmp_error)?;

    Ok(VerifiedPrivacyLedgerEffectsV1::ProofManagedPool(
        VerifiedProofManagedPoolLedgerEffectV1 {
            namespace: snapshot.namespace(),
            bootstrap_digest: snapshot.bootstrap_digest(),
            asset_definition_id: statement.asset_definition_id.clone(),
            current_root: snapshot.current_root(),
            current_epoch: snapshot.current_epoch(),
            next_root: successor_state.root().history_commitment(),
            next_epoch: successor_state.epoch(),
            transition: VerifiedProofManagedPoolTransitionV1::Fcmp {
                key_images: statement
                    .inputs
                    .iter()
                    .map(|input| input.key_image)
                    .collect(),
                outputs: statement.outputs.clone(),
                successor_state,
            },
            value_balance: None,
        },
    ))
}

fn verify_orchard_actions_v1(
    statement: &OrchardHalo2ActionsStatementV1,
    proof: &PrivacyProofBytesV1,
    envelope: &PrivacyProofEnvelopeV1,
    context: &PrivacyVerificationContextV1<'_>,
) -> Result<VerifiedPrivacyLedgerEffectsV1, PrivacyVerificationErrorV1> {
    let snapshot = context.orchard_state.ok_or_else(|| {
        orchard_state_error(PrivacyOrchardStateFailureCodeV1::MissingTrustedState)
    })?;
    let expected_namespace = PrivacyNamespaceV1::from_statement(&envelope.statement);
    if snapshot.namespace() != expected_namespace {
        return Err(orchard_state_error(
            PrivacyOrchardStateFailureCodeV1::NamespaceMismatch,
        ));
    }
    if snapshot.state().asset_definition_id() != &statement.asset_definition_id {
        return Err(orchard_state_error(
            PrivacyOrchardStateFailureCodeV1::AssetMismatch,
        ));
    }
    if !snapshot.contains_retained_anchor(statement.anchor_epoch, statement.anchor) {
        return Err(orchard_state_error(
            PrivacyOrchardStateFailureCodeV1::AnchorNotRetained,
        ));
    }
    if context.current_height > statement.expiry_height {
        return Err(orchard_state_error(
            PrivacyOrchardStateFailureCodeV1::Expired,
        ));
    }

    let magnitude = i64::try_from(statement.value_balance.amount).map_err(|_| {
        orchard_state_error(PrivacyOrchardStateFailureCodeV1::ValueBalanceOutOfRange)
    })?;
    let value_balance = match statement.value_balance.direction {
        PrivacyValueBalanceDirectionV1::Balanced => 0,
        PrivacyValueBalanceDirectionV1::IntoPool => magnitude.checked_neg().ok_or_else(|| {
            orchard_state_error(PrivacyOrchardStateFailureCodeV1::ValueBalanceOutOfRange)
        })?,
        PrivacyValueBalanceDirectionV1::OutOfPool => magnitude,
    };

    let mut public_actions = Vec::with_capacity(statement.actions.len());
    let mut note_commitments = Vec::with_capacity(statement.actions.len());
    let mut nullifiers = Vec::with_capacity(statement.actions.len());
    for action in &statement.actions {
        let encrypted_note =
            action.encrypted_note.as_slice().try_into().map_err(|_| {
                orchard_state_error(PrivacyOrchardStateFailureCodeV1::CiphertextWidth)
            })?;
        let outgoing_ciphertext = action
            .outgoing_ciphertext
            .as_slice()
            .try_into()
            .map_err(|_| orchard_state_error(PrivacyOrchardStateFailureCodeV1::CiphertextWidth))?;
        public_actions.push(OrchardActionPublicV1 {
            nullifier: action.nullifier,
            randomized_key: action.randomized_key,
            note_commitment: action.note_commitment,
            ephemeral_key: action.ephemeral_key,
            encrypted_note,
            outgoing_ciphertext,
            value_commitment: action.value_commitment,
        });
        note_commitments.push(action.note_commitment);
        nullifiers.push(action.nullifier);
    }
    let successor_state = snapshot
        .derive_successor(&note_commitments)
        .map_err(|_| orchard_state_error(PrivacyOrchardStateFailureCodeV1::SuccessorDerivation))?;
    let consensus_binding = PrivacyNativeConsensusBindingV1::new(
        &statement.context,
        context.genesis_hash,
        context.consensus_limits,
    )
    .map_err(|_| {
        PrivacyVerificationErrorV1::NativeOrchard(Box::new(PrivacyOrchardVerificationFailureV1 {
            source: OrchardNativeErrorV1::ConsensusBinding,
        }))
    })?;
    let native_public = OrchardBundlePublicV1 {
        consensus_binding,
        anchor: statement.anchor.into_bytes(),
        value_balance,
        actions: public_actions,
    };
    verify_orchard_bundle_v1(&native_public, proof.as_bytes(), context.consensus_limits).map_err(
        |source| {
            PrivacyVerificationErrorV1::NativeOrchard(Box::new(
                PrivacyOrchardVerificationFailureV1 { source },
            ))
        },
    )?;

    Ok(VerifiedPrivacyLedgerEffectsV1::OrchardActions(
        VerifiedOrchardLedgerEffectV1 {
            namespace: snapshot.namespace(),
            bootstrap_digest: snapshot.bootstrap_digest(),
            asset_definition_id: statement.asset_definition_id.clone(),
            reserve_account: snapshot.state().reserve_account().clone(),
            anchor: statement.anchor,
            anchor_epoch: statement.anchor_epoch,
            current_root: snapshot.current_root(),
            current_epoch: snapshot.current_epoch(),
            successor_state,
            nullifiers,
            value_balance: statement.value_balance,
            expiry_height: statement.expiry_height,
        },
    ))
}

fn verify_zk_ams_v1(
    statement: &IrohaZkAmsStatementV1,
    proof: &PrivacyProofBytesV1,
    envelope: &PrivacyProofEnvelopeV1,
    context: &PrivacyVerificationContextV1<'_>,
) -> Result<VerifiedPrivacyLedgerEffectsV1, PrivacyVerificationErrorV1> {
    let binding = TranscriptBindingV1 {
        chain_id: context.chain_id.as_str().as_bytes(),
        genesis_hash: context.genesis_hash,
        action_index: context.expected_action_index,
        statement_digest: *envelope.statement_digest.as_bytes(),
        parameter_id: *envelope.parameter_id.as_bytes(),
        parameter_digest: *envelope.parameter_digest.as_bytes(),
        verifier_digest: *envelope.verifier_digest.as_bytes(),
        statement_schema_digest: *envelope.statement_schema_digest.as_bytes(),
        engine_manifest_digest: *envelope.engine_manifest_digest.as_bytes(),
        generator_digest: zk_ams_generator_digest_v1(),
    };
    match &statement.action {
        PrivacyZkAmsActionV1::BatchAdmission(_) => {
            verify_zk_ams_batch_admission_v1(statement, &binding, proof.as_bytes())
                .map(VerifiedPrivacyLedgerEffectsV1::ZkAmsBatchAdmission)
        }
        PrivacyZkAmsActionV1::ProvisionAccount(_) => {
            verify_zk_ams_provision_statement_v1(statement, &binding, proof.as_bytes())
                .map(VerifiedPrivacyLedgerEffectsV1::ZkAmsProvisionAccount)
        }
    }
    .map_err(|source| {
        PrivacyVerificationErrorV1::NativeZkAms(Box::new(PrivacyZkAmsVerificationFailureV1 {
            source,
        }))
    })
}

fn verify_vega_existing_credential_v1(
    statement: &VegaExistingCredentialStatementV1,
    proof: &PrivacyProofBytesV1,
    context: &PrivacyVerificationContextV1<'_>,
) -> Result<VerifiedPrivacyLedgerEffectsV1, PrivacyVerificationErrorV1> {
    let record = context
        .vega_issuer_record
        .ok_or_else(|| vega_state_error(PrivacyVegaStateFailureCodeV1::MissingTrustedIssuer))?;
    validate_vega_authoritative_issuer_binding_v1(statement, record).map_err(vega_state_error)?;
    let binding = VegaMdlConsensusBindingV1::from_context(&statement.context, context.genesis_hash);
    verify_mdl_figure9_v1(
        statement,
        &binding,
        context.block_timestamp_ms,
        proof.as_bytes(),
    )
    .map_err(|source| {
        PrivacyVerificationErrorV1::NativeVega(Box::new(PrivacyVegaVerificationFailureV1 {
            source,
        }))
    })?;
    Ok(VerifiedPrivacyLedgerEffectsV1::None)
}

/// Validate the exact current Vega issuer revision selected by a statement.
///
/// This is the production trusted-state boundary shared by ledger admission
/// and the non-shipping release-evidence harness. It deliberately performs no
/// proof work: malformed, revoked, stale, or policy-substituted authoritative
/// state must fail before the native verifier is invoked.
pub(crate) fn validate_vega_authoritative_issuer_binding_v1(
    statement: &VegaExistingCredentialStatementV1,
    record: &PrivacyVegaIssuerRecordV1,
) -> Result<(), PrivacyVegaStateFailureCodeV1> {
    record
        .validate()
        .map_err(|_| PrivacyVegaStateFailureCodeV1::InvalidTrustedIssuer)?;
    CompressedPointV1::from_slice(record.issuer_public_key.as_bytes())
        .map_err(|_| PrivacyVegaStateFailureCodeV1::InvalidTrustedIssuer)?;
    if record.lifecycle != PrivacyVegaIssuerRecordLifecycleV1::Active {
        return Err(PrivacyVegaStateFailureCodeV1::IssuerRevoked);
    }
    if statement.issuer_id != record.issuer_id {
        return Err(PrivacyVegaStateFailureCodeV1::IssuerIdMismatch);
    }
    if statement.issuer_record_epoch != record.record_epoch {
        return Err(PrivacyVegaStateFailureCodeV1::IssuerEpochMismatch);
    }
    if statement.issuer_record_digest != record.record_digest {
        return Err(PrivacyVegaStateFailureCodeV1::IssuerRecordDigestMismatch);
    }
    if statement.issuer_public_key != record.issuer_public_key {
        return Err(PrivacyVegaStateFailureCodeV1::IssuerPublicKeyMismatch);
    }
    if statement.document_type != record.document_type {
        return Err(PrivacyVegaStateFailureCodeV1::DocumentPolicyMismatch);
    }
    if statement.namespace != record.namespace {
        return Err(PrivacyVegaStateFailureCodeV1::NamespacePolicyMismatch);
    }
    if statement.digest_algorithm != record.digest_algorithm {
        return Err(PrivacyVegaStateFailureCodeV1::DigestAlgorithmPolicyMismatch);
    }
    if statement.issuer_authentication_algorithm != record.issuer_authentication_algorithm {
        return Err(PrivacyVegaStateFailureCodeV1::IssuerAuthenticationPolicyMismatch);
    }
    if statement.device_authentication_algorithm != record.device_authentication_algorithm {
        return Err(PrivacyVegaStateFailureCodeV1::DeviceAuthenticationPolicyMismatch);
    }
    Ok(())
}

fn vega_state_error(code: PrivacyVegaStateFailureCodeV1) -> PrivacyVerificationErrorV1 {
    PrivacyVerificationErrorV1::VegaState(Box::new(PrivacyVegaStateFailureV1 { code }))
}

fn verify_jindo_batched_evaluation_v1(
    statement: &IrohaJindoPolynomialCommitmentStatementV1,
    proof: &PrivacyProofBytesV1,
    envelope: &PrivacyProofEnvelopeV1,
    context: &PrivacyVerificationContextV1<'_>,
) -> Result<VerifiedPrivacyLedgerEffectsV1, PrivacyVerificationErrorV1> {
    let transcript = TranscriptBindingV1 {
        chain_id: context.chain_id.as_str().as_bytes(),
        genesis_hash: context.genesis_hash,
        action_index: context.expected_action_index,
        statement_digest: *envelope.statement_digest.as_bytes(),
        parameter_id: *envelope.parameter_id.as_bytes(),
        parameter_digest: *envelope.parameter_digest.as_bytes(),
        verifier_digest: *envelope.verifier_digest.as_bytes(),
        statement_schema_digest: *envelope.statement_schema_digest.as_bytes(),
        engine_manifest_digest: *envelope.engine_manifest_digest.as_bytes(),
        generator_digest: jindo_crs_digest_v1(),
    };
    verify_batched_evaluation_v1(
        statement,
        proof.as_bytes(),
        &transcript,
        context.consensus_limits.max_proof_bytes_per_action,
    )
    .map_err(|source| {
        PrivacyVerificationErrorV1::NativeJindo(Box::new(PrivacyJindoVerificationFailureV1 {
            source,
        }))
    })?;
    Ok(VerifiedPrivacyLedgerEffectsV1::None)
}

fn verify_anonymous_pgc_payment_v1(
    statement: &AnonymousPgcKOutOfNStatementV1,
    proof: &PrivacyProofBytesV1,
    envelope: &PrivacyProofEnvelopeV1,
    context: &PrivacyVerificationContextV1<'_>,
) -> Result<VerifiedPrivacyLedgerEffectsV1, PrivacyVerificationErrorV1> {
    let state = context.pgc_state.ok_or_else(|| {
        pgc_state_error(PrivacyAnonymousPgcStateFailureCodeV1::MissingTrustedState)
    })?;
    let expected_namespace = PrivacyNamespaceV1::from_statement(&envelope.statement);
    if state.namespace != expected_namespace {
        return Err(pgc_state_error(
            PrivacyAnonymousPgcStateFailureCodeV1::NamespaceMismatch,
        ));
    }
    if statement.account_state_root != state.current_root
        || statement.account_state_root_epoch != state.current_epoch
    {
        return Err(pgc_state_error(
            PrivacyAnonymousPgcStateFailureCodeV1::StaleHead,
        ));
    }
    if state.retained_current_root != Some((state.current_epoch, state.current_root)) {
        return Err(pgc_state_error(
            PrivacyAnonymousPgcStateFailureCodeV1::CurrentRootNotRetained,
        ));
    }
    if state.accounts.len() != statement.anonymity_set_public_keys.len()
        || state
            .accounts
            .iter()
            .zip(&statement.anonymity_set_public_keys)
            .any(|(account, statement_key)| account.public_key != *statement_key)
    {
        return Err(pgc_state_error(
            PrivacyAnonymousPgcStateFailureCodeV1::AccountTableMismatch,
        ));
    }
    let computed_current_root = compute_privacy_pgc_account_state_root_v1(
        state.namespace,
        state.current_epoch,
        state.total_supply,
        state.accounts,
    )
    .map_err(|_| {
        pgc_state_error(PrivacyAnonymousPgcStateFailureCodeV1::CurrentRootRecomputationFailed)
    })?;
    if computed_current_root != state.current_root {
        return Err(pgc_state_error(
            PrivacyAnonymousPgcStateFailureCodeV1::CurrentRootMismatch,
        ));
    }

    let parameters = AnonymousPgcParametersV1::get().map_err(|source| {
        PrivacyVerificationErrorV1::NativeAnonymousPgc(Box::new(
            PrivacyAnonymousPgcVerificationFailureV1 { source },
        ))
    })?;
    let pool_invariant = AnonymousPgcPoolInvariantV1::new(
        state.total_supply,
        *state.bootstrap_digest.as_bytes(),
        *state.bootstrap_proof_digest.as_bytes(),
    )
    .map_err(|_| pgc_state_error(PrivacyAnonymousPgcStateFailureCodeV1::InvalidPoolInvariant))?;
    let public_keys = statement
        .anonymity_set_public_keys
        .iter()
        .map(|point| TwistedElGamalPublicKeyV1::from_sec1_bytes(point.as_bytes()))
        .collect::<Result<Vec<_>, _>>()
        .map_err(native_pgc_error)?;
    let transfer_ciphertexts = statement
        .transfer_ciphertexts
        .iter()
        .map(|ciphertext| {
            TwistedElGamalCiphertextV1::from_sec1_bytes(
                ciphertext.left.as_bytes(),
                ciphertext.right.as_bytes(),
            )
        })
        .collect::<Result<Vec<_>, _>>()
        .map_err(native_pgc_error)?;
    let current_balance_ciphertexts = state
        .accounts
        .iter()
        .map(|account| {
            TwistedElGamalCiphertextV1::from_sec1_bytes(
                account.encrypted_balance.left.as_bytes(),
                account.encrypted_balance.right.as_bytes(),
            )
        })
        .collect::<Result<Vec<_>, _>>()
        .map_err(native_pgc_error)?;
    let transcript = TranscriptBindingV1 {
        chain_id: context.chain_id.as_str().as_bytes(),
        genesis_hash: context.genesis_hash,
        action_index: context.expected_action_index,
        statement_digest: *envelope.statement_digest.as_bytes(),
        parameter_id: *envelope.parameter_id.as_bytes(),
        parameter_digest: *envelope.parameter_digest.as_bytes(),
        verifier_digest: *envelope.verifier_digest.as_bytes(),
        statement_schema_digest: *envelope.statement_schema_digest.as_bytes(),
        engine_manifest_digest: *envelope.engine_manifest_digest.as_bytes(),
        generator_digest: parameters.generator_digest(),
    };
    let recipient_count = usize::try_from(statement.recipient_count).map_err(|_| {
        pgc_state_error(PrivacyAnonymousPgcStateFailureCodeV1::AccountTableMismatch)
    })?;
    let native_statement = AnonymousPgcPaymentStatementV1::new(
        &public_keys,
        &transfer_ciphertexts,
        &current_balance_ciphertexts,
        recipient_count,
        pool_invariant,
        transcript,
    )
    .map_err(native_pgc_error)?;
    let verified =
        verify_payment_encoded(&native_statement, proof.as_bytes()).map_err(native_pgc_error)?;
    if verified.next_balance_ciphertexts().len() != state.accounts.len() {
        return Err(pgc_state_error(
            PrivacyAnonymousPgcStateFailureCodeV1::SuccessorTableMismatch,
        ));
    }
    let accounts = state
        .accounts
        .iter()
        .zip(verified.next_balance_ciphertexts())
        .map(|(current, ciphertext)| PrivacyPgcAccountV1 {
            public_key: current.public_key,
            encrypted_balance: PrivacyP256CiphertextV1 {
                left: PrivacyP256PointV1::new(*ciphertext.left().as_bytes()),
                right: PrivacyP256PointV1::new(*ciphertext.right().as_bytes()),
            },
        })
        .collect::<Vec<_>>();
    let computed_next_root = compute_privacy_pgc_account_state_root_v1(
        state.namespace,
        statement.next_account_state_root_epoch,
        state.total_supply,
        &accounts,
    )
    .map_err(|_| {
        pgc_state_error(PrivacyAnonymousPgcStateFailureCodeV1::NextRootRecomputationFailed)
    })?;
    if computed_next_root != statement.next_account_state_root {
        return Err(pgc_state_error(
            PrivacyAnonymousPgcStateFailureCodeV1::NextRootMismatch,
        ));
    }
    Ok(VerifiedPrivacyLedgerEffectsV1::AnonymousPgcPayment(
        VerifiedAnonymousPgcLedgerEffectV1 {
            namespace: state.namespace,
            total_supply: state.total_supply,
            current_root: state.current_root,
            current_epoch: state.current_epoch,
            next_root: computed_next_root,
            next_epoch: statement.next_account_state_root_epoch,
            accounts,
        },
    ))
}

fn native_pgc_error(source: AnonymousPgcError) -> PrivacyVerificationErrorV1 {
    PrivacyVerificationErrorV1::NativeAnonymousPgc(Box::new(
        PrivacyAnonymousPgcVerificationFailureV1 { source },
    ))
}

fn pgc_state_error(code: PrivacyAnonymousPgcStateFailureCodeV1) -> PrivacyVerificationErrorV1 {
    PrivacyVerificationErrorV1::AnonymousPgcState(Box::new(PrivacyAnonymousPgcStateFailureV1 {
        code,
    }))
}

/// Exhaustive privacy-verification failure.
///
/// Every variant boxes a uniformly sized detail so adding a diagnostic cannot
/// silently inflate consensus execution stack frames.
#[derive(Debug, Error)]
pub(crate) enum PrivacyVerificationErrorV1 {
    /// The execution context differs from the statement or is incomplete.
    #[error(transparent)]
    Context(Box<PrivacyVerificationContextFailureV1>),
    /// The active governance record differs from executable consensus code.
    #[error(transparent)]
    CompiledActivation(Box<PrivacyCompiledActivationFailureV1>),
    /// Typed envelope or governed lifecycle validation failed.
    #[error(transparent)]
    Envelope(Box<PrivacyEnvelopeFailureV1>),
    /// The selected protocol has no complete native verifier.
    #[cfg(not(feature = "zk-stark"))]
    #[error(transparent)]
    EngineUnavailable(Box<PrivacyEngineUnavailableFailureV1>),
    /// Native VeRange decoding or verification failed.
    #[error(transparent)]
    NativeVeRange(Box<PrivacyVeRangeVerificationFailureV1>),
    /// Native Jindo decoding or verification failed.
    #[error(transparent)]
    NativeJindo(Box<PrivacyJindoVerificationFailureV1>),
    /// Trusted Vega issuer-key/policy state was absent or inconsistent.
    #[error(transparent)]
    VegaState(Box<PrivacyVegaStateFailureV1>),
    /// Native Vega decoding or verification failed.
    #[error(transparent)]
    NativeVega(Box<PrivacyVegaVerificationFailureV1>),
    /// Direct native ZK-ACE decoding or verification failed.
    #[cfg(feature = "zk-stark")]
    #[error(transparent)]
    NativeZkAce(Box<PrivacyZkAceVerificationFailureV1>),
    /// Native ZK-AMS decoding or verification failed.
    #[error(transparent)]
    NativeZkAms(Box<PrivacyZkAmsVerificationFailureV1>),
    /// Trusted X.509 governance/root/replay state was absent or inconsistent.
    #[error(transparent)]
    ZkX509State(Box<PrivacyZkX509StateFailureV1>),
    /// Native canonical X5S1 proof decoding or verification failed.
    #[error(transparent)]
    NativeZkX509(Box<PrivacyZkX509VerificationFailureV1>),
    /// Trusted persisted Orchard state was absent or inconsistent with the statement.
    #[error(transparent)]
    OrchardState(Box<PrivacyOrchardStateFailureV1>),
    /// Native Orchard decoding or verification failed.
    #[error(transparent)]
    NativeOrchard(Box<PrivacyOrchardVerificationFailureV1>),
    /// Trusted persisted FCMP++ state was absent or inconsistent with the statement.
    #[error(transparent)]
    FcmpState(Box<PrivacyFcmpStateFailureV1>),
    /// Native FCMP++ decoding, conservation, or proof verification failed.
    #[error(transparent)]
    NativeFcmp(Box<PrivacyFcmpVerificationFailureV1>),
    /// Trusted persisted private-IVM state was absent or inconsistent.
    #[error(transparent)]
    IvmPrivateNoteState(Box<PrivacyIvmPrivateNoteStateFailureV1>),
    /// Native private-IVM ciphertext or proof verification failed.
    #[error(transparent)]
    NativeIvmPrivateNote(Box<PrivacyIvmPrivateNoteVerificationFailureV1>),
    /// Trusted persisted PQ-MASP state was absent or inconsistent.
    #[error(transparent)]
    PqMaspState(Box<PrivacyPqMaspStateFailureV1>),
    /// Native PQ-MASP ciphertext, authorization, or proof verification failed.
    #[error(transparent)]
    NativePqMasp(Box<PrivacyPqMaspVerificationFailureV1>),
    /// Trusted persisted Anonymous-PGC state was absent or inconsistent.
    #[error(transparent)]
    AnonymousPgcState(Box<PrivacyAnonymousPgcStateFailureV1>),
    /// Native Anonymous-PGC decoding or verification failed.
    #[error(transparent)]
    NativeAnonymousPgc(Box<PrivacyAnonymousPgcVerificationFailureV1>),
    /// Trusted Bootle/Lantern issuer policy was absent, invalid, or revoked.
    #[error(transparent)]
    BootleLanternState(Box<PrivacyBootleLanternStateFailureV1>),
    /// Native Bootle/Lantern relation, decoding, transcript, or proof verification failed.
    #[error(transparent)]
    NativeBootleLantern(Box<PrivacyBootleLanternVerificationFailureV1>),
    /// Canonical envelope encoding or length conversion failed.
    #[error(transparent)]
    CanonicalEncoding(Box<PrivacyCanonicalEncodingFailureV1>),
}

/// Stable execution-context mismatch category.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PrivacyVerificationContextFailureCodeV1 {
    /// No committed genesis digest was available.
    ZeroGenesisHash,
    /// Prover-selected and node-configured chains differ.
    ChainIdMismatch,
    /// Prover-selected and transaction-local action indexes differ.
    ActionIndexMismatch,
}

#[derive(Debug, Error)]
#[error("privacy verification context {code:?}: expected {expected}, observed {actual}")]
pub(crate) struct PrivacyVerificationContextFailureV1 {
    pub(crate) code: PrivacyVerificationContextFailureCodeV1,
    expected: Box<str>,
    actual: Box<str>,
}

impl PrivacyVerificationContextFailureV1 {
    fn new(
        code: PrivacyVerificationContextFailureCodeV1,
        expected: impl Into<Box<str>>,
        actual: impl Into<Box<str>>,
    ) -> Self {
        Self {
            code,
            expected: expected.into(),
            actual: actual.into(),
        }
    }
}

#[derive(Debug, Error)]
#[error("privacy activation does not match the compiled native profile: {source}")]
pub(crate) struct PrivacyCompiledActivationFailureV1 {
    source: CompiledPrivacyProfileValidationErrorV1,
}

#[derive(Debug, Error)]
#[error("privacy envelope admission failed: {source}")]
pub(crate) struct PrivacyEnvelopeFailureV1 {
    source: PrivacyProofEnvelopeValidationError,
}

#[derive(Debug, Error)]
#[cfg(not(feature = "zk-stark"))]
#[error("native privacy engine for {protocol_id:?} is not available")]
pub(crate) struct PrivacyEngineUnavailableFailureV1 {
    protocol_id: PrivacyProtocolIdV1,
}

#[derive(Debug, Error)]
#[error("native VeRange verification failed: {source}")]
pub(crate) struct PrivacyVeRangeVerificationFailureV1 {
    source: VeRangeError,
}

#[derive(Debug, Error)]
#[error("native Jindo verification failed: {source}")]
pub(crate) struct PrivacyJindoVerificationFailureV1 {
    source: JindoErrorV1,
}

/// Stable trusted-state failure detected before native Vega proof verification.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PrivacyVegaStateFailureCodeV1 {
    /// The submit path did not resolve a governed issuer lineage.
    MissingTrustedIssuer,
    /// Persisted issuer bytes or P-256 key failed canonical validation.
    InvalidTrustedIssuer,
    /// The current issuer lineage is terminal-revoked.
    IssuerRevoked,
    /// The statement selected a different stable issuer identity.
    IssuerIdMismatch,
    /// The statement selected a stale or future issuer revision.
    IssuerEpochMismatch,
    /// The statement substituted the authoritative revision self-digest.
    IssuerRecordDigestMismatch,
    /// The statement substituted the authoritative P-256 issuer key.
    IssuerPublicKeyMismatch,
    /// The statement selected a different credential document policy.
    DocumentPolicyMismatch,
    /// The statement selected a different mDL namespace policy.
    NamespacePolicyMismatch,
    /// The statement selected a different digest algorithm policy.
    DigestAlgorithmPolicyMismatch,
    /// The statement selected a different issuer-authentication policy.
    IssuerAuthenticationPolicyMismatch,
    /// The statement selected a different device-authentication policy.
    DeviceAuthenticationPolicyMismatch,
}

#[derive(Debug, Error)]
#[error("trusted Vega issuer state failed validation: {code:?}")]
pub(crate) struct PrivacyVegaStateFailureV1 {
    /// Exact stable failure category.
    pub(crate) code: PrivacyVegaStateFailureCodeV1,
}

#[derive(Debug, Error)]
#[error("native Vega verification failed: {source}")]
pub(crate) struct PrivacyVegaVerificationFailureV1 {
    source: VegaMdlError,
}

#[derive(Debug, Error)]
#[error("native ZK-ACE verification failed: {source}")]
#[cfg(feature = "zk-stark")]
pub(crate) struct PrivacyZkAceVerificationFailureV1 {
    source: ZkAceNativeErrorV1,
}

#[derive(Debug, Error)]
#[error("native ZK-AMS verification failed: {source}")]
pub(crate) struct PrivacyZkAmsVerificationFailureV1 {
    source: ZkAmsErrorV1,
}

/// Stable trusted-state failure detected before native X.509 proof verification.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PrivacyZkX509StateFailureCodeV1 {
    /// The submit path did not supply the fully joined authoritative snapshot.
    MissingTrustedState,
    /// Statement revisions, roots, predicates, or trusted time differ from state.
    AuthoritativeStateMismatch,
    /// The exact policy-scoped certificate nullifier was already consumed.
    DuplicateCertificateNullifier,
}

#[derive(Debug, Error)]
#[error("trusted X.509 state failed validation: {code:?}")]
pub(crate) struct PrivacyZkX509StateFailureV1 {
    /// Exact stable failure category.
    pub(crate) code: PrivacyZkX509StateFailureCodeV1,
}

#[derive(Debug, Error)]
#[error("native X.509 verification failed: {source}")]
pub(crate) struct PrivacyZkX509VerificationFailureV1 {
    source: ZkX509EngineErrorV1,
}

/// Stable trusted-state failure detected before or after native Orchard proof verification.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PrivacyOrchardStateFailureCodeV1 {
    /// The submit path did not supply a trusted pool snapshot.
    MissingTrustedState,
    /// Trusted state belongs to another protocol/pool namespace.
    NamespaceMismatch,
    /// The statement selected a different public asset.
    AssetMismatch,
    /// The statement anchor is not in the exact retained root window.
    AnchorNotRetained,
    /// The current block is later than the statement expiry.
    Expired,
    /// The public value balance cannot be represented by the native API.
    ValueBalanceOutOfRange,
    /// A fixed-width Orchard ciphertext did not retain its canonical width.
    CiphertextWidth,
    /// The authoritative compact frontier could not derive a successor.
    SuccessorDerivation,
}

#[derive(Debug, Error)]
#[error("trusted Orchard state failed validation: {code:?}")]
pub(crate) struct PrivacyOrchardStateFailureV1 {
    /// Exact stable failure category.
    pub(crate) code: PrivacyOrchardStateFailureCodeV1,
}

#[derive(Debug, Error)]
#[error("native Orchard verification failed: {source}")]
pub(crate) struct PrivacyOrchardVerificationFailureV1 {
    source: OrchardNativeErrorV1,
}

/// Stable trusted-state failure detected before native FCMP++ verification.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PrivacyFcmpStateFailureCodeV1 {
    /// The submit path did not supply a trusted pool snapshot.
    MissingTrustedState,
    /// Trusted state belongs to another protocol/pool namespace.
    NamespaceMismatch,
    /// Trusted bootstrap protocol or root role is not FCMP++ output-set state.
    ProtocolOrRoleMismatch,
    /// The statement selected a different public asset.
    AssetMismatch,
    /// The trusted snapshot has no FCMP++ curve frontier.
    MissingCurveFrontier,
    /// The curve frontier differs from the authoritative head or output count.
    FrontierMismatch,
    /// The authoritative current head is absent from retained history.
    CurrentRootNotRetained,
    /// The exact statement epoch/root pair is absent from retained history.
    AnchorNotRetained,
    /// The full typed current Selene/Helios root differs despite the same
    /// authoritative current history key.
    CurrentTypedRootMismatch,
    /// Complete output tuples could not derive a canonical successor frontier.
    SuccessorDerivation,
}

#[derive(Debug, Error)]
#[error("trusted FCMP++ state failed validation: {code:?}")]
pub(crate) struct PrivacyFcmpStateFailureV1 {
    /// Exact stable failure category.
    pub(crate) code: PrivacyFcmpStateFailureCodeV1,
}

#[derive(Debug, Error)]
#[error("native FCMP++ verification failed: {source}")]
pub(crate) struct PrivacyFcmpVerificationFailureV1 {
    source: FcmpNativeErrorV1,
}

/// Stable trusted-state failure detected before private-IVM proof
/// verification.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PrivacyIvmPrivateNoteStateFailureCodeV1 {
    /// The submit path did not supply a trusted pool snapshot.
    MissingTrustedState,
    /// Trusted state belongs to another pool/program namespace.
    NamespaceMismatch,
    /// Trusted bootstrap protocol or root role is not private-IVM state.
    ProtocolOrRoleMismatch,
    /// The statement selected a different public asset.
    AssetMismatch,
    /// The statement selected a different governed private program.
    ProgramMismatch,
    /// The trusted snapshot has no SHA-256 note frontier.
    MissingNoteFrontier,
    /// The note frontier differs from the authoritative head or output count.
    FrontierMismatch,
    /// The authoritative current head is absent from retained history.
    CurrentRootNotRetained,
    /// The exact statement epoch/root pair is absent from retained history.
    AnchorNotRetained,
    /// New note commitments could not derive a canonical successor frontier.
    SuccessorDerivation,
}

#[derive(Debug, Error)]
#[error("trusted private-IVM state failed validation: {code:?}")]
pub(crate) struct PrivacyIvmPrivateNoteStateFailureV1 {
    /// Exact stable failure category.
    pub(crate) code: PrivacyIvmPrivateNoteStateFailureCodeV1,
}

/// Native private-IVM failure boundary.
#[derive(Debug, Error)]
pub(crate) enum PrivacyIvmPrivateNoteNativeFailureSourceV1 {
    /// The fixed authenticated ciphertext shape or public binding is invalid.
    #[error("ciphertext validation failed: {0}")]
    Ciphertext(IvmPrivateNoteWalletErrorV1),
    /// The trusted chain/genesis/profile binding was invalid.
    #[error("consensus binding validation failed: {0}")]
    ConsensusBinding(PrivacyNativeConsensusBindingValidationErrorV1),
    /// The exact STARK proof failed verification.
    #[error("proof verification failed: {0}")]
    Proof(ProofManagedNoteStarkErrorV1),
}

#[derive(Debug, Error)]
#[error("native private-IVM verification failed: {source}")]
pub(crate) struct PrivacyIvmPrivateNoteVerificationFailureV1 {
    source: PrivacyIvmPrivateNoteNativeFailureSourceV1,
}

/// Stable trusted-state failure detected before PQ-MASP authorization and
/// proof verification.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PrivacyPqMaspStateFailureCodeV1 {
    /// The submit path did not supply a trusted pool snapshot.
    MissingTrustedState,
    /// Trusted state belongs to another pool namespace.
    NamespaceMismatch,
    /// Trusted bootstrap protocol or root role is not PQ-MASP note state.
    ProtocolOrRoleMismatch,
    /// The statement selected a different public asset.
    AssetMismatch,
    /// The trusted snapshot has no SHA-256 note frontier.
    MissingNoteFrontier,
    /// The note frontier differs from the authoritative head or output count.
    FrontierMismatch,
    /// The authoritative current head is absent from retained history.
    CurrentRootNotRetained,
    /// The exact statement epoch/root pair is absent from retained history.
    AnchorNotRetained,
    /// New note commitments could not derive a canonical successor frontier.
    SuccessorDerivation,
}

#[derive(Debug, Error)]
#[error("trusted PQ-MASP state failed validation: {code:?}")]
pub(crate) struct PrivacyPqMaspStateFailureV1 {
    /// Exact stable failure category.
    pub(crate) code: PrivacyPqMaspStateFailureCodeV1,
}

/// Native PQ-MASP failure boundary.
#[derive(Debug, Error)]
pub(crate) enum PrivacyPqMaspNativeFailureSourceV1 {
    /// Fixed ML-KEM/XChaCha ciphertext shape or ordered key binding is invalid.
    #[error("ciphertext validation failed: {0}")]
    Ciphertext(PqMaspWireErrorV1),
    /// The trusted chain/genesis/profile binding was invalid.
    #[error("consensus binding validation failed: {0}")]
    ConsensusBinding(PrivacyNativeConsensusBindingValidationErrorV1),
    /// The validated binding could not be canonically digested.
    #[error("consensus binding canonical encoding failed")]
    ConsensusBindingEncoding,
    /// The exact PQA1 ML-DSA-65 authorization wrapper failed verification.
    #[error("authorization verification failed: {0}")]
    Authorization(PqMaspWireErrorV1),
    /// The exact inner PQS1 STARK proof failed verification.
    #[error("proof verification failed: {0}")]
    Proof(ProofManagedNoteStarkErrorV1),
}

#[derive(Debug, Error)]
#[error("native PQ-MASP verification failed: {source}")]
pub(crate) struct PrivacyPqMaspVerificationFailureV1 {
    source: PrivacyPqMaspNativeFailureSourceV1,
}

/// Stable trusted-state failure detected before or after native PGC proof
/// verification.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PrivacyAnonymousPgcStateFailureCodeV1 {
    /// The submit path did not supply a trusted pool snapshot.
    MissingTrustedState,
    /// Trusted state belongs to another namespace.
    NamespaceMismatch,
    /// The statement does not reference the current persisted head.
    StaleHead,
    /// The current head has no exact retained-history record.
    CurrentRootNotRetained,
    /// The statement keys differ from the complete persisted account table.
    AccountTableMismatch,
    /// Persisted supply or bootstrap audit digests are invalid.
    InvalidPoolInvariant,
    /// The current account table could not be hashed canonically.
    CurrentRootRecomputationFailed,
    /// The recomputed current account root differs from the persisted head.
    CurrentRootMismatch,
    /// Native verification returned a non-complete successor table.
    SuccessorTableMismatch,
    /// The successor account table could not be hashed canonically.
    NextRootRecomputationFailed,
    /// The recomputed successor root differs from the statement.
    NextRootMismatch,
}

#[derive(Debug, Error)]
#[error("trusted Anonymous-PGC state failed validation: {code:?}")]
pub(crate) struct PrivacyAnonymousPgcStateFailureV1 {
    /// Exact stable failure category.
    pub(crate) code: PrivacyAnonymousPgcStateFailureCodeV1,
}

#[derive(Debug, Error)]
#[error("native Anonymous-PGC verification failed: {source}")]
pub(crate) struct PrivacyAnonymousPgcVerificationFailureV1 {
    source: AnonymousPgcError,
}

/// Stable trusted-state failure for a Bootle/Lantern presentation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PrivacyBootleLanternStateFailureCodeV1 {
    /// The submit path did not resolve the statement-selected policy.
    MissingTrustedPolicy,
    /// Persisted policy bytes failed canonical intrinsic validation.
    InvalidTrustedPolicy,
    /// The selected policy lineage is terminal-revoked.
    PolicyRevoked,
}

#[derive(Debug, Error)]
#[error("trusted Bootle/Lantern issuer policy failed validation: {code:?}")]
pub(crate) struct PrivacyBootleLanternStateFailureV1 {
    /// Exact stable failure category.
    pub(crate) code: PrivacyBootleLanternStateFailureCodeV1,
}

#[derive(Debug, Error)]
pub(crate) enum PrivacyBootleLanternNativeFailureSourceV1 {
    /// The complete native relation is deliberately fail-closed.
    #[error("complete native engine is unavailable")]
    EngineUnavailable,
    /// The typed statement could not be canonically hashed for transcript binding.
    #[error("statement digest construction failed")]
    StatementDigest,
    /// Trusted record and statement could not compile one canonical relation.
    #[error("relation compilation failed: {0}")]
    Relation(RelationErrorV1),
    /// Transparent setup or transcript binding failed.
    #[error("transcript construction failed: {0}")]
    Transcript(TranscriptErrorV1),
    /// Proof bytes were not the one canonical fixed-width wire value.
    #[error("proof decoding failed: {0}")]
    Codec(ProofCodecErrorV1),
    /// Native Lantern/LNP22 proof verification failed.
    #[error("proof verification failed: {0}")]
    Proof(PresentationProofErrorV1),
}

#[derive(Debug, Error)]
#[error("native Bootle/Lantern verification failed: {source}")]
pub(crate) struct PrivacyBootleLanternVerificationFailureV1 {
    source: PrivacyBootleLanternNativeFailureSourceV1,
}

#[derive(Debug, Error)]
#[error("canonical privacy envelope encoding failed")]
pub(crate) struct PrivacyCanonicalEncodingFailureV1;

#[cfg(test)]
pub(crate) use tests::{
    FcmpRuntimeFixtureForTest, ZkAmsRuntimeFixtureForTest, fcmp_runtime_fixture_for_test,
    zk_ams_runtime_fixture_for_test, zk_x509_dispatch_fixture_for_test,
};
#[cfg(all(test, feature = "zk-stark"))]
pub(crate) use tests::{ZkAceRuntimeFixtureForTest, zk_ace_runtime_fixture_for_test};

#[cfg(test)]
mod tests;
