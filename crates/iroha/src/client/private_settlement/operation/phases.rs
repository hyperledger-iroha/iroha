//! Reuse the certificate owners on a bounded worker without persisting restricted artifacts.

use super::*;

pub(super) trait SettlementPhases: Send + Sync {
    fn run(
        &self,
        phase: usize,
        journal: WorkflowJournalV1,
        read_only: bool,
    ) -> WorkflowFuture<'_, std::result::Result<Option<Vec<u8>>, PrivateSettlementError>>;
}

pub(super) struct OnlinePhases {
    client: Client,
    request: PrivateSettlementRequest,
    worker: Arc<tokio::sync::Semaphore>,
    storage: Arc<dyn WorkflowStorage>,
    lease_id: WorkflowId,
}
impl OnlinePhases {
    pub fn new(
        client: Client,
        request: PrivateSettlementRequest,
        worker: Arc<tokio::sync::Semaphore>,
        storage: Arc<dyn WorkflowStorage>,
    ) -> Self {
        // Separate from the workflow engine's own runner lease. This exact Global
        // request keeps the same phase custody across reconstructed operations and
        // endpoint updates, without retaining any completed-payment history.
        let lease_id = WorkflowId::from_bytes(domain_digest(
            b"iroha:private-settlement:global-phase-worker:v1\0",
            &[request.manifest().network_id.as_bytes(), &request.0.digest],
        ));
        Self {
            client,
            request,
            worker,
            storage,
            lease_id,
        }
    }
}
impl SettlementPhases for OnlinePhases {
    fn run(
        &self,
        phase: usize,
        journal: WorkflowJournalV1,
        read_only: bool,
    ) -> WorkflowFuture<'_, std::result::Result<Option<Vec<u8>>, PrivateSettlementError>> {
        Box::pin(async move {
            let permit = self
                .worker
                .clone()
                .try_acquire_owned()
                .map_err(|_| PrivateSettlementError::Capacity)?;
            let lease = self
                .storage
                .acquire_runner(&self.lease_id)
                .map_err(PrivateSettlementError::Custody)?;
            let client = self.client.clone();
            let request = self.request.clone();
            // The original join owner keeps this durable lease through OS TLS
            // teardown, panic and cancelled result cleanup, including when the
            // operation is dropped and another instance reopens the same store.
            let (result, original_lease) = run_native_worker(permit, lease, move || {
                run(&client, &request, phase, &journal, read_only)
            })
            .await?;
            drop(original_lease);
            result
        })
    }
}

