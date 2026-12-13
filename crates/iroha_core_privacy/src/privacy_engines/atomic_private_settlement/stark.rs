//! Settlement-only proof protocol and transcript adapter.

use super::relation::{
    ATOMIC_PRIVATE_SETTLEMENT_RELATION_DESCRIPTOR_V1, CompiledAtomicPrivateSettlementRelationV1,
    LegIntentV1, internal_statement_v1, relation_profile_v1, validate_public_binding_v1,
};
use crate::privacy_engines::{
    aggregate_stark as aggregate,
    ivm_private_note::{
        IVM_PRIVATE_NOTE_MAX_PROOF_BYTES_V1, PRIVATE_NOTE_BASE_WIDTH_V1,
        PRIVATE_NOTE_PROFILE_AUX_WIDTH_V1, PRIVATE_NOTE_PROFILE_CONSTRAINT_DEGREE_V1,
        PRIVATE_NOTE_TRACE_LOG2_V1, PrivateNoteRelationProfileV1, PrivateNoteStarkRelationV1,
    },
    proof_managed_note_stark::{
        NOTE_COPY_AUX_WIDTH_V1, NoteCopyChallengesV1, NoteCopyScheduleV1,
        PROOF_MANAGED_NOTE_BLOWUP_LOG2_V1, PROOF_MANAGED_NOTE_COMPOSITION_DEGREE_CHUNKS_V1,
        PROOF_MANAGED_NOTE_DEEP_QUERY_COUNT_V1, PROOF_MANAGED_NOTE_QUERY_COUNT_V1,
        PROOF_MANAGED_NOTE_SECURITY_LANES_V1, PROOF_MANAGED_NOTE_TERMINAL_DEGREE_BOUND_V1,
        PROOF_MANAGED_NOTE_TERMINAL_LOG2_V1, ProofManagedNoteCandidateV1,
        ProofManagedNoteStarkAdapterV1, ProofManagedNoteStarkErrorV1,
        ProofManagedNoteStarkProtocolV1, prove_proof_managed_note_stark_v1_with_rng,
        verify_proof_managed_note_stark_v1,
    },
    transparent_stark::{
        GoldilocksFieldV1 as F, PrivacyOuterDigestV1, TransparentStarkDigestContextV1,
        TransparentTranscriptV1, privacy_outer_digest_frame_v1,
    },
};
#[cfg(test)]
use iroha_data_model::nexus::PrivateSettlementProofIntentV1;
use iroha_data_model::{
    nexus::PrivateSettlementProofStatementV1,
    privacy::{IrohaIvmPrivateNoteStarkStatementV1, PrivacyRuntimeProtocolIdV1},
};
use rand::TryRng;

/// Exact settlement proof relation and transcript descriptor.
pub const ATOMIC_PRIVATE_SETTLEMENT_STARK_PROFILE_DESCRIPTOR_V1: &[u8] = b"iroha-atomic-private-settlement-masked-quotient-stark-v1:wire=APZ1-v1:quotient=adjacent-masked-monomial-blocks:blocks=4:cap=18432:stride=18294:boundary-mask=138-fp4:shared-proof-managed-note-geometry:trace=2^14:base=556:profile-aux=1:profile-fixed=123:profile-constraints=1375:constraint-degree=4:max-proof=8388608:relation=ivm-private-note-fixed-2-input-3-output-balanced-with-virtual-zero-inputs-and-audited-input-openings:public-input=sha3-384-opaque48(canonical-manifest-intent-proof-binding,canonical-leg-statement-including-anchor-root+epoch,canonical-internal-statement,canonical-genesis):successor=validator-appended-at-finalization:post-proof-artifacts=manifest+committee-qc+carrier:output-memos=auditor-plaintext-commitment+payer-change-role+sponsor-reimbursement-terms+success-fee-carriers-2:transparent-amx=separate:governed-disabled-by-default";

