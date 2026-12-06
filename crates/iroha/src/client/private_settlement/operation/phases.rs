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
    carry: Arc<ProbeCarry>,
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
            carry: Arc::new(ProbeCarry::default()),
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
            let carry = Arc::clone(&self.carry);
            // The original join owner keeps this durable lease through OS TLS
            // teardown, panic and cancelled result cleanup, including when the
            // operation is dropped and another instance reopens the same store.
            let (result, original_lease) = run_native_worker(permit, lease, move || {
                run_carrying(&client, &request, phase, &journal, read_only, &carry)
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

/// The legs that a read-only probe of a round phase verified while a sibling leg was still
/// pending, bound to that round and to the exact statement they certify.
///
/// The engine continues a waiting round right after its probe, under the same round identity
/// and start ordinal. The continuation reuses these legs instead of reading them again: a
/// member whose report completed a leg may omit it from a later read, and a leg whose window
/// has closed could then not complete. Every run of a round phase takes what is kept first, so
/// a continuation sees only the legs of the probe it follows. The journal has no place for
/// partial certificates, so this stays in memory: a stop between the probe and the
/// continuation loses it, and the next probe reads every leg again.
#[derive(Default)]
pub(super) struct ProbeCarry(Mutex<Option<CarriedLegs>>);

struct CarriedLegs {
    phase: usize,
    round: (Digest32, u32),
    statement: Hash,
    certificates: Vec<Option<PrivateSettlementPhaseCertificateV1>>,
}

// The persisted identity and start ordinal of the phase's current round, if it has one.
fn round_binding(journal: &WorkflowJournalV1, phase: usize) -> Option<(Digest32, u32)> {
    let round = journal.steps[phase].round.as_ref()?;
    Some((round.round_id?, round.start_ordinal))
}

impl ProbeCarry {
    /// Take the legs kept for exactly this phase, round and statement; anything else kept is
    /// dropped. Returns one entry per leg, `None` for every leg not carried.
    fn take(
        &self,
        phase: usize,
        round: Option<(Digest32, u32)>,
        statement: Hash,
        legs: usize,
    ) -> std::result::Result<Vec<Option<PrivateSettlementPhaseCertificateV1>>, PrivateSettlementError>
    {
        let kept = lock(&self.0)?.take().filter(|kept| {
            kept.phase == phase
                && Some(kept.round) == round
                && kept.statement == statement
                && kept.certificates.len() == legs
        });
        Ok(kept.map_or_else(|| vec![None; legs], |kept| kept.certificates))
    }

    /// Keep the legs a probe verified for the continuation of the same round.
    fn keep(
        &self,
        phase: usize,
        round: Option<(Digest32, u32)>,
        statement: Hash,
        certificates: Vec<Option<PrivateSettlementPhaseCertificateV1>>,
    ) -> std::result::Result<(), PrivateSettlementError> {
        *lock(&self.0)? = round.map(|round| CarriedLegs {
            phase,
            round,
            statement,
            certificates,
        });
        Ok(())
    }
}

/// [`run_carrying`] with nothing carried in or kept between calls.
#[cfg(test)]
pub(super) fn run(
    client: &Client,
    request: &PrivateSettlementRequest,
    phase: usize,
    journal: &WorkflowJournalV1,
    read_only: bool,
) -> std::result::Result<Option<Vec<u8>>, PrivateSettlementError> {
    run_carrying(
        client,
        request,
        phase,
        journal,
        read_only,
        &ProbeCarry::default(),
    )
}

fn run_carrying(
    client: &Client,
    request: &PrivateSettlementRequest,
    phase: usize,
    journal: &WorkflowJournalV1,
    read_only: bool,
    carry: &ProbeCarry,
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
        let statement = manifest
            .manifest_digest()
            .map_err(|_| PrivateSettlementError::Binding)?;
        let round = round_binding(journal, PREPARE);
        let carried = carry.take(PREPARE, round, statement, legs)?;
        let certificates = if read_only {
            // Each leg's committee is read on its own; the legs overlap within the bounded
            // leg fan-out and all join before the first leg in order that failed or has no
            // complete certificate yet decides the phase.
            let probed = (0..legs)
                .map(|_| std::sync::OnceLock::new())
                .collect::<Vec<_>>();
            let recovered = collect_private_settlement_leg_results_v1(legs, |leg| {
                let (material, endpoints) = (&request.0.materials[leg], &request.0.endpoints[leg]);
                // A stop between the durable round intent and promotion leaves members that
                // answer 404 for provisional-only material. That is pending, not a failure:
                // active continuation repeats the journal-bound promotion before voting.
                // A QC held by fewer than three members is pending too; Commit needs three
                // signers that each hold it, so active continuation redistributes it first.
                let certificate = client
                    .recover_private_settlement_phase_certificate_v1(
                        endpoints,
                        &manifest,
                        payload_digests[leg],
                        &material.committee_authority,
                        PrivateSettlementPhaseRecoveryV1::Prepare,
                    )?
                    .into_prepare_probe()?;
                if let Some(certificate) = &certificate {
                    probed[leg].get_or_init(|| certificate.clone());
                }
                Ok(certificate)
            })
            .map_err(PrivateSettlementError::from_protocol)?;
            let Some(certificates) = recovered else {
                // A sibling is pending: keep the legs this probe verified for the active
                // continuation that follows it.
                let probed = probed.into_iter().map(std::sync::OnceLock::into_inner);
                carry.keep(PREPARE, round, statement, probed.collect())?;
                return Ok(None);
            };
            certificates
        } else {
            // A continuation follows a read-only probe that found Prepare pending. It first
            // carries every leg that probe verified, without reading it again, and then every
            // other leg whose Prepare QC three members now report holding: such a leg needs no
            // promotion, vote or handoff, and its own Prepare window may have closed while a
            // sibling's is still open. A first start has no such leg.
            let mut certificates = if continues_waiting_round(journal, PREPARE) {
                collect_private_settlement_legs_v1(legs, |leg| {
                    let (material, endpoints) =
                        (&request.0.materials[leg], &request.0.endpoints[leg]);
                    if let Some(certificate) = &carried[leg] {
                        // Verified by the probe; checked again before it is reused.
                        revalidate_carried_certificate_v1(
                            &manifest,
                            payload_digests[leg],
                            &material.committee_authority,
                            PrivateSettlementPhaseV1::Prepare,
                            private_settlement_reserved_prepared_digest_v1(),
                            certificate,
                        )?;
                        return Ok(Some(certificate.clone()));
                    }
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
        let round = round_binding(journal, COMMIT);
        let carried = carry.take(COMMIT, round, barrier.prepared_bundle_digest, legs)?;
        // A continuation follows a read-only probe that found Commit pending. It carries every
        // leg that probe verified (three valid replies and a verified Commit QC) without
        // reading it again, then every other leg its own read accepts, without repair, vote or
        // handoff: that leg's own Commit window may have closed while a sibling's is still
        // open. A first start has no such leg.
        let continuing = !read_only && continues_waiting_round(journal, COMMIT);
        let probed = (0..legs)
            .map(|_| std::sync::OnceLock::new())
            .collect::<Vec<_>>();
        // The registered barrier is final. Each committee votes Commit on its own leg; the
        // legs overlap within the bounded leg fan-out and all join before any is used.
        let recovered = collect_private_settlement_leg_results_v1(legs, |leg| {
            let (material, endpoints) = (&request.0.materials[leg], &request.0.endpoints[leg]);
            if continuing && let Some(certificate) = &carried[leg] {
                // Verified by the probe; checked again before it is reused.
                revalidate_carried_certificate_v1(
                    &barrier.manifest,
                    payload_digests[leg],
                    &material.committee_authority,
                    PrivateSettlementPhaseV1::Commit,
                    barrier.prepared_bundle_digest,
                    certificate,
                )?;
                return Ok(Some(certificate.clone()));
            }
            if read_only || continuing {
                let recovered = client.recover_private_settlement_commit_certificate_v1(
                    endpoints,
                    payload_digests[leg],
                    &barrier,
                    &material.committee_authority,
                )?;
                if read_only && let Some(certificate) = &recovered {
                    probed[leg].get_or_init(|| certificate.clone());
                }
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
            // Only a read-only probe leaves a leg pending: keep the legs it verified for the
            // active continuation that follows it.
            let probed = probed.into_iter().map(std::sync::OnceLock::into_inner);
            carry.keep(
                COMMIT,
                round,
                barrier.prepared_bundle_digest,
                probed.collect(),
            )?;
            return Ok(None);
        };
        build_private_settlement_commit_bundle_v1(&barrier, &certificates)
            .map_err(PrivateSettlementError::from_protocol)?;
        return encode(&certificates);
    }
    Err(PrivateSettlementError::Binding)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::evidence_http_tests::{base_url, client_with_base_url};

    #[test]
    fn probe_carry_is_taken_once_and_only_by_its_own_phase_round_and_statement() {
        let client = client_with_base_url(base_url());
        let (barrier, _) =
            crate::client::private_settlement::tests::finalization_fixture_v1(&client);
        let certificates = vec![Some(barrier.prepare_certificates[0].clone()), None];
        let (round, statement) = (Some(([7; 32], 1)), Hash::new(b"carried statement"));
        let carry = ProbeCarry::default();
        let none = vec![None; 2];
        // Another phase, round identity, restart ordinal, statement or leg count drops it.
        for (phase, other_round, other_statement, legs) in [
            (COMMIT, round, statement, 2),
            (PREPARE, Some(([8; 32], 1)), statement, 2),
            (PREPARE, Some(([7; 32], 2)), statement, 2),
            (PREPARE, None, statement, 2),
            (PREPARE, round, Hash::new(b"another statement"), 2),
            (PREPARE, round, statement, 3),
        ] {
            carry
                .keep(PREPARE, round, statement, certificates.clone())
                .unwrap();
            assert_eq!(
                carry
                    .take(phase, other_round, other_statement, legs)
                    .unwrap(),
                vec![None; legs]
            );
            assert_eq!(carry.take(PREPARE, round, statement, 2).unwrap(), none);
        }
        // The exact binding takes it once.
        carry
            .keep(PREPARE, round, statement, certificates.clone())
            .unwrap();
        assert_eq!(
            carry.take(PREPARE, round, statement, 2).unwrap(),
            certificates
        );
        assert_eq!(carry.take(PREPARE, round, statement, 2).unwrap(), none);
        // A round without a persisted identity keeps nothing.
        carry.keep(PREPARE, None, statement, certificates).unwrap();
        assert_eq!(carry.take(PREPARE, None, statement, 2).unwrap(), none);
    }
}
