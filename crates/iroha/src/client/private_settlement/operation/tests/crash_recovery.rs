//! Coordinator crashes inside Prepare, resumed against stateful simulated sidecar committees.
//!
//! Each simulated member keeps one record per leg and applies the acceptance rules of the
//! node's sidecar store and Torii routes that these restarts depend on: a provisional-only
//! record is invisible to the sponsor's phase-certificate read (404), promotion requires the
//! member's own provisional material, a Prepare QC handoff requires the member's own staged
//! vote, and a Commit vote requires the member's own durable equivalent Prepare QC. Past a
//! configured Prepare deadline a Prepare QC handoff is admitted only as the registered barrier's
//! certificate. A member marked as lagging has not yet applied the Register and refuses Commit
//! votes with the uniform phase rejection. Members can audit after promotion: until then a
//! promoted record reports `Collecting` and its member refuses Prepare votes with the uniform
//! phase rejection. A faulted request fails with an error that panics
//! where the leg worker drops it. Votes and QCs are real BLS signatures; proofs, World
//! execution and the store's persistence are not. A scripted workflow clock can replace the
//! system clock, so that a Commit wait's schedule is exact whatever the host's load.

use super::*;
use crate::workflow::file_test::FILE_TESTS;
use iroha_torii_shared::private_settlement_api::PrivateSettlementLegUploadDispositionV1;
use std::sync::{OnceLock, atomic::AtomicU64};

/// One member's local record of one leg.
#[derive(Clone, Debug, Default)]
struct Record {
    provisional: bool,
    // The final manifest of the promoted record.
    manifest: Option<AtomicPrivateSettlementV1>,
    prepared: bool,
    prepare: Option<PrivateSettlementPhaseCertificateV1>,
    commit: Option<PrivateSettlementPhaseCertificateV1>,
}

