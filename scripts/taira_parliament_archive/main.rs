//! File-only verification of two original Taira testnet Parliament executions.
//! Run via replay.py with original, independently verified archive images.
//! The historical types do not implement any active policy or signing interface.

mod admissions;
mod archive;
mod authority;
mod effects;
mod evidence;
mod finality;
mod prefixes;
mod rules;
use evidence::{hash, read_file};
use iroha_data_model::governance::anonymous_ballot::GovernanceOutputAnchorV1;
use norito::{json, json::Value};
use std::path::Path;

use iroha_core::governance::parliament_anonymous::{
    AnonymousAttemptRejectionV1, AnonymousBodyStateV1, AnonymousExecutionOutcomeV1,
    AnonymousExecutionV1, AnonymousGenerationStatusV1, AnonymousGenerationV1,
    AnonymousParliamentAttemptStateV1, AnonymousQualificationV1,
};
use iroha_data_model::{
    NetworkId,
    governance::{
        anonymous_ballot::{
            AnonymousGovernanceAttemptV1, AnonymousParliamentBodyBindingV1,
            AnonymousParliamentRosterRootPreimageV1, Digest512, FrozenParliamentAttemptPolicyV1,
            checked_anonymous_body_instance_id_v1,
            digests::{anonymous_roster_root_v1, attempt_state_digest_v1, proposal_digest_v1},
        },
        types::{
            AssignmentId, BeaconSessionId, BodyElectionAttemptId, GovernanceAttemptId,
            GovernanceAttemptStatusV1, GovernanceExpectedHeadV1, GovernanceStageV1, ParliamentBody,
            ProposalContentId, ProposalKind, RiskTierV1,
            checked_parliament_assignment_plan_root_v1, checked_parliament_candidate_root_v1,
        },
    },
    runtime::taira_keyed_state::TairaKeyedStateCertificateV1,
    sumeragi_finality::KeyedStateRowsV1,
};
use norito::codec::{Decode, Encode, decode_adaptive, encode_adaptive};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, PartialEq, Eq, Encode, Decode)]
struct TairaTestnet {
    // All three are inert historical data. They do not grant authority.
    profile: [u8; 32],
    activation_plan: [u8; 32],
    owner_authorization: [u8; 32],
}

#[derive(Clone, PartialEq, Eq, Encode, Decode)]
enum HistoricalPurpose {
    #[codec(index = 2)]
    TairaTestnet(TairaTestnet),
}

#[derive(Encode, Decode)]
struct Certificate {
    purpose: HistoricalPurpose,
    content: ProposalContentId,
    id: GovernanceAttemptId,
    sequence: u32,
    risk: RiskTierV1,
    policy: FrozenParliamentAttemptPolicyV1,
    bindings: Vec<AnonymousParliamentBodyBindingV1>,
    effect: [u8; 32],
    head: GovernanceExpectedHeadV1,
}

#[derive(Encode, Decode, norito::NoritoSchema)]
#[norito_schema(
    name = "iroha_core::governance::parliament_anonymous::AnonymousParliamentAttemptStateV1"
)]
struct Enacted {
    purpose: HistoricalPurpose,
    attempt: AnonymousGovernanceAttemptV1,
    policy: FrozenParliamentAttemptPolicyV1,
    proposal_digest: Digest512,
    effect: [u8; 32],
    head: GovernanceExpectedHeadV1,
    redraws: u32,
    locked: bool,
    qualification: AnonymousQualificationV1,
    generations: Vec<AnonymousGenerationV1>,
    bodies: BTreeMap<ParliamentBody, AnonymousBodyStateV1>,
    results: BTreeMap<ParliamentBody, AnonymousParliamentBodyBindingV1>,
    rejection: Option<AnonymousAttemptRejectionV1>,
    certificate: Option<Certificate>,
    execution: Option<AnonymousExecutionV1>,
}

