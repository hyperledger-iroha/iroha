//! Test-only audits of the quotient openings a masked note profile emits.
//!
//! Every production note profile commits four quotient blocks per composition lane and
//! randomizes each block answer with three private degree-<h boundary polynomials
//! (`composition_masking`). These helpers prove genuine proofs and check, for any adapter:
//! the descriptor names the derived geometry; the opened points are distinct and fewer than
//! the boundary-polynomial coefficients; fresh proofs carry fresh block answers; tampered
//! answers are rejected; an unmasked control proof with the same statement is rejected; and
//! the public-only simulator transcript is accepted by the complete verifier in the
//! programmed oracle. They check the construction and its implementation, not the written
//! confidentiality argument, whose open items are listed in `specs/private_settlement.md`.
use super::*;
use crate::privacy_engines::apz1_rom_model::{
    self,
    history::{History, Refusal},
};
use rand::SeedableRng as _;
use rand_chacha::ChaCha12Rng;
use std::collections::BTreeSet;

/// Transport prefix reserved for the unmasked control proof that tests build.
pub(in crate::privacy_engines) const UNMASKED_CONTROL_MAGIC_V1: [u8; 4] = *b"REF1";

/// The adapter's relation and statement under the unmasked split, for control proofs only.
pub(in crate::privacy_engines) struct UnmaskedControlV1<'a, A>(
    pub(in crate::privacy_engines) &'a A,
);

impl<A: ProofManagedNoteStarkAdapterV1> ProofManagedNoteStarkAdapterV1
    for UnmaskedControlV1<'_, A>
{
    type ProfileChallenges = A::ProfileChallenges;
    fn protocol_v1(&self) -> ProofManagedNoteStarkProtocolV1 {
        let mut protocol = self.0.protocol_v1();
        protocol.parameters.proof_magic = UNMASKED_CONTROL_MAGIC_V1;
        protocol.parameters.quotient_mask_domain = None;
        protocol
    }
    fn public_input_digest_v1(&self) -> Result<PrivacyOuterDigestV1, ProofManagedNoteStarkErrorV1> {
        self.0.public_input_digest_v1()
    }
    fn trace_log2_v1(&self) -> u8 {
        self.0.trace_log2_v1()
    }
    fn base_width_v1(&self) -> usize {
        self.0.base_width_v1()
    }
    fn profile_aux_width_v1(&self) -> usize {
        self.0.profile_aux_width_v1()
    }
    fn profile_fixed_width_v1(&self) -> usize {
        self.0.profile_fixed_width_v1()
    }
    fn profile_constraint_count_v1(&self) -> usize {
        self.0.profile_constraint_count_v1()
    }
    fn copy_schedule_v1(&self) -> Result<NoteCopyScheduleV1, ProofManagedNoteStarkErrorV1> {
        self.0.copy_schedule_v1()
    }
    fn profile_fixed_columns_v1(&self) -> Result<Vec<Vec<F>>, ProofManagedNoteStarkErrorV1> {
        self.0.profile_fixed_columns_v1()
    }
    fn derive_profile_challenges_v1(
        &self,
        transcript: &mut TransparentTranscriptV1,
        copy: NoteCopyChallengesV1,
    ) -> Result<Self::ProfileChallenges, ProofManagedNoteStarkErrorV1> {
        self.0.derive_profile_challenges_v1(transcript, copy)
    }
    fn build_profile_aux_columns_v1(
        &self,
        base: &[Vec<F>],
        copy_aux: &[Vec<F>],
        fixed: &[Vec<F>],
        copy: NoteCopyChallengesV1,
        profile: &Self::ProfileChallenges,
    ) -> Result<Vec<Vec<F>>, ProofManagedNoteStarkErrorV1> {
        self.0
            .build_profile_aux_columns_v1(base, copy_aux, fixed, copy, profile)
    }
    fn profile_constraint_residues_v1(
        &self,
        base_rows: (&[F], &[F]),
        aux: &[F],
        next_aux: &[F],
        fixed: &[F],
        copy: NoteCopyChallengesV1,
        profile: &Self::ProfileChallenges,
    ) -> Result<Vec<F>, ProofManagedNoteStarkErrorV1> {
        self.0
            .profile_constraint_residues_v1(base_rows, aux, next_aux, fixed, copy, profile)
    }
}

