//! APX1 proof geometry, transcript binding and public prover/verifier entry points.

use super::{
    air::{self, BASE, EXTRA_FIXED, SIZE},
    ledger::ResolvedPrivateSwapStatementV1,
    relation::*,
};
use crate::privacy_engines::prover_randomness::HealthCheckedTryCryptoRngV1;
use crate::privacy_engines::{
    aggregate_stark as aggregate,
    atomic_private_settlement::stark::SETTLEMENT_PARAMETERS_V1,
    ivm_private_note::{
        PRIVATE_NOTE_BASE_WIDTH_V1, PRIVATE_NOTE_PROFILE_CONSTRAINT_DEGREE_V1,
        PrivateNoteStarkRelationV1,
        stark::{PRIVATE_NOTE_PROFILE_CONSTRAINT_COUNT_V1, PRIVATE_NOTE_PROFILE_FIXED_WIDTH_V1},
    },
    proof_managed_note_stark::*,
    transparent_stark::{
        GoldilocksFieldV1 as F, PrivacyOuterDigestV1, TransparentStarkDigestContextV1,
        TransparentTranscriptV1, privacy_outer_digest_frame_v1,
    },
};
use iroha_data_model::privacy::PrivacyRuntimeProtocolIdV1;
use rand::TryCryptoRng;
use std::sync::OnceLock;

const DESCRIPTOR: &[u8] = concat!(
    "iroha:private-swap:APX1:v1:LadderV1:depth6:K4:public-visit-schedule",
    ":notes=ivm-private-note-commitment-v1:order=private-swap-order-v1:order-expiry=public-u64be",
    ":pool=sha256-u128be-base-quote-blind:node=u8-level-from-leaves",
    ":price=geometric-floor28-public-P-over-10^28:reciprocal-for-negative-id",
    ":radix65536:carry=3-bytes:euclidean-oracle-operands-cancel-powers-of-ten:floor-and-ceil",
    ":inverse=strict-and-liquid:no-trade-preserves-blind:full-fill",
    ":base557:profile-aux1:profile-fixed134:profile-constraints1377:trace16384:degree4",
    ":quotient=adjacent-masked-monomial-blocks:blocks=4:cap=18432:stride=18294:boundary-mask=138-fp4",
    ":public-input=sha3-384-fixed-width-statement-v1:expiry-height-u64be-after-intent",
)
.as_bytes();
const PARAMETERS: aggregate::AggregateStarkParametersV1 = aggregate::AggregateStarkParametersV1 {
    proof_magic: *b"APX1",
    quotient_mask_domain: Some(b"iroha.privacy.private-swap.quotient-boundary-masks.v1"),
    maximum_base_columns_per_instance: BASE,
    ..SETTLEMENT_PARAMETERS_V1
};
const SWAP_DOMAINS: aggregate::AggregateStarkDomainsV1 = aggregate::AggregateStarkDomainsV1 {
    digest_context: TransparentStarkDigestContextV1::new(
        PrivacyRuntimeProtocolIdV1::IrohaIvmPrivateNoteStarkV1,
        b"private-swap-masked-quotient-stark-profile-v1",
    ),
    base_leaf: b"private-swap-stark-base-leaf-v1",
    base_node: b"private-swap-stark-base-node-v1",
    aux_leaf: b"private-swap-stark-aux-leaf-v1",
    aux_node: b"private-swap-stark-aux-node-v1",
    composition_leaf: b"private-swap-stark-composition-leaf-v1",
    composition_node: b"private-swap-stark-composition-node-v1",
    fri_leaf: b"private-swap-stark-fri-leaf-v1",
    fri_node: b"private-swap-stark-fri-node-v1",
    layout_label: b"private-swap-stark-layout-v1",
    base_root_label: b"private-swap-stark-base-root-v1",
    aux_root_label: b"private-swap-stark-aux-root-v1",
    composition_root_label: b"private-swap-stark-composition-root-v1",
    fri_root_label: b"private-swap-stark-fri-root-v1",
    fri_beta_label: b"private-swap-stark-fri-beta-v1",
    query_seed: b"private-swap-stark-query-seed-v1",
};

