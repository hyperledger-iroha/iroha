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
/// The Prepare entry also holds, for each leg, each committee member's last definitive answer
/// to this journal's promotion of the leg in this process. A member that acknowledged it
/// (stored or already stored) is bound: a sidecar never replaces a promoted record and refuses
/// a promotion under another availability certificate, so such a member holds the record that
/// this journal's Prepare statement names. A member that refused it with 409
/// `private_settlement_conflict` is conflicted and never counted. Only a whole-committee
/// promotion, or the challenge in the first Prepare pass of a call that resumes the round,
/// sends to a conflicted member again. A leg whose Prepare vote collection fails
/// loses both sets, so the next pass promotes its whole committee again (see the Prepare branch
/// of `collect_phase`). Beside them the entry holds the current call's upload counts: per leg,
/// the whole-committee promotions and the members sent the single upload, and whether the
/// call's first Prepare pass has run. [`Self::begin_call`] starts them afresh.
///
/// Bounded: one entry for Prepare and one for Commit, each bound to that phase's durable round
/// identity and start ordinal, the exact statement its certificates sign and the bundle's leg
/// count, and holding at most one public phase certificate and, for Prepare, three sets of
/// committee roster indices and one count per leg. A different binding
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

// One set of committee roster indices per leg of the bundle, in leg order.
type LegMembers = Vec<BTreeSet<usize>>;

struct VerifiedLegs {
    round: (Digest32, u32),
    statement: Hash,
    certificates: KeptLegs,
    // Per leg, the roster indices of the members that acknowledged this journal's promotion in
    // this process. Prepare only; empty sets for Commit.
    bound: LegMembers,
    // Per leg, the roster indices of the members whose last answer to this journal's promotion
    // in this process was 409 `private_settlement_conflict`. Never in `bound`. Prepare only.
    conflicted: LegMembers,
    // The current call's audit-wait uploads of this Prepare round. Prepare only.
    call: PrepareCall,
}

/// One call's audit-wait uploads of the current Prepare round.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct PrepareCall {
    // Per leg, the whole-committee promotions sent in this call.
    whole: Vec<u8>,
    // Per leg, the members sent the single upload in this call.
    single: LegMembers,
    // Whether this call's first Prepare pass has run.
    passed: bool,
}

impl PrepareCall {
    fn new(legs: usize) -> Self {
        Self {
            whole: vec![0; legs],
            single: vec![BTreeSet::new(); legs],
            passed: false,
        }
    }

    // Count the uploads `selection` sends and the pass that selects them. A challenge and its
    // rehydration are one charge.
    fn record(&mut self, selection: &[(usize, Option<PrivateSettlementMemberUploadsV1>)]) {
        for (leg, members) in selection {
            match members {
                None => {
                    if let Some(whole) = self.whole.get_mut(*leg) {
                        *whole = whole.saturating_add(1);
                    }
                }
                Some(uploads) => {
                    if let Some(single) = self.single.get_mut(*leg) {
                        single.extend(uploads.members.iter().copied());
                    }
                }
            }
        }
        self.passed = true;
    }
}

