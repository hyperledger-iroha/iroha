//! Fixed native Receive and renewed-Receive A/W composition.
//!
//! Installed artifacts pin the complete owner schedule. A proves the own Receive
//! step inline from the prepared step witness (lean lineage); Q0 verifies only the
//! incoming Send sigma, and Q1 is the merged signature leaf with the hard own
//! receipt first. Incoming decoded values, four result bits and correction points
//! are witness proposals: the mandatory producers derive them from the exact
//! original tapes and bind one common context. Native preparation verifies every
//! hard predecessor/Q proof and all selected deciding claims; it never replaces a
//! soft failure with acceptance.

use ff::{Field, PrimeField};
use group::CurveAffine;
use iroha_pasta::{CancellationToken, Ep, EpAffine, Eq, EqAffine, Fp, Fq, msm::MemoryBudget};
use iroha_plonk::{
    VerifyingKey,
    cs::InstanceType,
    frontend::{Error as LayoutError, Layouter},
    pcs::ipa::PinnedParams,
    transcript::generator_coordinates,
};
use iroha_plonk_gadgets::{bytes::p_bytes_native, statement::foreign_limbs};
use iroha_plonk_recursion::{AccumulatorT, FoldInput, K, obligation::ledger::Variant};

pub use super::staged::{PredecessorInput, QInput, TERMINAL_RANGE_BUSES, Terminal};
use super::{
    Error,
    cells::StageConfig,
    staged::{self, Incoming, StagedRelation},
    support::{
        active_context, check_hard_own_receipt_slot, decide_exported_selection, decided_selection,
        exact_context, frame, mode_words, object_digest, push_pallas, q_sigma_part, vesta_words,
    },
};
use crate::{
    a_relation::{
        AProofPlan, LINEAGE_FIELDS,
        context::{ContextObjectSpec, ContextPlan},
        incoming_transport::IncomingTransportPlan,
        own::OwnPolicy,
        receive::{
            MAX_OMEGA_RAW_BYTES, MAX_SIGMA_RAW_BYTES, PAYMENT_PROOF_BUDGET,
            PAYMENT_RAW_PROOF_BUDGET, ReceiveStagePlan,
        },
        schedule::compiled::OperationSchedule,
    },
    admin_sigma::StateWitness,
    operation_relation::objects::ObjectKind,
    q_sigma::{QSigmaPlan, native::IncomingMode},
    tree::{IndexedInsert, IndexedLeaf},
    witness::{NativeStep, SigmaRelation, StepWitness},
};

mod circuit;
pub use circuit::PredicateInputs;

#[cfg(test)]
#[path = "receive/original/tests.rs"]
mod original_tests;
#[cfg(test)]
mod tests;

/// Internal A circuits use the fixed tagged-four range layout.
pub const INTERNAL_RANGE_BUSES: usize = 4;
/// Five A stages separated by four authenticated W continuations.
pub const A_STAGE_COUNT: usize = 5;
/// Exact internal wrapper count for the fixed Receive owner sequence.
pub const W_STAGE_COUNT: usize = A_STAGE_COUNT - 1;
/// Maximum combined original Omega/public and sigma bytes within Payment.
pub const MAX_PAYMENT_ORIGINAL_BYTES: usize = PAYMENT_RAW_PROOF_BUDGET;

/// Immutable complete five-stage Receive metadata, pinned by artifact installation.
pub type Plan = staged::Plan<Relation>;
/// Checked hard originals coupled to this exact full-envelope owner plan.
pub type Prepared = staged::Prepared<Relation>;
/// Actual fixed-profile Receive A circuit; its metadata comes only from the installed plan.
pub type StageCircuit = staged::Stage<Relation>;
/// Installed A1–A5 and W0–W3 verifier metadata for the complete Receive owner schedule.
pub type Prover = staged::Prover<Relation>;
/// Source-bound Receive session.
pub type Session<'a> = staged::Session<'a, Relation>;
/// Verified Receive preparation detached between fold calls.
pub type RetainedSession = staged::RetainedSession<Relation>;
/// Fully verified Receive A checkpoint.
pub type ACheckpoint = staged::ACheckpoint<Relation>;
/// Fully verified Receive W checkpoint.
pub type WCheckpoint = staged::WCheckpoint<Relation>;

