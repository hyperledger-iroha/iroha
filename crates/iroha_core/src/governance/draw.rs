//! Deterministic future-beacon sortition utilities for on-chain bodies.
use crate::governance::sortition;
use iroha_config::parameters::actual::Governance;
use iroha_crypto::blake2::{Blake2b512, Digest as _};
use iroha_data_model::{NetworkId, account::AccountId, governance::types::ParliamentBody};
use std::collections::{BTreeMap, BTreeSet};

#[cfg(test)]
mod benchmarks;
mod checked;
mod matching;
pub(crate) use checked::{
    assembly_pool_checked_v1, derive_bounded_body_plan_checked_v1, pause_panel_ranking,
};
use matching::augment_alternate_matching;
/// Bodies selected before a narrow Policy Jury result can trigger a fresh Confirmation Jury.
#[cfg(test)]
const PRIMARY_PARLIAMENT_BODIES_V1: [ParliamentBody; 9] = [
    ParliamentBody::RulesCommittee,
    ParliamentBody::AgendaCouncil,
    ParliamentBody::InterestPanel,
    ParliamentBody::ReviewPanel,
    ParliamentBody::CoordinationCouncil,
    ParliamentBody::MpcCommittee,
    ParliamentBody::FmaCommittee,
    ParliamentBody::OversightCommittee,
    ParliamentBody::PolicyJury,
];
/// The seat target and alternate count of each body of a draw.
///
/// The baseline Parliament reads them from node configuration; the anonymous family from
/// the policy its attempt froze at admission.
pub(crate) trait ParliamentDrawSizingV1 {
    /// Seat target of `body`: the primaries drawn are this many, or every candidate.
    fn target_seats(&self, body: ParliamentBody) -> usize;
    /// Alternates drawn behind `body`'s primaries, at most the remaining candidates.
    fn alternates(&self, body: ParliamentBody) -> usize;
}

impl ParliamentDrawSizingV1 for Governance {
    fn target_seats(&self, body: ParliamentBody) -> usize {
        body_committee_size(self, body)
    }

    fn alternates(&self, _body: ParliamentBody) -> usize {
        self.parliament_alternate_size
    }
}

/// Deterministic simultaneous body assignment and its binding concentration cap.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ParliamentDrawPlan {
    /// Rosters derived from the committed candidate snapshot and future pulse.
    pub(crate) rosters: BTreeMap<ParliamentBody, ParliamentDrawRoster>,
    /// Smallest allocator-feasible maximum body invitations assigned to one citizen.
    pub(crate) assignment_cap: u32,
}
/// One attempt-local roster derived from a committed candidate snapshot and future pulse.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ParliamentDrawRoster {
    /// Body this roster belongs to.
    pub(crate) body: ParliamentBody,
    /// Finalized future-pulse height used for the draw.
    pub(crate) pulse_height: u64,
    /// Number of candidates in the committed snapshot.
    pub(crate) candidate_count: u32,
    /// Deterministically ordered primary members.
    pub(crate) members: Vec<AccountId>,
    /// Deterministically ordered alternates.
    pub(crate) alternates: Vec<AccountId>,
}
/// BLAKE2b state after the common domain and seed for one body's scores.
fn score_prefix(domain: &[u8], seed: &[u8; 64]) -> Blake2b512 {
    Blake2b512::new().chain_update(domain).chain_update(seed)
}

fn scored_output(prefix: &Blake2b512, account_id: &AccountId) -> [u8; 32] {
    use iroha_data_model::Encode;
    let digest = prefix.clone().chain_update(account_id.encode()).finalize();
    let mut output = [0u8; 32];
    output.copy_from_slice(&digest[..32]);
    output
}
/// Derive an attempt-local body plan from an exact precommitted candidate snapshot.
///
/// `pulse_height` and `future_beacon` must come from the finalized pulse named by
/// the corresponding sortition requests. The caller is responsible for checking
/// that `candidates` is the exact strictly ordered snapshot committed by every
/// request in `bodies`; this function defensively deduplicates without using the
/// caller's ordering as entropy.
#[must_use]
pub(crate) fn derive_attempt_body_plan_v1(
    gov_cfg: &Governance,
    network_id: &NetworkId,
    pulse_height: u64,
    future_beacon: &[u8; 32],
    candidates: &[AccountId],
    bodies: &[ParliamentBody],
) -> ParliamentDrawPlan {
    let candidates = candidate_snapshot(candidates);
    // Every body may invite a citizen once, so a cap of one invitation per body always
    // admits a plan.
    derive_body_plan(
        gov_cfg,
        network_id,
        pulse_height,
        future_beacon,
        &candidates,
        bodies,
        u32::try_from(bodies.len()).unwrap_or(u32::MAX),
    )
    .expect("a per-body invitation cap must admit every duplicate-free body plan")
}

/// Test oracle for [`derive_bounded_body_plan_checked_v1`]: the same bounded plan, ranked
/// with the infallible score. Node code derives bounded plans only through the checked
/// entrypoint, which retains original account-encoding refusals.
#[cfg(test)]
#[must_use]
pub(crate) fn derive_bounded_body_plan_v1(
    sizing: &dyn ParliamentDrawSizingV1,
    network_id: &NetworkId,
    pulse_height: u64,
    future_beacon: &[u8; 32],
    candidates: &[AccountId],
    bodies: &[ParliamentBody],
    maximum_cap: u32,
) -> Option<ParliamentDrawPlan> {
    let candidates = candidate_snapshot(candidates);
    let rankings = body_rankings(
        sizing,
        network_id,
        pulse_height,
        future_beacon,
        &candidates,
        bodies,
    );
    bounded_plan_from_rankings(
        sizing,
        &candidates,
        bodies,
        &rankings,
        pulse_height,
        smallest_feasible_assignment_cap(sizing, candidates.len(), bodies)..=maximum_cap,
    )
}

/// Derive a body plan within the supplied cross-body cap range, from an exact
/// precommitted candidate snapshot ranked per body in `rankings`, with the seat counts of
/// `sizing`.
///
/// The cap is the smallest under which any allocation exists. At that cap the plan is the
/// load-balanced selection of [`derive_attempt_body_plan_v1`] when it succeeds; otherwise
/// every body's invitations are matched together by augmenting paths in rank order, and
/// each body takes its best-ranked matched candidates as primaries. Returns `None`
/// when no supplied cap admits an allocation.
fn bounded_plan_from_rankings(
    sizing: &dyn ParliamentDrawSizingV1,
    candidates: &CandidateSnapshot<'_>,
    bodies: &[ParliamentBody],
    rankings: &[Vec<usize>],
    pulse_height: u64,
    mut caps: std::ops::RangeInclusive<u32>,
) -> Option<ParliamentDrawPlan> {
    let candidate_count = u32::try_from(candidates.len()).unwrap_or(u32::MAX);
    caps.find_map(|assignment_cap| {
        try_derive_body_plan_with_cap(
            sizing,
            candidates,
            bodies,
            rankings,
            pulse_height,
            candidate_count,
            assignment_cap,
        )
        .or_else(|| {
            exact_body_plan_with_cap(
                sizing,
                candidates,
                bodies,
                rankings,
                pulse_height,
                candidate_count,
                assignment_cap,
            )
        })
    })
}

