//! Production lean Load: one terminal A from exact signed tapes, with no W.
//!
//! The single A binds the hard original predecessor Omega and proves the Load
//! transition directly: arithmetic, unchanged fields and the depth32 recovery
//! insertion. There is no own sigma verifier. The same A binds the ordinary
//! receipt terms and authenticates the own Advance receipt on its one hard
//! signature Q under the predecessor's payment key; the credential digest and
//! payment key are carried by continuity, so the credential is not re-verified.
//! It folds the predecessor's carried Pallas claim and proof opening with that
//! Q's opening under the fixed four-slot terminal schedule. Every predecessor, Q
//! and generated proof is checked in full, and every carried Pasta claim is
//! decided. The terminal A is an input to the final Omega producer, never
//! monetary completion by itself. Runtime sessions use fixed installed artifacts;
//! no method generates keys, selects a witness profile or imports test implementations.
//! Installation reconstructs the same compiled circuit using unknown witnesses and
//! checks the original PK against its independently authenticated descriptor/VK and
//! fixed source. It creates no prepared operation, checkpoint or accepted claim.

use iroha_plonk::keys::{SourceAdmissionSealV2, SourceBoundViewV2};
#[path = "load/checkpoint.rs"]
mod checkpoint;

use super::Error;
use super::cells::{Cells, StageConfig};
use super::identity::{BoundV1, ProverInstanceV1};
use super::support::{
    artifact_metadata, decided_opening, object_digest, omega_instances, original_bounds, prove_a,
    push_pallas, terminal_digest, trivial_vesta_words, vesta_words,
};
use std::sync::Arc;

use ff::{Field, PrimeField};
use iroha_pasta::{Ep, Eq, Fp, Fq, msm::MemoryBudget, poseidon::hash_with_domain};
use iroha_plonk::{
    DescriptorBinding, ProverConfig, ProverRandomness, VerifyingKey,
    cs::{ConstraintSystem, CurveV1, InstanceType},
    frontend::{Circuit, Error as LayoutError, Layouter, Region, SimpleFloorPlanner},
    keys::pk::artifact::ReadConfig,
    pcs::ipa::PinnedParams,
};
use iroha_plonk_gadgets::{
    Word,
    bytes::{le_value, p_bytes_native, tape::BytesChip},
    p256::VerifyMode,
    statement::foreign_limbs,
};
use iroha_plonk_recursion::{
    AccumulatorT, FoldConfig, FoldInput, create_fold, obligation::ledger::Variant,
    verifier::VerifierChip,
};

use super::artifact::KeyArtifact;

use super::super::{
    AProofPlan, LineagePublicCells, SignatureQContext, bind_signature_q,
    context::{ContextInputs, ContextPlan, ContextPredecessor, ContextState},
    load::{LoadInputs, LoadObjects, LoadStagePlan},
    load_receipt::LoadReceiptCells,
    own::OwnPolicy,
    split::close_single,
    verify_predecessor, verify_q,
};
use crate::{
    admin_sigma::{LoadWitness, StateWitness},
    operation_relation::{map_effects::MapState, objects::ObjectKind, state::StateCells},
    private_fold::PrivateFoldBytes,
    q_signature::{QSignaturePlan, SignatureKey},
    tree::IndexedInsert,
};

#[cfg(test)]
#[path = "load/tests.rs"]
mod tests;

#[cfg(test)]
#[path = "load/capacity.rs"]
mod capacity;

/// Fixed Tagged3 native source profile; private inputs cannot choose another layout.
pub const SOURCE_RANGE_BUSES: usize = 3;
/// Exact source schedule: one terminal A and no W continuation.
pub const A_STAGE_COUNT: usize = 1;

/// Exact original Q proof and columns, retained by the source native producer.
#[derive(Clone, Debug)]
pub struct QInput {
    /// Descriptor-sized proof bytes.
    pub proof: Vec<u8>,
    /// Exact descriptor-shaped public columns; never a native acceptance verdict.
    pub instances: Vec<Vec<Fq>>,
}

/// Actual predecessor Omega proof and both canonical transported accumulator originals.
#[derive(Clone, Debug)]
pub struct PredecessorInput {
    /// Unframed, descriptor-sized predecessor Omega proof.
    pub proof: Vec<u8>,
    /// Exact544 canonical Pallas claim bytes.
    pub pallas: [u8; 544],
    /// Exact544 canonical Vesta claim bytes.
    pub vesta: [u8; 544],
}

/// Post-Advance originals for complete native Load lineage composition.
/// The G1 owner authenticates canonical custody objects before producing these typed
/// field transcripts and exact signed-body transcript||signature tapes.
#[derive(Clone, Debug)]
pub struct Inputs {
    /// Exact predecessor/successor core (`CORE_FIELDS`)/rest6/public18 and own statement26.
    pub state: LoadWitness,
    /// Exact ordinary receipt transcript from the retained canonical native object.
    pub receipt: [u8; LoadReceiptCells::BYTES],
    /// Own Advance receipt.
    pub objects: [Vec<u8>; 1],
    /// Exact depth32 recovery-map insertion witness, checked by the actual terminal A.
    pub insertion: IndexedInsert<Fp>,
    /// Own receipt signature Q.
    pub q: [QInput; 1],
    /// Actual predecessor proof; its key/profile comes from the installed Plan.
    pub predecessor: PredecessorInput,
}

