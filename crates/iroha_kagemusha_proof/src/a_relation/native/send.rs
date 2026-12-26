//! Native fixed-mask Send composition (lean lineage): A1/W0/A2 without the quota
//! control, A1/W0/A2/W1/A3 with it.
//!
//! A1 binds the actual predecessor Omega and the exact signed tapes, and proves the
//! Send step relation itself from the prepared step witness: balance, ordinals,
//! Request binding, epoch and accepted-time window, chain append and every enabled
//! control. There is no own sigma verifier. Without the quota control A1 also inserts
//! Pending and the fee claim and preserves the remaining state; with it, whose window
//! charges leave A1 no room beside the real Omega predecessor, A2 does. The terminal A
//! authenticates the own Advance Receipt under the predecessor payment key; the
//! credential and its certificate are carried by continuity. The terminal A is only an
//! input to the final Omega producer.
//! Every mask has an independently installed pipeline whose stage keys fix that mask's
//! relation and layout.
//! TODO: qualify the remaining three masks and complete final Omega catalog.
//! TODO(G3/G4): connect the complete authenticated producer catalog and original
//! G1 preparation before enabling the Native wallet owner.

use ff::{Field, PrimeField};
use iroha_pasta::{CancellationToken, Ep, Eq, Fp, msm::MemoryBudget, poseidon::hash_with_domain};
use iroha_plonk::{
    VerifyingKey,
    frontend::{Error as LayoutError, Layouter, Region},
    pcs::ipa::PinnedParams,
};
use iroha_plonk_gadgets::{bytes::tape::BytesChip, p256::VerifyMode};
use iroha_plonk_recursion::{obligation::ledger::Variant, verifier::VerifierChip};

pub use super::staged::{PredecessorInput, QInput, Terminal};
use super::{
    Error,
    cells::StageConfig,
    staged::{self, Stage, StagedRelation},
    support::{check_hard_own_receipt, exact_context, object_digest, trivial_vesta_claim},
};
use crate::{
    a_relation::{
        AProofPlan, LINEAGE_FIELDS, SignatureQContext, bind_signature_q,
        context::{
            ContextInputs, ContextObjectCells, ContextPlan, ContextPredecessor, ContextState,
        },
        own::OwnPolicy,
        receive::OMEGA_TRANSPORT_CAP,
        schedule::{OperationTask, compiled::OperationSchedule},
        send::{
            SendAuthorization, SendAuthorizationObjects, SendInputs, SendObjects, SendStagePlan,
            SendStageWitness,
        },
        transition::TransitionInputs,
        verify_q,
    },
    admin_sigma::StateWitness,
    circuit::{PrefixMode, RelationShape},
    operation_relation::{map_effects::MapState, objects::ObjectKind},
    q_signature::{QSignaturePlan, SignatureKey},
    tree::{IndexedInsert, IndexedLeaf},
    witness::{CONTROL_QUOTAS, NativeStep, SigmaRelation, StepWitness},
};

#[cfg(test)]
#[path = "send/tests.rs"]
mod tests;

#[cfg(test)]
#[path = "send/capacity.rs"]
mod capacity;

/// Immutable complete Send circuit metadata of one mask.
pub type Plan = staged::Plan<Relation>;
/// Checked originals coupled to the fixed complete Send plan.
pub type Prepared = staged::Prepared<Relation>;
/// Installed A stage circuit; checkpoint order selects its stage.
pub type StageCircuit = Stage<Relation>;
/// Installed Send verifier metadata, without proving buffers. A clone is another prover
/// instance: it cannot resume the original's sessions.
pub type Prover = staged::Prover<Relation>;
/// Source-bound Send session.
pub type Session<'a> = staged::Session<'a, Relation>;
/// Verified Send preparation detached between fold calls.
pub type RetainedSession = staged::RetainedSession<Relation>;
/// Fully verified Send A checkpoint.
pub type ACheckpoint = staged::ACheckpoint<Relation>;
/// Fully verified Send W checkpoint.
pub type WCheckpoint = staged::WCheckpoint<Relation>;

/// Fixed native source profile; private inputs cannot choose another range-bus count.
pub const SOURCE_RANGE_BUSES: usize = 3;
/// A stages of a mask without the quota control (one W continuation).
pub const PLAIN_A_STAGE_COUNT: usize = 2;
/// A stages of a mask with the quota control (two W continuations).
pub const QUOTA_A_STAGE_COUNT: usize = 3;