pub(in crate::privacy_engines) fn protocol() -> ProofManagedNoteStarkProtocolV1 {
    ProofManagedNoteStarkProtocolV1 {
        parameters: PARAMETERS,
        domains: SWAP_DOMAINS,
        maximum_constraint_degree: PRIVATE_NOTE_PROFILE_CONSTRAINT_DEGREE_V1,
        profile_binding_label: b"private-swap-masked-quotient-stark-profile-v1",
        profile_descriptor: DESCRIPTOR,
        relation_layout_domain: b"private-swap-stark-relation-layout-v1",
    }
}

type Error = ProofManagedNoteStarkErrorV1;
type Fixed = (NoteCopyScheduleV1, Vec<Vec<F>>);
struct Adapter<'a> {
    statement: &'a PrivateSwapStatementV1,
    fixed: OnceLock<Result<Fixed, Error>>,
}
impl<'a> Adapter<'a> {
    fn new(statement: &'a PrivateSwapStatementV1) -> Self {
        Self {
            statement,
            fixed: OnceLock::new(),
        }
    }
    fn fixed(&self) -> Result<&Fixed, Error> {
        self.fixed
            .get_or_init(|| {
                let compiled = air::compile(self.statement, None)?;
                let columns = compiled.fixed_columns()?;
                Ok((compiled.schedule, columns))
            })
            .as_ref()
            .map_err(|e| *e)
    }
}

impl ProofManagedNoteStarkAdapterV1 for Adapter<'_> {
    type ProfileChallenges = ();
    fn protocol_v1(&self) -> ProofManagedNoteStarkProtocolV1 {
        protocol()
    }
    fn public_input_digest_v1(&self) -> Result<PrivacyOuterDigestV1, Error> {
        public_input_digest_v1(self.statement)
    }
    fn trace_log2_v1(&self) -> u8 {
        14
    }
    fn base_width_v1(&self) -> usize {
        BASE
    }
    fn profile_aux_width_v1(&self) -> usize {
        1
    }
    fn profile_fixed_width_v1(&self) -> usize {
        PRIVATE_NOTE_PROFILE_FIXED_WIDTH_V1 + EXTRA_FIXED
    }
    fn profile_constraint_count_v1(&self) -> usize {
        PRIVATE_NOTE_PROFILE_CONSTRAINT_COUNT_V1 + 2
    }
    fn copy_schedule_v1(&self) -> Result<NoteCopyScheduleV1, Error> {
        Ok(self.fixed()?.0.clone())
    }
    fn profile_fixed_columns_v1(&self) -> Result<Vec<Vec<F>>, Error> {
        Ok(self.fixed()?.1.clone())
    }
    fn derive_profile_challenges_v1(
        &self,
        _: &mut TransparentTranscriptV1,
        _: NoteCopyChallengesV1,
    ) -> Result<(), Error> {
        Ok(())
    }
    fn build_profile_aux_columns_v1(
        &self,
        _: &[Vec<F>],
        _: &[Vec<F>],
        _: &[Vec<F>],
        _: NoteCopyChallengesV1,
        _: &(),
    ) -> Result<Vec<Vec<F>>, Error> {
        Ok(vec![vec![F::ZERO; SIZE]])
    }
    fn profile_constraint_residues_v1(
        &self,
        (current, next): (&[F], &[F]),
        aux: &[F],
        next_aux: &[F],
        fixed: &[F],
        _: NoteCopyChallengesV1,
        _: &(),
    ) -> Result<Vec<F>, Error> {
        let split = NOTE_COPY_FIXED_WIDTH_V1 + PRIVATE_NOTE_PROFILE_FIXED_WIDTH_V1;
        if current.len() != BASE || next.len() != BASE || fixed.len() != split + EXTRA_FIXED {
            return Err(Error::InvalidTrace);
        }
        let mut residues = PrivateNoteStarkRelationV1::constraint_residues_v1(
            &current[..PRIVATE_NOTE_BASE_WIDTH_V1],
            &next[..PRIVATE_NOTE_BASE_WIDTH_V1],
            aux,
            next_aux,
            &fixed[..split],
        )?;
        debug_assert!(residues.capacity() >= self.profile_constraint_count_v1());
        let gate = &fixed[split..];
        residues.push(arithmetic_residue(current, next, gate));
        // A partial equation sum is used only on continuation rows.
        residues.push(F::ONE.sub(gate[8]).mul(current[air::ACC]));
        Ok(residues)
    }
}