/// Canonical account order for positional rankings and roster reconstruction.
enum CandidateSnapshot<'a> {
    Borrowed(&'a [AccountId]),
    Sorted(Vec<&'a AccountId>),
}

impl CandidateSnapshot<'_> {
    fn len(&self) -> usize {
        match self {
            Self::Borrowed(accounts) => accounts.len(),
            Self::Sorted(accounts) => accounts.len(),
        }
    }
}

impl std::ops::Index<usize> for CandidateSnapshot<'_> {
    type Output = AccountId;

    fn index(&self, index: usize) -> &Self::Output {
        match self {
            Self::Borrowed(accounts) => &accounts[index],
            Self::Sorted(accounts) => accounts[index],
        }
    }
}

/// Borrow a strictly increasing snapshot directly, or sort and deduplicate references.
fn candidate_snapshot(candidates: &[AccountId]) -> CandidateSnapshot<'_> {
    if candidates.windows(2).all(|pair| pair[0] < pair[1]) {
        return CandidateSnapshot::Borrowed(candidates);
    }
    let mut snapshot: Vec<_> = candidates.iter().collect();
    snapshot.sort_unstable();
    snapshot.dedup();
    CandidateSnapshot::Sorted(snapshot)
}

/// `rankings[body_index][rank]` is a position in the common candidate snapshot.
/// Rows follow the supplied body order, including on retries at a different cap.
fn body_rankings(
    sizing: &dyn ParliamentDrawSizingV1,
    network_id: &NetworkId,
    epoch: u64,
    beacon: &[u8; 32],
    candidates: &CandidateSnapshot<'_>,
    bodies: &[ParliamentBody],
) -> Vec<Vec<usize>> {
    let limit = ranking_limit(sizing, candidates.len(), bodies);
    bodies
        .iter()
        .map(|body| ranked_body_candidates(network_id, epoch, beacon, candidates, *body, limit))
        .collect()
}

/// Match every body's primaries and alternates together at `assignment_cap`, by augmenting
/// paths in rank order that prefer less-loaded citizens; each body takes its best-ranked
/// matched candidates as primaries and the rest as alternates.
///
/// A body's invitations are a set of distinct citizens and a citizen holds at most
/// `assignment_cap` invitations, so this is a bipartite b-matching: a body that finds no
/// augmenting path never finds one later, and `None` means that no allocation exists at the
/// cap.
fn exact_body_plan_with_cap(
    sizing: &dyn ParliamentDrawSizingV1,
    candidates: &CandidateSnapshot<'_>,
    bodies: &[ParliamentBody],
    rankings: &[Vec<usize>],
    pulse_height: u64,
    candidate_count: u32,
    assignment_cap: u32,
) -> Option<ParliamentDrawPlan> {
    let mut demands = Vec::with_capacity(bodies.len());
    for body in bodies {
        let primaries = sizing.target_seats(*body).min(candidates.len());
        let alternates = sizing
            .alternates(*body)
            .min(candidates.len().saturating_sub(primaries));
        demands.push((primaries, primaries.checked_add(alternates)?));
    }
    let unseated = vec![BTreeSet::new(); bodies.len()];
    let cap = usize::try_from(assignment_cap).ok()?;
    let mut total_loads = vec![0usize; candidates.len()];
    let mut matching = vec![BTreeSet::<usize>::new(); bodies.len()];
    for (body_index, (_, demand)) in demands.iter().enumerate() {
        fill_body_invitations(
            body_index,
            *demand,
            rankings,
            &unseated,
            cap,
            &mut total_loads,
            &mut matching,
        )?;
    }
    let mut rosters = BTreeMap::new();
    for (body_index, body) in bodies.iter().copied().enumerate() {
        let (primaries, _) = demands[body_index];
        let mut matched = rankings[body_index]
            .iter()
            .filter(|candidate| matching[body_index].contains(candidate))
            .map(|candidate| candidates[*candidate].clone());
        rosters.insert(
            body,
            ParliamentDrawRoster {
                body,
                pulse_height,
                candidate_count,
                members: matched.by_ref().take(primaries).collect(),
                alternates: matched.collect(),
            },
        );
    }
    Some(ParliamentDrawPlan {
        rosters,
        assignment_cap,
    })
}

/// Total clamped demand, including the alternates of every body in draw order.
fn invitation_count(
    sizing: &dyn ParliamentDrawSizingV1,
    candidate_count: usize,
    bodies: &[ParliamentBody],
) -> usize {
    bodies.iter().fold(0usize, |total, body| {
        let primary = sizing.target_seats(*body).min(candidate_count);
        let alternates = sizing
            .alternates(*body)
            .min(candidate_count.saturating_sub(primary));
        total.saturating_add(primary.saturating_add(alternates))
    })
}

/// If D invitations fit under cap one, at most D−1 citizens have an invitation
/// before the next choice. Each body's first D distinct candidates therefore
/// contain the same first free citizen as its full ranking. Denser draws keep
/// all candidates for load balancing and alternating paths.
fn ranking_limit(
    sizing: &dyn ParliamentDrawSizingV1,
    candidates: usize,
    bodies: &[ParliamentBody],
) -> usize {
    invitation_count(sizing, candidates, bodies).min(candidates)
}

/// Return the smallest feasible simultaneous assignment cap for `bodies`.
#[must_use]
fn smallest_feasible_assignment_cap(
    sizing: &dyn ParliamentDrawSizingV1,
    candidate_count: usize,
    bodies: &[ParliamentBody],
) -> u32 {
    if candidate_count == 0 || bodies.is_empty() {
        return 0;
    }
    let required_invitations = invitation_count(sizing, candidate_count, bodies);
    let cap = required_invitations
        .div_ceil(candidate_count)
        .min(bodies.len());
    u32::try_from(cap).unwrap_or(u32::MAX)
}

fn derive_body_plan(
    sizing: &dyn ParliamentDrawSizingV1,
    network_id: &NetworkId,
    epoch: u64,
    beacon: &[u8; 32],
    candidates: &CandidateSnapshot<'_>,
    bodies: &[ParliamentBody],
    maximum_cap: u32,
) -> Option<ParliamentDrawPlan> {
    let candidate_count = u32::try_from(candidates.len()).unwrap_or(u32::MAX);
    let rankings = body_rankings(sizing, network_id, epoch, beacon, candidates, bodies);
    let minimum_cap = smallest_feasible_assignment_cap(sizing, candidates.len(), bodies);
    (minimum_cap..=maximum_cap).find_map(|assignment_cap| {
        try_derive_body_plan_with_cap(
            sizing,
            candidates,
            bodies,
            &rankings,
            epoch,
            candidate_count,
            assignment_cap,
        )
    })
}

