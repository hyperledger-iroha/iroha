//! §13.5 driver conformance: the production kernel runs every honest replica of the
//! `iroha_sumeragi` simulator's seeded worlds, under the world's oracles checked after every
//! event — O-AGR, O-SIGN, O-PBS, O-LIVE and O-MEM among them — and the O4 answer oracle of the
//! host. Scenarios F9 (loss, duplication, reordering), F13 (crash-restart churn at action
//! boundaries and write completions), F14 (whole-cluster restarts), F27 (failed writes retried
//! by the driver, store tail loss, key-store rollback), F29 (CPU flood, Tick lateness P6), F32
//! (cluster restarts around a lock or a `CommitQC`) and F37 (genuine signer supersets
//! rejected by exact-quorum checks); and the O2 kill of a replica at each write completion.
//!
//! Seeds: `SUMERAGI_SIM_SEEDS` (count per scenario, default 3 in debug, 8 in release) from
//! `SUMERAGI_SIM_SEED_BASE`, or `SUMERAGI_SIM_SEED` for exactly one.

use iroha_sumeragi::{
    pacemaker::{FRAME_OVERHEAD, minimum_transport_frame_bytes},
    sim::{
        Scenario, World,
        byz::NetRule,
        run,
        scenario::{Fault, IoKill, Workload},
        scenarios::{self, Builder},
        world::seeds,
    },
};

use super::sim_host::{PEAK_HELD, STARTS, driver_host};

fn default_seeds() -> u64 {
    if cfg!(debug_assertions) { 3 } else { 8 }
}

/// Run `builder` over the seeds with the driver hosting every honest replica; panic with the
/// first failure report.
fn conformance(name: &str, builder: Builder) -> Vec<World> {
    let mut worlds = Vec::new();
    for seed in seeds(default_seeds()) {
        let mut sc = builder(seed);
        sc.host = driver_host;
        let honest = (0..sc.machines()).filter(|m| !sc.is_byz(*m)).count();
        STARTS.with(|s| s.set(0));
        let world = run(sc).unwrap_or_else(|report| panic!("{name} (driver host): {report}"));
        let starts = STARTS.with(std::cell::Cell::get);
        assert!(
            starts >= u64::try_from(honest).unwrap(),
            "{name} seed {seed}: the driver hosted every honest replica ({starts} starts)"
        );
        let heights = world.oracle.refs[0].len();
        assert!(heights > 0, "{name} seed {seed}: nothing committed");
        eprintln!(
            "{name} seed {seed}: {heights} heights, {} crashes, {} events",
            world.stats.crashes, world.stats.events
        );
        worlds.push(world);
    }
    worlds
}

#[test]
fn f09_loss_duplication_reordering() {
    conformance("F9", scenarios::f09);
}

#[test]
fn f13_crash_restart_churn() {
    let worlds = conformance("F13", scenarios::f13);
    assert!(worlds.iter().any(|w| w.stats.crashes > 0));
}

#[test]
fn f14_whole_cluster_restart() {
    conformance("F14", scenarios::f14);
}

#[test]
fn f27_storage_faults_retried() {
    conformance("F27", scenarios::f27);
}

#[test]
fn f29_cpu_flood() {
    conformance("F29", scenarios::f29);
}

#[test]
fn f32_cluster_restart_lock_or_cqc() {
    conformance("F32", scenarios::f32);
}

/// The lock-superseded release (§7.4 body durability). Exercise split-brain and hidden-QC races
/// under all the driver oracles. A fixed vote blackout forces distinct proposals before the first
/// lock, independently of which seeds the caller selects for the races.
#[test]
fn lock_race_bodies_released_through_driver() {
    conformance("F8", scenarios::f08);
    conformance("F33", scenarios::f33);
    let mut sc = scenarios::smoke(0, 4);
    sc.host = driver_host;
    sc.net_rules = vec![NetRule::DropVotes {
        from: 0,
        until: 15_000,
    }];
    sc.heal_at = 15_000;
    sc.duration = 40_000;
    let world = run(sc).unwrap_or_else(|report| panic!("vote blackout: {report}"));
    assert!(world.committed(0) > 0, "no commit after votes resumed");
    assert!(
        world.stats.released_bodies > 0,
        "the first lock after the blackout released no stored body"
    );
}

#[test]
fn exact_quorum_adversary_commits_through_driver() {
    let worlds = conformance("exact-quorum", scenarios::exact_quorum_adversary);
    assert!(worlds.iter().all(|world| !world.oracle.refs[0].is_empty()));
}

/// O2 on the driver: a replica killed at each of its first write completions — just before the
/// write is durable, or right after it and before anything waiting for it — never exposed
/// anything its durable record did not cover (O-PBS at every exposure), never signed twice
/// (O-SIGN) and rejoins (O-AGR, O-LIVE), whether the crash keeps or loses the body-store changes
/// that no durable record covers.
#[test]
fn o2_kill_at_each_write_completion() {
    let base = || {
        let mut sc: Scenario = scenarios::smoke(0, 4);
        sc.host = driver_host;
        sc.heal_at = 12_000;
        sc.duration = 25_000;
        sc
    };
    let plain = run(base()).unwrap_or_else(|e| panic!("{e}"));
    let writes = plain.io_completions[0];
    assert!(writes >= 40, "{writes}");
    let last = if cfg!(debug_assertions) {
        40
    } else {
        writes.min(120)
    };
    for nth in 1..=last {
        for (before_durable, keep) in [(true, false), (false, false), (false, true)] {
            let mut sc = base();
            sc.keep_unfenced_bodies = keep;
            sc.io_kill = Some(IoKill {
                machine: 0,
                nth,
                before_durable,
                down: 300,
            });
            let world = run(sc)
                .unwrap_or_else(|e| panic!("kill at write {nth} (before {before_durable}): {e}"));
            assert_eq!(world.stats.crashes, 1, "write {nth}");
            assert!(
                world.committed(0) >= 5,
                "write {nth}: {}",
                world.committed(0)
            );
        }
    }
}

