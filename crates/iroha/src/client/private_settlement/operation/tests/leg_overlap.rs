//! Whole-phase leg overlap over scripted committees with real signatures and QCs.
//! Proof bytes are synthetic; these controls qualify orchestration, not native proving.

use super::*;
use crate::{client::evidence_http_tests::with_mock_http, http_default::RequestSnapshot};
use iroha_torii_shared::private_settlement_api::PrivateSettlementLegUploadDispositionV1;
use std::sync::Condvar;

/// Requires `size` requests of one stage to be in flight together.
struct Together {
    size: usize,
    entered: Mutex<BTreeMap<&'static str, usize>>,
    changed: Condvar,
}
impl Together {
    fn new(size: usize) -> Self {
        Self {
            size,
            entered: Mutex::new(BTreeMap::new()),
            changed: Condvar::new(),
        }
    }
    // A bounded gate makes leg-by-leg dispatch fail instead of deadlocking the suite.
    fn enter(&self, stage: &'static str) -> Result<()> {
        let mut entered = self.entered.lock().unwrap();
        let count = entered.entry(stage).or_default();
        *count += 1;
        let target = count.div_ceil(self.size) * self.size;
        self.changed.notify_all();
        let (entered, _) = self
            .changed
            .wait_timeout_while(entered, Duration::from_secs(10), |entered| {
                entered[stage] < target
            })
            .unwrap();
        if entered[stage] < target {
            return Err(eyre!(
                "every leg's {stage} requests must be in flight together"
            ));
        }
        Ok(())
    }
}