/// Immutable complete Load circuit metadata from the authenticated native artifact owner.
#[derive(Clone, Debug)]
pub struct Plan {
    #[cfg(test)]
    pub(crate) initial_core30: bool,
    context: ContextPlan,
    policy: OwnPolicy,
    signatures: [QSignaturePlan; 1],
    predecessor_key: VerifyingKey<Ep>,
    pallas: PinnedParams<Ep>,
    vesta: PinnedParams<Eq>,
}
impl Plan {
    /// Pin the predecessor and the one partition `[[Q0]]` on an inline plan: a single
    /// terminal A proves the recovery and the own receipt beside the hard predecessor.
    /// Native must verify BLS finality before authorizing the receipt-bound Advance
    /// consumed by this relation. The one signature slot is hard: the own receipt
    /// under the predecessor payment key.
    /// # Errors
    /// Wrong variant/k/schema/stage count, absent predecessor or substituted fixed
    /// signature/key policy.
    pub fn new(
        operation: AProofPlan,
        policy: OwnPolicy,
        signatures: [QSignaturePlan; 1],
        predecessor_key: VerifyingKey<Ep>,
        pallas: PinnedParams<Ep>,
        vesta: PinnedParams<Eq>,
    ) -> Result<Self, Error> {
        if operation.frame().variant() != Variant::Load
            || !operation.is_inline()
            || operation.frame().part_source_k() != 16
            || operation.q_count() != 1
            || !operation.frame().has_predecessor()
        {
            return Err(Error::Artifact);
        }
        pallas.require_k(16).map_err(|_| Error::Artifact)?;
        vesta.require_k(16).map_err(|_| Error::Artifact)?;
        let predecessor = operation.omega().ok_or(Error::Artifact)?;
        let d = predecessor.binding().descriptor();
        if predecessor_key.descriptor_digest() != predecessor.binding().digest()
            || d.k != 16
            || d.instance_lengths != [1, 2, 16]
            || d.instance_types.as_deref()
                != Some(&[
                    InstanceType::Bounded,
                    InstanceType::Field,
                    InstanceType::Bounded,
                ])
        {
            return Err(Error::Artifact);
        }
        predecessor_key
            .kagemusha_digest(predecessor.binding())
            .map_err(|_| Error::Artifact)?;
        for (index, schema) in signatures.iter().enumerate() {
            let slots = schema.slots();
            let valid_keys = slots.len() == 1 && slots[0].key == SignatureKey::Variable;
            if !valid_keys || slots.iter().any(|slot| slot.mode != VerifyMode::Hard) {
                return Err(Error::Artifact);
            }
            let d = operation
                .q(index)
                .ok_or(Error::Artifact)?
                .verifier()
                .binding()
                .descriptor();
            if d.instance_lengths
                != [u32::try_from(schema.instance_length()).map_err(|_| Error::Artifact)?]
                || d.instance_types.as_deref() != Some(&QSignaturePlan::instance_types())
            {
                return Err(Error::Artifact);
            }
        }
        let context = crate::a_relation::schedule::compiled::OperationSchedule::for_variant(
            operation.frame().variant(),
        )
        .bind(
            operation,
            LoadObjects::context_specs()
                .map_err(|_| Error::Artifact)?
                .to_vec(),
        )
        .map_err(|_| Error::Artifact)?;
        if context.stage_count() != A_STAGE_COUNT {
            return Err(Error::Artifact);
        }
        LoadStagePlan::new(context.clone()).map_err(|_| Error::Artifact)?;
        Ok(Self {
            #[cfg(test)]
            initial_core30: false,
            context,
            policy,
            signatures,
            predecessor_key,
            pallas,
            vesta,
        })
    }
    /// Complete fixed source-bound context schema.
    #[must_use]
    pub const fn context(&self) -> &ContextPlan {
        &self.context
    }

