//! Fixed-profile complete Receive A relation, with mandatory digest and result ownership.

use iroha_pasta::{Ep, Eq, Fp};
use iroha_plonk::{
    frontend::{Error, Layouter},
    transcript::generator_coordinates,
};
use iroha_plonk_recursion::obligation::{ModeCells, ledger::Variant};

use super::{StageCircuit, column_types};
use crate::{
    a_relation::{
        IncomingLineageCells, SigmaBindingCells, bind_signature_q, bounded_word,
        context::{
            ContextIncoming, ContextIncomingProof, ContextInputs, ContextPredecessor, ContextState,
        },
        incoming_transport::IncomingTransportPlan,
        native::{cells::StageConfig, staged::Opened, support::mode_words},
        receive::{
            ReceiveObjectInputs, ReceiveObjectSources, ReceiveObjects, ReceiveProofDigest,
            ReceiveProofInputs, ReceiveProofSources, ReceiveSignedObjects, ReceiveStageInputs,
            ReceiveStagePlan, ReceiveStageWitness,
            authorization::{
                ReceiveAuthorizationObjects, ReceiveAuthorizationSources,
                ReceiveSignatureQProjection,
            },
        },
        results::ReceiveResultClaims,
        schedule::OperationTask,
        transition::TransitionInputs,
        verify_q,
    },
    circuit::{PrefixMode, RelationShape},
    operation_relation::map_effects::{CONSUMED_DOMAIN, ReceiveMapWitness},
    q_sigma::QSigmaPlan,
    witness::SigmaRelation,
};

mod proposal;
pub use proposal::PredicateInputs;

