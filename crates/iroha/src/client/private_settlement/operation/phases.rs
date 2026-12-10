//! Reuse the certificate owners on a bounded worker without persisting restricted artifacts.

use super::*;
use std::sync::atomic::{AtomicBool, Ordering};

pub(super) trait SettlementPhases: Send + Sync {
    fn run(
        &self,
        phase: usize,
        journal: WorkflowJournalV1,
        pass: PhasePass,
    ) -> WorkflowFuture<'_, PhaseRun>;

    /// Drop in-memory phase evidence that this journal no longer needs.
    fn forget_settled(
        &self,
        _journal: &WorkflowJournalV1,
    ) -> std::result::Result<(), PrivateSettlementError> {
        Ok(())
    }
}

/// How one round-phase collection reads its committees.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PhasePass {
    /// A read-only probe: it reads committee custody and never repairs, votes or hands off.
    Probe,
    /// A driver call's first active collection: a first start, or the continuation of a round
    /// recorded as waiting.
    Active,
    /// A repeat of the call's active Commit collection. Like a continuation, it first reads
    /// every leg not kept under the wallet recovery rule (three valid bound replies and one
    /// verified Commit QC) and certifies only a leg that this read does not complete. Other
    /// phases treat it as [`Self::Active`].
    Repeat,
}

/// One round-phase collection.
pub(super) struct PhaseRun {
    /// The transcript, `None` while a probed phase is pending, or the leg fan-out's selected
    /// error.
    pub(super) result: std::result::Result<Option<Vec<u8>>, PrivateSettlementError>,
    /// Whether the driver may repeat this collection: it is a failed active Commit collection,
    /// and every leg that failed in it fell short of three verified votes only by members that
    /// answered the uniform phase rejection. No failed leg returned a typed admission refusal or
    /// any other error, and no leg worker failed to start or panicked. Each leg's failure, and
    /// each joined window's worker failures, are noted before the leg fan-out selects one error
    /// and discards the others.
    pub(super) repeatable: bool,
}

impl From<std::result::Result<Option<Vec<u8>>, PrivateSettlementError>> for PhaseRun {
    /// A collection that is never repeated.
    fn from(result: std::result::Result<Option<Vec<u8>>, PrivateSettlementError>) -> Self {
        Self {
            result,
            repeatable: false,
        }
    }
}