/// The exact A stage count of an installed mask's schedule.
#[must_use]
pub fn a_stage_count(mask: u8) -> usize {
    if u32::from(mask) & CONTROL_QUOTAS != 0 {
        QUOTA_A_STAGE_COUNT
    } else {
        PLAIN_A_STAGE_COUNT
    }
}

/// Exact before/after states and own Send statement from the irreversible Advance.
#[derive(Clone, Debug)]
pub struct SendState {
    /// Original committed predecessor state.
    pub before: StateWitness,
    /// Exact successor state retained by Advance.
    pub after: StateWitness,
    /// Exact26-field own Send statement.
    pub statement: [Fp; 26],
}

/// Post-Advance originals for complete native Send lineage composition.
/// The G1 owner authenticates canonical custody objects before producing these typed
/// field transcripts and exact signed-body transcript||signature tapes.
#[derive(Clone, Debug)]
pub struct Inputs {
    /// Exact predecessor/successor core29/rest6/public18 and own statement26.
    pub state: SendState,
    /// The prepared Send step witness that A1 proves the relation of.
    pub step: StepWitness<Fp>,
    /// Current Credential, Request, `FeeSchedule` and own Advance Receipt.
    pub objects: [Vec<u8>; 4],
    /// Exact depth32 pending-map insertion checked by A1 (A2 with the quota control).
    pub pending: IndexedInsert<Fp>,
    /// Exact depth32 fee-map insertion checked by A1 (A2 with the quota control).
    pub fee: IndexedInsert<Fp>,
    /// The own Receipt signature Q.
    pub q: [QInput; 1],
    /// Actual predecessor proof; its key/profile comes from the installed Plan.
    pub predecessor: PredecessorInput,
}

/// Fixed owners of one installed Send mask.
#[derive(Clone, Debug)]
pub struct Relation {
    stages: SendStagePlan,
    mask: u8,
    policy: OwnPolicy,
    signatures: QSignaturePlan,
}

/// Checked Send originals beside the Q and predecessor proofs.
pub struct Originals {
    state: SendState,
    /// The prepared step witness and its native evaluation, absent from a blank source.
    step: Option<(StepWitness<Fp>, NativeStep<Fp>)>,
    objects: [Vec<u8>; 4],
    pending: IndexedInsert<Fp>,
    fee: IndexedInsert<Fp>,
}

impl Relation {
    /// The `σ_send` relation of this installed mask, which A1 proves inline.
    fn sigma(&self) -> SigmaRelation {
        SigmaRelation::send(u32::from(self.mask))
    }

    fn shape(&self) -> RelationShape {
        RelationShape::new(self.sigma(), PrefixMode::Absorbed)
    }
}

impl Plan {
    /// Pin predecessor and the mask's fixed schedule (`[[],[Q0]]`, or `[[],[],[Q0]]` with
    /// the quota control) with every Send task on an inline plan. The one hard signature
    /// slot is the own Receipt under the predecessor payment key. The mask, and with it
    /// the proved relation and layout, is fixed by installed keys.
    /// # Errors
    /// Wrong variant/k/schema, absent predecessor or substituted fixed signature/key policy.
    pub fn new(
        operation: AProofPlan,
        mask: u8,
        policy: OwnPolicy,
        signatures: QSignaturePlan,
        predecessor_key: VerifyingKey<Ep>,
        pallas: PinnedParams<Ep>,
        vesta: PinnedParams<Eq>,
    ) -> Result<Self, Error> {
        if mask > 3
            || operation.frame().variant() != Variant::Send
            || !operation.is_inline()
            || operation.frame().part_source_k() != 16
            || operation.q_count() != 1
            || !operation.frame().has_predecessor()
        {
            return Err(Error::Artifact);
        }
        let slots = signatures.slots();
        if slots.len() != 1
            || slots[0].mode != VerifyMode::Hard
            || slots[0].key != SignatureKey::Variable
        {
            return Err(Error::Artifact);
        }
        let d = operation
            .q(0)
            .ok_or(Error::Artifact)?
            .verifier()
            .binding()
            .descriptor();
        if d.instance_lengths
            != [u32::try_from(signatures.instance_length()).map_err(|_| Error::Artifact)?]
            || d.instance_types.as_deref() != Some(&QSignaturePlan::instance_types())
        {
            return Err(Error::Artifact);
        }
        // Λ consumes no σ_send, so the predecessor's transport is pinned to the receiver's
        // uniform Ω cap: with any σ_send up to its maximum, the Payment fits the joint
        // budget the receiver's Λ enforces in-circuit.
        if operation
            .omega()
            .ok_or(Error::Artifact)?
            .proof_length()
            .checked_add(1088)
            .is_none_or(|n| n > OMEGA_TRANSPORT_CAP)
        {
            return Err(Error::Artifact);
        }
        let context = OperationSchedule::for_operation(Variant::Send, u32::from(mask))
            .bind(
                operation,
                SendStagePlan::context_specs().map_err(|_| Error::Artifact)?,
            )
            .map_err(|_| Error::Artifact)?;
        if context.stage_count() != a_stage_count(mask) {
            return Err(Error::Artifact);
        }
        let stages = SendStagePlan::new(context).map_err(|_| Error::Artifact)?;
        Self::installed(
            Relation {
                stages,
                mask,
                policy,
                signatures,
            },
            predecessor_key,
            pallas,
            vesta,
        )
    }
}