// Recompute each seal from the frozen candidate list and the accepted assignments.
// Never expose members, ballots or credential identifiers in diagnostics.
fn check_seals(state: &Enacted, network: &NetworkId, height: u64) {
    let id = state.attempt.id;
    let session = BeaconSessionId::for_network_checked_v1(network).unwrap();
    let mut seen = BTreeSet::new();
    for generation in &state.generations {
        owner_draw::verify(network, generation, &state.policy);
        let AnonymousGenerationStatusV1::Drawn(draw) = generation.status() else {
            panic!("expected completed draw")
        };
        let cap = draw.assignment_cap.expect("successful allocation");
        assert!(generation.request_height() < generation.slot());
        assert!((generation.slot()..=height).contains(&draw.at.height));
        assert!(!generation.elections().is_empty());
        for election in generation.elections() {
            let body = election.body();
            let request = election.request();
            let candidates = generation.candidates();
            let policy = state.policy.required_body(body).unwrap();
            assert!(request.governance_attempt_id == id && request.body == body);
            assert!(
                request.body_election_attempt_id
                    == BodyElectionAttemptId::derive_checked_v1(id, body, election.sequence())
                        .unwrap()
            );
            assert!(
                request.candidate_root
                    == checked_parliament_candidate_root_v1(id, body, candidates).unwrap()
            );
            assert_eq!(
                usize::try_from(request.candidate_count).unwrap(),
                candidates.len()
            );
            assert_eq!(request.target_seats, u32::from(policy.target_seats));
            assert_eq!(request.request_height, generation.request_height());
            assert_eq!(request.pulse_height, generation.slot());
            assert!(
                request.beacon_session_id == session
                    && request.id == request.canonical_id_checked_v1().unwrap()
            );
            assert!(request.validate_checked_v1(None).is_ok());
            let closed = election.closed().expect("closed invitation");
            assert!((draw.at.height..=height).contains(&closed.at.height));
            let mut invited = BTreeSet::new();
            let mut selected = Vec::new();
            for seat in election.primaries().iter().chain(election.alternates()) {
                assert!(candidates.contains(&seat.member));
                assert!(
                    seat.assignment_id
                        == AssignmentId::derive_checked_v1(election.id(), &seat.member).unwrap()
                );
                assert!(invited.insert(seat.assignment_id));
                if election.accepted().contains(&seat.assignment_id)
                    && selected.len() < request.target_seats as usize
                {
                    selected.push(seat.clone());
                }
            }
            assert!(election.accepted().is_subset(&invited));
            assert!(closed.no_roster.is_none() && !selected.is_empty() && seen.insert(body));
            selected.sort_unstable_by(|a, b| {
                a.assignment_id.as_bytes().cmp(b.assignment_id.as_bytes())
            });
            let recorded = state.bodies.get(&body).expect("stored body");
            let binding = state.results.get(&body).expect("body result");
            let seal = recorded.sealed_body();
            assert!(seal == &binding.sealed && recorded.sealed_at() == closed.at);
            assert!(recorded.seats() == selected && selected.len() == usize::from(seal.seats));
            assert!(
                seal.election_attempt_id == election.id()
                    && seal.election_attempt_sequence == election.sequence()
            );
            assert!(seal.sortition_request == *request && seal.beacon_pulse_id == draw.pulse_id);
            assert!(
                seal.assignment_root
                    == checked_parliament_assignment_plan_root_v1(
                        election.id(),
                        election.primaries(),
                        election.alternates(),
                        cap
                    )
                    .unwrap()
            );
            let roster = recorded.roster_binding().copied();
            let root = anonymous_roster_root_v1(&AnonymousParliamentRosterRootPreimageV1 {
                election_attempt_id: election.id(),
                assignments: selected,
                anonymous_ballot: roster,
            })
            .unwrap();
            assert!(
                root == seal.roster_root
                    && seal.body_instance_id
                        == checked_anonymous_body_instance_id_v1(election.id(), &root).unwrap()
            );
            let mut last = closed.at;
            for phase in recorded.phases() {
                assert!(
                    phase.entered_at.height >= last.height
                        && phase.entered_at.height <= binding.result_height
                );
                assert!(phase.entered_at.timestamp_ms >= last.timestamp_ms);
                last = phase.entered_at;
            }
            if let Some(ballot) = binding.ballot() {
                let list = roster.expect("binding jury");
                assert!(list.seats == seal.seats && list.profile_id == ballot.closure.profile_id);
                assert!(list.list_digest == ballot.closure.list_digest);
                assert!(ballot.closure.opening_anchor.height >= last.height);
            } else {
                assert!(roster.is_none());
                assert_eq!(
                    recorded.finding().unwrap().concluded_at().unwrap().height,
                    binding.result_height
                );
            }
        }
    }
    assert_eq!(seen.len(), 8);
    assert!(seen.iter().eq(state.bodies.keys()) && seen.iter().eq(state.results.keys()));
}

// The original event is a positioned block-start output. Item 9 is not
// understood by the live candidate. Decode it only in this historical module.
#[derive(Encode, Decode)]
enum TerminalItem {
    #[codec(index = 9)]
    Enact,
}
#[derive(Encode, Decode)]
struct TerminalApplied {
    id: GovernanceAttemptId,
    item: TerminalItem,
    status: GovernanceAttemptStatusV1,
    stage: GovernanceStageV1,
    attempt_digest: Digest512,
    board: Option<LifecycleBoardDigestV1>,
}
#[derive(Encode, Decode)]
enum TerminalEvent {
    #[codec(index = 4)]
    Applied(TerminalApplied),
}
#[derive(Encode, Decode)]
struct HistoricalTerminal {
    anchor: GovernanceOutputAnchorV1,
    event: TerminalEvent,
}

