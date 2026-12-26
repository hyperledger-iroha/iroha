//! Hard original proof checks and exact Archive context proposals.
//!
//! These checks authenticate predecessor and Q proofs, but incoming result bits,
//! decoded fields and object semantics still require every compiled A owner.
//! No own sigma is checked: A proves the own step inline (lean lineage).

use ff::{Field, PrimeField};
use group::CurveAffine;
use iroha_pasta::{CancellationToken, Fq, msm::MemoryBudget};
use iroha_plonk::{
    frontend::{Error as LayoutError, Layouter},
    transcript::generator_coordinates,
};
use iroha_plonk_gadgets::{bytes::p_bytes_native, statement::foreign_limbs};
use iroha_plonk_recursion::K;

use super::*;
use crate::{
    a_relation::{
        LINEAGE_FIELDS,
        archive::results::ArchiveResultTag,
        context::ContextPlan,
        native::{
            cells::StageConfig,
            staged::{Incoming, StagedRelation},
            support::{
                active_context, check_hard_own_receipt_slot, decide_exported_selection,
                decided_selection, exact_context, frame, internal_context, mode_words,
                object_digest, push_pallas, q_sigma_part, trivial_vesta_claim, vesta_words,
            },
        },
    },
    admin_sigma::StateWitness,
    operation_relation::objects::ObjectKind,
    tree::IndexedLeaf,
};

/// Checked Archive originals and untrusted incoming proposals, beside the Q and
/// predecessor proofs.
pub struct Originals {
    pub(super) state: ArchiveWitness,
    pub(super) removals: [IndexedRemove<Fp>; 2],
    pub(super) own: Vec<u8>,
    pub(super) retained: RetainedPayment,
    pub(super) evidence: Evidence,
    pub(super) results: [bool; 3],
    /// Ordered object commitments that every owner must rederive.
    pub(super) commitments: Vec<[Fp; 3]>,
}

impl StagedRelation for Relation {
    const FRAME: &'static str = "iroha.kagemusha.native.archive.checkpoint.v1";
    const A_STAGES: &'static [usize] = &[RECEIVE_A_STAGE_COUNT, STATUS_A_STAGE_COUNT];
    const INTERNAL_RANGE_BUSES: usize = INTERNAL_RANGE_BUSES;
    const TAPED_PROOFS: bool = false;
    const RECHECKS_A: bool = true;

    type Inputs = Inputs;
    type Originals = Originals;

    fn context(&self) -> &ContextPlan {
        self.stages.context()
    }

    // Soft originals are preserved: the complete A/W producer must still bind every
    // result and source commitment.
    fn prepare(
        plan: &Plan,
        input: Inputs,
        budget: MemoryBudget,
        cancellation: Option<&CancellationToken>,
    ) -> Result<Prepared, Error> {
        plan.validate_original_shapes(&input)?;
        let operation = plan.context().operation();
        if input.q.len() != operation.q_count() {
            return Err(Error::Input);
        }
        let stages = &plan.relation.stages;
        let signature_q = stages.signature_q();
        let before = &input.state.predecessor.lineage;
        // The own receipt is hard slot 0 of the merged leaf, under the payment
        // key carried by the predecessor lineage; slot 1 is the soft incoming one.
        check_hard_own_receipt_slot(
            &input.own,
            &input.q[signature_q].instances,
            stages
                .signature_schema(signature_q)
                .ok_or(Error::Artifact)?
                .slots()
                .len(),
            core::array::from_fn(|i| before[9 + i]),
        )?;
        // The successor continues the predecessor's common Omega key.
        if input.state.successor.lineage[LINEAGE_FIELDS - 1] != before[LINEAGE_FIELDS - 1] {
            return Err(Error::Input);
        }
        let predecessor =
            plan.verify_predecessor(input.predecessor, before, budget, cancellation)?;
        let q_openings = plan.verify_q(&input.q, budget, cancellation)?;
        // ArchiveReceive forwards its incoming-only Q_sigma fold (k16); without a
        // Q_sigma the part is the pinned trivial claim the first W folds.
        let part = if let Some(sigma) = operation.sigma() {
            let part = q_sigma_part(&input.q[0].instances, sigma)?;
            part.decide_cancellable(&plan.vesta, budget, cancellation)?;
            part
        } else {
            trivial_vesta_claim()?
        };
        let selected = match &input.evidence {
            Evidence::Receive { .. } => Vec::new(),
            Evidence::Status { witness, .. } => {
                selected_status(plan, witness, budget, cancellation)?
            }
        };
        let commitments = plan.original_commitments_from_parts(
            &input.own,
            &input.retained,
            &input.evidence,
            input.results,
        )?;
        Ok(Prepared {
            plan: plan.clone(),
            originals: Originals {
                state: input.state,
                removals: input.removals,
                own: input.own,
                retained: input.retained,
                evidence: input.evidence,
                results: input.results,
                commitments,
            },
            predecessor,
            q: input.q,
            q_openings,
            part,
            selected,
        })
    }

