//! Idle periods and the §2.1 demotion rule, driven through stock cores on a virtual clock.
//!
//! An idle chain proposes nothing (§6.10), so every view times out and timeout certificates
//! advance the view (§9.3). These tests check that a validator that stayed honest and
//! responsive through such a period is not demoted when work finally arrives, whatever view
//! the work arrives in, and that an idle period does not reinstate a crashed member.
//!
//! A committed header whose `skipped_leaders` names more than `f` members is no demotion
//! evidence (§2.1, `topology::skip_is_evidence`): at most `f` members are faulty, so such a
//! header skipped an honest leader, and the committed data cannot tell which. Work arriving
//! within the first `f` views of an idle height commits data identical to a crash of those
//! views' leaders under load, which every header rule must demote; only signed load
//! attestations (§15) can separate the two, and `idle_arrival_within_f_views_matches_a_crash`
//! pins that boundary.

use super::cluster::Cluster;
use crate::{
    api::{Event, LocalParams},
    machine::Build,
    types::{ChainParams, Millis, ValidatorIndex},
};

/// Every running replica's view at the cluster's current time.
fn views(c: &Cluster, live: &[usize]) -> Vec<u64> {
    live.iter()
        .map(|i| c.nodes[*i].core.as_ref().map_or(0, |core| core.view))
        .collect()
}

/// Run the idle cluster until every live replica is at least in `view` of its height.
fn idle_until_view(c: &mut Cluster, live: &[usize], view: u64, limit: Millis) {
    while views(c, live).iter().any(|v| *v < view) {
        assert!(
            c.now < limit,
            "idle views reach {view}: {:?}",
            views(c, live)
        );
        c.run_until(c.now + 50);
    }
}

/// Work arrives: the builder answers with a payload and every waiting leader is woken.
fn deliver_work(c: &mut Cluster, live: &[usize]) {
    c.idle = false;
    for i in live {
        let core = c.nodes[*i].core.as_ref().expect("running");
        if let Build::IdleWait { req, .. } | Build::Requested { req, .. } = core.build {
            c.inject(c.now + 1, *i, Event::PayloadReady { req });
        }
    }
}

/// `D_h` of every live replica once it has entered `height` (they must agree), waiting at
/// most `budget` virtual milliseconds.
fn demoted_at(c: &mut Cluster, live: &[usize], height: u64, budget: Millis) -> Vec<ValidatorIndex> {
    let limit = c.now + budget;
    let entered = |c: &Cluster| {
        live.iter().all(|i| {
            c.nodes[*i]
                .core
                .as_ref()
                .is_some_and(|core| core.height >= height)
        })
    };
    while !entered(c) {
        assert!(c.now < limit, "every live replica enters {height}");
        c.run_until(c.now + 50);
    }
    let sets: Vec<Vec<ValidatorIndex>> = live
        .iter()
        .map(|i| {
            let core = c.nodes[*i].core.as_ref().unwrap();
            assert_eq!(core.height, height, "replica {i} is still at {height}");
            core.topo.demoted().to_vec()
        })
        .collect();
    assert!(
        sets.windows(2).all(|w| w[0] == w[1]),
        "D_h agrees: {sets:?}"
    );
    sets[0].clone()
}

/// Claim 1 reproduction: n = 4, every validator honest and always responsive. The chain is
/// idle until every replica has passed view `a_h = 4` of height 1, then work arrives. No
/// validator failed anything, so no validator may be demoted at heights 3 and 4.
#[test]
fn idle_period_never_demotes_a_responsive_leader() {
    let live = [0usize, 1, 2, 3];
    let mut c = Cluster::with(4, LocalParams::default(), ChainParams::default(), true);
    idle_until_view(&mut c, &live, 5, 400_000);
    assert!(c.committed.is_empty(), "an idle chain commits nothing");
    let idle_ms = c.now;
    let view = views(&c, &live)[0];
    deliver_work(&mut c, &live);
    let d3 = demoted_at(&mut c, &live, 3, 120_000);
    let block = c.blocks.get(&1).expect("height 1 committed");
    let skipped: Vec<_> = block
        .header()
        .skipped_leaders
        .iter()
        .map(|key| c.v.committee.index_of(key).unwrap())
        .collect();
    eprintln!(
        "idle {idle_ms} ms to view {view}; block 1 origin_view {} proposer {} \
         skipped_leaders {skipped:?}; D_3 = {d3:?}",
        block.header().origin_view,
        block.header().proposer,
    );
    assert!(
        d3.is_empty(),
        "an honest, always-responsive validator was demoted for idling: D_3 = {d3:?} \
         (block 1 skipped_leaders {skipped:?})"
    );
    let d4 = demoted_at(&mut c, &live, 4, 120_000);
    assert!(d4.is_empty(), "D_4 = {d4:?}");
}