#[test]
fn native_note_profiles_refuse_the_retired_quotient_layout() {
    use crate::privacy_engines::{ivm_private_note, pq_masp};

    let profiles = [
        ivm_private_note::stark::private_note_protocol_v1(),
        pq_masp::stark::pq_masp_protocol_v1(),
    ];
    let results = profiles.map(|mut protocol| {
        assert_eq!(protocol.validate(), Ok(()));
        // Undo exactly the two profile changes while retaining the native proof magic.
        let clause = ":quotient=adjacent-masked-monomial-blocks:blocks=4:cap=18432:stride=18294:boundary-mask=138-fp4:";
        let descriptor = core::str::from_utf8(protocol.profile_descriptor).unwrap();
        assert!(descriptor.contains(clause));
        let retired = descriptor.replace(clause, ":");
        protocol.profile_descriptor = Box::leak(retired.into_bytes().into_boxed_slice());
        protocol.parameters.quotient_mask_domain = None;
        protocol.validate()
    });
    assert_eq!(
        results,
        [
            Err(ProofManagedNoteStarkErrorV1::InvalidProfile),
            Err(ProofManagedNoteStarkErrorV1::InvalidProfile),
        ],
        "retired quotient layout under the native IPS1 and PQS1 profiles"
    );
}

/// Public quotient geometry `(cap, stride, boundary coefficients)` of a note profile.
pub(in crate::privacy_engines) fn quotient_geometry_v1<A: ProofManagedNoteStarkAdapterV1>(
    adapter: &A,
) -> (usize, usize, usize) {
    let prepared = prepare_note_profile_with_fixed_v1(adapter, false).expect("note geometry");
    let parameters = prepared.protocol.parameters;
    let cap = prepared
        .layout
        .fri_degree_cap(parameters)
        .expect("chunk cap");
    let stride = prepared
        .layout
        .composition_stride_v1(parameters)
        .expect("chunk stride");
    (cap, stride, cap - stride)
}

/// All four production note profiles bind the analyzed geometry under distinct mask domains.
#[test]
fn production_note_profiles_share_the_analyzed_quotient_geometry() {
    use crate::privacy_engines::{
        atomic_private_settlement, ivm_private_note, pq_masp, private_swap,
    };
    let profiles = [
        ("IPS1", ivm_private_note::stark::private_note_protocol_v1()),
        ("PQS1", pq_masp::stark::pq_masp_protocol_v1()),
        (
            "APZ1",
            atomic_private_settlement::stark::settlement_protocol_v1(),
        ),
        ("APX1", private_swap::private_swap_stark_protocol_v1()),
    ];
    let clause = masked_quotient_descriptor_clause_v1(4, 18_432, 18_294);
    let mut mask_domains = BTreeSet::new();
    for (magic, protocol) in profiles {
        let parameters = protocol.parameters;
        assert_eq!(&parameters.proof_magic, magic.as_bytes());
        assert_eq!(protocol.validate(), Ok(()), "{magic}");
        assert_eq!(
            protocol.masked_quotient_geometry_v1(),
            Ok((18_432, 18_294, 138)),
            "{magic}"
        );
        assert_eq!(
            (
                parameters.security_lanes,
                parameters.query_count,
                parameters.blowup_log2,
                parameters.terminal_log2,
                parameters.terminal_degree_bound,
                parameters.composition_degree_chunks,
                parameters.minimum_trace_log2,
                parameters.maximum_trace_log2,
                protocol.maximum_constraint_degree,
            ),
            (1, 136, 3, 10, 143, 4, 14, 14, 4),
            "{magic}"
        );
        assert!(
            protocol
                .profile_descriptor
                .windows(clause.len())
                .any(|window| window == clause.as_bytes()),
            "{magic} names the geometry"
        );
        assert!(
            mask_domains.insert(parameters.quotient_mask_domain.expect("masked")),
            "{magic} draws masks under its own domain"
        );
    }
}