pub(in crate::privacy_engines) const SETTLEMENT_PARAMETERS_V1:
    aggregate::AggregateStarkParametersV1 = aggregate::AggregateStarkParametersV1 {
    proof_magic: *b"APZ1",
    quotient_mask_domain: Some(
        b"iroha.privacy.atomic-private-settlement.quotient-boundary-masks.v1",
    ),
    proof_version: 1,
    fri_commitment_layout: aggregate::AggregateFriCommitmentLayoutV1::Scalar,
    security_lanes: PROOF_MANAGED_NOTE_SECURITY_LANES_V1,
    query_count: PROOF_MANAGED_NOTE_QUERY_COUNT_V1,
    blowup_log2: PROOF_MANAGED_NOTE_BLOWUP_LOG2_V1,
    terminal_log2: PROOF_MANAGED_NOTE_TERMINAL_LOG2_V1,
    terminal_degree_bound: PROOF_MANAGED_NOTE_TERMINAL_DEGREE_BOUND_V1,
    composition_degree_chunks: PROOF_MANAGED_NOTE_COMPOSITION_DEGREE_CHUNKS_V1,
    minimum_trace_log2: PRIVATE_NOTE_TRACE_LOG2_V1,
    maximum_trace_log2: PRIVATE_NOTE_TRACE_LOG2_V1,
    maximum_trace_groups: 1,
    maximum_segment_instances: 1,
    maximum_base_columns_per_instance: PRIVATE_NOTE_BASE_WIDTH_V1,
    maximum_aux_columns_per_instance: NOTE_COPY_AUX_WIDTH_V1 + PRIVATE_NOTE_PROFILE_AUX_WIDTH_V1,
    maximum_proof_bytes: IVM_PRIVATE_NOTE_MAX_PROOF_BYTES_V1,
};

// The adjacent-block reserve covers each sampled position, one DEEP point, and one unopened position.
const _: () = assert!(PROOF_MANAGED_NOTE_DEEP_QUERY_COUNT_V1 == 1);

const SETTLEMENT_DOMAINS_V1: aggregate::AggregateStarkDomainsV1 =
    aggregate::AggregateStarkDomainsV1 {
        digest_context: TransparentStarkDigestContextV1::new(
            PrivacyRuntimeProtocolIdV1::IrohaIvmPrivateNoteStarkV1,
            b"atomic-private-settlement-masked-quotient-stark-profile-v1",
        ),
        base_leaf: b"atomic-private-settlement-stark-base-leaf-v1",
        base_node: b"atomic-private-settlement-stark-base-node-v1",
        aux_leaf: b"atomic-private-settlement-stark-aux-leaf-v1",
        aux_node: b"atomic-private-settlement-stark-aux-node-v1",
        composition_leaf: b"atomic-private-settlement-stark-composition-leaf-v1",
        composition_node: b"atomic-private-settlement-stark-composition-node-v1",
        fri_leaf: b"atomic-private-settlement-stark-fri-leaf-v1",
        fri_node: b"atomic-private-settlement-stark-fri-node-v1",
        layout_label: b"atomic-private-settlement-stark-layout-v1",
        base_root_label: b"atomic-private-settlement-stark-base-root-v1",
        aux_root_label: b"atomic-private-settlement-stark-aux-root-v1",
        composition_root_label: b"atomic-private-settlement-stark-composition-root-v1",
        fri_root_label: b"atomic-private-settlement-stark-fri-root-v1",
        fri_beta_label: b"atomic-private-settlement-stark-fri-beta-v1",
        query_seed: b"atomic-private-settlement-stark-query-seed-v1",
    };

pub(in crate::privacy_engines) fn settlement_protocol_v1() -> ProofManagedNoteStarkProtocolV1 {
    ProofManagedNoteStarkProtocolV1 {
        parameters: SETTLEMENT_PARAMETERS_V1,
        domains: SETTLEMENT_DOMAINS_V1,
        maximum_constraint_degree: PRIVATE_NOTE_PROFILE_CONSTRAINT_DEGREE_V1,
        profile_binding_label: b"atomic-private-settlement-masked-quotient-stark-profile-v1",
        profile_descriptor: ATOMIC_PRIVATE_SETTLEMENT_STARK_PROFILE_DESCRIPTOR_V1,
        relation_layout_domain: b"atomic-private-settlement-stark-relation-layout-v1",
    }
}

pub(super) fn validate_atomic_private_settlement_stark_profile_v1()
-> Result<(), ProofManagedNoteStarkErrorV1> {
    settlement_protocol_v1().validate()
}

struct AtomicPrivateSettlementStarkAdapterV1<'a> {
    manifest: LegIntentV1<'a>,
    statement: &'a PrivateSettlementProofStatementV1,
    internal_statement: &'a IrohaIvmPrivateNoteStarkStatementV1,
    canonical_genesis_hash: [u8; 32],
    current_height: u64,
    relation_profile: PrivateNoteRelationProfileV1,
    #[cfg(test)]
    unmasked_reference: bool,
}

impl<'a> AtomicPrivateSettlementStarkAdapterV1<'a> {
    fn new(
        manifest: impl Into<LegIntentV1<'a>>,
        statement: &'a PrivateSettlementProofStatementV1,
        internal_statement: &'a IrohaIvmPrivateNoteStarkStatementV1,
        canonical_genesis_hash: [u8; 32],
        current_height: u64,
        relation_profile: PrivateNoteRelationProfileV1,
    ) -> Self {
        Self {
            manifest: manifest.into(),
            statement,
            internal_statement,
            canonical_genesis_hash,
            current_height,
            relation_profile,
            #[cfg(test)]
            unmasked_reference: false,
        }
    }