/// A replica's disk fails every write for 20 s while the others commit, then recovers. The
/// core keeps running behind its unwritten record (timeouts, rebroadcasts, requests), yet the
/// driver's queues stay within the O-MEM bounds after every event — held effects, one queued
/// record per key, bodies of unapplied heights only, bounded executor and serving queues — and
/// the replica catches up afterwards (O-AGR, O-LIVE).
#[test]
fn long_write_failure_keeps_queues_bounded() {
    for seed in seeds(default_seeds()) {
        let mut sc: Scenario = scenarios::smoke(seed, 4);
        sc.host = driver_host;
        let victim = usize::try_from(seed % 4).unwrap();
        let fail = move |ppm: u32| -> Fault {
            Fault::Custom(Box::new(move |world: &mut World| {
                world.machines[victim].profile.write_fail_ppm = ppm;
            }))
        };
        sc.script.push((5_000, fail(1_000_000)));
        sc.script.push((25_000, fail(0)));
        sc.heal_at = 25_000;
        sc.duration = 45_000;
        PEAK_HELD.with(|peak| peak.set(0));
        let world = run(sc).unwrap_or_else(|e| panic!("seed {seed}: {e}"));
        let peak = PEAK_HELD.with(std::cell::Cell::get);
        assert!(
            peak >= 20,
            "seed {seed}: the victim held its effects ({peak})"
        );
        let lead = world.committed(usize::from(victim == 0));
        assert!(
            world.committed(victim) + 3 >= lead,
            "seed {seed}: the victim caught up ({} of {lead})",
            world.committed(victim)
        );
        eprintln!(
            "long write failure seed {seed}: victim {victim}, peak held {peak}, {lead} heights"
        );
    }
}

/// §7.4 body admission, the decisive liveness case. One replica's body device holds two and a
/// half full payloads; every vote is dropped for 15 s while the leaders keep proposing full
/// blocks at one height. Under the old rule the third body of that height does not fit, its
/// write stays at the head of the ordered persistence queue, every later record waits behind
/// it, and the replica never votes, times out or applies again. With admission before custody
/// the replica refuses bodies that do not fit before its core takes them (the device never
/// refuses a write it was asked for), follows the next `CommitQC`s through the record kept for
/// the next applied body, applies and prunes, and stays within three heights of the others.
#[test]
fn body_store_full_replica_rejoins() {
    for seed in seeds(default_seeds()) {
        let mut sc: Scenario = scenarios::smoke(seed, 4);
        sc.host = driver_host;
        let max: u32 = 64 * 1024;
        sc.params.max_block_bytes = max;
        sc.local.sync_max_bytes = max + FRAME_OVERHEAD;
        sc.net.frame_limit = minimum_transport_frame_bytes(max);
        // More than a full block of transactions per block time: every block is full.
        sc.workload = Some(Workload {
            every_min: 30,
            every_max: 60,
            pad: 4_096,
            ..Workload::default()
        });
        let victim = usize::try_from(seed % 4).unwrap();
        let mut profile = sc.profile(victim);
        profile.body_capacity = Some(5 * u64::from(max) / 2);
        sc.set_profile(victim, profile);
        sc.net_rules = vec![NetRule::DropVotes {
            from: 5_000,
            until: 20_000,
        }];
        sc.heal_at = 20_000;
        sc.duration = 45_000;
        let world = run(sc).unwrap_or_else(|e| panic!("seed {seed}: {e}"));
        let lead = world.committed(usize::from(victim == 0));
        assert!(
            world.committed(victim) + 3 >= lead,
            "seed {seed}: the victim rejoined ({} of {lead})",
            world.committed(victim)
        );
        assert!(lead >= 10, "seed {seed}: the others committed ({lead})");
        assert_eq!(
            world.stats.capacity_refusals, 0,
            "seed {seed}: the driver never asked the device for a body it could not take"
        );
        eprintln!(
            "full body store seed {seed}: victim {victim}, {} of {lead} heights",
            world.committed(victim)
        );
    }
}

/// F40 (§15 Q2), seed 0. Size two stores to the exact signed prefix of a
/// vote blackout, *in addition to* six certified records and one apply slot.
/// Compare with the same network where only one member runs out of space.
/// The constrained pair cannot fresh-prepare a quorum after healing. The
/// live members still hold a common earlier successful Prepare. Their
/// delayed votes can recover that exact certificate without deleting files.
#[test]
fn f40_signed_prefix_recovers_with_quorum_under_pressure() {
    use super::super::custody::{RESERVE_RECORDS, record_bound};
    use crate::sumeragi::body_record::record_len;
    const PREFIX: u64 = 14_000;
    const HEAL: u64 = 20_000;
    const END: u64 = 100_000;
    let scenario = || {
        let mut sc = scenarios::smoke(0, 4);
        sc.name = "F40".into();
        sc.host = driver_host;
        sc.net_rules = vec![NetRule::DropVotes {
            from: 0,
            until: HEAL,
        }];
        sc.heal_at = HEAL;
        sc.duration = END;
        sc.script.push((PREFIX + 1, Fault::Crash(0)));
        sc.script.push((PREFIX + 301, Fault::Restart(0)));
        sc
    };
    let bytes = |world: &World, m: usize| {
        world.replicas[m]
            .bodies
            .values()
            .map(|body| record_len(body).unwrap())
            .sum::<u64>()
    };
    let mut control = World::new(scenario());
    control.run_until(PREFIX);
    assert!(control.failure.is_none(), "{:?}", control.failure);
    let fresh = [bytes(&control, 0), bytes(&control, 1)];
    let record = record_bound(u64::from(scenario().params.max_block_bytes));
    for m in 0..2 {
        let replica = &control.replicas[m];
        assert!(
            replica.bodies.len() >= 2,
            "distinct proposals before the first lock"
        );
        assert!(
            replica.records.values().any(|file| {
                file.record.prepare_signature.is_some() && file.record.lock.is_none()
            })
        );
    }
    for limited in [1, 2] {
        let mut sc = scenario();
        for (m, &share) in fresh.iter().enumerate().take(limited) {
            let mut profile = sc.profile(m);
            profile.body_capacity = Some((RESERVE_RECORDS + 1) * record + share);
            sc.set_profile(m, profile);
        }
        let mut world = World::new(sc);
        world.run_until(PREFIX);
        for (m, &share) in fresh.iter().enumerate().take(limited) {
            assert_eq!(bytes(&world, m), share);
        }
        world.run_until(HEAL - 1);
        assert!(world.failure.is_none(), "{:?}", world.failure);
        assert!(
            world.oracle.refs[0].is_empty(),
            "no commit during vote blackout"
        );
        for (m, &share) in fresh.iter().enumerate().take(limited) {
            assert_eq!(bytes(&world, m), share);
            let status = world.replicas[m].host.core().unwrap().status();
            assert!(!status.abstaining && status.high_qc_view.is_none());
            let limit = world.machines[m].profile.body_capacity.unwrap();
            assert_eq!(limit - share, (RESERVE_RECORDS + 1) * record);
        }
        world.run().unwrap_or_else(|report| {
            panic!(
                "F40 must recover a delayed Prepare quorum with {limited} full members: {report}"
            )
        });
        for replica in &world.replicas {
            assert!(
                replica.applied.0 > 0,
                "F40 must recover a delayed Prepare quorum"
            );
        }
        for m in 0..limited {
            assert!(bytes(&world, m) <= world.machines[m].profile.body_capacity.unwrap());
        }
        assert_eq!(world.stats.crashes, 1);
        assert_eq!(world.stats.capacity_refusals, 0);
    }
}