impl StagedRelation for Relation {
    const FRAME: &'static str = "iroha.kagemusha.native.send.checkpoint.v1";
    const A_STAGES: &'static [usize] = &[PLAIN_A_STAGE_COUNT, QUOTA_A_STAGE_COUNT];
    const INTERNAL_RANGE_BUSES: usize = SOURCE_RANGE_BUSES;
    const TAPED_PROOFS: bool = true;
    const RECHECKS_A: bool = false;

    type Inputs = Inputs;
    type Originals = Originals;

    fn context(&self) -> &ContextPlan {
        self.stages.context()
    }

    fn prepare(
        plan: &Plan,
        input: Inputs,
        budget: MemoryBudget,
        cancellation: Option<&CancellationToken>,
    ) -> Result<Prepared, Error> {
        check_object_tapes(&input, plan.relation.policy)?;
        check_mask(&input, plan.relation.mask)?;
        // The step witness must evaluate, rule for rule, to the exact statement Advance
        // committed; A1 then proves that relation for this installed mask.
        let relation = plan.relation.sigma();
        if input.step.relation() != relation.step() || !input.step.canonical_digests() {
            return Err(Error::Input);
        }
        let native = input.step.evaluate(relation);
        if !native.violations.is_empty() || native.statement != input.state.statement {
            return Err(Error::Input);
        }
        let predecessor = plan.verify_predecessor(
            input.predecessor,
            &input.state.before.lineage,
            budget,
            cancellation,
        )?;
        let q_openings = plan.verify_q(&input.q, budget, cancellation)?;
        Ok(Prepared {
            plan: plan.clone(),
            originals: Originals {
                state: input.state,
                step: Some((input.step, native)),
                objects: input.objects,
                pending: input.pending,
                fee: input.fee,
            },
            predecessor,
            q: input.q.into(),
            q_openings,
            // No own sigma verifier: the part forwarded to W0 is the pinned trivial claim.
            part: trivial_vesta_claim()?,
            selected: Vec::new(),
        })
    }

    fn blank(_: &Plan) -> Result<Originals, Error> {
        let state = StateWitness {
            core: [Fp::ZERO; 29],
            rest: [Fp::ZERO; 6],
            lineage: [Fp::ZERO; LINEAGE_FIELDS],
        };
        let path = IndexedInsert {
            leaf: IndexedLeaf::default(),
            leaf_slot: 0,
            leaf_siblings: [Fp::ZERO; 32],
            slot: 1,
            slot_siblings: [Fp::ZERO; 32],
        };
        Ok(Originals {
            state: SendState {
                before: state,
                after: state,
                statement: [Fp::ZERO; 26],
            },
            step: None,
            objects: object_kinds().map(|kind| vec![0; kind.body_len() + 64]),
            pending: path,
            fee: path,
        })
    }

    fn states(originals: &Originals) -> [&StateWitness; 2] {
        [&originals.state.before, &originals.state.after]
    }

    fn context_words(source: &Prepared) -> Result<Vec<Fp>, Error> {
        let mut words = source.transition_words(&[&source.originals.state.statement])?;
        words.extend(source.q_limbs());
        let specs = SendStagePlan::context_specs().map_err(|_| Error::Artifact)?;
        for ((kind, raw), spec) in object_kinds()
            .into_iter()
            .zip(&source.originals.objects)
            .zip(specs)
        {
            words.extend(exact_context(spec, object_digest(kind, raw)?, raw)?);
        }
        Ok(words)
    }

