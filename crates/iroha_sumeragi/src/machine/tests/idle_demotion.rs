//! Idle periods and the §2.1 demotion rule, driven through stock cores on a virtual clock.
//!
//! An idle chain proposes nothing (§6.10), so every view times out and timeout certificates
//! advance the view (§9.3). These tests check that a validator that stayed honest and
//! responsive through such a period is not demoted when work finally arrives, whatever view
//! the work arrives in, that an idle period does not reinstate a crashed member, and that a
//! leader that crashed under load is still demoted.
//!
//! A header names a failed leader only when `f + 1` timeouts of its justifying TC attest load
//! at that leader's view (§2.1). The tests cover both outcomes of guarantee (b′) and both
//! directions in which a faulty minority could try to move them: attesting load nobody honest
//! held, and denying load that every live honest member held.

use super::cluster::Cluster;
use crate::{
    api::{Event, LocalParams},
    machine::Build,
    message::{LOAD_WINDOW, WireMessage},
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

/// Work arrives: every running driver reports it (`Event::Work`, §2.1), the builder answers with
/// a payload and every waiting leader is woken.
fn deliver_work(c: &mut Cluster, live: &[usize]) {
    c.set_idle(false, 1);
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
/// the first fresh block. For every arrival view `1 ..= a_h` of an all-honest idle chain,
/// including those within the first `f` views, nobody may be demoted.
#[test]
fn idle_arrival_view_never_selects_a_demotion() {
    let live = [0usize, 1, 2, 3];
    let mut outcomes = Vec::new();
    for arrival in 1..=4u64 {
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
    c.set_idle(true, 0);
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

/// Work arriving in view 1 of an idle n = 4 height and a crash of `L(1, 0)` under load both
/// commit height 1 at view 1, but only the crash is attested: the idle run names nobody and
/// demotes nobody, the crash run names and demotes the crashed leader (P4).
#[test]
fn idle_arrival_within_f_views_differs_from_a_crash() {
    let live = [0usize, 1, 2, 3];
    let mut idle = Cluster::with(4, LocalParams::default(), ChainParams::default(), true);
    idle_until_view(&mut idle, &live, 1, 400_000);
    deliver_work(&mut idle, &live);
    let idle_d3 = demoted_at(&mut idle, &live, 3, 120_000);
    let idle_header = idle.blocks.get(&1).expect("height 1").header().clone();
    let first = idle.nodes[0]
        .core
        .as_ref()
        .unwrap()
        .topology_of(1)
        .unwrap()
        .leader(0);
    let mut crash = Cluster::with(4, LocalParams::default(), ChainParams::default(), false);
    crash.crash(usize::try_from(first).unwrap());
    let running: Vec<usize> = live
        .iter()
        .copied()
        .filter(|i| u32::try_from(*i).unwrap() != first)
        .collect();
    let crash_d3 = demoted_at(&mut crash, &running, 3, 120_000);
    let crash_header = crash.blocks.get(&1).expect("height 1").header().clone();
    eprintln!(
        "idle: origin_view {} skipped {:?} D_3 {idle_d3:?}; crash of {first}: origin_view {} \
         skipped {:?} D_3 {crash_d3:?}",
        idle_header.origin_view,
        idle_header.skipped_leaders.len(),
        crash_header.origin_view,
        crash_header.skipped_leaders.len(),
    );
    assert_eq!(idle_header.origin_view, 1);
    assert_eq!(crash_header.origin_view, 1);
    assert!(
        idle_header.skipped_leaders.is_empty(),
        "nobody attested the idle view"
    );
    assert_eq!(
        crash_header.skipped_leaders,
        vec![crash.v.committee.get(first).unwrap().clone()]
    );
    assert!(
        idle_d3.is_empty(),
        "idle arrival within f views demotes nobody"
    );
    assert_eq!(crash_d3, vec![first], "a crash under load is demoted (P4)");
}

/// Re-sign every timeout node `byz` sends with the load attestation `since` (a faulty signer).
fn forge_loads(c: &mut Cluster, byz: usize, since: Option<u64>) {
    forge_loads_by(c, &[byz], since);
}

/// Re-sign every timeout the nodes `byz` send with the load attestation `since` (faulty
/// signers acting together).
fn forge_loads_by(c: &mut Cluster, byz: &[usize], since: Option<u64>) {
    let signers: Vec<(usize, _)> = byz
        .iter()
        .map(|b| (*b, c.v.signer(u32::try_from(*b).unwrap()).clone()))
        .collect();
    let crypto = c.v.crypto.clone();
    c.rewrite = Box::new(move |from, msg| {
        let Some((_, signer)) = signers.iter().find(|(b, _)| *b == from) else {
            return;
        };
        if let WireMessage::Timeout(t) = msg {
            // A forger keeps its statement valid: within the load window (§2.1).
            t.loaded_since = since
                .filter(|since| *since <= t.view)
                .map(|since| since.max(t.view.saturating_sub(LOAD_WINDOW - 1)));
            let sign = |m: &[u8]| crate::crypto::Signer::sign(signer, m).expect("fixture signing");
            t.sig = sign(&t.preimage());
            if let Some(load) = t.load_preimage() {
                let shares = [t.sig, sign(&load)];
                t.sig = crate::types::Signature(
                    crate::crypto::Crypto::aggregate(&crypto, &shares)
                        .expect("fixture aggregation")
                        .0,
                );
            }
        }
    });
}

/// Byzantine direction 1 of (c): a faulty member attests load at every anchor of an idle chain.
/// No honest member held work, so at most `f` entries carry any bit: nobody is named or demoted
/// (requirement (a)).
#[test]
fn faulty_load_attestation_never_names_an_idle_leader() {
    let live = [0usize, 1, 2, 3];
    for byz in [1usize, 3] {
        let mut c = Cluster::with(4, LocalParams::default(), ChainParams::default(), true);
        forge_loads(&mut c, byz, Some(0));
        idle_until_view(&mut c, &live, 3, 400_000);
        deliver_work(&mut c, &live);
        let d3 = demoted_at(&mut c, &live, 3, 120_000);
        let header = c.blocks.get(&1).expect("height 1").header().clone();
        assert!(header.origin_view >= 3);
        assert!(
            header.skipped_leaders.is_empty(),
            "faulty {byz} alone named {:?}",
            header.skipped_leaders
        );
        assert!(d3.is_empty(), "faulty {byz} alone demoted {d3:?}");
    }
}

/// Byzantine direction 2 of (c): n = 7, the leader of view 0 crashed under load and a second
/// faulty member denies load in its timeouts. The five honest live members (`2f + 1`) all held
/// work, so every TC carries at least `f + 1` of their attestations: the crashed leader is named
/// and demoted (requirement (b′), P4).
#[test]
fn faulty_load_denial_never_unnames_a_loaded_failure() {
    let mut c = Cluster::with(7, LocalParams::default(), ChainParams::default(), false);
    let crashed = c.nodes[0]
        .core
        .as_ref()
        .unwrap()
        .topology_of(1)
        .unwrap()
        .leader(0);
    let crashed = usize::try_from(crashed).unwrap();
    let denier = (crashed + 1) % 7;
    forge_loads(&mut c, denier, None);
    c.crash(crashed);
    let running: Vec<usize> = (0..7).filter(|i| *i != crashed).collect();
    let d3 = demoted_at(&mut c, &running, 3, 200_000);
    let header = c.blocks.get(&1).expect("height 1").header().clone();
    assert_eq!(header.origin_view, 1);
    assert_eq!(
        header.skipped_leaders,
        vec![
            c.v.committee
                .get(u32::try_from(crashed).unwrap())
                .unwrap()
                .clone()
        ]
    );
    assert_eq!(d3, vec![u32::try_from(crashed).unwrap()]);
}

/// The demotion requirement with a full faulty minority, n = 7 (`f = 2`): one faulty member is
/// silent (crashed before height 1) and the other attests load at every anchor of a long idle
/// period. When work arrives, no header names and no `D_h` holds anyone but the silent member,
/// and the silent member is demoted after it fails a turn under load (requirement (a) with both
/// faulty members acting, and (b′) with `2f + 1` live honest holders).
#[test]
fn faulty_minority_on_an_idle_chain_demotes_only_the_silent_member() {
    let mut c = Cluster::with(7, LocalParams::default(), ChainParams::default(), true);
    let topology = c.nodes[0].core.as_ref().unwrap().topology_of(1).unwrap();
    let silent = usize::try_from(topology.leader(2)).unwrap();
    let forger = usize::try_from(topology.leader(4)).unwrap();
    assert_ne!(silent, forger);
    forge_loads_by(&mut c, &[forger], Some(0));
    c.crash(silent);
    let live: Vec<usize> = (0..7).filter(|i| *i != silent).collect();
    // Idle past a full rotation of height 1: every view fails and is advanced by a TC.
    idle_until_view(&mut c, &live, 9, 900_000);
    deliver_work(&mut c, &live);
    let silent_index = u32::try_from(silent).unwrap();
    let silent_key = c.v.committee.get(silent_index).unwrap().clone();
    let mut demoted_from = None;
    for height in 3..16 {
        let d = demoted_at(&mut c, &live, height, 300_000);
        assert!(
            d.iter().all(|m| *m == silent_index),
            "D_{height} = {d:?} holds a member other than the silent {silent}"
        );
        if demoted_from.is_none() && d.contains(&silent_index) {
            demoted_from = Some(height);
        }
    }
    for (height, block) in &c.blocks {
        assert!(
            block
                .header()
                .skipped_leaders
                .iter()
                .all(|k| *k == silent_key),
            "height {height} names {:?}",
            block.header().skipped_leaders
        );
    }
    assert!(
        demoted_from.is_some(),
        "the silent member {silent} is demoted once it fails a turn under load"
    );
}

/// The naming threshold at its boundary, n = 7 (`f = 2`): both faulty members attest load at
/// every anchor of a long idle period and every honest member is live. The timeouts of two
/// honest members of height 1 are lost (asynchrony) and the faulty members' own certificates
/// never reach anyone, so every TC an honest member forms holds both forged entries: exactly
/// `f` attestations covering every view, one fewer than the `f + 1` a header needs (§2.1,
/// `c(x) ≥ f + 1`). No header may name, and no `D_h` may hold, any member. A threshold of `f`
/// (`c(x) ≥ f`) names every leader of the period, honest ones included.
#[test]
fn exactly_f_forged_attestations_name_no_leader() {
    let mut c = Cluster::with(7, LocalParams::default(), ChainParams::default(), true);
    let topology = c.nodes[0].core.as_ref().unwrap().topology_of(1).unwrap();
    // Work arrives in view 9, led by `L(1, 2)`: an honest proposer.
    let forgers = [
        usize::try_from(topology.leader(3)).unwrap(),
        usize::try_from(topology.leader(5)).unwrap(),
    ];
    let proposer = usize::try_from(topology.leader(9)).unwrap();
    assert!(!forgers.contains(&proposer));
    let quiet: Vec<usize> = (0..7)
        .filter(|i| !forgers.contains(i) && *i != proposer)
        .take(2)
        .collect();
    forge_loads_by(&mut c, &forgers, Some(0));
    c.filter = Box::new(move |from, _, msg| {
        let lost_timeout =
            quiet.contains(&from) && matches!(msg, WireMessage::Timeout(t) if t.height == 1);
        // A faulty member's own TC carries its own unforged entry; it is withheld.
        let withheld =
            forgers.contains(&from) && matches!(msg, WireMessage::Tc(_) | WireMessage::Status(_));
        lost_timeout || withheld
    });
    let live: Vec<usize> = (0..7).collect();
    idle_until_view(&mut c, &live, 9, 900_000);
    deliver_work(&mut c, &live);
    for height in 3..8 {
        let d = demoted_at(&mut c, &live, height, 300_000);
        assert!(
            d.is_empty(),
            "D_{height} = {d:?}: f forged attestations demoted a member"
        );
    }
    let first = c
        .blocks
        .get(&1)
        .expect("height 1 committed")
        .header()
        .clone();
    assert!(
        first.origin_view >= 7,
        "the first block follows a full rotation of idle views (origin view {})",
        first.origin_view
    );
    for (height, block) in &c.blocks {
        assert!(
            block.header().skipped_leaders.is_empty(),
            "height {height} names {:?} on f attestations",
            block.header().skipped_leaders
        );
    }
}