/// F40, seed 0. Every member fills its own fresh share with the same
/// signed prefix. The blackout lasts across a simultaneous loss of RAM.
#[test]
fn f40_all_holders_restart_after_the_last_signed_view() {
    restart_under_full_custody(true);
}

/// Both groups have two holders. Without the live members' newer
/// acknowledgement, neither view can collect three votes after healing.
#[test]
fn f40_two_restarted_and_two_live_holders_recover_the_last_signed_view() {
    restart_under_full_custody(false);
}

fn restart_under_full_custody(all: bool) {
    use super::super::custody::{RESERVE_RECORDS, record_bound};
    use crate::sumeragi::body_record::record_len;
    const FILL: u64 = 6_000;
    // At 14 s not every member has durably moved beyond the live vote
    // window. Keep the stores full throughout two further timeouts.
    const CRASH: u64 = 36_000;
    const HEAL: u64 = CRASH + 6_000;
    let scenario = || {
        let mut sc = scenarios::smoke(0, 4);
        sc.name = "F40".into();
        // Keep one transaction per legal payload even after the long blackout.
        // Otherwise the accumulated second block alone exceeds the entire
        // two-record fresh share even after the first height is pruned.
        sc.params.max_block_bytes = 1024;
        sc.workload.as_mut().unwrap().pad = 768;
        sc.host = driver_host;
        sc.net_rules = vec![NetRule::DropVotes {
            from: 0,
            until: HEAL,
        }];
        sc.heal_at = HEAL;
        sc.duration = HEAL + 80_000;
        if all {
            sc.script.push((CRASH, Fault::CrashAll));
            sc.script.push((CRASH + 300, Fault::RestartAll));
        } else {
            for m in 0..2 {
                sc.script.push((CRASH, Fault::Crash(m)));
            }
            for m in 0..2 {
                sc.script.push((CRASH + 300, Fault::Restart(m)));
            }
        }
        sc
    };
    let bytes = |world: &World, m: usize| {
        world.replicas[m]
            .bodies
            .values()
            .map(|body| record_len(body).unwrap())
            .sum::<u64>()
    };
    let mut sc = scenario();
    let reserve = (RESERVE_RECORDS + 1) * record_bound(u64::from(sc.params.max_block_bytes));
    let mut control = World::new(scenario());
    control.run_until(FILL);
    assert!(control.failure.is_none(), "{:?}", control.failure);
    for m in 0..4 {
        assert!(control.replicas[m].bodies.len() >= 2);
        let mut profile = sc.profile(m);
        assert!(bytes(&control, m) >= u64::from(sc.params.max_block_bytes));
        profile.body_capacity = Some(reserve + bytes(&control, m));
        sc.set_profile(m, profile);
    }
    let mut world = World::new(sc);
    world.run_until(CRASH - 1);
    assert!(world.failure.is_none(), "{:?}", world.failure);
    let mut candidate = None;
    for (m, replica) in world.replicas.iter().enumerate() {
        assert_eq!(bytes(&world, m), bytes(&control, m));
        let record = &replica.records.values().next().unwrap().record;
        assert!(record.lock.is_none() && record.prepare_signature.is_some());
        let prepared = record.prepare.unwrap();
        assert!(
            record.resume_view() > prepared.view + 1,
            "member {m} still has Prepare v{} in the live window at durable v{}",
            prepared.view,
            record.resume_view(),
        );
        assert_eq!(*candidate.get_or_insert(prepared), prepared);
    }
    world.run_until(HEAL - 1);
    assert!(world.failure.is_none(), "{:?}", world.failure);
    assert_eq!(world.stats.crashes, if all { 4 } else { 2 });
    assert!(world.oracle.refs[0].is_empty());
    for (m, replica) in world.replicas.iter().enumerate() {
        assert!(replica.host.core().unwrap().status().high_qc_view.is_none());
        assert_eq!(bytes(&world, m), bytes(&control, m));
    }
    world.run().unwrap();
    for (m, replica) in world.replicas.iter().enumerate() {
        assert!(replica.applied.0 > 0);
        assert!(bytes(&world, m) <= reserve + bytes(&control, m));
    }
    assert_eq!(world.stats.capacity_refusals, 0);
}

/// F40, seed 0. Two members exhausted the fresh share one view before
/// the other two. Neither final Prepare has three original signers.
#[test]
fn f40_restarts_recover_the_first_prepare_after_a_two_two_split() {
    recover_first_after_uneven_prefix(false);
}

/// F40, seed 0. Every member has a different final Prepare. All four
/// have a durable successful Prepare from the first view.
#[test]
fn f40_restarts_recover_the_first_prepare_after_four_distinct_last_views() {
    recover_first_after_uneven_prefix(true);
}