    fn synthesize(
        circuit: &StageCircuit,
        config: StageConfig,
        mut layouter: impl Layouter<Fp>,
    ) -> Result<(), LayoutError> {
        let (mut chip, mut bytes) = config.chips(&mut layouter)?;
        let cells = circuit.cells();
        let stage = circuit.index();
        let source = &circuit.source;
        let originals = &source.originals;
        let relation = &source.plan.relation;
        let plan = relation.stages.context();
        let tasks = plan.operation_tasks(stage).ok_or(LayoutError::Synthesis)?;
        let out = layouter.assign_region(
            || "complete genuine Send stage",
            |mut region| {
                let state = &originals.state;
                let (old, pred_public) = cells.state(&mut chip, &mut region, &state.before)?;
                let (new, next_public) = cells.state(&mut chip, &mut region, &state.after)?;
                let statement =
                    cells.statement(&mut chip, &mut region, Variant::Send, &state.statement)?;
                let (objects, own, context_objects) =
                    originals.assign_objects(circuit, &mut chip, &mut bytes, &mut region)?;
                let q_instances = source
                    .q
                    .iter()
                    .map(|q| cells.instances(&mut chip, &mut region, &q.instances))
                    .collect::<Result<Vec<_>, _>>()?;
                let pp = cells.pallas(
                    &mut chip,
                    &mut region,
                    Some(&source.predecessor.pallas.as_input()),
                )?;
                let pv = cells.vesta(&mut chip, &mut region, Some(&source.predecessor.vesta))?;
                let input = ContextInputs {
                    own_statement: &statement,
                    incoming_statement: None,
                    predecessor: Some(ContextPredecessor {
                        state: &old,
                        public: &pred_public,
                        pallas: &pp,
                        vesta: &pv,
                    }),
                    successor: ContextState {
                        state: &new,
                        public: &next_public,
                    },
                    incoming: None,
                    q_instances: &q_instances,
                    objects: &context_objects,
                    modes: &[],
                    pallas_corrections: &[],
                    vesta_corrections: &[],
                    receive_results: None,
                };
                let opened = circuit.open(&mut chip, &mut bytes, &mut region, &input, &[])?;
                // Only the terminal stage consumes the own Receipt Q.
                let mut signature = None;
                for &index in plan.q_partition(stage).ok_or(LayoutError::Synthesis)? {
                    let instances = &q_instances[index];
                    let proof = circuit.proof(
                        &mut chip,
                        &mut bytes,
                        &mut region,
                        &source.q[index].proof,
                    )?;
                    let q = verify_q(
                        &mut chip,
                        &mut region,
                        plan.operation(),
                        index,
                        instances,
                        &proof,
                    )?;
                    let bundle = bind_signature_q(
                        &mut chip,
                        &mut region,
                        plan.operation(),
                        index,
                        &relation.signatures,
                        &q,
                    )?;
                    signature = Some((bundle, instances));
                }
                let pending = tasks
                    .contains(&OperationTask::SendPending)
                    .then(|| cells.insertion(&mut chip.uint(), &mut region, &originals.pending))
                    .transpose()?;
                let fee = tasks
                    .contains(&OperationTask::SendFeeAndCarry)
                    .then(|| cells.insertion(&mut chip.uint(), &mut region, &originals.fee))
                    .transpose()?;
                relation.stages.constrain_stage(
                    &mut chip,
                    &mut region,
                    stage,
                    &objects,
                    SendInputs {
                        predecessor: MapState {
                            state: &old,
                            lineage: &pred_public,
                        },
                        successor: MapState {
                            state: &new,
                            lineage: &next_public,
                        },
                        statement: &statement,
                    },
                    SendStageWitness {
                        pending: pending.as_ref(),
                        fee: fee.as_ref(),
                        authorization: signature.as_ref().map(|(bundle, instances)| {
                            SendAuthorization {
                                objects: &own,
                                policy: relation.policy,
                                signature: SignatureQContext { bundle, instances },
                            }
                        }),
                        // A1 proves the step relation itself beside the hard predecessor.
                        // Key generation lays out the same relation unknown.
                        transition: tasks.contains(&OperationTask::SendTransition).then(|| {
                            TransitionInputs {
                                shape: relation.shape(),
                                witness: originals
                                    .step
                                    .as_ref()
                                    .filter(|_| circuit.known)
                                    .map(|(step, native)| (step, native)),
                            }
                        }),
                    },
                )?;
                let verified = signature
                    .iter()
                    .map(|(bundle, _)| bundle.verified().clone())
                    .collect::<Vec<_>>();
                let fold = circuit.proof(&mut chip, &mut bytes, &mut region, &circuit.fold)?;
                circuit.close(
                    &mut chip,
                    &mut region,
                    &input,
                    &opened,
                    None,
                    &verified,
                    &[],
                    &fold,
                )
            },
        )?;
        config.expose(&mut layouter, &out)
    }
}