    /// Verify all actual predecessor/Q proofs and both transported predecessor claims.
    /// Derive every Q opening from those checked originals.
    /// # Errors
    /// Wrong tape/length/schema or any native proof/full-accumulator failure.
    pub fn prepare(&self, input: Inputs, budget: MemoryBudget) -> Result<Prepared, Error> {
        self.prepare_cancellable(input, budget, None)
    }
    /// Execute the same native check with an explicit operation signal.
    /// # Errors
    /// As the ordinary entry point, or cancellation without a partial verdict.
    pub fn prepare_cancellable(
        &self,
        input: Inputs,
        budget: MemoryBudget,
        cancellation: Option<&iroha_pasta::CancellationToken>,
    ) -> Result<Prepared, Error> {
        iroha_pasta::CancellationToken::checkpoint(cancellation)?;
        check_receipt_tape(&input)?;
        for (kind, raw) in object_kinds().into_iter().zip(&input.objects) {
            if raw.len() != kind.body_len() + 64 {
                return Err(Error::Input);
            }
        }
        let pallas =
            AccumulatorT::<Ep>::from_bytes(&input.predecessor.pallas).map_err(|_| Error::Input)?;
        let vesta =
            AccumulatorT::<Eq>::from_bytes(&input.predecessor.vesta).map_err(|_| Error::Input)?;
        pallas.decide_cancellable(&self.pallas, budget, cancellation)?;
        vesta.decide_cancellable(&self.vesta, budget, cancellation)?;
        let program = self
            .context
            .operation()
            .omega()
            .ok_or(Error::Artifact)?
            .clone();
        let digest = self
            .predecessor_key
            .kagemusha_digest(program.binding())
            .map_err(|_| Error::Artifact)?;
        if input.state.predecessor.lineage[17] != digest {
            return Err(Error::Input);
        }
        let own = terminal_digest(&input.state.predecessor.lineage, &pallas.as_input())?;
        let public = omega_instances(own, &vesta)?;
        iroha_plonk::verifier::verify_full_cancellable(
            &self.pallas,
            program.binding(),
            &self.predecessor_key,
            &public,
            &input.predecessor.proof,
            budget,
            cancellation,
        )?;
        let opening = decided_opening(
            &self.pallas,
            program.binding(),
            &self.predecessor_key,
            &public,
            &input.predecessor.proof,
            budget,
            cancellation,
        )?;
        let mut openings = Vec::new();
        for (index, q) in input.q.iter().enumerate() {
            let fixed = self.context.operation().q(index).ok_or(Error::Artifact)?;
            iroha_plonk::verifier::verify_full_cancellable(
                fixed.verifier().params(),
                fixed.verifier().binding(),
                &fixed.key,
                &q.instances,
                &q.proof,
                budget,
                cancellation,
            )?;
            openings.push(decided_opening(
                fixed.verifier().params(),
                fixed.verifier().binding(),
                &fixed.key,
                &q.instances,
                &q.proof,
                budget,
                cancellation,
            )?);
        }
        let maps = Maps {
            #[cfg(test)]
            initial_core30: self.initial_core30,
            witness: input.state,
            receipt: input.receipt,
            insertion: input.insertion,
            objects: core::array::from_fn(|i| SignedTape {
                kind: object_kinds()[i],
                bytes: input.objects[i].clone(),
            }),
        };
        let predecessor = Predecessor {
            key: self.predecessor_key.clone(),
            proof: input.predecessor.proof,
            pallas,
            opening,
            vesta,
        };
        let source = Arc::new(Sources {
            maps,
            q_instances: input.q.each_ref().map(|q| q.instances.clone()).to_vec(),
            q_proofs: input.q.each_ref().map(|q| q.proof.clone()).to_vec(),
            q_openings: openings,
            signature_schema: self.signatures.to_vec(),
            predecessor,
            params: self.pallas.clone(),
            policy: self.policy,
        });
        Ok(Prepared {
            plan: self.clone(),
            source,
        })
    }
}

#[derive(Clone)]
struct Predecessor {
    key: VerifyingKey<Ep>,
    proof: Vec<u8>,
    pallas: AccumulatorT<Ep>,
    opening: FoldInput<Ep>,
    vesta: AccumulatorT<Eq>,
}
#[derive(Clone)]
struct Sources {
    maps: Maps,
    q_instances: Vec<Vec<Vec<Fq>>>,
    q_proofs: Vec<Vec<u8>>,
    q_openings: Vec<FoldInput<Ep>>,
    signature_schema: Vec<QSignaturePlan>,
    predecessor: Predecessor,
    params: PinnedParams<Ep>,
    policy: OwnPolicy,
}
#[derive(Clone)]
struct SignedTape {
    kind: ObjectKind,
    bytes: Vec<u8>,
}
impl SignedTape {
    fn digest(&self) -> Result<Fp, Error> {
        object_digest(self.kind, &self.bytes)
    }
}
#[derive(Clone)]
struct Maps {
    #[cfg(test)]
    initial_core30: bool,
    witness: LoadWitness,
    receipt: [u8; LoadReceiptCells::BYTES],
    insertion: IndexedInsert<Fp>,
    objects: [SignedTape; 1],
}
// Circuit-only witness views. Optional claims become unknown circuit cells;
// none of these types can create Prepared or a verified terminal.
#[derive(Clone)]
struct CircuitPredecessor {
    key: VerifyingKey<Ep>,
    proof: Vec<u8>,
    pallas: Option<FoldInput<Ep>>,
    vesta: Option<AccumulatorT<Eq>>,
}
#[derive(Clone)]
struct CircuitSources {
    maps: Maps,
    q_instances: Vec<Vec<Vec<Fq>>>,
    q_proofs: Vec<Vec<u8>>,
    signature_schema: Vec<QSignaturePlan>,
    predecessor: CircuitPredecessor,
    params: PinnedParams<Ep>,
    policy: OwnPolicy,
}

