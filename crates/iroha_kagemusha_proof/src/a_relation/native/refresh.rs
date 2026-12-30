//! Installed native Refresh composition with exact signed originals and fixed owners.
//!
//! Each variant pins its source schedule, installed keys and every Q/map obligation.
//! No operation is monetarily complete before its admitted final Omega and durable
//! wallet commit.
//! TODO: qualify the metadata-rebuild producer and final wrappers under the full terminal
//! catalog. Earlier eager-key component parity does not qualify current memory usage.

use ff::{Field, PrimeField};
use iroha_pasta::{
    CancellationToken, Ep, Eq, Fp, Fq, msm::MemoryBudget, poseidon::hash_with_domain,
};
use iroha_plonk::{
    VerifyingKey,
    frontend::{Error as LayoutError, Layouter, Region},
    pcs::ipa::PinnedParams,
};
use iroha_plonk_gadgets::bytes::{
    le_value,
    tape::{BytesChip, SegmentSpec},
};
use iroha_plonk_recursion::{FoldInput, K, obligation::ledger::Variant, verifier::VerifierChip};

pub use super::staged::{PredecessorInput, QInput, Terminal};
use super::{
    Error,
    cells::{Cells, StageConfig},
    staged::{self, Stage, StagedRelation},
    support::{exact_context, internal_context, object_digest},
};
use crate::{
    a_relation::{
        AProofPlan, LINEAGE_FIELDS, SigmaBindingCells, bind_signature_q,
        context::{ContextInputs, ContextPlan, ContextPredecessor, ContextState},
        own::OwnPolicy,
        refresh::{QuotaCommitmentCells, RefreshObjects, RefreshStagePlan, RefreshStageWitness},
        schedule::{self, OperationTask, compiled::OperationSchedule},
        verify_q, verify_sigma,
    },
    admin_sigma::{RefreshKind, RefreshUpdateWitness, RefreshWitness, StateWitness},
    operation_relation::{
        objects::ObjectKind, quota_refresh::QuotaRebuildCells, statement::StatementCells,
    },
    q_signature::QSignaturePlan,
};

#[cfg(test)]
#[path = "refresh/tests.rs"]
mod tests;

/// Immutable complete Refresh circuit metadata of one variant.
pub type Plan = staged::Plan<Relation>;
/// Checked originals coupled to the fixed complete Refresh plan.
pub type Prepared = staged::Prepared<Relation>;
/// Installed A stage circuit; checkpoint order selects its stage.
pub type StageCircuit = Stage<Relation>;
/// Installed Refresh verifier metadata, without proving buffers.
pub type Prover = staged::Prover<Relation>;
/// Source-bound Refresh session.
pub type Session<'a> = staged::Session<'a, Relation>;
/// Verified Refresh preparation detached between fold calls.
pub type RetainedSession = staged::RetainedSession<Relation>;
/// Fully verified Refresh A checkpoint.
pub type ACheckpoint = staged::ACheckpoint<Relation>;
/// Fully verified Refresh W checkpoint.
pub type WCheckpoint = staged::WCheckpoint<Relation>;

/// Exact fixed64 arrays carried across the mandatory quota root/merge owners.
#[derive(Clone, Debug)]
pub struct QuotaInput {
    /// Previous `(kind,start,end,used)` leaves in canonical slot order.
    pub old: [[Fp; 4]; 64],
    /// Signed replacement `(kind,start,end,limit)` windows in slot order.
    pub windows: [[Fp; 4]; 64],
    /// Successor usage aligned with the replacement windows.
    pub used: [Fp; 64],
    /// Original signed share issue time.
    pub issued: Fp,
    /// Original signed count of non-padding windows.
    pub window_count: Fp,
}
impl QuotaInput {
    fn commitments(&self) -> [Fp; 5] {
        let hash = |tag: u64, count: u64, fields: Vec<Fp>| {
            let mut words = vec![Fp::from(tag), Fp::from(count)];
            words.extend(fields);
            hash_with_domain(u64::from_le_bytes(*b"kgwciw_1"), &words)
        };
        [
            hash(7, 256, self.old.iter().flatten().copied().collect()),
            hash(8, 256, self.windows.iter().flatten().copied().collect()),
            hash(9, 64, self.used.to_vec()),
            self.issued,
            self.window_count,
        ]
    }
}