pub(super) struct OnlinePhases {
    client: Client,
    request: PrivateSettlementRequest,
    worker: Arc<tokio::sync::Semaphore>,
    storage: Arc<dyn WorkflowStorage>,
    lease_id: WorkflowId,
    evidence: PrivateSettlementLegEvidence,
}
impl OnlinePhases {
    pub fn new(
        client: Client,
        request: PrivateSettlementRequest,
        worker: Arc<tokio::sync::Semaphore>,
        storage: Arc<dyn WorkflowStorage>,
        evidence: PrivateSettlementLegEvidence,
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
            evidence,
        }
    }
}
impl SettlementPhases for OnlinePhases {
    fn run(
        &self,
        phase: usize,
        journal: WorkflowJournalV1,
        pass: PhasePass,
    ) -> WorkflowFuture<'_, PhaseRun> {
        Box::pin(async move {
            let collection = async {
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
                let evidence = self.evidence.clone();
                // The original join owner keeps this durable lease through OS TLS
                // teardown, panic and cancelled result cleanup, including when the
                // operation is dropped and another instance reopens the same store.
                let (collection, original_lease) = run_native_worker(permit, lease, move || {
                    run_with_evidence(&client, &request, phase, &journal, pass, &evidence)
                })
                .await?;
                drop(original_lease);
                Ok(collection)
            };
            collection
                .await
                .unwrap_or_else(|error| PhaseRun::from(Err(error)))
        })
    }

    fn forget_settled(
        &self,
        journal: &WorkflowJournalV1,
    ) -> std::result::Result<(), PrivateSettlementError> {
        self.evidence.forget_settled(journal)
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
// A Commit leg that fell short of three verified votes only by members that answered the
// uniform phase rejection: the typed phase quorum error (never a typed admission refusal, which
// the collector reports instead when one was observed) whose verified votes and phase
// rejections together reach three. Torii's rejection names no cause, so this also matches a leg
// whose members refuse for good; the driver's bounds end that wait.
fn refused_commit_shortfall(error: &eyre::Report) -> bool {
    error
        .downcast_ref::<PrivateSettlementPhaseQuorumError>()
        .is_some_and(PrivateSettlementPhaseQuorumError::refusals_could_complete_quorum)
}

// `refused_commit_shortfall` for a collection's selected error.
fn commit_shortfall_is_refused(error: &PrivateSettlementError) -> bool {
    matches!(error, PrivateSettlementError::Protocol(report) if refused_commit_shortfall(report))
}

// Active continuation follows a read-only probe that found the phase pending and was
// recorded as a waiting round; a first start has no such round.
fn continues_waiting_round(journal: &WorkflowJournalV1, phase: usize) -> bool {
    journal.steps[phase]
        .round
        .as_ref()
        .is_some_and(|round| round.state == crate::workflow::RoundStateV1::RoundWaiting)
}

/// Leg certificates verified in this process for the current round of each round phase of
/// one live private-settlement request.
///
/// A member whose report completed a leg may omit it from a later read, and once a leg's vote
/// window has closed its committee cannot certify it again. So every later probe and retry of a
/// round phase that holds this evidence reuses the legs kept here, each checked again against
/// its exact leg statement, instead of reading their committees again. A leg is kept as soon
/// as its own collector accepts it as complete, before a sibling leg's failure ends the call.
/// Keeping it does not change the leg fan-out's error rule: a joined window with a failed or
/// pending leg still returns one selected result, so an earlier pending leg can decide it
/// before a later ordinary failure, and no later window starts. Every operation opened with
/// the same evidence shares it, as the one-call wallet does across those of its public calls
/// that open a prepared operation; [`AccountClient::private_settlement`] gives each operation
/// its own.
///
/// Bounded: one entry for Prepare and one for Commit, each bound to that phase's durable round
/// identity and start ordinal, the exact statement its certificates sign and the bundle's leg
/// count, and holding at most one public phase certificate per leg. A different binding
/// replaces the entry, and a phase's entry is discarded when the driver next loads a journal
/// that records the phase complete or another current round. Nothing here is persisted, and
/// the journal has no place for partial certificates: a process stop loses it, and a new
/// process must obtain again from the committees whatever evidence the journal has not
/// checkpointed.
#[derive(Clone, Default)]
pub struct PrivateSettlementLegEvidence(Arc<Mutex<[Option<VerifiedLegs>; 2]>>);

impl std::fmt::Debug for PrivateSettlementLegEvidence {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PrivateSettlementLegEvidence")
            .finish_non_exhaustive()
    }
}

// One optional certificate per leg of the bundle, in leg order.
type KeptLegs = Vec<Option<PrivateSettlementPhaseCertificateV1>>;

struct VerifiedLegs {
    round: (Digest32, u32),
    statement: Hash,
    certificates: KeptLegs,
}

impl VerifiedLegs {
    fn binds(&self, round: Option<(Digest32, u32)>, statement: Hash, legs: usize) -> bool {
        Some(self.round) == round && self.statement == statement && self.certificates.len() == legs
    }
}

// The entry of a round phase.
fn evidence_slot(phase: usize) -> Option<usize> {
    match phase {
        PREPARE => Some(0),
        COMMIT => Some(1),
        _ => None,
    }
}

// The persisted identity and start ordinal of the phase's current round, if it has one.
fn round_binding(journal: &WorkflowJournalV1, phase: usize) -> Option<(Digest32, u32)> {
    let round = journal.steps[phase].round.as_ref()?;
    Some((round.round_id?, round.start_ordinal))
}