/// Complete single terminal Load A circuit. Keys are fixed by native assembly;
/// source evidence, original tapes and the terminal fold remain private witnesses.
#[derive(Clone)]
pub struct StageCircuit {
    source: Arc<CircuitSources>,
    plan: ContextPlan,
    fold: PrivateFoldBytes,
    known: bool,
}
impl StageCircuit {
    // Installation specimens supply dimensions and unknown values only. They never
    // pass through Plan::prepare or construct a verified opening or terminal.
    fn blank(plan: &Plan) -> Result<Self, Error> {
        let operation = plan.context.operation();
        let predecessor = operation.omega().ok_or(Error::Artifact)?;
        let state = StateWitness {
            core: [Fp::ZERO; crate::witness::CORE_FIELDS],
            rest: [Fp::ZERO; 6],
            lineage: [Fp::ZERO; 18],
        };
        let mut q_instances = Vec::new();
        let mut q_proofs = Vec::new();
        for index in 0..operation.q_count() {
            let q = operation.q(index).ok_or(Error::Artifact)?;
            q_instances.push(
                q.verifier()
                    .binding()
                    .descriptor()
                    .instance_lengths
                    .iter()
                    .map(|length| vec![Fq::ZERO; *length as usize])
                    .collect(),
            );
            q_proofs.push(vec![0; q.verifier().proof_length()]);
        }
        let source = CircuitSources {
            maps: Maps {
                #[cfg(test)]
                initial_core30: plan.initial_core30,
                witness: LoadWitness {
                    predecessor: state,
                    successor: state,
                    statement: [Fp::ZERO; 26],
                },
                receipt: [0; LoadReceiptCells::BYTES],
                insertion: IndexedInsert {
                    leaf: crate::tree::IndexedLeaf::default(),
                    leaf_slot: 0,
                    leaf_siblings: [Fp::ZERO; 32],
                    slot: 1,
                    slot_siblings: [Fp::ZERO; 32],
                },
                objects: object_kinds().map(|kind| SignedTape {
                    kind,
                    bytes: vec![0; kind.body_len() + 64],
                }),
            },
            q_instances,
            q_proofs,
            signature_schema: plan.signatures.to_vec(),
            predecessor: CircuitPredecessor {
                key: plan.predecessor_key.clone(),
                proof: vec![0; predecessor.proof_length()],
                pallas: None,
                vesta: None,
            },
            params: plan.pallas.clone(),
            policy: plan.policy,
        };
        Ok(Self {
            source: Arc::new(source),
            plan: plan.context.clone(),
            fold: PrivateFoldBytes::unknown(),
            known: false,
        })
    }
}

impl StageCircuit {
    fn cells(&self) -> Cells {
        Cells { known: self.known }
    }
    fn state(
        &self,
        chip: &mut VerifierChip<Ep>,
        region: &mut Region<'_, Fp>,
        witness: &StateWitness,
    ) -> Result<(StateCells, LineagePublicCells), LayoutError> {
        let cells = self.cells();
        #[cfg(test)]
        if self.source.maps.initial_core30 {
            let core = cells.words(chip, region, &witness.core)?;
            let rest = cells.words(chip, region, &witness.rest)?;
            let state =
                crate::admin_sigma::core30_initial::open_initial_state(chip, region, &core, &rest)?;
            return Ok((state, cells.lineage(chip, region, &witness.lineage)?));
        }
        cells.state(chip, region, witness)
    }
    // The whole Load relation in one stage: the hard predecessor, the recovery
    // insertion, the receipt terms and the own receipt on the single hard Q, then
    // the fixed four-slot terminal fold and the final frame.
    fn assign(
        &self,
        chip: &mut VerifierChip<Ep>,
        bytes: &mut BytesChip<Fp>,
        region: &mut Region<'_, Fp>,
    ) -> Result<Vec<Word<Fp>>, LayoutError> {
        let cells = self.cells();
        let maps = &self.source.maps;
        let (old, pred_public) = self.state(chip, region, &maps.witness.predecessor)?;
        let (new, next_public) = self.state(chip, region, &maps.witness.successor)?;
        let statement = cells.statement(chip, region, Variant::Load, &maps.witness.statement)?;
        let objects = [maps.receipt.as_slice(), &maps.objects[0].bytes].map(|raw| cells.bytes(raw));
        let objects =
            LoadObjects::decode(chip, bytes, region, objects.each_ref().map(Vec::as_slice))?;
        let insertion = cells.insertion(&mut chip.uint(), region, &maps.insertion)?;
        let q_instances = self
            .source
            .q_instances
            .iter()
            .map(|columns| cells.instances(chip, region, columns))
            .collect::<Result<Vec<_>, _>>()?;
        let pp = cells.pallas(chip, region, self.source.predecessor.pallas.as_ref())?;
        let pv = cells.vesta(chip, region, self.source.predecessor.vesta.as_ref())?;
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
            objects: objects.context(),
            modes: &[],
            pallas_corrections: &[],
            vesta_corrections: &[],
            receive_results: None,
        };
        let key = cells.key(chip, region, &self.source.predecessor.key)?;
        let proof = cells.carrier(chip, bytes, region, &self.source.predecessor.proof)?;
        let pred = verify_predecessor(
            chip,
            region,
            self.plan.operation(),
            &key,
            &pred_public,
            &next_public,
            &pp,
            &pv,
            &proof,
        )?;
        // The single stage owns the one hard own-receipt Q and both Load tasks.
        let index = match self.plan.q_partition(0) {
            Some(&[index]) => index,
            _ => return Err(LayoutError::Synthesis),
        };
        let columns = q_instances.get(index).ok_or(LayoutError::Synthesis)?;
        let proof = cells.carrier(
            chip,
            bytes,
            region,
            self.source
                .q_proofs
                .get(index)
                .ok_or(LayoutError::Synthesis)?,
        )?;
        let verified = verify_q(chip, region, self.plan.operation(), index, columns, &proof)?;
        let slots = bind_signature_q(
            chip,
            region,
            self.plan.operation(),
            index,
            self.source
                .signature_schema
                .get(index)
                .ok_or(LayoutError::Synthesis)?,
            &verified,
        )?;
        LoadStagePlan::new(self.plan.clone())?.constrain_stage(
            chip,
            region,
            0,
            &objects,
            self.source.policy,
            LoadInputs {
                predecessor: MapState {
                    state: &old,
                    lineage: &pred_public,
                },
                successor: MapState {
                    state: &new,
                    lineage: &next_public,
                },
                statement: &statement,
                signatures: slots.slots(),
            },
            Some(&insertion),
            Some(SignatureQContext {
                bundle: &slots,
                instances: columns,
            }),
        )?;
        let fold = cells.carrier(chip, bytes, region, &self.fold)?;
        close_single(
            chip,
            region,
            &self.plan,
            &input,
            &pred,
            std::slice::from_ref(slots.verified()),
            &fold,
            &self.source.params,
            &next_public,
        )
    }
}
impl Circuit<Fp> for StageCircuit {
    type Config = StageConfig;
    type FloorPlanner = SimpleFloorPlanner;
    type Params = ();
    fn without_witnesses(&self) -> Self {
        Self {
            known: false,
            fold: PrivateFoldBytes::unknown(),
            ..self.clone()
        }
    }
    fn configure(meta: &mut ConstraintSystem<Fp>) -> StageConfig {
        StageConfig::configure(meta, SOURCE_RANGE_BUSES)
    }
    fn synthesize(
        &self,
        config: StageConfig,
        mut layouter: impl Layouter<Fp>,
    ) -> Result<(), LayoutError> {
        let (mut chip, mut bytes) = config.chips(&mut layouter)?;
        let out = layouter.assign_region(
            || "complete production Load A",
            |mut region| self.assign(&mut chip, &mut bytes, &mut region),
        )?;
        config.expose(&mut layouter, &out)
    }
}