    const fn relation_v1(&self) -> PrivateNoteStarkRelationV1<'a> {
        PrivateNoteStarkRelationV1::new(self.internal_statement, self.relation_profile)
    }
}

impl ProofManagedNoteStarkAdapterV1 for AtomicPrivateSettlementStarkAdapterV1<'_> {
    type ProfileChallenges = ();

    fn protocol_v1(&self) -> ProofManagedNoteStarkProtocolV1 {
        #[cfg(test)]
        if self.unmasked_reference {
            // Exercise the unmasked split still used by other, independent protocols.
            // This test-only prefix is absent from the transcript and the AIR.
            let mut reference = settlement_protocol_v1();
            reference.parameters.proof_magic = *b"REF1";
            reference.parameters.quotient_mask_domain = None;
            return reference;
        }
        settlement_protocol_v1()
    }

    fn public_input_digest_v1(&self) -> Result<PrivacyOuterDigestV1, ProofManagedNoteStarkErrorV1> {
        validate_public_binding_v1(
            self.manifest,
            self.statement,
            self.canonical_genesis_hash,
            self.current_height,
        )
        .map_err(|_| ProofManagedNoteStarkErrorV1::InvalidProfile)?;
        if internal_statement_v1(self.manifest, self.statement)
            .map_err(|_| ProofManagedNoteStarkErrorV1::InvalidProfile)?
            != *self.internal_statement
        {
            return Err(ProofManagedNoteStarkErrorV1::InvalidProfile);
        }
        let proof_binding_digest = self
            .manifest
            .proof_binding_digest()
            .map_err(|_| ProofManagedNoteStarkErrorV1::InvalidProfile)?;
        let statement = norito::encode_canonical(self.statement)
            .map_err(|_| ProofManagedNoteStarkErrorV1::InvalidProfile)?;
        let internal = norito::encode_canonical(self.internal_statement)
            .map_err(|_| ProofManagedNoteStarkErrorV1::InvalidProfile)?;
        privacy_outer_digest_frame_v1(
            SETTLEMENT_DOMAINS_V1.digest_context,
            b"atomic-private-settlement-stark-public-input-v1",
            b"statement-binding",
            0,
            0,
            0,
            &[
                proof_binding_digest.as_ref(),
                &statement,
                &internal,
                &self.canonical_genesis_hash,
                ATOMIC_PRIVATE_SETTLEMENT_RELATION_DESCRIPTOR_V1,
            ],
        )
        .map_err(|_| ProofManagedNoteStarkErrorV1::Internal)
    }

    fn trace_log2_v1(&self) -> u8 {
        PrivateNoteStarkRelationV1::trace_log2_v1()
    }

    fn base_width_v1(&self) -> usize {
        PrivateNoteStarkRelationV1::base_width_v1()
    }

    fn profile_aux_width_v1(&self) -> usize {
        PrivateNoteStarkRelationV1::profile_aux_width_v1()
    }

    fn profile_fixed_width_v1(&self) -> usize {
        PrivateNoteStarkRelationV1::profile_fixed_width_v1()
    }

    fn profile_constraint_count_v1(&self) -> usize {
        PrivateNoteStarkRelationV1::profile_constraint_count_v1()
    }

    fn copy_schedule_v1(&self) -> Result<NoteCopyScheduleV1, ProofManagedNoteStarkErrorV1> {
        self.relation_v1().copy_schedule_v1()
    }

    fn profile_fixed_columns_v1(&self) -> Result<Vec<Vec<F>>, ProofManagedNoteStarkErrorV1> {
        self.relation_v1().profile_fixed_columns_v1()
    }

    fn derive_profile_challenges_v1(
        &self,
        _transcript: &mut TransparentTranscriptV1,
        _copy_challenges: NoteCopyChallengesV1,
    ) -> Result<Self::ProfileChallenges, ProofManagedNoteStarkErrorV1> {
        Ok(())
    }

    fn build_profile_aux_columns_v1(
        &self,
        base_columns: &[Vec<F>],
        _copy_aux_columns: &[Vec<F>],
        _fixed_columns: &[Vec<F>],
        _copy_challenges: NoteCopyChallengesV1,
        _profile_challenges: &Self::ProfileChallenges,
    ) -> Result<Vec<Vec<F>>, ProofManagedNoteStarkErrorV1> {
        self.relation_v1().profile_aux_columns_v1(base_columns)
    }

    fn profile_constraint_residues_v1(
        &self,
        base_rows: (&[F], &[F]),
        current_aux: &[F],
        next_aux: &[F],
        fixed: &[F],
        _copy_challenges: NoteCopyChallengesV1,
        _profile_challenges: &Self::ProfileChallenges,
    ) -> Result<Vec<F>, ProofManagedNoteStarkErrorV1> {
        let (current_base, next_base) = base_rows;
        PrivateNoteStarkRelationV1::constraint_residues_v1(
            current_base,
            next_base,
            current_aux,
            next_aux,
            fixed,
        )
    }
}