/// Post-Advance originals for the complete fixed Refresh relation.
#[derive(Clone, Debug)]
pub struct Inputs {
    /// Exact predecessor/successor core29/rest6/public18 and own statement26.
    pub state: RefreshWitness,
    /// Original unframed sigma also exported by Q0.
    pub sigma: Vec<u8>,
    /// Update certificate/update/receipt/current certificate/current credential.
    pub objects: [Vec<u8>; 5],
    /// Exact arrays and signed issue/count, present only for Quota.
    pub quota: Option<QuotaInput>,
    /// Own sigma Q, update/receipt/certificate Q, current credential/certificate Q.
    pub q: [QInput; 3],
    /// Actual predecessor proof and both original transported claims.
    pub predecessor: PredecessorInput,
}

/// Fixed owners of one installed Refresh variant.
#[derive(Clone, Debug)]
pub struct Relation {
    stages: RefreshStagePlan,
    signatures: [QSignaturePlan; 2],
}

/// Checked Refresh originals beside the Q and predecessor proofs.
pub struct Originals {
    witness: RefreshWitness,
    quota: Option<QuotaInput>,
    objects: [Vec<u8>; 5],
    sigma: Vec<u8>,
}

impl Plan {
    /// Pin the exact four- or seven-stage schedule and both hard signature schemas.
    /// The variant is an installed key property, never chosen by private data.
    /// # Errors
    /// Wrong variant/k/schema, absent predecessor or foreign fixed artifact shape.
    pub fn new(
        operation: AProofPlan,
        policy: OwnPolicy,
        predecessor_key: VerifyingKey<Ep>,
        pallas: PinnedParams<Ep>,
        vesta: PinnedParams<Eq>,
    ) -> Result<Self, Error> {
        let variant = operation.frame().variant();
        let specs = RefreshObjects::context_specs(variant).map_err(|_| Error::Artifact)?;
        if operation.frame().part_source_k() != 12
            || operation.q_count() != 3
            || !operation.frame().has_predecessor()
            || operation.sigma_slots() != 1
            || operation
                .sigma_class(0)
                .ok_or(Error::Artifact)?
                .verifier()
                .binding()
                .descriptor()
                .k
                != 12
        {
            return Err(Error::Artifact);
        }
        let signatures =
            RefreshStagePlan::signature_schemas(policy).map_err(|_| Error::Artifact)?;
        let context = OperationSchedule::for_variant(variant)
            .bind(operation, specs)
            .map_err(|_| Error::Artifact)?;
        let stages = RefreshStagePlan::new(context, policy).map_err(|_| Error::Artifact)?;
        Self::installed(
            Relation { stages, signatures },
            predecessor_key,
            pallas,
            vesta,
        )
    }

    fn variant(&self) -> Variant {
        self.context().operation().frame().variant()
    }
}