// The original pass reported Certified at position 0, then Enacted at
// position 1. Derive the first preimage from immutable fields and the body
// results, check its independently archived digest, and only then apply the
// one historically observed successful outcome. This is not a policy for
// accepting or scheduling other transactions.
fn replay_enactment(bytes: &[u8], window: &archive::Window) {
    use iroha_data_model::governance::anonymous_ballot::GovernanceLifecycleItemV1;
    let mut certified: Enacted = decode_adaptive(bytes).unwrap();
    let (seal, before) = window.certified.as_ref().unwrap();
    assert!(matches!(
        before.item,
        GovernanceLifecycleItemV1::CloseBallot {
            body: ParliamentBody::PolicyJury
        }
    ));
    assert!(before.governance_attempt_id == certified.attempt.id);
    assert_eq!(before.stage, GovernanceStageV1::Enactment);
    assert_eq!(before.status, GovernanceAttemptStatusV1::Certified);
    assert!(certified.rejection.is_none());
    assert!(window.closure.as_ref().unwrap().closure_anchor == *seal);
    let certificate = Certificate {
        purpose: certified.purpose.clone(),
        content: certified.attempt.proposal_content_id,
        id: certified.attempt.id,
        sequence: certified.attempt.sequence,
        risk: certified.attempt.risk_tier,
        policy: certified.policy.clone(),
        bindings: certified.results.values().cloned().collect(),
        effect: certified.effect,
        head: certified.head,
    };
    assert!(
        encode_adaptive(&certificate) == encode_adaptive(certified.certificate.as_ref().unwrap())
    );
    certified.certificate = Some(certificate);
    certified.execution = None;
    certified.attempt.status = GovernanceAttemptStatusV1::Certified;
    assert!(attempt_state_digest_v1(&certified).unwrap() == before.attempt_state_digest);
    let terminal = window.terminal.as_ref().unwrap();
    let GovernanceOutputAnchorV1::Pass(at) = terminal.anchor else {
        panic!("terminal slot")
    };
    assert_eq!(at.position, seal.position.checked_add(1).unwrap());
    assert!(at.height == seal.height && at.timestamp_ms == seal.timestamp_ms);
    let TerminalEvent::Applied(last) = &terminal.event;
    assert!(last.id == certified.attempt.id && last.status == GovernanceAttemptStatusV1::Enacted);
    certified.execution = Some(AnonymousExecutionV1 {
        at,
        outcome: AnonymousExecutionOutcomeV1::Enacted,
    });
    certified.attempt.status = GovernanceAttemptStatusV1::Enacted;
    assert!(attempt_state_digest_v1(&certified).unwrap() == last.attempt_digest);
    assert!(encode_adaptive(&certified) == bytes);
    // A different anchor must fail even when the outcome and body set match.
    certified.execution.as_mut().unwrap().at.position = seal.position;
    assert!(attempt_state_digest_v1(&certified).unwrap() != last.attempt_digest);
}