pub(super) fn prove_atomic_private_settlement_stark_v1_with_rng<R: TryRng>(
    manifest: LegIntentV1<'_>,
    statement: &PrivateSettlementProofStatementV1,
    canonical_genesis_hash: [u8; 32],
    current_height: u64,
    compiled: &CompiledAtomicPrivateSettlementRelationV1,
    rng: &mut R,
) -> Result<ProofManagedNoteCandidateV1, ProofManagedNoteStarkErrorV1> {
    let relation = PrivateNoteStarkRelationV1::new(&compiled.internal_statement, compiled.profile);
    let base_columns = relation.compile_prover_columns_v1(&compiled.witness)?;
    prove_proof_managed_note_stark_v1_with_rng(
        &AtomicPrivateSettlementStarkAdapterV1::new(
            manifest,
            statement,
            &compiled.internal_statement,
            canonical_genesis_hash,
            current_height,
            compiled.profile,
        ),
        &base_columns,
        rng,
    )
}

pub(super) fn verify_atomic_private_settlement_stark_v1(
    manifest: LegIntentV1<'_>,
    statement: &PrivateSettlementProofStatementV1,
    canonical_genesis_hash: [u8; 32],
    current_height: u64,
    proof: &[u8],
) -> Result<(), ProofManagedNoteStarkErrorV1> {
    let internal_statement = internal_statement_v1(manifest, statement)
        .map_err(|_| ProofManagedNoteStarkErrorV1::InvalidProfile)?;
    let profile = relation_profile_v1(manifest, statement)
        .map_err(|_| ProofManagedNoteStarkErrorV1::InvalidProfile)?;
    verify_proof_managed_note_stark_v1(
        &AtomicPrivateSettlementStarkAdapterV1::new(
            manifest,
            statement,
            &internal_statement,
            canonical_genesis_hash,
            current_height,
            profile,
        ),
        proof,
    )
}

/// Independently reconstruct the public adapter and consume one unverified candidate.
pub(super) fn verify_constructed_atomic_private_settlement_stark_v1(
    manifest: LegIntentV1<'_>,
    statement: &PrivateSettlementProofStatementV1,
    canonical_genesis_hash: [u8; 32],
    current_height: u64,
    candidate: ProofManagedNoteCandidateV1,
) -> Result<Vec<u8>, ProofManagedNoteStarkErrorV1> {
    let internal_statement = internal_statement_v1(manifest, statement)
        .map_err(|_| ProofManagedNoteStarkErrorV1::InvalidProfile)?;
    let profile = relation_profile_v1(manifest, statement)
        .map_err(|_| ProofManagedNoteStarkErrorV1::InvalidProfile)?;
    candidate.verify_into_bytes_v1(&AtomicPrivateSettlementStarkAdapterV1::new(
        manifest,
        statement,
        &internal_statement,
        canonical_genesis_hash,
        current_height,
        profile,
    ))
}

#[cfg(test)]
pub(super) mod tests {
    use super::super::test_fixtures::aps_sidecar_material_fixture_v1 as sidecar_fixture;
    use super::*;
    use crate::privacy_engines::proof_managed_note_stark::fixed_query_audit;