/// The outer SHA3-384 frame of the descriptor and the fixed-width statement
/// transcript. The prover's and the verifier's transcripts absorb this value.
fn public_input_digest_v1(
    statement: &PrivateSwapStatementV1,
) -> Result<PrivacyOuterDigestV1, Error> {
    statement.validate().map_err(|_| Error::InvalidProfile)?;
    privacy_outer_digest_frame_v1(
        SWAP_DOMAINS.digest_context,
        b"private-swap-stark-public-input-v1",
        b"statement-binding",
        0,
        0,
        0,
        &[DESCRIPTOR, &statement.transcript_bytes()],
    )
    .map_err(|_| Error::Internal)
}

/// The 48-byte public-input digest `S` that an APX1 proof for this statement binds.
///
/// It is the value the proof transcript absorbs, computed by the same function.
///
/// # Errors
/// Rejects a statement that does not validate.
pub fn private_swap_statement_digest_v1(
    resolved: &ResolvedPrivateSwapStatementV1,
) -> Result<[u8; 48], ProofManagedNoteStarkErrorV1> {
    public_input_digest_v1(resolved.statement()).map(PrivacyOuterDigestV1::to_bytes)
}

/// The exact accepted APX1 proof length for a resolved statement.
///
/// The encoder pads every proof with zero bytes to the profile's fixed maximum
/// and the decoder refuses any other length or a nonzero padding byte. The
/// trace domain and widths are the same for every statement, so the bound is
/// one constant for all APX1 statements.
///
/// # Errors
/// Rejects an invalid profile.
pub fn private_swap_proof_wire_bound_v1(
    resolved: &ResolvedPrivateSwapStatementV1,
) -> Result<usize, ProofManagedNoteStarkErrorV1> {
    proof_managed_note_stark_wire_bytes_v1(&Adapter::new(resolved.statement()))
}

/// Linear equation across adjacent rows or a one-byte selection.
/// A row has only one gate kind in the verifier's fixed topology.
pub(super) fn arithmetic_residue(current: &[F], next: &[F], fixed: &[F]) -> F {
    let dot = fixed[..8]
        .iter()
        .zip(current)
        .fold(F::ZERO, |sum, (&c, &x)| sum.add(c.mul(x)));
    let selection = current[0]
        .mul(current[1].sub(current[2]))
        .add(current[2])
        .sub(current[3]);
    dot.add(fixed[8].mul(current[air::ACC]))
        .sub(fixed[9].mul(next[air::ACC]))
        .add(fixed[10].mul(selection))
}

pub(super) fn construct_v1<R: TryCryptoRng + ?Sized>(
    statement: &PrivateSwapStatementV1,
    witness: &PrivateSwapWitnessV1,
    rng: &mut R,
) -> Result<ProofManagedNoteCandidateV1, Error> {
    check_private_swap_relation_v1(statement, witness).map_err(|_| Error::InvalidTrace)?;
    let base = air::compile(statement, Some(witness))?.columns();
    let mut checked = HealthCheckedTryCryptoRngV1::new(rng).map_err(|_| Error::Randomness)?;
    prove_proof_managed_note_stark_v1_with_rng(&Adapter::new(statement), &base, &mut checked)
}
pub(super) fn release_v1(
    statement: &PrivateSwapStatementV1,
    candidate: ProofManagedNoteCandidateV1,
) -> Result<Vec<u8>, Error> {
    candidate.verify_into_bytes_v1(&Adapter::new(statement))
}

/// Prove the exact swap with the caller's private randomness and verify the encoded proof.
///
/// # Errors
/// Rejects invalid statements, witnesses, randomness and failed proof construction.
pub fn prove_private_swap_stark_v1_with_rng<R: TryCryptoRng + ?Sized>(
    resolved: &ResolvedPrivateSwapStatementV1,
    witness: &PrivateSwapWitnessV1,
    rng: &mut R,
) -> Result<Vec<u8>, ProofManagedNoteStarkErrorV1> {
    let statement = resolved.statement();
    release_v1(statement, construct_v1(statement, witness, rng)?)
}