fn replay(archive_path: &Path, evidence_path: &Path, cuts: &finality::Cuts, emit: bool) -> Value {
    use sha2::{Digest, Sha256};
    let proof = evidence::replies(cuts, evidence_path, "rows", 17);
    let windows = archive::windows(archive_path);
    let schedule = archive::schedule(archive_path, proof.rows[16].value.as_deref().unwrap());
    let mut statements = Vec::new();
    let cert: TairaKeyedStateCertificateV1 =
        decode_adaptive(&schedule).expect("decode public schedule");
    assert_eq!(encode_adaptive(&cert), schedule);
    cert.verify().expect("public schedule signatures");
    assert_eq!(cert.plan.change_set.effective_height, 17201);
    let plan_id = cert.plan.id().unwrap();
    // Terminal state digests from the public LifecycleApplied items at position 1.
    // Pin these independently of the supplied private proof and arbitrary file ordering.
    let references = [
        (
            21669_u64,
            "aad024c8e4059c721cdda0ede5a34bef8e6b81f6074c3a14f73b95a8a810062e",
            "c4401ae91c2204a87e1d72b4b129bff76c618b155833fb7751f8d4fdb65cb2ce",
            "0bc21f9da4dde3db618a3c48e0b07f1c68a1788160decaaf56f2c57a3a0f1d7c254905e3365f4416ea6583bd18ae3042046f56daafdd45a8fabf0debdc8ceddb",
        ),
        (
            18071_u64,
            "e62b37a2ccf44cd549e1c1c39f736d76373a7adf357cc40cc1bda358ec9c7529",
            "1aa11c0a5a55fb03845e3c64f5eae3f2cbc31ec85e7699d6afa03a60cc96e9d4",
            "78bb5b87bb0e1bc3ea5589f918b3afebb58fca7363c30cd645b138732f07c4d61027d1702c2e9633ebe37842f387b20611fcbb5121b3f4dd989ab46ab4ab9de8",
        ),
    ];

    let mut keys = BTreeMap::new();
    keys.insert(
        StateKeyV1 {
            table: "world.runtime_selection".into(),
            key: Vec::new(),
        },
        true,
    );
    let mut first = None;
    for (row, (h, ..)) in proof.rows.iter().zip(references) {
        let state: Enacted = decode_adaptive(row.value.as_deref().unwrap()).unwrap();
        rules::verify(&state, &cert.plan.network_id, &windows[&h]);
    }
    for (row, (h, attempt, content, expected_digest)) in proof.rows.iter().zip(references) {
        let bytes = row.value.as_deref().expect("row present");
        assert!(decode_adaptive::<AnonymousParliamentAttemptStateV1>(bytes).is_err());
        let state: Enacted = decode_adaptive(bytes).expect("historical row");
        assert!(row.position.table == "world.parliament_anonymous_attempts");
        assert!(row.position.key == encode_adaptive(&state.attempt.id));
        assert!(encode_adaptive(&state) == bytes);
        let digest = attempt_state_digest_v1(&state).expect("typed state digest");
        assert_eq!(hex::encode(digest.as_bytes()), expected_digest);
        let HistoricalPurpose::TairaTestnet(binding) = &state.purpose;
        assert_eq!(binding.activation_plan, plan_id);
        assert_eq!(
            hex::encode(binding.profile),
            "ec5b1740b172dcbc58029e47fc15c127840230bc6c606496254c3eb43646da3f"
        );
        assert_eq!(binding.owner_authorization, cert.plan.authorization_digest);
        if let Some(prior) = first.replace(state.purpose.clone()) {
            assert!(prior == state.purpose);
        }
        let a = &state.attempt;
        assert_eq!(a.id.to_hex(), attempt);
        assert_eq!(a.proposal_content_id.to_hex(), content);
        assert_eq!(a.sequence, 0);
        assert_eq!(a.status, GovernanceAttemptStatusV1::Enacted);
        assert_eq!(a.stage, GovernanceStageV1::Enactment);
        assert!(state.rejection.is_none());
        check_seals(&state, &cert.plan.network_id, h);
        let execution = state.execution.expect("execution");
        assert_eq!((execution.at.height, execution.at.position), (h, 1));
        assert_eq!(execution.outcome, AnonymousExecutionOutcomeV1::Enacted);
        let c = state.certificate.as_ref().expect("stored certificate");
        assert!(
            c.purpose == state.purpose
                && c.content == a.proposal_content_id
                && c.id == a.id
                && c.sequence == a.sequence
                && c.risk == a.risk_tier
                && c.policy == state.policy
                && c.effect == state.effect
                && c.head == state.head
        );
        assert_eq!(c.bindings.len(), state.results.len());
        assert_eq!(c.bindings.len(), 8);
        c.policy.validate().expect("frozen policy");
        assert!(state.locked && state.redraws == 0);
        assert!(
            state
                .results
                .keys()
                .copied()
                .eq(c.bindings.iter().map(|b| b.sealed.body))
        );
        let mut instances = BTreeSet::new();
        let mut elections = BTreeSet::new();
        let mut requests = BTreeSet::new();
        for binding in &c.bindings {
            assert!(state.results.get(&binding.sealed.body) == Some(binding));
            assert!(instances.insert(binding.sealed.body_instance_id));
            assert!(elections.insert(binding.sealed.election_attempt_id));
            assert!(requests.insert(binding.sealed.sortition_request.id));
            assert!(binding.result_height <= h);
            if binding.sealed.body == ParliamentBody::PolicyJury {
                let closure = &binding.ballot().expect("Policy jury ballot").closure;
                assert!(closure.network_id == cert.plan.network_id);
                assert!(closure.proposal_digest == state.proposal_digest);
                assert_eq!(
                    (
                        closure.aye,
                        closure.nay,
                        closure.abstain,
                        closure.accepted_ballots
                    ),
                    (5, 0, 0, 5)
                );
                assert_eq!(
                    (
                        closure.closure_anchor.height,
                        closure.closure_anchor.position
                    ),
                    (h, 0)
                );
                assert_eq!(
                    closure.closure_anchor.timestamp_ms,
                    execution.at.timestamp_ms
                );
            }
        }
        let window = &windows[&h];
        replay_enactment(bytes, window);
        let raw = window.proposal.clone();
        let terminal = window.terminal.as_ref().unwrap();
        let GovernanceOutputAnchorV1::Pass(at) = terminal.anchor else {
            panic!("wrong final anchor")
        };
        let TerminalEvent::Applied(last) = &terminal.event;
        assert!(last.id == a.id && last.status == a.status && last.stage == a.stage);
        assert!(last.attempt_digest == digest && last.board.is_none() && at == execution.at);
        let proposal: ProposalKind = decode_adaptive(&raw).expect("SCCP proposal");
        assert!(matches!(proposal, ProposalKind::SccpRouteGovernance(_)));
        assert!(encode_adaptive(&proposal) == raw);
        assert!(proposal_digest_v1(&proposal).unwrap() == state.proposal_digest);
        assert!(ProposalContentId::derive_checked_v1(&proposal).unwrap() == a.proposal_content_id);
        assert!(a.has_canonical_id());
        assert!(proposal.checked_effect_preimage_hash_v1().unwrap() == state.effect);
        let expected = match state.head {
            GovernanceExpectedHeadV1::Absent(head) => head.subject_id,
            GovernanceExpectedHeadV1::Present(head) => {
                assert_ne!(head.version, 0);
                assert!(head.head_root != [0; 32]);
                head.subject_id
            }
        };
        assert!(proposal.governed_subject_id_v1().unwrap() == expected);

        let (board, mut registrations) =
            historical_inputs(&state, &proposal, h, &mut keys, &proof, window);
        registrations.sort_unstable();
        let mut aggregate = Sha256::new();
        for row_digest in registrations {
            aggregate.update(row_digest);
        }
        let ProposalKind::SccpRouteGovernance(sccp) = &proposal else {
            panic!()
        };
        statements.push(json!({
            "height":h, "proposal_content_id":(a.proposal_content_id.to_hex()),
            "attempt_sha256":(hash(bytes)),"board_sha256":board,"proposal_sha256":(hash(&raw)),
            "actions_sha256":(hash(&encode_adaptive(&sccp.proposal.actions))),
            "closure_sha256":(hash(&encode_adaptive(window.closure.as_ref().unwrap()))),
            "lifecycle_sha256":(hash(&window.lifecycle)),
            "certificate_sha256":(hash(&encode_adaptive(c))),
            "execution_sha256":(hash(&encode_adaptive(&execution))),
            "effect_preimage_hash":(hex::encode(state.effect)),
            "attempt_digest":(hex::encode(digest.as_bytes())),
            "registration_rows_sha256":(hex::encode(aggregate.finalize()))
        }));
        let other = if h == 18071 { 21669 } else { 18071 };
        let wrong: ProposalKind = decode_adaptive(&windows[&other].proposal).unwrap();
        assert!(proposal_digest_v1(&wrong).unwrap() != state.proposal_digest);
        assert!(ProposalContentId::derive_checked_v1(&wrong).unwrap() != a.proposal_content_id);
        let mut changed: Enacted = decode_adaptive(bytes).unwrap();
        let HistoricalPurpose::TairaTestnet(purpose) = &mut changed.purpose;
        purpose.activation_plan[0] ^= 1;
        assert!(attempt_state_digest_v1(&changed).unwrap() != digest);
        assert!(
            c.bindings
                .iter()
                .any(|b| b.sealed.body == ParliamentBody::PolicyJury && b.result_height == h)
        );
        let validated = c
            .bindings
            .iter()
            .filter(|b| b.validate(c.content, c.id, c.risk, &c.policy).is_ok())
            .count();
        assert_eq!(validated, c.bindings.len());
    }

    assert!(keys.len() == 17);

    for ((key, present), row) in keys.iter().zip(&proof.rows) {
        assert!(key == &row.position && *present == row.value.is_some());
    }
    assert!(keys.values().filter(|v| !**v).count() == 2);
    assert!(
        keys.keys()
            .all(|key| StateKeyV1::valid_table_id(&key.table))
    );
    let sccp = evidence::replies(cuts, evidence_path, "sccp", 8);
    let destination = evidence::replies(cuts, evidence_path, "destination", 1);
    effects::verify(&windows, &sccp, &destination).expect("historic route effect mismatch");
    assert!(
        sccp.rows[0].position == proof.rows[16].position
            && sccp.rows[0].value == proof.rows[16].value
    );
    let HistoricalPurpose::TairaTestnet(scope) = first.unwrap();
    statements.reverse();
    let report = json!({"version":1,"kind":"taira_testnet","profile":(hex::encode(scope.profile)),
        "activation_plan":(hex::encode(scope.activation_plan)),
        "owner_authorization":(hex::encode(scope.owner_authorization)),
        "schedule_sha256":(hash(&schedule)),"rows_sha256":(hash(&norito::encode_canonical(&proof).unwrap())),
        "sccp_sha256":(hash(&norito::encode_canonical(&sccp).unwrap())),
        "destination_sha256":(hash(&norito::encode_canonical(&destination).unwrap())),
        "executions":statements});
    let pinned: Value = norito::json::from_str(include_str!("pins.json")).unwrap();
    assert!(report == pinned, "receipt mismatch");
    if emit {
        evidence::install(
            evidence_path,
            &[
                ("plan.bin", &schedule),
                ("proposal-18071.bin", &windows[&18071].proposal),
                ("proposal-21669.bin", &windows[&21669].proposal),
            ],
        );
    }
    report
}