/// Complete Receive state transition and exact depth32 map routes.
#[derive(Clone, Debug)]
pub struct Transition {
    /// Pre-Advance state and lineage public fields.
    pub before: StateWitness,
    /// Proposed successor and adjusted credit/burn lineage fields.
    pub after: StateWitness,
    /// Exact own statement26.
    pub statement: [Fp; 26],
    /// Consumed-credit authenticated lookup and insertion route.
    pub consumed: IndexedInsert<Fp>,
    /// Credit-record insertion route.
    pub credit: IndexedInsert<Fp>,
    /// The OQ-3 insertion flag, derived again by terminal Effects.
    pub insert: bool,
}

/// Total incoming decoder and result proposals authenticated by the fixed owners.
/// Malformed original bytes use the decoder's fixed safe representation. These
/// fields are not native acceptance certificates: the circuits derive every
/// value and validity bit from the original objects and Q proofs.
#[derive(Clone, Debug)]
pub struct IncomingWitness {
    /// Exact decoded public fields, or the pinned safe fields on malformed input.
    pub public: [Fp; 18],
    /// Proposed total public-decoder validity bit.
    pub public_valid: bool,
    /// Original decoded Pallas claim, including a non-deciding commitment if present.
    pub pallas: AccumulatorT<Ep>,
    /// Original decoded Vesta claim, including a non-deciding commitment if present.
    pub vesta: AccumulatorT<Eq>,
    /// Actual soft-Omega verifier opening, or its fixed safe dummy on failure.
    pub opening: FoldInput<Ep>,
    /// Four proposed fixed-order owner results.
    pub results: [bool; 4],
    /// Original-P, Omega-opening, original-V, incoming-sigma modes.
    pub modes: [IncomingMode; 4],
    /// Proposed corrected commitments for original-P and Omega-opening slots.
    pub pallas_corrections: [EpAffine; 2],
    /// Proposed corrected commitment for the original-V slot.
    pub vesta_correction: EqAffine,
}

/// Exact originals retained after Advance for complete ordinary/renewed Receive.
#[derive(Clone, Debug)]
pub struct Inputs {
    /// Own state transition and local map witnesses.
    pub transition: Transition,
    /// Original incoming Send statement26.
    pub incoming_statement: [Fp; 26],
    /// The prepared Receive step witness that A1 proves the relation of.
    pub step: StepWitness<Fp>,
    /// Request, payer Credential, Send Receipt, Payment, raw Omega, raw sigma,
    /// own Receipt, quoted Credential, quoted certificate.
    pub objects: [Vec<u8>; 9],
    /// Q0 incoming-only sigma, Q1 merged signatures (own receipt hard, then the
    /// original incoming slots soft).
    pub q: [QInput; 2],
    /// Actual receiver predecessor.
    pub predecessor: PredecessorInput,
    /// Source-bound soft decoder/results and obligation proposals.
    pub incoming: IncomingWitness,
}

/// Fixed owners of one installed Receive or renewed Receive.
#[derive(Clone, Debug)]
pub struct Relation {
    stages: ReceiveStagePlan,
    policy: OwnPolicy,
}

/// Checked Receive originals beside the Q and predecessor proofs.
pub struct Originals {
    transition: Transition,
    incoming_statement: [Fp; 26],
    /// The step witness and its native evaluation, absent from a blank source.
    step: Option<(StepWitness<Fp>, NativeStep<Fp>)>,
    objects: [Vec<u8>; 9],
    commitments: Vec<[Fp; 3]>,
    incoming: IncomingWitness,
}

