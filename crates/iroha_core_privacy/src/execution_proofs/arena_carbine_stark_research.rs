//! Unregistered actual-native harness for the bounded two-tick carbine/Katana-fallback relation.
//!
//! Request identity, exact controls, incoming state, every supported boundary and
//! every intermediate claim are public. The verifier rebuilds all fixed operands
//! and row selectors; no host replay or witness evaluation occurs in verification.
//! TODO: qualify this candidate with actual proofs, then compose remaining World branches
//! and authenticated Core history. This is not a registry or settlement adapter.

use super::schedule::{Compiled, TRACE_LOG, TRACE_SIZE, public_values};
use super::*;
use crate::execution_proofs::stark::{
    aggregate_stark::{
        AggregateProofLayoutV1, AggregateStarkDomainsV1, AggregateStarkParametersV1,
        AggregateTraceGroupLayoutV1, maximum_encoded_proof_with_deep_bytes_v1,
    },
    proof_managed_note_stark::{
        NOTE_COPY_AUX_WIDTH_V1, NOTE_COPY_CONSTRAINT_COUNT_V1, NOTE_COPY_FIXED_WIDTH_V1,
        NOTE_COPY_WIDTH_V1, NoteCopyCellPolicyV1, NoteCopyChallengesV1, NoteCopyScheduleV1,
        ProofManagedNoteStarkAdapterV1, ProofManagedNoteStarkErrorV1 as Error,
        ProofManagedNoteStarkProtocolV1, prove_proof_managed_note_stark_v1,
        verify_proof_managed_note_stark_v1,
    },
    transparent_stark::{
        GoldilocksDigest384V1, TransparentStarkDigestContextV1, TransparentTranscriptV1,
        goldilocks_digest384_frame_v1,
    },
};
use sha2::{Digest, Sha256};

type NativeResult<T> = std::result::Result<T, String>;
const MAX_PROOF_BYTES: usize = 4 * 1024 * 1024;
// Local ceilings only: the native verifier and its security profile are unchanged.
const MAX_COLUMNS: usize = 4096;
const MAX_CONSTRAINTS: usize = 4096;
const CONTEXT: TransparentStarkDigestContextV1 =
    TransparentStarkDigestContextV1::execution_v1(b"arena-carbine-research-v1");
const DESCRIPTOR: &[u8] = b"unregistered-arena-carbine-v1:two-slots:two-ffa-ticks:first-nonterminal:final-death-economy-terminal:exact-control-bytes:caller-request-incoming:complete-five-supported-boundaries:ordered-existing-and-appended-history:immutable-canonical-map:public-intermediates:four-complete-ray-microcycles:verifier-fixed-interned-schedule:trace=8192:degree=4:queries=136:lde=8:proof-cap=4194304:class-zero-carbine-or-katana-fallback-final-lethal-contacts:checked-u32-account-limbs:ordered-death-stages:target-history-retain:ffa-kills-deaths-winner:nonemission-fixed-virtual-carbine-ray:no-core-authority:no-full-world:no-registration";
const DOMAINS: AggregateStarkDomainsV1 = AggregateStarkDomainsV1 {
    digest_context: CONTEXT,
    base_leaf: b"arena-carbine-base-leaf-v1",
    base_node: b"arena-carbine-base-node-v1",
    aux_leaf: b"arena-carbine-aux-leaf-v1",
    aux_node: b"arena-carbine-aux-node-v1",
    composition_leaf: b"arena-carbine-composition-leaf-v1",
    composition_node: b"arena-carbine-composition-node-v1",
    fri_leaf: b"arena-carbine-fri-leaf-v1",
    fri_node: b"arena-carbine-fri-node-v1",
    layout_label: b"arena-carbine-layout-v1",
    base_root_label: b"arena-carbine-base-root-v1",
    aux_root_label: b"arena-carbine-aux-root-v1",
    composition_root_label: b"arena-carbine-composition-root-v1",
    fri_root_label: b"arena-carbine-fri-root-v1",
    fri_beta_label: b"arena-carbine-fri-beta-v1",
    query_seed: b"arena-carbine-query-seed-v1",
};