/// Checked original source coupled to the fixed complete Load plan.
#[derive(Clone)]
pub struct Prepared {
    plan: Plan,
    source: Arc<Sources>,
}
impl Prepared {
    // The checked terminal fold over the hard predecessor's carried Pallas claim and
    // proof opening, then this stage's Q openings, padded with the pinned trivial
    // claim to the four fixed slots `close_single` verifies; the folded claim is
    // completely decided before any circuit uses it.
    fn stage(
        &self,
        tape: iroha_plonk_recursion::FoldTape<Ep>,
        config: &FoldConfig,
    ) -> Result<(StageCircuit, Vec<Fp>, AccumulatorT<Ep>), Error> {
        let source = &self.source;
        let mut claims = vec![
            source.predecessor.pallas.as_input(),
            source.predecessor.opening.clone(),
        ];
        for index in self.plan.context.q_partition(0).ok_or(Error::Artifact)? {
            claims.push(
                source
                    .q_openings
                    .get(*index)
                    .ok_or(Error::Artifact)?
                    .clone(),
            );
        }
        let purpose = crate::private_fold::terminal_inputs(&self.plan.pallas, &mut claims, config)?;
        let (fold, pallas) = create_fold(&self.plan.pallas, &claims, tape, purpose, config)?;
        pallas.decide_cancellable(
            &self.plan.pallas,
            config.kernel_budget,
            config.cancellation.as_ref(),
        )?;
        let public = terminal_public(
            &source.maps.witness.successor.lineage,
            &pallas.as_input(),
            &source.predecessor.vesta.as_input(),
        )?;
        Ok((
            self.circuit(PrivateFoldBytes::from_fold(fold)),
            public,
            pallas,
        ))
    }
    fn circuit(&self, fold: PrivateFoldBytes) -> StageCircuit {
        let source = &self.source;
        StageCircuit {
            source: Arc::new(CircuitSources {
                maps: source.maps.clone(),
                q_instances: source.q_instances.clone(),
                q_proofs: source.q_proofs.clone(),
                signature_schema: source.signature_schema.clone(),
                predecessor: CircuitPredecessor {
                    key: source.predecessor.key.clone(),
                    proof: source.predecessor.proof.clone(),
                    pallas: Some(source.predecessor.pallas.as_input()),
                    vesta: Some(source.predecessor.vesta.clone()),
                },
                params: source.params.clone(),
                policy: source.policy,
            }),
            plan: self.plan.context.clone(),
            fold,
            known: true,
        }
    }
    /// Build the actual terminal A relation and exact public frame from checked originals.
    /// The tape randomizes the actual terminal fold; it does not choose a profile or
    /// an obligation list.
    /// # Errors
    /// A failed exact four-slot terminal fold or complete decide.
    pub fn terminal_circuit(
        &self,
        tape: iroha_plonk_recursion::FoldTape<Ep>,
        config: &FoldConfig,
    ) -> Result<(StageCircuit, Vec<Fp>), Error> {
        let (circuit, public, _) = self.stage(tape, config)?;
        Ok((circuit, public))
    }