impl VerifiedLegs {
    fn new(round: (Digest32, u32), statement: Hash, legs: usize) -> Self {
        Self {
            round,
            statement,
            certificates: vec![None; legs],
            bound: vec![BTreeSet::new(); legs],
            conflicted: vec![BTreeSet::new(); legs],
            call: PrepareCall::new(legs),
        }
    }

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
            entries[slot] = Some(VerifiedLegs::new(bound, statement, legs));
        }
        if let Some(entry) = &mut entries[slot] {
            entry.certificates[leg] = Some(certificate.clone());
        }
        Ok(())
    }

    /// Per leg, the committee members that acknowledged this journal's promotion in this
    /// process for exactly this Prepare round, statement and leg count, and the members that
    /// refused it with the store conflict; empty sets when none did. An entry with another
    /// binding is discarded.
    fn promoted(
        &self,
        round: Option<(Digest32, u32)>,
        statement: Hash,
        legs: usize,
    ) -> std::result::Result<(LegMembers, LegMembers), PrivateSettlementError> {
        let index = evidence_slot(PREPARE).ok_or(PrivateSettlementError::Binding)?;
        let mut entries = lock(&self.0)?;
        let slot = &mut entries[index];
        if slot
            .as_ref()
            .is_some_and(|entry| !entry.binds(round, statement, legs))
        {
            *slot = None;
        }
        Ok(slot.as_ref().map_or_else(
            || (vec![BTreeSet::new(); legs], vec![BTreeSet::new(); legs]),
            |entry| (entry.bound.clone(), entry.conflicted.clone()),
        ))
    }

    /// Forget the bound and the conflicted members of leg `leg` for this Prepare round, whose
    /// vote collection failed.
    fn unbind(
        &self,
        round: Option<(Digest32, u32)>,
        statement: Hash,
        (leg, legs): (usize, usize),
    ) -> std::result::Result<(), PrivateSettlementError> {
        let index = evidence_slot(PREPARE).ok_or(PrivateSettlementError::Binding)?;
        let mut entries = lock(&self.0)?;
        if let Some(entry) = entries[index]
            .as_mut()
            .filter(|entry| entry.binds(round, statement, legs))
        {
            entry
                .bound
                .get_mut(leg)
                .ok_or(PrivateSettlementError::Binding)?
                .clear();
            entry
                .conflicted
                .get_mut(leg)
                .ok_or(PrivateSettlementError::Binding)?
                .clear();
        }
        Ok(())
    }

    /// Record that roster member `member` of leg `leg`'s committee acknowledged this journal's
    /// promotion for this Prepare round (`conflict` false), or refused it with the store
    /// conflict (`conflict` true): the member joins one set and leaves the other. A round
    /// without a persisted identity keeps nothing.
    fn bind(
        &self,
        round: Option<(Digest32, u32)>,
        statement: Hash,
        (leg, legs): (usize, usize),
        member: usize,
        conflict: bool,
    ) -> std::result::Result<(), PrivateSettlementError> {
        let Some(bound) = round else {
            return Ok(());
        };
        if leg >= legs {
            return Err(PrivateSettlementError::Binding);
        }
        let index = evidence_slot(PREPARE).ok_or(PrivateSettlementError::Binding)?;
        let mut entries = lock(&self.0)?;
        let slot = &mut entries[index];
        if !slot
            .as_ref()
            .is_some_and(|entry| entry.binds(round, statement, legs))
        {
            *slot = Some(VerifiedLegs::new(bound, statement, legs));
        }
        if let Some(entry) = slot {
            let (joined, left) = if conflict {
                (&mut entry.conflicted[leg], &mut entry.bound[leg])
            } else {
                (&mut entry.bound[leg], &mut entry.conflicted[leg])
            };
            joined.insert(member);
            left.remove(&member);
        }
        Ok(())
    }

    /// Start a `run` or `abort` call of an operation holding this evidence: the audit wait's
    /// per-call upload counts of the current Prepare round start afresh. Bound and conflicted
    /// members are kept.
    pub(super) fn begin_call(&self) -> std::result::Result<(), PrivateSettlementError> {
        let index = evidence_slot(PREPARE).ok_or(PrivateSettlementError::Binding)?;
        if let Some(entry) = &mut lock(&self.0)?[index] {
            entry.call = PrepareCall::new(entry.certificates.len());
        }
        Ok(())
    }

    /// The uploads `select` chooses from this call's counts for exactly this Prepare round,
    /// statement and leg count, counted in this call before anything is sent. An entry with
    /// another binding is replaced, so a new round starts with fresh counts. A round without a
    /// persisted identity keeps nothing: `select` then sees fresh counts.
    fn select_uploads(
        &self,
        round: Option<(Digest32, u32)>,
        statement: Hash,
        legs: usize,
        select: impl FnOnce(&PrepareCall) -> Vec<(usize, Option<PrivateSettlementMemberUploadsV1>)>,
    ) -> std::result::Result<
        Vec<(usize, Option<PrivateSettlementMemberUploadsV1>)>,
        PrivateSettlementError,
    > {
        let Some(bound) = round else {
            return Ok(select(&PrepareCall::new(legs)));
        };
        let index = evidence_slot(PREPARE).ok_or(PrivateSettlementError::Binding)?;
        let mut entries = lock(&self.0)?;
        let slot = &mut entries[index];
        if !slot
            .as_ref()
            .is_some_and(|entry| entry.binds(round, statement, legs))
        {
            *slot = Some(VerifiedLegs::new(bound, statement, legs));
        }
        let entry = slot.as_mut().ok_or(PrivateSettlementError::Binding)?;
        let selection = select(&entry.call);
        entry.call.record(&selection);
        Ok(selection)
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

// One pass's audit observations of the selected (pending) legs, in the order given: for each
// roster member of a leg's committee, the lifecycle it reported in this pass, if it reported
// one. Lifecycle is a scheduling hint, never vote evidence.
type AuditObservations = Vec<Vec<Option<PrivateSettlementLifecycleDtoV1>>>;

// Whether a lifecycle is terminal custody.
fn terminal_lifecycle(lifecycle: PrivateSettlementLifecycleDtoV1) -> bool {
    use PrivateSettlementLifecycleDtoV1::*;
    matches!(lifecycle, Aborted | Expired)
}

// Whether a lifecycle is at the audit threshold (`Audited` or later, not terminal).
fn audited_lifecycle(lifecycle: PrivateSettlementLifecycleDtoV1) -> bool {
    use PrivateSettlementLifecycleDtoV1::*;
    matches!(lifecycle, Audited | Prepared | CommitCertified | Finalized)
}

// Three members of one observed leg reporting terminal custody, counted or not, end the phase,
// whatever every other leg reports.
fn terminal_custody(observed: &[Vec<Option<PrivateSettlementLifecycleDtoV1>>]) -> Result<()> {
    let quorum = usize::from(PRIVATE_SETTLEMENT_COMMITTEE_QUORUM_V1);
    if observed.iter().any(|members| {
        members
            .iter()
            .flatten()
            .filter(|lifecycle| terminal_lifecycle(**lifecycle))
            .count()
            >= quorum
    }) {
        return Err(eyre!(
            "private-settlement committee reported terminal custody"
        ));
    }
    Ok(())
}

// Whether every observed leg has three members at the audit threshold (`Audited` or later)
// among the members that `counted` admits by the leg's position and the member's roster index.
// Three members of a leg reporting terminal custody, counted or not, end the phase.
fn audited_quorums(
    observed: &[Vec<Option<PrivateSettlementLifecycleDtoV1>>],
    counted: impl Fn(usize, usize) -> bool,
) -> Result<bool> {
    terminal_custody(observed)?;
    let quorum = usize::from(PRIVATE_SETTLEMENT_COMMITTEE_QUORUM_V1);
    Ok(observed.iter().enumerate().all(|(position, members)| {
        members
            .iter()
            .enumerate()
            .filter(|(member, lifecycle)| {
                lifecycle.is_some_and(audited_lifecycle) && counted(position, *member)
            })
            .count()
            >= quorum
    }))
}

// The selected (still pending) legs' small status projections, read from every member of each
// leg's committee while their auditors work. A member that does not answer with a row of this
// bundle and leg, such as one holding only provisional material, has no observation. A status
// row names no availability certificate.
fn audit_status(
    client: &Client,
    request: &PrivateSettlementRequest,
    payload_digests: &[Hash],
    selected: &[usize],
) -> Result<AuditObservations> {
    collect_private_settlement_legs_v1(selected.len(), |position| {
        let leg = selected[position];
        let responses = collect_private_settlement_committee_responses_v1(|member| {
            client.private_settlement_phase_certificates_from_v1(
                &request.0.endpoints[leg][member],
                payload_digests[leg],
            )
        })?;
        Ok(responses
            .into_iter()
            .map(|row| {
                row.ok()
                    .filter(|row| {
                        row.bundle_id == request.manifest().bundle_id
                            && usize::from(row.leg_ordinal) == leg
                    })
                    .map(|row| row.lifecycle)
            })
            .collect())
    })
}

// Whole-committee promotions of one leg in one call.
const WHOLE_PROMOTIONS_PER_CALL: u8 = 2;

// What one Prepare pass uploads, per pending leg in the order given and independent of its
// siblings: `None` promotes the leg to its whole committee under the promotion quorum rule,
// `Some` sends one upload to each listed roster member, rehydrating each at most once when the
// uploads are a challenge. Inputs: this pass's status read of the pending legs (`None` on a
// first start), per leg the members bound and the members conflicted in this process, and this
// call's counts so far.
//
// A member is counted by the status read when it is bound and reports a non-terminal row. A
// leg with fewer than three such members is short (every leg on a first start and in a new
// process): it is promoted to its whole committee, conflicted members included, at most
// `WHOLE_PROMOTIONS_PER_CALL` times in one call, and then waits. Any other leg sends one upload
// to each member that is neither bound nor conflicted and was not sent it in this call, only
// in the first Prepare pass of a call that resumes the round or in a pass whose status read
// finds three counted members of every pending leg at the threshold; otherwise it sends
// nothing, so a committee whose bound members are being audited receives no upload. In that
// first pass, a leg with fewer than three of its counted members at the threshold instead
// challenges each member that the status read does not count and that was not sent the upload
// in this call: a conflicted member and a bound member without a non-terminal row included,
// whatever its own row says.
fn audit_uploads(
    pending: &[usize],
    committee: impl Fn(usize) -> usize,
    status: Option<&[Vec<Option<PrivateSettlementLifecycleDtoV1>>]>,
    (bound, conflicted): (&[BTreeSet<usize>], &[BTreeSet<usize>]),
    call: &PrepareCall,
) -> Vec<(usize, Option<PrivateSettlementMemberUploadsV1>)> {
    let quorum = usize::from(PRIVATE_SETTLEMENT_COMMITTEE_QUORUM_V1);
    // Per pending leg, the members counted by the status read alone and how many of them are
    // at the audit threshold.
    let standing = pending
        .iter()
        .enumerate()
        .map(|(position, leg)| {
            let rows = status.and_then(|status| status.get(position));
            let mut counted = BTreeSet::new();
            let mut audited = 0_usize;
            for (member, row) in rows.into_iter().flatten().enumerate() {
                if let Some(lifecycle) = row.filter(|lifecycle| {
                    !terminal_lifecycle(*lifecycle) && bound[*leg].contains(&member)
                }) {
                    counted.insert(member);
                    audited += usize::from(audited_lifecycle(lifecycle));
                }
            }
            (counted, audited)
        })
        .collect::<Vec<_>>();
    // A pass of a resuming call before any other Prepare pass of the call.
    let first = status.is_some() && !call.passed;
    // That pass, or a pass that finds every pending leg ready by its status read alone.
    let single =
        first || (status.is_some() && standing.iter().all(|(_, audited)| *audited >= quorum));
    pending
        .iter()
        .zip(standing)
        .filter_map(|(leg, (counted, audited))| {
            if counted.len() < quorum {
                let whole = call.whole.get(*leg).copied().unwrap_or(u8::MAX);
                return (whole < WHOLE_PROMOTIONS_PER_CALL).then_some((*leg, None));
            }
            if !single {
                return None;
            }
            let challenge = first && audited < quorum;
            let members = (0..committee(*leg))
                .filter(|member| {
                    let selected = if challenge {
                        !counted.contains(member)
                    } else {
                        !bound[*leg].contains(member) && !conflicted[*leg].contains(member)
                    };
                    selected
                        && !call
                            .single
                            .get(*leg)
                            .is_some_and(|sent| sent.contains(member))
                })
                .collect::<Vec<_>>();
            (!members.is_empty()).then_some((
                *leg,
                Some(PrivateSettlementMemberUploadsV1 {
                    members,
                    rehydrate: challenge,
                }),
            ))
        })
        .collect()
}

/// [`run_with_evidence`] with nothing kept before or after the call, as in a new process.
#[cfg(test)]
pub(super) fn run(
    client: &Client,
    request: &PrivateSettlementRequest,
    phase: usize,
    journal: &WorkflowJournalV1,
    read_only: bool,
) -> std::result::Result<Option<Vec<u8>>, PrivateSettlementError> {
    run_kept(
        client,
        request,
        phase,
        journal,
        read_only,
        &PrivateSettlementLegEvidence::default(),
    )
}

/// [`run_with_evidence`] over `evidence`, which one process keeps across its passes.
#[cfg(test)]
pub(super) fn run_kept(
    client: &Client,
    request: &PrivateSettlementRequest,
    phase: usize,
    journal: &WorkflowJournalV1,
    read_only: bool,
    evidence: &PrivateSettlementLegEvidence,
) -> std::result::Result<Option<Vec<u8>>, PrivateSettlementError> {
    let pass = if read_only {
        PhasePass::Probe
    } else {
        PhasePass::Active
    };
    run_with_evidence(client, request, phase, journal, pass, evidence).result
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
    // These exact content addresses were checked at request construction.
    let payload_digests = request
        .0
        .materials
        .iter()
        .map(|material| material.availability_body.payload_digest)
        .collect::<Vec<_>>();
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
            let continuing = continues_waiting_round(journal, PREPARE);
            let mut certificates = if continuing {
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
                // An independent auditor may approve after promotion, and no Prepare vote is
                // asked for until three counted members of every pending leg's committee report
                // the audit threshold. A member is counted in a pass when its last definitive
                // answer to this journal's promotion in this process (kept in `evidence` for
                // this Prepare round) bound it, and in this pass it acknowledged the promotion
                // or reports a non-terminal status row. A status row alone never counts: it
                // names no availability certificate. A sidecar never replaces a promoted record
                // and answers a promotion under another certificate with 409
                // `private_settlement_conflict`, writing nothing; such a member is conflicted
                // for this round in this process and never counted.
                let (mut bound, conflicted) = evidence.promoted(round, statement, legs)?;
                // A continuation of a waiting round first reads the pending legs' status from
                // every member. A first start reads none.
                let status = if continuing {
                    Some(
                        audit_status(client, request, &payload_digests, &pending)
                            .map_err(PrivateSettlementError::from_protocol)?,
                    )
                } else {
                    None
                };
                // Three members of one pending committee reporting terminal custody end the
                // call before any upload, whatever every other leg answers.
                if let Some(status) = &status {
                    terminal_custody(status).map_err(PrivateSettlementError::from_protocol)?;
                }
                // Each pending leg is selected on its own (`audit_uploads`), and the uploads are
                // counted in this call before any is sent. A whole-committee promotion uses this
                // exact all-leg certificate snapshot, already durable in the preceding round:
                // promotion never recollects availability or changes signer subsets.
                let selection = evidence.select_uploads(round, statement, legs, |call| {
                    audit_uploads(
                        &pending,
                        |leg| request.0.endpoints[leg].len(),
                        status.as_deref(),
                        (&bound, &conflicted),
                        call,
                    )
                })?;
                // This pass's lifecycle of each member: its acknowledgement below, else its
                // status row.
                let mut observed = status.unwrap_or_else(|| {
                    pending
                        .iter()
                        .map(|leg| vec![None; request.0.endpoints[*leg].len()])
                        .collect()
                });
                let promotion = if selection.is_empty() {
                    Ok(())
                } else {
                    let (answers, result) = client
                        .promote_leg_members_v1(
                            AvailabilityMaterials::Prepared(request),
                            &availability,
                            &request.0.endpoints,
                            &selection,
                        )
                        .into_parts();
                    // Every definitive answer of every leg whose requests ran is applied before
                    // anything else, whether or not that leg or a sibling then failed.
                    for ((leg, _), answers) in selection.iter().zip(answers) {
                        let position = pending
                            .iter()
                            .position(|pending| pending == leg)
                            .ok_or(PrivateSettlementError::Binding)?;
                        for (member, acknowledgement) in answers.acknowledged {
                            evidence.bind(round, statement, (*leg, legs), member, false)?;
                            bound[*leg].insert(member);
                            *observed[position]
                                .get_mut(member)
                                .ok_or(PrivateSettlementError::Binding)? =
                                Some(acknowledgement.lifecycle);
                        }
                        // A conflicted member is never counted, whatever its status row says.
                        for member in answers.conflicted {
                            evidence.bind(round, statement, (*leg, legs), member, true)?;
                            bound[*leg].remove(&member);
                        }
                    }
                    result
                };
                // Terminal custody in this pass's acknowledgements and status rows takes
                // precedence over a promotion error; then a promotion that fell short ends the
                // call with its own selected error.
                terminal_custody(&observed).map_err(PrivateSettlementError::from_protocol)?;
                promotion.map_err(PrivateSettlementError::from_protocol)?;
                // Until three counted members of every pending leg report the threshold the
                // round waits; every kept leg and every bound member stay kept.
                let ready = audited_quorums(&observed, |position, member| {
                    bound[pending[position]].contains(&member)
                })
                .map_err(PrivateSettlementError::from_protocol)?;
                if !ready {
                    return Ok(None);
                }
            }
            // Every promotion above has joined. Each pending committee now stages and votes on
            // its own leg; the legs overlap within the bounded leg fan-out and all join before
            // the first failed leg in order decides the phase.
            let certified = collect_private_settlement_legs_v1(pending.len(), |selected| {
                let leg = pending[selected];
                let certificate = match client.recover_or_certify_private_settlement_prepare_v1(
                    &request.0.endpoints[leg],
                    &manifest,
                    payload_digests[leg],
                    &request.0.materials[leg].committee_authority,
                ) {
                    Ok(certificate) => certificate,
                    Err(error) => {
                        // A bound member may have lost its record and been promoted under
                        // another certificate since; the next pass promotes this leg again.
                        evidence.unbind(round, statement, (leg, legs))?;
                        return Err(error);
                    }
                };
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
        let barrier = request.barrier_with(manifest, transcript(journal, PREPARE)?)?;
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

    // A member is bound or conflicted, never both: its last answer in this process decides.
    // A failed vote collection forgets both sets of its leg only, another round or statement
    // forgets the entry, and a round without a persisted identity keeps nothing.
    #[test]
    fn promotion_memory_follows_the_last_answer_and_is_forgotten_with_the_round() {
        let (round, statement) = (Some(([7; 32], 1)), Hash::new(b"kept statement"));
        let evidence = PrivateSettlementLegEvidence::default();
        let sets = |sets: &[&[usize]]| {
            sets.iter()
                .map(|set| set.iter().copied().collect::<BTreeSet<_>>())
                .collect::<Vec<_>>()
        };
        for member in 0..3 {
            evidence
                .bind(round, statement, (0, 2), member, false)
                .unwrap();
        }
        evidence.bind(round, statement, (0, 2), 3, true).unwrap();
        evidence.bind(round, statement, (1, 2), 0, true).unwrap();
        assert_eq!(
            evidence.promoted(round, statement, 2).unwrap(),
            (sets(&[&[0, 1, 2], &[]]), sets(&[&[3], &[0]]))
        );
        // A bound member that later answers with the conflict is no longer bound, and a
        // conflicted member that acknowledges is bound again.
        evidence.bind(round, statement, (0, 2), 2, true).unwrap();
        evidence.bind(round, statement, (1, 2), 0, false).unwrap();
        assert_eq!(
            evidence.promoted(round, statement, 2).unwrap(),
            (sets(&[&[0, 1], &[0]]), sets(&[&[2, 3], &[]]))
        );
        evidence.unbind(round, statement, (0, 2)).unwrap();
        assert_eq!(
            evidence.promoted(round, statement, 2).unwrap(),
            (sets(&[&[], &[0]]), sets(&[&[], &[]]))
        );
        evidence.bind(round, statement, (0, 2), 3, true).unwrap();
        let empty = (sets(&[&[], &[]]), sets(&[&[], &[]]));
        assert_eq!(
            evidence.promoted(Some(([7; 32], 2)), statement, 2).unwrap(),
            empty
        );
        assert_eq!(evidence.promoted(round, statement, 2).unwrap(), empty);
        evidence.bind(None, statement, (0, 2), 3, true).unwrap();
        assert_eq!(evidence.promoted(None, statement, 2).unwrap(), empty);
    }

    // A call's upload counts are recorded before anything is sent, kept across the call's
    // passes, started afresh by every call and by every new binding, and never kept for a
    // round without a persisted identity. Bound and conflicted members outlive the call.
    #[test]
    fn per_call_upload_counts_start_afresh_with_each_call_and_each_round() {
        let (round, statement) = (Some(([7; 32], 1)), Hash::new(b"kept statement"));
        let evidence = PrivateSettlementLegEvidence::default();
        let whole_and_single = vec![
            (0, None),
            (
                1,
                Some(PrivateSettlementMemberUploadsV1 {
                    members: vec![2, 3],
                    rehydrate: false,
                }),
            ),
        ];
        let mut seen = Vec::new();
        for _ in 0..2 {
            let selected = evidence
                .select_uploads(round, statement, 2, |call| {
                    seen.push(call.clone());
                    whole_and_single.clone()
                })
                .unwrap();
            assert_eq!(selected, whole_and_single);
        }
        let mut expected = PrepareCall::new(2);
        assert_eq!(seen[0], expected);
        expected.whole[0] = 1;
        expected.single[1] = [2, 3].into();
        expected.passed = true;
        assert_eq!(seen[1], expected);
        evidence.bind(round, statement, (0, 2), 1, false).unwrap();
        // A new call keeps the members bound and starts its counts afresh.
        evidence.begin_call().unwrap();
        let mut fresh = None;
        evidence
            .select_uploads(round, statement, 2, |call| {
                fresh = Some(call.clone());
                Vec::new()
            })
            .unwrap();
        assert_eq!(fresh, Some(PrepareCall::new(2)));
        assert_eq!(
            evidence.promoted(round, statement, 2).unwrap().0[0],
            BTreeSet::from([1])
        );
        // Another round starts afresh, and a round without an identity keeps nothing.
        let restarted = Some(([7; 32], 2));
        for round in [restarted, None, None] {
            evidence
                .select_uploads(round, statement, 2, |call| {
                    assert_eq!(*call, PrepareCall::new(2));
                    whole_and_single.clone()
                })
                .unwrap();
            if round.is_some() {
                evidence.begin_call().unwrap();
            }
        }
    }
}

#[cfg(test)]
mod audit_readiness_tests {
    use super::{
        BTreeSet, PrepareCall, PrivateSettlementLifecycleDtoV1::*,
        PrivateSettlementMemberUploadsV1, audit_uploads, audited_quorums, terminal_custody,
    };

    // One upload to each of `members`, rehydrated once each when `rehydrate` (a challenge).
    fn single(members: &[usize], rehydrate: bool) -> Option<PrivateSettlementMemberUploadsV1> {
        Some(PrivateSettlementMemberUploadsV1 {
            members: members.to_vec(),
            rehydrate,
        })
    }

    #[test]
    fn waits_for_each_independent_threshold_before_requesting_prepare() {
        let all = |_: usize, _: usize| true;
        let mut reports = vec![
            vec![Some(Audited), Some(Prepared), Some(CommitCertified), None],
            vec![
                Some(Collecting),
                Some(Audited),
                Some(Audited),
                Some(Collecting),
            ],
        ];
        assert!(!audited_quorums(&reports, all).unwrap());
        reports[1][0] = Some(Audited);
        assert!(audited_quorums(&reports, all).unwrap());
        assert!(
            audited_quorums(
                &[vec![Some(Expired), Some(Aborted), Some(Expired), None]],
                all
            )
            .is_err()
        );
    }

    // Only counted members reach the threshold: two bound members at `Audited` and an unbound
    // one reporting `Audited` are not ready. Terminal custody is refused whoever reports it.
    #[test]
    fn counts_only_the_admitted_members_toward_each_threshold() {
        let reports = [vec![
            Some(Audited),
            Some(Audited),
            Some(Collecting),
            Some(Audited),
        ]];
        let bound = |_: usize, member: usize| member < 3;
        assert!(!audited_quorums(&reports, bound).unwrap());
        assert!(audited_quorums(&reports, |_, _| true).unwrap());
        assert!(
            audited_quorums(
                &[vec![Some(Expired), Some(Expired), Some(Aborted), None]],
                |_, member| member == 3
            )
            .is_err()
        );
    }

    // A first start reads no status: every pending leg is short and goes to its whole
    // committee, at most twice per leg in one call, after which the leg waits. A short leg
    // never makes a sibling with three counted members promote its whole committee.
    #[test]
    fn a_short_leg_alone_is_promoted_to_its_whole_committee_at_most_twice_per_call() {
        let pending = [0, 1];
        let four = |_: usize| 4;
        let none = vec![BTreeSet::new(); 2];
        let all = vec![(0..4).collect::<BTreeSet<_>>(); 2];
        let mut call = PrepareCall::new(2);
        assert_eq!(
            audit_uploads(&pending, four, None, (&none, &none), &call),
            vec![(0, None), (1, None)]
        );
        call.whole = vec![1, 2];
        assert_eq!(
            audit_uploads(&pending, four, None, (&all, &none), &call),
            vec![(0, None)]
        );
        call.whole = vec![2, 2];
        assert!(audit_uploads(&pending, four, None, (&all, &none), &call).is_empty());
        // Leg 1 has two answers, leg 0 four bound members at `Collecting`: only leg 1 is short.
        call = PrepareCall::new(2);
        call.passed = true;
        let status = vec![
            vec![Some(Collecting); 4],
            vec![Some(Audited), Some(Audited), None, None],
        ];
        assert_eq!(
            audit_uploads(&pending, four, Some(&status), (&all, &none), &call),
            vec![(1, None)]
        );
        // Rows of unbound members, and terminal rows of bound ones, are not counted: leg 0
        // has two counted members here and is short too.
        let bound = vec![[0, 1, 2].into(), (0..4).collect()];
        let status = vec![
            vec![Some(Audited), Some(Audited), Some(Aborted), Some(Audited)],
            vec![Some(Collecting); 4],
        ];
        assert_eq!(
            audit_uploads(&pending, four, Some(&status), (&bound, &none), &call),
            vec![(0, None)]
        );
    }

    // A leg with three counted members sends one upload per call to each member that is
    // neither bound nor conflicted: in the first pass of a resuming call, or in a pass whose
    // status read finds every pending leg ready. Otherwise nothing is uploaded. In the first
    // pass, a leg below the threshold challenges instead (see the next test); a leg at it never
    // does, and its conflicted member is not sent the upload.
    #[test]
    fn a_counted_leg_sends_each_unbound_unconflicted_member_one_upload_per_call() {
        let pending = [0, 1];
        let four = |_: usize| 4;
        let bound = vec![[0, 1, 2].into(), [0, 1, 2].into()];
        let conflicted = vec![BTreeSet::new(), [3].into()];
        let collecting = vec![
            vec![Some(Audited), Some(Audited), Some(Collecting), None],
            vec![Some(Audited); 4],
        ];
        let first = PrepareCall::new(2);
        assert_eq!(
            audit_uploads(
                &pending,
                four,
                Some(&collecting),
                (&bound, &conflicted),
                &first
            ),
            vec![(0, single(&[3], true))]
        );
        let ready = vec![vec![Some(Audited); 4], vec![Some(Audited); 4]];
        assert_eq!(
            audit_uploads(&pending, four, Some(&ready), (&bound, &conflicted), &first),
            vec![(0, single(&[3], false))],
            "a first pass at the threshold sends the unrehydrated upload and no challenge"
        );
        let mut later = first.clone();
        later.passed = true;
        assert!(
            audit_uploads(
                &pending,
                four,
                Some(&collecting),
                (&bound, &conflicted),
                &later
            )
            .is_empty(),
            "a waiting pass of the same call uploads nothing"
        );
        assert_eq!(
            audit_uploads(&pending, four, Some(&ready), (&bound, &conflicted), &later),
            vec![(0, single(&[3], false))]
        );
        later.single[0] = [3].into();
        assert!(
            audit_uploads(&pending, four, Some(&ready), (&bound, &conflicted), &later).is_empty(),
            "a member sent the single upload in this call is not sent it again"
        );
        // Every member bound: nothing to send.
        let all = vec![(0..4).collect::<BTreeSet<_>>(); 2];
        let none = vec![BTreeSet::new(); 2];
        assert!(audit_uploads(&pending, four, Some(&ready), (&all, &none), &first).is_empty());
    }

    // In the first pass of a resuming call, a leg with three counted members but fewer than three
    // of them at the threshold challenges each member that its status read does not count: a
    // conflicted member whatever its row says, a bound member without a row and a bound member
    // with a terminal row. A challenge may be rehydrated and is charged to the call before
    // dispatch, so neither a later pass of the call nor a member already sent the upload in it
    // is challenged. A first start and a leg at the threshold challenge nobody, and a short leg
    // is still promoted to its whole committee.
    #[test]
    fn a_resuming_call_s_first_pass_challenges_each_uncounted_member_of_a_leg_below_the_threshold()
    {
        let pending = [0, 1];
        let four = |_: usize| 4;
        let every = (0..4).collect::<BTreeSet<_>>();
        // Leg 0: member 3 is conflicted and reports `Audited`. Leg 1: every member is bound and
        // member 3 reports no row.
        let bound = vec![[0, 1, 2].into(), every.clone()];
        let conflicted = vec![[3].into(), BTreeSet::new()];
        let status = vec![
            vec![
                Some(Audited),
                Some(Audited),
                Some(Collecting),
                Some(Audited),
            ],
            vec![Some(Audited), Some(Collecting), Some(Audited), None],
        ];
        let first = PrepareCall::new(2);
        let challenged =
            audit_uploads(&pending, four, Some(&status), (&bound, &conflicted), &first);
        assert_eq!(
            challenged,
            vec![(0, single(&[3], true)), (1, single(&[3], true))]
        );
        // A bound member with a terminal row is not counted either.
        let terminal = vec![
            vec![
                Some(Audited),
                Some(Audited),
                Some(Collecting),
                Some(Aborted),
            ],
            vec![Some(Audited); 4],
        ];
        let all = vec![every.clone(); 2];
        let none = vec![BTreeSet::new(); 2];
        assert_eq!(
            audit_uploads(&pending, four, Some(&terminal), (&all, &none), &first),
            vec![(0, single(&[3], true))]
        );
        // The challenge is one charge recorded before dispatch: a later pass of the same call
        // challenges nobody, and a member already sent the upload in it is not challenged.
        let mut charged = first.clone();
        charged.record(&challenged);
        assert!(charged.passed);
        assert_eq!(charged.single, vec![BTreeSet::from([3]); 2]);
        assert!(
            audit_uploads(
                &pending,
                four,
                Some(&status),
                (&bound, &conflicted),
                &charged
            )
            .is_empty(),
            "no challenge in a later pass of the call"
        );
        let mut resent = first.clone();
        resent.single[0] = [3].into();
        assert_eq!(
            audit_uploads(
                &pending,
                four,
                Some(&status),
                (&bound, &conflicted),
                &resent
            ),
            vec![(1, single(&[3], true))]
        );
        // A first start reads no status: every leg is short and goes to its whole committee.
        assert_eq!(
            audit_uploads(&pending, four, None, (&bound, &conflicted), &first),
            vec![(0, None), (1, None)]
        );
        // Three counted members at the threshold: no challenge, so neither the conflicted member
        // of leg 0 nor the bound member of leg 1 without a row is sent anything.
        let ready = vec![
            vec![Some(Audited); 4],
            vec![Some(Audited), Some(Audited), Some(Audited), None],
        ];
        assert!(
            audit_uploads(&pending, four, Some(&ready), (&bound, &conflicted), &first).is_empty()
        );
        // A short leg is still promoted to its whole committee beside a challenged sibling.
        let short = vec![
            vec![Some(Audited), Some(Audited), None, Some(Audited)],
            status[1].clone(),
        ];
        assert_eq!(
            audit_uploads(&pending, four, Some(&short), (&bound, &conflicted), &first),
            vec![(0, None), (1, single(&[3], true))]
        );
    }

    // Terminal custody is judged per leg, whatever a sibling answers.
    #[test]
    fn three_terminal_members_of_one_leg_end_the_pass_beside_a_short_sibling() {
        assert!(
            terminal_custody(&[
                vec![Some(Aborted), Some(Expired), Some(Aborted), None],
                vec![Some(Audited), None, None, None],
            ])
            .is_err()
        );
        assert!(
            terminal_custody(&[
                vec![Some(Aborted), Some(Expired), None, None],
                vec![Some(Aborted), None, None, None],
            ])
            .is_ok()
        );
    }
}