    fn blank(plan: &Plan) -> Result<Originals, Error> {
        let specs = plan.context().object_specs();
        let zeros = |slot: usize| vec![0; specs[slot].capacity as usize];
        let state = StateWitness {
            core: [Fp::ZERO; 29],
            rest: [Fp::ZERO; 6],
            lineage: [Fp::ZERO; LINEAGE_FIELDS],
        };
        let path = IndexedRemove {
            predecessor: IndexedLeaf::default(),
            predecessor_slot: 0,
            predecessor_siblings: [Fp::ZERO; 32],
            leaf: IndexedLeaf::default(),
            slot: 1,
            leaf_siblings: [Fp::ZERO; 32],
        };
        let evidence = match plan.context().operation().frame().variant() {
            Variant::ArchiveReceive => Evidence::Receive {
                statement: [Fp::ZERO; 26],
                receipt: zeros(10),
                sigma: vec![],
                credited: zeros(13),
                mode: IncomingMode::Trivial,
            },
            Variant::ArchiveStatus => {
                let pallas = AccumulatorT::<Ep>::new(EpAffine::generator(), [Fq::ONE; K])
                    .map_err(|_| Error::Artifact)?;
                let vesta = AccumulatorT::<Eq>::new(EqAffine::generator(), [Fp::ONE; K])
                    .map_err(|_| Error::Artifact)?;
                Evidence::Status {
                    statement: [Fp::ZERO; 26],
                    receipt: zeros(10),
                    omega: vec![],
                    credited: zeros(13),
                    status: zeros(14),
                    credit_opening: zeros(15),
                    witness: Box::new(StatusWitness {
                        public: [Fp::ZERO; LINEAGE_FIELDS],
                        public_valid: false,
                        opening: pallas.as_input(),
                        modes: [IncomingMode::Trivial; 3],
                        pallas_corrections: [*pallas.g(); 2],
                        vesta_correction: *vesta.g(),
                        pallas,
                        vesta,
                    }),
                }
            }
            _ => return Err(Error::Artifact),
        };
        Ok(Originals {
            state: ArchiveWitness {
                predecessor: state,
                successor: state,
                statement: [Fp::ZERO; 26],
            },
            removals: [path; 2],
            own: zeros(0),
            retained: RetainedPayment {
                signed: core::array::from_fn(|i| zeros(i + 1)),
                payment: zeros(5),
                statement: [Fp::ZERO; 26],
                omega: vec![0; 320],
                sigma: vec![],
            },
            evidence,
            results: [false; 3],
            commitments: vec![[Fp::ZERO; 3]; specs.len()],
        })
    }

    fn states(originals: &Originals) -> [&StateWitness; 2] {
        [&originals.state.predecessor, &originals.state.successor]
    }