fn source_files() -> &'static [(&'static str, &'static [u8])] {
    &[
        (
            "arena_carbine_stark_research.rs",
            include_bytes!("arena_carbine_stark_research.rs"),
        ),
        (
            "arena_carbine_stark_research_tests.rs",
            include_bytes!("arena_carbine_stark_research_tests.rs"),
        ),
        (
            "arena_prepare_air.rs",
            include_bytes!("arena_prepare_air.rs"),
        ),
        (
            "arena_prepare_air_tests.rs",
            include_bytes!("arena_prepare_air_tests.rs"),
        ),
        (
            "arena_carbine_air.rs",
            include_bytes!("arena_carbine_air.rs"),
        ),
        (
            "arena_carbine_air_tests.rs",
            include_bytes!("arena_carbine_air_tests.rs"),
        ),
        (
            "arena_carbine_stark_schedule.rs",
            include_bytes!("arena_carbine_stark_schedule.rs"),
        ),
        (
            "arena_carbine_stark_schedule_tests.rs",
            include_bytes!("arena_carbine_stark_schedule_tests.rs"),
        ),
        (
            "arena_staged_hit_air.rs",
            include_bytes!("arena_staged_hit_air.rs"),
        ),
        (
            "arena_geometry_air.rs",
            include_bytes!("arena_geometry_air.rs"),
        ),
        (
            "arena_carbine_reference.txt",
            include_bytes!("../../tests/fixtures/arena_carbine_reference.txt"),
        ),
        (
            "arena_carbine_reference.json",
            include_bytes!("../../tests/fixtures/arena_carbine_reference.json"),
        ),
        (
            "arena_melee_reference.txt",
            include_bytes!("../../tests/fixtures/arena_melee_reference.txt"),
        ),
        (
            "arena_melee_reference.json",
            include_bytes!("../../tests/fixtures/arena_melee_reference.json"),
        ),
        (
            "arena_melee_intermediates.txt",
            include_bytes!("../../tests/fixtures/arena_melee_intermediates.txt"),
        ),
        (
            "arena_final_death_air.rs",
            include_bytes!("arena_final_death_air.rs"),
        ),
        (
            "arena_final_death_air_tests.rs",
            include_bytes!("arena_final_death_air_tests.rs"),
        ),
        (
            "arena_final_death_reference.txt",
            include_bytes!("../../tests/fixtures/arena_final_death_reference.txt"),
        ),
        (
            "arena_final_death_reference.json",
            include_bytes!("../../tests/fixtures/arena_final_death_reference.json"),
        ),
        (
            "arena_final_death_intermediates.txt",
            include_bytes!("../../tests/fixtures/arena_final_death_intermediates.txt"),
        ),
        (
            "arena_final_death_account_stages.txt",
            include_bytes!("../../tests/fixtures/arena_final_death_account_stages.txt"),
        ),
        (
            "arena_final_death_errors.json",
            include_bytes!("../../tests/fixtures/arena_final_death_errors.json"),
        ),
        ("arena_attack_air.rs", include_bytes!("arena_attack_air.rs")),
        ("arena_aim_air.rs", include_bytes!("arena_aim_air.rs")),
        (
            "checked_integer_air.rs",
            include_bytes!("checked_integer_air.rs"),
        ),
        ("integer_air.rs", include_bytes!("integer_air.rs")),
        ("mod.rs", include_bytes!("mod.rs")),
        (
            "arena_prepare_maps.txt",
            include_bytes!("../../tests/fixtures/arena_prepare_maps.txt"),
        ),
        (
            "arena_prepare_reference.txt",
            include_bytes!("../../tests/fixtures/arena_prepare_reference.txt"),
        ),
        (
            "arena_prepare_reference.json",
            include_bytes!("../../tests/fixtures/arena_prepare_reference.json"),
        ),
        ("stark/mod.rs", include_bytes!("stark/mod.rs")),
        (
            "stark/transparent_stark.rs",
            include_bytes!("stark/transparent_stark.rs"),
        ),
        (
            "stark/aggregate_stark.rs",
            include_bytes!("stark/aggregate_stark.rs"),
        ),
        (
            "stark/proof_managed_note_stark.rs",
            include_bytes!("stark/proof_managed_note_stark.rs"),
        ),
        (
            "stark/proof_managed_note_stark_execution_fixed.rs",
            include_bytes!("stark/proof_managed_note_stark_execution_fixed.rs"),
        ),
        (
            "privacy_engines/transparent_stark.rs",
            include_bytes!("../privacy_engines/transparent_stark.rs"),
        ),
    ]
}
fn source_digest() -> [u8; 32] {
    let mut hash = Sha256::new();
    hash.update(b"iroha:unregistered-arena-carbine-source:v1\0");
    for (name, bytes) in source_files() {
        hash.update((name.len() as u64).to_le_bytes());
        hash.update(name.as_bytes());
        hash.update((bytes.len() as u64).to_le_bytes());
        hash.update(bytes);
    }
    hash.finalize().into()
}