use iroha_data_model::{
    account::AccountId,
    governance::anonymous_ballot::{
        AnonymousBallotCorpusEntryV1, AnonymousBallotEnvelopeV1, BallotChoiceV1,
        RegisterParliamentCredentialV1, SealedCredentialListPublishedV1, SealedRegistrationPairV1,
        digests::{corpus_root_v1, envelope_digest_v1, registration_mapping_digest_v1},
    },
    sccp::governance::SccpGovernanceActionV1,
    sumeragi_finality::keyed_state::StateKeyV1,
};

fn historical_inputs(
    state: &Enacted,
    proposal: &ProposalKind,
    height: u64,
    keys: &mut BTreeMap<StateKeyV1, bool>,
    rows: &KeyedStateRowsV1,
    window: &archive::Window,
) -> (String, Vec<[u8; 32]>) {
    use SccpGovernanceActionV1::*;
    let ProposalKind::SccpRouteGovernance(sccp) = proposal else {
        panic!("wrong proposal")
    };
    let body = &state.bodies[&ParliamentBody::PolicyJury];
    let seal = body.sealed_body();
    let closure = &state.results[&ParliamentBody::PolicyJury]
        .ballot()
        .unwrap()
        .closure;
    assert!(sccp.proposal.network_id == closure.network_id);
    assert!(sccp.proposal.base_revisions.len() == 2);
    assert!(matches!(
        (height, sccp.proposal.actions.as_slice()),
        (
            18071,
            [
                ActivateLightClientProfile(_),
                ActivateLightClientProfile(_),
                RegisterRoute(_)
            ]
        ) | (21669, [InitializeLightClient(_), ActivateRevision(_)])
    ));
    assert!(window.closure.as_ref() == Some(closure));
    let publication = window.publication.as_ref().unwrap();
    let context = &publication.body_context;
    assert!(
        context.body_role == ParliamentBody::PolicyJury
            && context.network_id == closure.network_id
            && context.governance_attempt_id == state.attempt.id
            && context.election_attempt_id == seal.election_attempt_id
            && publication.body_instance_id == seal.body_instance_id
            && publication.roster_root == seal.roster_root
            && publication.list_digest == closure.list_digest
            && publication.registration_mapping_digest == closure.registration_mapping_digest
    );
    let list = publication.sealed_list_bytes.decode_list().unwrap();
    assert!(list.seats == 5 && list.profile_id == closure.profile_id);
    let mut request = |table: &str, key: Vec<u8>, present: bool| {
        let pos = StateKeyV1 {
            table: format!("world.parliament_anonymous_{table}"),
            key,
        };
        assert!(keys.insert(pos, present).is_none());
    };
    request("attempts", encode_adaptive(&state.attempt.id), true);
    request("due", encode_adaptive(&state.attempt.id), false);
    request("boards", encode_adaptive(&closure.scope), true);
    let mut seated = body
        .seats()
        .iter()
        .map(|s| s.assignment_id)
        .collect::<BTreeSet<_>>();
    assert!(seated.len() == 5);
    let mut reg_hashes = Vec::new();
    let mut ledger = RegistrationLedgerV1::new(publication.body_context).unwrap();
    let mut pairs = Vec::new();
    for source in &window.registrations {
        let h = source.height;
        assert!(h <= body.sealed_at().height);
        let account = source.member.clone();
        let member: AccountId = decode_adaptive(&account).unwrap();
        assert!(encode_adaptive(&member) == account);
        let wire = source.wire.clone();
        let input: RegisterParliamentCredentialV1 = decode_adaptive(&wire).unwrap();
        assert!(encode_adaptive(&input) == wire);
        assert!(
            input.governance_attempt_id == state.attempt.id
                && input.election_attempt_id == seal.election_attempt_id
        );
        let assignment_id =
            AssignmentId::derive_checked_v1(input.election_attempt_id, &member).unwrap();
        assert!(seated.remove(&assignment_id));
        reg_hashes.push(verify_registration(
            rows,
            &mut ledger,
            assignment_id,
            &member,
            &input,
            source,
        ));
        request("registrations", encode_adaptive(&assignment_id), true);
        pairs.push(SealedRegistrationPairV1 {
            assignment_id,
            commitment: input.registration.commitment,
        });
    }
    assert!(seated.is_empty());
    let mapping = |pairs: &[SealedRegistrationPairV1]| {
        registration_mapping_digest_v1(&list, &closure.list_digest, pairs).ok()
    };
    assert!(mapping(&pairs) == Some(closure.registration_mapping_digest));
    assert!(mapping(&pairs[1..]).is_none());
    let mut switched = pairs.clone();
    switched[0].commitment = pairs[1].commitment;
    switched[1].commitment = pairs[0].commitment;
    assert!(mapping(&switched) != Some(closure.registration_mapping_digest));
    let mut inputs = Vec::new();
    let mut entries = Vec::new();
    for (h, index, wire) in window.ballots.iter().cloned() {
        assert!(closure.casting_clock_height < h && h < height);
        let ballot = AnonymousBallotEnvelopeV1::decode_canonical_bounded(&wire).unwrap();
        assert!(
            ballot.network_id == closure.network_id && ballot.ballot.vote == BallotChoiceV1::Aye
        );
        let digest = envelope_digest_v1(&wire).unwrap();
        inputs.push((h, index, wire));
        entries
            .push(AnonymousBallotCorpusEntryV1::from_envelope(&ballot, digest, h, index).unwrap());
    }
    let root = |entries: &[AnonymousBallotCorpusEntryV1]| {
        corpus_root_v1(
            &closure.profile_id,
            &closure.scope,
            &closure.list_digest,
            &closure.policy_hash,
            entries,
        )
        .ok()
    };
    assert!(root(&entries) == Some(closure.corpus_root));
    let board = check_board(
        state,
        publication,
        ledger,
        rows,
        entries.clone(),
        inputs,
        window,
    );
    assert!(root(&entries[1..]) != Some(closure.corpus_root));
    entries.swap(0, 1);
    assert!(root(&entries).is_none());
    (board, reg_hashes)
}