    fn context_words(source: &Prepared) -> Result<Vec<Fp>, Error> {
        let originals = &source.originals;
        let statement: &[Fp] = &originals.state.statement;
        let mut words = match &originals.evidence {
            Evidence::Receive {
                statement: incoming,
                ..
            } => source.transition_words(&[statement, incoming])?,
            Evidence::Status { .. } => source.transition_words(&[statement])?,
        };
        if let Evidence::Status { witness, omega, .. } = &originals.evidence {
            words.extend(witness.public);
            words.push(Fp::from(u64::from(witness.public_valid)));
            push_pallas(&mut words, &witness.pallas.as_input())?;
            words.extend(vesta_words(&witness.vesta.as_input()));
            let view = status_proof_view(source.plan.context(), omega)?;
            words.push(Fp::from(
                u64::try_from(view.len()).map_err(|_| Error::Input)?,
            ));
            for limb in view.as_chunks::<16>().0 {
                words.push(Fp::from_u128(u128::from_le_bytes(*limb)));
            }
        }
        // Archive's fixed context schema retains every Q scalar as two foreign
        // limbs, including bounded columns; Receive's separate schema differs.
        words.extend(source.q_limbs());
        words.extend(originals.commitments.iter().flatten());
        match &originals.evidence {
            Evidence::Receive { mode, .. } => words.extend(mode_words(*mode)),
            Evidence::Status { witness, .. } => {
                words.extend(witness.modes.into_iter().flat_map(mode_words));
                for point in &witness.pallas_corrections {
                    let (x, y) = generator_coordinates::<Ep>(point);
                    words.extend([x, y]);
                }
                let (x, y) = generator_coordinates::<Eq>(&witness.vesta_correction);
                for coordinate in [x, y] {
                    words.extend(foreign_limbs(&coordinate).map(Fp::from_u128));
                }
            }
        }
        Ok(words)
    }

    /// Status evidence exports its original Vesta claim; Receive evidence has none.
    fn incoming(
        source: &Prepared,
        budget: MemoryBudget,
        cancellation: Option<&CancellationToken>,
    ) -> Result<Incoming, Error> {
        Ok(match &source.originals.evidence {
            Evidence::Receive { .. } => {
                let vesta =
                    AccumulatorT::trivial_cancellable(&source.plan.vesta, budget, cancellation)?;
                Incoming {
                    correction: *vesta.g(),
                    vesta,
                    mode: IncomingMode::Trivial,
                }
            }
            Evidence::Status { witness, .. } => Incoming {
                vesta: witness.vesta.clone(),
                mode: witness.modes[2],
                correction: witness.vesta_correction,
            },
        })
    }

    fn synthesize(
        stage: &StageCircuit,
        config: StageConfig,
        layouter: impl Layouter<Fp>,
    ) -> Result<(), LayoutError> {
        circuit::synthesize(stage, config, layouter)
    }
}

/// Decide every selected Status obligation and return the Pallas ones the terminal folds.
/// The Vesta one leaves with the terminal instead, for Omega's selection and fold.
/// The circuits must still authenticate the modes.
fn selected_status(
    plan: &Plan,
    witness: &StatusWitness,
    budget: MemoryBudget,
    cancellation: Option<&CancellationToken>,
) -> Result<Vec<FoldInput<Ep>>, Error> {
    if witness.opening.source_k() != 16 {
        return Err(Error::Input);
    }
    let selected = [witness.pallas.as_input(), witness.opening.clone()]
        .iter()
        .zip(witness.modes)
        .zip(witness.pallas_corrections)
        .map(|((original, mode), correction)| {
            decided_selection(
                &plan.pallas,
                original,
                mode,
                correction,
                budget,
                cancellation,
            )
        })
        .collect::<Result<_, _>>()?;
    // The terminal exports the original Vesta claim with its mode and correction (`incoming`).
    decide_exported_selection(
        &plan.vesta,
        &witness.vesta.as_input(),
        witness.modes[2],
        witness.vesta_correction,
        budget,
        cancellation,
    )?;
    Ok(selected)
}