/// Claim 1, steering: whoever controls when the first transaction arrives chooses the view of
/// the first fresh block, hence its `skipped_leaders` prefix. For every arrival view
/// `f + 1 ..= a_h` (`2..=4` at n = 4) of an all-honest idle chain, nobody may be demoted.
#[test]
fn idle_arrival_view_never_selects_a_demotion() {
    let live = [0usize, 1, 2, 3];
    let mut outcomes = Vec::new();
    for arrival in 2..=4u64 {
        let mut c = Cluster::with(4, LocalParams::default(), ChainParams::default(), true);
        idle_until_view(&mut c, &live, arrival, 400_000);
        deliver_work(&mut c, &live);
        let d3 = demoted_at(&mut c, &live, 3, 120_000);
        let origin = c.blocks.get(&1).expect("height 1").header().origin_view;
        outcomes.push((arrival, origin, d3));
    }
    eprintln!("(arrival view, origin_view, D_3): {outcomes:?}");
    assert!(
        outcomes.iter().all(|(_, _, d)| d.is_empty()),
        "the arrival time of work selected a demoted honest validator: {outcomes:?}"
    );
}

/// Claim 1, displacement: member 3 crashes and is demoted at its first leader turn under load.
/// An idle period follows. The first block after it must not displace the crashed member from
/// `D_h` with honest, responsive members, so the crashed member is never a leader again
/// within the demotion window.
#[test]
fn idle_period_keeps_a_crashed_member_demoted() {
    let live = [0usize, 1, 2];
    let crashed: ValidatorIndex = 3;
    let mut c = Cluster::with(4, LocalParams::default(), ChainParams::default(), false);
    c.crash(3);
    while !live.iter().all(|i| {
        c.nodes[*i]
            .core
            .as_ref()
            .is_some_and(|core| core.topo.demoted().contains(&crashed))
    }) {
        assert!(c.now < 300_000, "the crashed member is demoted under load");
        c.run_until(c.now + 250);
    }
    // Load stops: the builder answers EMPTY from now on.
    c.idle = true;
    let h0 = live
        .iter()
        .map(|i| c.nodes[*i].core.as_ref().unwrap().height)
        .max()
        .unwrap();
    // Let the last loaded heights finish, then stay idle past a full rotation.
    c.run_until(c.now + 5_000);
    let idle_height = live
        .iter()
        .map(|i| c.nodes[*i].core.as_ref().unwrap().height)
        .min()
        .unwrap();
    assert!(idle_height >= h0);
    let start = c.now;
    while views(&c, &live).iter().any(|v| *v < 5) {
        assert!(c.now < start + 400_000, "idle views advance");
        c.run_until(c.now + 50);
    }
    deliver_work(&mut c, &live);
    let mut timeline = Vec::new();
    let mut reinstated = Vec::new();
    for height in idle_height + 2..idle_height + 10 {
        let d = demoted_at(&mut c, &live, height, 200_000);
        if !d.contains(&crashed) {
            reinstated.push(height);
        }
        timeline.push((height, d));
    }
    let failed: Vec<_> = c
        .commit_views
        .range(idle_height..)
        .filter(|(_, view)| **view > 0)
        .map(|(h, v)| (*h, *v))
        .collect();
    eprintln!(
        "idle from height {idle_height}; D_h after it {timeline:?}; heights committed \
         above view 0 {failed:?}"
    );
    assert!(
        reinstated.is_empty(),
        "the idle period displaced the crashed member from D_h at heights {reinstated:?} \
         ({timeline:?})"
    );
}

/// The boundary of every rule over committed data: work arriving in view 1 of an idle n = 4
/// height (`1 ≤ f` skipped views) commits the same header fields as a crash of `L(1, 0)` under
/// load, so both demote `L(1, 0)`. A crashed leader must be demoted (P4), hence so is the idle
/// one; separating them needs signed load attestations in timeout certificates (§15).
#[test]
fn idle_arrival_within_f_views_matches_a_crash() {
    let live = [0usize, 1, 2, 3];
    let mut idle = Cluster::with(4, LocalParams::default(), ChainParams::default(), true);
    idle_until_view(&mut idle, &live, 1, 400_000);
    deliver_work(&mut idle, &live);
    let idle_d3 = demoted_at(&mut idle, &live, 3, 120_000);
    let idle_header = idle.blocks.get(&1).expect("height 1").header().clone();
    let first = idle
        .v
        .committee
        .index_of(&idle_header.skipped_leaders[0])
        .expect("member");
    let mut crash = Cluster::with(4, LocalParams::default(), ChainParams::default(), false);
    crash.crash(usize::try_from(first).unwrap());
    let running: Vec<usize> = live
        .iter()
        .copied()
        .filter(|i| u32::try_from(*i).unwrap() != first)
        .collect();
    let crash_d3 = demoted_at(&mut crash, &running, 3, 120_000);
    let crash_header = crash.blocks.get(&1).expect("height 1").header().clone();
    assert_eq!(idle_header.origin_view, 1);
    assert_eq!(crash_header.origin_view, 1);
    assert_eq!(idle_header.skipped_leaders, crash_header.skipped_leaders);
    assert_eq!(idle_header.proposer, crash_header.proposer);
    assert_eq!(idle_d3, vec![first]);
    assert_eq!(crash_d3, idle_d3);
}