// Historical purpose is an inert record. Never pass it to modern dispatch.
use iroha_data_model::{
    governance::{
        GovernanceAnchorV1,
        anonymous_ballot::{
            AuthenticatedBallotContextV1, BallotCastingClockV1, BallotClosureRecordV1,
            LifecycleBoardDigestV1, ParliamentCredentialRecordV1, ParliamentCredentialSourceV1,
            digests::BOARD_RECORD_TAG_V1,
            framing::{enc, frame_digest},
        },
        types::{BodyInstanceId, DeliberationPhaseV1},
    },
    transaction::TransactionEntrypoint,
};
use iroha_parliament_ballot::{
    board::RegistrationLedgerV1,
    context::ScopedBallotContextV1,
    corpus::ClosureAnchorsV1,
    replay::{
        FullVerificationRequestV1, FullVerificationV1, RecordedBallotResultV1, ReplayBallotV1,
        ReplayBlockV1, verify_full_v1,
    },
};

#[derive(Clone, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(
    name = "iroha_data_model::governance::anonymous_ballot::ParliamentBallotBoardRecordV1"
)]
struct HistoricalBoard {
    purpose: HistoricalPurpose,
    context: AuthenticatedBallotContextV1,
    body_instance_id: BodyInstanceId,
    proposal_content_id: ProposalContentId,
    roster_root: Digest512,
    registration_mapping_digest: Digest512,
    sealed_timestamp_ms: u64,
    opening_at_ms: Option<u64>,
    opening: Option<GovernanceAnchorV1>,
    casting_clock: Option<BallotCastingClockV1>,
    entries: Vec<AnonymousBallotCorpusEntryV1>,
    closure: Option<BallotClosureRecordV1>,
}