fn recover_first_after_uneven_prefix(distinct: bool) {
    use super::super::custody::{RESERVE_RECORDS, record_bound};
    use crate::sumeragi::body_record::record_len;
    let crash = if distinct { 90_000 } else { 36_000 };
    let heal = crash + 6_000;
    let scenario = || {
        let mut sc = scenarios::smoke(0, 4);
        sc.name = "F40".into();
        sc.host = driver_host;
        sc.params.max_block_bytes = 1024;
        sc.workload.as_mut().unwrap().pad = 768;
        sc.net_rules = vec![NetRule::DropVotes {
            from: 0,
            until: heal,
        }];
        sc.heal_at = heal;
        sc.duration = heal + 80_000;
        sc.script.push((crash, Fault::CrashAll));
        sc.script.push((crash + 300, Fault::RestartAll));

        sc
    };
    let mut sc = scenario();

    // Calibrate using actual stored records. Each leader has room for
    // its final proposal so that no earlier refusal changes the prefix.
    let mut control = World::new(scenario());
    control.run_until(20_000);
    assert!(control.failure.is_none(), "{:?}", control.failure);
    let mut last = [1_u64; 4];
    for body in control.replicas[0].bodies.values() {
        let header = body.header();
        if (1..=4).contains(&header.origin_view) {
            let owner = control.instances[0]
                .committee(1)
                .get(header.proposer)
                .unwrap();
            let m = control.key_owner[owner];
            if distinct {
                last[m] = header.origin_view;
            } else if header.origin_view == 2 {
                last[m] = 2;
                last[(m + 1) % 4] = 2;
            }
        }
    }
    let mut views = last;
    views.sort_unstable();
    assert_eq!(views, if distinct { [1, 2, 3, 4] } else { [1, 1, 2, 2] });
    let reserve = (RESERVE_RECORDS + 1) * record_bound(u64::from(sc.params.max_block_bytes));
    let bytes = |w: &World, m: usize, view: u64| {
        w.replicas[m]
            .bodies
            .values()
            .filter(|body| body.header().origin_view <= view)
            .map(|body| record_len(body).unwrap())
            .sum::<u64>()
    };
    let shares: [u64; 4] = std::array::from_fn(|m| bytes(&control, m, last[m]));
    for (m, &share) in shares.iter().enumerate() {
        let mut profile = sc.profile(m);
        profile.body_capacity = Some(share + reserve);
        sc.set_profile(m, profile);
    }
    let signed = |w: &World, m: usize| {
        let record = &w.replicas[m].records.values().next().unwrap().record;
        assert!(record.lock.is_none() && record.prepare_signature.is_some());
        record.prepare.unwrap()
    };
    let mut w = World::new(sc);
    // Wait for all original signing writes, including stage-B voters.
    // Do not infer a shared vote from four copies of the body.
    for step in 1..=60 {
        w.run_until(step * 100);
        if w.replicas.iter().all(|r| {
            r.records
                .values()
                .any(|file| file.record.prepare_signature.is_some())
        }) {
            break;
        }
    }
    let first = signed(&w, 0);
    assert_eq!(first.view, 0);
    for m in 0..4 {
        assert_eq!(signed(&w, m), first);
    }
    for t in [crash - 1, heal - 1] {
        w.run_until(t);
        assert!(w.failure.is_none(), "{:?}", w.failure);
        assert!(w.oracle.refs[0].is_empty());
        assert_eq!(w.stats.crashes, if t < crash { 0 } else { 4 });
        for (m, r) in w.replicas.iter().enumerate() {
            let record = &r.records.values().next().unwrap().record;
            let vote = signed(&w, m);
            assert_eq!(vote.view, last[m]);
            assert!(record.resume_view() > vote.view + 1);
            assert!(r.bodies.contains_key(&first.block_hash));
            assert!(r.bodies.contains_key(&vote.block_hash));
            assert_eq!(bytes(&w, m, u64::MAX), shares[m]);
            let status = r.host.core().unwrap().status();
            assert!(!status.abstaining && status.high_qc_view.is_none());
        }
    }
    w.run()
        .unwrap_or_else(|report| panic!("F40 last views {last:?}: {report}"));
    let block = &w.oracle.refs[0][&1];
    assert_eq!((block.bh, block.result), (first.block_hash, first.result));
    assert_eq!(block.header.origin_view, first.view);
    assert!(block.view > *last.iter().max().unwrap());
    for (m, r) in w.replicas.iter().enumerate() {
        assert!(r.applied.0 >= 3);
        assert!(bytes(&w, m, u64::MAX) <= shares[m] + reserve);
    }
    assert_eq!(w.stats.capacity_refusals, 0);
}

/// Size the fresh share from the first two solo Prepare bodies on each machine.
pub(super) fn disjoint_prefix(heal: u64) -> (impl Fn() -> Scenario, [u64; 4]) {
    use crate::sumeragi::body_record::record_len;

    let scenario = move || {
        let mut sc = scenarios::smoke(0, 4);
        sc.name = "F40".into();
        sc.host = driver_host;
        sc.params.max_block_bytes = 1024;
        sc.workload.as_mut().unwrap().pad = 768;
        sc.net_rules = (0..4).map(NetRule::DropRowsTo).collect();
        sc.heal_at = heal;
        sc.duration = heal + 500_000;
        sc
    };

    // Measure the first two durable records per machine.
    let mut control = World::new(scenario());
    control.run_until(heal - 6_001);
    assert!(control.failure.is_none(), "{:?}", control.failure);
    let shares: [u64; 4] = std::array::from_fn(|m| {
        let mut records: Vec<_> = control.replicas[m]
            .bodies
            .values()
            .map(|body| (body.header().origin_view, record_len(body).unwrap()))
            .collect();
        records.sort_unstable();
        records[0].1 + records[1].1
    });
    (scenario, shares)
}