/// The same geometry clause appears in every current profile. It cannot by itself
/// identify a relation, its prover randomness domain, or its verification transcript.
#[test]
fn native_note_profiles_refuse_substitution_under_identical_geometry() {
    use crate::privacy_engines::{
        atomic_private_settlement, ivm_private_note, pq_masp, private_swap,
    };
    let profiles = [
        ivm_private_note::stark::private_note_protocol_v1(),
        pq_masp::stark::pq_masp_protocol_v1(),
        atomic_private_settlement::stark::settlement_protocol_v1(),
        private_swap::private_swap_stark_protocol_v1(),
    ];
    for (index, profile) in profiles.iter().copied().enumerate() {
        let other = profiles[(index + 1) % profiles.len()];
        let refused = |changed: ProofManagedNoteStarkProtocolV1| {
            assert_eq!(
                changed.validate(),
                Err(ProofManagedNoteStarkErrorV1::InvalidProfile)
            );
        };
        let mut changed = profile;
        changed.parameters.quotient_mask_domain = other.parameters.quotient_mask_domain;
        refused(changed);
        let mut changed = profile;
        changed.profile_descriptor = other.profile_descriptor;
        refused(changed);
        let mut changed = profile;
        changed.domains = other.domains;
        refused(changed);
        let mut changed = profile;
        changed.parameters.proof_magic = *b"BAD1";
        refused(changed);
        let mut changed = profile;
        changed.parameters.proof_version += 1;
        refused(changed);
        let mut changed = profile;
        changed.parameters.maximum_proof_bytes -= 1;
        refused(changed);
    }
}

/// Assert that the profile selects boundary masks and its descriptor names their geometry.
pub(in crate::privacy_engines) fn assert_descriptor_names_masked_geometry_v1<
    A: ProofManagedNoteStarkAdapterV1,
>(
    adapter: &A,
) {
    let protocol = adapter.protocol_v1();
    assert!(
        protocol.parameters.masked_note_quotient_v1(),
        "a note profile must select boundary masks"
    );
    let (cap, stride, masks) = quotient_geometry_v1(adapter);
    let clause = format!(
        ":quotient=adjacent-masked-monomial-blocks:blocks={}:cap={cap}:stride={stride}:boundary-mask={masks}-fp4:",
        protocol.parameters.composition_degree_chunks
    );
    let descriptor = core::str::from_utf8(protocol.profile_descriptor).expect("ASCII descriptor");
    assert!(
        descriptor.contains(&clause),
        "the descriptor does not contain `{clause}`"
    );
}

fn prove_v1<A: ProofManagedNoteStarkAdapterV1>(
    adapter: &A,
    base_columns: &[Vec<F>],
    seed: u64,
) -> Vec<u8> {
    let mut rng = ChaCha12Rng::seed_from_u64(seed);
    prove_proof_managed_note_stark_v1_with_rng(adapter, base_columns, &mut rng)
        .expect("genuine proof candidate")
        .verify_into_bytes_v1(adapter)
        .expect("the proof verifies under its producing profile")
}

/// Check the emitted quotient openings of genuine proofs for one masked note profile.
///
/// Two proofs from different seeds must answer the last block, which is identically zero
/// without masks, with nonzero and different values. A tampered query answer must fail
/// Merkle authentication and the verifier's composition check; a tampered DEEP answer must
/// change the transcript. A real unmasked control proof of the same statement passes
/// authentication under this profile and is rejected when the DEEP answers recompose at the
/// masked stride.
pub(in crate::privacy_engines) fn assert_masked_quotient_openings_v1<
    A: ProofManagedNoteStarkAdapterV1,
