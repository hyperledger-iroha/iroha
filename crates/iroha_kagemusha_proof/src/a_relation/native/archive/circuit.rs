//! Fixed full-envelope Archive source owners and authenticated A/W continuations.
//!
//! Receive and Status evidence share the canonical dispatcher. Every proposal is
//! committed across stages and derived by its named owner before terminal closure.

use iroha_pasta::{Ep, Eq, Fp};
use iroha_plonk::{
    frontend::{Error, Layouter},
    transcript::generator_coordinates,
};
use iroha_plonk_recursion::obligation::{ModeCells, ledger::Variant};

use super::{Evidence, StageCircuit, prepare::status_proof_view};
use crate::{
    a_relation::{
        IncomingLineageCells, SigmaBindingCells,
        archive::{
            authorization::ArchiveAuthorizationObjects,
            evidence::ArchiveEvidenceSource,
            incoming::ArchiveIncomingObjects,
            maps::ArchivePendingWitness,
            proofs::{ArchiveProofInputs, ArchiveProofSources},
            results::ArchiveResultClaims,
            retained::{ArchiveRetainedPayment, ArchiveRetainedProofs, ArchiveRetainedSources},
            stage::{ArchiveStageInputs, ArchiveStageWitness},
        },
        bind_signature_q, bounded_word,
        context::{
            ContextIncoming, ContextIncomingProof, ContextInputs, ContextPredecessor, ContextState,
        },
        incoming_transport::IncomingTransportPlan,
        native::{cells::StageConfig, support::mode_words},
        schedule::OperationTask,
        verify_q, verify_sigma,
    },
    q_sigma::QSigmaPlan,
};

mod proposal;
pub use proposal::PredicateInputs;