impl PrivateSettlementLegEvidence {
    /// The legs kept for exactly this phase, round, statement and leg count, one entry per
    /// leg and `None` for a leg not kept. An entry of the phase with another binding is
    /// discarded.
    fn kept(
        &self,
        phase: usize,
        round: Option<(Digest32, u32)>,
        statement: Hash,
        legs: usize,
    ) -> std::result::Result<KeptLegs, PrivateSettlementError> {
        let Some(slot) = evidence_slot(phase) else {
            return Ok(vec![None; legs]);
        };
        let mut entries = lock(&self.0)?;
        if entries[slot]
            .as_ref()
            .is_some_and(|entry| !entry.binds(round, statement, legs))
        {
            entries[slot] = None;
        }
        Ok(entries[slot]
            .as_ref()
            .map_or_else(|| vec![None; legs], |entry| entry.certificates.clone()))
    }

    /// Keep one leg's certificate, which its own collector verified, beside the legs already
    /// kept for the same binding. A round without a persisted identity keeps nothing.
    fn keep(
        &self,
        phase: usize,
        round: Option<(Digest32, u32)>,
        statement: Hash,
        (leg, legs): (usize, usize),
        certificate: &PrivateSettlementPhaseCertificateV1,
    ) -> std::result::Result<(), PrivateSettlementError> {
        let (Some(slot), Some(bound)) = (evidence_slot(phase), round) else {
            return Ok(());
        };
        if leg >= legs {
            return Err(PrivateSettlementError::Binding);
        }
        let mut entries = lock(&self.0)?;
        if !entries[slot]
            .as_ref()
            .is_some_and(|entry| entry.binds(round, statement, legs))
        {
            entries[slot] = Some(VerifiedLegs {
                round: bound,
                statement,
                certificates: vec![None; legs],
            });
        }
        if let Some(entry) = &mut entries[slot] {
            entry.certificates[leg] = Some(certificate.clone());
        }
        Ok(())
    }

    /// Discard a phase's entry unless its round is `current`, the phase's current round.
    fn retain_round(
        &self,
        phase: usize,
        current: Option<(Digest32, u32)>,
    ) -> std::result::Result<(), PrivateSettlementError> {
        let Some(slot) = evidence_slot(phase) else {
            return Ok(());
        };
        let mut entries = lock(&self.0)?;
        if entries[slot]
            .as_ref()
            .is_some_and(|entry| Some(entry.round) != current)
        {
            entries[slot] = None;
        }
        Ok(())
    }

    /// Discard the entry of every round phase that this journal records as complete or whose
    /// current round is another one.
    fn forget_settled(
        &self,
        journal: &WorkflowJournalV1,
    ) -> std::result::Result<(), PrivateSettlementError> {
        for phase in [PREPARE, COMMIT] {
            let current = if journal.steps[phase].is_done() {
                None
            } else {
                round_binding(journal, phase)
            };
            self.retain_round(phase, current)?;
        }
        Ok(())
    }
}

/// [`run_with_evidence`] with nothing kept before or after the call.
#[cfg(test)]
pub(super) fn run(
    client: &Client,
    request: &PrivateSettlementRequest,
    phase: usize,
    journal: &WorkflowJournalV1,
    read_only: bool,
) -> std::result::Result<Option<Vec<u8>>, PrivateSettlementError> {
    let pass = if read_only {
        PhasePass::Probe
    } else {
        PhasePass::Active
    };
    run_with_evidence(
        client,
        request,
        phase,
        journal,
        pass,
        &PrivateSettlementLegEvidence::default(),
    )
    .result
}