    fn with_fixed_query_adapter<R>(
        run: impl FnOnce(&AtomicPrivateSettlementStarkAdapterV1<'_>) -> R,
    ) -> R {
        let fixture = sidecar_fixture();
        let intent = fixture.sidecar.manifest.proof_intent();
        let manifest = &intent;
        let statement = &fixture.sidecar.payload.statement;
        let internal = internal_statement_v1(manifest, statement).expect("internal statement");
        let profile = relation_profile_v1(manifest, statement).expect("relation profile");
        let adapter = AtomicPrivateSettlementStarkAdapterV1::new(
            manifest,
            statement,
            &internal,
            *manifest.network_id.as_genesis_hash().as_ref(),
            manifest.authority_context_height,
            profile,
        );
        run(&adapter)
    }

    #[test]
    fn aps_fixed_queries_match_full_lde_at_all_fixture_queries_and_boundaries() {
        with_fixed_query_adapter(|adapter| {
            fixed_query_audit::assert_profile_matches_full_lde_v1(adapter);
        });
    }

    #[test]
    fn aps_malformed_wire_is_rejected_before_fixed_column_construction() {
        with_fixed_query_adapter(|adapter| {
            fixed_query_audit::assert_malformed_rejected_before_fixed_v1(adapter);
        });
    }

    #[test]
    #[ignore = "measurement: compares exact full-LDE and selected fixed evaluation; no proof generation"]
    fn measure_aps_fixed_query_evaluation_eight_workers() {
        with_fixed_query_adapter(|adapter| {
            fixed_query_audit::measure_profile_eight_workers_v1(adapter, "aps");
        });
    }

    #[test]
    fn profile_is_closed_and_uses_distinct_wire_magic() {
        validate_atomic_private_settlement_stark_profile_v1().expect("valid settlement profile");
        assert_eq!(SETTLEMENT_PARAMETERS_V1.proof_magic, *b"APZ1");
        assert_ne!(SETTLEMENT_PARAMETERS_V1.proof_magic, *b"IPS1");
        assert_eq!(
            SETTLEMENT_PARAMETERS_V1.maximum_proof_bytes,
            IVM_PRIVATE_NOTE_MAX_PROOF_BYTES_V1
        );
    }

    #[test]
    fn masked_profile_digests_and_wire_length_are_pinned() {
        use crate::privacy_engines::proof_managed_note_stark::proof_managed_note_stark_profile_digest_v1;
        use iroha_data_model::nexus::PrivateSettlementProofProfileV1;
        let profile = PrivateSettlementProofProfileV1::IvmPrivateNoteFixed2In3OutMaskedQuotient;
        assert_eq!(
            hex::encode(profile.digest().as_ref()),
            "0d2a0fafe8ca7c5368fc146b56160386a7b618f24812c1f33514ce462fda8695"
        );
        let digest = proof_managed_note_stark_profile_digest_v1(
            &SETTLEMENT_DOMAINS_V1,
            ATOMIC_PRIVATE_SETTLEMENT_STARK_PROFILE_DESCRIPTOR_V1,
        )
        .unwrap();
        assert_eq!(
            hex::encode(digest.to_bytes()),
            "9ec62bfd3397c4f189b089f0b94ff9c7529378110ef6e8599f4b88a49a446025bb2a87b9631b42819173f9ff8636a680"
        );
        let layout = quotient_test_layout();
        let cap = layout.fri_degree_cap(SETTLEMENT_PARAMETERS_V1).unwrap();
        let stride = layout
            .composition_stride_v1(SETTLEMENT_PARAMETERS_V1)
            .unwrap();
        assert_eq!((cap, stride), (18_432, 18_294));
        assert_eq!(cap - stride, SETTLEMENT_PARAMETERS_V1.query_count + 2);
        assert_eq!(
            aggregate::maximum_encoded_proof_with_deep_bytes_v1(SETTLEMENT_PARAMETERS_V1, &layout)
                .unwrap(),
            2_527_280
        );

        let mut old_statement = sidecar_fixture().sidecar.payload.statement;
        for retired in [
            "f495126c608a472c52195366f9903d340a4f785f2874aa61b68f5c023280a21d",
            "13f4f5594cce54ad9cc4eee995a02efc6729255358db631b57745ed1b7e60e91",
            // Masked profile whose statement still named a successor frontier.
            "8e9db28ccb3d36bd2a8fcb4b2338932df7fb0be94823c3bcbad0537443bd6831",
        ] {
            let mut digest = [0u8; 32];
            hex::decode_to_slice(retired, &mut digest).unwrap();
            old_statement.proof_profile_digest = iroha_crypto::Hash::prehashed(digest);
            assert_eq!(
                old_statement.validate(),
                Err(iroha_data_model::nexus::PrivateSettlementValidationError::ZeroCommitment),
                "retired profile {retired}"
            );
        }
    }

    pub(in super::super) fn replay_simulator(
        manifest: &PrivateSettlementProofIntentV1,
        statement: &PrivateSettlementProofStatementV1,
    ) {
        use crate::privacy_engines::{apz1_rom_model, proof_managed_note_stark::apz1_simulator};
        let genesis = *manifest.network_id.as_genesis_hash().as_ref();
        let height = manifest.authority_context_height;
        let internal = internal_statement_v1(manifest, statement).unwrap();
        let profile = relation_profile_v1(manifest, statement).unwrap();
        let adapter = AtomicPrivateSettlementStarkAdapterV1::new(
            manifest, statement, &internal, genesis, height, profile,
        );
        let verify = |bytes: &[u8]| {
            super::super::verify_atomic_private_settlement_intent_v1(
                manifest, statement, genesis, height, bytes,
            )
        };
        let mut previous = None;
        for seed in [19u8, 91u8] {
            let (encoded, programs) = apz1_simulator::simulate(&adapter, [seed; 32]);
            assert_eq!(encoded.len(), 2_527_280);
            assert_eq!(encoded.len(), 2_527_280);
            assert!(
                verify(&encoded).is_err(),
                "ordinary hash must reject the simulated transcript"
            );
            let layout = quotient_test_layout();
            let (mut altered, deep) =
                aggregate::decode_proof_with_deep_v1(&encoded, SETTLEMENT_PARAMETERS_V1, &layout)
                    .unwrap();
            let word = &mut altered.queries[0].fri_mask_values[0][0];
            *word = u64::from(*word == 0);
            let altered = aggregate::encode_proof_with_deep_v1(
                &altered,
                &deep,
                SETTLEMENT_PARAMETERS_V1,
                &layout,
            )
            .unwrap();
            apz1_rom_model::with_fixture(programs, || {
                verify(&encoded).expect("complete verifier in the programmed oracle");
                assert!(verify(&altered).is_err());
            });
            assert!(verify(&encoded).is_err());
            if let Some(prev) = previous {
                assert_ne!(encoded, prev);
            }
            let sha256 = hex::encode(<sha2::Sha256 as sha2::Digest>::digest(&encoded));
            eprintln!(
                "APZ1 full verifier: public-only simulation seed={seed}, {} bytes, sha256={sha256}; model accepted, fixed hash and altered opening rejected",
                encoded.len()
            );
            previous = Some(encoded);
        }
    }

    #[test]
    fn profile_descriptors_name_the_prover_quotient_geometry() {
        // The prover derives this layout from the relation widths
        // (`prepare_note_profile_with_fixed_v1`). Both descriptors must name the
        // cap, stride and boundary-mask size computed from it, so the reserve and
        // the descriptors' geometry fields cannot change apart.
        let parameters = settlement_protocol_v1().parameters;
        let layout = aggregate::AggregateProofLayoutV1::new(
            parameters,
            vec![aggregate::AggregateTraceGroupLayoutV1 {
                native_trace_log2: PrivateNoteStarkRelationV1::trace_log2_v1(),
                segment_instances: 1,
                base_width: PrivateNoteStarkRelationV1::base_width_v1(),
                aux_width: NOTE_COPY_AUX_WIDTH_V1
                    + PrivateNoteStarkRelationV1::profile_aux_width_v1(),
            }],
        )
        .expect("APZ1 prover layout");
        assert_eq!(layout, quotient_test_layout());
        let cap = layout.fri_degree_cap(parameters).unwrap();
        let stride = layout.composition_stride_v1(parameters).unwrap();
        let geometry = format!(
            ":cap={cap}:stride={stride}:boundary-mask={}-fp4:",
            cap - stride
        );
        for (name, descriptor) in [
            (
                "data-model profile descriptor",
                iroha_data_model::nexus::PRIVATE_SETTLEMENT_PROOF_PROFILE_DESCRIPTOR_V1,
            ),
            (
                "STARK profile descriptor",
                ATOMIC_PRIVATE_SETTLEMENT_STARK_PROFILE_DESCRIPTOR_V1,
            ),
        ] {
            let descriptor = core::str::from_utf8(descriptor).expect("ASCII descriptor");
            assert!(
                descriptor.contains(&geometry),
                "{name} does not contain `{geometry}`"
            );
        }
    }

    fn quotient_test_layout() -> aggregate::AggregateProofLayoutV1 {
        aggregate::AggregateProofLayoutV1::new(
            SETTLEMENT_PARAMETERS_V1,
            vec![aggregate::AggregateTraceGroupLayoutV1 {
                native_trace_log2: PRIVATE_NOTE_TRACE_LOG2_V1,
                segment_instances: 1,
                base_width: PRIVATE_NOTE_BASE_WIDTH_V1,
                aux_width: NOTE_COPY_AUX_WIDTH_V1 + PRIVATE_NOTE_PROFILE_AUX_WIDTH_V1,
            }],
        )
        .expect("fixed APZ1 layout")
    }

    /// Run the seed-742, corrupted-opening and old-split controls; return the
    /// seed-741 and seed-742 proofs they checked.
    pub(in super::super) fn check_quotient_mask_proofs(
        intent: &PrivateSettlementProofIntentV1,
        statement: &PrivateSettlementProofStatementV1,
        witness: &super::super::relation::AtomicPrivateSettlementProverWitnessV1,
    ) -> (Vec<u8>, Vec<u8>) {
        use rand::SeedableRng as _;
        use rand_chacha::ChaCha12Rng;

        let genesis = *intent.network_id.as_genesis_hash().as_ref();
        let height = intent.authority_context_height;
        let compiled =
            super::super::relation::compile_witness_v1(intent, statement, witness).unwrap();
        let relation =
            PrivateNoteStarkRelationV1::new(&compiled.internal_statement, compiled.profile);
        let columns = relation
            .compile_prover_columns_v1(&compiled.witness)
            .unwrap();
        let mut adapter = AtomicPrivateSettlementStarkAdapterV1::new(
            intent,
            statement,
            &compiled.internal_statement,
            genesis,
            height,
            compiled.profile,
        );
        let prove = |adapter: &AtomicPrivateSettlementStarkAdapterV1<'_>, seed| {
            let mut rng = ChaCha12Rng::seed_from_u64(seed);
            prove_proof_managed_note_stark_v1_with_rng(adapter, &columns, &mut rng)
                .unwrap()
                .verify_into_bytes_v1(adapter)
                .expect("proof verifies under producing profile")
        };
        let verify = |bytes: &[u8]| {
            verify_atomic_private_settlement_stark_v1(
                intent.into(),
                statement,
                genesis,
                height,
                bytes,
            )
        };
        let layout = quotient_test_layout();
        let decode = |bytes: &[u8]| {
            aggregate::decode_proof_with_deep_v1(bytes, SETTLEMENT_PARAMETERS_V1, &layout).unwrap()
        };
        let first = prove(&adapter, 741);
        let second = prove(&adapter, 742);
        verify(&first).unwrap();
        verify(&second).unwrap();
        let (mut proof, mut deep) = decode(&first);
        let (other_proof, other_deep) = decode(&second);
        // The unmasked quotient has no coefficients in block three. Any nonzero
        // last-block answer is direct evidence that an adjacent mask was used.
        let masked_tail = |proof: &aggregate::AggregateStarkProofV1| {
            proof
                .queries
                .iter()
                .map(|query| query.composition_values[0][3])
                .collect::<Vec<_>>()
        };
        assert_ne!(masked_tail(&proof), masked_tail(&other_proof));
        assert_ne!(
            deep.composition_values[0][3],
            other_deep.composition_values[0][3]
        );
        assert!(masked_tail(&proof).iter().any(|answer| *answer != [0; 4]));
        let encode = |proof: &_, deep: &_| {
            aggregate::encode_proof_with_deep_v1(proof, deep, SETTLEMENT_PARAMETERS_V1, &layout)
                .unwrap()
        };
        let alter = |word: u64| u64::from(word == 0);
        let authenticate = |proof: &aggregate::AggregateStarkProofV1| {
            let indices = proof
                .queries
                .iter()
                .map(|query| usize::try_from(query.index).unwrap())
                .collect::<Vec<_>>();
            aggregate::verify_all_merkle_openings_v1(
                proof,
                SETTLEMENT_PARAMETERS_V1,
                &SETTLEMENT_DOMAINS_V1,
                &layout,
                &indices,
            )
        };
        // Query answers are authenticated against the original composition root.
        let original = proof.queries[0].composition_values[0][3][0];
        proof.queries[0].composition_values[0][3][0] = alter(original);
        assert_eq!(
            authenticate(&proof),
            Err(aggregate::AggregateStarkErrorV1::ConstraintOpening)
        );
        assert_eq!(
            verify(&encode(&proof, &deep)),
            Err(ProofManagedNoteStarkErrorV1::Composition)
        );
        proof.queries[0].composition_values[0][3][0] = original;
        // DEEP answers are absorbed before batching, grinding and query selection.
        deep.composition_values[0][3][0] = alter(deep.composition_values[0][3][0]);
        assert_eq!(
            verify(&encode(&proof, &deep)),
            Err(ProofManagedNoteStarkErrorV1::Transcript)
        );

        // Stronger than rejection by old profile digest: build and fully verify a
        // real unmasked proof with the *new* public statement and domain labels.
        // The reference codec differs only in its four-byte transport prefix.
        adapter.unmasked_reference = true;
        let mut unmasked = prove(&adapter, 741);
        unmasked[..4].copy_from_slice(b"APZ1");
        let (old_proof, old_deep) = decode(&unmasked);
        assert!(
            masked_tail(&old_proof)
                .iter()
                .all(|answer| *answer == [0; 4])
        );
        assert_eq!(old_deep.composition_values[0][3], [0; 4]);
        // The producing verifier accepted the transcript, PoW and FRI. After
        // changing the codec prefix, APZ1 still authenticates every opening.
        // Its first different check recomposes the DEEP answers at the new stride.
        authenticate(&old_proof).expect("the unmasked control passes APZ1 Merkle authentication");
        let reference_parameters = adapter.protocol_v1().parameters;
        let (reference_point, _, _) =
            fixed_query_audit::replay_deep_challenges_v1(&adapter, &old_proof);
        adapter.unmasked_reference = false;
        let (apz1_point, _, _) = fixed_query_audit::replay_deep_challenges_v1(&adapter, &old_proof);
        assert_eq!(
            reference_point, apz1_point,
            "both profiles replay the same DEEP point"
        );
        let chunks = aggregate::canonical_fp4_fields_v1(
            &old_deep.composition_values[0],
            SETTLEMENT_PARAMETERS_V1.composition_degree_chunks,
        )
        .expect("canonical historical DEEP openings");
        let recompose = |parameters| {
            aggregate::recompose_deep_composition_value_v1(&chunks, apz1_point, parameters, &layout)
                .unwrap()
        };
        // Self-verification established the reference value equals the AIR
        // quotient at this point. The AIR and openings are identical in APZ1.
        assert_ne!(
            recompose(reference_parameters),
            recompose(SETTLEMENT_PARAMETERS_V1),
            "the control fails the DEEP quotient identity before sampled-row checking"
        );
        assert_eq!(
            verify(&unmasked),
            Err(ProofManagedNoteStarkErrorV1::Composition)
        );
        (first, second)
    }