fn try_derive_body_plan_with_cap(
    sizing: &dyn ParliamentDrawSizingV1,
    candidates: &CandidateSnapshot<'_>,
    bodies: &[ParliamentBody],
    rankings: &[Vec<usize>],
    pulse_height: u64,
    candidate_count: u32,
    assignment_cap: u32,
) -> Option<ParliamentDrawPlan> {
    if assignment_cap == 1
        && let Some(plan) = disjoint_body_plan(
            sizing,
            candidates,
            bodies,
            rankings,
            pulse_height,
            candidate_count,
        )
    {
        return Some(plan);
    }
    let cap = usize::try_from(assignment_cap).ok()?;
    let mut loads = vec![0usize; candidates.len()];
    let mut selected = BTreeMap::new();
    for (body, ranked) in bodies.iter().zip(rankings) {
        let target = sizing.target_seats(*body).min(candidates.len());
        let members = select_primary_members(*body, ranked, target, cap, &loads, &selected)?;
        for &member in &members {
            loads[member] += 1;
        }
        selected.insert(*body, members);
    }

    let reservations =
        derive_alternates_with_cap(sizing, bodies, rankings, &selected, &mut loads, cap)?;
    let mut rosters = BTreeMap::new();
    for (index, body) in bodies.iter().enumerate() {
        let members = selected
            .remove(body)
            .unwrap_or_default()
            .into_iter()
            .map(|member| candidates[member].clone())
            .collect();
        let alternates = rankings[index]
            .iter()
            .filter(|candidate| reservations[index].contains(candidate))
            .map(|&member| candidates[member].clone())
            .collect();
        rosters.insert(
            *body,
            ParliamentDrawRoster {
                body: *body,
                pulse_height,
                members,
                alternates,
                candidate_count,
            },
        );
    }
    Some(ParliamentDrawPlan {
        rosters,
        assignment_cap,
    })
}

/// At cap one every eligible citizen has zero load and zero same-matter overlap.
/// Take the first free citizens in beacon order, filling all primaries before any
/// alternates. If a row runs out, let the general matcher try reassignments.
fn disjoint_body_plan(
    sizing: &dyn ParliamentDrawSizingV1,
    candidates: &CandidateSnapshot<'_>,
    bodies: &[ParliamentBody],
    rankings: &[Vec<usize>],
    pulse_height: u64,
    candidate_count: u32,
) -> Option<ParliamentDrawPlan> {
    let mut occupied = vec![0u64; candidates.len().div_ceil(64)];
    let mut take_free = |row: &[usize], target| {
        let mut seats = Vec::with_capacity(target);
        for &index in row {
            if seats.len() == target {
                break;
            }
            let word = &mut occupied[index / 64];
            let mask = 1u64 << (index % 64);
            if *word & mask == 0 {
                *word |= mask;
                seats.push(candidates[index].clone());
            }
        }
        (seats.len() == target).then_some(seats)
    };

    let mut rosters = BTreeMap::new();
    for (index, &body) in bodies.iter().enumerate() {
        let std::collections::btree_map::Entry::Vacant(entry) = rosters.entry(body) else {
            return None;
        };
        let target = sizing.target_seats(body).min(candidates.len());
        entry.insert(ParliamentDrawRoster {
            body,
            pulse_height,
            candidate_count,
            members: take_free(&rankings[index], target)?,
            alternates: Vec::new(),
        });
    }
    for (body, row) in bodies.iter().zip(rankings) {
        let roster = rosters.get_mut(body)?;
        let target = sizing
            .alternates(*body)
            .min(candidates.len() - roster.members.len());
        roster.alternates = take_free(row, target)?;
    }
    Some(ParliamentDrawPlan {
        rosters,
        assignment_cap: 1,
    })
}

/// Select by (primary load, same-matter overlap, beacon rank) and emit in beacon order.
/// Each rank identifies one distinct member of the frozen snapshot.
fn select_primary_members(
    body: ParliamentBody,
    ranked: &[usize],
    target: usize,
    cap: usize,
    loads: &[usize],
    selected: &BTreeMap<ParliamentBody, Vec<usize>>,
) -> Option<Vec<usize>> {
    if cap == 0 {
        return (target == 0).then(Vec::new);
    }
    // A citizen with no primary assignments has zero overlap with every body.
    // Their ranks appear first in the selection order, tied on both other keys.
    let mut winners: Vec<_> = ranked
        .iter()
        .enumerate()
        .filter(|(_, candidate)| loads[**candidate] == 0)
        .map(|(rank, _)| rank)
        .take(target)
        .collect();
    let remaining = target - winners.len();
    if remaining != 0 {
        if cap == 1 {
            return None;
        }
        // Invert the related rosters once so even a dense draw never scans every
        // related seat for each eligible citizen.
        let mut overlaps = vec![0u8; loads.len()];
        for related in same_matter_bodies(body) {
            if let Some(members) = selected.get(related) {
                for member in members {
                    overlaps[*member] += 1;
                }
            }
        }
        let mut assigned: Vec<_> = ranked
            .iter()
            .enumerate()
            .filter_map(|(rank, candidate)| {
                let load = loads[*candidate];
                (load > 0 && load < cap).then_some((load, overlaps[*candidate], rank))
            })
            .collect();
        if assigned.len() < remaining {
            return None;
        }
        if assigned.len() > remaining {
            // Ranks are unique, so the prefix is the exact set from a full sort.
            assigned.select_nth_unstable(remaining);
            assigned.truncate(remaining);
        }
        winners.extend(assigned.into_iter().map(|(_, _, rank)| rank));
        winners.sort_unstable();
    }
    Some(winners.into_iter().map(|rank| ranked[rank]).collect())
}

/// Reserve a capacity-bounded, duplicate-free alternate matching.
///
/// Greedy selection alone can strand a later body even when the requested cap
/// is feasible. The deterministic alternating-path search below reassigns an
/// earlier reservation when necessary. Final vectors are restored to their
/// body-local beacon ranking before they are committed.
fn derive_alternates_with_cap(
    sizing: &dyn ParliamentDrawSizingV1,
    bodies: &[ParliamentBody],
    rankings: &[Vec<usize>],
    primary: &BTreeMap<ParliamentBody, Vec<usize>>,
    total_loads: &mut [usize],
    cap: usize,
) -> Option<Vec<BTreeSet<usize>>> {
    let primary_indices: Vec<BTreeSet<_>> = bodies
        .iter()
        .map(|body| primary[body].iter().copied().collect())
        .collect();
    let mut matching = vec![BTreeSet::<usize>::new(); bodies.len()];
    for (body_index, body) in bodies.iter().enumerate() {
        let target = sizing.alternates(*body).min(
            total_loads
                .len()
                .saturating_sub(primary_indices[body_index].len()),
        );
        fill_body_invitations(
            body_index,
            target,
            rankings,
            &primary_indices,
            cap,
            total_loads,
            &mut matching,
        )?;
    }

    Some(matching)
}

/// Fill the body's direct reservations in (current load, beacon rank) order, then
/// search for alternating paths if the remaining invitations require reassignment.
fn fill_body_invitations(
    body: usize,
    target: usize,
    rankings: &[Vec<usize>],
    primary: &[BTreeSet<usize>],
    cap: usize,
    loads: &mut [usize],
    matching: &mut [BTreeSet<usize>],
) -> Option<()> {
    let reserved = &mut matching[body];
    if reserved.len() >= target {
        return Some(());
    }
    // Each direct winner becomes ineligible here. Every other candidate keeps
    // their load and rank, so one scan per load selects the same successive winners.
    // A candidate eligible for this body can hold at most one seat per other body.
    for load in 0..cap.min(rankings.len()) {
        for &candidate in &rankings[body] {
            if loads[candidate] == load
                && (load == 0 || !primary[body].contains(&candidate))
                && reserved.insert(candidate)
            {
                loads[candidate] += 1;
                if reserved.len() == target {
                    return Some(());
                }
            }
        }
    }
    while matching[body].len() < target {
        if !augment_alternate_matching(body, rankings, primary, cap, loads, matching) {
            return None;
        }
    }
    Some(())
}