/// F40 (§7.4), seed 0. Lose payload rows instead of votes so each leader
/// prepares alone. After B reopens its original store, vary only its free
/// space for the pending proposal. This checks admission at the byte
/// boundary, independently of recovery from prolonged full-store pressure.
#[test]
fn f40_disjoint_restart_requires_room_for_the_exact_prepare_body() {
    use iroha_sumeragi::{message::VoteKind, preimage::vote_preimage};

    use super::super::custody::{RESERVE_RECORDS, record_bound};
    use super::sim_host::REFUSED_BODIES;
    use crate::sumeragi::body_record::record_len;

    const B: usize = 1;
    const HEAL: u64 = 176_000;
    let (scenario, shares) = disjoint_prefix(HEAL);
    let bound = record_bound(u64::from(scenario().params.max_block_bytes));
    let reserve = (RESERVE_RECORDS + 1) * bound;

    // A and B fill their shares. C and D each have one additional maximum-sized slot.
    let mut baseline = None;
    for shortfall in [1, 0] {
        let mut sc = scenario();
        for (m, share) in shares.into_iter().enumerate() {
            let mut profile = sc.profile(m);
            profile.body_capacity = Some(reserve + share + if m < 2 { 0 } else { bound });
            sc.set_profile(m, profile);
        }
        let mut w = World::new(sc);
        w.run_until(HEAL - 6_001);
        w.run_until(HEAL - 1);
        assert!(w.failure.is_none(), "{:?}", w.failure);
        assert!(w.oracle.refs[0].is_empty());
        let snapshot: Vec<_> =
            w.replicas
                .iter()
                .enumerate()
                .map(|(m, r)| {
                    assert_eq!(r.records.len(), 1);
                    let saved = r.records.values().next().unwrap();
                    let record = &saved.record;
                    assert!(record.prepare_signature.is_some() && record.lock.is_none());
                    for vote in [
                        record.first_prepare.as_ref().unwrap().0,
                        record.prepare.unwrap(),
                    ] {
                        assert!(r.bodies.contains_key(&vote.block_hash));
                        assert!(w.replicas.iter().enumerate().all(|(other, peer)| other == m
                            || !peer.bodies.contains_key(&vote.block_hash)));
                    }
                    (saved.bytes.clone(), r.bodies.clone())
                })
                .collect();
        assert_eq!(*baseline.get_or_insert_with(|| snapshot.clone()), snapshot);

        let saved = w.replicas[B]
            .records
            .values()
            .next()
            .unwrap()
            .record
            .clone();
        let held = &snapshot[B].1;
        assert_eq!(held.len(), 2);
        assert_eq!(
            held.values()
                .map(|body| record_len(body).unwrap())
                .sum::<u64>(),
            shares[B]
        );
        let pending = w.replicas[3]
            .records
            .values()
            .next()
            .unwrap()
            .record
            .prepare
            .unwrap();
        let body = &snapshot[3].1[&pending.block_hash];
        assert_eq!(
            (
                body.header().height,
                body.header().origin_view,
                pending.view
            ),
            (1, 10, 10)
        );
        let bytes = record_len(body).unwrap();
        let vote = vote_preimage(
            VoteKind::Prepare,
            &saved.instance,
            &saved.epoch,
            saved.height,
            pending.view,
            &pending.block_hash,
            &pending.result,
        );
        assert!(!w.log.lock().unwrap().was_signed(&saved.key, &vote));

        let store = w.machines[B].store_id;
        let keys = w.machines[B].keys.clone();
        w.crash(B);
        w.run_until(HEAL + 299);
        assert!(!w.machines[B].up);
        w.machines[B].profile.body_capacity = Some(reserve + shares[B] + bytes - shortfall);
        w.restart(B);
        assert!(w.failure.is_none(), "{:?}", w.failure);
        assert!(w.machines[B].up);
        assert_eq!(w.machines[B].store_id, store);
        assert_eq!(w.machines[B].keys, keys);
        assert_eq!(w.replicas[B].records[&saved.key].bytes, snapshot[B].0);
        assert_eq!(&w.replicas[B].bodies, held);
        assert_eq!(w.stats.released_bodies, 0);

        // Observe this delivery in the driver and check the original
        // signer's log. Forwarded votes are not evidence that B signed.
        REFUSED_BODIES.set(Some(Default::default()));
        w.run_until(HEAL + 6_000);
        let refused = REFUSED_BODIES.take().unwrap();
        assert!(w.failure.is_none(), "{:?}", w.failure);
        assert_eq!(w.stats.crashes, 1);
        assert_eq!(w.stats.capacity_refusals, 0);
        let signed = w.log.lock().unwrap().was_signed(&saved.key, &vote);
        if shortfall == 1 {
            assert!(refused.contains(&(B, pending.block_hash)));
            assert!(!signed);
            let current = &w.replicas[B].records[&saved.key].record;
            assert_eq!(current.first_prepare, saved.first_prepare);
            assert_eq!(current.prepare, saved.prepare);
            assert_eq!(current.prepare_signature, saved.prepare_signature);
            assert_eq!(&w.replicas[B].bodies, held);
            assert_eq!(w.stats.released_bodies, 0);
        } else {
            assert!(!refused.contains(&(B, pending.block_hash)));
            assert!(signed);
            let first = &w.oracle.refs[0][&1];
            assert_eq!(
                (first.bh, first.result, first.view),
                (pending.block_hash, pending.result, pending.view)
            );
            assert_eq!(&first.header, body.header());
            assert!(w.replicas.iter().all(|r| r.applied.0 >= 3));
        }
    }
}