impl Plan {
    /// Pin the exact full-envelope schedule for Receive or renewed Receive.
    /// # Errors
    /// Wrong variant, sigma/Q/source descriptor, key continuity or parameter profile.
    pub fn new(
        operation: AProofPlan,
        policy: OwnPolicy,
        predecessor_key: VerifyingKey<Ep>,
        pallas: PinnedParams<Ep>,
        vesta: PinnedParams<Eq>,
    ) -> Result<Self, Error> {
        let variant = operation.frame().variant();
        if !matches!(variant, Variant::Receive | Variant::ReceiveRenewed)
            || operation.frame().part_source_k() != 16
            || operation.q_count() != 2
            || !operation.is_inline()
            || operation.sigma_slots() != 1
            || !operation.frame().has_predecessor()
            || !operation.frame().has_incoming()
        {
            return Err(Error::Artifact);
        }
        let class = operation
            .sigma_class(QSigmaPlan::INCOMING)
            .ok_or(Error::Artifact)?;
        if !matches!(class.verifier().binding().descriptor().k, 12 | 14)
            || class.verifier().proof_length() > MAX_SIGMA_RAW_BYTES
        {
            return Err(Error::Artifact);
        }
        let payload = IncomingTransportPlan::new(&operation)
            .and_then(|incoming| incoming.payload_length())
            .map_err(|_| Error::Artifact)?;
        if payload > MAX_OMEGA_RAW_BYTES {
            return Err(Error::Artifact);
        }
        validate_transport_profile(payload, class.verifier().proof_length())?;
        let context = OperationSchedule::for_variant(variant)
            .bind(
                operation,
                ReceiveStagePlan::context_specs(variant, MAX_OMEGA_RAW_BYTES, MAX_SIGMA_RAW_BYTES)
                    .map_err(|_| Error::Artifact)?,
            )
            .map_err(|_| Error::Artifact)?;
        let stages = ReceiveStagePlan::new(context, policy).map_err(|_| Error::Artifact)?;
        Self::installed(Relation { stages, policy }, predecessor_key, pallas, vesta)
    }
}

impl Prover {
    /// Derive the three nonproof Receive predicates using the same bounded circuit
    /// owners. Actual Q/A/W/Omega and complete decisions remain mandatory.
    /// # Errors
    /// Invalid source binding, authenticated route or predicate assignment.
    pub fn propose_nonproof(&self, input: PredicateInputs) -> Result<[bool; 3], Error> {
        self.plan.propose_nonproof(input)
    }
}

impl StagedRelation for Relation {
    const FRAME: &'static str = "iroha.kagemusha.native.receive.checkpoint.v1";
    const A_STAGES: &'static [usize] = &[A_STAGE_COUNT];
    const INTERNAL_RANGE_BUSES: usize = INTERNAL_RANGE_BUSES;
    const TAPED_PROOFS: bool = false;
    const RECHECKS_A: bool = true;

    type Inputs = Inputs;
    type Originals = Originals;

    fn context(&self) -> &ContextPlan {
        self.stages.context()
    }

    // Every soft proposal is retained for its circuit owner.
    fn prepare(
        plan: &Plan,
        input: Inputs,
        budget: MemoryBudget,
        cancellation: Option<&CancellationToken>,
    ) -> Result<Prepared, Error> {
        let relation = &plan.relation;
        let sigma = plan
            .context()
            .operation()
            .sigma_plan()
            .map_err(|_| Error::Artifact)?;
        check_payment_original_sizes(input.objects[4].len(), input.objects[5].len())?;
        let specs = plan.context().object_specs();
        for (index, raw) in input.objects.iter().enumerate() {
            if !matches!(index, 4 | 5)
                && raw.len()
                    != usize::try_from(specs[index].capacity).map_err(|_| Error::Artifact)?
            {
                return Err(Error::Input);
            }
        }
        let transition = input.transition;
        let (before, after) = (&transition.before.lineage, &transition.after.lineage);
        check_hard_own_receipt_slot(
            &input.objects[6],
            &input.q[ReceiveStagePlan::SIGNATURE_Q].instances,
            relation
                .stages
                .signature_schema(ReceiveStagePlan::SIGNATURE_Q)
                .ok_or(Error::Artifact)?
                .slots()
                .len(),
            core::array::from_fn(|i| before[9 + i]),
        )?;
        // The step witness must evaluate, rule for rule, to the exact statement Advance
        // committed; A1 then proves that relation inline.
        if input.step.relation() != SigmaRelation::RECEIVE.step() || !input.step.canonical_digests()
        {
            return Err(Error::Input);
        }
        let native = input.step.evaluate(SigmaRelation::RECEIVE);
        if !native.violations.is_empty() || native.statement != transition.statement {
            return Err(Error::Input);
        }
        // The successor continues the predecessor's common Omega key.
        if after[LINEAGE_FIELDS - 1] != before[LINEAGE_FIELDS - 1] {
            return Err(Error::Input);
        }
        let predecessor =
            plan.verify_predecessor(input.predecessor, before, budget, cancellation)?;
        let q_openings = plan.verify_q(&input.q, budget, cancellation)?;
        let part = q_sigma_part(&input.q[0].instances, sigma)?;
        part.decide_cancellable(&plan.vesta, budget, cancellation)?;
        let incoming = input.incoming;
        validate_modes(&incoming)?;
        let selected = [incoming.pallas.as_input(), incoming.opening.clone()]
            .iter()
            .zip(incoming.modes)
            .zip(incoming.pallas_corrections)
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
        // The terminal exports original V and its mode, while native preparation
        // separately decides the exact selected replacement before any proof work.
        decide_exported_selection(
            &plan.vesta,
            &incoming.vesta.as_input(),
            incoming.modes[2],
            incoming.vesta_correction,
            budget,
            cancellation,
        )?;
        Ok(Prepared {
            plan: plan.clone(),
            originals: Originals {
                transition,
                incoming_statement: input.incoming_statement,
                step: Some((input.step, native)),
                commitments: object_commitments(specs, &input.objects)?,
                objects: input.objects,
                incoming,
            },
            predecessor,
            q: input.q.into(),
            q_openings,
            part,
            selected,
        })
    }