/// Previously selected bodies whose memberships count toward same-matter overlap.
fn same_matter_bodies(body: ParliamentBody) -> &'static [ParliamentBody] {
    match body {
        ParliamentBody::CoordinationCouncil => &[ParliamentBody::ReviewPanel],
        ParliamentBody::MpcCommittee | ParliamentBody::FmaCommittee => &[
            ParliamentBody::ReviewPanel,
            ParliamentBody::CoordinationCouncil,
        ],
        ParliamentBody::OversightCommittee => &[
            ParliamentBody::ReviewPanel,
            ParliamentBody::CoordinationCouncil,
            ParliamentBody::MpcCommittee,
            ParliamentBody::FmaCommittee,
        ],
        ParliamentBody::PolicyJury => &[
            ParliamentBody::ReviewPanel,
            ParliamentBody::CoordinationCouncil,
            ParliamentBody::MpcCommittee,
            ParliamentBody::FmaCommittee,
            ParliamentBody::OversightCommittee,
        ],
        ParliamentBody::ConfirmationJury => &[ParliamentBody::PolicyJury],
        ParliamentBody::RulesCommittee
        | ParliamentBody::AgendaCouncil
        | ParliamentBody::InterestPanel
        | ParliamentBody::ReviewPanel => &[],
    }
}
pub(crate) fn body_committee_size(cfg: &Governance, body: ParliamentBody) -> usize {
    match body {
        ParliamentBody::RulesCommittee => cfg.rules_committee_size,
        ParliamentBody::AgendaCouncil => cfg.agenda_council_size,
        ParliamentBody::InterestPanel => cfg.interest_panel_size,
        ParliamentBody::ReviewPanel => cfg.review_panel_size,
        ParliamentBody::CoordinationCouncil => cfg.coordination_council_size,
        ParliamentBody::MpcCommittee => cfg.mpc_committee_size,
        ParliamentBody::FmaCommittee => cfg.fma_committee_size,
        ParliamentBody::OversightCommittee => cfg.oversight_committee_size,
        ParliamentBody::PolicyJury => cfg.policy_jury_size,
        ParliamentBody::ConfirmationJury => cfg.confirmation_jury_size,
    }
}
fn body_seed_domain(body: ParliamentBody) -> &'static [u8] {
    match body {
        ParliamentBody::RulesCommittee => b"gov:parliament:body:rules:v1",
        ParliamentBody::AgendaCouncil => b"gov:parliament:body:agenda:v1",
        ParliamentBody::InterestPanel => b"gov:parliament:body:interest:v1",
        ParliamentBody::ReviewPanel => b"gov:parliament:body:review:v1",
        ParliamentBody::CoordinationCouncil => b"gov:parliament:body:coordination:v1",
        ParliamentBody::MpcCommittee => b"gov:parliament:body:mpc:v1",
        ParliamentBody::FmaCommittee => b"gov:parliament:body:fma:v1",
        ParliamentBody::OversightCommittee => b"gov:parliament:body:oversight:v1",
        ParliamentBody::PolicyJury => b"gov:parliament:body:policy_jury:v1",
        ParliamentBody::ConfirmationJury => b"gov:parliament:body:confirmation_jury:v1",
    }
}
fn body_input_domain(body: ParliamentBody) -> &'static [u8] {
    match body {
        ParliamentBody::RulesCommittee => b"iroha:beacon-sortition:v1:parliament:rules|",
        ParliamentBody::AgendaCouncil => b"iroha:beacon-sortition:v1:parliament:agenda|",
        ParliamentBody::InterestPanel => b"iroha:beacon-sortition:v1:parliament:interest|",
        ParliamentBody::ReviewPanel => b"iroha:beacon-sortition:v1:parliament:review|",
        ParliamentBody::CoordinationCouncil => {
            b"iroha:beacon-sortition:v1:parliament:coordination|"
        }
        ParliamentBody::MpcCommittee => b"iroha:beacon-sortition:v1:parliament:mpc|",
        ParliamentBody::FmaCommittee => b"iroha:beacon-sortition:v1:parliament:fma|",
        ParliamentBody::OversightCommittee => b"iroha:beacon-sortition:v1:parliament:oversight|",
        ParliamentBody::PolicyJury => b"iroha:beacon-sortition:v1:parliament:policy_jury|",
        ParliamentBody::ConfirmationJury => {
            b"iroha:beacon-sortition:v1:parliament:confirmation_jury|"
        }
    }
}
fn ranked_body_candidates(
    network_id: &NetworkId,
    epoch: u64,
    beacon: &[u8; 32],
    candidates: &CandidateSnapshot<'_>,
    body: ParliamentBody,
    limit: usize,
) -> Vec<usize> {
    // The seed binds the network, the pulse (height and output) and the body role only.
    // Requests of different governance attempts that share a pulse, candidate snapshot, body
    // set and sizing configuration therefore receive identical rankings, and slot alignment
    // makes every request of one epoch window share one pulse.
    // TODO: open selection-policy decision (owner decision pending): binding
    // `governance_attempt_id` into this seed would remove the correlated capture across the
    // proposals of one epoch window, at the price of a proposal-multiplicity grinding
    // channel (submit many proposals, keep the favourable draw). Unchanged until decided.
    let seed = sortition::compute_seed(network_id, epoch, beacon, body_seed_domain(body));
    let prefix = score_prefix(body_input_domain(body), &seed);
    let Ok(ranked) = ranked_indices(candidates, limit, |index| {
        Ok::<_, std::convert::Infallible>(scored_output(&prefix, &candidates[index]))
    });
    ranked
}