impl StagedRelation for Relation {
    const FRAME: &'static str = "iroha.kagemusha.native.refresh.checkpoint.v1";
    // Quota adds three authenticated root owners and one exact matching owner.
    const A_STAGES: &'static [usize] = &[4, 7];
    const INTERNAL_RANGE_BUSES: usize = 3;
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
        let variant = plan.variant();
        for (kind, raw) in object_kinds(variant)?.into_iter().zip(&input.objects) {
            if raw.len() != kind.body_len() + 64 {
                return Err(Error::Input);
            }
        }
        let class = plan
            .context()
            .operation()
            .sigma_class(0)
            .ok_or(Error::Artifact)?;
        if input.sigma.len() != class.verifier().proof_length() {
            return Err(Error::Input);
        }
        if input.quota.is_some() != (variant == Variant::RefreshQuotaShare) {
            return Err(Error::Input);
        }
        check_update_projection(variant, &input.state.update, &input.objects[1])?;
        check_sigma_tape(&input, variant)?;
        let predecessor = plan.verify_predecessor(
            input.predecessor,
            &input.state.predecessor.lineage,
            budget,
            cancellation,
        )?;
        let q_openings = plan.verify_q(&input.q, budget, cancellation)?;
        let part = q_sigma_part(&input.q[0], 12, variant)?;
        part.decide_cancellable(&plan.vesta, budget, cancellation)?;
        Ok(Prepared {
            plan: plan.clone(),
            originals: Originals {
                witness: input.state,
                quota: input.quota,
                objects: input.objects,
                sigma: input.sigma,
            },
            predecessor,
            q: input.q.into(),
            q_openings,
            part,
            selected: Vec::new(),
        })
    }

    fn blank(plan: &Plan) -> Result<Originals, Error> {
        let variant = plan.variant();
        let class = plan
            .context()
            .operation()
            .sigma_class(0)
            .ok_or(Error::Artifact)?;
        let state = StateWitness {
            core: [Fp::ZERO; 29],
            rest: [Fp::ZERO; 6],
            lineage: [Fp::ZERO; LINEAGE_FIELDS],
        };
        let kind = match variant {
            Variant::RefreshCredential => RefreshKind::Credential,
            Variant::RefreshSchemePolicy => RefreshKind::SchemePolicy,
            Variant::RefreshQuotaShare => RefreshKind::QuotaShare,
            Variant::RefreshTimeAnchor => RefreshKind::TimeAnchor,
            _ => return Err(Error::Artifact),
        };
        Ok(Originals {
            witness: RefreshWitness {
                predecessor: state,
                successor: state,
                statement: [Fp::ZERO; 26],
                update: RefreshUpdateWitness {
                    kind,
                    digest: Fp::ZERO,
                    scheme: [Fp::ZERO; 2],
                    asset: [Fp::ZERO; 2],
                    wallet: [Fp::ZERO; 2],
                    counter: Fp::ZERO,
                    issued_at_ms: Fp::ZERO,
                    expires_at_ms: Fp::ZERO,
                    root: Fp::ZERO,
                    controls: Fp::ZERO,
                    fee_schedule: Fp::ZERO,
                },
            },
            quota: (variant == Variant::RefreshQuotaShare).then_some(QuotaInput {
                old: [[Fp::ZERO; 4]; 64],
                windows: [[Fp::ZERO; 4]; 64],
                used: [Fp::ZERO; 64],
                issued: Fp::ZERO,
                window_count: Fp::ZERO,
            }),
            objects: object_kinds(variant)?.map(|kind| vec![0; kind.body_len() + 64]),
            sigma: vec![0; class.verifier().proof_length()],
        })
    }

    fn states(originals: &Originals) -> [&StateWitness; 2] {
        [&originals.witness.predecessor, &originals.witness.successor]
    }

    fn context_words(source: &Prepared) -> Result<Vec<Fp>, Error> {
        let mut words = source.transition_words(&[&source.originals.witness.statement])?;
        words.extend(source.q_limbs());
        let claims = source.originals.object_claims(source.plan.variant())?;
        words.extend(claims.into_iter().flatten());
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
        let plan = source.plan.context();
        let tasks = plan.operation_tasks(stage).ok_or(LayoutError::Synthesis)?;
        let out = layouter.assign_region(
            || "complete genuine Refresh stage",
            |mut r| {
                let w = &originals.witness;
                let (before, previous) = cells.state(&mut chip, &mut r, &w.predecessor)?;
                let (after, next) = cells.state(&mut chip, &mut r, &w.successor)?;
                let statement =
                    cells.statement(&mut chip, &mut r, source.plan.variant(), &w.statement)?;
                let sigma =
                    originals.assign_sigma(cells, &mut chip, &mut bytes, &mut r, &statement)?;
                let objects =
                    originals.assign_objects(cells, &mut chip, &mut bytes, &mut r, plan, stage)?;
                let q_instances = source
                    .q
                    .iter()
                    .map(|q| cells.instances(&mut chip, &mut r, &q.instances))
                    .collect::<Result<Vec<_>, _>>()?;
                let pp = cells.pallas(
                    &mut chip,
                    &mut r,
                    Some(&source.predecessor.pallas.as_input()),
                )?;
                let pv = cells.vesta(&mut chip, &mut r, Some(&source.predecessor.vesta))?;
                let input = ContextInputs {
                    own_statement: &statement,
                    incoming_statement: None,
                    predecessor: Some(ContextPredecessor {
                        state: &before,
                        public: &previous,
                        pallas: &pp,
                        vesta: &pv,
                    }),
                    successor: ContextState {
                        state: &after,
                        public: &next,
                    },
                    incoming: None,
                    q_instances: &q_instances,
                    objects: objects.context(),
                    modes: &[],
                    pallas_corrections: &[],
                    vesta_corrections: &[],
                    receive_results: None,
                };
                let mut verified = Vec::new();
                let mut signatures = None;
                for &index in plan.q_partition(stage).ok_or(LayoutError::Synthesis)? {
                    let proof =
                        circuit.proof(&mut chip, &mut bytes, &mut r, &source.q[index].proof)?;
                    let q = if index == 0 {
                        verify_sigma(
                            &mut chip,
                            &mut r,
                            plan.operation(),
                            &q_instances[index],
                            &proof,
                            core::slice::from_ref(&sigma),
                        )?
                        .0
                    } else {
                        let q = verify_q(
                            &mut chip,
                            &mut r,
                            plan.operation(),
                            index,
                            &q_instances[index],
                            &proof,
                        )?;
                        signatures = Some(bind_signature_q(
                            &mut chip,
                            &mut r,
                            plan.operation(),
                            index,
                            &source.plan.relation.signatures[index - 1],
                            &q,
                        )?);
                        q
                    };
                    verified.push(q);
                }
                let quota = originals.assign_quota(cells, &mut chip, &mut r, tasks)?;
                source.plan.relation.stages.constrain_stage(
                    &mut chip,
                    &mut r,
                    stage,
                    &objects,
                    &input,
                    RefreshStageWitness {
                        sigma: tasks
                            .contains(&OperationTask::RefreshUpdateAuthorization)
                            .then_some(&sigma),
                        signatures: signatures.as_ref(),
                        quota: quota.as_ref(),
                    },
                )?;
                let fold = circuit.proof(&mut chip, &mut bytes, &mut r, circuit.fold.as_slice())?;
                let sigma = core::slice::from_ref(&sigma);
                let opened = circuit.open(&mut chip, &mut bytes, &mut r, &input, sigma)?;
                circuit.close(
                    &mut chip, &mut r, &input, &opened, None, &verified, sigma, &fold,
                )
            },
        )?;
        config.expose(&mut layouter, &out)
    }
}