/// Assign one complete Archive stage. Every witness proposal is derived again from its
/// original tape by the owner this stage's schedule names.
pub(super) fn synthesize(
    circuit: &StageCircuit,
    config: StageConfig,
    mut layouter: impl Layouter<Fp>,
) -> Result<(), Error> {
    let (mut chip, mut bytes) = config.chips(&mut layouter)?;
    let cells = circuit.cells();
    let stage = circuit.index();
    let owner = u32::try_from(stage).map_err(|_| Error::BoundsFailure)?;
    let source = &circuit.source;
    let originals = &source.originals;
    let relation = &source.plan.relation;
    let stage_plan = &relation.stages;
    let plan = stage_plan.context();
    let variant = plan.operation().frame().variant();
    let tasks = plan.operation_tasks(stage).ok_or(Error::Synthesis)?;
    let out = layouter.assign_region(
        || "Archive complete original source owners",
        |mut region| {
            let (old, pred_public) =
                cells.state(&mut chip, &mut region, &originals.state.predecessor)?;
            let (new, next_public) =
                cells.state(&mut chip, &mut region, &originals.state.successor)?;
            let statement =
                cells.statement(&mut chip, &mut region, variant, &originals.state.statement)?;
            let incoming_statement = match &originals.evidence {
                Evidence::Receive { statement, .. } => Some(cells.incoming_statement(
                    &mut chip,
                    &mut region,
                    Variant::Receive,
                    statement,
                )?),
                Evidence::Status { .. } => None,
            };
            let q_instances = source
                .q
                .iter()
                .map(|q| cells.instances(&mut chip, &mut region, &q.instances))
                .collect::<Result<Vec<_>, _>>()?;
            let commitments = originals
                .commitments
                .iter()
                .map(|words| words.map(|v| cells.value(v)))
                .collect::<Vec<_>>();
            let context =
                plan.assign_archive_object_claims(&mut chip, &mut region, &commitments)?;
            // Preserve the original Receive source allocation order. Status
            // results instead include the incoming opening assigned below.
            let receive_results = if variant == Variant::ArchiveReceive {
                Some(ArchiveResultClaims::assign(
                    &mut chip,
                    &mut region,
                    stage_plan.results(),
                    originals.results.map(|v| cells.value(v)),
                    None,
                )?)
            } else {
                None
            };
            let pp = cells.pallas(
                &mut chip,
                &mut region,
                Some(&source.predecessor.pallas.as_input()),
            )?;
            let pv = cells.vesta(&mut chip, &mut region, Some(&source.predecessor.vesta))?;
            let mut status_public = None;
            let mut status_pallas = None;
            let mut status_vesta = None;
            let mut status_opening = None;
            let mut status_messages = None;
            let mut modes = Vec::new();
            let mut corrections = Vec::new();
            let mut vcorrections = Vec::new();
            match &originals.evidence {
                Evidence::Receive { mode, .. } => {
                    let words = cells.words(&mut chip, &mut region, &mode_words(*mode))?;
                    modes.push(ModeCells::constrain(
                        chip.uint().glue(),
                        &mut region,
                        &words,
                    )?);
                }
                Evidence::Status { witness, omega, .. } => {
                    let fields = cells.words(&mut chip, &mut region, &witness.public)?;
                    let valid = chip
                        .uint()
                        .glue()
                        .boolean(&mut region, cells.value(witness.public_valid))?;
                    status_public = Some(IncomingLineageCells::constrain(
                        &mut chip.uint(),
                        &mut region,
                        &fields,
                        &valid,
                    )?);
                    status_pallas = Some(cells.pallas(
                        &mut chip,
                        &mut region,
                        Some(&witness.pallas.as_input()),
                    )?);
                    status_vesta =
                        Some(cells.vesta(&mut chip, &mut region, Some(&witness.vesta))?);
                    status_opening =
                        Some(cells.pallas(&mut chip, &mut region, Some(&witness.opening))?);
                    let view = status_proof_view(plan, omega).map_err(|_| Error::Synthesis)?;
                    status_messages = Some(cells.proof(&mut chip, &mut region, &view)?);
                    for mode in witness.modes {
                        let words = cells.words(&mut chip, &mut region, &mode_words(mode))?;
                        modes.push(ModeCells::constrain(
                            chip.uint().glue(),
                            &mut region,
                            &words,
                        )?);
                    }
                    for point in witness.pallas_corrections {
                        corrections.push(
                            chip.witness_generator(&mut region, cells.value(Ep::from(point)))?,
                        );
                    }
                    let (x, y) = generator_coordinates::<Eq>(&witness.vesta_correction);
                    vcorrections.push([
                        cells.scalar(&mut chip, &mut region, x)?,
                        cells.scalar(&mut chip, &mut region, y)?,
                    ]);
                }
            }
            let results = if let Some(results) = receive_results {
                results
            } else {
                ArchiveResultClaims::assign(
                    &mut chip,
                    &mut region,
                    stage_plan.results(),
                    originals.results.map(|v| cells.value(v)),
                    status_opening.as_ref(),
                )?
            };
            let input = ContextInputs {
                own_statement: &statement,
                incoming_statement: incoming_statement.as_ref(),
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
                incoming: if variant == Variant::ArchiveStatus {
                    Some(ContextIncoming {
                        public: status_public.as_ref().ok_or(Error::Synthesis)?,
                        pallas: status_pallas.as_ref().ok_or(Error::Synthesis)?,
                        vesta: status_vesta.as_ref().ok_or(Error::Synthesis)?,
                        proof: ContextIncomingProof::Messages(
                            status_messages.as_ref().ok_or(Error::Synthesis)?,
                        ),
                    })
                } else {
                    None
                },
                q_instances: &q_instances,
                objects: &context,
                modes: &modes,
                pallas_corrections: &corrections,
                vesta_corrections: &vcorrections,
                receive_results: None,
            };
            // Lean: A proves the own step inline, so no own sigma binds. Only
            // ArchiveReceive verifies a Q_sigma, the incoming-only Q0, whose
            // index and chunk rows are the incoming role's installed positions.
            let mut sigmas = Vec::new();
            let mut transport = None;
            let mut proof_key = None;
            if let Evidence::Receive { sigma, .. } = &originals.evidence {
                let incoming_statement = incoming_statement.as_ref().ok_or(Error::Synthesis)?;
                let sigma_plan = plan.operation().sigma_plan()?;
                let row = sigma_plan
                    .position(QSigmaPlan::INCOMING)
                    .ok_or(Error::Synthesis)?;
                let index = bounded_word(&mut chip, &mut region, &q_instances[0][2][row])?;
                let incoming = if tasks.contains(&OperationTask::ArchiveProofs) {
                    let proof_bytes = sigma_plan
                        .class(QSigmaPlan::INCOMING)
                        .ok_or(Error::Synthesis)?
                        .verifier()
                        .proof_length();
                    let raw = cells.active(
                        &mut chip,
                        &mut bytes,
                        &mut region,
                        sigma,
                        plan.object_specs()[11].capacity as usize,
                        &SigmaBindingCells::incoming_segments(proof_bytes)?,
                    )?;
                    SigmaBindingCells::from_incoming_active(
                        &mut chip,
                        &mut region,
                        incoming_statement,
                        index,
                        &raw,
                        proof_bytes,
                    )?
                } else {
                    let view = sigma_plan
                        .chunk_range(QSigmaPlan::INCOMING)
                        .ok_or(Error::Synthesis)?
                        .map(|i| bounded_word(&mut chip, &mut region, &q_instances[0][0][i]))
                        .collect::<Result<Vec<_>, _>>()?;
                    SigmaBindingCells::from_incoming(incoming_statement, index, view)
                };
                sigmas.push(incoming);
            } else if let Evidence::Status { omega, .. } = &originals.evidence
                && tasks.contains(&OperationTask::ArchiveProofs)
            {
                let decoder = IncomingTransportPlan::new(plan.operation())?;
                let raw = cells.active(
                    &mut chip,
                    &mut bytes,
                    &mut region,
                    omega,
                    plan.object_specs()[11].capacity as usize,
                    &decoder.active_segments()?,
                )?;
                transport = Some(decoder.decode_active(
                    &mut chip,
                    &mut region,
                    &raw,
                    next_public.omega_key_digest(),
                )?);
                proof_key =
                    Some(cells.key(&mut chip, &mut region, &source.plan.predecessor_key)?);
            }
            let proof_source = if tasks.contains(&OperationTask::ArchiveProofs) {
                Some(match variant {
                    Variant::ArchiveReceive => {
                        ArchiveProofSources::receive(sigmas.first().ok_or(Error::Synthesis)?, 11)?
                    }
                    Variant::ArchiveStatus => ArchiveProofSources::status(
                        transport.as_ref().ok_or(Error::Synthesis)?,
                        11,
                    )?,
                    _ => return Err(Error::Synthesis),
                })
            } else {
                None
            };
            let own = if tasks.contains(&OperationTask::ArchiveAuthorization) {
                let raw = cells.bytes(&originals.own);
                Some(ArchiveAuthorizationObjects::decode(
                    &mut chip,
                    &mut bytes,
                    &mut region,
                    variant,
                    [raw.as_slice()],
                )?)
            } else {
                None
            };
            let retained_proofs = if tasks.contains(&OperationTask::ArchiveRetainedProofs) {
                let omega = cells.active(
                    &mut chip,
                    &mut bytes,
                    &mut region,
                    &originals.retained.omega,
                    plan.object_specs()[7].capacity as usize,
                    &[],
                )?;
                let sigma = cells.active(
                    &mut chip,
                    &mut bytes,
                    &mut region,
                    &originals.retained.sigma,
                    plan.object_specs()[8].capacity as usize,
                    &[],
                )?;
                Some(ArchiveRetainedProofs::from_sources(
                    &mut chip,
                    &mut region,
                    &omega,
                    &sigma,
                )?)
            } else {
                None
            };
            let retained = if tasks.contains(&OperationTask::ArchiveRetainedPayment) {
                let signed = originals.retained.signed.each_ref().map(|v| cells.bytes(v));
                let payment = cells.bytes(&originals.retained.payment);
                let words = cells.words(&mut chip, &mut region, &originals.retained.statement)?;
                Some(ArchiveRetainedPayment::from_committed_proofs(
                    &mut chip,
                    &mut bytes,
                    &mut region,
                    relation.policy,
                    ArchiveRetainedSources {
                        signed: signed.each_ref().map(Vec::as_slice),
                        payment: &payment,
                    },
                    &words,
                    (plan, &input),
                )?)
            } else {
                None
            };
            let receipt = match &originals.evidence {
                Evidence::Receive { receipt, .. } | Evidence::Status { receipt, .. } => receipt,
            };
            let incoming = if tasks.contains(&OperationTask::ArchiveEvidence)
                || tasks.contains(&OperationTask::ArchiveSignatures)
            {
                let raw = [
                    &originals.retained.signed[0],
                    &originals.retained.signed[3],
                    receipt,
                ]
                .map(|v| cells.bytes(v));
                Some(ArchiveIncomingObjects::decode(
                    &mut chip,
                    &mut bytes,
                    &mut region,
                    raw.each_ref().map(Vec::as_slice),
                )?)
            } else {
                None
            };
            let opened = circuit.open(&mut chip, &mut bytes, &mut region, &input, &sigmas)?;
            let mut verified = Vec::new();
            let mut signatures = None;
            for &index in plan.q_partition(stage).ok_or(Error::Synthesis)? {
                let proof =
                    circuit.proof(&mut chip, &mut bytes, &mut region, &source.q[index].proof)?;
                if index == stage_plan.signature_q() {
                    let q = verify_q(
                        &mut chip,
                        &mut region,
                        plan.operation(),
                        index,
                        &q_instances[index],
                        &proof,
                    )?;
                    let bundle = bind_signature_q(
                        &mut chip,
                        &mut region,
                        plan.operation(),
                        index,
                        stage_plan.signature_schema(index).ok_or(Error::Synthesis)?,
                        &q,
                    )?;
                    verified.push(bundle.verified().clone());
                    signatures = Some(bundle);
                } else {
                    // ArchiveReceive's incoming-only Q_sigma.
                    verified.push(
                        verify_sigma(
                            &mut chip,
                            &mut region,
                            plan.operation(),
                            &q_instances[index],
                            &proof,
                            &sigmas,
                        )?
                        .0,
                    );
                }
            }
            let mut pending: Vec<Option<ArchivePendingWitness>> =
                std::iter::repeat_with(|| None).take(2).collect();
            for (index, task) in [
                OperationTask::ArchiveCorePending,
                OperationTask::ArchiveLineagePending,
            ]
            .into_iter()
            .enumerate()
            {
                if !tasks.contains(&task) {
                    continue;
                }
                let descriptor: [Fp; 7] = originals.retained.statement[17..24]
                    .try_into()
                    .map_err(|_| Error::Synthesis)?;
                pending[index] = Some(ArchivePendingWitness {
                    descriptor: cells.words(&mut chip, &mut region, &descriptor)?,
                    removal: cells.removal(
                        &mut chip.uint(),
                        &mut region,
                        &originals.removals[index],
                    )?,
                });
            }
            let credited = cells.bytes(match &originals.evidence {
                Evidence::Receive { credited, .. } | Evidence::Status { credited, .. } => credited,
            });
            let (status_original, opening_original, status_statement) = if let Evidence::Status {
                status,
                credit_opening,
                statement,
                ..
            } = &originals.evidence
                && tasks.contains(&OperationTask::ArchiveEvidence)
            {
                (
                    Some(cells.bytes(status)),
                    Some(cells.bytes(credit_opening)),
                    Some(cells.words(&mut chip, &mut region, statement)?),
                )
            } else {
                (None, None, None)
            };
            let proof = if tasks.contains(&OperationTask::ArchiveProofs) {
                Some(if variant == Variant::ArchiveReceive {
                    ArchiveProofInputs::Receive
                } else {
                    ArchiveProofInputs::Status(proof_key.as_ref().ok_or(Error::Synthesis)?)
                })
            } else {
                None
            };
            let evidence = if tasks.contains(&OperationTask::ArchiveEvidence) {
                Some(if variant == Variant::ArchiveReceive {
                    ArchiveEvidenceSource::Receive {
                        credited: &credited,
                    }
                } else {
                    ArchiveEvidenceSource::Status {
                        credited: &credited,
                        statement: status_statement.as_ref().ok_or(Error::Synthesis)?,
                        status: status_original.as_ref().ok_or(Error::Synthesis)?,
                        opening: opening_original.as_ref().ok_or(Error::Synthesis)?,
                    }
                })
            } else {
                None
            };
            stage_plan.constrain_stage(
                &mut chip,
                &mut bytes,
                &mut region,
                owner,
                ArchiveStageInputs {
                    context: &input,
                    results: &results,
                    own: own.as_ref(),
                    retained: retained.as_ref(),
                    retained_proofs: retained_proofs.as_ref(),
                    incoming: incoming.as_ref(),
                    proof_source: proof_source.as_ref(),
                },
                ArchiveStageWitness {
                    signatures: signatures.as_ref(),
                    proof,
                    evidence,
                    core_pending: pending[0].as_ref(),
                    lineage_pending: pending[1].as_ref(),
                },
            )?;
            let fold = circuit.proof(&mut chip, &mut bytes, &mut region, &circuit.fold)?;
            let selected = (circuit.is_terminal() && variant == Variant::ArchiveStatus)
                .then(|| {
                    results.select_status_incoming(&mut chip, &mut region, plan, owner, &input)
                })
                .transpose()?;
            circuit.close(
                &mut chip,
                &mut region,
                &input,
                &opened,
                selected.as_ref(),
                &verified,
                &sigmas,
                &fold,
            )
        },
    )?;
    config.expose(&mut layouter, &out)
}