/// Score every canonical account in order and keep the exact ranked prefix.
fn ranked_indices<E>(
    candidates: &CandidateSnapshot<'_>,
    limit: usize,
    mut score: impl FnMut(usize) -> Result<[u8; 32], E>,
) -> Result<Vec<usize>, E> {
    let compare = |(left_score, left): &([u8; 32], usize),
                   (right_score, right): &([u8; 32], usize)| {
        right_score
            .cmp(left_score)
            .then_with(|| candidates[*left].cmp(&candidates[*right]))
    };

    if limit == 0 {
        // Zero demand still owes the caller every checked account encoding in order.
        for index in 0..candidates.len() {
            score(index)?;
        }
        return Ok(Vec::new());
    }
    let capacity = candidates.len().min(limit.saturating_mul(2));
    let mut scored = Vec::with_capacity(capacity);
    for index in 0..candidates.len() {
        if scored.len() == capacity {
            // Discard the less preferred half. Adding later candidates cannot
            // promote any discarded entry into the final prefix.
            scored.select_nth_unstable_by(limit, compare);
            scored.truncate(limit);
        }
        scored.push((score(index)?, index));
    }
    if scored.len() > limit {
        scored.select_nth_unstable_by(limit, compare);
        scored.truncate(limit);
    }
    scored.sort_unstable_by(compare);
    // Collect from a borrow so the returned indices have their own compact allocation.
    Ok(scored.iter().map(|&(_, index)| index).collect())
}
#[cfg(test)]
mod tests {
    use super::*;
    use iroha_crypto::{Algorithm, Hash, HashOf, KeyPair};
    use iroha_data_model::{
        NetworkId, account::AccountId, block::BlockHeader, governance::types::ParliamentBody,
    };
    use std::collections::BTreeSet;
    fn mk_account(seed: u8) -> AccountId {
        let keypair = KeyPair::try_from_seed(vec![seed; 32], Algorithm::Ed25519)
            .expect("derive governance draw fixture account key");
        let (public_key, _) = keypair.into_parts();
        AccountId::new(public_key)
    }
    fn network_id(label: &[u8]) -> NetworkId {
        NetworkId::from_genesis_hash(HashOf::<BlockHeader>::from_untyped_unchecked(Hash::new(
            label,
        )))
    }
    #[test]
    fn mk_account_uses_checked_seed_derivation() {
        let account = mk_account(1);
        let expected = AccountId::new(
            KeyPair::try_from_seed(vec![1; 32], Algorithm::Ed25519)
                .expect("derive expected governance draw fixture account key")
                .public_key()
                .clone(),
        );
        assert_eq!(account, expected);
    }
    #[test]
    fn candidate_snapshot_borrows_strict_order_and_normalizes_other_inputs() {
        let mut ordered = [mk_account(1), mk_account(2), mk_account(3)];
        ordered.sort_unstable();
        for input in [&ordered[..0], &ordered[..1], &ordered[..]] {
            let snapshot = candidate_snapshot(input);
            assert!(
                matches!(&snapshot, CandidateSnapshot::Borrowed(slice) if std::ptr::eq(*slice, input))
            );
            assert_eq!(snapshot.len(), input.len());
            for (index, account) in input.iter().enumerate() {
                assert!(std::ptr::eq(&snapshot[index], account));
            }
        }

        let (first, second, third) = (&ordered[0], &ordered[1], &ordered[2]);
        for input in [
            vec![third.clone(), second.clone(), first.clone()],
            vec![first.clone(), second.clone(), second.clone(), third.clone()],
        ] {
            let snapshot = candidate_snapshot(&input);
            assert!(matches!(snapshot, CandidateSnapshot::Sorted(_)));
            assert_eq!(snapshot.len(), ordered.len());
            for (index, account) in ordered.iter().enumerate() {
                assert_eq!(&snapshot[index], account);
            }
        }
    }

    #[test]
    fn equal_scores_break_ties_by_account_even_for_a_reordered_snapshot() {
        let mut accounts: Vec<_> = (1..=3).map(mk_account).collect();
        accounts.sort_unstable_by(|a, b| b.cmp(a));
        let candidates = CandidateSnapshot::Borrowed(&accounts);
        let scores = [[2; 32], [1; 32], [1; 32]];
        assert_eq!(
            ranked_indices(&candidates, 3, |index| Ok::<_, ()>(scores[index])).unwrap(),
            [0, 2, 1]
        );
    }

    #[test]
    fn prefixes_match_a_full_sort_at_score_ties_and_batch_boundaries() {
        let mut accounts: Vec<_> = (1..=23).map(mk_account).collect();
        accounts.sort_unstable_by(|a, b| b.cmp(a));
        let snapshot = CandidateSnapshot::Borrowed(&accounts);
        for mask in [0, 1, 3, 7, 255] {
            let score = |index: usize| [((index * 37 + 5) & mask) as u8; 32];
            let mut expected: Vec<_> = (0..snapshot.len()).collect();
            expected.sort_by(|&a, &b| {
                score(b)
                    .cmp(&score(a))
                    .then_with(|| snapshot[a].cmp(&snapshot[b]))
            });

            for limit in 0..=snapshot.len() {
                let mut visited = Vec::new();
                let prefix = ranked_indices(&snapshot, limit, |index| {
                    visited.push(index);
                    Ok::<_, ()>(score(index))
                })
                .expect("infallible fixture scores");
                assert_eq!(prefix, expected[..limit]);
                assert!(visited.into_iter().eq(0..snapshot.len()));
            }
        }
    }

    #[test]
    fn prefix_scoring_preserves_the_first_error_even_at_zero_demand() {
        let accounts: Vec<_> = (1..=13).map(mk_account).collect();
        let snapshot = candidate_snapshot(&accounts);
        for limit in 0..=snapshot.len() {
            for fail_at in 0..snapshot.len() {
                let mut visited = Vec::new();
                let result = ranked_indices(&snapshot, limit, |index| {
                    visited.push(index);
                    if index == fail_at {
                        Err(index)
                    } else {
                        Ok([0; 32])
                    }
                });
                assert_eq!(result, Err(fail_at));
                assert!(visited.into_iter().eq(0..=fail_at));
            }
        }
    }

    #[test]
    fn ranking_limit_counts_all_invitations_and_clamps_to_the_pool() {
        let bodies = [
            ParliamentBody::RulesCommittee,
            ParliamentBody::AgendaCouncil,
        ];
        for (seats, alternates, expected) in [
            (0, 0, 0),
            (2, 0, 4),
            (2, 1, 6),
            (2, 3, 10),
            (4, 3, 10),
            (usize::MAX, usize::MAX, 10),
        ] {
            let sizing = Sizes(bodies.map(|body| (body, (seats, alternates))).into());
            assert_eq!(ranking_limit(&sizing, 10, &bodies), expected);
            assert_eq!(ranking_limit(&sizing, 0, &bodies), 0);
            assert_eq!(ranking_limit(&sizing, 10, &[]), 0);
        }
    }

    #[test]
    fn full_draw_preserves_ranked_rosters_at_the_tight_cap() {
        use ParliamentBody::{CoordinationCouncil, OversightCommittee, PolicyJury, ReviewPanel};

        let network = network_id(b"parliament-ranked-rosters-v1");
        let pulse_height = 31;
        let beacon = [0x4e; 32];
        // Input order and repeated identities must not affect a canonical draw.
        let candidates: Vec<_> = [5, 2, 6, 1, 4, 7, 3, 2]
            .into_iter()
            .map(mk_account)
            .collect();
        let bodies = [
            ReviewPanel,
            CoordinationCouncil,
            OversightCommittee,
            PolicyJury,
        ];
        let cfg = Governance {
            review_panel_size: 2,
            coordination_council_size: 3,
            oversight_committee_size: 2,
            policy_jury_size: 3,
            parliament_alternate_size: 1,
            ..Governance::default()
        };
        let checked = |cap| {
            derive_bounded_body_plan_checked_v1(
                &cfg,
                &network,
                pulse_height,
                &beacon,
                &candidates,
                &bodies,
                cap,
            )
            .expect("encode fixture accounts")
        };

        // Pin the complete rankings before applying the overlap and alternate rules.
        // Hash the canonical Norito account through the non-streaming reference path.
        for (body, ranking) in bodies.into_iter().zip([
            [6, 1, 7, 5, 3, 4, 2],
            [6, 3, 1, 4, 7, 5, 2],
            [1, 4, 7, 5, 2, 3, 6],
            [2, 3, 6, 7, 4, 5, 1],
        ]) {
            let seed =
                sortition::compute_seed(&network, pulse_height, &beacon, body_seed_domain(body));
            let mut scores = (1..=7)
                .map(|id| {
                    let input =
                        sortition::build_input(body_input_domain(body), &seed, &mk_account(id));
                    let score: [u8; 32] = Blake2b512::digest(input)[..32].try_into().unwrap();
                    (std::cmp::Reverse(score), id)
                })
                .collect::<Vec<_>>();
            scores.sort_unstable();
            assert_eq!(
                scores.into_iter().map(|(_, id)| id).collect::<Vec<_>>(),
                ranking
            );
        }
        // Fourteen invitations use both places available to each of the seven citizens.
        // Scores hash the encoded 50-byte account commitment. The lists pin the
        // corresponding Ed25519 fixture seeds in invitation order for each body.
        let accounts = |seeds: &[u8]| seeds.iter().copied().map(mk_account).collect();
        let rosters = [
            (ReviewPanel, &[6, 1][..], 7),
            (CoordinationCouncil, &[3, 4, 7], 1),
            (OversightCommittee, &[5, 2], 4),
            (PolicyJury, &[2, 3, 6], 5),
        ]
        .map(|(body, members, alternate)| {
            (
                body,
                ParliamentDrawRoster {
                    body,
                    pulse_height,
                    candidate_count: 7,
                    members: accounts(members),
                    alternates: vec![mk_account(alternate)],
                },
            )
        });
        let expected = ParliamentDrawPlan {
            rosters: BTreeMap::from(rosters),
            assignment_cap: 2,
        };
        assert_eq!(checked(1), None);
        assert_eq!(checked(2).as_ref(), Some(&expected));
        let ordered: Vec<_> = (1..=7).map(mk_account).collect();
        assert_eq!(
            derive_bounded_body_plan_checked_v1(
                &cfg,
                &network,
                pulse_height,
                &beacon,
                &ordered,
                &bodies,
                2,
            )
            .unwrap()
            .as_ref(),
            Some(&expected)
        );
        assert_eq!(
            derive_attempt_body_plan_v1(
                &cfg,
                &network,
                pulse_height,
                &beacon,
                &candidates,
                &bodies
            ),
            expected
        );
    }