impl Originals {
    fn assign_sigma(
        &self,
        cells: Cells,
        chip: &mut VerifierChip<Ep>,
        bytes: &mut BytesChip<Fp>,
        region: &mut Region<'_, Fp>,
        statement: &StatementCells,
    ) -> Result<SigmaBindingCells, LayoutError> {
        let run = cells.framed(bytes, region, &self.sigma, &[SegmentSpec::little(0, 4)])?;
        let index = chip.uint().glue().constant(
            region,
            Fp::from(u64::from(
                schedule::sigma_selector(7, 0).ok_or(LayoutError::Synthesis)?,
            )),
        )?;
        SigmaBindingCells::from_run(chip, region, statement, index, &run)
    }

    fn assign_objects(
        &self,
        cells: Cells,
        chip: &mut VerifierChip<Ep>,
        bytes: &mut BytesChip<Fp>,
        region: &mut Region<'_, Fp>,
        plan: &ContextPlan,
        stage: usize,
    ) -> Result<RefreshObjects, LayoutError> {
        let variant = plan.operation().frame().variant();
        if RefreshObjects::quota_root_only(plan, stage) {
            let quota = self.quota.as_ref().ok_or(LayoutError::Synthesis)?;
            let proposal = quota_commitments(cells, chip, region, quota)?;
            let claims = self
                .object_claims(variant)
                .map_err(|_| LayoutError::Synthesis)?
                .into_iter()
                .map(|triple| triple.map(|v| cells.value(v)))
                .collect::<Vec<_>>();
            return RefreshObjects::quota_root_claims(
                chip, region, plan, stage, &claims, &proposal,
            );
        }
        let sources = self.objects.each_ref().map(|object| cells.bytes(object));
        let mut objects = RefreshObjects::decode(
            chip,
            bytes,
            region,
            variant,
            sources.each_ref().map(Vec::as_slice),
        )?;
        if let Some(quota) = &self.quota {
            let proposal = quota_commitments(cells, chip, region, quota)?;
            objects = objects.with_quota_commitment(chip, region, &proposal)?;
        }
        Ok(objects)
    }