/// Verify an APX1 proof using only the resolved public statement and the compiled profile.
///
/// # Errors
/// Rejects a wire of any length other than [`private_swap_proof_wire_bound_v1`],
/// malformed proofs and failed verification equations.
pub fn verify_private_swap_stark_v1(
    resolved: &ResolvedPrivateSwapStatementV1,
    proof: &[u8],
) -> Result<(), ProofManagedNoteStarkErrorV1> {
    verify_proof_managed_note_stark_v1(&Adapter::new(resolved.statement()), proof)
}

#[test]
#[ignore = "programmable-oracle privacy experiment for the two public swap schedules"]
fn apx1_full_transcript_model_replay() {
    use super::{ledger, relation};
    use iroha_private_swap_math::Direction;

    for (direction, visits, label) in [
        (Direction::BaseIn, PROFILE_MAX_VISITS_V1, "APX1 base in"),
        (Direction::QuoteIn, 1, "APX1 quote in"),
    ] {
        let (statement, _) = relation::tests::fixture_v1(direction, visits);
        let (input, config) = ledger::tests::ledger_inputs_v1(&statement);
        let resolved = ledger::resolve_private_swap_statement_v1(&input, &config)
            .expect("ledger resolves the public swap");
        let adapter = Adapter::new(resolved.statement());
        quotient_mask_audit::assert_public_only_simulation_with_verifier_v1(
            &adapter,
            label,
            |bytes| {
                assert_eq!(bytes.len(), 2_529_520);
                verify_private_swap_stark_v1(&resolved, bytes)
            },
        );
    }
}

#[cfg(test)]
pub(super) fn trace_rows_v1(
    s: &PrivateSwapStatementV1,
    w: &PrivateSwapWitnessV1,
) -> Result<usize, Error> {
    Ok(air::compile(s, Some(w))?.counts.values().sum())
}

#[cfg(test)]
pub(super) fn check_trace_v1(
    s: &PrivateSwapStatementV1,
    w: &PrivateSwapWitnessV1,
) -> Result<(), Error> {
    // Exercise the polynomial evaluator independently of the native preflight.
    let compiled = air::compile(s, Some(w))?;
    let public = Adapter::new(s);
    let fixed = public.fixed()?;
    let mut fixed_columns = fixed.0.fixed_columns_v1(SIZE)?;
    fixed_columns.extend(fixed.1.iter().cloned());
    let challenges = NoteCopyChallengesV1 {
        lanes: core::array::from_fn(|i| NoteCopyLaneChallengesV1 {
            beta: F(41 + i as u64),
            gamma: F(127 + i as u64),
        }),
    };
    let mut aux =
        build_note_copy_aux_columns_v1(&compiled.columns(), &fixed_columns, challenges, SIZE)?;
    aux.push(vec![F::ZERO; SIZE]);
    let mut current_aux = vec![F::ZERO; aux.len()];
    let mut next_aux = current_aux.clone();
    let mut policy = vec![F::ZERO; fixed_columns.len()];
    for r in 0..SIZE {
        let n = (r + 1) % SIZE;
        for (i, column) in aux.iter().enumerate() {
            current_aux[i] = column[r];
            next_aux[i] = column[n];
        }
        for (i, column) in fixed_columns.iter().enumerate() {
            policy[i] = column[r];
        }
        let base = (&compiled.rows[r][..], &compiled.rows[n][..]);
        let copy =
            note_copy_constraint_residues_v1(base.0, &current_aux, &next_aux, &policy, challenges)?;
        let relation = public.profile_constraint_residues_v1(
            base,
            &current_aux,
            &next_aux,
            &policy,
            challenges,
            &(),
        )?;
        if copy.iter().chain(&relation).any(|f| *f != F::ZERO) {
            return Err(Error::Constraint);
        }
    }
    Ok(())
}