>(
    adapter: &A,
    base_columns: &[Vec<F>],
) {
    let prepared = prepare_note_profile_with_fixed_v1(adapter, false).expect("note geometry");
    let parameters = prepared.protocol.parameters;
    let domains = prepared.protocol.domains;
    let layout = &prepared.layout;
    let (_, stride, masks) = quotient_geometry_v1(adapter);
    assert!(parameters.masked_note_quotient_v1());
    let verify = |bytes: &[u8]| verify_proof_managed_note_stark_v1(adapter, bytes);
    let decode = |bytes: &[u8]| {
        aggregate::decode_proof_with_deep_v1(bytes, parameters, layout).expect("exact proof wire")
    };
    let encode = |proof: &aggregate::AggregateStarkProofV1,
                  deep: &aggregate::AggregateDeepProofV1| {
        aggregate::encode_proof_with_deep_v1(proof, deep, parameters, layout).expect("encode")
    };
    let authenticate = |proof: &aggregate::AggregateStarkProofV1| {
        let indices = proof
            .queries
            .iter()
            .map(|query| usize::try_from(query.index).expect("query index"))
            .collect::<Vec<_>>();
        aggregate::verify_all_merkle_openings_v1(proof, parameters, &domains, layout, &indices)
    };
    let last_block = |proof: &aggregate::AggregateStarkProofV1| {
        proof
            .queries
            .iter()
            .map(|query| query.composition_values[0][3])
            .collect::<Vec<_>>()
    };

    let first = prove_v1(adapter, base_columns, 741);
    let second = prove_v1(adapter, base_columns, 742);
    let (mut proof, mut deep) = decode(&first);
    let (other, other_deep) = decode(&second);

    // Public lengths and shapes are fixed. The four private commitments,
    // FRI layers, terminal and DEEP openings must be independently fresh.
    assert_eq!(first.len(), second.len());
    assert_eq!(proof.queries.len(), other.queries.len());
    assert!(proof.trace_groups[0].base_root != other.trace_groups[0].base_root);
    assert!(proof.trace_groups[0].aux_root != other.trace_groups[0].aux_root);
    assert!(proof.composition_roots != other.composition_roots);
    assert!(proof.fri_mask_roots != other.fri_mask_roots);
    assert!(proof.fri_lanes[0].roots != other.fri_lanes[0].roots);
    assert_eq!(proof.fri_lanes[0].terminal_values.len(), 1024);
    assert!(proof.fri_lanes[0].terminal_values != other.fri_lanes[0].terminal_values);
    assert!(deep.trace_groups != other_deep.trace_groups);
    // Reusing the same public statement does not authorize mixing transcripts.
    assert!(verify(&encode(&proof, &other_deep)).is_err());
    let mut rebound = proof.clone();
    rebound.fri_lanes[0]
        .terminal_values
        .clone_from(&other.fri_lanes[0].terminal_values);
    assert!(verify(&encode(&rebound, &deep)).is_err());
    drop(rebound);

    // The opened points are distinct: distinct coset positions and one DEEP point off the
    // coset. There are fewer of them than coefficients in each boundary polynomial.
    let positions = proof
        .queries
        .iter()
        .map(|query| query.index)
        .collect::<BTreeSet<_>>();
    assert_eq!(positions.len(), parameters.query_count);
    let (deep_point, _, _) = fixed_query_audit::replay_deep_challenges_v1(adapter, &proof);
    let coset = layout.common_lde_size() as u128;
    assert_ne!(deep_point, E::ZERO);
    assert_ne!(
        deep_point.pow(coset),
        E::from_base(F(GOLDILOCKS_GENERATOR_V1).pow(coset)),
        "the DEEP point lies off the evaluation coset"
    );
    assert!(parameters.query_count + PROOF_MANAGED_NOTE_DEEP_QUERY_COUNT_V1 < masks);
    // The masked blocks still cover every coefficient the degree bound admits.
    let quotient_coefficients = usize::from(prepared.protocol.maximum_constraint_degree)
        * (prepared.trace_size + PROOF_MANAGED_NOTE_MASK_DEGREE_V1)
        - prepared.trace_size
        + 1;
    assert!(quotient_coefficients <= stride * parameters.composition_degree_chunks);

    // Fresh masks: the last block carries nonzero answers that change with the seed.
    assert!(last_block(&proof).iter().any(|answer| *answer != [0; 4]));
    assert_ne!(last_block(&proof), last_block(&other));
    assert_ne!(deep.composition_values[0][3], [0; 4]);
    for block in 0..parameters.composition_degree_chunks {
        assert_ne!(
            deep.composition_values[0][block],
            other_deep.composition_values[0][block]
        );
    }

    // Query answers are authenticated against the committed composition root.
    let alter = |word: u64| u64::from(word == 0);
    for block in [0, 3] {
        let original = proof.queries[0].composition_values[0][block][0];
        proof.queries[0].composition_values[0][block][0] = alter(original);
        assert_eq!(
            authenticate(&proof),
            Err(aggregate::AggregateStarkErrorV1::ConstraintOpening)
        );
        assert_eq!(
            verify(&encode(&proof, &deep)),
            Err(ProofManagedNoteStarkErrorV1::Composition)
        );
        proof.queries[0].composition_values[0][block][0] = original;
    }
    // DEEP answers are absorbed before batching, grinding and query selection.
    deep.composition_values[0][3][0] = alter(deep.composition_values[0][3][0]);
    assert_eq!(
        verify(&encode(&proof, &deep)),
        Err(ProofManagedNoteStarkErrorV1::Transcript)
    );

    // A real unmasked control proof with the same statement and transcript labels; only its
    // four-byte transport prefix differs.
    let control = UnmaskedControlV1(adapter);
    let mut unmasked = prove_v1(&control, base_columns, 741);
    unmasked[..4].copy_from_slice(&parameters.proof_magic);
    let (control_proof, control_deep) = decode(&unmasked);
    assert!(
        last_block(&control_proof)
            .iter()
            .all(|answer| *answer == [0; 4])
    );
    assert_eq!(control_deep.composition_values[0][3], [0; 4]);
    authenticate(&control_proof).expect("the control passes Merkle authentication");
    let (control_point, _, _) =
        fixed_query_audit::replay_deep_challenges_v1(&control, &control_proof);
    let (masked_point, _, _) =
        fixed_query_audit::replay_deep_challenges_v1(adapter, &control_proof);
    assert_eq!(
        control_point, masked_point,
        "both profiles replay one DEEP point"
    );
    let chunks = aggregate::canonical_fp4_fields_v1(
        &control_deep.composition_values[0],
        parameters.composition_degree_chunks,
    )
    .expect("canonical control DEEP answers");
    let recompose = |profile| {
        aggregate::recompose_deep_composition_value_v1(&chunks, masked_point, profile, layout)
            .expect("recomposition")
    };
    // The control's self-verification established that its own recomposition equals the AIR
    // quotient at this point, so the masked stride gives a different value.
    assert_ne!(
        recompose(control.protocol_v1().parameters),
        recompose(parameters)
    );
    assert_eq!(
        verify(&unmasked),
        Err(ProofManagedNoteStarkErrorV1::Composition)
    );
}