    fn assign_quota(
        &self,
        cells: Cells,
        chip: &mut VerifierChip<Ep>,
        r: &mut Region<'_, Fp>,
        task: &[OperationTask],
    ) -> Result<Option<QuotaRebuildCells>, LayoutError> {
        if !task.iter().any(|task| {
            matches!(
                task,
                OperationTask::RefreshQuotaMerge
                    | OperationTask::RefreshQuotaPreviousRoot
                    | OperationTask::RefreshQuotaWindowRoot
                    | OperationTask::RefreshQuotaUsageRoot
            )
        }) {
            return Ok(None);
        }
        let q = self.quota.as_ref().ok_or(LayoutError::Synthesis)?;
        let values = q
            .old
            .iter()
            .flatten()
            .chain(q.windows.iter().flatten())
            .chain(&q.used)
            .chain([&q.issued, &q.window_count])
            .map(|v| cells.value(*v))
            .collect::<Vec<_>>();
        let words = chip.uint().glue().witnesses(r, &values)?;
        Ok(Some(QuotaRebuildCells {
            old: core::array::from_fn(|i| core::array::from_fn(|j| words[4 * i + j].clone())),
            windows: core::array::from_fn(|i| {
                core::array::from_fn(|j| words[256 + 4 * i + j].clone())
            }),
            used: core::array::from_fn(|i| words[512 + i].clone()),
            issued: words[576].clone(),
            window_count: words[577].clone(),
        }))
    }

    /// Native context claim of every signed original and of the quota arrays.
    fn object_claims(&self, variant: Variant) -> Result<Vec<[Fp; 3]>, Error> {
        let specs = RefreshObjects::context_specs(variant).map_err(|_| Error::Artifact)?;
        let mut claims = object_kinds(variant)?
            .into_iter()
            .zip(&self.objects)
            .zip(&specs)
            .map(|((kind, raw), spec)| exact_context(*spec, object_digest(kind, raw)?, raw))
            .collect::<Result<Vec<_>, _>>()?;
        if let Some(quota) = &self.quota {
            let spec = specs.get(claims.len()).ok_or(Error::Input)?;
            claims.push(internal_context(*spec, &quota.commitments())?);
        }
        Ok(claims)
    }
}

fn quota_commitments(
    cells: Cells,
    chip: &mut VerifierChip<Ep>,
    region: &mut Region<'_, Fp>,
    quota: &QuotaInput,
) -> Result<QuotaCommitmentCells, LayoutError> {
    let [
        previous_usage,
        windows,
        successor_usage,
        issued,
        window_count,
    ] = cells.words(chip, region, &quota.commitments())?;
    Ok(QuotaCommitmentCells {
        previous_usage,
        windows,
        successor_usage,
        issued,
        window_count,
    })
}