    #[test]
    fn simultaneous_primary_draw_uses_the_smallest_feasible_overlap_cap() {
        let network_id = network_id(b"body-cap-demo");
        let beacon = [0xD4; 32];
        let accounts: Vec<_> = (1..=3).map(mk_account).collect();
        let cfg = Governance {
            rules_committee_size: 2,
            agenda_council_size: 2,
            interest_panel_size: 2,
            review_panel_size: 2,
            coordination_council_size: 2,
            mpc_committee_size: 2,
            fma_committee_size: 2,
            oversight_committee_size: 2,
            policy_jury_size: 2,
            parliament_alternate_size: 0,
            ..Governance::default()
        };
        let plan = derive_body_plan(
            &cfg,
            &network_id,
            19,
            &beacon,
            &CandidateSnapshot::Borrowed(&accounts),
            &PRIMARY_PARLIAMENT_BODIES_V1,
            9,
        )
        .expect("a cap of one invitation per body admits a plan");
        assert_eq!(plan.assignment_cap, 6);
        // A bound below the smallest feasible cap admits no plan.
        assert_eq!(
            derive_bounded_body_plan_v1(
                &cfg,
                &network_id,
                19,
                &beacon,
                &accounts,
                &PRIMARY_PARLIAMENT_BODIES_V1,
                5,
            ),
            None
        );
        assert_eq!(
            derive_bounded_body_plan_v1(
                &cfg,
                &network_id,
                19,
                &beacon,
                &accounts,
                &PRIMARY_PARLIAMENT_BODIES_V1,
                6,
            ),
            Some(plan.clone())
        );
        let mut loads: BTreeMap<AccountId, u32> = BTreeMap::new();
        for roster in plan.rosters.values() {
            assert_eq!(roster.members.len(), 2);
            for member in &roster.members {
                *loads.entry(member.clone()).or_default() += 1;
            }
        }
        assert_eq!(loads.values().copied().max(), Some(plan.assignment_cap));
        assert_eq!(loads.values().copied().min(), Some(plan.assignment_cap));
    }

    /// Fixed seat counts per body for the allocator tests.
    struct Sizes(BTreeMap<ParliamentBody, (usize, usize)>);

    impl ParliamentDrawSizingV1 for Sizes {
        fn target_seats(&self, body: ParliamentBody) -> usize {
            self.0.get(&body).map_or(0, |sizes| sizes.0)
        }

        fn alternates(&self, body: ParliamentBody) -> usize {
            self.0.get(&body).map_or(0, |sizes| sizes.1)
        }
    }

    #[test]
    fn disjoint_draw_fills_primaries_before_alternates_across_bitmap_words() {
        use ParliamentBody::{AgendaCouncil, RulesCommittee};

        let accounts: Vec<_> = (1..=130).map(mk_account).collect();
        let candidates = candidate_snapshot(&accounts);
        let bodies = [RulesCommittee, AgendaCouncil];
        let sizes = Sizes(BTreeMap::from([
            (RulesCommittee, (2, 2)),
            (AgendaCouncil, (2, 1)),
        ]));
        let rows = [vec![63, 64, 127, 128, 129], vec![64, 65, 127, 128, 0]];
        let plan = disjoint_body_plan(&sizes, &candidates, &bodies, &rows, 7, 130)
            .expect("both bodies have enough distinct invitations");
        assert_eq!(
            plan.rosters[&RulesCommittee].members,
            [candidates[63].clone(), candidates[64].clone()]
        );
        assert_eq!(
            plan.rosters[&AgendaCouncil].members,
            [candidates[65].clone(), candidates[127].clone()]
        );
        assert_eq!(
            plan.rosters[&RulesCommittee].alternates,
            [candidates[128].clone(), candidates[129].clone()]
        );
        assert_eq!(
            plan.rosters[&AgendaCouncil].alternates,
            [candidates[0].clone()]
        );
        assert_eq!(plan.assignment_cap, 1);
    }

    #[test]
    fn disjoint_draw_retries_matching_when_an_alternate_must_move() {
        use ParliamentBody::{AgendaCouncil, RulesCommittee};

        let accounts = [mk_account(1), mk_account(2)];
        let candidates = candidate_snapshot(&accounts);
        let bodies = [RulesCommittee, AgendaCouncil];
        let sizes = Sizes(BTreeMap::from([
            (RulesCommittee, (0, 1)),
            (AgendaCouncil, (0, 1)),
        ]));
        let rows = [vec![0, 1], vec![0]];
        assert!(disjoint_body_plan(&sizes, &candidates, &bodies, &rows, 7, 2).is_none());
        let plan = try_derive_body_plan_with_cap(&sizes, &candidates, &bodies, &rows, 7, 2, 1)
            .expect("the first body can move its alternate");
        assert_eq!(
            plan.rosters[&RulesCommittee].alternates,
            [candidates[1].clone()]
        );
        assert_eq!(
            plan.rosters[&AgendaCouncil].alternates,
            [candidates[0].clone()]
        );
    }

