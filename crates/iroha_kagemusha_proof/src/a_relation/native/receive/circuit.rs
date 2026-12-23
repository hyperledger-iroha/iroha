//! Fixed-profile complete Receive A relation, with mandatory digest and result ownership.

use crate::{
    a_relation::{
        IncomingLineageCells, SigmaBindingCells,
        context::{
            ContextIncoming, ContextIncomingProof, ContextInputs, ContextPredecessor, ContextState,
        },
        incoming_transport::IncomingTransportPlan,
        native::cells::{Cells, StageConfig},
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
        split::{SplitPlan, close_first, close_stage, resume_context},
        transition::TransitionInputs,
        verify_predecessor, verify_q,
    },
    operation_relation::{
        incoming_statement::IncomingStatementCells, map_effects::ReceiveMapWitness,
        statement::StatementCells,
    },
    q_sigma::QSigmaPlan,
};
use iroha_pasta::{Ep, Eq, Fp};
use iroha_plonk::{
    VerifyingKey,
    cs::{ConstraintSystem, InstanceType},
    frontend::{Circuit, Error, Layouter, SimpleFloorPlanner, Value},
};
use iroha_plonk_gadgets::{
    UintChip,
    bytes::tape::{BytesChip, BytesConfig},
};
use iroha_plonk_recursion::{
    AccumulatorT,
    obligation::{ModeCells, ledger::Variant},
    verifier::{VerifierChip, VerifierConfig, VerifierPlan},
};
use std::sync::Arc;

use super::Source;
mod proposal;
pub use proposal::PredicateInputs;

// A witnessed key must carry the installed plan's exact descriptor.
fn installed_key<'a>(
    plan: &VerifierPlan<Ep>,
    key: &'a VerifyingKey<Ep>,
) -> Result<&'a VerifyingKey<Ep>, Error> {
    if key.descriptor_digest() == plan.binding().digest() {
        Ok(key)
    } else {
        Err(Error::Synthesis)
    }
}