fn object_kinds(variant: Variant) -> Result<[ObjectKind; 5], Error> {
    let update = match variant {
        Variant::RefreshCredential => ObjectKind::Credential,
        Variant::RefreshSchemePolicy => ObjectKind::SchemePolicy,
        Variant::RefreshQuotaShare => ObjectKind::QuotaShare,
        Variant::RefreshTimeAnchor => ObjectKind::TimeAnchor,
        _ => return Err(Error::Artifact),
    };
    Ok([
        ObjectKind::Certificate,
        update,
        ObjectKind::Receipt,
        ObjectKind::Certificate,
        ObjectKind::Credential,
    ])
}

fn check_sigma_tape(input: &Inputs, variant: Variant) -> Result<(), Error> {
    let bounded = input.q[0].instances.first().ok_or(Error::Input)?;
    let mut raw = u32::try_from(input.sigma.len())
        .map_err(|_| Error::Input)?
        .to_le_bytes()
        .to_vec();
    raw.extend(&input.sigma);
    let chunks = raw
        .chunks(31)
        .map(|chunk| le_value::<Fq>(chunk).ok_or(Error::Input))
        .collect::<Result<Vec<_>, _>>()?;
    let statement = hash_with_domain(
        iroha_plonk_gadgets::statement::STATEMENT_DOMAIN,
        &input.state.statement,
    );
    let statement = Option::<Fq>::from(Fq::from_repr(statement.to_repr())).ok_or(Error::Input)?;
    if bounded.len() != 1 + chunks.len() + K
        || bounded[0] != statement
        || bounded[1..=chunks.len()] != chunks
        || input.q[0].instances.get(2).map(Vec::as_slice) != Some(&[sigma_selector(variant)?])
    {
        return Err(Error::Input);
    }
    Ok(())
}

fn q_sigma_part(input: &QInput, source_k: u32, variant: Variant) -> Result<FoldInput<Eq>, Error> {
    let [bounded, point, indices, verdicts, source] = input.instances.as_slice() else {
        return Err(Error::Input);
    };
    if point.len() != 2
        || indices.len() != 1
        || indices.as_slice() != [sigma_selector(variant)?]
        || verdicts.as_slice() != [Fq::ONE]
        || source.as_slice() != [Fq::from(u64::from(source_k))]
        || bounded.len() < K
    {
        return Err(Error::Input);
    }
    let g = iroha_plonk::transcript::generator_from_coordinates::<Eq>(point[0], point[1])
        .map_err(|_| Error::Input)?;
    let challenges = bounded[bounded.len() - K..]
        .iter()
        .map(|v| Option::<Fp>::from(Fp::from_repr(v.to_repr())).ok_or(Error::Input))
        .collect::<Result<Vec<_>, _>>()?;
    FoldInput::from_normalized(
        g,
        source_k,
        challenges.try_into().map_err(|_| Error::Input)?,
    )
    .map_err(|_| Error::Input)
}

fn sigma_selector(variant: Variant) -> Result<Fq, Error> {
    object_kinds(variant)?;
    schedule::sigma_selector(7, 0)
        .map(|index| Fq::from(u64::from(index)))
        .ok_or(Error::Artifact)
}