    #[test]
    fn public_input_is_stable_when_post_proof_artifacts_are_finalized() {
        let fixture = sidecar_fixture();
        let intent = fixture.sidecar.manifest.proof_intent();
        let manifest = &intent;
        let statement = &fixture.sidecar.payload.statement;
        let canonical_genesis_hash = *manifest.network_id.as_genesis_hash().as_ref();
        let internal = internal_statement_v1(manifest, statement).expect("internal statement");
        let profile = relation_profile_v1(manifest, statement).expect("relation profile");
        let provisional = AtomicPrivateSettlementStarkAdapterV1::new(
            manifest,
            statement,
            &internal,
            canonical_genesis_hash,
            10,
            profile,
        )
        .public_input_digest_v1()
        .expect("provisional public input");

        let mut finalized_manifest = fixture.sidecar.manifest.clone();
        finalized_manifest.legs[0].payload_digest = iroha_crypto::Hash::new(b"final payload");
        finalized_manifest.legs[0].availability_certificate_digest =
            iroha_crypto::Hash::new(b"final availability certificate");
        finalized_manifest.legs[0].delta_digest = iroha_crypto::Hash::new(b"final delta");
        let finalized_intent = finalized_manifest.proof_intent();
        let finalized_manifest = &finalized_intent;
        let finalized_internal = internal_statement_v1(finalized_manifest, statement)
            .expect("finalized internal statement");
        let finalized_profile =
            relation_profile_v1(finalized_manifest, statement).expect("finalized profile");
        let finalized = AtomicPrivateSettlementStarkAdapterV1::new(
            finalized_manifest,
            statement,
            &finalized_internal,
            canonical_genesis_hash,
            10,
            finalized_profile,
        )
        .public_input_digest_v1()
        .expect("finalized public input");

        assert_eq!(provisional, finalized);
    }