#[derive(Clone)]
pub(super) struct Continuation {
    pub(super) plan: SplitPlan,
    pub(super) proof: Vec<u8>,
    pub(super) carried: AccumulatorT<Ep>,
    pub(super) vesta: AccumulatorT<Eq>,
}
#[derive(Clone)]
pub(super) struct Stage {
    pub(super) source: Arc<Source>,
    pub(super) continuation: Option<Continuation>,
    pub(super) pallas: AccumulatorT<Ep>,
    pub(super) fold: crate::private_fold::PrivateFoldBytes,
    pub(super) known: bool,
}
impl Circuit<Fp> for Stage {
    type Config = StageConfig;
    type Params = usize;
    type FloorPlanner = SimpleFloorPlanner;
    fn params(&self) -> usize {
        // Only operation-terminal A keys can enter the uniform tagged3 Omega
        // catalog. Internal tagged4 keys are pinned by their exact W wrapper.
        if self
            .continuation
            .as_ref()
            .is_some_and(|c| c.plan.is_terminal())
        {
            3
        } else {
            4
        }
    }
    fn without_witnesses(&self) -> Self {
        Self {
            known: false,
            fold: crate::private_fold::PrivateFoldBytes::unknown(),
            ..self.clone()
        }
    }
    fn configure(meta: &mut ConstraintSystem<Fp>) -> StageConfig {
        Self::configure_with_params(meta, 4)
    }
    fn configure_with_params(meta: &mut ConstraintSystem<Fp>, buses: usize) -> StageConfig {
        StageConfig::configure(meta, buses)
    }
    fn synthesize(
        &self,
        config: StageConfig,
        mut layouter: impl Layouter<Fp>,
    ) -> Result<(), Error> {
        let (mut chip, mut bytes) = config.chips(&mut layouter)?;
        let cells = Cells { known: self.known };
        let source = &self.source;
        let stage = self.continuation.as_ref().map_or(0, |c| c.plan.stage());
        let plan = source.plan.context();
        let tasks = plan.operation_tasks(stage).ok_or(Error::Synthesis)?;
        let out = layouter.assign_region(
            || "genuine Receive fixed owner stage",
            |mut region| {
                let (old, pred_public) =
                    cells.state(&mut chip, &mut region, &source.own.witness.before)?;
                let (new, next_public) =
                    cells.state(&mut chip, &mut region, &source.own.witness.after)?;
                let fields = cells.words(&mut chip, &mut region, &source.own.witness.statement)?;
                let statement = StatementCells::constrain_with_verifier(
                    &mut chip,
                    &mut region,
                    source.variant,
                    &fields,
                )?;
                let incoming_fields = source.own.send.statement;
                let fields = cells.words(&mut chip, &mut region, &incoming_fields)?;
                let lanes = chip.operation_lanes()?;
                let incoming_statement = IncomingStatementCells::constrain(
                    &mut UintChip::new(lanes.glue, lanes.range),
                    lanes.hash,
                    &mut region,
                    Variant::Send,
                    &fields,
                )?;
                let q_instances = source
                    .q
                    .iter()
                    .map(|q| {
                        q.instances
                            .iter()
                            .enumerate()
                            .map(|(column, col)| {
                                col.iter()
                                    .map(|v| {
                                        let value = *v;
                                        let ty = *q
                                            .plan
                                            .verifier()
                                            .binding()
                                            .descriptor()
                                            .instance_types
                                            .as_ref()
                                            .and_then(|types| types.get(column))
                                            .ok_or(Error::Synthesis)?;
                                        cells.declared_instance(&mut chip, &mut region, value, ty)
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
                let ip = cells.pallas(
                    &mut chip,
                    &mut region,
                    Some(&source.incoming_head.pallas.as_input()),
                )?;
                let iv = cells.vesta(&mut chip, &mut region, Some(&source.incoming_head.vesta))?;
                let original_fields =
                    cells.words(&mut chip, &mut region, &source.incoming_head.state.lineage)?;
                let public_valid = chip
                    .uint()
                    .glue()
                    .boolean(&mut region, cells.value(source.public_valid))?;
                let incoming_public = IncomingLineageCells::constrain(
                    &mut chip.uint(),
                    &mut region,
                    &original_fields,
                    &public_valid,
                )?;
                let modes = (0..4)
                    .map(|index| {
                        let values = source.mode_words(index);
                        let bits = cells.words(&mut chip, &mut region, &values)?;
                        ModeCells::constrain(chip.uint().glue(), &mut region, &bits)
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                let corrections = source
                    .pallas_corrections
                    .map(|point| chip.witness_generator(&mut region, cells.value(Ep::from(point))))
                    .into_iter()
                    .collect::<Result<Vec<_>, _>>()?;
                let (x, y) =
                    iroha_plonk::transcript::generator_coordinates::<Eq>(&source.vesta_correction);
                let vcorrections = [[
                    cells.scalar(&mut chip, &mut region, x)?,
                    cells.scalar(&mut chip, &mut region, y)?,
                ]];
                let exported = source.incoming_head.opening.clone();
                let opening = cells.pallas(&mut chip, &mut region, Some(&exported))?;
                let verdicts = source.results;
                let results = ReceiveResultClaims::assign(
                    chip.uint().glue(),
                    &mut region,
                    plan.receive_results().ok_or(Error::Synthesis)?,
                    verdicts.map(|v| cells.value(v)),
                )?
                .with_opening(&opening)?;
                let proposals = &source.commitments;
                let commitments = proposals
                    .iter()
                    .map(|v| v.map(|v| cells.value(v)))
                    .collect::<Vec<_>>();
                let context =
                    plan.assign_receive_object_claims(&mut chip, &mut region, &commitments)?;
                // The fixed Objects owner derives the incoming selector from the
                // original Send statement. Reuse the hard Q exports here so this
                // circuit covers every admitted control mask with one schema. A
                // proves the own step inline, so Q0 carries only the incoming slot.
                let incoming_row = source
                    .own
                    .sigma_plan
                    .position(QSigmaPlan::INCOMING)
                    .ok_or(Error::Synthesis)?;
                let incoming_index = crate::a_relation::bounded_word(
                    &mut chip,
                    &mut region,
                    &q_instances[0][2][incoming_row],
                )?;
                let incoming_chunks = source
                    .own
                    .sigma_plan
                    .chunk_range(QSigmaPlan::INCOMING)
                    .ok_or(Error::Synthesis)?
                    .map(|i| {
                        crate::a_relation::bounded_word(
                            &mut chip,
                            &mut region,
                            &q_instances[0][0][i],
                        )
                    })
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
                        &source.incoming,
                        plan.object_specs()[4].capacity as usize,
                        &segments,
                    )?)
                } else {
                    None
                };
                let sigma_raw = if tasks.contains(&OperationTask::ReceiveObjects) || needs_digest {
                    let segments = if tasks.contains(&OperationTask::ReceiveObjects) {
                        SigmaBindingCells::incoming_segments(
                            source
                                .own
                                .sigma_plan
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
                        &source.own.incoming_sigma,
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
                        source
                            .own
                            .sigma_plan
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
                let values = source.objects.each_ref().map(|raw| cells.bytes(raw));
                let objects = if tasks.contains(&OperationTask::ReceiveObjects) {
                    Some(ReceiveObjects::decode(
                        &mut chip,
                        &mut bytes,
                        &mut region,
                        source.policy,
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
                        source.variant,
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
                let pred = if stage == 0 {
                    let key = cells.key(
                        &mut chip,
                        &mut region,
                        installed_key(
                            plan.operation().omega().ok_or(Error::Synthesis)?,
                            &source.predecessor.key,
                        )?,
                    )?;
                    let proof = cells.proof(&mut chip, &mut region, &source.predecessor.proof)?;
                    Some(verify_predecessor(
                        &mut chip,
                        &mut region,
                        plan.operation(),
                        &key,
                        &pred_public,
                        &next_public,
                        &pp,
                        &pv,
                        &proof,
                    )?)
                } else {
                    None
                };
                let mut verified = Vec::new();
                let mut own_signature = None;
                for index in plan.q_partition(stage).ok_or(Error::Synthesis)? {
                    let proof = cells.proof(&mut chip, &mut region, &source.q[*index].proof)?;
                    let q = verify_q(
                        &mut chip,
                        &mut region,
                        plan.operation(),
                        *index,
                        &q_instances[*index],
                        &proof,
                    )?;
                    if *index == ReceiveStagePlan::SIGNATURE_Q {
                        let slots = crate::a_relation::bind_signature_q(
                            &mut chip,
                            &mut region,
                            plan.operation(),
                            *index,
                            source
                                .plan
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
                    .map(|transport| {
                        ReceiveProofSources::from_active_omega(transport, &incoming_sigma)
                    })
                    .transpose()?;
                let proof_key = if tasks.contains(&OperationTask::ReceiveProofs) {
                    Some(cells.key(
                        &mut chip,
                        &mut region,
                        installed_key(
                            plan.operation().omega().ok_or(Error::Synthesis)?,
                            &source.incoming_head.key,
                        )?,
                    )?)
                } else {
                    None
                };
                let nonmembership = if tasks.contains(&OperationTask::ReceiveNonmembership) {
                    Some(
                        cells
                            .insertion(&mut chip.uint(), &mut region, &source.own.witness.consumed)?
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
                    let consumed = cells.insertion(
                        &mut chip.uint(),
                        &mut region,
                        &source.own.witness.consumed,
                    )?;
                    let credit = cells.insertion(
                        &mut chip.uint(),
                        &mut region,
                        &source.own.witness.credit,
                    )?;
                    let inserted_key = statement.fields()[17].clone();
                    let inserted_value = chip.hash_words(
                        &mut region,
                        crate::operation_relation::map_effects::CONSUMED_DOMAIN,
                        &[
                            inserted_key.clone(),
                            statement.fields()[20].clone(),
                            statement.fields()[9].clone(),
                        ],
                    )?;
                    let insert = chip
                        .uint()
                        .glue()
                        .boolean(&mut region, cells.value(source.own.witness.insert))?;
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
                        u32::try_from(stage).map_err(|_| Error::BoundsFailure)?,
                        source.policy,
                        &input,
                    )?)
                } else {
                    None
                };
                source.plan.constrain_stage(
                    &mut chip,
                    &mut region,
                    u32::try_from(stage).map_err(|_| Error::BoundsFailure)?,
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
                                shape: super::Own::shape(),
                                witness: source
                                    .own
                                    .step
                                    .as_ref()
                                    .filter(|_| self.known)
                                    .map(|(step, native)| (step, native)),
                            }
                        }),
                    },
                )?;
                let fold = cells.proof(&mut chip, &mut region, &self.fold)?;
                if let Some(continuation) = &self.continuation {
                    let pallas = cells.pallas(
                        &mut chip,
                        &mut region,
                        Some(&continuation.carried.as_input()),
                    )?;
                    let vesta = cells.vesta(&mut chip, &mut region, Some(&continuation.vesta))?;
                    let proof = cells.proof(&mut chip, &mut region, &continuation.proof)?;
                    let resumed = resume_context(
                        &mut chip,
                        &mut region,
                        &continuation.plan,
                        &input,
                        &pallas,
                        &vesta,
                        &proof,
                        &sigma,
                    )?;
                    let selected = if continuation.plan.is_terminal() {
                        Some(resumed.select_receive_incoming(
                            &mut chip,
                            &mut region,
                            &continuation.plan,
                        )?)
                    } else {
                        None
                    };
                    let closed = close_stage(
                        &mut chip,
                        &mut region,
                        &continuation.plan,
                        &resumed,
                        None,
                        selected.as_ref().map(|v| &v.0),
                        selected.as_ref().map(|v| &v.1),
                        &verified,
                        &fold,
                    )?;
                    if continuation.plan.is_terminal() {
                        closed.words(&mut chip, &mut region, &next_public)
                    } else {
                        closed.continuation()?.words(&mut chip, &mut region)
                    }
                } else {
                    close_first(
                        &mut chip,
                        &mut region,
                        plan,
                        &input,
                        pred.as_ref(),
                        &verified,
                        &sigma,
                        Some(&fold),
                        &source.params,
                    )?
                    .words(&mut chip, &mut region)
                }
            },
        )?;
        config.expose(&mut layouter, &out)
    }
}

/// Actual fixed-profile Receive A circuit; its metadata comes only from the installed plan.
#[derive(Clone)]
pub struct StageCircuit {
    pub(super) inner: Stage,
}
impl Circuit<Fp> for StageCircuit {
    type Config = StageConfig;
    type Params = usize;
    type FloorPlanner = SimpleFloorPlanner;
    fn params(&self) -> usize {
        self.inner.params()
    }
    fn without_witnesses(&self) -> Self {
        Self {
            inner: self.inner.without_witnesses(),
        }
    }
    fn configure(meta: &mut ConstraintSystem<Fp>) -> StageConfig {
        Stage::configure(meta)
    }
    fn configure_with_params(meta: &mut ConstraintSystem<Fp>, params: usize) -> StageConfig {
        Stage::configure_with_params(meta, params)
    }
    fn synthesize(&self, config: StageConfig, layouter: impl Layouter<Fp>) -> Result<(), Error> {
        self.inner.synthesize(config, layouter)
    }
}

#[cfg(test)]
#[path = "circuit/key_source_tests.rs"]
mod key_source_tests;