/// Four simulated committee members answering both legs' committee endpoints.
pub(super) struct Sidecars {
    request: PrivateSettlementRequest,
    hosts: Vec<String>,
    records: Mutex<BTreeMap<(usize, usize), Record>>,
    // Requests that never reach a member: the coordinator stopped before sending them.
    cut: Mutex<BTreeSet<(&'static str, usize)>>,
    // As `cut`, for one leg only: (stage, leg, member).
    leg_cut: Mutex<BTreeSet<(&'static str, usize, usize)>>,
    // Members whose Torii refuses every sponsor request, and how.
    refusing: Mutex<BTreeMap<usize, Refusing>>,
    // As `refusing`, for one route of one leg only: (stage, leg, member) -> how.
    leg_refusing: Mutex<BTreeMap<(&'static str, usize, usize), Refusing>>,
    // Routes whose window has passed for one leg: every member rejects (stage, leg).
    closed: Mutex<BTreeSet<(&'static str, usize)>>,
    // Members retaining different material under this leg's identity.
    conflicting: Mutex<BTreeSet<usize>>,
    // Members whose phase-certificate read of one leg reports what they store only once:
    // every later read omits that phase's QC (and, for Prepare, the Commit QC that would
    // need it). (leg, member) -> (phase, reads so far).
    fickle: Mutex<BTreeMap<(usize, usize), (PrivateSettlementPhaseV1, usize)>>,
    // Every request a member was sent, delivered or not: (stage, leg, member).
    requests: Mutex<Vec<(&'static str, usize, usize)>>,
    // Signed retention has passed: every member refuses the sponsor as unavailable.
    retired: AtomicBool,
    // Past this height a Prepare QC handoff is admitted only as the registered barrier's
    // certificate for the leg (the Torii route's Commit-window repair). `None`: no deadline.
    prepare_deadline: Mutex<Option<u64>>,
    // The barrier of the Register that the simulated chain applied.
    registered: Mutex<Option<PrivateSettlementPrepareBarrierV1>>,
    // Members whose State has not yet applied that Register: each refuses this many more
    // Commit votes of its leg with the uniform phase rejection. (leg, member) -> refusals.
    lagging: Mutex<BTreeMap<(usize, usize), usize>>,
    // (leg, member): once four Commit votes of the leg were requested (one full vote pass),
    // another authorized coordinator's partial handoff leaves the leg's genuine Commit QC,
    // signed by members 0, 1 and 2 over the registered barrier, with this member only.
    late_commit: Mutex<Option<(usize, usize)>>,
    // (stage, leg, member): that member's next such request fails with [`PanicsWhenDropped`].
    leg_fault: Mutex<Option<(&'static str, usize, usize)>>,
    // Independent audit of promoted records. `None`: every member audits at promotion. Some
    // clock and time: a promoted record reports `Collecting` until that clock reads the time,
    // and its member refuses a Prepare vote before then with the uniform phase rejection, as a
    // committee member refuses one below the audit threshold.
    audited_at: Mutex<Option<(Arc<dyn WorkflowClock>, u64)>>,
    // (leg, member) whose promoted record's custody ended (the member applied an abort): its
    // status row and its promotion acknowledgement report `Aborted` while it holds no phase
    // certificate.
    terminal: Mutex<BTreeSet<(usize, usize)>>,
    // (leg, member) -> the state of that member's own auditor, where it differs from the shared
    // one (`audited_at`): its promoted record reports it, and the member admits a Prepare vote
    // only at the threshold.
    audits: Mutex<BTreeMap<(usize, usize), PrivateSettlementLifecycleDtoV1>>,
    // (clock, time, members): once the clock reads the time, each listed (leg, member) loses
    // every record of the leg, provisional material included, as a member whose store was lost.
    lose_at: Mutex<Option<(Arc<dyn WorkflowClock>, u64, Vec<(usize, usize)>)>>,
    // (leg, member) whose reads of the leg (status and phase certificates) fail as unreachable
    // until the member is next sent a promotion of the leg; its record stays intact.
    unread_until_promoted: Mutex<BTreeSet<(usize, usize)>>,
    // The name of each thread that dropped such a failure.
    fault_drops: Arc<Mutex<Vec<Option<String>>>>,
}

/// A failed request whose error panics where it is dropped, unless that thread is already
/// unwinding. A leg's own worker drops a member's failed Commit vote while it counts the votes,
/// so this makes that leg worker panic outside every committee request worker. Each drop
/// records the dropping thread's name.
#[derive(Debug)]
struct PanicsWhenDropped(Arc<Mutex<Vec<Option<String>>>>);

impl std::fmt::Display for PanicsWhenDropped {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("simulated request failure that panics when dropped")
    }
}

impl std::error::Error for PanicsWhenDropped {}

impl Drop for PanicsWhenDropped {
    fn drop(&mut self) {
        self.0
            .lock()
            .unwrap()
            .push(std::thread::current().name().map(str::to_owned));
        if !std::thread::panicking() {
            panic!("simulated leg worker panic");
        }
    }
}

fn refusal(status: StatusCode, code: &str) -> eyre::Result<Response<Vec<u8>>> {
    json(
        status,
        &iroha_torii_shared::ErrorEnvelope::new(code, "simulated sidecar refusal"),
    )
}

/// How a member that refuses every sponsor request answers, as Torii's public layer does.
#[derive(Clone, Copy, Debug)]
enum Refusing {
    /// 429 `private_settlement_account_busy`: typed admission without a delay.
    AccountBusy,
    /// 503 `private_settlement_overloaded` with `Retry-After: 1`, as for a verifier resource
    /// limit: typed admission that the SDK retries twice before it surfaces.
    Overloaded,
    /// 503 `private_settlement_service_unavailable` with `Retry-After: 1`, as for a verifier
    /// fault: not admission, so the SDK treats the member as unavailable.
    ServiceUnavailable,
}

impl Refusing {
    fn answer(self) -> eyre::Result<Response<Vec<u8>>> {
        let (status, code) = match self {
            Self::AccountBusy => (
                StatusCode::TOO_MANY_REQUESTS,
                "private_settlement_account_busy",
            ),
            Self::Overloaded => (
                StatusCode::SERVICE_UNAVAILABLE,
                "private_settlement_overloaded",
            ),
            Self::ServiceUnavailable => (
                StatusCode::SERVICE_UNAVAILABLE,
                "private_settlement_service_unavailable",
            ),
        };
        let mut response = refusal(status, code)?;
        if status == StatusCode::SERVICE_UNAVAILABLE {
            response
                .headers_mut()
                .insert("retry-after", http::HeaderValue::from_static("1"));
        }
        Ok(response)
    }
}

fn unavailable() -> eyre::Result<Response<Vec<u8>>> {
    refusal(StatusCode::NOT_FOUND, "private_settlement_unavailable")
}

fn rejected() -> eyre::Result<Response<Vec<u8>>> {
    refusal(StatusCode::BAD_REQUEST, "private_settlement_phase_rejected")
}

impl Sidecars {
    fn new(request: &PrivateSettlementRequest) -> Arc<Self> {
        let hosts = request.0.endpoints[0]
            .iter()
            .map(|endpoint| endpoint.host_str().unwrap().to_owned())
            .collect::<Vec<_>>();
        assert!(
            request.0.endpoints.iter().all(|committee| committee
                .iter()
                .map(|endpoint| endpoint.host_str().unwrap())
                .eq(hosts.iter().map(String::as_str))),
            "both fixture legs address the same four members"
        );
        Arc::new(Self {
            request: request.clone(),
            hosts,
            records: Mutex::new(BTreeMap::new()),
            cut: Mutex::new(BTreeSet::new()),
            leg_cut: Mutex::new(BTreeSet::new()),
            refusing: Mutex::new(BTreeMap::new()),
            leg_refusing: Mutex::new(BTreeMap::new()),
            closed: Mutex::new(BTreeSet::new()),
            conflicting: Mutex::new(BTreeSet::new()),
            fickle: Mutex::new(BTreeMap::new()),
            requests: Mutex::new(Vec::new()),
            retired: AtomicBool::new(false),
            prepare_deadline: Mutex::new(None),
            registered: Mutex::new(None),
            lagging: Mutex::new(BTreeMap::new()),
            late_commit: Mutex::new(None),
            leg_fault: Mutex::new(None),
            audited_at: Mutex::new(None),
            terminal: Mutex::new(BTreeSet::new()),
            audits: Mutex::new(BTreeMap::new()),
            lose_at: Mutex::new(None),
            unread_until_promoted: Mutex::new(BTreeSet::new()),
            fault_drops: Arc::new(Mutex::new(Vec::new())),
        })
    }

    /// Every member's auditor approves its promoted records once `clock` reads `at`.
    fn audit_at(&self, clock: Arc<dyn WorkflowClock>, at: u64) {
        *self.audited_at.lock().unwrap() = Some((clock, at));
    }

    /// Whether the auditors have approved the promoted records.
    fn audited(&self) -> bool {
        self.audited_at
            .lock()
            .unwrap()
            .as_ref()
            .is_none_or(|(clock, at)| clock.now_unix_ms() >= *at)
    }

    /// The lifecycle of a promoted record that holds no phase certificate.
    fn audit_lifecycle(&self) -> PrivateSettlementLifecycleDtoV1 {
        if self.audited() {
            PrivateSettlementLifecycleDtoV1::Audited
        } else {
            PrivateSettlementLifecycleDtoV1::Collecting
        }
    }

    /// The lifecycle that `member` reports for its promoted record of `leg` while the record
    /// holds no phase certificate: `Aborted` once its custody ended, else its own auditor's state
    /// where one is set, else the shared auditor's.
    fn lifecycle_of(&self, leg: usize, member: usize) -> PrivateSettlementLifecycleDtoV1 {
        if self.terminal.lock().unwrap().contains(&(leg, member)) {
            return PrivateSettlementLifecycleDtoV1::Aborted;
        }
        self.audits
            .lock()
            .unwrap()
            .get(&(leg, member))
            .copied()
            .unwrap_or_else(|| self.audit_lifecycle())
    }

    /// Whether `member`'s auditor approved its record of `leg`: only then does it vote Prepare.
    fn member_audited(&self, leg: usize, member: usize) -> bool {
        matches!(
            self.lifecycle_of(leg, member),
            PrivateSettlementLifecycleDtoV1::Audited
                | PrivateSettlementLifecycleDtoV1::Prepared
                | PrivateSettlementLifecycleDtoV1::CommitCertified
                | PrivateSettlementLifecycleDtoV1::Finalized
        )
    }

    /// Set the own auditor state of each listed (leg, member).
    fn audit_members(
        &self,
        lifecycle: PrivateSettlementLifecycleDtoV1,
        members: impl IntoIterator<Item = (usize, usize)>,
    ) {
        self.audits
            .lock()
            .unwrap()
            .extend(members.into_iter().map(|member| (member, lifecycle)));
    }

    /// Requests of `stage` sent to `member` of `leg` from request number `first` on.
    fn sent_from(&self, first: usize, stage: &str, leg: usize, member: usize) -> usize {
        self.leg_stages_from(first, leg)
            .into_iter()
            .filter(|sent| *sent == (stage, member))
            .count()
    }

    pub(super) fn register(&self, barrier: PrivateSettlementPrepareBarrierV1) {
        *self.registered.lock().unwrap() = Some(barrier);
    }

    pub(super) fn serves(&self, url: &Url) -> bool {
        url.host_str()
            .is_some_and(|host| self.hosts.iter().any(|known| known == host))
    }

    fn cut(&self, stage: &'static str, members: std::ops::Range<usize>) {
        self.cut
            .lock()
            .unwrap()
            .extend(members.map(|member| (stage, member)));
    }

    fn cut_leg(&self, stage: &'static str, leg: usize, members: std::ops::Range<usize>) {
        self.leg_cut
            .lock()
            .unwrap()
            .extend(members.map(|member| (stage, leg, member)));
    }

    fn restore(&self) {
        self.cut.lock().unwrap().clear();
        self.leg_cut.lock().unwrap().clear();
    }

    fn uncut(&self, stage: &'static str, member: usize) {
        self.cut.lock().unwrap().remove(&(stage, member));
    }

    /// `members` of `leg` refuse their next `refusals` Commit votes as a member whose State
    /// has not yet applied the Register does: with the uniform phase rejection.
    fn lag(&self, leg: usize, members: std::ops::Range<usize>, refusals: usize) {
        self.lagging
            .lock()
            .unwrap()
            .extend(members.map(|member| ((leg, member), refusals)));
    }

    /// Commit votes requested from `member` of `leg` from request number `first` on.
    fn commit_votes_from(&self, first: usize, leg: usize, member: usize) -> usize {
        self.leg_stages_from(first, leg)
            .into_iter()
            .filter(|sent| *sent == ("commit-vote", member))
            .count()
    }

    /// Requests sent to members of `leg`'s committee from request number `first` on.
    fn leg_stages_from(&self, first: usize, leg: usize) -> Vec<(&'static str, usize)> {
        self.requests.lock().unwrap()[first..]
            .iter()
            .filter(|(_, sent, _)| *sent == leg)
            .map(|(stage, _, member)| (*stage, *member))
            .collect()
    }

    fn records(&self) -> BTreeMap<(usize, usize), Record> {
        self.records.lock().unwrap().clone()
    }

    fn seed(&self, leg: usize, member: usize, record: Record) {
        self.records.lock().unwrap().insert((leg, member), record);
    }

    fn stages_from(&self, first: usize) -> Vec<&'static str> {
        self.requests.lock().unwrap()[first..]
            .iter()
            .map(|(stage, _, _)| *stage)
            .collect()
    }

    fn request_count(&self) -> usize {
        self.requests.lock().unwrap().len()
    }

    fn leg_of(&self, payload_digest: Hash) -> eyre::Result<usize> {
        self.request
            .0
            .materials
            .iter()
            .position(|material| material.payload_digest().ok() == Some(payload_digest))
            .ok_or_else(|| eyre!("simulated sidecar has no leg {payload_digest}"))
    }

    fn authority(
        &self,
        leg: usize,
    ) -> (
        PrivateSettlementCommitteeAuthorityV1,
        Vec<iroha_crypto::KeyPair>,
    ) {
        let material = &self.request.0.materials[leg];
        fixtures::finalization_authority_v1(
            material.statement.route,
            material.statement.leg_ordinal,
        )
    }

    fn vote(
        &self,
        leg: usize,
        member: usize,
        body: &PrivateSettlementPhaseBodyV1,
        payload_digest: Hash,
    ) -> eyre::Result<Response<Vec<u8>>> {
        let (authority, keys) = self.authority(leg);
        let vote = crate::client::private_settlement::tests::phase_votes_v1(
            &authority,
            &keys,
            body,
            &[member],
        )
        .remove(0);
        json(
            StatusCode::OK,
            &PrivateSettlementPhaseVoteResponseV1 {
                bundle_id: body.bundle_id,
                payload_digest,
                leg_ordinal: body.leg_ordinal,
                vote,
            },
        )
    }

    /// Answer one committee request at the chain's current `height`.
    pub(super) fn respond(
        &self,
        http: &TransportRequest,
        height: u64,
    ) -> eyre::Result<Response<Vec<u8>>> {
        let member = self
            .hosts
            .iter()
            .position(|host| Some(host.as_str()) == http.url.host_str())
            .expect("served host");
        let path = http.url.path().to_owned();
        let (stage, leg) = if path.ends_with("/availability-shares") {
            let upload: PrivateSettlementAvailabilityShareRequestV1 =
                norito::json::from_slice(&http.body)?;
            (
                "availability",
                usize::from(upload.material.statement.leg_ordinal),
            )
        } else if path.ends_with("/legs") {
            let upload: PrivateSettlementLegUploadRequestV1 = norito::json::from_slice(&http.body)?;
            (
                "promotion",
                usize::from(upload.payload.statement.leg_ordinal),
            )
        } else if path.ends_with("/phase-certificates") {
            let leg = self
                .request
                .0
                .materials
                .iter()
                .position(|material| {
                    material
                        .payload_digest()
                        .is_ok_and(|digest| path.contains(&digest.to_string()))
                })
                .ok_or_else(|| eyre!("recovery path names no original leg"))?;
            ("recover", leg)
        } else if path.ends_with("/prepare-votes") {
            let vote: PrivateSettlementPrepareVoteRequestV1 = norito::json::from_slice(&http.body)?;
            ("prepare-vote", self.leg_of(vote.payload_digest)?)
        } else if path.ends_with("/commit-votes") {
            let vote: PrivateSettlementCommitVoteRequestV1 = norito::json::from_slice(&http.body)?;
            ("commit-vote", self.leg_of(vote.payload_digest)?)
        } else if path.ends_with("/phases/certificates") {
            let handoff: PrivateSettlementPhaseCertificateRequestV1 =
                norito::json::from_slice(&http.body)?;
            let stage = match handoff.certificate.body.phase {
                PrivateSettlementPhaseV1::Prepare => "prepare-handoff",
                PrivateSettlementPhaseV1::Commit => "commit-handoff",
            };
            (stage, self.leg_of(handoff.payload_digest)?)
        } else {
            panic!("unexpected committee request {path}")
        };
        self.requests.lock().unwrap().push((stage, leg, member));
        if self.cut.lock().unwrap().contains(&(stage, member))
            || self.leg_cut.lock().unwrap().contains(&(stage, leg, member))
        {
            return Err(eyre!(
                "simulated coordinator stop: the request never arrived"
            ));
        }
        {
            let mut unread = self.unread_until_promoted.lock().unwrap();
            if stage == "promotion" {
                unread.remove(&(leg, member));
            } else if stage == "recover" && unread.contains(&(leg, member)) {
                return Err(eyre!("simulated read failure: the member did not answer"));
            }
        }
        {
            let mut fault = self.leg_fault.lock().unwrap();
            if *fault == Some((stage, leg, member)) {
                *fault = None;
                return Err(eyre::Report::new(PanicsWhenDropped(
                    self.fault_drops.clone(),
                )));
            }
        }
        if let Some(refusing) = self.refusing.lock().unwrap().get(&member).copied() {
            return refusing.answer();
        }
        if let Some(refusing) = self
            .leg_refusing
            .lock()
            .unwrap()
            .get(&(stage, leg, member))
            .copied()
        {
            return refusing.answer();
        }
        if self.retired.load(Ordering::Relaxed) {
            return unavailable();
        }
        if self.closed.lock().unwrap().contains(&(stage, leg)) {
            return rejected();
        }
        // `commit_vote` refuses a barrier that is not registered in the member's own State.
        if stage == "commit-vote"
            && let Some(refusals) = self.lagging.lock().unwrap().get_mut(&(leg, member))
            && *refusals > 0
        {
            *refusals -= 1;
            return rejected();
        }
        // The partial handoff lands between the leg's first vote pass and its next read.
        let handed = stage == "recover"
            && *self.late_commit.lock().unwrap() == Some((leg, member))
            && self
                .leg_stages_from(0, leg)
                .iter()
                .filter(|(sent, _)| *sent == "commit-vote")
                .count()
                >= 4;
        let late_commit = if handed {
            self.registered.lock().unwrap().as_ref().map(|barrier| {
                phase_certificates(
                    &self.request,
                    &barrier.manifest,
                    PrivateSettlementPhaseV1::Commit,
                    barrier.prepared_bundle_digest,
                )
                .remove(leg)
            })
        } else {
            None
        };
        let material = &self.request.0.materials[leg];
        let payload_digest = material.payload_digest()?;
        let conflicting = self.conflicting.lock().unwrap().contains(&member);
        let lost = {
            let mut lose = self.lose_at.lock().unwrap();
            if lose
                .as_ref()
                .is_some_and(|(clock, at, _)| clock.now_unix_ms() >= *at)
            {
                lose.take().map(|(_, _, members)| members)
            } else {
                None
            }
        };
        let mut records = self.records.lock().unwrap();
        for member in lost.into_iter().flatten() {
            records.remove(&member);
        }
        let record = records.entry((leg, member)).or_default();
        match stage {
            "availability" => {
                let upload: PrivateSettlementAvailabilityShareRequestV1 =
                    norito::json::from_slice(&http.body)?;
                if conflicting || &upload.material != material {
                    return refusal(StatusCode::CONFLICT, "private_settlement_conflict");
                }
                let disposition = if record.provisional || record.manifest.is_some() {
                    PrivateSettlementLegUploadDispositionV1::AlreadyStored
                } else {
                    PrivateSettlementLegUploadDispositionV1::Stored
                };
                if record.manifest.is_none() {
                    record.provisional = true;
                }
                let (_, keys) = self.authority(leg);
                let share = PrivateSettlementAvailabilityShareV1 {
                    version: ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1,
                    body: material.availability_body,
                    signer: material.committee_authority.validators[member].clone(),
                    signature: PrivateSettlementMemberSignatureV1::sign(
                        &keys[member],
                        &material.availability_body.signature_preimage()?,
                    )
                    .map_err(|_| eyre!("fixture availability signature"))?,
                };
                json(
                    StatusCode::OK,
                    &PrivateSettlementAvailabilityShareResponseV1 {
                        bundle_id: share.body.bundle_id,
                        payload_digest: share.body.payload_digest,
                        leg_ordinal: share.body.leg_ordinal,
                        disposition,
                        share,
                    },
                )
            }
            "promotion" => {
                let upload: PrivateSettlementLegUploadRequestV1 =
                    norito::json::from_slice(&http.body)?;
                if conflicting {
                    return refusal(StatusCode::CONFLICT, "private_settlement_conflict");
                }
                validate_availability_certificate_v1(
                    &upload.payload.availability,
                    &material.committee_authority,
                )?;
                if upload.payload.availability.body.payload_digest != payload_digest
                    || upload.manifest.legs[leg].payload_digest != payload_digest
                {
                    return refusal(StatusCode::CONFLICT, "private_settlement_conflict");
                }
                let disposition = match &record.manifest {
                    Some(manifest) if manifest == &upload.manifest => {
                        PrivateSettlementLegUploadDispositionV1::AlreadyStored
                    }
                    Some(_) => {
                        return refusal(StatusCode::CONFLICT, "private_settlement_conflict");
                    }
                    // Promotion moves only this member's own provisional record.
                    None if !record.provisional => return unavailable(),
                    None => {
                        record.manifest = Some(upload.manifest.clone());
                        record.provisional = false;
                        PrivateSettlementLegUploadDispositionV1::Stored
                    }
                };
                json(
                    StatusCode::OK,
                    &PrivateSettlementLegUploadResponseV1 {
                        bundle_id: upload.manifest.bundle_id,
                        payload_digest,
                        leg_ordinal: material.statement.leg_ordinal,
                        disposition,
                        lifecycle: self.lifecycle_of(leg, member),
                    },
                )
            }
            "recover" => {
                if record.commit.is_none() {
                    record.commit = late_commit;
                }
                // The sponsor read consults only certified (promoted) records.
                let Some(manifest) = &record.manifest else {
                    return unavailable();
                };
                let (mut prepare, mut commit) = (record.prepare.clone(), record.commit.clone());
                if let Some((phase, reads)) = self.fickle.lock().unwrap().get_mut(&(leg, member)) {
                    *reads += 1;
                    if *reads > 1 {
                        if *phase == PrivateSettlementPhaseV1::Prepare {
                            prepare = None;
                        }
                        commit = None;
                    }
                }
                json(
                    StatusCode::OK,
                    &PrivateSettlementPhaseCertificatesResponseV1 {
                        bundle_id: manifest.bundle_id,
                        payload_digest,
                        leg_ordinal: material.statement.leg_ordinal,
                        lifecycle: if commit.is_some() {
                            PrivateSettlementLifecycleDtoV1::CommitCertified
                        } else if record.prepared {
                            PrivateSettlementLifecycleDtoV1::Prepared
                        } else {
                            self.lifecycle_of(leg, member)
                        },
                        prepare_certificate: prepare,
                        commit_certificate: commit,
                    },
                )
            }
            "prepare-vote" => {
                let vote: PrivateSettlementPrepareVoteRequestV1 =
                    norito::json::from_slice(&http.body)?;
                if record.manifest.as_ref() != Some(&vote.manifest)
                    || !self.member_audited(leg, member)
                {
                    return rejected();
                }
                let (authority, _) = self.authority(leg);
                let body = expected_phase_body_v1(
                    &vote.manifest,
                    material.statement.leg_ordinal,
                    &authority,
                    PrivateSettlementPhaseV1::Prepare,
                    private_settlement_reserved_prepared_digest_v1(),
                )?;
                // Staging is idempotent for the same transition.
                record.prepared = true;
                drop(records);
                self.vote(leg, member, &body, payload_digest)
            }
            "commit-vote" => {
                let vote: PrivateSettlementCommitVoteRequestV1 =
                    norito::json::from_slice(&http.body)?;
                let barrier = vote.barrier;
                // Commit signing requires this member's own durable equivalent Prepare QC.
                let own_prepare = record.prepare.as_ref().is_some_and(|own| {
                    barrier
                        .prepare_certificates
                        .get(leg)
                        .is_some_and(|registered| {
                            phase_certificates_are_quorum_equivalent_v1(own, registered)
                        })
                });
                if !record.prepared
                    || !own_prepare
                    || record.manifest.as_ref() != Some(&barrier.manifest)
                {
                    return rejected();
                }
                let (authority, _) = self.authority(leg);
                let body = expected_phase_body_v1(
                    &barrier.manifest,
                    material.statement.leg_ordinal,
                    &authority,
                    PrivateSettlementPhaseV1::Commit,
                    barrier.prepared_bundle_digest,
                )?;
                drop(records);
                self.vote(leg, member, &body, payload_digest)
            }
            _ => {
                let handoff: PrivateSettlementPhaseCertificateRequestV1 =
                    norito::json::from_slice(&http.body)?;
                let certificate = handoff.certificate;
                let phase = certificate.body.phase;
                let Some(manifest) = record.manifest.clone() else {
                    return rejected();
                };
                if manifest != handoff.manifest || !record.prepared {
                    return rejected();
                }
                let (authority, _) = self.authority(leg);
                let expected = expected_phase_body_v1(
                    &manifest,
                    material.statement.leg_ordinal,
                    &authority,
                    phase,
                    certificate.body.prepared_bundle_digest,
                )?;
                if validate_phase_certificate_v1(
                    &certificate,
                    &expected,
                    material.statement.leg_ordinal,
                    &authority,
                )
                .is_err()
                    || (phase == PrivateSettlementPhaseV1::Commit && record.prepare.is_none())
                {
                    return rejected();
                }
                // Past the Prepare deadline only the registered barrier's certificate repairs
                // this staged member's custody.
                let late = self
                    .prepare_deadline
                    .lock()
                    .unwrap()
                    .is_some_and(|deadline| height > deadline);
                if phase == PrivateSettlementPhaseV1::Prepare
                    && late
                    && !self
                        .registered
                        .lock()
                        .unwrap()
                        .as_ref()
                        .is_some_and(|barrier| {
                            barrier.manifest == manifest
                                && barrier
                                    .prepare_certificates
                                    .get(leg)
                                    .is_some_and(|registered| {
                                        phase_certificates_are_quorum_equivalent_v1(
                                            registered,
                                            &certificate,
                                        )
                                    })
                        })
                {
                    return rejected();
                }
                let slot = match phase {
                    PrivateSettlementPhaseV1::Prepare => &mut record.prepare,
                    PrivateSettlementPhaseV1::Commit => &mut record.commit,
                };
                if let Some(existing) = slot.as_ref() {
                    if !phase_certificates_are_quorum_equivalent_v1(existing, &certificate) {
                        return rejected();
                    }
                } else {
                    *slot = Some(certificate);
                }
                json(
                    StatusCode::OK,
                    &PrivateSettlementPhaseCertificateResponseV1 {
                        bundle_id: manifest.bundle_id,
                        payload_digest,
                        leg_ordinal: material.statement.leg_ordinal,
                        phase,
                        lifecycle: if record.commit.is_some() {
                            PrivateSettlementLifecycleDtoV1::CommitCertified
                        } else {
                            PrivateSettlementLifecycleDtoV1::Prepared
                        },
                    },
                )
            }
        }
    }
}

/// A file-backed operation using the SDK's own phase owners against simulated committees.
fn sidecar_fixture() -> (
    impl Fn() -> PrivateSettlementOperation,
    Arc<Transport>,
    Arc<Sidecars>,
    Client,
) {
    let (open, _, transport, sidecars, sponsor) = sidecar_fixture_with_peer();
    (open, transport, sidecars, sponsor)
}

/// As [`sidecar_fixture`], with a second coordinator that has its own durable stores
/// and the same exact request, sponsor, committees and chain.
fn sidecar_fixture_with_peer() -> (
    impl Fn() -> PrivateSettlementOperation,
    impl Fn() -> PrivateSettlementOperation,
    Arc<Transport>,
    Arc<Sidecars>,
    Client,
) {
    sidecar_fixture_with_clock(None)
}

/// As [`sidecar_fixture_with_peer`]; every operation opened uses `clock`, when given, for both
/// its workflow engine and its driver instead of the system clock.
fn sidecar_fixture_with_clock(
    clock: Option<Arc<dyn WorkflowClock>>,
) -> (
    impl Fn() -> PrivateSettlementOperation,
    impl Fn() -> PrivateSettlementOperation,
    Arc<Transport>,
    Arc<Sidecars>,
    Client,
) {
    let native = NativeFinalityFixture::start("private-settlement-prepare-crash-recovery");
    let verifier = native.verifier();
    let mut client = client_with_base_url(base_url());
    client.network_id = native.network_id();
    client.chain = native.chain_id().parse().unwrap();
    let (request, _) = prepared(&client);
    let sidecars = Sidecars::new(&request);
    let transport = Arc::new(Transport(Mutex::new(World {
        proofs: BTreeMap::from([(1, native.genesis_proof().clone())]),
        native,
        carriers: BTreeMap::new(),
        receipt: None,
        submissions: 0,
        defer_registration_observation: false,
        defer_terminal_observation: false,
        hold_finalize: false,
        reject_register: false,
        reject_finalize: false,
        fail_next_proof_at: None,
        fail_next_receipt: false,
        shed_forwarded_register: false,
        refuse_late_register: false,
        sidecars: Some(sidecars.clone()),
    })));
    let client =
        client.with_test_http_transport(DefaultHttpTransport::from_shared(transport.clone()));
    crate::client::evidence_http_tests::mark_data_model_compatible(&client);
    let account = client.account_client().unwrap();
    let sponsor = client.clone();
    let dir = Arc::new(tempfile::tempdir().unwrap());
    let coordinator = |name: &'static str| {
        let (account, request, verifier, dir, clock) = (
            account.clone(),
            request.clone(),
            verifier.clone(),
            dir.clone(),
            clock.clone(),
        );
        move || {
            let storage = Arc::new(
                FileWorkflowStorage::open_or_create(dir.path().join(format!("{name}-settlement")))
                    .unwrap(),
            );
            let finality = Arc::new(
                FilePrivateSettlementFinality::open(
                    dir.path().join(format!("{name}-finality")),
                    &[56; 32],
                    2 << 20,
                )
                .unwrap(),
            );
            match &clock {
                Some(clock) => account.settlement_with_clock(
                    request.clone(),
                    storage,
                    finality,
                    verifier.clone(),
                    &PrivateSettlementLegEvidence::default(),
                    clock.clone(),
                ),
                None => {
                    account.private_settlement(request.clone(), storage, finality, verifier.clone())
                }
            }
            .unwrap()
        }
    };
    (
        coordinator("original"),
        coordinator("peer"),
        transport,
        sidecars,
        sponsor,
    )
}

fn prepare_state(operation: &PrivateSettlementOperation) -> crate::workflow::RoundStateV1 {
    operation.load().unwrap().unwrap().steps[PREPARE]
        .round
        .as_ref()
        .expect("the Prepare round identity is durable")
        .state
}

/// Read-only recovery sends reads only and leaves Prepare incomplete.
async fn assert_read_only_recovery_keeps_prepare_pending(
    open: &(impl Fn() -> PrivateSettlementOperation + Sync),
    transport: &Transport,
    sidecars: &Sidecars,
) {
    let before = sidecars.request_count();
    let submissions = transport.0.lock().unwrap().submissions;
    let recovered = open()
        .recover(&interrupted_options())
        .await
        .expect("read-only recovery reports incomplete Prepare custody as pending");
    assert!(recovered.outcome.is_none());
    assert!(
        sidecars
            .stages_from(before)
            .iter()
            .all(|stage| *stage == "recover"),
        "read-only recovery only reads: {:?}",
        sidecars.stages_from(before)
    );
    assert_eq!(transport.0.lock().unwrap().submissions, submissions);
    let journal = open().load().unwrap().unwrap();
    assert!(!journal.steps[PREPARE].is_done());
    // Register is a transaction step, so its record always exists: nothing was opened.
    let register = journal.steps[REGISTER]
        .transaction
        .as_ref()
        .expect("transaction step record");
    assert!(register.attempts.is_empty());
    assert!(register.unsigned_payload.is_none() && register.signed_transaction.is_none());
}

/// Resume to a verified settlement; every member of both committees ends with the same QCs.
async fn assert_resume_settles(
    open: &(impl Fn() -> PrivateSettlementOperation + Sync),
    transport: &Transport,
    sidecars: &Sidecars,
) -> BTreeMap<(usize, usize), Record> {
    let settled = match open().run(&PrivateSettlementRunOptions::default()).await {
        Ok(settled) => settled,
        Err(error) => panic!(
            "resume must settle on a healthy committee; register submitted: {}, error: {error:?}",
            transport.0.lock().unwrap().submissions > 0
        ),
    };
    assert_eq!(
        settled
            .outcome
            .settled_receipt()
            .expect("verified settlement")
            .receipt()
            .finalized_height,
        3
    );
    assert_eq!(transport.0.lock().unwrap().submissions, 2);
    let records = sidecars.records();
    for leg in 0..2 {
        let prepare = records[&(leg, 0)].prepare.clone().unwrap();
        for member in 0..4 {
            let record = &records[&(leg, member)];
            assert!(record.prepared && record.manifest.is_some());
            assert_eq!(record.prepare.as_ref(), Some(&prepare));
            assert!(record.commit.is_some());
        }
    }
    records
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn private_settlement_prepare_resumes_a_crash_between_round_intent_and_promotion() {
    let _files = FILE_TESTS.acquire().await.unwrap();
    // Zero members: the stop follows the durable round intent before any promotion arrives.
    // Two members: promotion reached fewer than three members of each committee.
    for promoted in [0, 2] {
        let (open, transport, sidecars, _) = sidecar_fixture();
        sidecars.cut("promotion", promoted..4);
        assert!(open().run(&interrupted_options()).await.is_err());
        let operation = open();
        let journal = operation.load().unwrap().unwrap();
        assert!(journal.steps[AVAILABILITY].is_done());
        assert_eq!(
            prepare_state(&operation),
            crate::workflow::RoundStateV1::RoundStarted
        );
        drop(operation);
        let records = sidecars.records();
        for leg in 0..2 {
            for member in 0..4 {
                let record = &records[&(leg, member)];
                assert_eq!(record.manifest.is_some(), member < promoted);
                assert!(!record.prepared);
            }
        }
        sidecars.restore();
        assert_read_only_recovery_keeps_prepare_pending(&open, &transport, &sidecars).await;
        assert_resume_settles(&open, &transport, &sidecars).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn private_settlement_resume_redistributes_a_prepare_certificate_held_below_quorum() {
    let _files = FILE_TESTS.acquire().await.unwrap();
    // Every member staged and voted; the coordinator stopped after one QC handoff per leg.
    for read_only_first in [false, true] {
        let (open, transport, sidecars, _) = sidecar_fixture();
        sidecars.cut("prepare-handoff", 1..4);
        assert!(open().run(&interrupted_options()).await.is_err());
        let records = sidecars.records();
        let mut originals = Vec::new();
        for leg in 0..2 {
            originals.push(
                records[&(leg, 0)]
                    .prepare
                    .clone()
                    .expect("one handoff arrived"),
            );
            for member in 0..4 {
                assert!(records[&(leg, member)].prepared);
                assert_eq!(records[&(leg, member)].prepare.is_some(), member == 0);
            }
        }
        sidecars.restore();
        if read_only_first {
            assert_read_only_recovery_keeps_prepare_pending(&open, &transport, &sidecars).await;
        }
        // Register is signed only after three distinct members hold the Prepare QC; Commit
        // then finds a quorum of members able to sign, so the bundle settles.
        let records = assert_resume_settles(&open, &transport, &sidecars).await;
        for (leg, original) in originals.iter().enumerate() {
            assert_eq!(
                records[&(leg, 3)].prepare.as_ref(),
                Some(original),
                "resume redistributes the original certificate bytes"
            );
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn private_settlement_prepare_resume_fails_closed_on_conflicting_leg_custody() {
    let _files = FILE_TESTS.acquire().await.unwrap();
    let (open, transport, sidecars, _) = sidecar_fixture();
    sidecars.cut("promotion", 0..4);
    assert!(open().run(&interrupted_options()).await.is_err());
    sidecars.restore();
    // Two members now retain different material under this leg's identity.
    sidecars.conflicting.lock().unwrap().extend([2, 3]);
    let before = sidecars.request_count();
    assert!(
        open()
            .run(&PrivateSettlementRunOptions::default())
            .await
            .is_err()
    );
    let stages = sidecars.stages_from(before);
    assert!(
        stages
            .iter()
            .all(|stage| ["recover", "promotion", "availability"].contains(stage)),
        "no vote or handoff is requested without three promoted members: {stages:?}"
    );
    assert!(!open().load().unwrap().unwrap().steps[PREPARE].is_done());
    assert_eq!(transport.0.lock().unwrap().submissions, 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn private_settlement_prepare_resumes_while_one_member_keeps_refusing_admission() {
    let _files = FILE_TESTS.acquire().await.unwrap();
    // Typed admission (429, and 503 overloaded after its retries) and a 503 service error alike.
    for refusing in [
        Refusing::AccountBusy,
        Refusing::Overloaded,
        Refusing::ServiceUnavailable,
    ] {
        let (open, transport, sidecars, _) = sidecar_fixture();
        // The stop follows the durable round intent before any promotion arrives, so every
        // member holds only provisional material and answers the recovery read with 404.
        sidecars.cut("promotion", 0..4);
        assert!(open().run(&interrupted_options()).await.is_err());
        sidecars.restore();
        // From now on member 3 of both committees refuses every request.
        sidecars.refusing.lock().unwrap().insert(3, refusing);
        // The three members that did not refuse can still form a quorum: pending, not failed.
        assert_read_only_recovery_keeps_prepare_pending(&open, &transport, &sidecars).await;
        let before = sidecars.request_count();
        let settled = match open().run(&PrivateSettlementRunOptions::default()).await {
            Ok(settled) => settled,
            Err(error) => {
                panic!(
                    "one refusing member ({refusing:?}) must not block three healthy ones: {error:?}"
                )
            }
        };
        assert_eq!(
            settled
                .outcome
                .settled_receipt()
                .expect("verified settlement")
                .receipt()
                .finalized_height,
            3
        );
        assert_eq!(transport.0.lock().unwrap().submissions, 2);
        let records = sidecars.records();
        for leg in 0..2 {
            let prepare = records[&(leg, 0)].prepare.clone().expect("Prepare QC");
            for member in 0..3 {
                let record = &records[&(leg, member)];
                assert!(record.prepared && record.manifest.is_some());
                assert_eq!(record.prepare.as_ref(), Some(&prepare));
                assert!(record.commit.is_some());
            }
            // The refusing member kept only its provisional upload ...
            let refusing = &records[&(leg, 3)];
            assert!(refusing.provisional && refusing.manifest.is_none() && !refusing.prepared);
            assert!(refusing.prepare.is_none() && refusing.commit.is_none());
            // ... although it was asked at each stage that fans out to the whole committee.
            let asked = sidecars
                .leg_stages_from(before, leg)
                .into_iter()
                .filter_map(|(stage, member)| (member == 3).then_some(stage))
                .collect::<BTreeSet<_>>();
            assert!(
                ["recover", "promotion", "prepare-vote", "commit-vote"]
                    .iter()
                    .all(|stage| asked.contains(stage)),
                "{refusing:?}, leg {leg}: {asked:?}"
            );
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn private_settlement_commit_resumes_while_one_member_answers_503() {
    let _files = FILE_TESTS.acquire().await.unwrap();
    for refusing in [Refusing::Overloaded, Refusing::ServiceUnavailable] {
        let (open, transport, sidecars, _) = sidecar_fixture();
        // Every Commit QC handoff is lost, so Commit is pending on both legs.
        sidecars.cut("commit-handoff", 0..4);
        assert!(open().run(&interrupted_options()).await.is_err());
        let journal = open().load().unwrap().unwrap();
        assert!(journal.steps[REGISTER].is_done());
        assert!(!journal.steps[COMMIT].is_done());
        sidecars.restore();
        // From now on member 3 of both committees answers every request with this 503.
        sidecars.refusing.lock().unwrap().insert(3, refusing);
        let before = sidecars.request_count();
        let settled = match open().run(&PrivateSettlementRunOptions::default()).await {
            Ok(settled) => settled,
            Err(error) => {
                panic!("one member answering {refusing:?} ended the Commit resume: {error:?}")
            }
        };
        assert_eq!(
            settled
                .outcome
                .settled_receipt()
                .expect("verified settlement")
                .receipt()
                .finalized_height,
            3
        );
        assert_eq!(transport.0.lock().unwrap().submissions, 2);
        let records = sidecars.records();
        for leg in 0..2 {
            let commit = records[&(leg, 0)].commit.clone().expect("Commit QC");
            assert_eq!(commit.signers_bitmap, 0b0111);
            for member in 0..3 {
                assert_eq!(records[&(leg, member)].commit.as_ref(), Some(&commit));
            }
            assert!(records[&(leg, 3)].commit.is_none());
            // Member 3 was still asked to vote: its answer only cost its own vote.
            assert!(
                sidecars
                    .leg_stages_from(before, leg)
                    .contains(&("commit-vote", 3)),
                "{refusing:?}, leg {leg}"
            );
        }
    }
}

/// Options whose observation timeout is `budget` and whose poll interval is 10 ms.
fn lag_options(budget: Duration) -> PrivateSettlementRunOptions {
    let mut options = PrivateSettlementRunOptions::default();
    options.workflow.observation_timeout = budget;
    options.workflow.poll_interval = Duration::from_millis(10);
    options
}

/// The Register is Applied, but two of the four voters of leg 0 do not see it yet: each refuses
/// its first two Commit votes with the uniform phase rejection, then votes. One call settles.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn private_settlement_commit_waits_for_two_voters_that_do_not_yet_see_the_registration() {
    let _files = FILE_TESTS.acquire().await.unwrap();
    let (open, transport, sidecars, _) = sidecar_fixture();
    sidecars.lag(0, 2..4, 2);
    let settled = match open().run(&lag_options(Duration::from_secs(20))).await {
        Ok(settled) => settled,
        Err(error) => {
            panic!("two voters that see the applied Register late must not end the call: {error:?}")
        }
    };
    assert_eq!(
        settled
            .outcome
            .settled_receipt()
            .expect("verified settlement")
            .receipt()
            .finalized_height,
        3
    );
    // Register and Finalize only: no other carrier, and no Abort.
    assert_eq!(transport.0.lock().unwrap().submissions, 2);
    let records = sidecars.records();
    for leg in 0..2 {
        let commit = records[&(leg, 0)].commit.clone().expect("Commit QC");
        assert_eq!(commit.signers_bitmap, 0b0111);
        for member in 0..4 {
            assert_eq!(records[&(leg, member)].commit.as_ref(), Some(&commit));
        }
    }
    for member in 0..4 {
        // Leg 0 was collected three times: two refused passes and the one that formed the QC.
        assert_eq!(
            sidecars.commit_votes_from(0, 0, member),
            3,
            "member {member}"
        );
        // Leg 1 completed in the first pass and was kept: its committee voted once.
        assert_eq!(
            sidecars.commit_votes_from(0, 1, member),
            1,
            "member {member}"
        );
    }
}

/// A 5 s observation timeout and a 500 ms poll interval.
fn short_wait_options() -> PrivateSettlementRunOptions {
    let mut options = lag_options(Duration::from_secs(5));
    options.workflow.poll_interval = Duration::from_millis(500);
    options
}

/// Scripted time for a Commit wait.
///
/// As an operation's workflow clock it moves only when the call sleeps (by the requested
/// duration plus that sleep's scripted lateness) or when a scripted Commit collection takes
/// time, so a wait's schedule is exact whatever the host's load. Wrapped around the
/// operation's own phase owner, it records when each active Commit collection starts and runs
/// every collection unchanged against the simulated committees.
struct ScriptedCommit {
    now: AtomicU64,
    phases: OnceLock<Arc<dyn SettlementPhases>>,
    context: OnceLock<Arc<Mutex<Option<PublicContext>>>>,
    // Milliseconds that the active Commit collection with this number (from 0) takes.
    durations: BTreeMap<usize, u64>,
    // Milliseconds by which the sleep with this number wakes late. Only sleeps after the first
    // active Commit collection started are numbered, from 0.
    late: BTreeMap<usize, u64>,
    // The numbered sleep during which the driver loses its public context, so that the next
    // local height check fails with a binding error.
    lose_context: Option<usize>,
    // Start and pass of every active Commit collection.
    starts: Mutex<Vec<(u64, PhasePass)>>,
    sleeps: AtomicUsize,
    // Milliseconds of every sleep, numbered or not, in order.
    slept: Mutex<Vec<u64>>,
    // The simulated committees of `fixture` (weak: they may hold this clock), and how many
    // requests they had received when each sleep began, in order.
    sidecars: OnceLock<std::sync::Weak<Sidecars>>,
    marks: Mutex<Vec<usize>>,
}

impl ScriptedCommit {
    fn new(
        durations: &[(usize, u64)],
        late: &[(usize, u64)],
        lose_context: Option<usize>,
    ) -> Arc<Self> {
        Arc::new(Self {
            now: AtomicU64::new(SystemWorkflowClock::new().now_unix_ms()),
            phases: OnceLock::new(),
            context: OnceLock::new(),
            durations: durations.iter().copied().collect(),
            late: late.iter().copied().collect(),
            lose_context,
            starts: Mutex::new(Vec::new()),
            sleeps: AtomicUsize::new(0),
            slept: Mutex::new(Vec::new()),
            sidecars: OnceLock::new(),
            marks: Mutex::new(Vec::new()),
        })
    }

    /// Collections take no time and every sleep wakes on time.
    fn instantaneous() -> Arc<Self> {
        Self::new(&[], &[], None)
    }

    /// A sidecar fixture whose every operation runs on this clock.
    fn fixture(
        self: &Arc<Self>,
    ) -> (
        impl Fn() -> PrivateSettlementOperation,
        Arc<Transport>,
        Arc<Sidecars>,
    ) {
        let clock: Arc<dyn WorkflowClock> = self.clone();
        let (open, _, transport, sidecars, _) = sidecar_fixture_with_clock(Some(clock));
        assert!(self.sidecars.set(Arc::downgrade(&sidecars)).is_ok());
        (open, transport, sidecars)
    }

    /// `operation`, its own phase owner wrapped by this script.
    fn wrap(
        self: &Arc<Self>,
        mut operation: PrivateSettlementOperation,
    ) -> PrivateSettlementOperation {
        assert!(self.phases.set(operation.driver.phases.clone()).is_ok());
        assert!(self.context.set(operation.driver.state.clone()).is_ok());
        Arc::get_mut(&mut operation.driver).unwrap().phases = self.clone();
        operation
    }

    /// When each active Commit collection started, in milliseconds after the first one. Only
    /// the first is the call's active pass; every later one is a repeat.
    fn starts(&self) -> Vec<u64> {
        let starts = self.starts.lock().unwrap();
        for (number, (_, pass)) in starts.iter().enumerate() {
            let expected = if number == 0 {
                PhasePass::Active
            } else {
                PhasePass::Repeat
            };
            assert_eq!(*pass, expected, "collection {number}");
        }
        starts
            .iter()
            .map(|(start, _)| start - starts[0].0)
            .collect()
    }
}

impl WorkflowClock for ScriptedCommit {
    fn now_unix_ms(&self) -> u64 {
        self.now.load(Ordering::SeqCst)
    }

    fn sleep(&self, duration: Duration) -> WorkflowFuture<'_, ()> {
        let mut milliseconds = u64::try_from(duration.as_millis()).unwrap();
        if !self.starts.lock().unwrap().is_empty() {
            let sleep = self.sleeps.fetch_add(1, Ordering::SeqCst);
            milliseconds += self.late.get(&sleep).copied().unwrap_or(0);
            if self.lose_context == Some(sleep) {
                *self.context.get().unwrap().lock().unwrap() = None;
            }
        }
        self.slept.lock().unwrap().push(milliseconds);
        if let Some(sidecars) = self.sidecars.get().and_then(std::sync::Weak::upgrade) {
            self.marks.lock().unwrap().push(sidecars.request_count());
        }
        self.now.fetch_add(milliseconds, Ordering::SeqCst);
        Box::pin(async {})
    }
}

impl SettlementPhases for ScriptedCommit {
    fn run(
        &self,
        phase: usize,
        journal: WorkflowJournalV1,
        pass: PhasePass,
    ) -> WorkflowFuture<'_, PhaseRun> {
        Box::pin(async move {
            let phases = self.phases.get().unwrap();
            if phase != COMMIT || pass == PhasePass::Probe {
                return phases.run(phase, journal, pass).await;
            }
            let number = {
                let mut starts = self.starts.lock().unwrap();
                starts.push((self.now_unix_ms(), pass));
                starts.len() - 1
            };
            let collection = phases.run(phase, journal, pass).await;
            let took = self.durations.get(&number).copied().unwrap_or(0);
            self.now.fetch_add(took, Ordering::SeqCst);
            collection
        })
    }

    fn forget_settled(
        &self,
        journal: &WorkflowJournalV1,
    ) -> std::result::Result<(), PrivateSettlementError> {
        self.phases.get().unwrap().forget_settled(journal)
    }
}

/// One start every `interval` milliseconds from 0 through `last`.
fn every(interval: u64, last: u64) -> Vec<u64> {
    (0..=last / interval)
        .map(|start| start * interval)
        .collect()
}

/// The typed phase quorum error of a run, its verified votes and its phase-rejected members.
fn quorum_shortfall(
    result: &std::result::Result<PrivateSettlementResult, PrivateSettlementError>,
) -> (usize, Vec<usize>) {
    match result {
        Err(PrivateSettlementError::Protocol(error)) => {
            let typed = error
                .downcast_ref::<PrivateSettlementPhaseQuorumError>()
                .unwrap_or_else(|| panic!("typed phase quorum error, not {error:?}"));
            (
                typed.verified_votes(),
                typed.phase_rejected_roster_indices().to_vec(),
            )
        }
        other => panic!("typed phase quorum error, not {other:?}"),
    }
}

/// The run stopped in Commit: Register applied once, no Finalize or Abort, the Commit round
/// started and still resumable.
fn assert_stopped_in_commit(open: &impl Fn() -> PrivateSettlementOperation, transport: &Transport) {
    assert_eq!(transport.0.lock().unwrap().submissions, 1);
    let journal = open().load().unwrap().unwrap();
    assert!(journal.steps[REGISTER].is_done());
    assert!(!journal.steps[COMMIT].is_done());
    assert_eq!(
        journal.steps[COMMIT]
            .round
            .as_ref()
            .expect("the Commit round identity is durable")
            .state,
        crate::workflow::RoundStateV1::RoundStarted
    );
    assert!(
        journal.steps[FINALIZE]
            .transaction
            .as_ref()
            .is_none_or(|transaction| transaction.attempts.is_empty())
    );
}

/// The index of the first Commit vote request sent to any member.
fn first_commit_vote(sidecars: &Sidecars) -> usize {
    sidecars
        .requests
        .lock()
        .unwrap()
        .iter()
        .position(|(stage, _, _)| *stage == "commit-vote")
        .expect("a Commit vote was requested")
}

/// Every member of leg 0 was asked for `leg0` Commit votes and every member of leg 1 for `leg1`.
fn assert_commit_votes(sidecars: &Sidecars, leg0: usize, leg1: usize) {
    for member in 0..4 {
        assert_eq!(
            sidecars.commit_votes_from(0, 0, member),
            leg0,
            "leg 0 member {member}"
        );
        assert_eq!(
            sidecars.commit_votes_from(0, 1, member),
            leg1,
            "leg 1 member {member}"
        );
    }
}

/// Two voters of leg 0 never see the Register within the call's budget. The call repeats the
/// Commit collection only within its observation timeout and then returns the typed phase
/// quorum error; a later call resumes the journaled round and settles.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn private_settlement_commit_wait_ends_with_the_typed_shortfall_and_a_later_call_resumes() {
    let _files = FILE_TESTS.acquire().await.unwrap();
    let scripted = ScriptedCommit::instantaneous();
    let (open, transport, sidecars) = scripted.fixture();
    sidecars.lag(0, 2..4, usize::MAX);
    let result = scripted.wrap(open()).run(&short_wait_options()).await;
    assert_eq!(quorum_shortfall(&result), (2, vec![2, 3]));
    // Collections that take no time start every 500 ms through exactly 5 s, and none later.
    assert_eq!(scripted.starts(), every(500, 5_000));
    // Each collection asked every member of leg 0 once; leg 1 completed in the first and was
    // kept.
    assert_commit_votes(&sidecars, 11, 1);
    assert_stopped_in_commit(&open, &transport);
    let records = sidecars.records();
    for member in 0..4 {
        assert!(records[&(0, member)].commit.is_none());
    }
    // Each lagging member refuses once more, then votes: the resumed round waits again.
    sidecars.lag(0, 2..4, 1);
    let before = sidecars.request_count();
    let settled = match open().run(&lag_options(Duration::from_secs(20))).await {
        Ok(settled) => settled,
        Err(error) => panic!("the journaled Commit round must resume: {error:?}"),
    };
    settled
        .outcome
        .settled_receipt()
        .expect("verified settlement");
    assert_eq!(transport.0.lock().unwrap().submissions, 2);
    let records = sidecars.records();
    for leg in 0..2 {
        let commit = records[&(leg, 0)].commit.clone().expect("Commit QC");
        for member in 0..4 {
            assert_eq!(records[&(leg, member)].commit.as_ref(), Some(&commit));
        }
    }
    for member in 0..4 {
        // One refused pass and the one that formed the QC.
        assert_eq!(sidecars.commit_votes_from(before, 0, member), 2);
        // Leg 1's QC was already held by its whole committee: read, never voted again.
        assert_eq!(sidecars.commit_votes_from(before, 1, member), 0);
    }
}

/// Every member of leg 0 refuses its Commit vote for good. The uniform refusal names no cause,
/// so the call waits within its budget as for lagging members, then returns the typed phase
/// quorum error. It sends no QC handoff or other write for that leg, no Finalize and no Abort.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn private_settlement_commit_wait_never_outlasts_its_budget_for_an_invalid_leg() {
    let _files = FILE_TESTS.acquire().await.unwrap();
    let scripted = ScriptedCommit::instantaneous();
    let (open, transport, sidecars) = scripted.fixture();
    sidecars.closed.lock().unwrap().insert(("commit-vote", 0));
    let result = scripted.wrap(open()).run(&short_wait_options()).await;
    assert_eq!(quorum_shortfall(&result), (0, vec![0, 1, 2, 3]));
    assert_eq!(scripted.starts(), every(500, 5_000));
    assert_commit_votes(&sidecars, 11, 1);
    let stages = sidecars.leg_stages_from(first_commit_vote(&sidecars), 0);
    assert!(
        stages
            .iter()
            .all(|(stage, _)| ["commit-vote", "recover"].contains(stage)),
        "a refused leg is only read and asked to vote: {stages:?}"
    );
    assert_stopped_in_commit(&open, &transport);
    assert!(
        sidecars
            .records()
            .iter()
            .all(|((leg, _), record)| *leg != 0 || record.commit.is_none())
    );
}

/// A timer that wakes late moves every later start. A wake past the budget starts nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn private_settlement_commit_wait_starts_no_collection_after_a_late_wake() {
    let _files = FILE_TESTS.acquire().await.unwrap();
    for (late, starts) in [
        // The tenth sleep, due to end at exactly 5 s, wakes 1 ms late: nothing starts then.
        ((9, 1), every(500, 4_500)),
        // The third sleep wakes 250 ms late; starts follow its wake until one more poll
        // interval no longer fits.
        (
            (2, 250),
            vec![
                0, 500, 1_000, 1_750, 2_250, 2_750, 3_250, 3_750, 4_250, 4_750,
            ],
        ),
    ] {
        let scripted = ScriptedCommit::new(&[], &[late], None);
        let (open, transport, sidecars) = scripted.fixture();
        sidecars.lag(0, 2..4, usize::MAX);
        let result = scripted.wrap(open()).run(&short_wait_options()).await;
        assert_eq!(quorum_shortfall(&result), (2, vec![2, 3]), "{late:?}");
        assert_eq!(scripted.starts(), starts, "{late:?}");
        assert_commit_votes(&sidecars, starts.len(), 1);
        assert_stopped_in_commit(&open, &transport);
    }
}

/// The budget runs from the first collection's start. A first collection that leaves less than
/// one poll interval of it is not repeated; one that leaves exactly one is repeated once, at
/// the budget.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn private_settlement_commit_wait_counts_the_first_collection_against_its_budget() {
    let _files = FILE_TESTS.acquire().await.unwrap();
    for (took, starts) in [(4_501, vec![0]), (4_500, vec![0, 5_000])] {
        let scripted = ScriptedCommit::new(&[(0, took)], &[], None);
        let (open, transport, sidecars) = scripted.fixture();
        sidecars.lag(0, 2..4, usize::MAX);
        let result = scripted.wrap(open()).run(&short_wait_options()).await;
        assert_eq!(quorum_shortfall(&result), (2, vec![2, 3]), "{took}");
        assert_eq!(scripted.starts(), starts, "{took}");
        assert_commit_votes(&sidecars, starts.len(), 1);
        assert_stopped_in_commit(&open, &transport);
    }
}

/// The budget bounds when a collection may start, not when it ends. The last one starts at
/// exactly 5 s, forms the QC and returns 3 s later, and the call settles with its result.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn private_settlement_commit_wait_keeps_a_last_collection_that_ends_after_the_budget() {
    let _files = FILE_TESTS.acquire().await.unwrap();
    let scripted = ScriptedCommit::new(&[(10, 3_000)], &[], None);
    let (open, transport, sidecars) = scripted.fixture();
    // Members 2 and 3 of leg 0 refuse the votes of the first ten collections, then vote.
    sidecars.lag(0, 2..4, 10);
    let settled = match scripted.wrap(open()).run(&short_wait_options()).await {
        Ok(settled) => settled,
        Err(error) => panic!("the last permitted collection's QC must settle: {error:?}"),
    };
    assert_eq!(
        settled
            .outcome
            .settled_receipt()
            .expect("verified settlement")
            .receipt()
            .finalized_height,
        3
    );
    assert_eq!(transport.0.lock().unwrap().submissions, 2);
    assert_eq!(scripted.starts(), every(500, 5_000));
    assert_commit_votes(&sidecars, 11, 1);
    let records = sidecars.records();
    for leg in 0..2 {
        let commit = records[&(leg, 0)].commit.clone().expect("Commit QC");
        assert_eq!(commit.signers_bitmap, 0b0111);
        for member in 0..4 {
            assert_eq!(records[&(leg, member)].commit.as_ref(), Some(&commit));
        }
    }
}

/// However long the budget, one call starts at most 64 repeats of its Commit collection.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn private_settlement_commit_wait_starts_at_most_sixty_four_repeats() {
    let _files = FILE_TESTS.acquire().await.unwrap();
    let scripted = ScriptedCommit::instantaneous();
    let (open, transport, sidecars) = scripted.fixture();
    sidecars.lag(0, 2..4, usize::MAX);
    let mut options = short_wait_options();
    options.workflow.observation_timeout = Duration::from_secs(3_600);
    let result = scripted.wrap(open()).run(&options).await;
    assert_eq!(quorum_shortfall(&result), (2, vec![2, 3]));
    assert_eq!(scripted.starts(), every(500, 32_000));
    assert_eq!(
        scripted.starts().len(),
        1 + MAX_COMMIT_COLLECTION_REPEATS as usize
    );
    assert_commit_votes(&sidecars, 65, 1);
    assert_stopped_in_commit(&open, &transport);
}

/// The local height check before a repeat runs after the poll delay, and its own local failure
/// ends the call with that failure and no further request. Here the driver loses its public
/// context during the first delay, which fails the check's binding.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn private_settlement_commit_wait_returns_a_failed_local_height_check() {
    let _files = FILE_TESTS.acquire().await.unwrap();
    let scripted = ScriptedCommit::new(&[], &[], Some(0));
    let (open, transport, sidecars) = scripted.fixture();
    sidecars.lag(0, 2..4, usize::MAX);
    match scripted.wrap(open()).run(&short_wait_options()).await {
        Err(PrivateSettlementError::Binding) => {}
        other => panic!("the local height check's own failure, not {other:?}"),
    }
    assert_eq!(scripted.starts(), vec![0]);
    assert_commit_votes(&sidecars, 1, 1);
    assert_stopped_in_commit(&open, &transport);
}

/// Voting on leg 0 has closed (every member refuses its Commit vote) when another authorized
/// coordinator's partial handoff leaves the leg's genuine Commit QC with one member. The repeat
/// reads the leg as the wallet's continuation does (three bound replies and one verified Commit
/// QC) instead of asking for votes again, and the same call settles while Finalize is still
/// admissible.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn private_settlement_commit_wait_takes_a_commit_qc_that_one_member_reports_late() {
    let _files = FILE_TESTS.acquire().await.unwrap();
    let (open, transport, sidecars, _) = sidecar_fixture();
    sidecars.closed.lock().unwrap().insert(("commit-vote", 0));
    *sidecars.late_commit.lock().unwrap() = Some((0, 0));
    let settled = match open().run(&lag_options(Duration::from_secs(20))).await {
        Ok(settled) => settled,
        Err(error) => panic!("a verified Commit QC at one member must settle the call: {error:?}"),
    };
    assert_eq!(
        settled
            .outcome
            .settled_receipt()
            .expect("verified settlement")
            .receipt()
            .finalized_height,
        3
    );
    assert_eq!(transport.0.lock().unwrap().submissions, 2);
    let records = sidecars.records();
    let commit = records[&(0, 0)]
        .commit
        .clone()
        .expect("the handed Commit QC");
    assert_eq!(commit.signers_bitmap, 0b0111);
    for member in 1..4 {
        assert!(records[&(0, member)].commit.is_none(), "member {member}");
    }
    // Only the first collection asked leg 0 for votes; leg 1 completed then and was kept.
    assert_commit_votes(&sidecars, 1, 1);
    // After its refused votes leg 0 was only read: no repair, vote or QC handoff.
    let stages = sidecars.leg_stages_from(first_commit_vote(&sidecars), 0);
    assert!(
        stages
            .iter()
            .all(|(stage, _)| ["commit-vote", "recover"].contains(stage)),
        "{stages:?}"
    );
}

/// A shortfall that refusals do not explain ends the call after one collection: here two
/// Commit votes of leg 0 never arrive.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn private_settlement_commit_does_not_repeat_a_shortfall_of_lost_votes() {
    let _files = FILE_TESTS.acquire().await.unwrap();
    let (open, transport, sidecars, _) = sidecar_fixture();
    sidecars.cut_leg("commit-vote", 0, 2..4);
    let (verified, rejected) =
        quorum_shortfall(&open().run(&lag_options(Duration::from_secs(20))).await);
    assert_eq!((verified, rejected.as_slice()), (2, &[][..]));
    for member in 0..4 {
        assert_eq!(
            sidecars.commit_votes_from(0, 0, member),
            1,
            "member {member}"
        );
    }
    assert_stopped_in_commit(&open, &transport);
}

/// An observed typed admission refusal is returned as before and never repeated, even beside
/// a phase rejection that the votes and refusals together could have outweighed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn private_settlement_commit_does_not_repeat_a_typed_admission_refusal() {
    let _files = FILE_TESTS.acquire().await.unwrap();
    let (open, transport, sidecars, _) = sidecar_fixture();
    // Availability completes first; every promotion is lost.
    sidecars.cut("promotion", 0..4);
    assert!(open().run(&interrupted_options()).await.is_err());
    sidecars.restore();
    sidecars
        .refusing
        .lock()
        .unwrap()
        .insert(3, Refusing::AccountBusy);
    sidecars.lag(0, 2..3, usize::MAX);
    let before = sidecars.request_count();
    match open().run(&lag_options(Duration::from_secs(20))).await {
        Err(PrivateSettlementError::Admission(PrivateSettlementAdmissionError::AccountBusy {
            ..
        })) => {}
        other => panic!("the observed typed admission refusal, not {other:?}"),
    }
    for member in 0..4 {
        assert_eq!(
            sidecars.commit_votes_from(before, 0, member),
            1,
            "member {member}"
        );
    }
    assert_stopped_in_commit(&open, &transport);
}

/// How the sibling of the lagging leg fails in the same Commit collection.
#[derive(Clone, Copy, PartialEq, Eq)]
enum SiblingFailure {
    /// Two members of the sibling's committee answer account-busy: a typed admission refusal,
    /// which the fan-out ranks below the lagging leg's ordinary failure.
    Busy,
    /// Two of the sibling's Commit votes never arrive.
    Lost,
    /// The sibling's leg worker panics while it counts the votes (member 0's failed vote
    /// panics when the worker drops it) and is joined as a panicked thread.
    Panicked,
}

/// A failed sibling leg that the uniform refusal does not explain vetoes the repeat, whichever
/// leg's error the leg fan-out returns. The call returns exactly the error that one collection
/// returned before repeats existed and asks each member once.
async fn assert_sibling_failure_vetoes_the_repeat(
    lagging: usize,
    sibling: usize,
    failure: SiblingFailure,
) {
    let (open, transport, sidecars, _) = sidecar_fixture();
    sidecars.lag(lagging, 2..4, usize::MAX);
    match failure {
        SiblingFailure::Busy => {
            sidecars.leg_refusing.lock().unwrap().extend(
                (2..4).map(|member| (("commit-vote", sibling, member), Refusing::AccountBusy)),
            )
        }
        SiblingFailure::Lost => sidecars.cut_leg("commit-vote", sibling, 2..4),
        SiblingFailure::Panicked => {
            *sidecars.leg_fault.lock().unwrap() = Some(("commit-vote", sibling, 0));
        }
    }
    let result = open().run(&lag_options(Duration::from_secs(20))).await;
    // An ordinary failure outranks a transient admission refusal, and otherwise the first
    // failed leg in leg order decides; a later leg's panic is discarded.
    let expected = if failure == SiblingFailure::Lost && sibling == 0 {
        (2, vec![])
    } else {
        (2, vec![2, 3])
    };
    assert_eq!(quorum_shortfall(&result), expected);
    assert_commit_votes(&sidecars, 1, 1);
    assert_stopped_in_commit(&open, &transport);
    if failure == SiblingFailure::Panicked {
        assert_eq!(
            *sidecars.fault_drops.lock().unwrap(),
            vec![Some(format!("aps-leg-{sibling}"))],
            "the sibling's own leg worker panicked, not a committee request worker"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn private_settlement_commit_does_not_repeat_beside_a_later_busy_leg() {
    let _files = FILE_TESTS.acquire().await.unwrap();
    assert_sibling_failure_vetoes_the_repeat(0, 1, SiblingFailure::Busy).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn private_settlement_commit_does_not_repeat_beside_an_earlier_busy_leg() {
    let _files = FILE_TESTS.acquire().await.unwrap();
    assert_sibling_failure_vetoes_the_repeat(1, 0, SiblingFailure::Busy).await;
}

/// The first failed leg's refused shortfall would be returned; the later leg's lost votes
/// still veto the repeat.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn private_settlement_commit_does_not_repeat_beside_a_later_leg_with_lost_votes() {
    let _files = FILE_TESTS.acquire().await.unwrap();
    assert_sibling_failure_vetoes_the_repeat(0, 1, SiblingFailure::Lost).await;
}

/// A control: the earlier leg's lost votes decide, and that error never qualified.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn private_settlement_commit_does_not_repeat_beside_an_earlier_leg_with_lost_votes() {
    let _files = FILE_TESTS.acquire().await.unwrap();
    assert_sibling_failure_vetoes_the_repeat(1, 0, SiblingFailure::Lost).await;
}

/// The first failed leg's refused shortfall is returned; the later leg's panicked worker, whose
/// leg never reports an error of its own, still vetoes the repeat. An earlier panicked leg
/// resumes its panic instead, as the leg fan-out's own tests show.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn private_settlement_commit_does_not_repeat_beside_a_later_panicked_leg_worker() {
    let _files = FILE_TESTS.acquire().await.unwrap();
    assert_sibling_failure_vetoes_the_repeat(0, 1, SiblingFailure::Panicked).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn private_settlement_prepare_resume_reuses_a_completed_leg_after_its_window_closed() {
    let _files = FILE_TESTS.acquire().await.unwrap();
    let (open, transport, sidecars, _) = sidecar_fixture();
    // Leg 0 completes Prepare on all four members; the coordinator stops before any leg-1
    // QC handoff arrives.
    sidecars.cut_leg("prepare-handoff", 1, 0..4);
    assert!(open().run(&interrupted_options()).await.is_err());
    assert!(!open().load().unwrap().unwrap().steps[PREPARE].is_done());
    let records = sidecars.records();
    let completed = records[&(0, 0)]
        .prepare
        .clone()
        .expect("leg 0 holds its QC");
    for member in 0..4 {
        assert_eq!(records[&(0, member)].prepare.as_ref(), Some(&completed));
        assert!(records[&(1, member)].prepared);
        assert!(records[&(1, member)].prepare.is_none());
    }
    sidecars.restore();
    // Leg 0 was stored first, so its Prepare window closes first: its members now reject
    // Prepare votes and ordinary Prepare QC handoffs. Leg 1's window is still open.
    sidecars
        .closed
        .lock()
        .unwrap()
        .extend([("prepare-vote", 0), ("prepare-handoff", 0)]);
    let before = sidecars.request_count();
    let settled = match open().run(&PrivateSettlementRunOptions::default()).await {
        Ok(settled) => settled,
        Err(error) => panic!("the completed leg must not block its pending sibling: {error:?}"),
    };
    assert_eq!(
        settled
            .outcome
            .settled_receipt()
            .expect("verified settlement")
            .receipt()
            .finalized_height,
        3
    );
    assert_eq!(transport.0.lock().unwrap().submissions, 2);
    // In Prepare the completed committee is only read: no promotion, vote or handoff.
    let completed_committee = sidecars.leg_stages_from(before, 0);
    assert!(
        completed_committee
            .iter()
            .all(|(stage, _)| ["recover", "commit-vote", "commit-handoff"].contains(stage)),
        "{completed_committee:?}"
    );
    let pending_committee = sidecars.leg_stages_from(before, 1);
    assert!(
        ["promotion", "prepare-vote", "prepare-handoff"]
            .iter()
            .all(|stage| pending_committee.iter().any(|(sent, _)| sent == stage)),
        "{pending_committee:?}"
    );
    let records = sidecars.records();
    let certified = records[&(1, 0)]
        .prepare
        .clone()
        .expect("leg 1 completes Prepare");
    for member in 0..4 {
        assert_eq!(records[&(0, member)].prepare.as_ref(), Some(&completed));
        assert_eq!(records[&(1, member)].prepare.as_ref(), Some(&certified));
        assert!(records[&(0, member)].commit.is_some());
        assert!(records[&(1, member)].commit.is_some());
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn private_settlement_cold_reopen_before_prepare_finds_a_peer_settlement() {
    let _files = FILE_TESTS.acquire().await.unwrap();
    let (open, open_peer, transport, sidecars, _) = sidecar_fixture_with_peer();
    // This coordinator stops after durable availability, before any promotion arrives.
    sidecars.cut("promotion", 0..4);
    assert!(open().run(&interrupted_options()).await.is_err());
    sidecars.restore();
    // Another coordinator holding the same exact request settles the bundle meanwhile.
    let settled = open_peer()
        .run(&PrivateSettlementRunOptions::default())
        .await
        .expect("the other coordinator settles");
    let finalize = settled
        .outcome
        .settled_receipt()
        .expect("verified settlement")
        .transaction_hash();
    // Signed retention passes: no member serves this sponsor's phase evidence any more.
    sidecars.retired.store(true, Ordering::Relaxed);
    let journal = open().load().unwrap().unwrap();
    assert!(journal.steps[AVAILABILITY].is_done());
    assert!(!journal.steps[PREPARE].is_done());
    let submissions = transport.0.lock().unwrap().submissions;
    // Two cold reopens: the first authenticates the executed Finalize, the second reuses the
    // pinned terminal without another proof read.
    let mut cached = interrupted_options();
    cached.max_finality_proof_reads = 0;
    for options in [interrupted_options(), cached] {
        let recovered = open()
            .recover(&options)
            .await
            .expect("read-only recovery")
            .outcome
            .expect("the settlement is this wallet's verified outcome");
        let receipt = recovered.settled_receipt().expect("settled, not aborted");
        assert_eq!(receipt.transaction_hash(), finalize);
        assert_eq!(receipt.receipt().finalized_height, 3);
    }
    assert_eq!(transport.0.lock().unwrap().submissions, submissions);
    assert!(!open().load().unwrap().unwrap().steps[PREPARE].is_done());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn private_settlement_commit_repairs_a_missed_prepare_handoff_after_prepare_completed() {
    let _files = FILE_TESTS.acquire().await.unwrap();
    for past_prepare_deadline in [false, true] {
        let (open, transport, sidecars, _) = sidecar_fixture();
        // Member 3 of each committee staged and voted but missed the Prepare QC handoff, and
        // member 0, which holds the QC, withholds its Commit vote.
        sidecars.cut("prepare-handoff", 3..4);
        sidecars.cut("commit-vote", 0..1);
        assert!(open().run(&interrupted_options()).await.is_err());
        let journal = open().load().unwrap().unwrap();
        assert!(
            journal.steps[PREPARE].is_done(),
            "three holders complete Prepare"
        );
        assert!(journal.steps[REGISTER].is_done());
        assert!(!journal.steps[COMMIT].is_done());
        let barrier = sidecars.request.barrier(&journal).unwrap();
        let records = sidecars.records();
        for leg in 0..2 {
            for member in 0..4 {
                let record = &records[&(leg, member)];
                assert!(record.prepared);
                assert_eq!(record.prepare.is_some(), member != 3);
                assert!(record.commit.is_none());
            }
        }
        // Member 3's link recovers; member 0 still withholds its Commit vote.
        sidecars.uncut("prepare-handoff", 3);
        if past_prepare_deadline {
            let height = transport.0.lock().unwrap().native.latest().height();
            *sidecars.prepare_deadline.lock().unwrap() = Some(height - 1);
        }
        let settled = match open().run(&PrivateSettlementRunOptions::default()).await {
            Ok(settled) => settled,
            Err(error) => panic!(
                "Commit must repair member 3's Prepare custody (past deadline: \
                 {past_prepare_deadline}): {error:?}"
            ),
        };
        assert_eq!(
            settled
                .outcome
                .settled_receipt()
                .expect("verified settlement")
                .receipt()
                .finalized_height,
            3
        );
        assert_eq!(transport.0.lock().unwrap().submissions, 2);
        let records = sidecars.records();
        for (leg, registered) in barrier.prepare_certificates.iter().enumerate() {
            assert_eq!(
                records[&(leg, 3)].prepare.as_ref(),
                Some(registered),
                "member 3 holds the registered certificate bytes"
            );
            assert!(records[&(leg, 3)].commit.is_some());
            assert!(records[&(leg, 0)].commit.is_none(), "member 0 never voted");
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn private_settlement_commit_resume_reuses_a_completed_leg_after_its_window_closed() {
    let _files = FILE_TESTS.acquire().await.unwrap();
    // Leg 0's Commit QC reaches all four members, or only two, before the coordinator stops;
    // no leg-1 Commit QC handoff arrives. The read-only probe accepts leg 0 either way.
    for holders in [4_usize, 2] {
        let (open, transport, sidecars, _) = sidecar_fixture();
        sidecars.cut_leg("commit-handoff", 0, holders..4);
        sidecars.cut_leg("commit-handoff", 1, 0..4);
        assert!(open().run(&interrupted_options()).await.is_err());
        let journal = open().load().unwrap().unwrap();
        assert!(journal.steps[REGISTER].is_done());
        assert!(!journal.steps[COMMIT].is_done());
        let records = sidecars.records();
        let completed = records[&(0, 0)]
            .commit
            .clone()
            .expect("leg 0 holds its Commit QC");
        for member in 0..4 {
            assert_eq!(
                records[&(0, member)].commit.as_ref(),
                (member < holders).then_some(&completed)
            );
            assert!(records[&(1, member)].commit.is_none());
        }
        sidecars.restore();
        // Leg 0 was stored first, so its Commit window closes first: its members now reject
        // Commit votes and Commit QC handoffs. Leg 1's window is still open.
        sidecars
            .closed
            .lock()
            .unwrap()
            .extend([("commit-vote", 0), ("commit-handoff", 0)]);
        let before = sidecars.request_count();
        let settled = match open().run(&PrivateSettlementRunOptions::default()).await {
            Ok(settled) => settled,
            Err(error) => panic!(
                "the completed leg ({holders} holders) must not block its pending sibling: \
                 {error:?}"
            ),
        };
        assert_eq!(
            settled
                .outcome
                .settled_receipt()
                .expect("verified settlement")
                .receipt()
                .finalized_height,
            3
        );
        assert_eq!(transport.0.lock().unwrap().submissions, 2);
        // The completed committee is only read: no repair, vote or handoff.
        let completed_committee = sidecars.leg_stages_from(before, 0);
        assert!(
            completed_committee
                .iter()
                .all(|(stage, _)| *stage == "recover"),
            "{completed_committee:?}"
        );
        let pending_committee = sidecars.leg_stages_from(before, 1);
        assert!(
            ["commit-vote", "commit-handoff"]
                .iter()
                .all(|stage| pending_committee.iter().any(|(sent, _)| sent == stage)),
            "{pending_committee:?}"
        );
        let records = sidecars.records();
        let certified = records[&(1, 0)]
            .commit
            .clone()
            .expect("leg 1 completes Commit");
        for member in 0..4 {
            assert_eq!(
                records[&(0, member)].commit.as_ref(),
                (member < holders).then_some(&completed)
            );
            assert_eq!(records[&(1, member)].commit.as_ref(), Some(&certified));
        }
    }
}

/// The QC of `phase` that one member's record holds.
fn held(
    phase: PrivateSettlementPhaseV1,
    record: &Record,
) -> Option<PrivateSettlementPhaseCertificateV1> {
    match phase {
        PrivateSettlementPhaseV1::Prepare => record.prepare.clone(),
        PrivateSettlementPhaseV1::Commit => record.commit.clone(),
    }
}

/// The step of `phase`, and the stages of its vote and its QC handoff.
fn phase_stages(phase: PrivateSettlementPhaseV1) -> (usize, &'static str, &'static str) {
    match phase {
        PrivateSettlementPhaseV1::Prepare => (PREPARE, "prepare-vote", "prepare-handoff"),
        PrivateSettlementPhaseV1::Commit => (COMMIT, "commit-vote", "commit-handoff"),
    }
}

/// Stop a run after leg 0 completed `phase` and before any leg-1 QC of the phase arrived, then
/// close leg 0's window and let one member of leg 0 report its QC only once more.
///
/// Prepare: leg 0's QC reaches members 0 to 2, and member 2 will report it only once, so two
/// honest holders remain. Commit: leg 0's orphaned QC reaches member 0 alone, which will report
/// it only once. Returns the number of leg-0 holders and leg 0's QC.
async fn withhold_a_completed_leg(
    phase: PrivateSettlementPhaseV1,
    open: &(impl Fn() -> PrivateSettlementOperation + Sync),
    sidecars: &Sidecars,
) -> (usize, PrivateSettlementPhaseCertificateV1) {
    let (step, vote, handoff) = phase_stages(phase);
    let (holders, reporter) = match phase {
        PrivateSettlementPhaseV1::Prepare => (3, 2),
        PrivateSettlementPhaseV1::Commit => (1, 0),
    };
    sidecars.cut_leg(handoff, 0, holders..4);
    sidecars.cut_leg(handoff, 1, 0..4);
    assert!(open().run(&interrupted_options()).await.is_err());
    assert!(!open().load().unwrap().unwrap().steps[step].is_done());
    let records = sidecars.records();
    let completed = held(phase, &records[&(0, 0)]).expect("leg 0 holds its QC");
    for member in 0..4 {
        assert_eq!(
            held(phase, &records[&(0, member)]).as_ref(),
            (member < holders).then_some(&completed)
        );
        assert!(held(phase, &records[&(1, member)]).is_none());
    }
    sidecars.restore();
    // The next read-only probe finds leg 0 complete (three Prepare reports; three Commit
    // answers with one QC) and leg 1 pending. Every later read of `reporter` omits leg 0's QC,
    // and leg 0's window has closed: its members reject votes and handoffs.
    sidecars
        .fickle
        .lock()
        .unwrap()
        .insert((0, reporter), (phase, 0));
    sidecars
        .closed
        .lock()
        .unwrap()
        .extend([(vote, 0), (handoff, 0)]);
    (holders, completed)
}

/// A verified settlement in which, from request number `before` on, leg 0's committee was only
/// read (for Commit: by one probe, never again) and leg 1 completed `phase` on every member.
fn assert_withheld_leg_settled(
    phase: PrivateSettlementPhaseV1,
    settled: &PrivateSettlementResult,
    (transport, sidecars, before): (&Transport, &Sidecars, usize),
    (holders, completed): (usize, &PrivateSettlementPhaseCertificateV1),
) {
    assert_eq!(
        settled
            .outcome
            .settled_receipt()
            .expect("verified settlement")
            .receipt()
            .finalized_height,
        3
    );
    assert_eq!(transport.0.lock().unwrap().submissions, 2);
    let mut completed_committee = sidecars.leg_stages_from(before, 0);
    match phase {
        // Leg 0 is neither promoted nor asked for a Prepare vote again.
        PrivateSettlementPhaseV1::Prepare => assert!(
            completed_committee
                .iter()
                .all(|(stage, _)| !["promotion", "prepare-vote"].contains(stage)),
            "{completed_committee:?}"
        ),
        // Leg 0 is read once, by the probe, and never again. The four reads are
        // concurrent, so they arrive in any order.
        PrivateSettlementPhaseV1::Commit => {
            completed_committee.sort_unstable();
            assert_eq!(
                completed_committee,
                (0..4).map(|member| ("recover", member)).collect::<Vec<_>>()
            );
        }
    }
    let records = sidecars.records();
    let certified = held(phase, &records[&(1, 0)]).expect("leg 1 completes the phase");
    for member in 0..4 {
        assert_eq!(
            held(phase, &records[&(0, member)]).as_ref(),
            (member < holders).then_some(completed)
        );
        assert_eq!(
            held(phase, &records[&(1, member)]).as_ref(),
            Some(&certified)
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn private_settlement_resume_keeps_a_leg_its_probe_verified_after_a_reporter_withholds() {
    let _files = FILE_TESTS.acquire().await.unwrap();
    for phase in [
        PrivateSettlementPhaseV1::Prepare,
        PrivateSettlementPhaseV1::Commit,
    ] {
        let (open, transport, sidecars, _) = sidecar_fixture();
        let (holders, completed) = withhold_a_completed_leg(phase, &open, &sidecars).await;
        let before = sidecars.request_count();
        let settled = match open().run(&PrivateSettlementRunOptions::default()).await {
            Ok(settled) => settled,
            Err(error) => panic!(
                "{phase:?}: the leg the probe verified must survive its reporter withholding \
                 it: {error:?}"
            ),
        };
        assert_withheld_leg_settled(
            phase,
            &settled,
            (&transport, &sidecars, before),
            (holders, &completed),
        );
    }
}

/// A public read-only recovery probes the round, and the next call on the same handle probes it
/// again, after leg 0's reporter stopped reporting it, and continues it.
async fn recover_then_run_on_one_handle(phase: PrivateSettlementPhaseV1) {
    let (open, transport, sidecars, _) = sidecar_fixture();
    let (holders, completed) = withhold_a_completed_leg(phase, &open, &sidecars).await;
    let before = sidecars.request_count();
    let operation = open();
    // The recovery finds leg 0 complete and leg 1 pending.
    let recovered = operation
        .recover(&interrupted_options())
        .await
        .expect("read-only recovery reports the phase as pending");
    assert!(recovered.outcome.is_none());
    assert!(
        sidecars
            .stages_from(before)
            .iter()
            .all(|stage| *stage == "recover"),
        "read-only recovery only reads: {:?}",
        sidecars.stages_from(before)
    );
    let settled = match operation.run(&PrivateSettlementRunOptions::default()).await {
        Ok(settled) => settled,
        Err(error) => panic!(
            "{phase:?}: run after recover on one handle must keep the leg the recovery \
             verified: {error:?}"
        ),
    };
    assert_withheld_leg_settled(
        phase,
        &settled,
        (&transport, &sidecars, before),
        (holders, &completed),
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn private_settlement_recover_then_run_on_one_handle_keeps_a_prepare_leg_it_verified() {
    let _files = FILE_TESTS.acquire().await.unwrap();
    recover_then_run_on_one_handle(PrivateSettlementPhaseV1::Prepare).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn private_settlement_recover_then_run_on_one_handle_keeps_a_commit_leg_it_verified() {
    let _files = FILE_TESTS.acquire().await.unwrap();
    recover_then_run_on_one_handle(PrivateSettlementPhaseV1::Commit).await;
}

/// A call on one handle verifies leg 0 while every leg-1 request of stage `failing` fails, and
/// a retry on the same handle, after leg 0's reporter stopped reporting it, settles.
async fn retry_after_a_sibling_failed(phase: PrivateSettlementPhaseV1, failing: &'static str) {
    let (open, transport, sidecars, _) = sidecar_fixture();
    let (holders, completed) = withhold_a_completed_leg(phase, &open, &sidecars).await;
    let before = sidecars.request_count();
    let operation = open();
    sidecars.cut_leg(failing, 1, 0..4);
    assert!(
        operation.run(&interrupted_options()).await.is_err(),
        "{phase:?}: every leg-1 {failing} request fails"
    );
    sidecars.restore();
    let settled = match operation.run(&PrivateSettlementRunOptions::default()).await {
        Ok(settled) => settled,
        Err(error) => panic!(
            "{phase:?}: a retry after leg 1's {failing} failed must keep the leg verified \
             beside it: {error:?}"
        ),
    };
    assert_withheld_leg_settled(
        phase,
        &settled,
        (&transport, &sidecars, before),
        (holders, &completed),
    );
}

// Every read of leg 1 fails: Prepare's probe finds it pending and the continuation's
// restart-safe read before its vote fails.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn private_settlement_retry_keeps_a_prepare_leg_verified_before_its_sibling_read_failed() {
    let _files = FILE_TESTS.acquire().await.unwrap();
    retry_after_a_sibling_failed(PrivateSettlementPhaseV1::Prepare, "recover").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn private_settlement_retry_keeps_a_prepare_leg_verified_before_its_sibling_vote_failed() {
    let _files = FILE_TESTS.acquire().await.unwrap();
    retry_after_a_sibling_failed(PrivateSettlementPhaseV1::Prepare, "prepare-vote").await;
}

// Every read of leg 1 fails: the Commit probe itself fails beside leg 0's accepted read.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn private_settlement_retry_keeps_a_commit_leg_verified_before_its_sibling_read_failed() {
    let _files = FILE_TESTS.acquire().await.unwrap();
    retry_after_a_sibling_failed(PrivateSettlementPhaseV1::Commit, "recover").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn private_settlement_retry_keeps_a_commit_leg_verified_before_its_sibling_vote_failed() {
    let _files = FILE_TESTS.acquire().await.unwrap();
    retry_after_a_sibling_failed(PrivateSettlementPhaseV1::Commit, "commit-vote").await;
}

#[test]
fn private_settlement_fresh_commit_collectors_repair_a_missed_prepare_handoff() {
    let _files = FILE_TESTS.blocking_acquire().unwrap();
    // The public fresh leg collector and the fresh bundle collector, before and past the
    // Prepare deadline.
    for (bundle, past_prepare_deadline) in
        [(false, false), (false, true), (true, false), (true, true)]
    {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let (open, transport, sidecars, client) = sidecar_fixture();
        // Member 3 of each committee staged and voted but missed the Prepare QC handoff; the
        // coordinator stops after Register, before any Commit vote arrives.
        sidecars.cut("prepare-handoff", 3..4);
        sidecars.cut("commit-vote", 0..4);
        let journal = runtime.block_on(async {
            assert!(open().run(&interrupted_options()).await.is_err());
            open().load().unwrap().unwrap()
        });
        assert!(journal.steps[PREPARE].is_done() && journal.steps[REGISTER].is_done());
        assert!(!journal.steps[COMMIT].is_done());
        let barrier = sidecars.request.barrier(&journal).unwrap();
        let records = sidecars.records();
        for leg in 0..2 {
            assert!(records[&(leg, 3)].prepared && records[&(leg, 3)].prepare.is_none());
        }
        // Member 3's link recovers; member 0, which holds the Prepare QC, withholds its
        // Commit vote. Only a repaired member 3 leaves three voters.
        sidecars.restore();
        sidecars.cut("commit-vote", 0..1);
        if past_prepare_deadline {
            let height = transport.0.lock().unwrap().native.latest().height();
            *sidecars.prepare_deadline.lock().unwrap() = Some(height - 1);
        }
        let endpoints = sidecars.request.0.endpoints.clone();
        let before = sidecars.request_count();
        let certificates = if bundle {
            client.commit_private_settlement_bundle_v1(&endpoints, &barrier)
        } else {
            (0..endpoints.len())
                .map(|leg| {
                    client.certify_private_settlement_commit_v1(
                        &endpoints[leg],
                        barrier.manifest.legs[leg].payload_digest,
                        &barrier,
                        &sidecars.request.0.materials[leg].committee_authority,
                    )
                })
                .collect::<eyre::Result<Vec<_>>>()
        }
        .unwrap_or_else(|error| {
            panic!(
                "fresh Commit (bundle: {bundle}, past deadline: {past_prepare_deadline}) must \
                 repair member 3: {error:#}"
            )
        });
        assert_eq!(certificates.len(), 2);
        let records = sidecars.records();
        for (leg, certificate) in certificates.iter().enumerate() {
            assert_eq!(certificate.signers_bitmap, 0b1110);
            assert_eq!(
                records[&(leg, 3)].prepare.as_ref(),
                Some(&barrier.prepare_certificates[leg]),
                "member 3 holds the registered certificate bytes"
            );
            for member in 1..4 {
                assert_eq!(records[&(leg, member)].commit.as_ref(), Some(certificate));
            }
            assert!(records[&(leg, 0)].commit.is_none(), "member 0 never voted");
            // One custody read of the committee, then only member 3 is repaired.
            let sent = sidecars.leg_stages_from(before, leg);
            let asked = |wanted: &str| {
                sent.iter()
                    .filter_map(|(stage, member)| (*stage == wanted).then_some(*member))
                    .collect::<Vec<_>>()
            };
            let mut read = asked("recover");
            read.sort_unstable();
            assert_eq!(read, vec![0, 1, 2, 3]);
            assert_eq!(asked("prepare-handoff"), vec![3]);
        }
    }
}

#[test]
fn private_settlement_prepare_recovery_reports_a_certificate_only_with_quorum_custody() {
    let (_, _, sidecars, client) = sidecar_fixture();
    let request = sidecars.request.clone();
    let certificates = request
        .materials()
        .iter()
        .map(|material| availability(material, &[0, 1, 2]))
        .collect::<Vec<_>>();
    let manifest = request.manifest_with(&certificates).unwrap();
    let certificate = phase_certificates(
        &request,
        &manifest,
        PrivateSettlementPhaseV1::Prepare,
        private_settlement_reserved_prepared_digest_v1(),
    )
    .remove(0);
    let material = &request.0.materials[0];
    for holders in 0..=4 {
        for member in 0..4 {
            sidecars.seed(
                0,
                member,
                Record {
                    manifest: Some(manifest.clone()),
                    prepared: true,
                    prepare: (member < holders).then(|| certificate.clone()),
                    ..Record::default()
                },
            );
        }
        let recovered = client
            .recover_private_settlement_prepare_certificate_v1(
                &request.0.endpoints[0],
                &manifest,
                material.payload_digest().unwrap(),
                &material.committee_authority,
            )
            .expect("four bound replies");
        assert_eq!(
            recovered.is_some(),
            holders >= 3,
            "{holders} holders: a genuine QC alone is not quorum custody"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn private_settlement_carried_prepare_leg_still_meets_the_register_window_at_signing() {
    let _files = FILE_TESTS.acquire().await.unwrap();
    // Admission's continuation reservation for this fixture's Register, read from a settlement
    // of the same request over an independent fixture: carrier sizes do not depend on the run.
    let reserved = {
        let (open, _, _, sponsor) = sidecar_fixture();
        open()
            .run(&PrivateSettlementRunOptions::default())
            .await
            .expect("a healthy committee settles");
        let operation = open();
        let barrier = operation
            .driver
            .request
            .barrier(&operation.load().unwrap().unwrap())
            .unwrap();
        let register = sponsor
            .build_private_settlement_prepare_registration_request_v1(
                &barrier,
                PRIVATE_SETTLEMENT_MAX_RECEIPT_BYTES_V1 as u64,
            )
            .unwrap();
        iroha_data_model::nexus::private_settlement_required_continuation_bytes_v1(
            &register.transaction,
            &iroha_data_model::isi::private_settlement::RegisterAtomicPrivateSettlementPrepareV1::new(barrier.clone()),
        )
        .unwrap()
    };
    // One coordinator over the fixture's committees and chain, reopened from its own stores
    // with a governed Register limit chosen at each open (zero: the request's own limit).
    let (fixture, transport, sidecars, sponsor) = sidecar_fixture();
    let request = fixture().driver.request.clone();
    let verifier = transport.0.lock().unwrap().native.verifier();
    let dir = tempfile::tempdir().unwrap();
    let register_limit = std::sync::atomic::AtomicU64::new(0);
    let open = || {
        let request = match register_limit.load(Ordering::SeqCst) {
            0 => request.clone(),
            limit => PrivateSettlementRequest::with_register_limit(
                request.materials().to_vec(),
                request.0.endpoints.clone(),
                request.0.max_carrier_bytes,
                limit,
            )
            .unwrap(),
        };
        sponsor
            .account_client()
            .unwrap()
            .private_settlement(
                request,
                Arc::new(FileWorkflowStorage::open_or_create(dir.path().join("journal")).unwrap()),
                Arc::new(
                    FilePrivateSettlementFinality::open(
                        dir.path().join("finality"),
                        &[57; 32],
                        2 << 20,
                    )
                    .unwrap(),
                ),
                verifier.clone(),
            )
            .unwrap()
    };
    // The Expired walk reads every height up to the tip; allow all of them in one call.
    let options = PrivateSettlementRunOptions {
        max_finality_proof_reads: 512,
        ..interrupted_options()
    };
    // As in the carried-leg resume test: leg 0's Prepare QC reaches members 0 to 2 and
    // member 2 will report it only once; no leg-1 Prepare QC arrives before the stop.
    sidecars.cut_leg("prepare-handoff", 0, 3..4);
    sidecars.cut_leg("prepare-handoff", 1, 0..4);
    assert!(open().run(&options).await.is_err());
    assert!(!open().load().unwrap().unwrap().steps[PREPARE].is_done());
    sidecars.restore();
    sidecars
        .fickle
        .lock()
        .unwrap()
        .insert((0, 2), (PrivateSettlementPhaseV1::Prepare, 0));
    sidecars
        .closed
        .lock()
        .unwrap()
        .extend([("prepare-vote", 0), ("prepare-handoff", 0)]);
    // The resume's probe verifies leg 0 and carries it; only leg 1 is promoted and voted.
    // Prepare completes and Register is built and journaled while the window is open, but
    // one byte below the reservation its signed bytes are refused, so it stays ReadyToSign.
    register_limit.store(reserved - 1, Ordering::SeqCst);
    let before = sidecars.request_count();
    assert!(open().run(&options).await.is_err());
    let completed_committee = sidecars.leg_stages_from(before, 0);
    assert!(
        completed_committee
            .iter()
            .all(|(stage, _)| !["promotion", "prepare-vote"].contains(stage)),
        "{completed_committee:?}"
    );
    let ready = || {
        let journal = open().load().unwrap().unwrap();
        assert!(journal.steps[PREPARE].is_done());
        journal.steps[REGISTER].transaction.clone().unwrap()
    };
    let register = ready();
    assert!(register.unsigned_payload.is_some());
    assert!(register.current_identity().is_none());
    assert!(register.signed_transaction.is_none());
    let payload = register.unsigned_payload;
    // The wallet authenticates `expiry - 1`; the size no longer refuses.
    let expiry = request.manifest().expiry_height;
    let expired = PrivateSettlementAbortReasonV1::Expired;
    register_limit.store(0, Ordering::SeqCst);
    advance_tip(&transport, expiry - 1);
    assert!(open().abort(expired, &options).await.is_err());
    assert!(open().active_abort().unwrap().is_none());
    // Resuming the journaled Register signs nothing.
    assert!(open().run(&options).await.is_err());
    let register = ready();
    assert_eq!(register.unsigned_payload, payload);
    assert!(register.current_identity().is_none());
    assert!(register.signed_transaction.is_none());
    assert_eq!(transport.0.lock().unwrap().submissions, 0);
    // Strictly past expiry the Expired close-out is signed, submitted once and verified.
    advance_tip(&transport, expiry + 1);
    let result = open().abort(expired, &options).await.unwrap();
    let receipt = result.outcome.abort_receipt().unwrap();
    assert_eq!(receipt.receipt().reason, expired);
    assert_eq!(receipt.receipt().finalized_height, expiry + 2);
    assert_eq!(transport.0.lock().unwrap().submissions, 1);
}

/// Options of a call that waits for an independent audit: a 20 s observation timeout and a
/// 100 ms poll interval, set through the workflow options alone.
fn audit_wait_options() -> PrivateSettlementRunOptions {
    let mut options = PrivateSettlementRunOptions::default();
    options.workflow.observation_timeout = Duration::from_secs(20);
    options.workflow.poll_interval = Duration::from_millis(100);
    options
}

/// The counted path. On a first start the committees acknowledge this journal's promotion at
/// `Collecting`, and their auditors approve 650 ms later on the operation's workflow clock;
/// until then every member refuses a Prepare vote with the uniform phase rejection. One call
/// waits for the approval within its observation window and settles. Each member receives
/// exactly one promotion, before its single Prepare vote request, and no Prepare vote is asked
/// for before the approval.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn private_settlement_waits_for_an_audit_approved_after_promotion_and_settles_in_one_call() {
    let _files = FILE_TESTS.acquire().await.unwrap();
    let scripted = ScriptedCommit::instantaneous();
    let (open, transport, sidecars) = scripted.fixture();
    sidecars.audit_at(scripted.clone(), scripted.now_unix_ms() + 650);
    let operation = open();
    assert!(operation.load().unwrap().is_none(), "a first start");
    // The one call.
    let settled = match operation.run(&audit_wait_options()).await {
        Ok(settled) => settled,
        Err(error) => {
            panic!("an audit approved after promotion must not end the call: {error:?}")
        }
    };
    settled
        .outcome
        .settled_receipt()
        .expect("verified settlement");
    // Register and Finalize only: no other carrier, and no Abort.
    assert_eq!(transport.0.lock().unwrap().submissions, 2);
    assert!(operation.active_abort().unwrap().is_none());
    // The waiting passes ran every 100 ms until the approval at 650 ms.
    assert_eq!(scripted.slept.lock().unwrap()[..7], [100; 7]);
    let requests = sidecars.requests.lock().unwrap().clone();
    // No Prepare vote before the seventh wait, which ends at the approval.
    let approved = scripted.marks.lock().unwrap()[6];
    assert!(
        requests[..approved]
            .iter()
            .all(|(stage, _, _)| *stage != "prepare-vote"),
        "a Prepare vote was asked for before the approval"
    );
    for leg in 0..2 {
        for member in 0..4 {
            let sent = |stage: &str| {
                requests
                    .iter()
                    .filter(|request| **request == (stage, leg, member))
                    .count()
            };
            let first = |stage: &str| {
                requests
                    .iter()
                    .position(|request| *request == (stage, leg, member))
                    .unwrap_or_else(|| panic!("no {stage} for leg {leg} member {member}"))
            };
            assert_eq!(sent("promotion"), 1, "leg {leg} member {member}");
            assert_eq!(sent("prepare-vote"), 1, "leg {leg} member {member}");
            assert!(first("promotion") < first("prepare-vote"));
        }
    }
}

/// The Prepare audit wait passes at `prepare_audit_poll_interval` when it is set and at the
/// workflow `poll_interval` when it is not, within the same observation timeout. A waiting
/// pass uploads nothing and asks for no vote; when the window ends the call returns the
/// round's `RoundPending` with the journal's Prepare round still waiting.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn private_settlement_prepare_audit_wait_polls_at_its_own_interval_or_the_workflow_one() {
    let _files = FILE_TESTS.acquire().await.unwrap();
    for (own, slept) in [
        (None, vec![250; 4]),
        (Some(Duration::from_millis(100)), vec![100; 10]),
    ] {
        let scripted = ScriptedCommit::instantaneous();
        let (open, transport, sidecars) = scripted.fixture();
        sidecars.audit_at(scripted.clone(), u64::MAX);
        let mut options = PrivateSettlementRunOptions::default();
        options.workflow.observation_timeout = Duration::from_secs(1);
        options.workflow.poll_interval = Duration::from_millis(250);
        options.prepare_audit_poll_interval = own;
        assert_eq!(
            options.prepare_audit_interval(),
            own.unwrap_or(Duration::from_millis(250))
        );
        let error = open()
            .run(&options)
            .await
            .expect_err("an audit that never completes ends the window");
        assert!(
            matches!(
                &error,
                PrivateSettlementError::Workflow(error)
                    if error.code == WorkflowErrorCode::RoundPending
                        && error.step_index == u32::try_from(PREPARE).ok()
            ),
            "{error:?}"
        );
        assert_eq!(*scripted.slept.lock().unwrap(), slept, "{own:?}");
        // Only the first start promoted, once to every member of both legs.
        let stages = sidecars.stages_from(0);
        assert_eq!(
            stages.iter().filter(|stage| **stage == "promotion").count(),
            8
        );
        assert!(!stages.contains(&"prepare-vote"));
        // Nothing financial moved: no Abort, no carrier, no Register attempt, and the Prepare
        // round waits with no failure.
        assert_first_round_still_pending(&open(), &transport, 0);
        assert_eq!(
            prepare_state(&open()),
            crate::workflow::RoundStateV1::RoundWaiting
        );
    }
}

/// Three members of a pending committee report terminal custody to a waiting round's status
/// read: the call ends with the protocol error `private-settlement committee reported terminal
/// custody`, before any promotion or vote request. Besides the engine's usual re-record of the
/// round as waiting before the continuation pass, nothing is journaled: no failure, no abort,
/// and the Prepare round stays waiting.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn private_settlement_prepare_audit_wait_ends_on_terminal_custody_without_a_vote() {
    let _files = FILE_TESTS.acquire().await.unwrap();
    let scripted = ScriptedCommit::instantaneous();
    let (open, transport, sidecars) = scripted.fixture();
    sidecars.audit_at(scripted.clone(), u64::MAX);
    let mut options = PrivateSettlementRunOptions::default();
    options.workflow.observation_timeout = Duration::from_secs(1);
    options.workflow.poll_interval = Duration::from_millis(250);
    let error = open()
        .run(&options)
        .await
        .expect_err("an audit that never completes ends the window");
    assert!(
        matches!(
            &error,
            PrivateSettlementError::Workflow(error)
                if error.code == WorkflowErrorCode::RoundPending
        ),
        "{error:?}"
    );
    let waiting = open().load().unwrap().unwrap();
    sidecars
        .terminal
        .lock()
        .unwrap()
        .extend([(0, 0), (0, 1), (0, 2)]);
    let before = sidecars.request_count();
    let error = open()
        .run(&options)
        .await
        .expect_err("terminal custody ends the call");
    let PrivateSettlementError::Protocol(cause) = &error else {
        panic!("terminal custody is a protocol error: {error:?}");
    };
    assert_eq!(
        cause.to_string(),
        "private-settlement committee reported terminal custody"
    );
    let stages = sidecars.stages_from(before);
    assert!(
        !stages.is_empty() && stages.iter().all(|stage| *stage == "recover"),
        "only the probe and the status read reach the committees: {stages:?}"
    );
    assert_eq!(transport.0.lock().unwrap().submissions, 0);
    let journal = open().load().unwrap().unwrap();
    assert_eq!(journal.steps, waiting.steps);
    assert_eq!(journal.status, waiting.status);
    assert_eq!(journal.sequence, waiting.sequence + 1);
    let round = journal.steps[PREPARE].round.as_ref().unwrap();
    assert_eq!(round.state, crate::workflow::RoundStateV1::RoundWaiting);
    assert!(round.failure.is_none());
}

/// Options of a call that waits `timeout` milliseconds for an independent audit, passing every
/// `interval` milliseconds.
fn audit_options(timeout: u64, interval: u64) -> PrivateSettlementRunOptions {
    let mut options = PrivateSettlementRunOptions::default();
    options.workflow.observation_timeout = Duration::from_millis(timeout);
    options.workflow.poll_interval = Duration::from_millis(interval);
    options
}

/// One call on `operation`: its result and the numbers of the committee requests it sent.
async fn audit_call(
    operation: &PrivateSettlementOperation,
    sidecars: &Sidecars,
    options: &PrivateSettlementRunOptions,
) -> (
    std::result::Result<PrivateSettlementResult, PrivateSettlementError>,
    std::ops::Range<usize>,
) {
    let first = sidecars.request_count();
    let result = operation.run(options).await;
    (result, first..sidecars.request_count())
}

/// The call ended its audit wait with the Prepare round's `RoundPending`.
fn assert_round_pending(
    result: &std::result::Result<PrivateSettlementResult, PrivateSettlementError>,
) {
    assert!(
        matches!(
            result,
            Err(PrivateSettlementError::Workflow(error))
                if error.code == WorkflowErrorCode::RoundPending
                    && error.step_index == u32::try_from(PREPARE).ok()
        ),
        "{result:?}"
    );
}

/// The message of a call's protocol error.
fn protocol_error(
    result: &std::result::Result<PrivateSettlementResult, PrivateSettlementError>,
) -> String {
    match result {
        Err(PrivateSettlementError::Protocol(cause)) => cause.to_string(),
        other => panic!("a protocol error, not {other:?}"),
    }
}

/// Member `member` of leg 0 holds the leg's record under another valid availability certificate
/// (signers 1, 2 and 3), as another authorized coordinator promoted it: it refuses this
/// journal's promotion and Prepare vote, and its status row names no certificate.
fn hold_under_another_certificate(sidecars: &Sidecars, member: usize) {
    let request = &sidecars.request;
    let other = [
        super::super::tests::availability(&request.0.materials[0], &[1, 2, 3]),
        super::super::tests::availability(&request.0.materials[1], &[0, 1, 2]),
    ];
    sidecars.seed(
        0,
        member,
        Record {
            manifest: Some(request.manifest_with(&other).unwrap()),
            ..Record::default()
        },
    );
}

/// Nothing financial moved in a call that resumed the round recorded in `before`: the original
/// journal equals `before` but for the engine's re-record of the waiting round at each pass (its
/// sequence and update time), no Abort is selected, no carrier was submitted beyond
/// `submissions`, and Prepare is still pending in a waiting round with no failure.
fn assert_nothing_moved(
    open: &impl Fn() -> PrivateSettlementOperation,
    transport: &Transport,
    before: &WorkflowJournalV1,
    submissions: usize,
) {
    let operation = open();
    let mut after = operation.load().unwrap().unwrap();
    assert!(after.sequence >= before.sequence);
    after.sequence = before.sequence;
    after.updated_at_ms = before.updated_at_ms;
    assert_eq!(
        after.encode_record().unwrap(),
        before.encode_record().unwrap(),
        "the journal changed beyond the waiting round's re-record"
    );
    assert_first_round_still_pending(&operation, transport, submissions);
    assert_eq!(
        prepare_state(&operation),
        crate::workflow::RoundStateV1::RoundWaiting
    );
}

/// No Abort is selected, no carrier was submitted beyond `submissions`, Register has no
/// attempt, and the Prepare round is pending with no failure.
fn assert_first_round_still_pending(
    operation: &PrivateSettlementOperation,
    transport: &Transport,
    submissions: usize,
) {
    assert!(
        operation.active_abort().unwrap().is_none(),
        "an Abort was selected"
    );
    assert_eq!(transport.0.lock().unwrap().submissions, submissions);
    let journal = operation.load().unwrap().unwrap();
    assert!(journal.steps[AVAILABILITY].is_done());
    assert!(!journal.steps[PREPARE].is_done());
    let round = journal.steps[PREPARE].round.as_ref().unwrap();
    assert!(round.failure.is_none() && round.transcript.is_none());
    assert!(
        journal.steps[REGISTER]
            .transaction
            .as_ref()
            .is_none_or(|register| register.attempts.is_empty())
    );
}

/// Requests of `stage` among `requests` of a call, per leg.
fn per_leg(sidecars: &Sidecars, requests: &std::ops::Range<usize>, stage: &str) -> [usize; 2] {
    let sent = sidecars.requests.lock().unwrap()[requests.clone()].to_vec();
    [0, 1].map(|leg| {
        sent.iter()
            .filter(|(sent, sent_leg, _)| *sent == stage && *sent_leg == leg)
            .count()
    })
}

/// B1, same leg. Every member was promoted in the first call. Then member 3 of leg 0 holds the
/// record under another certificate and members 1 and 2 are unreachable: the second call's
/// whole-committee promotion of leg 0 falls short with member 3's 409, and the call ends with that
/// promotion error. The 409 is applied before the error is returned: in the third call member 3's
/// `Audited` status row does not count, so two counted members at the threshold ask for no vote;
/// the call's first pass challenges member 3 once, which refuses with 409 again and is not
/// rehydrated.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn private_settlement_audit_wait_never_counts_a_member_that_refused_a_promotion_that_fell_short()
 {
    let _files = FILE_TESTS.acquire().await.unwrap();
    let scripted = ScriptedCommit::instantaneous();
    let (open, transport, sidecars) = scripted.fixture();
    sidecars.audit_at(scripted.clone(), u64::MAX);
    let options = audit_options(500, 100);
    let operation = open();
    let (first, _) = audit_call(&operation, &sidecars, &options).await;
    assert_round_pending(&first);
    let before = open().load().unwrap().unwrap();

    hold_under_another_certificate(&sidecars, 3);
    for stage in ["recover", "promotion", "availability"] {
        sidecars.cut_leg(stage, 0, 1..3);
    }
    let (second, requests) = audit_call(&operation, &sidecars, &options).await;
    assert!(
        protocol_error(&second).contains("acknowledgements unavailable (1/3)"),
        "{second:?}"
    );
    assert_eq!(sidecars.sent_from(requests.start, "promotion", 0, 3), 2);
    assert_nothing_moved(&open, &transport, &before, 0);

    sidecars.restore();
    sidecars.audit_members(
        PrivateSettlementLifecycleDtoV1::Audited,
        [(0, 0), (0, 1), (0, 3), (1, 0), (1, 1), (1, 2), (1, 3)],
    );
    let (third, requests) = audit_call(&operation, &sidecars, &options).await;
    assert_eq!(
        per_leg(&sidecars, &requests, "prepare-vote"),
        [0, 0],
        "member 3's status row counted after its 409 was lost"
    );
    assert_round_pending(&third);
    assert_eq!(per_leg(&sidecars, &requests, "promotion"), [1, 0]);
    assert_eq!(sidecars.sent_from(requests.start, "promotion", 0, 3), 1);
    assert_eq!(per_leg(&sidecars, &requests, "availability"), [0, 0]);
    assert_nothing_moved(&open, &transport, &before, 0);
}

/// B1, sibling. Every member was promoted in the first call. Then member 3 of leg 0 holds the
/// record under another certificate and members 1 and 2 of leg 0 do not answer status reads,
/// while members 1 to 3 of leg 1 are unreachable. The second call promotes both legs' whole
/// committees: leg 0's promotion completes with member 3's 409 while leg 1's falls short and
/// decides the error. Leg 0's 409 is still applied: in the third call member 3's `Audited` status
/// row does not count and no vote is asked for.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn private_settlement_audit_wait_never_counts_a_member_that_refused_beside_a_sibling_that_fell_short()
 {
    let _files = FILE_TESTS.acquire().await.unwrap();
    let scripted = ScriptedCommit::instantaneous();
    let (open, transport, sidecars) = scripted.fixture();
    sidecars.audit_at(scripted.clone(), u64::MAX);
    let options = audit_options(500, 100);
    let operation = open();
    let (first, _) = audit_call(&operation, &sidecars, &options).await;
    assert_round_pending(&first);
    let before = open().load().unwrap().unwrap();

    hold_under_another_certificate(&sidecars, 3);
    sidecars.cut_leg("recover", 0, 1..3);
    for stage in ["recover", "promotion", "availability"] {
        sidecars.cut_leg(stage, 1, 1..4);
    }
    let (second, requests) = audit_call(&operation, &sidecars, &options).await;
    assert!(
        protocol_error(&second).contains("acknowledgements unavailable (1/3)"),
        "{second:?}"
    );
    assert_eq!(
        sidecars.sent_from(requests.start, "promotion", 0, 3),
        1,
        "leg 0's promotion completed without rehydration"
    );
    assert_nothing_moved(&open, &transport, &before, 0);

    sidecars.restore();
    sidecars.audit_members(
        PrivateSettlementLifecycleDtoV1::Audited,
        [(0, 0), (0, 1), (0, 3), (1, 0), (1, 1), (1, 2), (1, 3)],
    );
    let (third, requests) = audit_call(&operation, &sidecars, &options).await;
    assert_eq!(
        per_leg(&sidecars, &requests, "prepare-vote"),
        [0, 0],
        "member 3's status row counted after the sibling's failure dropped its 409"
    );
    assert_round_pending(&third);
    assert_nothing_moved(&open, &transport, &before, 0);
}

/// B2, continuation. Three members of leg 0 report terminal custody while only two members of
/// leg 1 answer the status read. In the same process and in a new one the call ends with the
/// terminal-custody error before any upload or vote.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn private_settlement_audit_wait_ends_on_one_leg_s_terminal_rows_before_uploading_for_a_short_sibling()
 {
    let _files = FILE_TESTS.acquire().await.unwrap();
    let scripted = ScriptedCommit::instantaneous();
    let (open, transport, sidecars) = scripted.fixture();
    sidecars.audit_at(scripted.clone(), u64::MAX);
    let options = audit_options(500, 100);
    let operation = open();
    let (first, _) = audit_call(&operation, &sidecars, &options).await;
    assert_round_pending(&first);
    let before = open().load().unwrap().unwrap();

    sidecars
        .terminal
        .lock()
        .unwrap()
        .extend([(0, 0), (0, 1), (0, 2)]);
    sidecars.cut_leg("recover", 1, 2..4);
    for operation in [operation, open()] {
        let (result, requests) = audit_call(&operation, &sidecars, &options).await;
        assert_eq!(
            protocol_error(&result),
            "private-settlement committee reported terminal custody"
        );
        assert_eq!(per_leg(&sidecars, &requests, "promotion"), [0, 0]);
        assert_eq!(per_leg(&sidecars, &requests, "prepare-vote"), [0, 0]);
        assert_nothing_moved(&open, &transport, &before, 0);
    }
}

/// B2, first start. Three members of leg 0 acknowledge the first start's promotion with terminal
/// custody while leg 1's promotion falls short: the call ends with the terminal-custody error,
/// not the promotion error, and asks for no vote.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn private_settlement_first_start_returns_terminal_acknowledgements_over_a_sibling_s_promotion_error()
 {
    let _files = FILE_TESTS.acquire().await.unwrap();
    let scripted = ScriptedCommit::instantaneous();
    let (open, transport, sidecars) = scripted.fixture();
    sidecars
        .terminal
        .lock()
        .unwrap()
        .extend([(0, 0), (0, 1), (0, 2)]);
    sidecars.cut_leg("promotion", 1, 1..4);
    let operation = open();
    assert!(operation.load().unwrap().is_none(), "a first start");
    let (result, requests) = audit_call(&operation, &sidecars, &audit_options(500, 100)).await;
    assert_eq!(
        protocol_error(&result),
        "private-settlement committee reported terminal custody"
    );
    assert_eq!(per_leg(&sidecars, &requests, "prepare-vote"), [0, 0]);
    assert_first_round_still_pending(&operation, &transport, 0);
    assert_eq!(
        prepare_state(&operation),
        crate::workflow::RoundStateV1::RoundStarted
    );
}

/// B3, progress with one missing member. Members 0 and 1 of leg 0 are `Audited` on the journal's
/// certificate, member 3 is `Collecting` under another certificate, and member 2 holds only
/// provisional material: the first start's promotion never reached it, so that call failed short
/// of quorum. A later call, in a new process or in the same process (`new_process`), promotes leg
/// 0's whole committee in its first pass, member 2 stores the record, and once its auditor
/// approves the three bound members vote and the call settles.
async fn a_missing_member_beside_a_conflicted_one_is_promoted_and_the_call_settles(
    new_process: bool,
) {
    let scripted = ScriptedCommit::instantaneous();
    let (open, transport, sidecars) = scripted.fixture();
    sidecars.audit_members(
        PrivateSettlementLifecycleDtoV1::Audited,
        [(0, 0), (0, 1), (1, 0), (1, 1), (1, 2), (1, 3)],
    );
    sidecars.audit_members(PrivateSettlementLifecycleDtoV1::Collecting, [(0, 3)]);
    hold_under_another_certificate(&sidecars, 3);
    sidecars.cut_leg("promotion", 0, 2..3);
    let first_process = open();
    let (first, _) = audit_call(&first_process, &sidecars, &audit_options(500, 100)).await;
    assert!(
        protocol_error(&first).contains("acknowledgements unavailable (2/3)"),
        "{first:?}"
    );
    assert_first_round_still_pending(&first_process, &transport, 0);
    assert!(sidecars.records()[&(0, 2)].manifest.is_none());

    sidecars.restore();
    sidecars.audit_at(scripted.clone(), scripted.now_unix_ms() + 300);
    let operation = if new_process { open() } else { first_process };
    let (settled, requests) = audit_call(&operation, &sidecars, &audit_options(2_000, 50)).await;
    let settled = settled.unwrap_or_else(|error| {
        panic!("new process {new_process}: the missing member must be promoted: {error:?}")
    });
    settled
        .outcome
        .settled_receipt()
        .expect("verified settlement");
    assert_eq!(transport.0.lock().unwrap().submissions, 2);
    assert!(sidecars.records()[&(0, 2)].manifest.is_some());
    for member in 0..3 {
        assert_eq!(
            sidecars.sent_from(requests.start, "prepare-vote", 0, member),
            1
        );
    }
    let qc = sidecars.records()[&(0, 0)].prepare.clone().unwrap();
    assert_eq!(qc.signers_bitmap, 0b0111, "member 3 never signs");
}

/// B3, progress with one missing member, in a new process.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn private_settlement_audit_wait_promotes_a_missing_member_beside_a_conflicted_one_in_a_new_process()
 {
    let _files = FILE_TESTS.acquire().await.unwrap();
    a_missing_member_beside_a_conflicted_one_is_promoted_and_the_call_settles(true).await;
}

/// B3, progress with one missing member, in the same process after the failed call.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn private_settlement_audit_wait_promotes_a_missing_member_beside_a_conflicted_one_after_a_failed_call()
 {
    let _files = FILE_TESTS.acquire().await.unwrap();
    a_missing_member_beside_a_conflicted_one_is_promoted_and_the_call_settles(false).await;
}

/// B3, no progress, fewer than three status answers. Members 2 and 3 of leg 0 never answer the
/// status read; member 3 holds the record under another certificate, member 2 is never audited.
/// Over many passes and several calls, in one process and in a new one, no vote is asked for and
/// each call sends leg 0 exactly two whole-committee promotions (none needs rehydration) and leg
/// 1 only its first pass's promotion in a call where it is not yet bound.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn private_settlement_audit_wait_bounds_whole_promotions_while_fewer_than_three_members_answer_status()
 {
    let _files = FILE_TESTS.acquire().await.unwrap();
    let scripted = ScriptedCommit::instantaneous();
    let (open, transport, sidecars) = scripted.fixture();
    sidecars.audit_at(scripted.clone(), u64::MAX);
    sidecars.audit_members(
        PrivateSettlementLifecycleDtoV1::Audited,
        [(0, 0), (0, 1), (1, 0), (1, 1), (1, 2), (1, 3)],
    );
    hold_under_another_certificate(&sidecars, 3);
    sidecars.cut_leg("recover", 0, 2..4);
    let options = audit_options(500, 10);
    let first_process = open();
    let new_process = open();
    let mut before = None;
    // Two calls in the first process, then one in a new process.
    for call in 0..3 {
        let operation = if call < 2 {
            &first_process
        } else {
            &new_process
        };
        let (result, requests) = audit_call(operation, &sidecars, &options).await;
        assert_round_pending(&result);
        assert!(
            scripted.marks.lock().unwrap().len() >= 40 * (call + 1),
            "many passes"
        );
        // Leg 1 is promoted only in the first pass of a call where it is not yet bound.
        let leg1 = if call == 1 { 0 } else { 4 };
        assert_eq!(
            per_leg(&sidecars, &requests, "promotion"),
            [8, leg1],
            "call {call}: whole-committee promotions repeated past the bound"
        );
        // Only the first call's availability phase asks for shares: no promotion rehydrates.
        let shares = if call == 0 { 4 } else { 0 };
        assert_eq!(
            per_leg(&sidecars, &requests, "availability"),
            [shares, shares]
        );
        assert_eq!(per_leg(&sidecars, &requests, "prepare-vote"), [0, 0]);
        match &before {
            None => {
                assert_first_round_still_pending(&open(), &transport, 0);
                before = Some(open().load().unwrap().unwrap());
            }
            Some(before) => assert_nothing_moved(&open, &transport, before, 0),
        }
    }
}

/// B3, no progress, an unbound member whose uploads fail. A first process promoted every member;
/// member 2 of leg 0 is never audited. Member 3 of leg 0 then reports `Audited` but none of its
/// uploads arrives, so a new process never binds it, and members 0 and 1 alone are at the
/// threshold. Over many passes the new process sends member 3 one upload in its first call's
/// whole-committee promotion, which needs no rehydration, and in the first pass of its next call
/// one challenge and its one rehydration (an availability request, which it answers, and one
/// more upload), and asks for no vote.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn private_settlement_audit_wait_bounds_uploads_to_an_unbound_member_whose_uploads_fail() {
    let _files = FILE_TESTS.acquire().await.unwrap();
    let scripted = ScriptedCommit::instantaneous();
    let (open, transport, sidecars) = scripted.fixture();
    sidecars.audit_at(scripted.clone(), u64::MAX);
    sidecars.audit_members(
        PrivateSettlementLifecycleDtoV1::Audited,
        [(0, 0), (0, 1), (1, 0), (1, 1), (1, 2), (1, 3)],
    );
    let options = audit_options(500, 10);
    let (first, _) = audit_call(&open(), &sidecars, &options).await;
    assert_round_pending(&first);
    let before = open().load().unwrap().unwrap();

    sidecars.audit_members(PrivateSettlementLifecycleDtoV1::Audited, [(0, 3)]);
    sidecars.cut_leg("promotion", 0, 3..4);
    let operation = open();
    for (call, member3, leg0, leg1, shares) in [(0, 1, 4, 4, 0), (1, 2, 2, 0, 1)] {
        let (result, requests) = audit_call(&operation, &sidecars, &options).await;
        assert_round_pending(&result);
        assert_eq!(
            sidecars.sent_from(requests.start, "promotion", 0, 3),
            member3,
            "call {call}: the unbound member's failing upload repeated past the bound"
        );
        assert_eq!(
            sidecars.sent_from(requests.start, "availability", 0, 3),
            shares,
            "call {call}: the unbound member's rehydration repeated past the bound"
        );
        assert_eq!(per_leg(&sidecars, &requests, "availability"), [shares, 0]);
        assert_eq!(per_leg(&sidecars, &requests, "promotion"), [leg0, leg1]);
        assert_eq!(per_leg(&sidecars, &requests, "prepare-vote"), [0, 0]);
        assert_nothing_moved(&open, &transport, &before, 0);
    }
}

/// B3, stable upload counts during a normal audit delay, at a 10 ms pass interval. With
/// `continuing` false a first start promotes every member before its first wait and never again;
/// with it true a first process waited 300 ms in its own call, and a new process continuing the
/// round promotes every member in its first pass, before its first wait, and never again. Each
/// settles once the auditors approve, with one Prepare vote request per member.
async fn a_normal_audit_delay_sees_uploads_only_in_the_first_pass(continuing: bool) {
    let mut options = audit_options(5_000, 250);
    options.prepare_audit_poll_interval = Some(Duration::from_millis(10));
    let scripted = ScriptedCommit::instantaneous();
    let (open, transport, sidecars) = scripted.fixture();
    sidecars.audit_at(scripted.clone(), scripted.now_unix_ms() + 700);
    if continuing {
        let mut first = audit_options(300, 250);
        first.prepare_audit_poll_interval = Some(Duration::from_millis(10));
        assert_round_pending(&audit_call(&open(), &sidecars, &first).await.0);
    }
    let marks = scripted.marks.lock().unwrap().len();
    let (settled, requests) = audit_call(&open(), &sidecars, &options).await;
    settled
        .unwrap_or_else(|error| panic!("continuing {continuing}: {error:?}"))
        .outcome
        .settled_receipt()
        .expect("verified settlement");
    assert_eq!(transport.0.lock().unwrap().submissions, 2);
    let first_wait = scripted.marks.lock().unwrap()[marks];
    let sent = sidecars.requests.lock().unwrap().clone();
    let promotions = (requests.start..requests.end)
        .filter(|index| sent[*index].0 == "promotion")
        .collect::<Vec<_>>();
    assert_eq!(promotions.len(), 8, "continuing {continuing}");
    assert!(
        promotions.iter().all(|index| *index < first_wait),
        "continuing {continuing}: every promotion precedes the call's first wait: \
         {promotions:?}, first wait after request {first_wait}"
    );
    assert!(
        scripted.marks.lock().unwrap().len() - marks >= 30,
        "continuing {continuing}: many waiting passes"
    );
    assert_eq!(per_leg(&sidecars, &requests, "prepare-vote"), [4, 4]);
}

/// B3, stable upload counts during a normal audit delay after a first start.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn private_settlement_audit_wait_uploads_nothing_after_a_first_start_during_a_normal_audit_delay()
 {
    let _files = FILE_TESTS.acquire().await.unwrap();
    a_normal_audit_delay_sees_uploads_only_in_the_first_pass(false).await;
}

/// B3, stable upload counts during a normal audit delay in a new process after its first pass.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn private_settlement_audit_wait_uploads_nothing_after_a_new_process_s_first_pass_during_a_normal_audit_delay()
 {
    let _files = FILE_TESTS.acquire().await.unwrap();
    a_normal_audit_delay_sees_uploads_only_in_the_first_pass(true).await;
}

/// Follow-up coverage, within-call recovery. After the first start, members 2 and 3 of leg 0
/// lose their records during the wait: leg 0 falls below three counted members, the same call
/// promotes leg 0's whole committee again and rehydrates the two members, and once the auditors
/// approve the call settles. Leg 1 keeps its bound members and is not promoted again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn private_settlement_audit_wait_restores_members_that_lost_their_records_within_the_call() {
    let _files = FILE_TESTS.acquire().await.unwrap();
    let scripted = ScriptedCommit::instantaneous();
    let (open, transport, sidecars) = scripted.fixture();
    let now = scripted.now_unix_ms();
    sidecars.audit_at(scripted.clone(), now + 600);
    *sidecars.lose_at.lock().unwrap() = Some((scripted.clone(), now + 200, vec![(0, 2), (0, 3)]));
    let (settled, requests) = audit_call(&open(), &sidecars, &audit_options(5_000, 50)).await;
    settled
        .unwrap_or_else(|error| panic!("lost records must be restored in the call: {error:?}"))
        .outcome
        .settled_receipt()
        .expect("verified settlement");
    assert_eq!(transport.0.lock().unwrap().submissions, 2);
    for member in 0..4 {
        let expected = if member < 2 { 2 } else { 3 };
        assert_eq!(
            sidecars.sent_from(requests.start, "promotion", 0, member),
            expected,
            "leg 0 member {member}"
        );
        assert_eq!(
            sidecars.sent_from(requests.start, "promotion", 1, member),
            1
        );
        assert_eq!(
            sidecars.sent_from(requests.start, "prepare-vote", 0, member),
            1
        );
    }
}

/// Follow-up coverage, first-start readiness. Every member acknowledges the first start's
/// promotion at the audit threshold: the same pass asks for the votes, and the call settles
/// without ever waiting for the audit.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn private_settlement_first_start_at_the_threshold_votes_in_its_first_pass_without_sleeping()
{
    let _files = FILE_TESTS.acquire().await.unwrap();
    let scripted = ScriptedCommit::instantaneous();
    let (open, transport, sidecars) = scripted.fixture();
    let (settled, _) = audit_call(&open(), &sidecars, &audit_wait_options()).await;
    settled
        .expect("a committee at the threshold settles at once")
        .outcome
        .settled_receipt()
        .expect("verified settlement");
    assert_eq!(transport.0.lock().unwrap().submissions, 2);
    let sent = sidecars.requests.lock().unwrap().clone();
    let first_vote = sent
        .iter()
        .position(|(stage, _, _)| *stage == "prepare-vote")
        .expect("Prepare votes");
    assert!(
        scripted
            .marks
            .lock()
            .unwrap()
            .iter()
            .all(|mark| *mark > first_vote),
        "the call waited before asking for Prepare votes"
    );
    let first_promotion = sent
        .iter()
        .position(|(stage, _, _)| *stage == "promotion")
        .expect("promotions");
    assert!(
        sent[..first_promotion]
            .iter()
            .all(|(stage, _, _)| *stage == "availability"),
        "a first start reads no status: {:?}",
        &sent[..first_promotion]
    );
    assert_eq!(
        sent[first_promotion..first_vote]
            .iter()
            .filter(|(stage, _, _)| *stage == "promotion")
            .count(),
        8
    );
}

/// B3-R, control 1: recovery after a 409, on one operation. Member 3 of leg 0 holds the record
/// under another certificate and refuses the first call's promotion with 409
/// `private_settlement_conflict`; members 0 and 1 report `Audited` and member 2 stays
/// `Collecting`, so leg 0 has three counted members, two of them at the threshold. Member 3 then
/// recovers: it holds this journal's promoted record, or (`provisional_only`) only the original
/// provisional material, with no status row. The next call on the same operation sends it one
/// promotion in its first pass, with no rehydration needed; its matching acknowledgement binds it
/// again, it is counted once its auditor approves, and leg 0's Prepare QC carries its signature
/// beside members 0 and 1. At 8457c43397 the call never sends it the promotion and returns
/// `RoundPending`.
async fn a_member_that_recovered_from_a_conflict_is_challenged_and_signs(provisional_only: bool) {
    let scripted = ScriptedCommit::instantaneous();
    let (open, transport, sidecars) = scripted.fixture();
    sidecars.audit_at(scripted.clone(), u64::MAX);
    sidecars.audit_members(
        PrivateSettlementLifecycleDtoV1::Audited,
        [(0, 0), (0, 1), (1, 0), (1, 1), (1, 2), (1, 3)],
    );
    sidecars.audit_members(PrivateSettlementLifecycleDtoV1::Collecting, [(0, 2)]);
    hold_under_another_certificate(&sidecars, 3);
    let operation = open();
    let (first, requests) = audit_call(&operation, &sidecars, &audit_options(500, 100)).await;
    assert_round_pending(&first);
    assert_eq!(sidecars.sent_from(requests.start, "promotion", 0, 3), 1);
    let journaled = sidecars.records()[&(0, 0)].manifest.clone().unwrap();
    assert_ne!(
        sidecars.records()[&(0, 3)].manifest.as_ref(),
        Some(&journaled),
        "member 3 refused the promotion"
    );

    // Member 3 recovers; its auditor approves 300 ms into the next call.
    let recovered = if provisional_only {
        Record {
            provisional: true,
            ..Record::default()
        }
    } else {
        Record {
            manifest: Some(journaled.clone()),
            ..Record::default()
        }
    };
    sidecars.seed(0, 3, recovered);
    sidecars.audit_at(scripted.clone(), scripted.now_unix_ms() + 300);
    let (settled, requests) = audit_call(&operation, &sidecars, &audit_options(2_000, 50)).await;
    assert_eq!(
        sidecars.sent_from(requests.start, "promotion", 0, 3),
        1,
        "provisional only {provisional_only}: the recovered member is challenged once: {settled:?}"
    );
    let settled = settled.unwrap_or_else(|error| {
        panic!("provisional only {provisional_only}: the recovered member must count: {error:?}")
    });
    settled
        .outcome
        .settled_receipt()
        .expect("verified settlement");
    assert_eq!(transport.0.lock().unwrap().submissions, 2);
    assert_eq!(per_leg(&sidecars, &requests, "promotion"), [1, 0]);
    assert_eq!(per_leg(&sidecars, &requests, "availability"), [0, 0]);
    assert_eq!(
        sidecars.records()[&(0, 3)].manifest.as_ref(),
        Some(&journaled),
        "member 3 acknowledged this journal's promotion"
    );
    let sent = sidecars.requests.lock().unwrap()[requests.clone()].to_vec();
    let position = |stage: &str| {
        sent.iter()
            .position(|request| *request == (stage, 0, 3))
            .unwrap_or_else(|| panic!("no {stage} for member 3 of leg 0: {sent:?}"))
    };
    assert!(position("promotion") < position("prepare-vote"));
    let qc = sidecars.records()[&(0, 0)].prepare.clone().unwrap();
    assert_eq!(
        qc.signers_bitmap, 0b1011,
        "member 3 signs leg 0's Prepare QC; member 2, still collecting, does not"
    );
}

/// B3-R, control 1, a member that holds this journal's record again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn private_settlement_audit_wait_challenges_a_member_that_recovered_from_a_conflict() {
    let _files = FILE_TESTS.acquire().await.unwrap();
    a_member_that_recovered_from_a_conflict_is_challenged_and_signs(false).await;
}

/// B3-R, control 1, a member that holds only the original provisional material and no row.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn private_settlement_audit_wait_challenges_a_recovered_member_holding_only_provisional_material()
 {
    let _files = FILE_TESTS.acquire().await.unwrap();
    a_member_that_recovered_from_a_conflict_is_challenged_and_signs(true).await;
}

/// B3-R, control 2: a persistent conflict, on one operation. Member 3 of leg 0 holds the record
/// under another certificate and keeps refusing this journal's promotion with 409 while it
/// reports the same `Audited` status row; members 0 and 1 report `Audited` and member 2 stays
/// `Collecting`. Over several calls of many passes each, every call sends member 3 exactly one
/// promotion, in its first pass, and no availability request, asks for no vote, and moves
/// nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn private_settlement_audit_wait_challenges_a_persistently_conflicted_member_once_per_call() {
    let _files = FILE_TESTS.acquire().await.unwrap();
    let scripted = ScriptedCommit::instantaneous();
    let (open, transport, sidecars) = scripted.fixture();
    sidecars.audit_at(scripted.clone(), u64::MAX);
    sidecars.audit_members(
        PrivateSettlementLifecycleDtoV1::Audited,
        [(0, 0), (0, 1), (0, 3), (1, 0), (1, 1), (1, 2), (1, 3)],
    );
    hold_under_another_certificate(&sidecars, 3);
    let options = audit_options(500, 10);
    let operation = open();
    let (first, _) = audit_call(&operation, &sidecars, &options).await;
    assert_round_pending(&first);
    let before = open().load().unwrap().unwrap();
    for call in 1..=3 {
        let marks = scripted.marks.lock().unwrap().len();
        let (result, requests) = audit_call(&operation, &sidecars, &options).await;
        assert_round_pending(&result);
        assert!(
            scripted.marks.lock().unwrap().len() - marks >= 40,
            "call {call}: many passes"
        );
        assert_eq!(
            sidecars.sent_from(requests.start, "promotion", 0, 3),
            1,
            "call {call}: one challenge per call"
        );
        assert_eq!(per_leg(&sidecars, &requests, "promotion"), [1, 0]);
        assert_eq!(
            per_leg(&sidecars, &requests, "availability"),
            [0, 0],
            "call {call}: a 409 is not rehydrated"
        );
        assert_eq!(per_leg(&sidecars, &requests, "prepare-vote"), [0, 0]);
        assert_nothing_moved(&open, &transport, &before, 0);
    }
}

/// B3-R, control 3: a bound member without a row, on one operation. Every member acknowledged the
/// first call's promotion; members 0 and 1 of leg 0 report `Audited` and member 2 `Collecting`.
/// Member 3's record is intact and its auditor has approved, but it answers no read of leg 0 until
/// it is next sent a promotion, so the status read finds no row for it. The next call's first
/// pass sends it one promotion; its acknowledgement at `Audited` counts it again in that pass, and
/// leg 0's Prepare QC carries its signature. At 8457c43397 it is sent nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn private_settlement_audit_wait_challenges_a_bound_member_that_reports_no_row() {
    let _files = FILE_TESTS.acquire().await.unwrap();
    let scripted = ScriptedCommit::instantaneous();
    let (open, transport, sidecars) = scripted.fixture();
    sidecars.audit_at(scripted.clone(), u64::MAX);
    sidecars.audit_members(
        PrivateSettlementLifecycleDtoV1::Audited,
        [(0, 0), (0, 1), (1, 0), (1, 1), (1, 2), (1, 3)],
    );
    let operation = open();
    let (first, requests) = audit_call(&operation, &sidecars, &audit_options(500, 100)).await;
    assert_round_pending(&first);
    assert_eq!(per_leg(&sidecars, &requests, "promotion"), [4, 4]);
    let journaled = sidecars.records()[&(0, 0)].manifest.clone().unwrap();
    assert_eq!(
        sidecars.records()[&(0, 3)].manifest.as_ref(),
        Some(&journaled)
    );

    sidecars
        .unread_until_promoted
        .lock()
        .unwrap()
        .insert((0, 3));
    sidecars.audit_members(PrivateSettlementLifecycleDtoV1::Audited, [(0, 3)]);
    let (settled, requests) = audit_call(&operation, &sidecars, &audit_options(500, 100)).await;
    assert_eq!(
        sidecars.sent_from(requests.start, "promotion", 0, 3),
        1,
        "the bound member without a row is sent the promotion once: {settled:?}"
    );
    let sent = sidecars.requests.lock().unwrap()[requests.clone()].to_vec();
    let position = |stage: &str| {
        sent.iter()
            .position(|request| *request == (stage, 0, 3))
            .unwrap_or_else(|| panic!("no {stage} for member 3 of leg 0: {sent:?}"))
    };
    assert!(
        position("recover") < position("promotion"),
        "its unanswered status read precedes the promotion"
    );
    assert!(position("promotion") < position("prepare-vote"));
    settled
        .unwrap_or_else(|error| panic!("its acknowledgement must count it: {error:?}"))
        .outcome
        .settled_receipt()
        .expect("verified settlement");
    assert_eq!(transport.0.lock().unwrap().submissions, 2);
    assert_eq!(per_leg(&sidecars, &requests, "promotion"), [1, 0]);
    assert_eq!(per_leg(&sidecars, &requests, "availability"), [0, 0]);
    let qc = sidecars.records()[&(0, 0)].prepare.clone().unwrap();
    assert_eq!(
        qc.signers_bitmap, 0b1011,
        "member 3 signs leg 0's Prepare QC; member 2, still collecting, does not"
    );
}

/// B3-R, control 4: a bound member without material, on one operation. Every member
/// acknowledged the first call's promotion; then member 3 of leg 0 loses its store, provisional
/// material included, so it reports no row, while members 0 and 1 report `Audited` and member 2
/// `Collecting`. The next call challenges member 3 once; the member, holding no material, cannot
/// store the promotion, so the challenge's one rehydration sends it the original material, which
/// it signs, and then one more promotion, which it acknowledges. Leg 0's Prepare QC carries its
/// signature. At 8457c43397 it is sent nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn private_settlement_audit_wait_rehydrates_a_challenged_member_that_lost_its_material() {
    let _files = FILE_TESTS.acquire().await.unwrap();
    let scripted = ScriptedCommit::instantaneous();
    let (open, transport, sidecars) = scripted.fixture();
    sidecars.audit_at(scripted.clone(), u64::MAX);
    sidecars.audit_members(
        PrivateSettlementLifecycleDtoV1::Audited,
        [(0, 0), (0, 1), (1, 0), (1, 1), (1, 2), (1, 3)],
    );
    let operation = open();
    let (first, requests) = audit_call(&operation, &sidecars, &audit_options(500, 100)).await;
    assert_round_pending(&first);
    assert_eq!(per_leg(&sidecars, &requests, "promotion"), [4, 4]);

    sidecars.records.lock().unwrap().remove(&(0, 3));
    sidecars.audit_members(PrivateSettlementLifecycleDtoV1::Audited, [(0, 3)]);
    let (settled, requests) = audit_call(&operation, &sidecars, &audit_options(500, 100)).await;
    let sent = sidecars.requests.lock().unwrap()[requests.clone()].to_vec();
    // Member 3's requests of this call other than status reads, in order.
    let member3 = sent
        .iter()
        .filter(|(stage, leg, member)| *leg == 0 && *member == 3 && *stage != "recover")
        .map(|(stage, _, _)| *stage)
        .collect::<Vec<_>>();
    assert_eq!(
        member3.get(..4),
        Some(&["promotion", "availability", "promotion", "prepare-vote"][..]),
        "one challenge, its one rehydration, then the vote: {member3:?}: {settled:?}"
    );
    settled
        .unwrap_or_else(|error| panic!("the rehydrated member must count: {error:?}"))
        .outcome
        .settled_receipt()
        .expect("verified settlement");
    assert_eq!(transport.0.lock().unwrap().submissions, 2);
    assert_eq!(per_leg(&sidecars, &requests, "promotion"), [2, 0]);
    assert_eq!(per_leg(&sidecars, &requests, "availability"), [1, 0]);
    let qc = sidecars.records()[&(0, 0)].prepare.clone().unwrap();
    assert_eq!(
        qc.signers_bitmap, 0b1011,
        "member 3 signs leg 0's Prepare QC; member 2, still collecting, does not"
    );
}

/// Several calls on one operation after its first start, many passes each, while member 3 of
/// each leg fails as `fail` sets up and members 0 and 1 report `Audited` and member 2
/// `Collecting`: per call and per leg, member 3 is sent exactly `uploads[leg]` promotions and
/// `shares[leg]` availability requests, within the challenge's allowance of two and one, no
/// other member is sent either, no vote is asked for, and nothing moves.
async fn a_failing_challenge_stays_within_its_allowance(
    fail: impl FnOnce(&Sidecars),
    uploads: [usize; 2],
    shares: [usize; 2],
) {
    let scripted = ScriptedCommit::instantaneous();
    let (open, transport, sidecars) = scripted.fixture();
    sidecars.audit_at(scripted.clone(), u64::MAX);
    sidecars.audit_members(
        PrivateSettlementLifecycleDtoV1::Audited,
        [(0, 0), (0, 1), (1, 0), (1, 1)],
    );
    fail(&sidecars);
    let options = audit_options(500, 10);
    let operation = open();
    let (first, _) = audit_call(&operation, &sidecars, &options).await;
    assert_round_pending(&first);
    let before = open().load().unwrap().unwrap();
    for call in 1..=3 {
        let marks = scripted.marks.lock().unwrap().len();
        let (result, requests) = audit_call(&operation, &sidecars, &options).await;
        assert_round_pending(&result);
        assert!(
            scripted.marks.lock().unwrap().len() - marks >= 40,
            "call {call}: many passes"
        );
        for leg in 0..2 {
            let promotions = sidecars.sent_from(requests.start, "promotion", leg, 3);
            let availability = sidecars.sent_from(requests.start, "availability", leg, 3);
            assert!(
                promotions <= 2 && availability <= 1,
                "call {call} leg {leg}: {promotions} promotions and {availability} availability \
                 requests exceed the allowance"
            );
            assert_eq!(
                promotions, uploads[leg],
                "call {call} leg {leg}: promotions"
            );
            assert_eq!(
                availability, shares[leg],
                "call {call} leg {leg}: availability requests"
            );
        }
        assert_eq!(per_leg(&sidecars, &requests, "promotion"), uploads);
        assert_eq!(per_leg(&sidecars, &requests, "availability"), shares);
        assert_eq!(per_leg(&sidecars, &requests, "prepare-vote"), [0, 0]);
        assert_nothing_moved(&open, &transport, &before, 0);
    }
}

/// B3-R, control 5, failures other than 409 and admission. Member 3 of leg 0 refuses every
/// promotion with 503 `private_settlement_service_unavailable` but answers availability
/// requests: each call sends it two promotions and one availability request. Member 3 of leg 1
/// is unreachable for both: each call sends it one promotion and one availability request, and
/// no second promotion.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn private_settlement_audit_wait_bounds_a_challenged_member_whose_uploads_keep_failing() {
    let _files = FILE_TESTS.acquire().await.unwrap();
    a_failing_challenge_stays_within_its_allowance(
        |sidecars| {
            sidecars
                .leg_refusing
                .lock()
                .unwrap()
                .insert(("promotion", 0, 3), Refusing::ServiceUnavailable);
            sidecars.cut_leg("promotion", 1, 3..4);
            sidecars.cut_leg("availability", 1, 3..4);
        },
        [2, 1],
        [1, 1],
    )
    .await;
}

/// B3-R, control 5, a 409 and an admission refusal get no rehydration. Member 3 of leg 0 holds
/// the record under another certificate and refuses with 409; member 3 of leg 1 refuses every
/// promotion with the typed admission refusal 429 `private_settlement_account_busy`. Each call
/// sends each of them one promotion and no availability request.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn private_settlement_audit_wait_never_rehydrates_a_challenge_refused_by_conflict_or_admission()
 {
    let _files = FILE_TESTS.acquire().await.unwrap();
    a_failing_challenge_stays_within_its_allowance(
        |sidecars| {
            hold_under_another_certificate(sidecars, 3);
            sidecars
                .leg_refusing
                .lock()
                .unwrap()
                .insert(("promotion", 1, 3), Refusing::AccountBusy);
        },
        [1, 1],
        [0, 0],
    )
    .await;
}