    // Durable source identity of a terminal checkpoint: the fixed schedule, the
    // statement, both state halves, the predecessor's transported claims, every Q
    // public value and every original object tape.
    fn context_digest(&self) -> Result<Fp, Error> {
        let source = &self.source;
        let mut words = self.plan.context.schema().to_vec();
        words.extend(source.maps.witness.statement);
        let old = &source.maps.witness.predecessor;
        let new = &source.maps.witness.successor;
        words.extend(old.core);
        words.extend(old.rest);
        words.extend(old.lineage);
        push_pallas(&mut words, &source.predecessor.pallas.as_input())?;
        words.extend(vesta_words(&source.predecessor.vesta.as_input()));
        words.extend(new.core);
        words.extend(new.rest);
        words.extend(new.lineage);
        for value in source.q_instances.iter().flatten().flatten() {
            words.extend(foreign_limbs(value).map(Fp::from_u128));
        }
        let specs = LoadObjects::context_specs().map_err(|_| Error::Artifact)?;
        for (i, spec) in specs.into_iter().enumerate() {
            let (raw, digest): (&[u8], Fp) = if i == 0 {
                (
                    &source.maps.receipt,
                    p_bytes_native(LoadReceiptCells::DOMAIN, &source.maps.receipt),
                )
            } else {
                (
                    &source.maps.objects[i - 1].bytes,
                    source.maps.objects[i - 1].digest()?,
                )
            };
            if raw.len() != usize::try_from(spec.capacity).map_err(|_| Error::Input)? {
                return Err(Error::Input);
            }
            let mut bytes = spec.capacity.to_le_bytes().to_vec();
            bytes.extend(raw);
            let mut tape = vec![
                Fp::from(u64::from(spec.tag)),
                Fp::from(u64::from(spec.capacity)),
            ];
            for chunk in bytes.chunks(31) {
                tape.push(le_value::<Fp>(chunk).ok_or(Error::Input)?);
            }
            words.extend([
                digest,
                Fp::from(u64::from(spec.capacity)),
                hash_with_domain(u64::from_le_bytes(*b"kgwctap1"), &tape),
            ]);
        }
        Ok(hash_with_domain(u64::from_le_bytes(*b"kgwctx_1"), &words))
    }
}

/// Single terminal Load A verifier metadata with no retained proving polynomials or PK bytes.
/// Installation authenticates the plan and verifier identity independently;
/// metadata consistency alone grants no source/catalog or wallet-open authority.
/// TODO(G3/G4): connect the complete authenticated producer catalog and original
/// G1 preparation before enabling the Native wallet owner.
pub struct Prover {
    plan: Plan,
    terminal: KeyArtifact<Eq>,
    // Process-local instance identity; only this instance resumes its sessions.
    identity: ProverInstanceV1,
}
impl Prover {
    /// Exact installed source plan and receipt-bound custody policy.
    pub const fn plan(&self) -> &Plan {
        &self.plan
    }

    /// Mount the terminal A verifier metadata without retaining any proving key.
    ///
    /// The native owner authenticates the complete scheme/provider/root, predecessor,
    /// Q key, signature slot and compiled-source catalog independently of inputs.
    /// The import reconstructs the exact unknown source and validates original
    /// tables and commitments; proving borrows only that key and checks its identity
    /// before any proof or fold. Metadata matching alone is not source authority.
    /// # Errors
    /// Wrong profile, curve, public schema or installed source descriptor.
    pub fn from_artifacts(plan: Plan, terminal: KeyArtifact<Eq>) -> Result<Self, Error> {
        artifact_metadata(&terminal, CurveV1::Vesta, &[69], &[InstanceType::Bounded])?;
        let expected =
            super::artifact::source_descriptor::<StageCircuit>(()).ok_or(Error::Artifact)?;
        if terminal.binding() != &expected {
            return Err(Error::Artifact);
        }
        Ok(Self {
            plan,
            terminal,
            identity: ProverInstanceV1::fresh(),
        })
    }

    /// Import exactly one terminal A original against the fixed unknown source.
    /// This uses unknown source inputs, never creates accepted claims, and returns
    /// a compact source-admission seal without constructing proving FFTs or masks.
    /// # Errors
    /// Original/domain cap, changed source/table/commitments or full installed-key mismatch.
    pub fn import_terminal(
        &self,
        original: &[u8],
        config: ReadConfig,
    ) -> Result<SourceAdmissionSealV2<Eq>, Error> {
        self.import_terminal_cancellable(original, config, None)
    }
    /// Import the same original with an explicit operation cancellation signal.
    /// # Errors
    /// As the ordinary import, or cancellation without a partial installed key.
    pub fn import_terminal_cancellable(
        &self,
        original: &[u8],
        config: ReadConfig,
        cancellation: Option<&iroha_pasta::CancellationToken>,
    ) -> Result<SourceAdmissionSealV2<Eq>, Error> {
        self.import_terminal_with_admission_cancellable(
            original,
            config,
            crate::original_admission::OriginalAdmission::Strict,
            cancellation,
        )
    }