    #[test]
    fn primary_selection_matches_a_full_sort_for_every_seat_count_and_cap() {
        use ParliamentBody::{AgendaCouncil, CoordinationCouncil, PolicyJury, ReviewPanel};

        let selected = BTreeMap::from([
            (AgendaCouncil, vec![0, 1, 4, 6]),
            (ReviewPanel, vec![1, 2, 4, 5]),
            (CoordinationCouncil, vec![2, 3, 4, 5]),
        ]);
        let mut loads = vec![0; 9];
        for &member in selected.values().flatten() {
            loads[member] += 1;
        }
        // The policy jury shares a matter with Review and Coordination. Agenda
        // assignments contribute load only. Two citizens have never served.
        for shift in 0..loads.len() {
            let mut ranked: Vec<_> = (0..loads.len()).collect();
            ranked.rotate_left(shift);
            if shift % 2 == 1 {
                ranked.reverse();
            }
            for cap in 0..=4 {
                let mut scored: Vec<_> = ranked
                    .iter()
                    .enumerate()
                    .filter_map(|(rank, account)| {
                        let load = loads[*account];
                        let overlap = [ReviewPanel, CoordinationCouncil]
                            .iter()
                            .filter(|body| selected[*body].contains(account))
                            .count();
                        (load < cap).then_some((load, overlap, rank))
                    })
                    .collect();
                scored.sort_unstable();
                for target in 0..=ranked.len() + 1 {
                    let expected = (scored.len() >= target).then(|| {
                        let mut chosen: Vec<_> =
                            scored[..target].iter().map(|&(_, _, rank)| rank).collect();
                        chosen.sort_unstable();
                        chosen.into_iter().map(|rank| ranked[rank]).collect()
                    });
                    assert_eq!(
                        select_primary_members(PolicyJury, &ranked, target, cap, &loads, &selected),
                        expected,
                        "shift {shift}, target {target}, cap {cap}"
                    );
                }
            }
        }
    }

    #[test]
    fn a_bounded_plan_exists_whenever_an_allocation_exists_under_the_cap() {
        // Three citizens ranked alike in every body. The load-balanced selection seats
        // A, B C, A, B C, A B C, A B C, and then both the Agenda and Review alternates need
        // A, beyond a cap of five; seating the Interest primary as B leaves room for both.
        let accounts: Vec<_> = (1..=3)
            .map(mk_account)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let bodies = [
            ParliamentBody::RulesCommittee,
            ParliamentBody::AgendaCouncil,
            ParliamentBody::InterestPanel,
            ParliamentBody::ReviewPanel,
            ParliamentBody::OversightCommittee,
            ParliamentBody::PolicyJury,
        ];
        let sizes = Sizes(BTreeMap::from([
            (ParliamentBody::RulesCommittee, (1, 0)),
            (ParliamentBody::AgendaCouncil, (2, 1)),
            (ParliamentBody::InterestPanel, (1, 1)),
            (ParliamentBody::ReviewPanel, (2, 1)),
            (ParliamentBody::OversightCommittee, (3, 0)),
            (ParliamentBody::PolicyJury, (3, 0)),
        ]));
        let accounts = CandidateSnapshot::Borrowed(&accounts);
        let rankings = vec![vec![0, 1, 2]; bodies.len()];
        assert_eq!(
            try_derive_body_plan_with_cap(&sizes, &accounts, &bodies, &rankings, 7, 3, 5),
            None
        );
        let plan = exact_body_plan_with_cap(&sizes, &accounts, &bodies, &rankings, 7, 3, 5)
            .expect("an allocation exists at cap five");
        let mut loads = BTreeMap::<AccountId, u32>::new();
        for body in bodies {
            let roster = plan.rosters.get(&body).expect("roster");
            let (primaries, alternates) = sizes.0[&body];
            assert_eq!(roster.members.len(), primaries, "{body:?}");
            assert_eq!(roster.alternates.len(), alternates, "{body:?}");
            let invited: BTreeSet<_> = roster.members.iter().chain(&roster.alternates).collect();
            assert_eq!(invited.len(), primaries + alternates, "{body:?}");
            for member in invited {
                *loads.entry(member.clone()).or_default() += 1;
            }
        }
        assert!(loads.values().all(|load| *load <= 5));
        // The bounded plan takes the smallest cap with an allocation: four is too small for
        // fifteen invitations of three citizens.
        let minimum = smallest_feasible_assignment_cap(&sizes, accounts.len(), &bodies);
        assert_eq!(
            bounded_plan_from_rankings(&sizes, &accounts, &bodies, &rankings, 7, minimum..=4),
            None
        );
        let bounded =
            bounded_plan_from_rankings(&sizes, &accounts, &bodies, &rankings, 7, minimum..=5)
                .expect("bounded plan");
        assert_eq!(bounded.assignment_cap, 5);
        assert_eq!(bounded, plan);
        // Where the load-balanced selection succeeds, the bounded plan is exactly it.
        let generous =
            bounded_plan_from_rankings(&sizes, &accounts, &bodies, &rankings, 7, minimum..=6)
                .expect("bounded plan");
        assert_eq!(generous, plan, "cap five already admits an allocation");
    }

    #[test]
    fn requests_sharing_pulse_snapshot_bodies_and_sizing_receive_identical_draws() {
        // The draw takes no governance-attempt input, so nothing at this level can tell two
        // attempts apart: the cross-attempt equality (two distinct attempt ids consuming one
        // pulse) is asserted where attempts exist, in
        // `governance::parliament::tests::attempts_consuming_the_same_pulse_over_the_same_snapshot_receive_identical_rosters`.
        // This test pins the inputs the draw does depend on: the plan is drawn from exactly
        // the candidate snapshot, and another pulse output or pulse height changes both the
        // per-body rankings and the plan.
        // See the TODO at the seed derivation for the open selection-policy decision.
        let network_id = network_id(b"correlated-draw-demo");
        let accounts: Vec<_> = (1..=12).map(mk_account).collect();
        let cfg = Governance {
            rules_committee_size: 3,
            policy_jury_size: 3,
            parliament_alternate_size: 2,
            ..Governance::default()
        };
        let bodies = [ParliamentBody::RulesCommittee, ParliamentBody::PolicyJury];
        let pulse = [0xC3; 32];
        let first_attempt =
            derive_attempt_body_plan_v1(&cfg, &network_id, 29, &pulse, &accounts, &bodies);
        let snapshot: BTreeSet<_> = accounts.iter().cloned().collect();
        let snapshot_refs = CandidateSnapshot::Borrowed(&accounts);
        for body in bodies {
            let ranking = ranked_body_candidates(
                &network_id,
                29,
                &pulse,
                &snapshot_refs,
                body,
                accounts.len(),
            );
            assert_eq!(ranking.len(), accounts.len());
            assert_eq!(
                ranking
                    .iter()
                    .map(|&index| accounts[index].clone())
                    .collect::<BTreeSet<_>>(),
                snapshot
            );
            let roster = first_attempt.rosters.get(&body).expect("planned body");
            assert_eq!(roster.members.len(), 3);
            assert!(
                roster
                    .members
                    .iter()
                    .all(|member| snapshot.contains(member))
            );
        }

        let other_output =
            derive_attempt_body_plan_v1(&cfg, &network_id, 29, &[0xC4; 32], &accounts, &bodies);
        let other_height =
            derive_attempt_body_plan_v1(&cfg, &network_id, 32, &pulse, &accounts, &bodies);
        assert_ne!(first_attempt, other_output);
        assert_ne!(first_attempt, other_height);
        for body in bodies {
            let ranking = ranked_body_candidates(
                &network_id,
                29,
                &pulse,
                &snapshot_refs,
                body,
                accounts.len(),
            );
            assert_ne!(
                ranking,
                ranked_body_candidates(
                    &network_id,
                    29,
                    &[0xC4; 32],
                    &snapshot_refs,
                    body,
                    accounts.len()
                )
            );
            assert_ne!(
                ranking,
                ranked_body_candidates(
                    &network_id,
                    32,
                    &pulse,
                    &snapshot_refs,
                    body,
                    accounts.len()
                )
            );
        }
    }