fn value<'a>(proof: &'a KeyedStateRowsV1, suffix: &str, key: Vec<u8>) -> &'a [u8] {
    let pos = StateKeyV1 {
        table: format!("world.parliament_anonymous_{suffix}"),
        key,
    };
    let i = proof
        .rows
        .binary_search_by_key(&&pos, |row| &row.position)
        .unwrap();
    proof.rows[i].value.as_deref().unwrap()
}

fn verify_registration(
    rows: &KeyedStateRowsV1,
    ledger: &mut RegistrationLedgerV1,
    assignment: AssignmentId,
    member: &AccountId,
    registration: &RegisterParliamentCredentialV1,
    source: &archive::Registration,
) -> [u8; 32] {
    use sha2::{Digest, Sha256};
    let h = source.height;
    let input_index = source.index;
    let instruction_index = source.instruction;
    let raw = source.entry.clone();
    let entry: TransactionEntrypoint = decode_adaptive(&raw).unwrap();
    assert!(encode_adaptive(&entry) == raw);
    let TransactionEntrypoint::External(tx) = &entry else {
        panic!()
    };
    assert!(tx.authority() == member);
    let row = ParliamentCredentialRecordV1 {
        commitment: registration.registration.commitment,
        authorization: registration.registration.authorization,
        source: ParliamentCredentialSourceV1 {
            height: h,
            input_index,
            instruction_index,
            entrypoint_hash: tx.hash_as_entrypoint(),
        },
    };
    let stored = value(rows, "registrations", encode_adaptive(&assignment));
    assert!(stored == encode_adaptive(&row));
    let decoded: ParliamentCredentialRecordV1 = decode_adaptive(stored).unwrap();
    assert!(row == decoded);
    let accepted = ledger
        .register(member, assignment, &registration.registration)
        .expect("credential proof");
    assert!(accepted.commitment == row.commitment && accepted.authorization == row.authorization);
    assert!(
        ledger
            .register(member, assignment, &registration.registration)
            .is_err()
    );
    Sha256::digest(stored).into()
}