/// Exact signed-body projection for the fixed union sigma. This only parses
/// already required original fields; all issuer/signature authority remains in A.
fn check_update_projection(
    variant: Variant,
    actual: &RefreshUpdateWitness,
    raw: &[u8],
) -> Result<(), Error> {
    let (kind, schema): (_, &[usize]) = match variant {
        Variant::RefreshCredential => (
            ObjectKind::Credential,
            &[
                2, 32, 32, 32, 32, 65, 32, 1, 32, 8, 4, 4, 4, 4, 32, 8, 4, 4, 4, 4, 32, 4, 8, 32,
                8, 4, 8, 32,
            ],
        ),
        Variant::RefreshSchemePolicy => (ObjectKind::SchemePolicy, &[2, 32, 32, 8, 4, 32, 32]),
        Variant::RefreshQuotaShare => {
            (ObjectKind::QuotaShare, &[2, 32, 32, 32, 8, 8, 8, 32, 4, 32])
        }
        Variant::RefreshTimeAnchor => (ObjectKind::TimeAnchor, &[2, 32, 32, 32, 8, 32]),
        _ => return Err(Error::Input),
    };
    if raw.len() != kind.body_len() + 64 || raw[..2] != [1, 0] {
        return Err(Error::Input);
    }
    let mut offsets = vec![0];
    for n in schema {
        offsets.push(offsets.last().copied().ok_or(Error::Input)? + n);
    }
    if offsets.last().copied() != Some(kind.body_len()) {
        return Err(Error::Input);
    }
    let word = |i: usize| -> Result<Fp, Error> {
        let bytes = &raw[offsets[i]..offsets[i + 1]];
        if bytes.len() > 32 {
            return Err(Error::Input);
        }
        let mut repr = [0; 32];
        repr[..bytes.len()].copy_from_slice(bytes);
        Fp::from_repr(repr).into_option().ok_or(Error::Input)
    };
    let id = |i: usize| -> Result<[Fp; 2], Error> {
        let bytes = &raw[offsets[i]..offsets[i + 1]];
        if bytes.len() != 32 {
            return Err(Error::Input);
        }
        Ok([
            Fp::from_u128(u128::from_le_bytes(
                bytes[..16].try_into().map_err(|_| Error::Input)?,
            )),
            Fp::from_u128(u128::from_le_bytes(
                bytes[16..].try_into().map_err(|_| Error::Input)?,
            )),
        ])
    };
    let mut expected = RefreshUpdateWitness {
        kind: RefreshKind::Credential,
        digest: object_digest(kind, raw)?,
        scheme: [Fp::ZERO; 2],
        asset: [Fp::ZERO; 2],
        wallet: [Fp::ZERO; 2],
        counter: Fp::ZERO,
        issued_at_ms: Fp::ZERO,
        expires_at_ms: Fp::ZERO,
        root: Fp::ZERO,
        controls: Fp::ZERO,
        fee_schedule: Fp::ZERO,
    };
    match variant {
        Variant::RefreshCredential => {
            expected.issued_at_ms = word(24)?;
            expected.expires_at_ms = word(26)?;
        }
        Variant::RefreshSchemePolicy => {
            expected.kind = RefreshKind::SchemePolicy;
            expected.scheme = id(1)?;
            expected.asset = id(2)?;
            expected.counter = word(3)?;
            expected.controls = word(4)?;
            expected.fee_schedule = word(5)?;
        }
        Variant::RefreshQuotaShare => {
            expected.kind = RefreshKind::QuotaShare;
            expected.scheme = id(1)?;
            expected.asset = id(2)?;
            expected.wallet = id(3)?;
            expected.counter = word(4)?;
            expected.issued_at_ms = word(5)?;
            expected.expires_at_ms = word(6)?;
            expected.root = word(7)?;
        }
        Variant::RefreshTimeAnchor => {
            expected.kind = RefreshKind::TimeAnchor;
            expected.scheme = id(1)?;
            expected.wallet = id(2)?;
            expected.issued_at_ms = word(4)?;
        }
        _ => return Err(Error::Input),
    }
    if actual.kind != expected.kind
        || actual.digest != expected.digest
        || actual.scheme != expected.scheme
        || actual.asset != expected.asset
        || actual.wallet != expected.wallet
        || actual.counter != expected.counter
        || actual.issued_at_ms != expected.issued_at_ms
        || actual.expires_at_ms != expected.expires_at_ms
        || actual.root != expected.root
        || actual.controls != expected.controls
        || actual.fee_schedule != expected.fee_schedule
    {
        return Err(Error::Input);
    }
    Ok(())
}