    /// Admit an exact original through an explicitly selected closed built-in source.
    /// All typed plan, source-profile and installed-key checks remain mandatory.
    /// The member attests only its pinned relation. The installation owner must
    /// bind this supplied plan to the complete selected built-in profile; a
    /// same-schema foreign plan is not certified by membership. Proof-time source
    /// reconstruction remains mandatory and rejects a different actual source.
    /// # Errors
    /// The ordinary importer errors, closed-member mismatch, or cancellation.
    pub fn import_terminal_builtin_cancellable(
        &self,
        original: &[u8],
        config: ReadConfig,
        member: iroha_plonk::keys::BuiltinSourceMemberV1,
        cancellation: Option<&iroha_pasta::CancellationToken>,
    ) -> Result<SourceAdmissionSealV2<Eq>, Error> {
        self.import_terminal_with_admission_cancellable(
            original,
            config,
            crate::original_admission::OriginalAdmission::Builtin(member),
            cancellation,
        )
    }

    fn import_terminal_with_admission_cancellable(
        &self,
        original: &[u8],
        config: ReadConfig,
        admission: crate::original_admission::OriginalAdmission,
        cancellation: Option<&iroha_pasta::CancellationToken>,
    ) -> Result<SourceAdmissionSealV2<Eq>, Error> {
        iroha_pasta::CancellationToken::checkpoint(cancellation)?;
        original_bounds(original, self.terminal.binding().n(), config)?;
        let source = self.plan.source_circuit()?;
        let key = admission.admit(
            original,
            self.terminal.binding(),
            self.terminal.key(),
            &self.plan.vesta,
            &source,
            config,
            cancellation,
        )?;
        self.terminal
            .require_source_bound(&key.view())
            .map_err(|_| Error::Artifact)?;
        let (_, _, seal) = key.into_parts();
        Ok(seal)
    }

    /// Bind a previously source-admitted seal to this exact installed terminal A.
    /// This borrows existing metadata and retains no proving polynomials.
    /// # Errors
    /// Wrong descriptor/verifier identity or cooperative cancellation.
    pub fn bind_terminal<'a>(
        &'a self,
        seal: &'a SourceAdmissionSealV2<Eq>,
        cancellation: Option<&iroha_pasta::CancellationToken>,
    ) -> Result<SourceBoundViewV2<'a, Eq>, Error> {
        iroha_pasta::CancellationToken::checkpoint(cancellation)?;
        let artifact = &self.terminal;
        seal.bind(artifact.binding(), artifact.key(), cancellation)
            .map_err(Error::from)
    }

    /// Check all original proofs/tapes and create a session using only installed artifacts.
    /// # Errors
    /// Any predecessor/Q proof, transported decide or same-tape mismatch.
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
        cancellation: Option<&iroha_pasta::CancellationToken>,
    ) -> Result<Session<'_>, Error> {
        iroha_pasta::CancellationToken::checkpoint(cancellation)?;
        Ok(Session {
            prover: self,
            prepared: self.plan.prepare_cancellable(input, budget, cancellation)?,
        })
    }
    /// Resume a session retained from this exact prover instance.
    ///
    /// Nothing is re-read or re-verified: `prepare` on this instance verified the
    /// retained preparation. A durable terminal checkpoint must still be restored
    /// strictly from its bytes.
    /// # Errors
    /// `Error::Input` when the state was retained from another prover instance,
    /// including an identically installed one; the state is dropped.
    pub fn resume(&self, retained: RetainedSession) -> Result<Session<'_>, Error> {
        let prepared = self.identity.admit(retained.0).map_err(|_| Error::Input)?;
        Ok(Session {
            prover: self,
            prepared,
        })
    }
    /// Fixed descriptor of the single terminal checkpoint/proof stage.
    #[must_use]
    pub fn descriptors(&self) -> [&DescriptorBinding; 1] {
        [self.terminal.binding()]
    }
}

impl Plan {
    /// Reconstruct the one fixed unknown terminal source for offline key tooling.
    /// This produces no prepared input, proof, checkpoint or monetary authority.
    /// # Errors
    /// A missing fixed predecessor or Q verifier.
    pub fn source_circuit(&self) -> Result<StageCircuit, Error> {
        StageCircuit::blank(self)
    }
}

/// Source-bound session over the fixed installed Load artifact.
pub struct Session<'a> {
    prover: &'a Prover,
    prepared: Prepared,
}

/// A Load session's verified preparation, detached between fold calls.
///
/// Only `Session::into_retained` creates one, and only `Prover::resume` on the
/// prover instance that prepared it consumes it. It is move-only, process-local
/// and never serialized or built from bytes. It holds the checked originals and
/// their decided claims, but no proving key, original-store handle or durable
/// checkpoint.
pub struct RetainedSession(BoundV1<Prepared>);