fn check_board(
    state: &Enacted,
    publication: &SealedCredentialListPublishedV1,
    ledger: RegistrationLedgerV1,
    rows: &KeyedStateRowsV1,
    entries: Vec<AnonymousBallotCorpusEntryV1>,
    inputs: Vec<(u64, u32, Vec<u8>)>,
    window: &archive::Window,
) -> String {
    let role = ParliamentBody::PolicyJury;
    let body = &state.bodies[&role];
    let seal = body.sealed_body();
    let ballot = state.results[&role].ballot().unwrap();
    let closure = &ballot.closure;
    let seated = body
        .seats()
        .iter()
        .map(|s| s.assignment_id)
        .collect::<Vec<_>>();
    let roster = ledger.seal(&seated).unwrap();
    assert!(
        roster
            .published(seal.body_instance_id, seal.roster_root)
            .unwrap()
            == *publication
    );
    let policy = state
        .policy
        .ballot_policy(state.attempt.risk_tier, role)
        .unwrap();
    let context = std::sync::Arc::new(
        ScopedBallotContextV1::build(
            publication.body_context,
            state.proposal_digest,
            seal.body_instance_id,
            roster.list(),
            policy,
        )
        .unwrap(),
    );
    assert!(context.scope() == &closure.scope && context.policy_hash() == &closure.policy_hash);
    let mut board = HistoricalBoard {
        purpose: state.purpose.clone(),
        context: context.context().clone(),
        body_instance_id: seal.body_instance_id,
        proposal_content_id: state.attempt.proposal_content_id,
        roster_root: seal.roster_root,
        registration_mapping_digest: publication.registration_mapping_digest,
        sealed_timestamp_ms: body.sealed_at().timestamp_ms,
        opening_at_ms: None,
        opening: None,
        casting_clock: None,
        entries: Vec::new(),
        closure: None,
    };
    let mut updates = window.updates.iter();
    let mut receipt = |board: &HistoricalBoard, tag: u32| {
        let (item, stored) = updates.next().unwrap();
        assert_eq!(&encode_adaptive(item)[..4], &tag.to_le_bytes());
        let digest = frame_digest(BOARD_RECORD_TAG_V1, &[&enc(board).unwrap()]).unwrap();
        assert!(stored.scope == closure.scope && stored.record_digest == digest);
    };
    receipt(&board, 5);
    let reflection = body
        .phases()
        .iter()
        .find(|p| p.phase == DeliberationPhaseV1::Reflection)
        .unwrap()
        .entered_at;
    let notice = board
        .sealed_timestamp_ms
        .checked_add(state.policy.binding.as_ref().unwrap().vote_notice_ms)
        .unwrap();
    board.opening_at_ms = Some(reflection.timestamp_ms.max(notice));
    receipt(&board, 3);
    assert!(closure.opening_anchor.timestamp_ms >= board.opening_at_ms.unwrap());
    let (opening_at, opened) = window.opened.as_ref().unwrap();
    assert!(
        opened.body_context == publication.body_context
            && opened.body_instance_id == board.body_instance_id
    );
    assert!(opened.scope == closure.scope && opened.policy_hash == closure.policy_hash);
    assert!(
        opened.opening_at_ms == board.opening_at_ms.unwrap()
            && *opening_at == closure.opening_anchor
    );
    let (clock_height, clock_ms, clock) = window.clock.as_ref().unwrap();
    assert!(
        *clock_height == closure.casting_clock_height
            && *clock_ms == closure.casting_clock_timestamp_ms
    );
    assert!(
        clock.scope == closure.scope
            && clock_ms.checked_add(clock.casting_window_ms) == Some(clock.closing_ms)
    );
    board.opening = Some(closure.opening_anchor);
    receipt(&board, 8);
    board.casting_clock = Some(BallotCastingClockV1 {
        height: closure.casting_clock_height,
        timestamp_ms: closure.casting_clock_timestamp_ms,
    });
    board.entries = entries;
    board.closure = Some(closure.clone());
    receipt(&board, 7);
    assert!(updates.next().is_none());
    let stored = value(rows, "boards", encode_adaptive(&closure.scope));
    let decoded: HistoricalBoard = decode_adaptive(stored).unwrap();
    assert!(encode_adaptive(&decoded) == stored && encode_adaptive(&board) == stored);
    let mut clone = board.clone();
    clone.entries.swap(0, 1);
    assert!(encode_adaptive(&clone) != stored);
    let request = FullVerificationRequestV1 {
        context,
        seal: publication.clone(),
        other_scopes: vec![],
        proposal_content_id: board.proposal_content_id,
        anchors: ClosureAnchorsV1 {
            opening: closure.opening_anchor,
            casting_clock_height: closure.casting_clock_height,
            casting_clock_timestamp_ms: closure.casting_clock_timestamp_ms,
            closure: closure.closure_anchor,
        },
        closure_record: closure.clone(),
        certified_result_root: Some(ballot.result_root),
    };
    let mut blocks = Vec::new();
    for h in closure.opening_anchor.height..=closure.closure_anchor.height {
        let timestamp_ms = window.timestamps[&h];
        let ballots = inputs
            .iter()
            .filter(|(height, _, _)| *height == h)
            .map(|(_, index, raw)| ReplayBallotV1 {
                input_index: *index,
                envelope: raw.clone(),
                recorded: RecordedBallotResultV1::Accepted,
            })
            .collect();
        blocks.push(ReplayBlockV1 {
            height: h,
            timestamp_ms,
            ballots,
        });
    }
    assert!(blocks.len() == 8 && blocks.iter().map(|b| b.ballots.len()).sum::<usize>() == 5);
    let verdict = verify_full_v1(&request, blocks.into_iter().map(Ok));
    let FullVerificationV1::IndependentFullVerification(checked) = verdict else {
        panic!("ballot verification refused")
    };
    assert!(checked.blocks == 8 && checked.ballots_verified == 5 && checked.accepted == 5);
    assert!(checked.result_root == ballot.result_root && checked.closure_record == *closure);
    hash(stored)
}

fn main() {
    // Suppress panic payloads that might contain ledger values. Only the source location is safe.
    std::panic::set_hook(Box::new(|panic| {
        if let Some(at) = panic.location() {
            let file = Path::new(at.file()).file_name().unwrap().to_string_lossy();
            eprintln!("Verification refused in {} at line {}", file, at.line());
        }
    }));
    let args = std::env::args_os().skip(1).collect::<Vec<_>>();
    let authority = args.len() == 10 && args[0] == "--check-authority";
    let emit = args.len() == 5 && args[4] == "--emit-proposals";
    assert!(args.len() == 4 || emit || authority);
    let result = std::thread::Builder::new()
        .stack_size(64 << 20)
        .spawn(move || {
            iroha_data_model::account::address::set_chain_discriminant(369);
            if authority {
                let tail: Vec<_> = args[6..].iter().map(Path::new).collect();
                let cuts = finality::verify_chain(Path::new(&args[4]), Path::new(&args[5]), &tail);
                let report = authority::verify(
                    Path::new(&args[1]),
                    Path::new(&args[2]),
                    Path::new(&args[3]),
                    &cuts,
                );
                println!("{}", norito::json::to_json(&report).unwrap());
                return;
            }
            let cuts = finality::verify(Path::new(&args[2]), Path::new(&args[3]));
            let report = replay(Path::new(&args[0]), Path::new(&args[1]), &cuts, emit);
            println!("{}", norito::json::to_json(&report).unwrap());
        })
        .unwrap()
        .join();
    if result.is_err() {
        std::process::exit(1);
    }
}