/// Assign one complete Receive stage. Every witness proposal is derived again from its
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
    let transition = &originals.transition;
    let incoming = &originals.incoming;
    let relation = &source.plan.relation;
    let plan = relation.stages.context();
    let variant = plan.operation().frame().variant();
    let sigma_plan = plan.operation().sigma_plan()?;
    let tasks = plan.operation_tasks(stage).ok_or(Error::Synthesis)?;
    let out = layouter.assign_region(
        || "genuine Receive fixed owner stage",
        |mut region| {
            let (old, pred_public) = cells.state(&mut chip, &mut region, &transition.before)?;
            let (new, next_public) = cells.state(&mut chip, &mut region, &transition.after)?;
            let statement =
                cells.statement(&mut chip, &mut region, variant, &transition.statement)?;
            let incoming_statement = cells.incoming_statement(
                &mut chip,
                &mut region,
                Variant::Send,
                &originals.incoming_statement,
            )?;
            let q_instances = source
                .q
                .iter()
                .enumerate()
                .map(|(index, q)| {
                    let types = column_types(plan, index).ok_or(Error::Synthesis)?;
                    q.instances
                        .iter()
                        .enumerate()
                        .map(|(column, values)| {
                            let ty = *types.get(column).ok_or(Error::Synthesis)?;
                            values
                                .iter()
                                .map(|value| {
                                    cells.declared_instance(&mut chip, &mut region, *value, ty)
                                })
                                .collect()
                        })
                        .collect()
                })
                .collect::<Result<Vec<Vec<Vec<_>>>, _>>()?;
            let pp = cells.pallas(
                &mut chip,
                &mut region,
                Some(&source.predecessor.pallas.as_input()),
            )?;
            let pv = cells.vesta(&mut chip, &mut region, Some(&source.predecessor.vesta))?;
            let ip = cells.pallas(&mut chip, &mut region, Some(&incoming.pallas.as_input()))?;
            let iv = cells.vesta(&mut chip, &mut region, Some(&incoming.vesta))?;
            let original_fields = cells.words(&mut chip, &mut region, &incoming.public)?;
            let public_valid = chip
                .uint()
                .glue()
                .boolean(&mut region, cells.value(incoming.public_valid))?;
            let incoming_public = IncomingLineageCells::constrain(
                &mut chip.uint(),
                &mut region,
                &original_fields,
                &public_valid,
            )?;
            let modes = incoming
                .modes
                .into_iter()
                .map(|mode| {
                    let bits = cells.words(&mut chip, &mut region, &mode_words(mode))?;
                    ModeCells::constrain(chip.uint().glue(), &mut region, &bits)
                })
                .collect::<Result<Vec<_>, _>>()?;
            let corrections = incoming
                .pallas_corrections
                .map(|point| chip.witness_generator(&mut region, cells.value(Ep::from(point))))
                .into_iter()
                .collect::<Result<Vec<_>, _>>()?;
            let (x, y) = generator_coordinates::<Eq>(&incoming.vesta_correction);
            let vcorrections = [[
                cells.scalar(&mut chip, &mut region, x)?,
                cells.scalar(&mut chip, &mut region, y)?,
            ]];
            let opening = cells.pallas(&mut chip, &mut region, Some(&incoming.opening))?;
            let results = ReceiveResultClaims::assign(
                chip.uint().glue(),
                &mut region,
                plan.receive_results().ok_or(Error::Synthesis)?,
                incoming.results.map(|v| cells.value(v)),
            )?
            .with_opening(&opening)?;
            let commitments = originals
                .commitments
                .iter()
                .map(|v| v.map(|v| cells.value(v)))
                .collect::<Vec<_>>();
            let context =
                plan.assign_receive_object_claims(&mut chip, &mut region, &commitments)?;
            // The fixed Objects owner derives the incoming selector from the
            // original Send statement. Reuse the hard Q exports here so this
            // circuit covers every admitted control mask with one schema. A
            // proves the own step inline, so Q0 carries only the incoming slot.
            let incoming_row = sigma_plan
                .position(QSigmaPlan::INCOMING)
                .ok_or(Error::Synthesis)?;
            let incoming_index =
                bounded_word(&mut chip, &mut region, &q_instances[0][2][incoming_row])?;
            let incoming_chunks = sigma_plan
                .chunk_range(QSigmaPlan::INCOMING)
                .ok_or(Error::Synthesis)?
                .map(|i| bounded_word(&mut chip, &mut region, &q_instances[0][0][i]))
                .collect::<Result<Vec<_>, _>>()?;
            let mut incoming_sigma = SigmaBindingCells::from_incoming(
                &incoming_statement,
                incoming_index.clone(),
                incoming_chunks,
            );
            let needs_transport = tasks.iter().any(|t| {
                matches!(
                    t,
                    OperationTask::ReceiveObjects | OperationTask::ReceiveProofs
                )
            });
            let needs_digest = tasks.contains(&OperationTask::ReceiveProofDigest);
            let transport_plan = IncomingTransportPlan::new(plan.operation())?;
            let omega_raw = if needs_transport || needs_digest {
                let segments = if needs_transport {
                    transport_plan.active_segments()?
                } else {
                    vec![]
                };
                Some(cells.active(
                    &mut chip,
                    &mut bytes,
                    &mut region,
                    &originals.objects[4],
                    plan.object_specs()[4].capacity as usize,
                    &segments,
                )?)
            } else {
                None
            };
            let sigma_raw = if tasks.contains(&OperationTask::ReceiveObjects) || needs_digest {
                let segments = if tasks.contains(&OperationTask::ReceiveObjects) {
                    SigmaBindingCells::incoming_segments(
                        sigma_plan
                            .class(QSigmaPlan::INCOMING)
                            .ok_or(Error::Synthesis)?
                            .verifier()
                            .proof_length(),
                    )?
                } else {
                    vec![]
                };
                Some(cells.active(
                    &mut chip,
                    &mut bytes,
                    &mut region,
                    &originals.objects[5],
                    plan.object_specs()[5].capacity as usize,
                    &segments,
                )?)
            } else {
                None
            };
            let transport = if needs_transport {
                Some(transport_plan.decode_active(
                    &mut chip,
                    &mut region,
                    omega_raw.as_ref().ok_or(Error::Synthesis)?,
                    next_public.omega_key_digest(),
                )?)
            } else {
                None
            };
            if tasks.contains(&OperationTask::ReceiveObjects) {
                incoming_sigma = SigmaBindingCells::from_incoming_active(
                    &mut chip,
                    &mut region,
                    &incoming_statement,
                    incoming_index,
                    sigma_raw.as_ref().ok_or(Error::Synthesis)?,
                    sigma_plan
                        .class(QSigmaPlan::INCOMING)
                        .ok_or(Error::Synthesis)?
                        .verifier()
                        .proof_length(),
                )?;
            }
            let proof_digest = if needs_digest {
                Some(ReceiveProofDigest::from_active(
                    &mut chip,
                    &mut region,
                    omega_raw.as_ref().ok_or(Error::Synthesis)?,
                    sigma_raw.as_ref().ok_or(Error::Synthesis)?,
                    context[5].authenticated_digest(),
                )?)
            } else {
                None
            };
            let values = originals.objects.each_ref().map(|raw| cells.bytes(raw));
            let objects = if tasks.contains(&OperationTask::ReceiveObjects) {
                Some(ReceiveObjects::decode(
                    &mut chip,
                    &mut bytes,
                    &mut region,
                    relation.policy,
                    ReceiveObjectSources {
                        request: &values[0],
                        payer: &values[1],
                        receipt: &values[2],
                        payment: &values[3],
                    },
                    ReceiveObjectInputs {
                        own: &statement,
                        receiver: &pred_public,
                        incoming: transport.as_ref().ok_or(Error::Synthesis)?,
                        sigma: &incoming_sigma,
                        consuming_digest: context[4].authenticated_digest(),
                    },
                )?)
            } else {
                None
            };
            let signed = if tasks
                .iter()
                .any(|t| matches!(t, OperationTask::ReceiveSignatures))
            {
                Some(ReceiveSignedObjects::decode(
                    &mut chip,
                    &mut bytes,
                    &mut region,
                    [&values[0], &values[1], &values[2]],
                )?)
            } else {
                None
            };
            let auth = if tasks.iter().any(|t| {
                matches!(
                    t,
                    OperationTask::ReceiveAuthorization | OperationTask::ReceiveSignatures
                )
            }) {
                Some(ReceiveAuthorizationObjects::decode(
                    &mut chip,
                    &mut bytes,
                    &mut region,
                    variant,
                    ReceiveAuthorizationSources {
                        receipt: &values[6],
                        quoted: [&values[7], &values[8]],
                    },
                )?)
            } else {
                None
            };
            let input = ContextInputs {
                own_statement: &statement,
                incoming_statement: Some(&incoming_statement),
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
                incoming: Some(ContextIncoming {
                    public: &incoming_public,
                    pallas: &ip,
                    vesta: &iv,
                    proof: ContextIncomingProof::ReceiveActive,
                }),
                q_instances: &q_instances,
                objects: &context,
                modes: &modes,
                pallas_corrections: &corrections,
                vesta_corrections: &vcorrections,
                receive_results: Some(&results),
            };
            let sigma = [incoming_sigma.clone()];
            // A1 verifies its predecessor before any Q. A later stage resumes its W
            // only after its own relation and fold.
            let predecessor = (stage == 0)
                .then(|| circuit.open(&mut chip, &mut bytes, &mut region, &input, &sigma))
                .transpose()?;
            let mut verified = Vec::new();
            let mut own_signature = None;
            for index in plan.q_partition(stage).ok_or(Error::Synthesis)? {
                let proof =
                    circuit.proof(&mut chip, &mut bytes, &mut region, &source.q[*index].proof)?;
                let q = verify_q(
                    &mut chip,
                    &mut region,
                    plan.operation(),
                    *index,
                    &q_instances[*index],
                    &proof,
                )?;
                if *index == ReceiveStagePlan::SIGNATURE_Q {
                    let slots = bind_signature_q(
                        &mut chip,
                        &mut region,
                        plan.operation(),
                        *index,
                        relation
                            .stages
                            .signature_schema(*index)
                            .ok_or(Error::Synthesis)?,
                        &q,
                    )?;
                    own_signature = Some(slots);
                }
                verified.push(q);
            }
            let proof_sources = transport
                .as_ref()
                .map(|transport| ReceiveProofSources::from_active_omega(transport, &incoming_sigma))
                .transpose()?;
            let proof_key = tasks
                .contains(&OperationTask::ReceiveProofs)
                .then(|| cells.key(&mut chip, &mut region, &source.plan.predecessor_key))
                .transpose()?;
            let nonmembership = if tasks.contains(&OperationTask::ReceiveNonmembership) {
                Some(
                    cells
                        .insertion(&mut chip.uint(), &mut region, &transition.consumed)?
                        .low,
                )
            } else {
                None
            };
            let effects = if tasks.iter().any(|task| {
                matches!(
                    task,
                    OperationTask::ReceiveConsumedEffects | OperationTask::ReceiveCreditEffects
                )
            }) {
                let consumed =
                    cells.insertion(&mut chip.uint(), &mut region, &transition.consumed)?;
                let credit = cells.insertion(&mut chip.uint(), &mut region, &transition.credit)?;
                let inserted_key = statement.fields()[17].clone();
                let inserted_value = chip.hash_words(
                    &mut region,
                    CONSUMED_DOMAIN,
                    &[
                        inserted_key.clone(),
                        statement.fields()[20].clone(),
                        statement.fields()[9].clone(),
                    ],
                )?;
                let insert = chip
                    .uint()
                    .glue()
                    .boolean(&mut region, cells.value(transition.insert))?;
                Some(ReceiveMapWitness {
                    consumed,
                    credit,
                    inserted_key,
                    inserted_value,
                    insert,
                    payment_digest: context[3].authenticated_digest().clone(),
                })
            } else {
                None
            };
            let incoming_signature = if tasks.contains(&OperationTask::ReceiveSignatures) {
                Some(ReceiveSignatureQProjection::from_context(
                    &mut chip,
                    &mut region,
                    plan,
                    owner,
                    relation.policy,
                    &input,
                )?)
            } else {
                None
            };
            relation.stages.constrain_stage(
                &mut chip,
                &mut region,
                owner,
                ReceiveStageInputs {
                    context: &input,
                    proof_digest: proof_digest.as_ref(),
                    objects: objects.as_ref(),
                    signed: signed.as_ref(),
                    authorization: auth.as_ref(),
                },
                ReceiveStageWitness {
                    proofs: if let Some(key) = proof_key.as_ref() {
                        Some(ReceiveProofInputs {
                            sources: proof_sources.as_ref().ok_or(Error::Synthesis)?,
                            omega_key: key,
                        })
                    } else {
                        None
                    },
                    own_signatures: own_signature.as_ref(),
                    incoming_signatures: incoming_signature.as_ref(),
                    nonmembership: nonmembership.as_ref(),
                    effects: effects.as_ref(),
                    // A1 proves the own step relation itself beside the hard
                    // predecessor. Key generation lays out the same relation unknown.
                    transition: tasks.contains(&OperationTask::ReceiveTransition).then(|| {
                        TransitionInputs {
                            shape: RelationShape::new(SigmaRelation::RECEIVE, PrefixMode::Absorbed),
                            witness: originals
                                .step
                                .as_ref()
                                .filter(|_| circuit.known)
                                .map(|(step, native)| (step, native)),
                        }
                    }),
                },
            )?;
            let fold = circuit.proof(&mut chip, &mut bytes, &mut region, &circuit.fold)?;
            let opened = match predecessor {
                Some(opened) => opened,
                None => circuit.open(&mut chip, &mut bytes, &mut region, &input, &sigma)?,
            };
            let selected = match (&circuit.continuation, &opened) {
                (Some(resume), Opened::Resumed(resumed)) if resume.plan.is_terminal() => {
                    Some(resumed.select_receive_incoming(&mut chip, &mut region, &resume.plan)?)
                }
                _ => None,
            };
            circuit.close(
                &mut chip,
                &mut region,
                &input,
                &opened,
                selected.as_ref(),
                &verified,
                &sigma,
                &fold,
            )
        },
    )?;
    config.expose(&mut layouter, &out)
}