/// Replay the public-only simulator against the complete verifier of one note profile.
///
/// The simulator sees only the public statement. Its transcript must be rejected under the
/// fixed hash, accepted in the programmed classical oracle, and an altered opening must
/// still be rejected there. Hold the oracle across both proofs and the fixed-hash controls.
pub(in crate::privacy_engines) fn assert_public_only_simulation_v1<
    A: ProofManagedNoteStarkAdapterV1,
>(
    adapter: &A,
    label: &str,
) {
    assert_public_only_simulation_with_verifier_v1(adapter, label, |bytes| {
        verify_proof_managed_note_stark_v1(adapter, bytes)
    });
}

/// Run the same repeated-use checks through a profile's public verification facade.
pub(in crate::privacy_engines) fn assert_public_only_simulation_with_verifier_v1<
    A: ProofManagedNoteStarkAdapterV1,
    Error: core::fmt::Debug,
>(
    adapter: &A,
    label: &str,
    verify: impl Fn(&[u8]) -> Result<(), Error>,
) {
    let mut session = apz1_rom_model::Experiment::begin();
    let prepared = prepare_note_profile_with_fixed_v1(adapter, false).expect("note geometry");
    let parameters = prepared.protocol.parameters;
    let layout = &prepared.layout;
    let expected_bytes = aggregate::maximum_encoded_proof_with_deep_bytes_v1(parameters, layout)
        .expect("fixed wire length");
    let mut previous: Option<Vec<u8>> = None;
    let mut history = Vec::new();
    // An aborted attempt spends its own slot. The two completed attempts
    // use one oracle and share one observer budget of six queries.
    let mut oracle = History::new(3, 6);
    assert_eq!(oracle.attempt(None), Err(Refusal::Aborted));
    // The funded APZ1 statement includes a fresh hybrid capsule, so a fixed
    // seed identifies a transcript only together with its public input.
    let public_digest = hex::encode(adapter.public_input_digest_v1().unwrap().to_bytes());
    for seed in [19_u8, 91_u8] {
        let (encoded, programs) = super::apz1_simulator::simulate(adapter, [seed; 32]);
        if previous.is_none() {
            // Repeat the first simulation locally, without issuing a second
            // oracle response or consuming another observer attempt.
            let (again, roots) = super::apz1_simulator::simulate(adapter, [seed; 32]);
            assert!(encoded == again, "fixed public input must replay exactly");
            assert!(
                programs == roots,
                "programmed compressions must replay exactly"
            );
        }
        assert_eq!(encoded.len(), expected_bytes);
        assert!(
            verify(&encoded).is_err(),
            "the fixed hash must reject the simulated transcript"
        );
        let (mut altered, deep) =
            aggregate::decode_proof_with_deep_v1(&encoded, parameters, layout).expect("wire");
        // Select a query using the previous public proof, preserving the two
        // independently seeded transcripts. No witness is supplied to the model.
        let index = previous.as_ref().map_or(0, |prev| {
            let digest = <sha2::Sha256 as sha2::Digest>::digest(prev);
            usize::from(digest[0]) % altered.queries.len()
        });
        let word = &mut altered.queries[index].fri_mask_values[0][0];
        *word = u64::from(*word == 0);
        let altered = aggregate::encode_proof_with_deep_v1(&altered, &deep, parameters, layout)
            .expect("encode");
        if let Some(prev) = &previous {
            assert!(encoded.as_slice() != prev.as_slice());
            let touched = session.with_fixture(programs.clone(), || {
                assert!(
                    verify(prev).is_err(),
                    "second fixture cannot open first proof"
                );
            });
            assert_eq!(touched, 0);
        }
        // Check the same proposed programming in a separate negative
        // experiment where one input had already been queried. This is a
        // forced collision, not an observer predicting a hidden preimage.
        assert_eq!(programs.len(), 4);
        let roots: [_; 4] = std::array::from_fn(|i| (programs[i].key(), programs[i].value));
        let mut prequeried = oracle.clone();
        let entry = &programs[index % roots.len()];
        let natural = || {
            crate::privacy_engines::transparent_stark::privacy_outer_merkle_node_v1(
                entry.context,
                &entry.role,
                entry.level,
                0,
                entry.left,
                entry.right,
            )
            .unwrap()
        };
        let public = prequeried.query(entry.key(), natural).unwrap();
        assert_eq!(
            prequeried.attempt(Some(roots.clone())),
            Err(Refusal::Collision)
        );
        assert_eq!(prequeried.query(entry.key(), || unreachable!()), Ok(public));

        oracle.attempt(Some(roots)).unwrap();
        for observed in [entry, history.first().unwrap_or(entry), &programs[3]] {
            assert_eq!(
                oracle.query(observed.key(), || panic!(
                    "an emitted opening must retain its public answer"
                )),
                Ok(observed.value),
            );
        }
        history.extend(programs);
        let touched = session.with_fixture(history.clone(), || {
            verify(&encoded).expect("complete verifier in the programmed oracle");
            if let Some(prev) = &previous {
                verify(prev).expect("first proof remains valid after the second");
            }
        });
        assert_eq!(touched, history.len());
        session.with_fixture(history.clone(), || assert!(verify(&altered).is_err()));
        assert!(verify(&encoded).is_err());
        let sha256 = hex::encode(<sha2::Sha256 as sha2::Digest>::digest(&encoded));
        eprintln!(
            "{label} full verifier: public-only simulation seed={seed}, statement={public_digest}, {} bytes, sha256={sha256}, {touched} distinct oracle inputs; model accepted, fixed hash and altered opening rejected",
            encoded.len()
        );
        previous = Some(encoded);
    }
    assert_eq!(oracle.attempt(None), Err(Refusal::Attempts));
    assert_eq!(
        oracle.query(history[0].key(), || unreachable!()),
        Err(Refusal::Queries)
    );
}