    fn blank(plan: &Plan) -> Result<Originals, Error> {
        let specs = plan.context().object_specs();
        let state = StateWitness {
            core: [Fp::ZERO; 29],
            rest: [Fp::ZERO; 6],
            lineage: [Fp::ZERO; LINEAGE_FIELDS],
        };
        let insertion = IndexedInsert {
            leaf: IndexedLeaf::default(),
            leaf_slot: 0,
            leaf_siblings: [Fp::ZERO; 32],
            slot: 1,
            slot_siblings: [Fp::ZERO; 32],
        };
        let pallas = AccumulatorT::<Ep>::new(EpAffine::generator(), [Fq::ONE; K])
            .map_err(|_| Error::Artifact)?;
        let vesta = AccumulatorT::<Eq>::new(EqAffine::generator(), [Fp::ONE; K])
            .map_err(|_| Error::Artifact)?;
        Ok(Originals {
            transition: Transition {
                before: state,
                after: state,
                statement: [Fp::ZERO; 26],
                consumed: insertion,
                credit: insertion,
                insert: false,
            },
            incoming_statement: [Fp::ZERO; 26],
            step: None,
            objects: core::array::from_fn(|index| {
                if matches!(index, 4 | 5) {
                    vec![]
                } else {
                    vec![0; specs[index].capacity as usize]
                }
            }),
            commitments: vec![[Fp::ZERO; 3]; specs.len()],
            incoming: IncomingWitness {
                public: [Fp::ZERO; LINEAGE_FIELDS],
                public_valid: false,
                opening: pallas.as_input(),
                results: [false; 4],
                modes: [IncomingMode::Trivial; 4],
                pallas_corrections: [*pallas.g(); 2],
                vesta_correction: *vesta.g(),
                pallas,
                vesta,
            },
        })
    }

    fn states(originals: &Originals) -> [&StateWitness; 2] {
        [&originals.transition.before, &originals.transition.after]
    }

    fn context_words(source: &Prepared) -> Result<Vec<Fp>, Error> {
        let originals = &source.originals;
        let incoming = &originals.incoming;
        let mut words = source.transition_words(&[
            &originals.transition.statement,
            &originals.incoming_statement,
        ])?;
        words.extend(incoming.public);
        words.push(Fp::from(u64::from(incoming.public_valid)));
        push_pallas(&mut words, &incoming.pallas.as_input())?;
        words.extend(vesta_words(&incoming.vesta.as_input()));
        // A bounded column commits its native word; any other scalar both foreign limbs.
        for (index, q) in source.q.iter().enumerate() {
            let types = column_types(source.plan.context(), index).ok_or(Error::Artifact)?;
            if types.len() != q.instances.len() {
                return Err(Error::Input);
            }
            for (column, ty) in q.instances.iter().zip(types) {
                for value in column {
                    if matches!(*ty, InstanceType::Bounded | InstanceType::Bits(0..=253)) {
                        words.push(
                            Option::<Fp>::from(Fp::from_repr(value.to_repr()))
                                .ok_or(Error::Input)?,
                        );
                    } else {
                        words.extend(foreign_limbs(value).map(Fp::from_u128));
                    }
                }
            }
        }
        words.extend(originals.commitments.iter().flatten());
        words.extend(incoming.results.map(|v| Fp::from(u64::from(v))));
        push_pallas(&mut words, &incoming.opening)?;
        words.extend(incoming.modes.into_iter().flat_map(mode_words));
        for point in &incoming.pallas_corrections {
            let (x, y) = generator_coordinates::<Ep>(point);
            words.extend([x, y]);
        }
        let (x, y) = generator_coordinates::<Eq>(&incoming.vesta_correction);
        for coordinate in [x, y] {
            words.extend(foreign_limbs(&coordinate).map(Fp::from_u128));
        }
        Ok(words)
    }