/// Scripted committees of the two-leg fixture: real votes, QCs and durable certificates.
struct Committees {
    request: PrivateSettlementRequest,
    bundle_id: Hash,
    barrier: Option<PrivateSettlementPrepareBarrierV1>,
    together: Option<Together>,
    // Stage of every request, in arrival order.
    events: Mutex<Vec<&'static str>>,
    // Certificates each member of each leg's committee holds durably.
    prepare: Mutex<BTreeMap<(usize, usize), PrivateSettlementPhaseCertificateV1>>,
    commit: Mutex<BTreeMap<(usize, usize), PrivateSettlementPhaseCertificateV1>>,
    // Current independent auditor state before a phase certificate exists.
    audit: Mutex<PrivateSettlementLifecycleDtoV1>,
    // That state for one (leg, member), where it differs from `audit`.
    audits: Mutex<BTreeMap<(usize, usize), PrivateSettlementLifecycleDtoV1>>,
    // (stage, leg, member): that member's next promotion or Prepare vote request of the leg
    // never arrives.
    unreachable: Mutex<BTreeSet<(&'static str, usize, usize)>>,
    // (leg, member) pairs that do not answer a phase-certificate (status) read of the leg.
    silent: Mutex<BTreeSet<(usize, usize)>>,
    // A leg whose committee is unavailable for votes.
    refuse_votes: Mutex<Option<usize>>,
    // (leg, member) pairs whose applied State does not hold the Register block yet.
    unregistered: Mutex<BTreeSet<(usize, usize)>>,
    // Availability-certificate digest under which a (leg, member) holds its record, when that
    // differs from the journal's: another coordinator certified availability with another valid
    // signer subset and promoted the same record under it. The member keeps that record and
    // refuses a promotion, vote or handoff naming another certificate, as a sidecar refuses a
    // promotion whose manifest or payload differs from its record (`same_restricted_material_v1`);
    // its status row names no certificate.
    held: Mutex<BTreeMap<(usize, usize), Hash>>,
    // (leg, member) -> the bundle id and leg ordinal of the status row that member answers a
    // read of the leg with, in place of its own: a row of another bundle or another leg.
    strays: Mutex<BTreeMap<(usize, usize), (Hash, u8)>>,
    // (stage, leg, member) of every promotion, recovery read, vote and handoff, in arrival order.
    sent: Mutex<Vec<(&'static str, usize, usize)>>,
}

// Torii's redacted answer to a request that would substitute a member's record.
fn conflict() -> Result<Response<Vec<u8>>> {
    Ok(Response::builder()
        .status(409)
        .header("Content-Type", APPLICATION_JSON)
        .body(norito::json::to_vec(
            &iroha_torii_shared::ErrorEnvelope::new("private_settlement_conflict", "Conflict"),
        )?)?)
}

// Torii's redacted answer to a Commit vote whose Prepare locks are not in local State.
fn phase_rejected() -> Result<Response<Vec<u8>>> {
    Ok(Response::builder()
        .status(400)
        .header("Content-Type", APPLICATION_JSON)
        .body(norito::json::to_vec(
            &iroha_torii_shared::ErrorEnvelope::new(
                "private_settlement_phase_rejected",
                "Bad request",
            ),
        )?)?)
}

fn json(value: &impl norito::json::JsonSerialize) -> Result<Response<Vec<u8>>> {
    Ok(Response::builder()
        .status(200)
        .header("Content-Type", APPLICATION_JSON)
        .body(norito::json::to_vec(value)?)?)
}

impl Committees {
    fn new(
        request: &PrivateSettlementRequest,
        certificates: &[PrivateSettlementSidecarAvailabilityV1],
        barrier: Option<PrivateSettlementPrepareBarrierV1>,
        together: Option<usize>,
    ) -> Arc<Self> {
        Arc::new(Self {
            request: request.clone(),
            bundle_id: request.manifest_with(certificates).unwrap().bundle_id,
            barrier,
            together: together.map(Together::new),
            events: Mutex::new(Vec::new()),
            prepare: Mutex::new(BTreeMap::new()),
            commit: Mutex::new(BTreeMap::new()),
            refuse_votes: Mutex::new(None),
            unregistered: Mutex::new(BTreeSet::new()),
            audit: Mutex::new(PrivateSettlementLifecycleDtoV1::Audited),
            audits: Mutex::new(BTreeMap::new()),
            unreachable: Mutex::new(BTreeSet::new()),
            silent: Mutex::new(BTreeSet::new()),
            held: Mutex::new(BTreeMap::new()),
            strays: Mutex::new(BTreeMap::new()),
            sent: Mutex::new(Vec::new()),
        })
    }

    fn events(&self) -> Vec<&'static str> {
        self.events.lock().unwrap().clone()
    }

    fn sent(&self) -> Vec<(&'static str, usize, usize)> {
        self.sent.lock().unwrap().clone()
    }

    fn note(&self, stage: &'static str, leg: usize, member: usize) {
        self.sent.lock().unwrap().push((stage, leg, member));
    }

    // Whether the member holds leg `leg` under a certificate other than the one `manifest` names.
    fn holds_other(&self, leg: usize, member: usize, manifest: &AtomicPrivateSettlementV1) -> bool {
        self.held
            .lock()
            .unwrap()
            .get(&(leg, member))
            .is_some_and(|held| *held != manifest.legs[leg].availability_certificate_digest)
    }

    // The auditor state a member reports for a leg that holds no phase certificate.
    fn audit_of(&self, leg: usize, member: usize) -> PrivateSettlementLifecycleDtoV1 {
        self.audits
            .lock()
            .unwrap()
            .get(&(leg, member))
            .copied()
            .unwrap_or_else(|| *self.audit.lock().unwrap())
    }

    fn leg_of(&self, payload_digest: Hash) -> usize {
        self.request
            .0
            .materials
            .iter()
            .position(|material| material.payload_digest().unwrap() == payload_digest)
            .expect("request names one of the original legs")
    }

    fn vote(
        &self,
        manifest: &AtomicPrivateSettlementV1,
        payload_digest: Hash,
        member: usize,
        phase: PrivateSettlementPhaseV1,
        prepared_bundle_digest: Hash,
    ) -> Result<Response<Vec<u8>>> {
        let leg = self.leg_of(payload_digest);
        if *self.refuse_votes.lock().unwrap() == Some(leg) {
            return Err(eyre!("fixture committee is unavailable"));
        }
        if phase == PrivateSettlementPhaseV1::Commit
            && self.unregistered.lock().unwrap().contains(&(leg, member))
        {
            return phase_rejected();
        }
        let material = &self.request.0.materials[leg];
        let ordinal = material.statement.leg_ordinal;
        let (authority, keys) =
            fixtures::finalization_authority_v1(material.statement.route, ordinal);
        let body =
            expected_phase_body_v1(manifest, ordinal, &authority, phase, prepared_bundle_digest)?;
        let vote = super::super::super::tests::phase_votes_v1(&authority, &keys, &body, &[member])
            .remove(0);
        json(&PrivateSettlementPhaseVoteResponseV1 {
            bundle_id: manifest.bundle_id,
            payload_digest,
            leg_ordinal: ordinal,
            vote,
        })
    }

    fn respond(&self, http: &RequestSnapshot) -> Result<Response<Vec<u8>>> {
        let path = http.url.path();
        let member = self.request.0.endpoints[0]
            .iter()
            .position(|endpoint| endpoint.host_str() == http.url.host_str())
            .expect("fixture endpoint");
        let stage = if path.ends_with("/availability-shares") {
            "availability"
        } else if path.ends_with("/legs") {
            "promotion"
        } else if path.ends_with("/phase-certificates") {
            "recover"
        } else if path.ends_with("/prepare-votes") || path.ends_with("/commit-votes") {
            "vote"
        } else if path.ends_with("/phases/certificates") {
            "persist"
        } else {
            panic!("unexpected committee request {path}")
        };
        self.events.lock().unwrap().push(stage);
        if let Some(together) = &self.together {
            together.enter(stage)?;
        }
        match stage {
            "availability" => {
                let upload: PrivateSettlementAvailabilityShareRequestV1 =
                    norito::json::from_slice(&http.body)?;
                let material = upload.material;
                let ordinal = material.statement.leg_ordinal;
                assert_eq!(material, self.request.0.materials[usize::from(ordinal)]);
                let (_, keys) =
                    fixtures::finalization_authority_v1(material.statement.route, ordinal);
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
                json(&PrivateSettlementAvailabilityShareResponseV1 {
                    bundle_id: share.body.bundle_id,
                    payload_digest: share.body.payload_digest,
                    leg_ordinal: share.body.leg_ordinal,
                    disposition: PrivateSettlementLegUploadDispositionV1::Stored,
                    share,
                })
            }
            "promotion" => {
                let upload: PrivateSettlementLegUploadRequestV1 =
                    norito::json::from_slice(&http.body)?;
                let leg = usize::from(upload.payload.statement.leg_ordinal);
                self.note("promotion", leg, member);
                if self
                    .unreachable
                    .lock()
                    .unwrap()
                    .remove(&("promotion", leg, member))
                {
                    return Err(eyre!("fixture member is unreachable"));
                }
                if self.holds_other(leg, member, &upload.manifest) {
                    return conflict();
                }
                json(&PrivateSettlementLegUploadResponseV1 {
                    bundle_id: upload.manifest.bundle_id,
                    payload_digest: upload.payload.availability.body.payload_digest,
                    leg_ordinal: upload.payload.statement.leg_ordinal,
                    disposition: PrivateSettlementLegUploadDispositionV1::AlreadyStored,
                    lifecycle: self.audit_of(leg, member),
                })
            }
            "recover" => {
                let leg = (0..self.request.0.materials.len())
                    .find(|leg| {
                        let digest = self.request.0.materials[*leg].payload_digest().unwrap();
                        path.contains(&digest.to_string())
                    })
                    .expect("recovery names one of the original legs");
                self.note("recover", leg, member);
                if self.silent.lock().unwrap().contains(&(leg, member)) {
                    return Err(eyre!("fixture member does not answer"));
                }
                let material = &self.request.0.materials[leg];
                let prepare_certificate = self.barrier.as_ref().map_or_else(
                    || self.prepare.lock().unwrap().get(&(leg, member)).cloned(),
                    |barrier| Some(barrier.prepare_certificates[leg].clone()),
                );
                let commit_certificate = self.commit.lock().unwrap().get(&(leg, member)).cloned();
                let (bundle_id, leg_ordinal) = self
                    .strays
                    .lock()
                    .unwrap()
                    .get(&(leg, member))
                    .copied()
                    .unwrap_or((self.bundle_id, material.statement.leg_ordinal));
                json(&PrivateSettlementPhaseCertificatesResponseV1 {
                    bundle_id,
                    payload_digest: material.payload_digest().unwrap(),
                    leg_ordinal,
                    lifecycle: if commit_certificate.is_some() {
                        PrivateSettlementLifecycleDtoV1::CommitCertified
                    } else if prepare_certificate.is_some() {
                        PrivateSettlementLifecycleDtoV1::Prepared
                    } else {
                        self.audit_of(leg, member)
                    },
                    prepare_certificate,
                    commit_certificate,
                })
            }
            "vote" if path.ends_with("/prepare-votes") => {
                let vote: PrivateSettlementPrepareVoteRequestV1 =
                    norito::json::from_slice(&http.body)?;
                let leg = self.leg_of(vote.payload_digest);
                self.note("prepare-vote", leg, member);
                if self
                    .unreachable
                    .lock()
                    .unwrap()
                    .remove(&("prepare-vote", leg, member))
                {
                    return Err(eyre!("fixture member is unreachable"));
                }
                if self.holds_other(leg, member, &vote.manifest) {
                    return conflict();
                }
                self.vote(
                    &vote.manifest,
                    vote.payload_digest,
                    member,
                    PrivateSettlementPhaseV1::Prepare,
                    private_settlement_reserved_prepared_digest_v1(),
                )
            }
            "vote" => {
                let vote: PrivateSettlementCommitVoteRequestV1 =
                    norito::json::from_slice(&http.body)?;
                let leg = self.leg_of(vote.payload_digest);
                self.note("commit-vote", leg, member);
                if self.holds_other(leg, member, &vote.barrier.manifest) {
                    return conflict();
                }
                self.vote(
                    &vote.barrier.manifest,
                    vote.payload_digest,
                    member,
                    PrivateSettlementPhaseV1::Commit,
                    vote.barrier.prepared_bundle_digest,
                )
            }
            _ => {
                let handoff: PrivateSettlementPhaseCertificateRequestV1 =
                    norito::json::from_slice(&http.body)?;
                let leg = self.leg_of(handoff.payload_digest);
                self.note("handoff", leg, member);
                if self.holds_other(leg, member, &handoff.manifest) {
                    return conflict();
                }
                let phase = handoff.certificate.body.phase;
                let (held, lifecycle) = match phase {
                    PrivateSettlementPhaseV1::Prepare => {
                        (&self.prepare, PrivateSettlementLifecycleDtoV1::Prepared)
                    }
                    PrivateSettlementPhaseV1::Commit => (
                        &self.commit,
                        PrivateSettlementLifecycleDtoV1::CommitCertified,
                    ),
                };
                let leg_ordinal = handoff.certificate.body.leg_ordinal;
                held.lock()
                    .unwrap()
                    .insert((leg, member), handoff.certificate);
                json(&PrivateSettlementPhaseCertificateResponseV1 {
                    bundle_id: handoff.manifest.bundle_id,
                    payload_digest: handoff.payload_digest,
                    leg_ordinal,
                    phase,
                    lifecycle,
                })
            }
        }
    }
}

fn run_phase(
    client: &Client,
    committees: &Arc<Committees>,
    phase: usize,
    journal: &WorkflowJournalV1,
    read_only: bool,
) -> std::result::Result<Option<Vec<u8>>, PrivateSettlementError> {
    let scripted = Arc::clone(committees);
    with_mock_http(
        move |http| scripted.respond(&http),
        |transport| {
            phases::run(
                &client.clone().with_test_http_transport(transport),
                &committees.request,
                phase,
                journal,
                read_only,
            )
        },
    )
}

fn journal_with_availability(
    request: &PrivateSettlementRequest,
    certificates: &[PrivateSettlementSidecarAvailabilityV1],
) -> WorkflowJournalV1 {
    let binding = WorkflowBindingV1 {
        network: request.manifest().network_id.to_string(),
        authority: "test-sponsor".into(),
    };
    let mut journal = WorkflowJournalV1::new(&request.plan(), &binding, 1).unwrap();
    complete_round(
        &mut journal,
        AVAILABILITY,
        norito::encode_canonical(&certificates.to_vec()).unwrap(),
    );
    journal
}

// Every stage of a phase arrives as one block holding all legs' committee requests.
fn assert_stage_blocks(events: &[&'static str], stages: &[&'static str], requests: usize) {
    assert_eq!(events.len(), stages.len() * requests, "{events:?}");
    for (block, stage) in events.chunks(requests).zip(stages) {
        assert!(
            block.iter().all(|event| event == stage),
            "a stage started before the previous one joined every leg: {events:?}"
        );
    }
}

#[test]
fn availability_phase_certifies_every_leg_together() {
    let client = client_with_base_url(base_url());
    let (request, certificates) = prepared(&client);
    let requests = request.0.materials.len() * 4;
    let committees = Committees::new(&request, &certificates, None, Some(requests));
    let binding = WorkflowBindingV1 {
        network: request.manifest().network_id.to_string(),
        authority: "test-sponsor".into(),
    };
    let journal = WorkflowJournalV1::new(&request.plan(), &binding, 1).unwrap();
    let transcript = run_phase(&client, &committees, AVAILABILITY, &journal, false)
        .expect("both legs' availability requests are in flight together")
        .expect("availability completes");
    assert_eq!(
        transcript,
        norito::encode_canonical(&certificates).unwrap(),
        "the canonical lowest three shares of each leg are recorded in leg order"
    );
    assert_stage_blocks(&committees.events(), &["availability"], requests);
    // A read-only reopen never asks a committee for provisional custody.
    assert_eq!(
        run_phase(&client, &committees, AVAILABILITY, &journal, true).unwrap(),
        None
    );
    assert_eq!(committees.events().len(), requests);
}

#[test]
fn prepare_phase_joins_every_promotion_before_any_vote_and_stages_every_leg_together() {
    let client = client_with_base_url(base_url());
    let (request, certificates) = prepared(&client);
    let requests = request.0.materials.len() * 4;
    let committees = Committees::new(&request, &certificates, None, Some(requests));
    let journal = journal_with_availability(&request, &certificates);
    let transcript = run_phase(&client, &committees, PREPARE, &journal, false)
        .expect("each stage holds both legs' requests in flight together")
        .expect("Prepare completes");
    let manifest = request.manifest_with(&certificates).unwrap();
    let expected = phase_certificates(
        &request,
        &manifest,
        PrivateSettlementPhaseV1::Prepare,
        private_settlement_reserved_prepared_digest_v1(),
    );
    assert_eq!(
        transcript,
        norito::encode_canonical(&expected).unwrap(),
        "each leg records its canonical lowest-three QC, in leg order"
    );
    // Promotion of every leg joins before any committee is asked to stage or vote; each
    // later round of every leg then overlaps the other leg's same round.
    assert_stage_blocks(
        &committees.events(),
        &["promotion", "recover", "vote", "persist", "recover"],
        requests,
    );
    // Read-only recovery overlaps the legs too and performs reads only.
    let before = committees.events().len();
    let recovered = run_phase(&client, &committees, PREPARE, &journal, true)
        .unwrap()
        .expect("both durable QCs are recovered");
    assert_eq!(recovered, transcript);
    assert_stage_blocks(&committees.events()[before..], &["recover"], requests);
}

// `run_phase` over `evidence`, which one process keeps across the passes of its calls.
fn run_phase_kept(
    client: &Client,
    committees: &Arc<Committees>,
    journal: &WorkflowJournalV1,
    evidence: &PrivateSettlementLegEvidence,
) -> std::result::Result<Option<Vec<u8>>, PrivateSettlementError> {
    let scripted = Arc::clone(committees);
    with_mock_http(
        move |http| scripted.respond(&http),
        |transport| {
            phases::run_kept(
                &client.clone().with_test_http_transport(transport),
                &committees.request,
                PREPARE,
                journal,
                false,
                evidence,
            )
        },
    )
}

// The journal once the engine made the Prepare round's identity durable and started it.
fn journal_with_prepare_round(
    request: &PrivateSettlementRequest,
    certificates: &[PrivateSettlementSidecarAvailabilityV1],
) -> WorkflowJournalV1 {
    let mut journal = journal_with_availability(request, certificates);
    let round_id = crate::workflow::round_identity(
        &journal.id(),
        u32::try_from(PREPARE).expect("fixture step index fits u32"),
    );
    journal
        .apply_round(PREPARE, RoundInputV1::Intent { round_id })
        .unwrap();
    journal
}

// A read-only probe found the round pending and recorded it as waiting.
fn record_waiting(journal: &mut WorkflowJournalV1) {
    journal.steps[PREPARE].round.as_mut().unwrap().state =
        crate::workflow::RoundStateV1::RoundWaiting;
}

// Every (leg, member) of both committees.
fn every_member(legs: usize) -> impl Iterator<Item = (usize, usize)> {
    (0..legs).flat_map(|leg| (0..4).map(move |member| (leg, member)))
}

// Promotions that `sent` holds for one member.
fn promotions(sent: &[(&'static str, usize, usize)], leg: usize, member: usize) -> usize {
    sent.iter()
        .filter(|sent| **sent == ("promotion", leg, member))
        .count()
}

// Every (leg, member) in `members` receives exactly one promotion in `sent`, and it arrives
// before that member's first Prepare vote request, which is required to exist.
fn assert_promoted_once_before_its_vote(
    sent: &[(&'static str, usize, usize)],
    members: impl IntoIterator<Item = (usize, usize)>,
) {
    for (leg, member) in members {
        let position = |stage: &str| {
            sent.iter()
                .position(|sent| *sent == (stage, leg, member))
                .unwrap_or_else(|| panic!("no {stage} for leg {leg} member {member}: {sent:?}"))
        };
        assert_eq!(
            promotions(sent, leg, member),
            1,
            "leg {leg} member {member}: {sent:?}"
        );
        assert!(
            position("promotion") < position("prepare-vote"),
            "leg {leg} member {member} was asked to vote before this journal's promotion: {sent:?}"
        );
    }
}

// The Prepare QCs of a completed pass are the canonical lowest-three QCs of this journal.
fn assert_canonical_prepare(
    request: &PrivateSettlementRequest,
    certificates: &[PrivateSettlementSidecarAvailabilityV1],
    transcript: &[u8],
) {
    let manifest = request.manifest_with(certificates).unwrap();
    let recorded: Vec<PrivateSettlementPhaseCertificateV1> =
        norito::decode_canonical(transcript).unwrap();
    assert_eq!(
        recorded,
        phase_certificates(
            request,
            &manifest,
            PrivateSettlementPhaseV1::Prepare,
            private_settlement_reserved_prepared_digest_v1(),
        )
    );
}

// One process: the first start promotes every member, which acknowledges at `Collecting`. A
// waiting pass reads status and uploads nothing. The pass that finds every committee at the
// threshold sends no second promotion to the bound members and asks for their votes: every
// member receives exactly one promotion in all, before its vote.
#[test]
fn pending_audit_waits_without_uploading_and_promotes_each_member_once() {
    let client = client_with_base_url(base_url());
    let (request, certificates) = prepared(&client);
    let committees = Committees::new(&request, &certificates, None, None);
    let evidence = PrivateSettlementLegEvidence::default();
    let mut journal = journal_with_prepare_round(&request, &certificates);
    let legs = request.0.materials.len();
    let count = 4 * legs;
    *committees.audit.lock().unwrap() = PrivateSettlementLifecycleDtoV1::Collecting;
    assert!(
        run_phase_kept(&client, &committees, &journal, &evidence)
            .unwrap()
            .is_none()
    );
    assert_stage_blocks(&committees.events(), &["promotion"], count);

    // (a) While the pending committees report `Collecting`, a continuation first reads every
    // committee for a Prepare QC three members hold, then reads the pending legs' status. It
    // sends no promotion and no vote.
    record_waiting(&mut journal);
    assert!(
        run_phase_kept(&client, &committees, &journal, &evidence)
            .unwrap()
            .is_none()
    );
    assert_stage_blocks(
        &committees.events()[count..],
        &["recover", "recover"],
        count,
    );

    // (b) Once three members of every pending committee report `Audited`, the continuation
    // sends no promotion: every member is bound in this process. It asks for the votes.
    *committees.audit.lock().unwrap() = PrivateSettlementLifecycleDtoV1::Audited;
    let before = committees.sent().len();
    let transcript = run_phase_kept(&client, &committees, &journal, &evidence)
        .unwrap()
        .expect("Prepare completes");
    let sent = committees.sent();
    assert!(
        sent[before..].iter().all(|sent| sent.0 != "promotion"),
        "{sent:?}"
    );
    assert_promoted_once_before_its_vote(&sent, every_member(legs));
    assert_canonical_prepare(&request, &certificates, &transcript);
}

// A new process continues a round that waited in another one. Nothing is bound in it, so its
// status read counts no member and every leg is short: its first pass sends every member the
// promotion, and the acknowledgements at the threshold let the same pass ask for the votes, each
// after that member's promotion.
#[test]
fn a_new_process_continuing_a_waiting_round_promotes_every_member_before_its_vote() {
    let client = client_with_base_url(base_url());
    let (request, certificates) = prepared(&client);
    let committees = Committees::new(&request, &certificates, None, None);
    let mut journal = journal_with_prepare_round(&request, &certificates);
    *committees.audit.lock().unwrap() = PrivateSettlementLifecycleDtoV1::Collecting;
    let first = PrivateSettlementLegEvidence::default();
    assert!(
        run_phase_kept(&client, &committees, &journal, &first)
            .unwrap()
            .is_none()
    );
    record_waiting(&mut journal);
    *committees.audit.lock().unwrap() = PrivateSettlementLifecycleDtoV1::Audited;
    let before = committees.sent().len();
    let transcript = run_phase_kept(
        &client,
        &committees,
        &journal,
        &PrivateSettlementLegEvidence::default(),
    )
    .unwrap()
    .expect("Prepare completes");
    let sent = &committees.sent()[before..];
    let first_promotion = sent
        .iter()
        .position(|sent| sent.0 == "promotion")
        .expect("the new process promotes");
    assert!(
        every_member(request.0.materials.len())
            .all(|(leg, member)| sent[..first_promotion].contains(&("recover", leg, member))),
        "the status read precedes the promotion: {sent:?}"
    );
    assert_promoted_once_before_its_vote(sent, every_member(request.0.materials.len()));
    assert_canonical_prepare(&request, &certificates, &transcript);
}

// Another coordinator certified leg 0's availability with another valid signer subset and
// promoted the same record under it to member 3. That member answers this journal's
// promotion with 409 `private_settlement_conflict`, so it is never bound, and it reports
// `Audited` (a status row names no certificate). With only two bound members of leg 0 at
// `Audited` the call waits instead of voting; once the third bound member reports it, the
// three bound members decide. This process remembers the conflict for the round: across
// several waiting passes, in which leg 0 counts three bound members and so is not short,
// member 3 receives the promotion exactly once in this process (the first start's
// whole-committee send), and a run in a new process, which remembers nothing and so finds every
// leg short, sends it once again. Member 3 refuses its vote, and its vote is not in leg 0's QC.
#[test]
fn a_member_holding_another_certificate_is_never_counted_toward_the_threshold() {
    let client = client_with_base_url(base_url());
    let (request, certificates) = prepared(&client);
    let other = availability(&request.0.materials[0], &[1, 2, 3]);
    let other_digest = other.digest().unwrap();
    assert_ne!(other_digest, certificates[0].digest().unwrap());
    assert_eq!(
        request
            .manifest_with(&[other, certificates[1].clone()])
            .unwrap()
            .bundle_id,
        request.manifest_with(&certificates).unwrap().bundle_id,
        "the bundle id does not name the availability certificate"
    );
    let committees = Committees::new(&request, &certificates, None, None);
    committees.held.lock().unwrap().insert((0, 3), other_digest);
    let evidence = PrivateSettlementLegEvidence::default();
    let mut journal = journal_with_prepare_round(&request, &certificates);
    *committees.audit.lock().unwrap() = PrivateSettlementLifecycleDtoV1::Collecting;
    // The first start: three acknowledgements of leg 0 meet the promotion quorum.
    assert!(
        run_phase_kept(&client, &committees, &journal, &evidence)
            .unwrap()
            .is_none()
    );
    assert_eq!(promotions(&committees.sent(), 0, 3), 1);
    record_waiting(&mut journal);

    // Members 0 and 1 of leg 0 and the conflicting member 3 report `Audited`; member 2 does
    // not yet. Each status read counts the three bound members, so leg 0 is not short; member 3
    // is not sent the promotion again, and two counted members at the threshold are too few:
    // every pass waits and asks for no vote.
    *committees.audit.lock().unwrap() = PrivateSettlementLifecycleDtoV1::Audited;
    committees
        .audits
        .lock()
        .unwrap()
        .insert((0, 2), PrivateSettlementLifecycleDtoV1::Collecting);
    let before = committees.sent().len();
    for _ in 0..3 {
        assert!(
            run_phase_kept(&client, &committees, &journal, &evidence)
                .unwrap()
                .is_none()
        );
    }
    let sent = committees.sent()[before..].to_vec();
    assert!(
        sent.iter().all(|sent| sent.0 == "recover"),
        "the waiting passes only read: {sent:?}"
    );
    assert_eq!(promotions(&committees.sent(), 0, 3), 1);

    // A run in a new process remembers no member: its status read counts none, every pending
    // leg is short and goes to its whole committee, member 3 refuses once more, and the round
    // waits.
    let before = committees.sent().len();
    assert!(
        run_phase(&client, &committees, PREPARE, &journal, false)
            .unwrap()
            .is_none()
    );
    let new_process = before..committees.sent().len();
    let sent = committees.sent()[new_process.clone()].to_vec();
    assert_eq!(promotions(&sent, 0, 3), 1, "{sent:?}");
    assert!(
        sent.iter()
            .all(|sent| sent.0 != "prepare-vote" && sent.0 != "handoff"),
        "{sent:?}"
    );

    // Member 2 reports `Audited`: in the first process the three bound members decide, and
    // member 3 is not sent the promotion again.
    committees.audits.lock().unwrap().clear();
    let before = committees.sent().len();
    let transcript = run_phase_kept(&client, &committees, &journal, &evidence)
        .unwrap()
        .expect("three bound members of each committee vote");
    let sent = committees.sent();
    assert!(
        sent[before..].iter().all(|sent| sent.0 != "promotion"),
        "{sent:?}"
    );
    let this_process = [&sent[..new_process.start], &sent[new_process.end..]].concat();
    assert_eq!(promotions(&this_process, 0, 3), 1, "{sent:?}");
    assert_promoted_once_before_its_vote(
        &this_process,
        every_member(request.0.materials.len()).filter(|member| *member != (0, 3)),
    );
    assert_canonical_prepare(&request, &certificates, &transcript);
    assert!(!committees.prepare.lock().unwrap().contains_key(&(0, 3)));
}

// Within one Prepare round, a member conflicted in this process is not sent the promotion
// again in a pass that sends only to members neither bound nor conflicted, and is sent it again
// in a pass that promotes its leg to the whole committee: here, the status read of a pass hears
// only member 0 of leg 0, so leg 0 is short. Leg 1 counts four members and is not promoted
// again: the selection is per leg. Member 3 refuses again and is still never counted.
#[test]
fn a_conflicted_member_is_promoted_again_only_in_a_whole_committee_pass() {
    let client = client_with_base_url(base_url());
    let (request, certificates) = prepared(&client);
    let other = availability(&request.0.materials[0], &[1, 2, 3])
        .digest()
        .unwrap();
    let committees = Committees::new(&request, &certificates, None, None);
    committees.held.lock().unwrap().insert((0, 3), other);
    let evidence = PrivateSettlementLegEvidence::default();
    let mut journal = journal_with_prepare_round(&request, &certificates);
    *committees.audit.lock().unwrap() = PrivateSettlementLifecycleDtoV1::Collecting;
    assert!(
        run_phase_kept(&client, &committees, &journal, &evidence)
            .unwrap()
            .is_none()
    );
    record_waiting(&mut journal);
    *committees.audit.lock().unwrap() = PrivateSettlementLifecycleDtoV1::Audited;
    committees
        .audits
        .lock()
        .unwrap()
        .insert((0, 2), PrivateSettlementLifecycleDtoV1::Collecting);
    let pass = |committees: &Arc<Committees>| {
        let before = committees.sent().len();
        assert!(
            run_phase_kept(&client, committees, &journal, &evidence)
                .unwrap()
                .is_none()
        );
        committees.sent()[before..].to_vec()
    };
    // A later pass past the status gate: no promotion at all.
    let sent = pass(&committees);
    assert!(sent.iter().all(|sent| sent.0 == "recover"), "{sent:?}");

    // Members 1 and 2 of leg 0 do not answer the status read: leg 0 counts one member, is short
    // and goes to its whole committee, member 3 included; it refuses, and the round still
    // waits. Leg 1 is not promoted.
    committees.silent.lock().unwrap().extend([(0, 1), (0, 2)]);
    let sent = pass(&committees);
    for (leg, member) in every_member(request.0.materials.len()) {
        let expected = usize::from(leg == 0);
        assert_eq!(promotions(&sent, leg, member), expected, "{sent:?}");
    }
    assert!(
        sent.iter()
            .all(|sent| sent.0 != "prepare-vote" && sent.0 != "handoff"),
        "{sent:?}"
    );

    // Every member answers again: member 3 is not sent the promotion again.
    committees.silent.lock().unwrap().clear();
    let sent = pass(&committees);
    assert!(sent.iter().all(|sent| sent.0 == "recover"), "{sent:?}");

    // Member 2 reports `Audited`: the three bound members decide without member 3.
    committees.audits.lock().unwrap().clear();
    let before = committees.sent().len();
    let transcript = run_phase_kept(&client, &committees, &journal, &evidence)
        .unwrap()
        .expect("three bound members of each committee vote");
    let sent = committees.sent();
    assert!(
        sent[before..].iter().all(|sent| sent.0 != "promotion"),
        "{sent:?}"
    );
    assert_eq!(promotions(&sent, 0, 3), 2, "{sent:?}");
    assert_canonical_prepare(&request, &certificates, &transcript);
    assert!(!committees.prepare.lock().unwrap().contains_key(&(0, 3)));
}

// Within one call, member 3 of leg 0 misses the first start's promotion while three other
// members acknowledge it. Once every committee reports `Audited`, that member alone is sent
// the promotion again, before the votes; the bound members are not.
#[test]
fn a_member_whose_promotion_failed_gets_it_again_before_the_votes_and_bound_members_do_not() {
    let client = client_with_base_url(base_url());
    let (request, certificates) = prepared(&client);
    let committees = Committees::new(&request, &certificates, None, None);
    committees
        .unreachable
        .lock()
        .unwrap()
        .insert(("promotion", 0, 3));
    let evidence = PrivateSettlementLegEvidence::default();
    let mut journal = journal_with_prepare_round(&request, &certificates);
    *committees.audit.lock().unwrap() = PrivateSettlementLifecycleDtoV1::Collecting;
    assert!(
        run_phase_kept(&client, &committees, &journal, &evidence)
            .unwrap()
            .is_none()
    );
    record_waiting(&mut journal);
    *committees.audit.lock().unwrap() = PrivateSettlementLifecycleDtoV1::Audited;
    let before = committees.sent().len();
    let transcript = run_phase_kept(&client, &committees, &journal, &evidence)
        .unwrap()
        .expect("Prepare completes");
    let sent = committees.sent();
    let first_vote = before
        + sent[before..]
            .iter()
            .position(|sent| sent.0 == "prepare-vote")
            .expect("votes are asked for");
    assert_eq!(
        sent[before..first_vote]
            .iter()
            .filter(|sent| sent.0 == "promotion")
            .collect::<Vec<_>>(),
        [&("promotion", 0, 3)],
        "only the member that missed the promotion receives it again: {sent:?}"
    );
    assert_eq!(promotions(&sent, 0, 3), 2);
    assert_promoted_once_before_its_vote(
        &sent,
        every_member(request.0.materials.len()).filter(|member| *member != (0, 3)),
    );
    assert_canonical_prepare(&request, &certificates, &transcript);
}

// The limit of the binding. Every member of leg 0 acknowledged this journal's promotion, then
// member 3 lost its record and another coordinator promoted it under another certificate. It
// still counts as bound, so the call asks for votes; with member 2's vote lost as well, leg 0
// falls short and the call ends with the typed phase quorum error. That failure forgets leg 0's
// bound members: the next call sends leg 0's whole committee the promotion again before any
// vote, member 3 refuses it, and the other three decide. Leg 1, certified in the failed call,
// is kept and not promoted again.
#[test]
fn a_failed_vote_collection_forgets_the_leg_s_bound_members_and_the_next_call_promotes_again() {
    let client = client_with_base_url(base_url());
    let (request, certificates) = prepared(&client);
    let other = availability(&request.0.materials[0], &[1, 2, 3])
        .digest()
        .unwrap();
    let committees = Committees::new(&request, &certificates, None, None);
    let evidence = PrivateSettlementLegEvidence::default();
    let mut journal = journal_with_prepare_round(&request, &certificates);
    *committees.audit.lock().unwrap() = PrivateSettlementLifecycleDtoV1::Collecting;
    assert!(
        run_phase_kept(&client, &committees, &journal, &evidence)
            .unwrap()
            .is_none()
    );
    record_waiting(&mut journal);
    *committees.audit.lock().unwrap() = PrivateSettlementLifecycleDtoV1::Audited;
    committees.held.lock().unwrap().insert((0, 3), other);
    committees
        .unreachable
        .lock()
        .unwrap()
        .insert(("prepare-vote", 0, 2));
    let before = committees.sent().len();
    let error = run_phase_kept(&client, &committees, &journal, &evidence)
        .expect_err("leg 0 falls short of three votes");
    let PrivateSettlementError::Protocol(cause) = &error else {
        panic!("a vote shortfall is a protocol error: {error:?}");
    };
    assert!(
        cause
            .downcast_ref::<PrivateSettlementPhaseQuorumError>()
            .is_some(),
        "{cause}"
    );
    assert!(
        committees.sent()[before..]
            .iter()
            .all(|sent| sent.0 != "promotion"),
        "no bound member is promoted again within the call"
    );

    // The next call of the same process.
    evidence.begin_call().unwrap();
    let before = committees.sent().len();
    let transcript = run_phase_kept(&client, &committees, &journal, &evidence)
        .unwrap()
        .expect("three members of leg 0 hold this journal's record and vote");
    let sent = committees.sent()[before..].to_vec();
    assert_promoted_once_before_its_vote(&sent, (0..3).map(|member| (0, member)));
    assert_eq!(promotions(&sent, 0, 3), 1, "{sent:?}");
    assert!(
        sent.iter().all(|sent| sent.0 != "promotion" || sent.1 == 0),
        "the kept leg is not promoted again: {sent:?}"
    );
    assert_canonical_prepare(&request, &certificates, &transcript);
    assert!(!committees.prepare.lock().unwrap().contains_key(&(0, 3)));
}

// A status row counts only when it names this bundle and the leg read. Every member was promoted
// and is bound; members 0 and 1 of leg 0 report `Audited` and member 2 `Collecting`, while
// member 3 answers the read of leg 0 with an `Audited` row of another bundle, and in a second
// pass with an `Audited` row of leg 1. Neither row counts: leg 0 has two counted members at the
// threshold and the pass waits with no upload and no vote. Once member 2 reports `Audited` the
// three counted members decide.
#[test]
fn a_status_row_of_another_bundle_or_leg_never_counts() {
    let client = client_with_base_url(base_url());
    let (request, certificates) = prepared(&client);
    let committees = Committees::new(&request, &certificates, None, None);
    let evidence = PrivateSettlementLegEvidence::default();
    let mut journal = journal_with_prepare_round(&request, &certificates);
    *committees.audit.lock().unwrap() = PrivateSettlementLifecycleDtoV1::Collecting;
    assert!(
        run_phase_kept(&client, &committees, &journal, &evidence)
            .unwrap()
            .is_none()
    );
    record_waiting(&mut journal);
    *committees.audit.lock().unwrap() = PrivateSettlementLifecycleDtoV1::Audited;
    committees
        .audits
        .lock()
        .unwrap()
        .insert((0, 2), PrivateSettlementLifecycleDtoV1::Collecting);
    let other_bundle = Hash::new(b"another private-settlement bundle");
    assert_ne!(other_bundle, committees.bundle_id);
    for stray in [(other_bundle, 0), (committees.bundle_id, 1)] {
        committees.strays.lock().unwrap().insert((0, 3), stray);
        let before = committees.sent().len();
        assert!(
            run_phase_kept(&client, &committees, &journal, &evidence)
                .unwrap()
                .is_none(),
            "a stray row counted: {stray:?}"
        );
        let sent = committees.sent()[before..].to_vec();
        assert!(sent.iter().all(|sent| sent.0 == "recover"), "{sent:?}");
    }
    committees.audits.lock().unwrap().clear();
    let transcript = run_phase_kept(&client, &committees, &journal, &evidence)
        .unwrap()
        .expect("three counted members of each committee vote");
    assert_canonical_prepare(&request, &certificates, &transcript);
}

#[test]
fn commit_phase_votes_every_leg_together_over_the_registered_barrier() {
    let client = client_with_base_url(base_url());
    let (request, certificates) = prepared(&client);
    let requests = request.0.materials.len() * 4;
    let journal = checkpoint(&request, &certificates);
    let barrier = request.barrier(&journal).unwrap();
    let committees = Committees::new(
        &request,
        &certificates,
        Some(barrier.clone()),
        Some(requests),
    );
    // Nothing is durable yet: a read-only reopen reports Waiting after reads alone.
    assert_eq!(
        run_phase(&client, &committees, COMMIT, &journal, true).unwrap(),
        None
    );
    assert_stage_blocks(&committees.events(), &["recover"], requests);
    let before = committees.events().len();
    let transcript = run_phase(&client, &committees, COMMIT, &journal, false)
        .expect("each stage holds both legs' requests in flight together")
        .expect("Commit completes");
    let expected = phase_certificates(
        &request,
        &barrier.manifest,
        PrivateSettlementPhaseV1::Commit,
        barrier.prepared_bundle_digest,
    );
    assert_eq!(transcript, norito::encode_canonical(&expected).unwrap());
    assert_stage_blocks(
        &committees.events()[before..],
        &["recover", "vote", "persist", "recover"],
        requests,
    );
}

#[test]
fn a_refused_leg_fails_prepare_and_the_later_leg_recovers_its_durable_certificate() {
    let client = client_with_base_url(base_url());
    let (request, certificates) = prepared(&client);
    let committees = Committees::new(&request, &certificates, None, None);
    let journal = journal_with_availability(&request, &certificates);
    *committees.refuse_votes.lock().unwrap() = Some(0);
    let error = run_phase(&client, &committees, PREPARE, &journal, false)
        .expect_err("a leg without a vote quorum fails the phase");
    let PrivateSettlementError::Protocol(cause) = error else {
        panic!("the original committee refusal was replaced: {error:?}");
    };
    assert!(
        cause
            .downcast_ref::<PrivateSettlementPhaseQuorumError>()
            .is_some(),
        "the first leg's refusal is returned: {cause}"
    );
    // The later leg shared the window: its committee holds a durable QC, the refused leg none.
    let held = committees.prepare.lock().unwrap().clone();
    assert_eq!(
        held.keys().copied().collect::<Vec<_>>(),
        (0..4).map(|member| (1, member)).collect::<Vec<_>>()
    );
    let original = held[&(1, 0)].clone();
    assert!(held.values().all(|certificate| certificate == &original));
    // The retry recovers that exact certificate instead of collecting a new one.
    *committees.refuse_votes.lock().unwrap() = None;
    let transcript = run_phase(&client, &committees, PREPARE, &journal, false)
        .unwrap()
        .expect("both legs are certified");
    let recorded: Vec<PrivateSettlementPhaseCertificateV1> =
        norito::decode_canonical(&transcript).unwrap();
    assert_eq!(recorded.len(), 2);
    assert_eq!(
        recorded[1], original,
        "the later leg keeps the QC it obtained beside the refused leg"
    );
    assert_eq!(recorded[0].body.leg_ordinal, 0);
    assert_eq!(
        committees.prepare.lock().unwrap().len(),
        8,
        "every member of both committees now holds its leg's QC"
    );
}

// Observed on sixteen validators: the Register carrier was certified, three of leg 0's four
// members were still applying its block and answered the redacted phase rejection, and the
// payment ended at "Commit, 1/3, leg 0". The collection fails with the typed phase quorum
// error that names the rejecting members, which the driver repeats (`SettlementDriver::collect`).
#[test]
fn commit_waits_for_members_that_have_not_applied_the_register_block() {
    let client = client_with_base_url(base_url());
    let (request, certificates) = prepared(&client);
    let journal = checkpoint(&request, &certificates);
    let barrier = request.barrier(&journal).unwrap();
    let committees = Committees::new(&request, &certificates, Some(barrier.clone()), None);
    committees
        .unregistered
        .lock()
        .unwrap()
        .extend([(0, 0), (0, 1), (0, 2), (1, 3)]);
    let error = run_phase(&client, &committees, COMMIT, &journal, false)
        .expect_err("a shortfall of refused Commit votes fails this collection");
    let PrivateSettlementError::Protocol(report) = &error else {
        panic!("a refused shortfall is a protocol error: {error:?}");
    };
    let shortfall = report
        .downcast_ref::<PrivateSettlementPhaseQuorumError>()
        .expect("the typed phase quorum error");
    assert_eq!(shortfall.verified_votes(), 1);
    assert_eq!(shortfall.phase_rejected_roster_indices(), [0, 1, 2]);
    // Leg 1 had three registered members and holds its QC; leg 0 holds none.
    let held = committees.commit.lock().unwrap().clone();
    assert_eq!(
        held.keys().copied().collect::<Vec<_>>(),
        (0..3).map(|member| (1, member)).collect::<Vec<_>>()
    );
    let original = held[&(1, 0)].clone();

    committees.unregistered.lock().unwrap().clear();
    let transcript = run_phase(&client, &committees, COMMIT, &journal, false)
        .unwrap()
        .expect("both legs are certified once every member applied the Register block");
    let recorded: Vec<PrivateSettlementPhaseCertificateV1> =
        norito::decode_canonical(&transcript).unwrap();
    assert_eq!(recorded[1], original, "leg 1 keeps its first QC");
    assert_eq!(
        recorded,
        phase_certificates(
            &request,
            &barrier.manifest,
            PrivateSettlementPhaseV1::Commit,
            barrier.prepared_bundle_digest,
        )
    );
    // Leg 0 is certified by all four members. Leg 1 is the kept leg: it is not collected again,
    // so its fourth member, unregistered during the first collection, holds no QC.
    assert_eq!(
        committees
            .commit
            .lock()
            .unwrap()
            .keys()
            .copied()
            .collect::<Vec<_>>(),
        [(0, 0), (0, 1), (0, 2), (0, 3), (1, 0), (1, 1), (1, 2)]
    );

    // A Prepare shortfall is not read-only and still ends the phase.
    let prepare = Committees::new(&request, &certificates, None, None);
    *prepare.refuse_votes.lock().unwrap() = Some(0);
    let error = run_phase(
        &client,
        &prepare,
        PREPARE,
        &journal_with_availability(&request, &certificates),
        false,
    )
    .expect_err("a Prepare round without a quorum fails");
    assert!(matches!(error, PrivateSettlementError::Protocol(_)));
}