fn encode<T: norito::NoritoSerialize>(
    value: &T,
) -> std::result::Result<Option<Vec<u8>>, PrivateSettlementError> {
    let bytes = norito::encode_canonical(value)?;
    if bytes.len() > CERTIFICATE_TRANSCRIPT_BYTES as usize {
        return Err(PrivateSettlementError::Binding);
    }
    Ok(Some(bytes))
}
// Active continuation follows a read-only probe that found the phase pending and was
// recorded as a waiting round; a first start has no such round.
fn continues_waiting_round(journal: &WorkflowJournalV1, phase: usize) -> bool {
    journal.steps[phase]
        .round
        .as_ref()
        .is_some_and(|round| round.state == crate::workflow::RoundStateV1::RoundWaiting)
}
pub(super) fn run(
    client: &Client,
    request: &PrivateSettlementRequest,
    phase: usize,
    journal: &WorkflowJournalV1,
    read_only: bool,
) -> std::result::Result<Option<Vec<u8>>, PrivateSettlementError> {
    let legs = request.0.materials.len();
    if phase == AVAILABILITY {
        // A missing local certificate checkpoint has never authorized promotion. Provisional
        // uploads may exist, so report Waiting rather than inventing external absence.
        if read_only {
            return Ok(None);
        }
        // Each leg's committee certifies its own material. The legs overlap within the
        // bounded leg fan-out and all join before any certificate is used or recorded.
        let certificates = collect_private_settlement_legs_v1(legs, |leg| {
            client.certify_private_settlement_leg_availability_v1(
                &request.0.endpoints[leg],
                &request.0.materials[leg],
            )
        })
        .map_err(PrivateSettlementError::from_protocol)?;
        request.manifest_with(&certificates)?;
        return encode(&certificates);
    }
    let availability =
        transcript::<Vec<PrivateSettlementSidecarAvailabilityV1>>(journal, AVAILABILITY)?;
    let manifest = request.manifest_with(&availability)?;
    // The request already computed every digest once; none can fail here.
    let payload_digests = request
        .0
        .materials
        .iter()
        .map(PrivateSettlementProvisionalLegMaterialV1::payload_digest)
        .collect::<std::result::Result<Vec<_>, _>>()?;
    if phase == PREPARE {
        let certificates = if read_only {
            // Each leg's committee is read on its own; the legs overlap within the bounded
            // leg fan-out and all join before the first leg in order that failed or has no
            // complete certificate yet decides the phase.
            let recovered = collect_private_settlement_leg_results_v1(legs, |leg| {
                let (material, endpoints) = (&request.0.materials[leg], &request.0.endpoints[leg]);
                // A stop between the durable round intent and promotion leaves members that
                // answer 404 for provisional-only material. That is pending, not a failure:
                // active continuation repeats the journal-bound promotion before voting.
                // A QC held by fewer than three members is pending too; Commit needs three
                // signers that each hold it, so active continuation redistributes it first.
                client
                    .recover_private_settlement_phase_certificate_v1(
                        endpoints,
                        &manifest,
                        payload_digests[leg],
                        &material.committee_authority,
                        PrivateSettlementPhaseRecoveryV1::Prepare,
                    )?
                    .into_prepare_probe()
            })
            .map_err(PrivateSettlementError::from_protocol)?;
            let Some(certificates) = recovered else {
                return Ok(None);
            };
            certificates
        } else {
            // A continuation follows a read-only probe that found Prepare pending. It first
            // carries every leg whose Prepare QC three members already report holding: that
            // leg needs no promotion, vote or handoff, and its own Prepare window may have
            // closed while a sibling's is still open. A first start has no such leg.
            let mut certificates = if continues_waiting_round(journal, PREPARE) {
                collect_private_settlement_legs_v1(legs, |leg| {
                    let (material, endpoints) =
                        (&request.0.materials[leg], &request.0.endpoints[leg]);
                    Ok(client
                        .recover_private_settlement_phase_certificate_v1(
                            endpoints,
                            &manifest,
                            payload_digests[leg],
                            &material.committee_authority,
                            PrivateSettlementPhaseRecoveryV1::Prepare,
                        )?
                        .quorum_certificate())
                })
                .map_err(PrivateSettlementError::from_protocol)?
            } else {
                vec![None; legs]
            };
            let pending = (0..legs)
                .filter(|leg| certificates[*leg].is_none())
                .collect::<Vec<_>>();
            if !pending.is_empty() {
                // This exact all-leg certificate snapshot is already durable in the preceding
                // round. Promotion must never recollect availability or change signer subsets.
                client
                    .promote_selected_legs_v1(
                        &request.0.materials,
                        &availability,
                        &request.0.endpoints,
                        &pending,
                    )
                    .map_err(PrivateSettlementError::from_protocol)?;
            }
            // Every promotion above has joined. Each pending committee now stages and votes on
            // its own leg; the legs overlap within the bounded leg fan-out and all join before
            // the first failed leg in order decides the phase.
            let certified = collect_private_settlement_legs_v1(pending.len(), |selected| {
                let leg = pending[selected];
                client.recover_or_certify_private_settlement_prepare_v1(
                    &request.0.endpoints[leg],
                    &manifest,
                    payload_digests[leg],
                    &request.0.materials[leg].committee_authority,
                )
            })
            .map_err(PrivateSettlementError::from_protocol)?;
            for (leg, certificate) in pending.into_iter().zip(certified) {
                certificates[leg] = Some(certificate);
            }
            certificates
                .into_iter()
                .collect::<Option<Vec<_>>>()
                .ok_or(PrivateSettlementError::Binding)?
        };
        // Reuse the complete barrier validator before recording the public certificates.
        Client::build_private_settlement_prepare_barrier_v1(
            manifest,
            &request
                .0
                .materials
                .iter()
                .map(|m| m.committee_authority.clone())
                .collect::<Vec<_>>(),
            request
                .0
                .materials
                .iter()
                .map(|m| m.delta.clone())
                .collect(),
            certificates.clone(),
        )
        .map_err(PrivateSettlementError::from_protocol)?;
        return encode(&certificates);
    }
    if phase == COMMIT {
        let barrier = request.barrier(journal)?;
        // A continuation follows a read-only probe that found Commit pending. It carries every
        // leg that probe accepts, three valid replies and a verified Commit QC, without repair,
        // vote or handoff: that leg's own Commit window may have closed while a sibling's is
        // still open. A first start has no such leg.
        let continuing = !read_only && continues_waiting_round(journal, COMMIT);
        // The registered barrier is final. Each committee votes Commit on its own leg; the
        // legs overlap within the bounded leg fan-out and all join before any is used.
        let recovered = collect_private_settlement_leg_results_v1(legs, |leg| {
            let (material, endpoints) = (&request.0.materials[leg], &request.0.endpoints[leg]);
            if read_only || continuing {
                let recovered = client.recover_private_settlement_commit_certificate_v1(
                    endpoints,
                    payload_digests[leg],
                    &barrier,
                    &material.committee_authority,
                )?;
                if read_only || recovered.is_some() {
                    return Ok(recovered);
                }
            }
            client
                .recover_or_certify_private_settlement_commit_v1(
                    endpoints,
                    payload_digests[leg],
                    &barrier,
                    &material.committee_authority,
                )
                .map(Some)
        })
        .map_err(PrivateSettlementError::from_protocol)?;
        let Some(certificates) = recovered else {
            return Ok(None);
        };
        build_private_settlement_commit_bundle_v1(&barrier, &certificates)
            .map_err(PrivateSettlementError::from_protocol)?;
        return encode(&certificates);
    }
    Err(PrivateSettlementError::Binding)
}