struct Adapter {
    request: Request,
    statement: CarbineStatement,
    compiled: Compiled,
}
impl Adapter {
    fn new(request: &Request, statement: &CarbineStatement) -> NativeResult<Self> {
        let compiled = Compiled::new(request, statement).map_err(str::to_owned)?;
        if NOTE_COPY_WIDTH_V1 + compiled.width() > MAX_COLUMNS
            || NOTE_COPY_FIXED_WIDTH_V1 + compiled.fixed_width > MAX_COLUMNS
            || NOTE_COPY_CONSTRAINT_COUNT_V1 + compiled.constraint_count() > MAX_CONSTRAINTS
        {
            return Err("carbine exceeds unchanged component column/constraint ceilings".into());
        }
        Ok(Self {
            request: request.clone(),
            statement: statement.clone(),
            compiled,
        })
    }
    fn maximum_wire_bytes(&self) -> NativeResult<usize> {
        let protocol = self.protocol_v1();
        protocol.validate().map_err(|e| e.to_string())?;
        let layout = AggregateProofLayoutV1::new(
            protocol.parameters,
            vec![AggregateTraceGroupLayoutV1 {
                native_trace_log2: TRACE_LOG,
                segment_instances: 1,
                base_width: self.base_width_v1(),
                aux_width: NOTE_COPY_AUX_WIDTH_V1,
            }],
        )
        .map_err(|e| e.to_string())?;
        maximum_encoded_proof_with_deep_bytes_v1(protocol.parameters, &layout)
            .map_err(|e| e.to_string())
    }
    fn columns(&self) -> Vec<Vec<F>> {
        let mut columns = vec![vec![F::ZERO; TRACE_SIZE]; self.base_width_v1()];
        for (row, values) in self.compiled.witness().into_iter().enumerate() {
            for (column, value) in columns[NOTE_COPY_WIDTH_V1..].iter_mut().zip(values) {
                column[row] = value;
            }
        }
        columns
    }
}

/// Keep unsupported-domain refusal distinct from an actual native verifier
/// result. In-domain negative cases must reach Native, never count Build as proof rejection.
#[derive(Debug)]
enum VerificationError {
    Build(String),
    Native(Error),
}
fn verify(
    request: &Request,
    statement: &CarbineStatement,
    proof: &[u8],
) -> std::result::Result<(), VerificationError> {
    let adapter = Adapter::new(request, statement).map_err(VerificationError::Build)?;
    let bound = adapter
        .maximum_wire_bytes()
        .map_err(VerificationError::Build)?;
    if bound > MAX_PROOF_BYTES || proof.len() > MAX_PROOF_BYTES {
        return Err(VerificationError::Build(
            "unchanged carbine proof cap".into(),
        ));
    }
    verify_proof_managed_note_stark_v1(&adapter, proof).map_err(VerificationError::Native)
}