fn run_with_evidence(
    client: &Client,
    request: &PrivateSettlementRequest,
    phase: usize,
    journal: &WorkflowJournalV1,
    pass: PhasePass,
    evidence: &PrivateSettlementLegEvidence,
) -> PhaseRun {
    // Set by any leg of a Commit collection that failed other than by a refused shortfall, and
    // by the leg fan-out for any leg worker that could not start or panicked.
    let unexplained = AtomicBool::new(false);
    let result = collect_phase(
        client,
        request,
        phase,
        journal,
        pass,
        evidence,
        &unexplained,
    );
    // The selected error must qualify too: it can come from no leg, such as a bundle check
    // after every leg completed.
    let repeatable = phase == COMMIT
        && pass != PhasePass::Probe
        && !unexplained.into_inner()
        && result
            .as_ref()
            .err()
            .is_some_and(commit_shortfall_is_refused);
    PhaseRun { result, repeatable }
}

fn collect_phase(
    client: &Client,
    request: &PrivateSettlementRequest,
    phase: usize,
    journal: &WorkflowJournalV1,
    pass: PhasePass,
    evidence: &PrivateSettlementLegEvidence,
    unexplained: &AtomicBool,
) -> std::result::Result<Option<Vec<u8>>, PrivateSettlementError> {
    let legs = request.0.materials.len();
    let read_only = pass == PhasePass::Probe;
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
        let kept = evidence.kept(PREPARE, round, statement, legs)?;
        // A leg is kept as soon as its own collector accepted it, before any sibling joins.
        let keep = |leg: usize, certificate: &PrivateSettlementPhaseCertificateV1| {
            evidence.keep(PREPARE, round, statement, (leg, legs), certificate)
        };
        // A kept leg is checked again and reused; its committee is not read again.
        let reuse = |leg: usize| {
            kept[leg]
                .as_ref()
                .map(|certificate| {
                    revalidate_carried_certificate_v1(
                        &manifest,
                        payload_digests[leg],
                        &request.0.materials[leg].committee_authority,
                        PrivateSettlementPhaseV1::Prepare,
                        private_settlement_reserved_prepared_digest_v1(),
                        certificate,
                    )
                    .map(|()| certificate.clone())
                })
                .transpose()
        };
        let certificates = if read_only {
            // Each leg's committee is read on its own; the legs overlap within the bounded
            // leg fan-out and all join before the first leg in order that failed or has no
            // complete certificate yet decides the phase.
            let recovered = collect_private_settlement_leg_results_v1(legs, |leg| {
                if let Some(certificate) = reuse(leg)? {
                    return Ok(Some(certificate));
                }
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
                    keep(leg, certificate)?;
                }
                Ok(certificate)
            })
            .map_err(PrivateSettlementError::from_protocol)?;
            // A pending sibling leaves every leg this probe accepted kept for the next run.
            let Some(certificates) = recovered else {
                return Ok(None);
            };
            certificates
        } else {
            // A continuation follows a read-only probe that found Prepare pending. It reuses
            // every kept leg and then takes every other leg whose Prepare QC three members now
            // report holding: such a leg needs no promotion, vote or handoff, and its own
            // Prepare window may have closed while a sibling's is still open. A first start
            // reads no committee here.
            let mut certificates = if continues_waiting_round(journal, PREPARE) {
                collect_private_settlement_legs_v1(legs, |leg| {
                    if let Some(certificate) = reuse(leg)? {
                        return Ok(Some(certificate));
                    }
                    let (material, endpoints) =
                        (&request.0.materials[leg], &request.0.endpoints[leg]);
                    let certificate = client
                        .recover_private_settlement_phase_certificate_v1(
                            endpoints,
                            &manifest,
                            payload_digests[leg],
                            &material.committee_authority,
                            PrivateSettlementPhaseRecoveryV1::Prepare,
                        )?
                        .quorum_certificate();
                    if let Some(certificate) = &certificate {
                        keep(leg, certificate)?;
                    }
                    Ok(certificate)
                })
            } else {
                (0..legs).map(reuse).collect()
            }
            .map_err(PrivateSettlementError::from_protocol)?;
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
                let certificate = client.recover_or_certify_private_settlement_prepare_v1(
                    &request.0.endpoints[leg],
                    &manifest,
                    payload_digests[leg],
                    &request.0.materials[leg].committee_authority,
                )?;
                keep(leg, &certificate)?;
                Ok(certificate)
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
        let (round, statement) = (
            round_binding(journal, COMMIT),
            barrier.prepared_bundle_digest,
        );
        let kept = evidence.kept(COMMIT, round, statement, legs)?;
        // A continuation follows a read-only probe that found Commit pending, and a repeat
        // follows this call's failed active collection of the round. Every run reuses each kept
        // leg (three bound replies and a verified Commit QC) without reading it again. A probe,
        // continuation or repeat then takes every other leg its own read accepts (three valid
        // bound replies and one verified Commit QC), without repair, vote or handoff: that
        // leg's own Commit window may have closed while a sibling's is still open, and another
        // authorized coordinator's partial handoff may have left its QC with fewer than three
        // members. A first start skips that wallet recovery probe; its restart-safe collector
        // still reads committee custody before it asks for votes.
        let continuing =
            pass == PhasePass::Repeat || (!read_only && continues_waiting_round(journal, COMMIT));
        let certify = |leg: usize| -> eyre::Result<Option<PrivateSettlementPhaseCertificateV1>> {
            let (material, endpoints) = (&request.0.materials[leg], &request.0.endpoints[leg]);
            if let Some(certificate) = &kept[leg] {
                // Checked again before it is reused.
                revalidate_carried_certificate_v1(
                    &barrier.manifest,
                    payload_digests[leg],
                    &material.committee_authority,
                    PrivateSettlementPhaseV1::Commit,
                    statement,
                    certificate,
                )?;
                return Ok(Some(certificate.clone()));
            }
            let recovered = if read_only || continuing {
                client.recover_private_settlement_commit_certificate_v1(
                    endpoints,
                    payload_digests[leg],
                    &barrier,
                    &material.committee_authority,
                )?
            } else {
                None
            };
            let certificate = if recovered.is_none() && !read_only {
                Some(client.recover_or_certify_private_settlement_commit_v1(
                    endpoints,
                    payload_digests[leg],
                    &barrier,
                    &material.committee_authority,
                )?)
            } else {
                recovered
            };
            // Kept as soon as this leg's own collector accepted it, before any sibling joins.
            if let Some(certificate) = &certificate {
                evidence.keep(COMMIT, round, statement, (leg, legs), certificate)?;
            }
            Ok(certificate)
        };
        // The registered barrier is final. Each committee votes Commit on its own leg; the
        // legs overlap within the bounded leg fan-out and all join before any is used. Each
        // leg's failure is classified here, and the fan-out notes a leg worker that could not
        // start or panicked, before the fan-out selects one error: such a worker never returns
        // to this classification, and an earlier leg's error can decide before it is examined.
        let recovered =
            collect_private_settlement_leg_results_observed_v1(legs, unexplained, |leg| {
                let outcome = certify(leg);
                if outcome
                    .as_ref()
                    .is_err_and(|error| !refused_commit_shortfall(error))
                {
                    unexplained.store(true, Ordering::Relaxed);
                }
                outcome
            })
            .map_err(PrivateSettlementError::from_protocol)?;
        // Only a read-only probe leaves a leg pending; every leg it accepted stays kept.
        let Some(certificates) = recovered else {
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
    fn leg_evidence_is_reused_only_for_its_own_phase_round_statement_and_leg_count() {
        let client = client_with_base_url(base_url());
        let (barrier, commits) =
            crate::client::private_settlement::tests::finalization_fixture_v1(&client);
        let (first, second) = (&barrier.prepare_certificates[0], &commits[0]);
        let (round, statement) = (Some(([7; 32], 1)), Hash::new(b"kept statement"));
        let evidence = PrivateSettlementLegEvidence::default();
        let none = vec![None; 2];
        let kept = vec![Some(first.clone()), None];
        // Another phase, round identity, restart ordinal, statement or leg count finds
        // nothing. Such a lookup of the same phase discards the entry; another phase's
        // lookup leaves it.
        for (phase, other_round, other_statement, legs) in [
            (COMMIT, round, statement, 2),
            (PREPARE, Some(([8; 32], 1)), statement, 2),
            (PREPARE, Some(([7; 32], 2)), statement, 2),
            (PREPARE, None, statement, 2),
            (PREPARE, round, Hash::new(b"another statement"), 2),
            (PREPARE, round, statement, 3),
        ] {
            evidence
                .keep(PREPARE, round, statement, (0, 2), first)
                .unwrap();
            assert_eq!(
                evidence
                    .kept(phase, other_round, other_statement, legs)
                    .unwrap(),
                vec![None; legs]
            );
            let expected = if phase == PREPARE { &none } else { &kept };
            assert_eq!(
                &evidence.kept(PREPARE, round, statement, 2).unwrap(),
                expected
            );
            evidence.retain_round(PREPARE, None).unwrap();
        }
        // The exact binding is reused by every later lookup, and legs are kept one by one.
        evidence
            .keep(PREPARE, round, statement, (0, 2), first)
            .unwrap();
        for _ in 0..2 {
            assert_eq!(evidence.kept(PREPARE, round, statement, 2).unwrap(), kept);
        }
        evidence
            .keep(PREPARE, round, statement, (1, 2), second)
            .unwrap();
        let both = vec![Some(first.clone()), Some(second.clone())];
        assert_eq!(evidence.kept(PREPARE, round, statement, 2).unwrap(), both);
        // A leg beyond the bundle's leg count is refused and changes nothing.
        assert!(matches!(
            evidence.keep(PREPARE, round, statement, (2, 2), first),
            Err(PrivateSettlementError::Binding)
        ));
        assert_eq!(evidence.kept(PREPARE, round, statement, 2).unwrap(), both);
        // The two round phases are kept apart, and every clone shares the same entries.
        let shared = evidence.clone();
        shared
            .keep(COMMIT, round, statement, (1, 2), second)
            .unwrap();
        let commit = vec![None, Some(second.clone())];
        assert_eq!(evidence.kept(COMMIT, round, statement, 2).unwrap(), commit);
        assert_eq!(evidence.kept(PREPARE, round, statement, 2).unwrap(), both);
        // A leg kept under another binding replaces the entry instead of joining it.
        let restarted = Some(([7; 32], 2));
        evidence
            .keep(PREPARE, restarted, statement, (1, 2), second)
            .unwrap();
        assert_eq!(
            evidence.kept(PREPARE, restarted, statement, 2).unwrap(),
            vec![None, Some(second.clone())]
        );
        // Only the phase's current round keeps its entry; durable completion (no current
        // round) discards it.
        evidence.retain_round(COMMIT, round).unwrap();
        assert_eq!(evidence.kept(COMMIT, round, statement, 2).unwrap(), commit);
        evidence.retain_round(COMMIT, restarted).unwrap();
        assert_eq!(evidence.kept(COMMIT, round, statement, 2).unwrap(), none);
        evidence
            .keep(COMMIT, round, statement, (1, 2), second)
            .unwrap();
        evidence.retain_round(COMMIT, None).unwrap();
        assert_eq!(evidence.kept(COMMIT, round, statement, 2).unwrap(), none);
        // A round without a persisted identity keeps nothing.
        evidence
            .keep(PREPARE, None, statement, (0, 2), first)
            .unwrap();
        assert_eq!(evidence.kept(PREPARE, None, statement, 2).unwrap(), none);
    }
}