/// The proof slice of an original Status Omega. This fixed safe view is only a proposal
/// until the Proofs owner binds it to the active original; every byte outside it stays in
/// context slot 11.
pub(super) fn status_proof_view(context: &ContextPlan, omega: &[u8]) -> Result<Vec<u8>, Error> {
    let plan = context.operation().omega().ok_or(Error::Artifact)?;
    Ok(original_proof_view(omega, plan.proof_length()))
}

// Match IncomingTransportPlan::decode_active's fixed slice, including safe
// padding on short originals. This view deliberately grants no framing verdict.
fn original_proof_view(original: &[u8], proof_length: usize) -> Vec<u8> {
    let mut view = vec![0; proof_length];
    if let Some(proof) = original.get(320..) {
        let count = proof_length.min(proof.len());
        view[..count].copy_from_slice(&proof[..count]);
    }
    view
}

impl Plan {
    /// Compute all exact original-source commitments and the typed result proposal.
    /// This is deterministic witness preparation, not authentication of any soft bit.
    /// # Errors
    /// Wrong original shape, hard joint bound or noncanonical proposed Status opening.
    pub fn original_commitments(&self, input: &Inputs) -> Result<Vec<[Fp; 3]>, Error> {
        self.validate_original_shapes(input)?;
        self.original_commitments_from_parts(
            &input.own,
            &input.retained,
            &input.evidence,
            input.results,
        )
    }