    #[test]
    fn attempt_body_plan_uses_only_snapshot_set_and_finalized_pulse() {
        let network_id = network_id(b"attempt-body-plan-demo");
        let accounts: Vec<_> = (1..=8).map(mk_account).collect();
        let mut reordered_with_duplicate = accounts.iter().rev().cloned().collect::<Vec<_>>();
        reordered_with_duplicate.push(accounts[3].clone());
        let cfg = Governance {
            rules_committee_size: 3,
            agenda_council_size: 3,
            parliament_alternate_size: 2,
            ..Governance::default()
        };
        let bodies = [
            ParliamentBody::RulesCommittee,
            ParliamentBody::AgendaCouncil,
        ];
        let expected =
            derive_attempt_body_plan_v1(&cfg, &network_id, 31, &[0xA7; 32], &accounts, &bodies);
        let reordered = derive_attempt_body_plan_v1(
            &cfg,
            &network_id,
            31,
            &[0xA7; 32],
            &reordered_with_duplicate,
            &bodies,
        );
        assert!(
            expected
                .rosters
                .values()
                .all(|roster| roster.pulse_height == 31)
        );
        assert_eq!(expected, reordered);
        assert_ne!(
            expected,
            derive_attempt_body_plan_v1(&cfg, &network_id, 32, &[0xA8; 32], &accounts, &bodies,)
        );
    }

    #[test]
    fn enough_citizens_make_all_primary_assignments_disjoint() {
        let network_id = network_id(b"body-disjoint-demo");
        let beacon = [0xE5; 32];
        let accounts: Vec<_> = (1..=18).map(mk_account).collect();
        let cfg = Governance {
            rules_committee_size: 2,
            agenda_council_size: 2,
            interest_panel_size: 2,
            review_panel_size: 2,
            coordination_council_size: 2,
            mpc_committee_size: 2,
            fma_committee_size: 2,
            oversight_committee_size: 2,
            policy_jury_size: 2,
            parliament_alternate_size: 0,
            ..Governance::default()
        };
        let plan = derive_body_plan(
            &cfg,
            &network_id,
            20,
            &beacon,
            &CandidateSnapshot::Borrowed(&accounts),
            &PRIMARY_PARLIAMENT_BODIES_V1,
            9,
        )
        .expect("a cap of one invitation per body admits a plan");
        assert_eq!(plan.assignment_cap, 1);
        let members: Vec<_> = plan
            .rosters
            .values()
            .flat_map(|roster| roster.members.iter())
            .collect();
        let unique: BTreeSet<_> = members.iter().copied().collect();
        assert_eq!(members.len(), unique.len());
    }

    #[test]
    fn batched_invitations_match_single_steps_across_loads_and_reroutes() {
        let ranked = vec![vec![0, 1, 2, 3]; 3];
        let primary = [BTreeSet::new(), BTreeSet::from([1]), BTreeSet::from([0])];
        let initial = [BTreeSet::from([0]), BTreeSet::new(), BTreeSet::new()];
        for cap in [2, 3, usize::MAX] {
            for target in 0..=4 {
                let mut expected = initial.clone();
                let mut expected_loads = [2, 1, 0, 0];
                let filled = (0..target).all(|_| {
                    augment_alternate_matching(
                        1,
                        &ranked,
                        &primary,
                        cap,
                        &mut expected_loads,
                        &mut expected,
                    )
                });

                let mut actual = initial.clone();
                let mut actual_loads = [2, 1, 0, 0];
                let result = fill_body_invitations(
                    1,
                    target,
                    &ranked,
                    &primary,
                    cap,
                    &mut actual_loads,
                    &mut actual,
                );
                assert_eq!(result.is_some(), filled);
                assert_eq!(actual, expected);
                assert_eq!(actual_loads, expected_loads);
                if (cap, target) == (2, 3) {
                    // Two free candidates come first, then body zero must switch to 1.
                    assert_eq!(actual[0], BTreeSet::from([1]));
                    assert_eq!(actual[1], BTreeSet::from([0, 2, 3]));
                }
            }
        }
    }

    #[test]
    fn alternate_matching_reassigns_an_earlier_reservation() {
        let ranked = vec![vec![0, 1]; 3];
        let primary = vec![BTreeSet::new(), BTreeSet::from([1]), BTreeSet::from([0])];
        let cap = 2;
        let mut loads = [1, 1];
        let mut matching = vec![BTreeSet::new(); 3];

        assert!(augment_alternate_matching(
            0,
            &ranked,
            &primary,
            cap,
            &mut loads,
            &mut matching,
        ));
        assert_eq!(matching[0], BTreeSet::from([0]));
        assert!(augment_alternate_matching(
            1,
            &ranked,
            &primary,
            cap,
            &mut loads,
            &mut matching,
        ));
        assert_eq!(matching[0], BTreeSet::from([1]));
        assert_eq!(matching[1], BTreeSet::from([0]));
        assert_eq!(loads, [2, 2]);
    }

    #[test]
    fn exact_primary_fill_reserves_ranked_alternates_within_the_persisted_cap() {
        let network_id = network_id(b"body-alternate-cap-demo");
        let beacon = [0xE6; 32];
        let accounts: Vec<_> = (1..=18).map(mk_account).collect();
        let cfg = Governance {
            rules_committee_size: 2,
            agenda_council_size: 2,
            interest_panel_size: 2,
            review_panel_size: 2,
            coordination_council_size: 2,
            mpc_committee_size: 2,
            fma_committee_size: 2,
            oversight_committee_size: 2,
            policy_jury_size: 2,
            parliament_alternate_size: 2,
            ..Governance::default()
        };
        let plan = derive_body_plan(
            &cfg,
            &network_id,
            21,
            &beacon,
            &CandidateSnapshot::Borrowed(&accounts),
            &PRIMARY_PARLIAMENT_BODIES_V1,
            9,
        )
        .expect("a cap of one invitation per body admits a plan");
        let repeated = derive_body_plan(
            &cfg,
            &network_id,
            21,
            &beacon,
            &CandidateSnapshot::Borrowed(&accounts),
            &PRIMARY_PARLIAMENT_BODIES_V1,
            9,
        )
        .expect("a cap of one invitation per body admits a plan");

        assert_eq!(plan, repeated);
        assert_eq!(plan.assignment_cap, 2);
        let mut invitation_loads = BTreeMap::<AccountId, u32>::new();
        for roster in plan.rosters.values() {
            assert_eq!(roster.members.len(), 2);
            assert_eq!(roster.alternates.len(), 2);
            let invited = roster
                .members
                .iter()
                .chain(&roster.alternates)
                .collect::<BTreeSet<_>>();
            assert_eq!(invited.len(), 4);
            for invited in roster.members.iter().chain(&roster.alternates) {
                *invitation_loads.entry(invited.clone()).or_default() += 1;
            }
        }
        assert_eq!(invitation_loads.len(), accounts.len());
        assert!(
            invitation_loads
                .values()
                .all(|load| *load <= plan.assignment_cap)
        );
    }
}