impl Session<'_> {
    /// Detach this session's verified preparation so a later fold call can resume
    /// it on the same prover instance instead of preparing again.
    #[must_use]
    pub fn into_retained(self) -> RetainedSession {
        RetainedSession(self.prover.identity.bind(self.prepared))
    }

    /// Prove the single terminal A under its installed key. The tape randomizes the
    /// fixed four-slot terminal fold of the predecessor's carried Pallas claim and
    /// proof opening with the own-receipt Q opening; the proof, its own opening and
    /// the folded claim are verified and decided before they are returned.
    /// # Errors
    /// Fixed artifact/circuit mismatch, failed fold, proof or complete decide.
    pub fn terminal(
        &self,
        key: &SourceBoundViewV2<'_, Eq>,
        tape: iroha_plonk_recursion::FoldTape<Ep>,
        fold: &FoldConfig,
        randomness: ProverRandomness,
        config: ProverConfig,
    ) -> Result<Terminal, Error> {
        let cancellation = config.cancellation.or(fold.cancellation.as_ref());
        let config = ProverConfig {
            cancellation,
            ..config
        };
        let mut normalized_fold = fold.clone();
        normalized_fold.cancellation = cancellation.cloned();
        let fold = &normalized_fold;

        self.prover
            .terminal
            .require_source_bound(key)
            .map_err(|_| Error::Artifact)?;
        let (circuit, public, pallas) = self.prepared.stage(tape, fold)?;
        let (proof, opening) = prove_a(
            &self.prepared.plan.vesta,
            key,
            &circuit,
            &public,
            randomness,
            config,
            fold.kernel_budget,
        )?;
        Ok(Terminal {
            proof,
            instances: public,
            pallas,
            predecessor_vesta: self.prepared.source.predecessor.vesta.clone(),
            opening,
        })
    }
    /// Restore the terminal A from its original proof and exact544 carried Pallas
    /// claim. The frame is rederived from this session's originals and that decided
    /// claim; the proof and its own opening are verified in full.
    /// # Errors
    /// Noncanonical/mismatching claim, changed source context, wrong proof or failed decide.
    pub fn restore_terminal(
        &self,
        proof: Vec<u8>,
        pallas: &[u8],
        budget: MemoryBudget,
    ) -> Result<Terminal, Error> {
        self.restore_terminal_cancellable(proof, pallas, budget, None)
    }
    /// Execute the same native check with an explicit operation signal.
    /// # Errors
    /// As the ordinary entry point, or cancellation without a partial verdict.
    pub fn restore_terminal_cancellable(
        &self,
        proof: Vec<u8>,
        pallas: &[u8],
        budget: MemoryBudget,
        cancellation: Option<&iroha_pasta::CancellationToken>,
    ) -> Result<Terminal, Error> {
        iroha_pasta::CancellationToken::checkpoint(cancellation)?;
        let pallas = AccumulatorT::<Ep>::from_bytes(pallas).map_err(|_| Error::Input)?;
        pallas.decide_cancellable(&self.prepared.plan.pallas, budget, cancellation)?;
        let source = &self.prepared.source;
        let public = terminal_public(
            &source.maps.witness.successor.lineage,
            &pallas.as_input(),
            &source.predecessor.vesta.as_input(),
        )?;
        let key = &self.prover.terminal;
        iroha_plonk::verifier::verify_full_cancellable(
            &self.prepared.plan.vesta,
            key.binding(),
            key.key(),
            std::slice::from_ref(&public),
            &proof,
            budget,
            cancellation,
        )?;
        let opening = decided_opening(
            &self.prepared.plan.vesta,
            key.binding(),
            key.key(),
            std::slice::from_ref(&public),
            &proof,
            budget,
            cancellation,
        )?;
        Ok(Terminal {
            proof,
            instances: public,
            pallas,
            predecessor_vesta: source.predecessor.vesta.clone(),
            opening,
        })
    }
}

/// Actual terminal A proof and every distinct obligation consumed by the final Omega producer.
#[derive(Clone, Debug)]
pub struct Terminal {
    /// Original terminal A proof under its installed key.
    pub proof: Vec<u8>,
    /// Exact homogeneous69-word public frame.
    pub instances: Vec<Fp>,
    /// Full Pallas claim bound through `D_A`: the checked terminal fold of the
    /// predecessor's carried claim and proof opening with the own-receipt Q opening.
    pub pallas: AccumulatorT<Ep>,
    /// Full predecessor Vesta obligation, distinct from the A opening.
    pub predecessor_vesta: AccumulatorT<Eq>,
    /// Actual terminal A own opening, a separate final Omega slot.
    pub opening: FoldInput<Eq>,
}

fn object_kinds() -> [ObjectKind; 1] {
    [ObjectKind::Receipt]
}

// LoadObjects::bind_finalized_terms constrains the same digest in the terminal A.
// Refuse changed retained originals before verifying the predecessor/Q proofs, whose
// own receipt binds this statement. This is not a native BLS/finality verdict: that
// authority belongs to the wallet before it authorizes the original Advance.
fn check_receipt_tape(input: &Inputs) -> Result<(), Error> {
    let digest = p_bytes_native::<Fp>(LoadReceiptCells::DOMAIN, &input.receipt);
    if input.state.statement[17] != digest {
        return Err(Error::Input);
    }
    Ok(())
}

// The final frame `close_single` emits: `D_A` over the successor lineage and the
// terminal fold's Pallas claim, then the pinned trivial part (no sigma verifier),
// the hard predecessor Vesta claim and the absent incoming slot.
fn terminal_public(
    fields: &[Fp; 18],
    pallas: &FoldInput<Ep>,
    predecessor: &FoldInput<Eq>,
) -> Result<Vec<Fp>, Error> {
    let mut words = vec![terminal_digest(fields, pallas)?, Fp::from(16)];
    let trivial = trivial_vesta_words()?;
    words.extend(&trivial);
    words.extend(vesta_words(predecessor));
    words.extend(&trivial);
    words.extend([Fp::ZERO, Fp::ONE, Fp::ZERO]);
    words.extend(&trivial[..4]);
    if words.len() != 69 {
        return Err(Error::Input);
    }
    Ok(words)
}