#[cfg(test)]
pub(super) fn geometry_v1(
    s: &PrivateSwapStatementV1,
    w: &PrivateSwapWitnessV1,
) -> Result<String, Error> {
    let a = Adapter::new(s);
    let compiled = air::compile(s, Some(w))?;
    let counts = compiled.counts;
    let ar = compiled.arithmetic_rows;
    let total: usize = counts.values().sum();
    let hash_rows: usize = ["notes", "order", "bin leaves", "Merkle nodes"]
        .iter()
        .map(|name| counts[name])
        .sum();
    let other_equations = total - hash_rows - ar.product - ar.subtraction - ar.equality - ar.select;
    Ok(format!(
        "rows={} domain={} base={} aux={} fixed={} constraints={} degree={} breakdown={counts:?} arithmetic_primitives=[multiply_add={}, subtraction_or_comparison={}, select={}, byte_equality={}, other_equations={other_equations}] inclusive_gadgets=[euclidean_division={}, minimum={}]",
        total,
        SIZE,
        BASE,
        a.profile_aux_width_v1() + NOTE_COPY_AUX_WIDTH_V1,
        a.profile_fixed_width_v1() + NOTE_COPY_FIXED_WIDTH_V1,
        a.profile_constraint_count_v1() + NOTE_COPY_CONSTRAINT_COUNT_V1,
        protocol().maximum_constraint_degree,
        ar.product,
        ar.subtraction,
        ar.select,
        ar.equality,
        ar.division_inclusive,
        ar.minimum_inclusive,
    ))
}

#[cfg(test)]
#[test]
fn swap_row_has_space_for_both_extra_constraints_in_order() {
    use iroha_private_swap_math::Direction;
    let (statement, _) = super::relation::tests::fixture_v1(Direction::BaseIn, 1);
    let adapter = Adapter::new(&statement);
    let challenges = NoteCopyChallengesV1 {
        lanes: [NoteCopyLaneChallengesV1 {
            beta: F(73),
            gamma: F(433),
        }; NOTE_COPY_LANES_V1],
    };
    let mut base = [F::ZERO; BASE];
    base[air::ACC] = F(7);
    let aux = vec![F::ZERO; NOTE_COPY_AUX_WIDTH_V1 + adapter.profile_aux_width_v1()];
    let mut fixed = vec![F::ZERO; NOTE_COPY_FIXED_WIDTH_V1 + adapter.profile_fixed_width_v1()];
    let split = NOTE_COPY_FIXED_WIDTH_V1 + PRIVATE_NOTE_PROFILE_FIXED_WIDTH_V1;
    fixed[split + 8] = F(3);
    let note = &base[..PRIVATE_NOTE_BASE_WIDTH_V1];
    let prefix =
        PrivateNoteStarkRelationV1::constraint_residues_v1(note, note, &aux, &aux, &fixed[..split])
            .expect("ordinary note residues");
    assert_eq!(prefix.len(), PRIVATE_NOTE_PROFILE_CONSTRAINT_COUNT_V1);
    assert!(prefix.capacity() >= adapter.profile_constraint_count_v1());
    let residues = adapter
        .profile_constraint_residues_v1((&base, &base), &aux, &aux, &fixed, challenges, &())
        .expect("price residues");
    assert_eq!(residues.len(), adapter.profile_constraint_count_v1());
    assert_eq!(&residues[..prefix.len()], prefix.as_slice());
    assert_eq!(&residues[prefix.len()..], &[F(21), F::ZERO.sub(F(14))]);
}

#[cfg(test)]
#[test]
fn declared_degree_matches_all_swap_and_copy_constraints() {
    use iroha_private_swap_math::Direction;
    let (statement, _) = super::relation::tests::fixture_v1(Direction::BaseIn, 1);
    let adapter = Adapter::new(&statement);
    let challenges = NoteCopyChallengesV1 {
        lanes: core::array::from_fn(|i| NoteCopyLaneChallengesV1 {
            beta: F(73 + i as u64),
            gamma: F(433 + i as u64),
        }),
    };
    let aux = NOTE_COPY_AUX_WIDTH_V1 + adapter.profile_aux_width_v1();
    let fixed = NOTE_COPY_FIXED_WIDTH_V1 + adapter.profile_fixed_width_v1();
    let degree = protocol().maximum_constraint_degree;
    let measured = degree_audit::measured_maximum_affine_degree_v1(
        [0xA7; 32],
        [BASE, BASE, aux, aux, fixed],
        21,
        degree,
        |base, next, aux, next_aux, fixed| {
            let mut residues =
                note_copy_constraint_residues_v1(base, aux, next_aux, fixed, challenges)?;
            residues.extend(adapter.profile_constraint_residues_v1(
                (base, next),
                aux,
                next_aux,
                fixed,
                challenges,
                &(),
            )?);
            Ok::<_, Error>(residues)
        },
    );
    assert_eq!(measured, usize::from(degree));
}