    // The same original tape commitments are needed before Q exists. This helper
    // produces no Q or source-verification capability, and every actual A owner
    // rebinds its named original tape after Q production.
    pub(super) fn original_commitments_from_parts(
        &self,
        own: &[u8],
        retained: &RetainedPayment,
        evidence: &Evidence,
        result_bits: [bool; 3],
    ) -> Result<Vec<[Fp; 3]>, Error> {
        let specs = self.context().object_specs();
        let mut out = Vec::with_capacity(specs.len());
        for (kind, raw) in core::iter::once((ObjectKind::Receipt, own)).chain(
            [
                ObjectKind::Request,
                ObjectKind::Credential,
                ObjectKind::Receipt,
                ObjectKind::Credential,
            ]
            .into_iter()
            .zip(retained.signed.iter().map(Vec::as_slice)),
        ) {
            out.push(exact_context(
                specs[out.len()],
                object_digest(kind, raw)?,
                raw,
            )?);
        }
        let digest =
            |domain: [u8; 8], bytes: &[u8]| p_bytes_native(u64::from_le_bytes(domain), bytes);
        out.push(exact_context(
            specs[5],
            digest(*b"kgwpay_1", &retained.payment),
            &retained.payment,
        )?);
        out.push(internal_context(specs[6], &retained.statement)?);
        let mut proof_tape = frame(&retained.omega)?;
        proof_tape.extend(frame(&retained.sigma)?);
        let proof_digest = digest(*b"kgwprf_1", &proof_tape);
        for (slot, raw) in [(7, &retained.omega), (8, &retained.sigma)] {
            out.push(active_context(specs[slot], proof_digest, raw)?);
        }
        out.push(internal_context(specs[9], &retained.statement[17..24])?);
        let (statement, receipt, raw, credited, raw_digest) = match evidence {
            Evidence::Receive {
                statement,
                receipt,
                sigma,
                credited,
                ..
            } => (
                statement,
                receipt,
                sigma,
                credited,
                digest(*b"kgwstep1", &frame(sigma)?),
            ),
            Evidence::Status {
                statement,
                receipt,
                omega,
                credited,
                ..
            } => (
                statement,
                receipt,
                omega,
                credited,
                digest(*b"kgwlin_1", omega),
            ),
        };
        out.push(exact_context(
            specs[10],
            object_digest(ObjectKind::Receipt, receipt)?,
            receipt,
        )?);
        out.push(active_context(specs[11], raw_digest, raw)?);
        out.push(internal_context(specs[12], statement)?);
        out.push(exact_context(
            specs[13],
            digest(*b"kgwcrdd1", credited),
            credited,
        )?);
        if let Evidence::Status {
            status,
            credit_opening,
            ..
        } = evidence
        {
            out.push(exact_context(
                specs[14],
                digest(*b"kgwcsts1", status),
                status,
            )?);
            out.push(exact_context(
                specs[15],
                digest(*b"kgwcopn1", credit_opening),
                credit_opening,
            )?);
        }
        let mut results = vec![
            Fp::ONE,
            Fp::from(if matches!(evidence, Evidence::Receive { .. }) {
                1
            } else {
                2
            }),
        ];
        for tag in ArchiveResultTag::ALL {
            results.extend([
                Fp::from(tag as u64),
                Fp::from(u64::from(self.relation.stages.results().owner(tag))),
            ]);
        }
        results.extend(result_bits.map(|v| Fp::from(u64::from(v))));
        if let Evidence::Status { witness, .. } = evidence {
            push_pallas(&mut results, &witness.opening)?;
        }
        out.push(internal_context(
            *specs.last().ok_or(Error::Artifact)?,
            &results,
        )?);
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::a_relation::{archive::MAX_STATUS_OMEGA_RAW_BYTES, context::ContextObjectSpec};

    #[test]
    fn status_proof_view_is_fixed_and_total_for_every_admitted_original_length() {
        const PROOF_LENGTH: usize = 3712;
        let original: Vec<_> = (0..MAX_STATUS_OMEGA_RAW_BYTES)
            .map(|i| u8::try_from(i % 251 + 1).unwrap())
            .collect();
        for length in 0..=MAX_STATUS_OMEGA_RAW_BYTES {
            let view = original_proof_view(&original[..length], PROOF_LENGTH);
            let available = length.saturating_sub(320).min(PROOF_LENGTH);
            assert_eq!(view.len(), PROOF_LENGTH);
            assert_eq!(&view[..available], &original[320..320 + available]);
            assert!(view[available..].iter().all(|byte| *byte == 0));
        }
        // No original header or claim-tail byte can enter the proof prefix.
        let mut changed = original.clone();
        changed[..320].fill(0);
        changed[320 + PROOF_LENGTH..].fill(0);
        assert_eq!(
            original_proof_view(&original, PROOF_LENGTH),
            original_proof_view(&changed, PROOF_LENGTH)
        );
    }

    #[test]
    fn identical_status_proof_views_do_not_collapse_original_tails_or_lengths() {
        const PROOF_LENGTH: usize = 3712;
        let spec = ContextObjectSpec {
            tag: 12,
            capacity: u32::try_from(MAX_STATUS_OMEGA_RAW_BYTES).unwrap(),
        };
        let original = vec![0x7b; MAX_STATUS_OMEGA_RAW_BYTES];
        let mut different_tail = original.clone();
        different_tail[MAX_STATUS_OMEGA_RAW_BYTES - 1] ^= 1;
        let shorter = &original[..MAX_STATUS_OMEGA_RAW_BYTES - 1];
        let reference = original_proof_view(&original, PROOF_LENGTH);
        // Hold the proposed semantic digest constant: the raw commitment must
        // still distinguish the originals before its owning digest is checked.
        let commitment = active_context(spec, Fp::from(17), &original).unwrap();
        for alternative in [different_tail.as_slice(), shorter] {
            assert_eq!(original_proof_view(alternative, PROOF_LENGTH), reference);
            assert_ne!(
                active_context(spec, Fp::from(17), alternative).unwrap(),
                commitment
            );
        }
        let over_bound = vec![0; MAX_STATUS_OMEGA_RAW_BYTES + 1];
        assert!(active_context(spec, Fp::from(17), &over_bound).is_err());
    }
}