    /// The original incoming Vesta claim; Omega performs its committed mode selection.
    fn incoming(
        source: &Prepared,
        _: MemoryBudget,
        _: Option<&CancellationToken>,
    ) -> Result<Incoming, Error> {
        let incoming = &source.originals.incoming;
        Ok(Incoming {
            vesta: incoming.vesta.clone(),
            mode: incoming.modes[2],
            correction: incoming.vesta_correction,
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

/// Declared public column types of one installed Q.
fn column_types(context: &ContextPlan, index: usize) -> Option<&[InstanceType]> {
    let descriptor = context
        .operation()
        .q(index)?
        .verifier()
        .binding()
        .descriptor();
    descriptor.instance_types.as_deref()
}

fn validate_transport_profile(omega: usize, sigma: usize) -> Result<(), Error> {
    let public = crate::a_relation::own::ConsumingProofCells::PUBLIC_BYTES;
    if omega
        .checked_sub(public)
        .and_then(|payload| payload.checked_add(sigma))
        .is_none_or(|payload| payload > PAYMENT_PROOF_BUDGET)
    {
        return Err(Error::Artifact);
    }
    Ok(())
}

/// Check both carrier bounds and their exact joint Payment envelope before allocation.
/// # Errors
/// Oversized originals or an overflowing combined length.
pub fn check_payment_original_sizes(omega: usize, sigma: usize) -> Result<(), Error> {
    if omega > MAX_OMEGA_RAW_BYTES
        || sigma > MAX_SIGMA_RAW_BYTES
        || omega
            .checked_add(sigma)
            .is_none_or(|total| total > PAYMENT_RAW_PROOF_BUDGET)
    {
        return Err(Error::Input);
    }
    Ok(())
}

fn validate_modes(input: &IncomingWitness) -> Result<(), Error> {
    let corrections = input
        .modes
        .iter()
        .filter(|m| **m == IncomingMode::Corrected)
        .count();
    if corrections > 1 {
        return Err(Error::Input);
    }
    let valid = input.results.iter().all(|v| *v) && corrections == 0;
    if input
        .modes
        .iter()
        .any(|m| (*m == IncomingMode::Accept) != valid)
    {
        return Err(Error::Input);
    }
    Ok(())
}

fn object_commitments(
    specs: &[ContextObjectSpec],
    objects: &[Vec<u8>; 9],
) -> Result<Vec<[Fp; 3]>, Error> {
    if specs.len() != 9 {
        return Err(Error::Artifact);
    }
    let kinds = [
        Some(ObjectKind::Request),
        Some(ObjectKind::Credential),
        Some(ObjectKind::Receipt),
        None,
        None,
        None,
        Some(ObjectKind::Receipt),
        Some(ObjectKind::Credential),
        Some(ObjectKind::Certificate),
    ];
    let mut proof_bytes = frame(&objects[4])?;
    proof_bytes.extend(frame(&objects[5])?);
    let proof_digest = p_bytes_native(u64::from_le_bytes(*b"kgwprf_1"), &proof_bytes);
    specs
        .iter()
        .enumerate()
        .map(|(i, spec)| {
            let digest = match kinds[i] {
                Some(kind) => object_digest(kind, &objects[i])?,
                None => match i {
                    3 => p_bytes_native(u64::from_le_bytes(*b"kgwpay_1"), &objects[i]),
                    4 => proof_digest,
                    5 => p_bytes_native(u64::from_le_bytes(*b"kgwstep1"), &frame(&objects[i])?),
                    _ => return Err(Error::Input),
                },
            };
            Ok(if matches!(i, 4 | 5) {
                active_context(*spec, digest, &objects[i])?
            } else {
                exact_context(*spec, digest, &objects[i])?
            })
        })
        .collect()
}
