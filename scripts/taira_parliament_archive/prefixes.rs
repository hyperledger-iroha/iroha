//! Reconstruct every pre-certification state that left a block-start receipt.
//! The original reducer's nested record fields are private. These are typed
//! projections for the original wire image, round-tripped through its native
//! readers before each digest. No live-state mutation or live purpose exists.
use super::*;
use iroha_core::governance::parliament_anonymous::{
    AnonymousElectionClosedV1, AnonymousElectionV1, AnonymousFindingDecisionV1, AnonymousPhaseV1,
};
use iroha_data_model::governance::{
    anonymous_ballot::{AnonymousRosterBindingV1, AnonymousSealedBodyV1, LifecycleAppliedV1},
    types::{ParliamentSeatAssignmentV1, SortitionRequestV1},
};

#[derive(Encode, Decode)]
struct Qualification {
    created: u64,
    started: Option<GovernanceAnchorV1>,
    early: Option<u64>,
    ended: Option<GovernanceAnchorV1>,
}
#[derive(Encode, Decode)]
struct Election {
    sequence: u32,
    request: SortitionRequestV1,
    primaries: Vec<ParliamentSeatAssignmentV1>,
    alternates: Vec<ParliamentSeatAssignmentV1>,
    accepted: BTreeSet<AssignmentId>,
    declined: BTreeSet<AssignmentId>,
    closed: Option<AnonymousElectionClosedV1>,
}
#[derive(Encode, Decode)]
struct Generation {
    request_height: u64,
    slot: u64,
    candidates: Vec<AccountId>,
    elections: Vec<AnonymousElectionV1>,
    status: AnonymousGenerationStatusV1,
}
#[derive(Encode, Decode)]
struct Finding {
    excluded: BTreeSet<AssignmentId>,
    endorsements: BTreeMap<AssignmentId, [u8; 32]>,
    decision: Option<AnonymousFindingDecisionV1>,
    concluded: Option<GovernanceAnchorV1>,
}
#[derive(Encode, Decode)]
struct Body {
    sealed: AnonymousSealedBodyV1,
    sealed_at: GovernanceAnchorV1,
    seats: Vec<ParliamentSeatAssignmentV1>,
    roster: Option<AnonymousRosterBindingV1>,
    phases: Vec<AnonymousPhaseV1>,
    finding: Option<Finding>,
}
fn roundtrip<T: Encode, U: Decode + Encode>(source: &T) -> U {
    let bytes = encode_adaptive(source);
    let copy: U = decode_adaptive(&bytes).expect("historical field");
    assert!(encode_adaptive(&copy) == bytes);
    copy
}

#[derive(Default)]
pub struct Inputs {
    pub invitations: BTreeMap<AssignmentId, u64>,
    pub endorsements: BTreeMap<AssignmentId, u64>,
}
impl Inputs {
    pub fn check(&self, state: &Enacted, at: GovernanceAnchorV1, pass: &LifecycleAppliedV1) {
        let occurred =
            |item: GovernanceAnchorV1| (item.height, item.position) <= (at.height, at.position);
        let mut image: Enacted = roundtrip(state);
        image.attempt.status = pass.status;
        image.attempt.stage = pass.stage;
        image.execution = None;
        if pass.status != GovernanceAttemptStatusV1::Certified {
            image.certificate = None;
        }
        let mut qualification: Qualification = roundtrip(&state.qualification);
        qualification.started = qualification.started.filter(|a| occurred(*a));
        qualification.ended = qualification.ended.filter(|a| occurred(*a));
        image.qualification = roundtrip(&qualification);

        // A pass precedes all ordinary transactions of its own block.
        image
            .generations
            .retain(|generation| generation.request_height() < at.height);
        image.locked = !image.generations.is_empty();
        for generation in &mut image.generations {
            let mut view: Generation = roundtrip(generation);
            let AnonymousGenerationStatusV1::Drawn(pulse) = &view.status else {
                panic!("missing draw")
            };
            let drawn = occurred(pulse.at);
            if !drawn {
                view.status = AnonymousGenerationStatusV1::AwaitingPulse;
            }
            for election in &mut view.elections {
                let mut invited: Election = roundtrip(election);
                assert!(invited.declined.is_empty());
                if !drawn {
                    invited.primaries.clear();
                    invited.alternates.clear();
                }
                invited
                    .accepted
                    .retain(|id| self.invitations[id] < at.height);
                invited.closed = invited.closed.filter(|close| occurred(close.at));
                *election = roundtrip(&invited);
            }
            *generation = roundtrip(&view);
        }
        image.bodies.retain(|_, body| occurred(body.sealed_at()));
        for body in image.bodies.values_mut() {
            let mut view: Body = roundtrip(body);
            view.phases.retain(|phase| occurred(phase.entered_at));
            if let Some(finding) = &mut view.finding {
                finding
                    .endorsements
                    .retain(|id, _| self.endorsements[id] < at.height);
                finding.decision = finding
                    .decision
                    .take()
                    .filter(|decision| decision.decided_ms < at.timestamp_ms);
                finding.concluded = finding.concluded.filter(|a| occurred(*a));
            }
            *body = roundtrip(&view);
        }
        image.results.retain(|role, result| {
            let anchor = if let Some(ballot) = result.ballot() {
                ballot.closure.closure_anchor
            } else {
                state.bodies[role]
                    .finding()
                    .unwrap()
                    .concluded_at()
                    .unwrap()
            };
            occurred(anchor)
        });
        assert!(attempt_state_digest_v1(&image).unwrap() == pass.attempt_state_digest);
    }
}