impl Originals {
    fn assign_objects(
        &self,
        circuit: &StageCircuit,
        chip: &mut VerifierChip<Ep>,
        bytes: &mut BytesChip<Fp>,
        region: &mut Region<'_, Fp>,
    ) -> Result<
        (
            SendObjects,
            SendAuthorizationObjects,
            Vec<ContextObjectCells>,
        ),
        LayoutError,
    > {
        let [credential, request, fee, receipt] = self
            .objects
            .each_ref()
            .map(|object| circuit.cells().bytes(object));
        let objects = SendObjects::decode(chip, bytes, region, [&credential, &request, &fee])?;
        let own = SendAuthorizationObjects::decode(chip, bytes, region, [&receipt])?;
        let mut context = objects.context().to_vec();
        context.extend_from_slice(own.context());
        Ok((objects, own, context))
    }
}

fn object_kinds() -> [ObjectKind; 4] {
    [
        ObjectKind::Credential,
        ObjectKind::Request,
        ObjectKind::FeeSchedule,
        ObjectKind::Receipt,
    ]
}

// Mirror the SendObjects/SendAuthorizationObjects same-tape bindings before admitting
// retained originals. These comparisons do not authenticate Q: prepare still verifies
// the fixed Q proof and every predecessor obligation. Semantic predicates, the step
// relation and map effects remain enforced by the circuits.
fn check_object_tapes(input: &Inputs, policy: OwnPolicy) -> Result<(), Error> {
    use crate::{operation_relation::state::rest_index, witness::core_index};

    for (kind, raw) in object_kinds().into_iter().zip(&input.objects) {
        if raw.len() != kind.body_len() + 64 {
            return Err(Error::Input);
        }
    }
    let [credential, request, fee, receipt] = &input.objects;
    let statement = &input.state.statement;
    let before = &input.state.before;
    let after = &input.state.after;
    // All offsets below are the fixed body schemas in objects/schema.rs.
    let le = |raw: &[u8], start: usize, len: usize| -> Result<Fp, Error> {
        let bytes = raw.get(start..start + len).ok_or(Error::Input)?;
        let mut repr = [0; 32];
        repr.get_mut(..len)
            .ok_or(Error::Input)?
            .copy_from_slice(bytes);
        Option::<Fp>::from(Fp::from_repr(repr)).ok_or(Error::Input)
    };
    let key = |raw: &[u8], start: usize| -> Result<[Fp; 4], Error> {
        if raw.get(start) != Some(&4) {
            return Err(Error::Input);
        }
        [17, 1, 49, 33]
            .map(|offset| {
                let bytes = raw
                    .get(start + offset..start + offset + 16)
                    .ok_or(Error::Input)?;
                Ok(Fp::from_u128(u128::from_be_bytes(
                    bytes.try_into().map_err(|_| Error::Input)?,
                )))
            })
            .into_iter()
            .collect::<Result<Vec<_>, Error>>()?
            .try_into()
            .map_err(|_| Error::Input)
    };
    for raw in [credential, request, receipt] {
        if raw[..2] != 1_u16.to_le_bytes() {
            return Err(Error::Input);
        }
    }
    let current = object_digest(ObjectKind::Credential, credential)?;
    if [
        before.core[core_index::CREDENTIAL],
        after.core[core_index::CREDENTIAL],
        before.lineage[8],
        after.lineage[8],
        statement[7],
    ]
    .iter()
    .any(|digest| *digest != current)
        || object_digest(ObjectKind::Request, request)? != statement[23]
    {
        return Err(Error::Input);
    }
    // The receiver signs only the Request terms, so its digest leaves the payer
    // fields to `bind_send`: payer wallet and account are the credential's (the
    // same offsets in both bodies) and the send ordinal is the statement's. Terms
    // enter the digest as canonical words; the fee schedule is checked below.
    if request[66..130] != credential[66..130] || le(request, 194, 16)? != statement[20] {
        return Err(Error::Input);
    }
    for offset in [210, 314, 354] {
        le(request, offset, 32)?;
    }
    let held = before.rest[rest_index::FEE_SCHEDULE];
    if le(request, 258, 32)? != held
        || (held != Fp::ZERO
            && (fee[..2] != 1_u16.to_le_bytes()
                || object_digest(ObjectKind::FeeSchedule, fee)? != held))
        || (held == Fp::ZERO && (le(request, 290, 16)? != Fp::ZERO || statement[22] != Fp::ZERO))
    {
        return Err(Error::Input);
    }
    // A zero held schedule deliberately permits any fixed-length dummy tape;
    // Send's circuit still commits its original bytes to the stage context.
    // The payment key is carried by continuity: the credential tape must still open it.
    let payment_key = key(credential, 130)?;
    if payment_key.as_slice() != &before.lineage[9..13] {
        return Err(Error::Input);
    }
    for (raw, offset, expected) in [
        (credential, 2, before.core[core_index::SCHEME]),
        (credential, 18, before.core[core_index::SCHEME + 1]),
        (credential, 195, Fp::from_u128(policy.provider[0])),
        (credential, 211, Fp::from_u128(policy.provider[1])),
    ] {
        if le(raw, offset, 16)? != expected {
            return Err(Error::Input);
        }
    }
    check_hard_own_receipt(receipt, &input.q[0].instances, payment_key)?;
    let digest = hash_with_domain(iroha_plonk_gadgets::statement::STATEMENT_DOMAIN, statement);
    let operation = hash_with_domain(
        u64::from_le_bytes(*b"kgwopid1"),
        &[
            before.lineage[6],
            before.lineage[7],
            statement[16],
            statement[17],
        ],
    );
    for (offset, len, expected) in [
        (2, 16, statement[3]),
        (18, 16, statement[4]),
        (34, 16, before.lineage[6]),
        (50, 16, before.lineage[7]),
        (66, 16, Fp::from_u128(policy.provider[0])),
        (82, 16, Fp::from_u128(policy.provider[1])),
        (98, 16, statement[9]),
        (114, 32, operation),
        (146, 32, statement[14]),
        (178, 32, statement[15]),
        (210, 32, digest),
        (306, 32, Fp::ZERO),
    ] {
        if le(receipt, offset, len)? != expected {
            return Err(Error::Input);
        }
    }
    // The sigma-only proof digest names the Payment carriers Λ does not consume; the
    // circuit requires it nonzero, as here.
    if le(receipt, 242, 32)? == Fp::ZERO || receipt[274..306].iter().all(|byte| *byte == 0) {
        return Err(Error::Input);
    }
    Ok(())
}