    #[test]
    fn public_input_and_action_digest_bind_anchor_root_and_epoch() {
        let fixture = sidecar_fixture();
        let intent = fixture.sidecar.manifest.proof_intent();
        let manifest = &intent;
        let statement = &fixture.sidecar.payload.statement;
        let canonical_genesis_hash = *manifest.network_id.as_genesis_hash().as_ref();
        let digests = |statement: &PrivateSettlementProofStatementV1| {
            let internal = internal_statement_v1(manifest, statement).expect("internal statement");
            let profile = relation_profile_v1(manifest, statement).expect("relation profile");
            let public_input = AtomicPrivateSettlementStarkAdapterV1::new(
                manifest,
                statement,
                &internal,
                canonical_genesis_hash,
                manifest.authority_context_height,
                profile,
            )
            .public_input_digest_v1()
            .expect("public input");
            (public_input, internal)
        };
        let (original, internal) = digests(statement);
        // Membership is proved under the anchor, at the anchor's epoch.
        assert_eq!(internal.state_root, statement.anchor_root);
        assert_eq!(internal.root_epoch, statement.anchor_epoch);
        assert_eq!(internal.execution_epoch, statement.anchor_epoch);

        let mut substituted_root = statement.clone();
        substituted_root.anchor_root = iroha_data_model::privacy::PrivacyRootV1::new([0xE7; 32]);
        substituted_root
            .validate()
            .expect("substituted anchor remains structurally valid");
        let (root_digest, root_internal) = digests(&substituted_root);
        assert_ne!(original, root_digest);
        assert_ne!(internal.action_digest, root_internal.action_digest);

        let mut substituted_epoch = statement.clone();
        substituted_epoch.anchor_epoch += 1;
        substituted_epoch
            .validate()
            .expect("substituted anchor epoch remains structurally valid");
        let (epoch_digest, epoch_internal) = digests(&substituted_epoch);
        assert_ne!(original, epoch_digest);
        assert_ne!(internal.action_digest, epoch_internal.action_digest);

        let mut zero_epoch = statement.clone();
        zero_epoch.anchor_epoch = 0;
        assert!(zero_epoch.validate().is_err());
    }
}