impl ProofManagedNoteStarkAdapterV1 for Adapter {
    type ProfileChallenges = ();
    fn protocol_v1(&self) -> ProofManagedNoteStarkProtocolV1 {
        ProofManagedNoteStarkProtocolV1 {
            parameters: AggregateStarkParametersV1 {
                proof_magic: *b"ACR1",
                proof_version: 1,
                security_lanes: 1,
                query_count: 136,
                blowup_log2: 3,
                terminal_log2: 10,
                terminal_degree_bound: 143,
                composition_degree_chunks: 4,
                minimum_trace_log2: TRACE_LOG,
                maximum_trace_log2: TRACE_LOG,
                maximum_trace_groups: 1,
                maximum_segment_instances: 1,
                maximum_base_columns_per_instance: self.base_width_v1(),
                maximum_aux_columns_per_instance: NOTE_COPY_AUX_WIDTH_V1,
                maximum_proof_bytes: MAX_PROOF_BYTES,
            },
            domains: DOMAINS,
            maximum_constraint_degree: 4,
            profile_binding_label: b"arena-carbine-profile-binding-v1",
            profile_descriptor: DESCRIPTOR,
            relation_layout_domain: b"arena-carbine-relation-layout-v1",
        }
    }
    fn public_input_digest_v1(&self) -> std::result::Result<GoldilocksDigest384V1, Error> {
        let values =
            public_values(&self.request, &self.statement).map_err(|_| Error::InvalidProfile)?;
        goldilocks_digest384_frame_v1(
            CONTEXT,
            b"arena-carbine-public-statement-v1",
            b"statement",
            0,
            0,
            0,
            &[&source_digest(), &values],
        )
        .map_err(|_| Error::InvalidProfile)
    }
    fn trace_log2_v1(&self) -> u8 {
        TRACE_LOG
    }
    fn base_width_v1(&self) -> usize {
        NOTE_COPY_WIDTH_V1 + self.compiled.width()
    }
    fn profile_aux_width_v1(&self) -> usize {
        0
    }
    fn profile_fixed_width_v1(&self) -> usize {
        self.compiled.fixed_width
    }
    fn profile_constraint_count_v1(&self) -> usize {
        self.compiled.constraint_count()
    }
    fn copy_schedule_v1(&self) -> std::result::Result<NoteCopyScheduleV1, Error> {
        Ok(NoteCopyScheduleV1 {
            policies: vec![[NoteCopyCellPolicyV1::Inactive; NOTE_COPY_WIDTH_V1]; TRACE_SIZE],
            sigma: (0..TRACE_SIZE)
                .map(|row| {
                    std::array::from_fn(|column| (row * NOTE_COPY_WIDTH_V1 + column + 1) as u32)
                })
                .collect(),
        })
    }
    fn profile_fixed_columns_v1(&self) -> std::result::Result<Vec<Vec<F>>, Error> {
        let mut columns = vec![Vec::with_capacity(TRACE_SIZE); self.compiled.fixed_width];
        for row in &self.compiled.fixed {
            for (column, value) in columns.iter_mut().zip(row) {
                column.push(field(*value));
            }
        }
        Ok(columns)
    }
    fn derive_profile_challenges_v1(
        &self,
        _: &mut TransparentTranscriptV1,
        _: NoteCopyChallengesV1,
    ) -> std::result::Result<(), Error> {
        Ok(())
    }
    fn build_profile_aux_columns_v1(
        &self,
        _: &[Vec<F>],
        _: &[Vec<F>],
        _: &[Vec<F>],
        _: NoteCopyChallengesV1,
        _: &(),
    ) -> std::result::Result<Vec<Vec<F>>, Error> {
        Ok(vec![])
    }
    fn profile_constraint_residues_v1(
        &self,
        current: &[F],
        next: &[F],
        _: &[F],
        _: &[F],
        fixed: &[F],
        _: NoteCopyChallengesV1,
        _: &(),
    ) -> std::result::Result<Vec<F>, Error> {
        Ok(self.compiled.residues(
            &current[NOTE_COPY_WIDTH_V1..],
            &next[NOTE_COPY_WIDTH_V1..],
            &fixed[NOTE_COPY_FIXED_WIDTH_V1..],
        ))
    }
}

#[path = "arena_carbine_stark_research_tests.rs"]
mod tests;