fn check_mask(input: &Inputs, mask: u8) -> Result<(), Error> {
    let expected = Fp::from(u64::from(mask));
    if mask > 3
        || input.state.before.core[21] != expected
        || input.state.after.core[21] != expected
        || input.state.statement[11] != expected
    {
        return Err(Error::Input);
    }
    Ok(())
}

/// Complete immutable four-mask Send source catalog. Construction is not release qualification.
pub struct Catalog {
    masks: [Prover; 4],
}
impl Catalog {
    /// Require exactly one installed source pipeline for each global Send selector2..5.
    /// # Errors
    /// A missing/reordered mask or another fixed provider/root policy.
    pub fn new(masks: [Prover; 4]) -> Result<Self, Error> {
        let first = masks[0].plan.relation.policy;
        for (mask, prover) in masks.iter().enumerate() {
            if usize::from(prover.plan.relation.mask) != mask
                || prover.plan.relation.policy.provider != first.provider
                || prover.plan.relation.policy.root != first.root
            {
                return Err(Error::Artifact);
            }
        }
        Ok(Self { masks })
    }
    /// Select from the exact original statement mask, then verify its predecessor/core and proofs.
    /// # Errors
    /// Noncanonical mask, differing opened core, source/tape or native proof/decide failure.
    pub fn prepare(&self, input: Inputs, budget: MemoryBudget) -> Result<Session<'_>, Error> {
        self.prepare_cancellable(input, budget, None)
    }
    /// Execute the same native check with an explicit operation signal.
    /// # Errors
    /// As the ordinary entry point, or cancellation without a partial verdict.
    pub fn prepare_cancellable(
        &self,
        input: Inputs,
        budget: MemoryBudget,
        cancellation: Option<&CancellationToken>,
    ) -> Result<Session<'_>, Error> {
        CancellationToken::checkpoint(cancellation)?;
        let repr = input.state.statement[11].to_repr();
        if repr[0] > 3 || repr[1..] != [0; 31] {
            return Err(Error::Input);
        }
        self.masks[usize::from(repr[0])].prepare_cancellable(input, budget, cancellation)
    }
}