/// F40 (§7.4), seed 0. A pair prepares the same body after the row
/// partition heals. Only after B has refused that body do we reopen its
/// store with room to join the pair in their still-live view.
#[test]
fn f40_disjoint_pair_retains_custody_until_a_third_store_reopens_in_view() {
    use iroha_sumeragi::{message::VoteKind, preimage::vote_preimage};

    use super::super::custody::{RESERVE_RECORDS, record_bound};
    use super::sim_host::REFUSED_BODIES;
    use crate::sumeragi::body_record::record_len;

    const B: usize = 1;
    const C: usize = 2;
    const D: usize = 3;
    const HEAL: u64 = 176_000;
    let (scenario, shares) = disjoint_prefix(HEAL);
    let mut sc = scenario();
    sc.duration = HEAL + 120_000;
    let bound = record_bound(u64::from(sc.params.max_block_bytes));
    let reserve = (RESERVE_RECORDS + 1) * bound;
    for (m, share) in shares.into_iter().enumerate() {
        let mut profile = sc.profile(m);
        profile.body_capacity = Some(reserve + share + if m < C { 0 } else { bound });
        sc.set_profile(m, profile);
    }
    let mut w = World::new(sc);
    w.run_until(HEAL - 6_001);
    w.run_until(HEAL - 1);
    assert!(w.failure.is_none(), "{:?}", w.failure);
    assert_eq!(w.instances[0].committee(1).q(), 3);
    assert!(w.oracle.refs[0].is_empty());
    let mut saved = Vec::new();
    for (m, r) in w.replicas.iter().enumerate() {
        let record = &r.records.values().next().unwrap().record;
        assert!(record.prepare_signature.is_some() && record.lock.is_none());
        for vote in [
            record.first_prepare.as_ref().unwrap().0,
            record.prepare.unwrap(),
        ] {
            for (n, peer) in w.replicas.iter().enumerate() {
                assert_eq!(peer.bodies.contains_key(&vote.block_hash), m == n);
            }
        }
        saved.push((record.clone(), r.bodies.clone()));
    }
    let pending = saved[D].0.prepare.unwrap();
    let body = &saved[D].1[&pending.block_hash];
    assert_eq!(
        (
            body.header().height,
            body.header().origin_view,
            pending.view
        ),
        (1, 10, 10)
    );
    let vote = vote_preimage(
        VoteKind::Prepare,
        &saved[D].0.instance,
        &saved[D].0.epoch,
        saved[D].0.height,
        pending.view,
        &pending.block_hash,
        &pending.result,
    );

    // Wait for actual driver refusal and the second durable signature.
    // Neither a forwarded vote nor a received body proves a local Prepare.
    REFUSED_BODIES.set(Some(Default::default()));
    for step in 1..=60 {
        w.run_until(HEAL + step * 100);
        let current = &w.replicas[C].records[&saved[C].0.key].record;
        if current.prepare == Some(pending)
            && current.prepare_signature.is_some()
            && REFUSED_BODIES
                .with_borrow(|seen| seen.as_ref().unwrap().contains(&(B, pending.block_hash)))
        {
            break;
        }
    }
    let refused = REFUSED_BODIES.take().unwrap();
    assert!(w.failure.is_none(), "{:?}", w.failure);
    assert!(refused.contains(&(B, pending.block_hash)));
    assert!(w.oracle.refs[0].is_empty());
    assert_eq!(w.stats.released_bodies, 0);
    for (m, (prior, held)) in saved.iter().enumerate() {
        let r = &w.replicas[m];
        let current = &r.records[&prior.key].record;
        assert!(current.lock.is_none());
        assert_eq!(r.host.core().unwrap().status().view, pending.view);
        assert_eq!(w.log.lock().unwrap().was_signed(&prior.key, &vote), m >= C);
        for (hash, original) in held {
            assert_eq!(&r.bodies[hash], original);
        }
        if m >= C {
            assert_eq!(current.prepare, Some(pending));
            assert!(current.prepare_signature.is_some());
            assert_eq!(&r.bodies[&pending.block_hash], body);
        } else {
            assert_eq!(current.prepare, prior.prepare);
            assert_eq!(&r.bodies, held);
        }
    }

    let (record, held) = &saved[B];
    let store = w.machines[B].store_id;
    let keys = w.machines[B].keys.clone();
    let safety = w.replicas[B].records[&record.key].bytes.clone();
    w.crash(B);
    w.run_until(w.now + 300);
    assert!(!w.machines[B].up);
    assert!(w.oracle.refs[0].is_empty());
    w.machines[B].profile.body_capacity = Some(reserve + shares[B] + record_len(body).unwrap());
    let reopened = w.now;
    w.restart(B);
    assert_eq!(w.machines[B].store_id, store);
    assert_eq!(w.machines[B].keys, keys);
    assert_eq!(w.replicas[B].records[&record.key].bytes, safety);
    assert_eq!(&w.replicas[B].bodies, held);
    assert_eq!(w.stats.released_bodies, 0);

    w.run_until(reopened + 6_000);
    assert!(w.failure.is_none(), "{:?}", w.failure);
    let first = &w.oracle.refs[0][&1];
    assert!(first.at >= reopened);
    assert_eq!(
        (first.bh, first.result, first.view),
        (pending.block_hash, pending.result, pending.view)
    );
    assert_eq!(&first.header, body.header());
    assert!(w.log.lock().unwrap().was_signed(&record.key, &vote));
    w.run().unwrap();
    assert_eq!(w.stats.crashes, 1);
    assert_eq!(w.stats.capacity_refusals, 0);
    assert!(w.replicas.iter().all(|r| r.applied.0 >= 3));
}

