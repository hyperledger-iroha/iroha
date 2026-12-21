//! Offline adapter to the retained draw implementation. The module files are
//! pinned and staged by replay.py. Never used to allocate a new committee.
use iroha_core::governance::{
    self,
    parliament_anonymous::{AnonymousGenerationStatusV1, AnonymousGenerationV1},
};
use iroha_data_model::{
    NetworkId,
    governance::{anonymous_ballot::FrozenParliamentAttemptPolicyV1, types::ParliamentBody},
};

#[allow(dead_code)]
mod draw;

struct Sizing<'a>(&'a FrozenParliamentAttemptPolicyV1);

impl draw::ParliamentDrawSizingV1 for Sizing<'_> {
    fn target_seats(&self, body: ParliamentBody) -> usize {
        self.0
            .required_body(body)
            .map_or(0, |required| usize::from(required.target_seats))
    }

    fn alternates(&self, body: ParliamentBody) -> usize {
        self.0
            .required_body(body)
            .map_or(0, |required| usize::from(required.alternate_cap))
    }
}

/// Recompute the ranked allocation including the minimum feasible cross-body cap.
/// Candidate eligibility before the snapshot is a separate World-state predicate.
pub fn verify(
    network: &NetworkId,
    generation: &AnonymousGenerationV1,
    policy: &FrozenParliamentAttemptPolicyV1,
) {
    let AnonymousGenerationStatusV1::Drawn(pulse) = generation.status() else {
        panic!("missing draw");
    };
    let bodies: Vec<_> = generation
        .elections()
        .iter()
        .map(|election| election.body())
        .collect();
    let bound = u32::try_from(bodies.len())
        .unwrap()
        .min(policy.sortition_policy.max_cross_body_assignment_cap);
    let plan = draw::derive_bounded_body_plan_checked_v1(
        &Sizing(policy),
        network,
        generation.slot(),
        &pulse.pulse_output,
        generation.candidates(),
        &bodies,
        bound,
    )
    .expect("bounded draw")
    .expect("feasible allocation");
    assert_eq!(Some(plan.assignment_cap), pulse.assignment_cap);
    assert_eq!(plan.rosters.len(), bodies.len());
    for election in generation.elections() {
        let roster = &plan.rosters[&election.body()];
        let request = election.request();
        assert!(roster.body == election.body() && roster.pulse_height == generation.slot());
        assert_eq!(roster.candidate_count, request.candidate_count);
        assert_eq!(
            roster.members.len(),
            request.target_seats.min(request.candidate_count) as usize
        );
        assert!(!roster.members.is_empty());
        assert!(
            election
                .primaries()
                .iter()
                .map(|seat| &seat.member)
                .eq(&roster.members)
        );
        assert!(
            election
                .alternates()
                .iter()
                .map(|seat| &seat.member)
                .eq(&roster.alternates)
        );
    }
}