/// F40, seed 0. Only three members saw the initial proposal. Each later
/// body belongs to just one leader. Two matching first votes and an
/// unrelated third voter cannot release custody while the last signer is down.
#[test]
fn f40_full_disjoint_stores_recover_when_the_third_original_signer_returns() {
    use iroha_sumeragi::{message::VoteKind, preimage::vote_preimage};

    use super::super::custody::{RESERVE_RECORDS, record_bound};
    use crate::sumeragi::body_record::record_len;

    const CRASH: u64 = 170_000;
    const HEAL: u64 = 176_000;
    const RETURN: u64 = HEAL + 6_000;
    let scenario = || {
        let mut sc = scenarios::smoke(0, 4);
        sc.name = "F40".into();
        sc.host = driver_host;
        sc.params.max_block_bytes = 1024;
        sc.workload.as_mut().unwrap().pad = 768;
        sc.net_rules = vec![NetRule::DropVotes {
            from: 0,
            until: HEAL,
        }];
        sc.heal_at = HEAL;
        sc.duration = RETURN + 120_000;
        sc
    };
    let mut sc = scenario();
    let reserve = (RESERVE_RECORDS + 1) * record_bound(u64::from(sc.params.max_block_bytes));

    // Pick two different machines from the real seed's leader order.
    let mut leaders = World::new(scenario());
    leaders.run_until(6_000);
    assert!(leaders.failure.is_none(), "{:?}", leaders.failure);
    let leader = |view| {
        let header = leaders.replicas[0]
            .bodies
            .values()
            .find(|body| body.header().origin_view == view)
            .unwrap()
            .header();
        leaders.key_owner[leaders.instances[0]
            .committee(1)
            .get(header.proposer)
            .unwrap()]
    };
    let late = leader(0);
    let other = leader(1);
    assert_ne!(late, other);
    let signed_prefix = |mut sc: Scenario| {
        sc.net_rules.push(NetRule::DropRowsTo(other));
        let mut w = World::new(sc);
        for step in 1..=60 {
            w.run_until(step * 100);
            if w.replicas.iter().enumerate().all(|(m, r)| {
                m == other
                    || r.records.values().any(|file| {
                        file.record.prepare_signature.is_some()
                            && file.record.prepare.is_some_and(|vote| vote.view == 0)
                    })
            }) {
                w.adv
                    .rules
                    .extend((0..4).filter(|&m| m != other).map(NetRule::DropRowsTo));
                w.run_until(CRASH);
                assert!(w.failure.is_none(), "{:?}", w.failure);
                return w;
            }
        }
        panic!("the first three original Prepare writes must finish in view zero");
    };

    // Size each fresh share to its own first two bodies, without ever
    // changing the capacity of a running or restarted machine.
    let control = signed_prefix(scenario());
    for (m, r) in control.replicas.iter().enumerate() {
        let mut records: Vec<_> = r
            .bodies
            .values()
            .map(|body| (body.header().origin_view, record_len(body).unwrap()))
            .collect();
        records.sort_unstable();
        let mut profile = sc.profile(m);
        profile.body_capacity = Some(reserve + records[0].1 + records[1].1);
        sc.set_profile(m, profile);
    }
    let mut w = signed_prefix(sc);
    let saved = w.replicas[late].records.values().next().unwrap().clone();
    let first = saved.record.first_prepare.as_ref().unwrap().0;
    assert_eq!(first.view, 0);
    let preimage = vote_preimage(
        VoteKind::Prepare,
        &saved.record.instance,
        &saved.record.epoch,
        saved.record.height,
        first.view,
        &first.block_hash,
        &first.result,
    );
    let held: Vec<_> = w.replicas.iter().map(|r| r.bodies.clone()).collect();
    for (m, r) in w.replicas.iter().enumerate() {
        let record = &r.records.values().next().unwrap().record;
        let last = record.prepare.unwrap();
        assert!(record.resume_view() > last.view + 1);
        assert!(record.prepare_signature.is_some() && record.lock.is_none());
        assert_eq!(
            record.first_prepare.as_ref().unwrap().0 == first,
            m != other
        );
        assert_eq!(
            w.log.lock().unwrap().was_signed(&record.key, &preimage),
            m != other
        );
        assert_eq!(held[m].len(), 2);
        assert_eq!(held[m].contains_key(&first.block_hash), m != other);
        assert!(
            held.iter()
                .enumerate()
                .all(|(n, bodies)| bodies.contains_key(&last.block_hash) == (n == m))
        );
        let bytes = held[m]
            .values()
            .map(|body| record_len(body).unwrap())
            .sum::<u64>();
        assert_eq!(w.machines[m].profile.body_capacity, Some(reserve + bytes));
    }
    let store = w.machines[late].store_id;
    for m in 0..4 {
        w.crash(m);
    }
    w.run_until(CRASH + 300);
    for m in 0..4 {
        if m != late {
            w.restart(m);
        }
    }
    w.run_until(RETURN - 1);
    assert!(w.failure.is_none(), "{:?}", w.failure);
    assert_eq!(w.stats.crashes, 4);
    assert_eq!(w.stats.released_bodies, 0);
    assert!(w.oracle.refs[0].is_empty());
    for (m, r) in w.replicas.iter().enumerate() {
        assert_eq!(w.machines[m].up, m != late);
        assert_eq!(r.bodies, held[m]);
        if m != late {
            assert!(r.host.core().unwrap().status().high_qc_view.is_none());
        }
    }

    w.run_until(RETURN);
    w.restart(late);
    assert_eq!(w.machines[late].store_id, store);
    assert_eq!(
        w.replicas[late].records[&saved.record.key].bytes,
        saved.bytes
    );
    assert_eq!(w.replicas[late].bodies, held[late]);
    w.run().unwrap();
    let block = &w.oracle.refs[0][&1];
    assert!(block.at >= RETURN);
    assert_eq!((block.bh, block.result), (first.block_hash, first.result));
    assert_eq!(&block.header, held[late][&first.block_hash].header());
    assert!(block.view > saved.record.prepare.unwrap().view);
    assert!(w.replicas.iter().all(|r| r.applied.0 >= 3));
    assert_eq!(w.stats.capacity_refusals, 0);
}

/// F40 (§7.4), seed 0. No two first or latest votes match. Reopen every
/// store full, then give exactly a quorum one more fresh slot while stopped.
#[test]
fn f40_disjoint_full_stores_recover_with_fresh_capacity_on_one_quorum() {
    use iroha_sumeragi::{message::VoteKind, preimage::vote_preimage};

    use super::super::custody::{RESERVE_RECORDS, record_bound};
    use super::sim_host::REFUSED_BODIES;
    use crate::sumeragi::body_record::record_len;

    const HEAL: u64 = 176_000;
    const RESTORE: u64 = HEAL + 65_000;
    let (scenario, shares) = disjoint_prefix(HEAL);
    let mut sc = scenario();
    sc.duration = RESTORE + 120_000;
    let bound = record_bound(u64::from(sc.params.max_block_bytes));
    let reserve = (RESERVE_RECORDS + 1) * bound;
    for (m, share) in shares.into_iter().enumerate() {
        let mut profile = sc.profile(m);
        profile.body_capacity = Some(reserve + share);
        sc.set_profile(m, profile);
    }
    let mut w = World::new(sc);
    w.run_until(HEAL - 6_001);
    w.run_until(HEAL - 1);
    assert!(w.failure.is_none(), "{:?}", w.failure);
    assert!(w.oracle.refs[0].is_empty());
    let mut saved = Vec::new();
    for (m, r) in w.replicas.iter().enumerate() {
        assert_eq!(r.records.len(), 1);
        let record = r.records.values().next().unwrap().record.clone();
        assert!(record.prepare_signature.is_some() && record.lock.is_none());
        assert_eq!(r.bodies.len(), 2);
        let bytes = r
            .bodies
            .values()
            .map(|body| record_len(body).unwrap())
            .sum::<u64>();
        assert_eq!(bytes, shares[m]);
        let first = record.first_prepare.as_ref().unwrap().0;
        let last = record.prepare.unwrap();
        assert_ne!(first.block_hash, last.block_hash);
        for vote in [first, last] {
            for (n, peer) in w.replicas.iter().enumerate() {
                assert_eq!(peer.bodies.contains_key(&vote.block_hash), n == m);
            }
            let preimage = vote_preimage(
                VoteKind::Prepare,
                &record.instance,
                &record.epoch,
                record.height,
                vote.view,
                &vote.block_hash,
                &vote.result,
            );
            assert!(w.log.lock().unwrap().was_signed(&record.key, &preimage));
        }
        saved.push((record, r.bodies.clone()));
    }

    // Both restarts must preserve every key, store and exact durable record,
    // including any timeout evidence written during the full-store interval.
    let restart = |w: &mut World, grow: usize| {
        let mut files = Vec::new();
        for (m, (record, _)) in saved.iter().enumerate() {
            let machine = &w.machines[m];
            assert!(machine.up);
            assert_eq!(machine.profile.body_capacity, Some(reserve + shares[m]));
            files.push((
                machine.store_id,
                machine.keys.clone(),
                w.replicas[m].records[&record.key].bytes.clone(),
            ));
            w.crash(m);
        }
        w.run_until(w.now + 300);
        for (m, (store, keys, bytes)) in files.into_iter().enumerate() {
            assert!(!w.machines[m].up);
            if m < grow {
                w.machines[m].profile.body_capacity = Some(reserve + shares[m] + bound);
            }
            w.restart(m);
            assert!(w.failure.is_none(), "{:?}", w.failure);
            assert!(w.machines[m].up);
            assert_eq!(w.machines[m].store_id, store);
            assert_eq!(w.machines[m].keys, keys);
            assert_eq!(w.replicas[m].records[&saved[m].0.key].bytes, bytes);
            assert_eq!(w.replicas[m].bodies, saved[m].1);
        }
    };
    restart(&mut w, 0);
    REFUSED_BODIES.set(Some(Default::default()));
    w.run_until(RESTORE);
    let refused = REFUSED_BODIES.take().unwrap();
    assert!(w.failure.is_none(), "{:?}", w.failure);
    assert!(
        !refused.is_empty(),
        "must exercise driver admission after restart"
    );
    for (m, hash) in refused {
        assert!(
            !saved[m].1.contains_key(&hash),
            "retained body refused at {m}"
        );
    }
    // The host must reject an unfunded body before a device write.
    assert!(w.oracle.refs[0].is_empty());
    assert_eq!(w.stats.released_bodies, 0);
    assert_eq!(w.stats.capacity_refusals, 0);
    for (r, (before, held)) in w.replicas.iter().zip(&saved) {
        let current = &r.records[&before.key].record;
        assert!(current.resume_view() > before.resume_view());
        assert_eq!(current.proposal, before.proposal);
        assert_eq!(current.proposal_signature, before.proposal_signature);
        assert_eq!(current.first_prepare, before.first_prepare);
        assert_eq!(current.prepare, before.prepare);
        assert_eq!(current.prepare_signature, before.prepare_signature);
        assert!(current.lock.is_none());
        let status = r.host.core().unwrap().status();
        assert!(!status.abstaining && status.high_qc_view.is_none());
        assert_eq!(&r.bodies, held);
    }

    let q = w.instances[0].committee(1).q();
    assert_eq!(q, 3);
    restart(&mut w, q);
    // Check each original signer while the first height is still in the log.
    for step in 1..=120 {
        w.run_until(RESTORE + step * 1_000);
        assert!(w.failure.is_none(), "{:?}", w.failure);
        if !w.oracle.refs[0].is_empty() {
            break;
        }
    }
    let first = w.oracle.refs[0]
        .get(&1)
        .expect("fresh capacity on a quorum must restore progress");
    assert!(first.at >= RESTORE + 300);
    for (m, (record, held)) in saved.iter().enumerate() {
        assert!(!held.contains_key(&first.bh));
        assert!(first.header.origin_view > record.prepare.unwrap().view);
        if m < q {
            let preimage = vote_preimage(
                VoteKind::Prepare,
                &record.instance,
                &record.epoch,
                record.height,
                first.header.origin_view,
                &first.bh,
                &first.result,
            );
            assert!(w.log.lock().unwrap().was_signed(&record.key, &preimage));
        }
    }
    w.run().unwrap();
    assert_eq!(w.stats.crashes, 8);
    assert_eq!(w.stats.capacity_refusals, 0);
    for (m, r) in w.replicas.iter().enumerate() {
        assert!(r.applied.0 >= 3);
        let used = r
            .bodies
            .values()
            .map(|body| record_len(body).unwrap())
            .sum::<u64>();
        assert!(used <= w.machines[m].profile.body_capacity.unwrap());
    }
}

/// F40, seed 0. Each validator prepared two distinct bodies in isolation.
/// The same full stores must recover after restart without a common replay
/// quorum, a capacity increase or an application-generated empty block.
#[test]
fn f40_disjoint_full_stores_progress_without_new_capacity() {
    use super::super::custody::{RESERVE_RECORDS, record_bound};
    use super::sim_host::REFUSED_BODIES;
    use crate::sumeragi::body_record::record_len;

    const HEAL: u64 = 176_000;
    let (scenario, shares) = disjoint_prefix(HEAL);
    let mut sc = scenario();
    let reserve = (RESERVE_RECORDS + 1) * record_bound(u64::from(sc.params.max_block_bytes));
    sc.duration = HEAL + 360_000;
    for (m, share) in shares.into_iter().enumerate() {
        let mut profile = sc.profile(m);
        profile.body_capacity = Some(reserve + share);
        sc.set_profile(m, profile);
    }
    let mut w = World::new(sc);
    w.run_until(HEAL - 6_001);
    w.run_until(HEAL - 1);
    assert!(w.failure.is_none(), "{:?}", w.failure);
    assert!(w.oracle.refs[0].is_empty());
    let mut original = std::collections::BTreeSet::new();
    for (m, r) in w.replicas.iter().enumerate() {
        let record = &r.records.values().next().unwrap().record;
        assert!(record.lock.is_none());
        assert!(record.prepare_signature.is_some());
        for vote in [
            record.first_prepare.as_ref().unwrap().0,
            record.prepare.unwrap(),
        ] {
            assert!(original.insert(vote.block_hash));
            assert!(r.bodies.contains_key(&vote.block_hash));
        }
        assert_eq!(
            shares[m],
            r.bodies
                .values()
                .map(|b| record_len(b).unwrap())
                .sum::<u64>()
        );
    }
    for m in 0..4 {
        w.crash(m);
    }
    w.run_until(HEAL + 299);
    REFUSED_BODIES.set(Some(Default::default()));
    for m in 0..4 {
        w.restart(m);
    }
    for step in 1..360 {
        w.run_until(HEAL + step * 1_000);
        if !w.oracle.refs[0].is_empty() || w.failure.is_some() {
            break;
        }
    }
    let refused = REFUSED_BODIES.take().unwrap();
    assert!(w.failure.is_none(), "{:?}", w.failure);
    assert!(!refused.is_empty());
    let first = w.oracle.refs[0]
        .get(&1)
        .expect("fixed-capacity stores must make progress");
    assert!(!original.contains(&first.bh));
    assert!(w.stats.released_bodies > 0);
    w.run().unwrap();
    assert_eq!(w.stats.capacity_refusals, 0);
    for (m, r) in w.replicas.iter().enumerate() {
        assert_eq!(
            w.machines[m].profile.body_capacity,
            Some(reserve + shares[m])
        );
        assert!(r.applied.0 >= 3, "seat {m} did not resume");
    }
}
