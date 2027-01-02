//! Scenario tests (§13.3) over many seeds, the multi-node named deterministic test deferred by
//! the state-machine stage (`det_l12`), and an ignored performance report.
//!
//! Seeds: `SUMERAGI_SIM_SEEDS` per scenario (default 5 in debug, 20 in release),
//! `SUMERAGI_SIM_SEED_BASE`, or `SUMERAGI_SIM_SEED` for exactly one seed.

use super::{
    byz::{NetRule, Strategy},
    host::{FakeHost, Host, Start},
    run,
    scenario::{Perf, Profile, Scenario},
    scenarios::{self, Builder},
    sweep::{Failures, fold_seeds},
    world::{World, seed_iter},
};
use crate::types::Millis;

mod amx_final_payment;

fn default_seeds() -> u64 {
    if cfg!(debug_assertions) { 5 } else { 20 }
}

/// Run `builder` over the configured seeds; check each World before releasing it.
fn sweep(name: &str, builder: Builder, check: impl Fn(&World) + Sync) {
    sweep_observations(name, builder, check, |()| {});
}

/// Extract bounded observations after every original per-World assertion, then fold in seed
/// order. No host, Core, payload custody or World crosses its worker boundary.
fn sweep_observations<T: Send>(
    name: &str,
    builder: Builder,
    observe: impl Fn(&World) -> T + Sync,
    mut fold: impl FnMut(T),
) {
    let mut failures = Failures::default();
    let mut heights = 0;
    let mut view_changes = 0;
    let mut crashes = 0;
    let mut evidence = 0;
    let mut lost = 0;
    let mut ingress_drops = 0;
    let mut peaks = std::collections::BTreeMap::<u32, usize>::new();
    fold_seeds(
        seed_iter(default_seeds()),
        |seed| {
            run(builder(seed)).map(|world| {
                let observation = observe(&world);
                let heights = world
                    .oracle
                    .refs
                    .iter()
                    .map(|r| r.len() as u64)
                    .sum::<u64>();
                let view_changes = world
                    .oracle
                    .refs
                    .iter()
                    .map(|r| r.values().filter(|b| b.view > 0).count() as u64)
                    .sum::<u64>();
                let ingress_drops = world
                    .replicas
                    .iter()
                    .map(|r| r.host.ingress_drops())
                    .sum::<u64>();
                let mut peaks = std::collections::BTreeMap::<u32, usize>::new();
                for r in world.honest() {
                    *peaks
                        .entry(world.oracle.reps[r].max_start_level)
                        .or_default() += 1;
                }
                let counters = (
                    heights,
                    view_changes,
                    world.stats.crashes,
                    world.stats.evidence,
                    world.stats.lost,
                    ingress_drops,
                );
                drop(world);
                (observation, counters, peaks)
            })
        },
        |seed, result| {
            if let Some((observation, counters, seed_peaks)) = failures.observe(seed, result) {
                heights += counters.0;
                view_changes += counters.1;
                crashes += counters.2;
                evidence += counters.3;
                lost += counters.4;
                ingress_drops += counters.5;
                for (level, count) in seed_peaks {
                    *peaks.entry(level).or_default() += count;
                }
                fold(observation);
            }
        },
    );
    eprintln!(
        "{name}: {} seeds passed, {} failed; heights {heights}, commits after a view \
         change {view_changes}, crashes {crashes}, evidence {evidence}, lost {lost}, \
         ingress drops {ingress_drops}, peak start levels {peaks:?}",
        failures.passed,
        failures.failed(),
    );
    failures.finish(name);
}

/// Retain only aggregate statistics between seeds, so nightly memory is independent of the
/// seed count. Each scenario-specific assertion sees the complete World before it is dropped.
fn sweep_seeds(
    name: &str,
    builder: Builder,
    seeds: impl IntoIterator<Item = u64>,
    mut check: impl FnMut(&World),
) {
    let mut passed = 0;
    let mut failed = Vec::new();
    let mut first_failure = None;
    let mut heights = 0;
    let mut view_changes = 0;
    let mut crashes = 0;
    let mut evidence = 0;
    let mut lost = 0;
    let mut ingress_drops = 0;
    // Peak start level (§9.2) → honest replicas.
    let mut peaks = std::collections::BTreeMap::<u32, usize>::new();
    for seed in seeds {
        match run(builder(seed)) {
            Ok(world) => {
                check(&world);
                passed += 1;
                heights += world
                    .oracle
                    .refs
                    .iter()
                    .map(|r| r.len() as u64)
                    .sum::<u64>();
                view_changes += world
                    .oracle
                    .refs
                    .iter()
                    .map(|r| r.values().filter(|b| b.view > 0).count() as u64)
                    .sum::<u64>();
                crashes += world.stats.crashes;
                evidence += world.stats.evidence;
                lost += world.stats.lost;
                ingress_drops += world
                    .replicas
                    .iter()
                    .map(|r| r.host.ingress_drops())
                    .sum::<u64>();
                for r in world.honest() {
                    *peaks
                        .entry(world.oracle.reps[r].max_start_level)
                        .or_default() += 1;
                }
            }
            Err(report) => {
                failed.push(seed);
                first_failure.get_or_insert(report);
            }
        }
    }
    eprintln!(
        "{name}: {passed} seeds passed, {} failed; heights {heights}, commits after a view \
         change {view_changes}, crashes {crashes}, evidence {evidence}, lost {lost}, \
         ingress drops {ingress_drops}, peak start levels {peaks:?}",
        failed.len(),
    );
    if let Some(report) = first_failure {
        panic!(
            "{name}: failing seeds {failed:?}; first (seed {}):\n{report}",
            failed[0]
        );
    }
}

#[test]
fn sweep_releases_each_world_before_running_the_next_seed() {
    let mut previous = std::sync::Weak::new();
    let mut observed = Vec::new();
    sweep_seeds(
        "bounded sweep",
        |seed| {
            let mut scenario = scenarios::smoke(seed, 4);
            scenario.duration = 1_000;
            scenario.checks.progress = 0;
            scenario
        },
        0..3,
        |world| {
            assert!(
                previous.upgrade().is_none(),
                "the previous World was retained"
            );
            previous = std::sync::Arc::downgrade(&world.log);
            observed.push(world.seed);
        },
    );
    assert_eq!(observed, vec![0, 1, 2]);
    assert!(previous.upgrade().is_none(), "the final World was retained");
}

#[test]
fn smoke_all_honest() {
    for n in [1, 4, 7] {
        let world = run(scenarios::smoke(0, n)).unwrap_or_else(|e| panic!("{e}"));
        let heights: Vec<u64> = world.honest().iter().map(|r| world.committed(*r)).collect();
        assert!(heights.iter().all(|h| *h >= 30), "{heights:?}");
    }
}

#[test]
fn sim_is_deterministic() {
    let a = run(scenarios::f09(3)).unwrap_or_else(|e| panic!("{e}"));
    let b = run(scenarios::f09(3)).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(a.stats.events, b.stats.events);
    assert_eq!(a.stats.bytes, b.stats.bytes);
    let tips = |w: &World| -> Vec<_> { w.oracle.refs[0].values().map(|b| b.bh).collect() };
    assert_eq!(tips(&a), tips(&b));
}

/// The intervals between first commits of heights 14 to 25, after three complete rotations.
fn settled_intervals(world: &World) -> Vec<Millis> {
    let chain = &world.oracle.refs[0];
    let leaders: std::collections::BTreeSet<_> = (14_u64..=25)
        .map(|height| chain[&height].header.proposer)
        .collect();
    assert_eq!(leaders.len(), 4);
    (14_u64..=25)
        .map(|height| chain[&height].at - chain[&(height - 1)].at)
        .collect()
}

/// Signed block times in commit order, with their heights.
fn signed_times(world: &World) -> Vec<(u64, u64)> {
    let guard = world.clock_guard.as_ref().unwrap();
    guard
        .certified
        .iter()
        .map(|time| (time.height, time.t))
        .collect()
}

/// Without a clock floor the rotating leaders charge their build time once (ML45). Members
/// commit up to a few network delays apart, so the interval is near the cadence, not exact.
#[test]
fn det_l45_rotating_leaders_charge_build_time_once() {
    let world =
        run(scenarios::steady_cadence("L45", 45, (120, 120))).unwrap_or_else(|e| panic!("{e}"));
    assert!(
        settled_intervals(&world)
            .iter()
            .all(|gap| (980..=1_020).contains(gap)),
        "rotating leaders must charge their build time once"
    );
}

/// F41 (§9.1): builds that differ by less than the guard of 1/32 of the cadence always wait
/// finished at their clock floor. Signed times step by exactly the cadence and so do first
/// commits. Every parent is applied long before its child's floor, so even a leader without
/// observations signs exactly the floor.
#[test]
fn f41_early_builds_keep_the_exact_cadence() {
    sweep("F41", scenarios::f41, |world| {
        assert_eq!(settled_intervals(world), vec![1_000; 12]);
        let times = signed_times(world);
        assert!(times.len() > 25);
        for pair in times.windows(2) {
            assert_eq!(pair[1], (pair[0].0 + 1, pair[0].1 + 1_000));
        }
    });
}

/// Builds that vary far more than the guard may leave late, but the selection still precedes
/// the floor, so they never move a signed time.
#[test]
fn early_builds_sign_every_floor_under_heavy_build_noise() {
    for seed in seed_iter(default_seeds()) {
        let mut scenario = scenarios::steady_cadence("heavy build noise", seed, (40, 400));
        scenario.clock_guard = scenarios::f41(seed).clock_guard;
        let world = run(scenario).unwrap_or_else(|e| panic!("{e}"));
        let times = signed_times(&world);
        assert!(times.len() > 14, "too few committed heights");
        for pair in times.windows(2).skip(12) {
            assert_eq!(pair[1], (pair[0].0 + 1, pair[0].1 + 1_000), "seed {seed}");
        }
    }
}

macro_rules! scenario_test {
    ($test:ident, $name:literal, $builder:path) => {
        #[test]
        fn $test() {
            sweep($name, $builder, |_| {});
        }
    };
}

scenario_test!(f01_crashed_leaders, "F1", scenarios::f01);

#[test]
fn f01_crash_rotation_includes_large_committee_and_demoted_slot() {
    let rotation: Vec<_> = (0..8).map(scenarios::f01).collect();
    for n in [4, 5, 7, 22] {
        assert!(
            rotation.iter().any(|sc| sc.n == n && sc.byz.is_empty()),
            "F1 omitted the n={n} permanent crash scenario"
        );
    }
    assert!(rotation.iter().any(|sc| sc.n == 7 && !sc.byz.is_empty()));
}

#[test]
fn f01_demoted_successor_withholds_its_own_votes() {
    use super::{scenario::Fault, world::preview};

    // ML18 combines one permanent crash and one Byzantine neighbor, within f = 2.
    for (seed, withholding) in [
        (3, None),
        (11, Some(Strategy::WithholdVotes)),
        (27, Some(Strategy::WithholdCommits)),
    ] {
        let sc = scenarios::f01(seed);
        assert_eq!(sc.n, 7);
        let [(0, Fault::Crash(crashed))] = sc.script.as_slice() else {
            panic!("F1 seed {seed} must crash exactly one member at startup");
        };
        let (topology, machines) = preview(&sc, 1);
        let order: Vec<_> = topology
            .permutation()
            .iter()
            .map(|&id| machines[usize::try_from(id).unwrap()])
            .collect();
        let slot = order.iter().position(|id| id == crashed).unwrap();
        let successor = order[(slot + 1) % sc.n];
        let mut strategies = vec![Strategy::SilentLeader];
        strategies.extend(withholding);
        assert_eq!(sc.byz, [(successor, strategies)], "F1 + F6 seed {seed}");
        run(sc).unwrap_or_else(|report| panic!("F1 seed {seed}: {report}"));
    }
}

#[test]
fn f01_seed7_finishes_eight_post_crash_heights_within_original_deadline() {
    let mut world = World::new(scenarios::f01(7));
    let minimum = world.duration;
    world.run_until(minimum);
    assert!(world.failure.is_none());
    let (base, expect) = world.progress_obligation(1).expect("surviving replica");
    assert_eq!(expect, 8);
    assert_eq!(world.committed(1) - base, 7);
    let deadline = world.oracle.reps[1].deadline;
    assert!(deadline > minimum);
    world.run().unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(world.duration, minimum);
    assert!(world.now > minimum);
    assert!(world.committed(1) >= base + expect);
    assert!(world.oracle.reps[1].last_commit <= deadline);
}

scenario_test!(f02_silent_proxy_tail, "F2", scenarios::f02);
scenario_test!(f03_withholding_proxy_tail, "F3", scenarios::f03);
scenario_test!(f04_silent_or_slow_set_a, "F4", scenarios::f04);

#[test]
fn f04_progress_keeps_eight_heights_for_slow_rotations() {
    for seed in [1_139, 8_479] {
        let mut world = World::new(scenarios::f04(seed));
        let minimum = world.duration;
        world.run_until(minimum);
        assert!(world.failure.is_none());
        assert_eq!(world.now, minimum);
        assert!(world.honest().iter().any(|r| world.committed(*r) < 8));
        for r in world.honest() {
            if world.committed(r) < 8 {
                assert!(world.oracle.reps[r].deadline > minimum);
            }
        }
        world.run().unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(
            world.duration, minimum,
            "minimum observation remains unchanged"
        );
        assert!(world.now > minimum);
        for r in world.honest() {
            assert!(world.committed(r) >= 8, "seed {seed}, replica {r}");
        }
        eprintln!(
            "F04 seed {seed}: all eight heights observed at t={}",
            world.now
        );
    }
}

scenario_test!(f05_equivocating_leader, "F5", scenarios::f05);
scenario_test!(f06_vote_withholders, "F6", scenarios::f06);

#[test]
fn f06_large_committee_exercises_one_and_all_faulty_withholders() {
    for (start, strategy) in [
        (0, Strategy::WithholdVotes),
        (8, Strategy::WithholdCommits),
        (16, Strategy::WithholdVotes),
    ] {
        let mut counts = Vec::new();
        for seed in start..start + 8 {
            let sc = scenarios::f06(seed);
            assert!(!sc.byz.is_empty());
            for (_, strategies) in &sc.byz {
                assert_eq!(strategies.as_slice(), &[strategy], "F6 seed {seed}");
            }
            if sc.n == 22 {
                counts.push(sc.byz.len());
            }
        }
        assert_eq!(counts, [1, 7]);
    }
}

scenario_test!(f07_adversarial_tc_composition, "F7", scenarios::f07);

/// This seed needs the full F7 observation window to make progress after healing.
#[test]
fn f07_seed6_full_length_progresses_after_heal() {
    run(scenarios::f07(6)).unwrap_or_else(|report| panic!("{report}"));
}
scenario_test!(f08_split_brain, "F8", scenarios::f08);
scenario_test!(f09_loss_dup_reorder, "F9", scenarios::f09);

/// Two lost control proposals still recover from their authentic availability manifests.
#[test]
fn f09_seed2124_manifest_recovery_preserves_p99_bound() {
    run(scenarios::f09(2_124)).unwrap_or_else(|report| panic!("{report}"));
}
scenario_test!(f10_delay_spikes, "F10", scenarios::f10);
scenario_test!(f11_partitions, "F11", scenarios::f11);
scenario_test!(f12_clock_skew_drift, "F12", scenarios::f12);
scenario_test!(f13_crash_restart_churn, "F13", scenarios::f13);
scenario_test!(f14_whole_cluster_restart, "F14", scenarios::f14);
#[test]
fn f15_slow_executors() {
    // `(variant, peak start level, final start level)` → honest replicas.
    let mut levels = std::collections::BTreeMap::<(u64, u32, u32), usize>::new();
    sweep_observations(
        "F15",
        scenarios::f15,
        |world| {
            let mut levels = std::collections::BTreeMap::<(u64, u32, u32), usize>::new();
            // §9.2 adaptation: where every executor is slower than `T(0)/2` (variants 1, 4 and 5),
            // the start level rose at every honest replica; in variant 4 executions become fast at
            // 20 s, so it decayed back to 0 by the end. In variant 5 only non-empty blocks are
            // slow (`E ≥ T(1)`), so without the adaptation only `EMPTY` blocks would commit.
            let variant = world.seed % 6;
            if variant == 5 {
                let payload = world.oracle.refs[0]
                    .values()
                    .filter(|b| b.header.payload_len > 0)
                    .count();
                assert!(
                    payload >= 5,
                    "seed {}: only {payload} non-empty blocks of {} committed",
                    world.seed,
                    world.oracle.refs[0].len()
                );
            }
            if variant != 1 && variant != 4 && variant != 5 {
                return levels;
            }
            for r in world.honest() {
                let Some(core) = world.replicas[r].host.core() else {
                    continue;
                };
                let max = world.oracle.reps[r].max_start_level;
                let last = core.status().start_level;
                assert!(
                    max >= 2,
                    "seed {}: replica {r} start level peaked at {max}",
                    world.seed
                );
                if variant == 4 {
                    assert_eq!(last, 0, "seed {}: replica {r} did not decay", world.seed);
                }
                *levels.entry((variant, max, last)).or_default() += 1;
            }
            levels
        },
        |seed_levels| {
            for (key, count) in seed_levels {
                *levels.entry(key).or_default() += count;
            }
        },
    );
    eprintln!("F15 start levels (variant, peak, final) → replicas: {levels:?}");
}
scenario_test!(f16_validator_set_change, "F16", scenarios::f16);
#[test]
fn f17_far_behind_joiner() {
    sweep("F17", scenarios::f17, |world| {
        // The joiner (machine 4, empty store at start) caught up past the pre-built chain.
        let joiner = world.replica_of(4, 0).unwrap_or(0);
        let prebuilt = world.oracle.refs[0].values().filter(|b| b.at == 0).count() as u64;
        assert!(
            world.committed(joiner) > prebuilt,
            "seed {}: joiner at {} of {prebuilt}",
            world.seed,
            world.committed(joiner)
        );
    });
}
scenario_test!(f18_floods, "F18", scenarios::f18);
scenario_test!(f19_poison_payload, "F19", scenarios::f19);
scenario_test!(f20_cross_instance_replay, "F20", scenarios::f20);
scenario_test!(f21_divergent_executor, "F21", scenarios::f21);
/// An idle chain keeps its genesis tip while timers continue within the live-state bound.
fn assert_idle_chain(world: &World) {
    assert!(
        world
            .oracle
            .refs
            .iter()
            .all(std::collections::BTreeMap::is_empty)
    );
    for replica in world.honest() {
        assert_eq!(
            world.committed(replica),
            0,
            "idle replica {replica} committed"
        );
        let core = world.replicas[replica]
            .host
            .core()
            .expect("the idle replica remains running");
        let status = core.status();
        assert_eq!(status.height, 1);
        assert_eq!(status.committed_height, 0);
        assert_eq!(status.applied_height, 0);
        assert!(status.halted.is_none());
        assert!(status.footprint.within(&core.footprint_bound()));
        assert!(world.replicas[replica].bodies.is_empty());
    }
}

#[test]
fn f22_idle_chain() {
    sweep("F22", scenarios::f22, assert_idle_chain);
}
scenario_test!(f23_non_3f1_committees, "F23", scenarios::f23);

#[test]
fn f24_two_deleted_records_reanchor_with_only_five_responders() {
    use super::scenario::Fault;

    // MS31c/d: neither restarting key can answer the other's probe. The
    // remaining five keys are exactly the quorum, even across a delay spike.
    let scenario = scenarios::f24(1);
    assert_eq!(scenario.n, 7);
    let deletions: Vec<_> = scenario
        .script
        .iter()
        .filter_map(|(at, fault)| match fault {
            Fault::DeleteRecord(id, 0) => Some((*at, *id)),
            _ => None,
        })
        .collect();
    assert_eq!(deletions.len(), 2);
    assert_eq!(deletions[0].0, deletions[1].0);
    assert_ne!(deletions[0].1, deletions[1].1);
    for (deleted, id) in deletions {
        let restart = scenario
            .script
            .iter()
            .find_map(|(at, fault)| matches!(fault, Fault::Restart(m) if *m == id).then_some(*at))
            .unwrap();
        assert!(deleted < restart);
        assert!(
            scenario.net.spikes.iter().any(|spike| {
                spike.from < deleted && restart < spike.until && spike.factor == 10
            })
        );
    }
    let world = run(scenario).unwrap_or_else(|report| panic!("{report}"));
    assert_eq!(world.stats.crashes, 2);
    for replica in world.honest() {
        let core = world.replicas[replica].host.core().unwrap();
        assert!(core.status().halted.is_none() && !core.abstaining());
    }
}

// Progress alone cannot distinguish a legitimately recovered signer from one
// that wrote a fresh initial record after its installation log rolled back.
fn assert_f24_restored_keys(world: &World) {
    use super::records::LogEntry;

    for (id, machine) in world.machines.iter().enumerate() {
        let Some(snapshot) = &machine.snapshot else {
            continue;
        };
        if machine.crashes == 0 {
            continue;
        }
        assert!(machine.up && !machine.keys.is_empty());
        let restored = machine
            .keystore
            .log
            .strip_prefix(snapshot.log.as_slice())
            .expect("F24 must retain the exact backed-up installation prefix");
        for key in &machine.keys {
            assert!(snapshot.generated(key));
            let imported = restored.iter()
                .take_while(|entry| matches!(entry, LogEntry::Key { .. }))
                .any(|entry| matches!(entry, LogEntry::Key { key: installed, generated: false, .. } if installed == key));
            assert!(
                imported && !machine.keystore.generated(key),
                "seed {}: machine {id} must mark every restored key imported before starting an instance",
                world.seed
            );
        }
    }
}

#[test]
fn f24_restored_keys_lose_local_provenance_before_instance_installation() {
    use super::scenario::Fault;

    // The default debug sweep can end before the first key-store rollback.
    for (seed, empty_store) in [(5, false), (13, true)] {
        let scenario = scenarios::f24(seed);
        assert!(scenario.keystore_snapshot);
        assert!(scenario.script.iter().any(|(_, fault)| match fault {
            Fault::DeleteRecord(_, 1) => !empty_store,
            Fault::ReplaceRecordStore(_) => empty_store,
            _ => false,
        }));
        let world = run(scenario).unwrap_or_else(|report| panic!("{report}"));
        assert_eq!(world.machines.iter().filter(|m| m.crashes > 0).count(), 1);
        assert_f24_restored_keys(&world);
    }
}

fn assert_f24_restart_halt(
    slot: u64,
    expected: crate::api::HaltReason,
    victim: impl Fn(&super::scenario::Fault) -> Option<usize>,
    missing: &str,
) {
    // Omit only the record fault. Keep the same crash, Kura state, restart
    // and progress target. Progress alone must never satisfy this scenario.
    let mut missed = scenarios::f24(slot);
    let before = missed.script.len();
    missed.script.retain(|(_, fault)| victim(fault).is_none());
    assert_eq!(missed.script.len() + 1, before);
    let Err(report) = run(missed) else {
        panic!("{missing}")
    };
    assert!(
        report.contains(&format!("O-HALT: expected {expected:?}")),
        "{report}"
    );

    // Check the original Core on each committee in the four-cycle rotation.
    for seed in [slot, slot + 8, slot + 16, slot + 24] {
        let scenario = scenarios::f24(seed);
        let machine = scenario
            .script
            .iter()
            .find_map(|(_, fault)| victim(fault))
            .expect("the rotation must inject the record fault");
        let world = run(scenario).unwrap_or_else(|report| panic!("{report}"));
        let r = world.replica_of(machine, 0).expect("original replica");
        assert_eq!(
            world.replicas[r].host.core().unwrap().status().halted,
            Some(expected),
            "F24 seed {seed} machine {machine}"
        );
    }
}

#[test]
fn det_s31f_f24_requires_the_corrupted_record_to_halt_on_restart() {
    assert_f24_restart_halt(
        0,
        crate::api::HaltReason::SafetyRecordCorrupt,
        |fault| match fault {
            super::scenario::Fault::CorruptRecord(machine, 0) => Some(*machine),
            _ => None,
        },
        "F24 must detect a missing corruption even when the other members progress",
    );
}

#[test]
fn det_s31g_f24_requires_unanchored_restart_after_record_deletion() {
    use super::scenario::Fault;

    // Keep the original restart, but leave the installed record intact. The
    // quorum progresses and the victim ends anchored without ever probing.
    let mut scenario = scenarios::f24(25);
    let before = scenario.script.len();
    scenario
        .script
        .retain(|(_, fault)| !matches!(fault, Fault::DeleteRecord(_, 0)));
    assert_eq!(scenario.script.len() + 1, before);
    let Err(report) = run(scenario) else {
        panic!("F24 must detect an intact record at the deletion restart");
    };
    assert!(
        report.contains("expected an unanchored restart"),
        "{report}"
    );
}

#[test]
fn det_s31h_f24_requires_the_deleted_replica_to_recover() {
    use super::scenario::Fault;

    // Three of the four validators still commit if the victim stays down.
    let mut scenario = scenarios::f24(25);
    let before = scenario.script.len();
    scenario
        .script
        .retain(|(_, fault)| !matches!(fault, Fault::Restart(_)));
    assert_eq!(scenario.script.len() + 1, before);
    let Err(report) = run(scenario) else {
        panic!("F24 must detect the missing restart of the deleted replica");
    };
    assert!(
        report.contains("expected a live anchored replica"),
        "{report}"
    );

    // Exercise each loss path even when the sweep is restricted to one seed.
    // Replacing the record store or reinstalling the key loses both instances.
    for (seed, losses) in [(1, 2), (3, 1), (4, 2), (5, 1), (6, 1), (13, 2), (25, 1)] {
        let scenario = scenarios::f24(seed);
        let mut lost = std::collections::BTreeSet::new();
        for (_, fault) in &scenario.script {
            match *fault {
                Fault::DeleteRecord(m, i) => {
                    lost.insert((m, i));
                }
                Fault::ReinstallKey(m) | Fault::ReplaceRecordStore(m) => {
                    lost.extend((0..scenario.instances).map(|i| (m, i)));
                }
                _ => {}
            }
        }
        assert_eq!(lost.len(), losses, "F24 seed {seed}");
        let targets = &scenario.checks.required_reanchor;
        assert_eq!(targets.len(), losses, "F24 seed {seed}");
        assert_eq!(lost, targets.iter().copied().collect(), "F24 seed {seed}");
        let world = run(scenario).unwrap_or_else(|report| panic!("{report}"));
        for (machine, instance) in lost {
            let r = world.replica_of(machine, instance).unwrap();
            let status = world.replicas[r].host.core().unwrap().status();
            assert!(
                !status.unanchored && status.halted.is_none(),
                "F24 seed {seed}"
            );
        }
    }
}

#[test]
fn det_s32d_f24_requires_the_forged_parent_to_halt_on_restart() {
    assert_f24_restart_halt(
        2,
        crate::api::HaltReason::SafetyRecordInconsistent,
        |fault| match fault {
            super::scenario::Fault::ForgeRecordParent(machine, 0) => Some(*machine),
            _ => None,
        },
        "F24 must detect a missing parent forgery even when restart recovers the chain",
    );
}

#[test]
fn det_s32e_f24_restarts_from_the_forged_parent_at_r5() {
    use super::scenario::Fault;

    for seed in (2..66).step_by(8) {
        let scenario = scenarios::f24(seed);
        let (at, machine) = scenario
            .script
            .iter()
            .find_map(|(time, fault)| match fault {
                Fault::ForgeRecordParent(machine, 0) => Some((*time, *machine)),
                _ => None,
            })
            .expect("F24 forged-parent slot");
        let mut world = World::new(scenario);
        world.run_until(at);
        let r = world.replica_of(machine, 0).expect("forged replica");
        let replica = &world.replicas[r];
        assert!(!world.machines[machine].up);
        let durable = replica
            .records
            .values()
            .next()
            .expect("durable safety record");
        let tip = replica.store.last().map_or(0, |(_, qc)| qc.height);
        assert_eq!(
            durable.record.height,
            tip + 2,
            "F24 must place the forged parent at R5 for seed {seed}"
        );
        let parent = durable
            .record
            .parent_commit_qc
            .as_ref()
            .expect("record parent");
        assert_eq!(parent.height, tip + 1);
        assert_eq!(parent.block_hash, crate::types::Hash32([0x66; 32]));
        assert_eq!(durable.bytes, durable.record.encode(&world.hasher).unwrap());
    }
}

#[test]
fn det_s32f_f24_distinguishes_proposal_corruption_from_parent_recommit() {
    use super::scenario::Fault;
    use crate::safety::{RecordError, SafetyRecord};

    // This victim led a round and persisted a proposal signature before the crash.
    let scenario = scenarios::f24(10);
    let (at, machine) = scenario
        .script
        .iter()
        .find_map(|(time, fault)| match fault {
            Fault::ForgeRecordParent(machine, 0) => Some((*time, *machine)),
            _ => None,
        })
        .expect("F24 forged-parent slot");
    let mut world = World::new(scenario);
    world.run_until(at - 1);
    let r = world.replica_of(machine, 0).unwrap();
    let original = world.replicas[r]
        .records
        .values()
        .next()
        .unwrap()
        .record
        .clone();
    let signature = original
        .proposal_signature
        .clone()
        .expect("seed 10 retained a signed proposal");
    assert!(original.proposal_signature_verifies(&world.hasher));

    world.run_until(at);
    let durable = world.replicas[r].records.values().next().unwrap();
    let mut expected = original;
    expected.proposal_signature = None;
    expected.parent_commit_qc.as_mut().unwrap().block_hash = crate::types::Hash32([0x66; 32]);
    assert_eq!(
        SafetyRecord::decode(&world.hasher, &durable.bytes).as_ref(),
        Ok(&expected),
        "F24 must reach R5 even if the victim signed a proposal"
    );
    assert_eq!(durable.record, expected);
    // Retaining the successful proposal evidence makes this an R1 fault instead.
    expected.proposal_signature = Some(signature);
    let bytes = expected.encode(&world.hasher).unwrap();
    assert_eq!(
        SafetyRecord::decode(&world.hasher, &bytes),
        Err(RecordError::Inconsistent)
    );
}

#[test]
fn det_s32g_f24_rejects_a_halt_only_on_a_later_restart() {
    use super::scenario::Fault;

    // Restart once with the genuine parent. Crash again and inject the forgery
    // before any intervening network event or disk completion. The final halt
    // is correct, but accepting the first restart must fail the scenario.
    let mut scenario = scenarios::f24(2);
    let (at, machine) = scenario
        .script
        .iter()
        .find_map(|(time, fault)| match fault {
            Fault::Restart(machine) => Some((*time, *machine)),
            _ => None,
        })
        .unwrap();
    scenario
        .script
        .retain(|(_, fault)| !matches!(fault, Fault::ForgeRecordParent(_, _)));
    scenario.script.extend([
        (at, Fault::Crash(machine)),
        (at, Fault::ForgeRecordParent(machine, 0)),
        (at, Fault::Restart(machine)),
    ]);
    let Err(report) = run(scenario) else {
        panic!("F24 must reject a halt delayed until a second restart");
    };
    assert!(
        report.contains(&format!("t={at} O-HALT: expected SafetyRecordInconsistent")),
        "{report}"
    );
}

#[test]
fn det_s32h_f24_forges_an_existing_durable_parent() {
    use super::scenario::Fault;
    use crate::api::HaltReason;

    // At the original crash time machine 7 has applied height 7 without
    // persisting a non-genesis parent. A Kura tip alone cannot exercise R5.
    let scenario = scenarios::f24(266);
    let (at, victim) = scenario
        .script
        .iter()
        .find_map(|(at, fault)| match fault {
            Fault::Crash(m) => Some((*at, *m)),
            _ => None,
        })
        .expect("F24 crash");
    assert_eq!(at, 7_706);
    let mut world = World::new(scenario);
    world.run_until(at);
    let drawn = &world.replicas[world.replica_of(7, 0).unwrap()];
    assert_eq!(drawn.store.last().unwrap().1.height, 7);
    assert!(
        drawn
            .records
            .values()
            .next()
            .unwrap()
            .record
            .parent_commit_qc
            .is_none()
    );
    assert!(victim != 7, "F24 must select a durable parent at seed 266");
    assert_eq!(world.stats.crashes, 1);
    assert!(!world.machines[victim].up);
    let r = world.replica_of(victim, 0).unwrap();
    let record = &world.replicas[r].records.values().next().unwrap().record;
    let parent = record.parent_commit_qc.as_ref().unwrap().height;
    assert_eq!(record.height, parent + 1);
    world.run_until(at + 300);
    let replica = &world.replicas[r];
    assert_eq!(
        replica.store.last().map_or(0, |(_, qc)| qc.height) + 1,
        parent
    );
    let forged = replica
        .records
        .values()
        .next()
        .unwrap()
        .record
        .parent_commit_qc
        .as_ref()
        .unwrap();
    assert_eq!(forged.height, parent);
    assert_eq!(forged.block_hash, crate::types::Hash32([0x66; 32]));
    world.run_until(at + 800);
    assert_eq!(
        world.replicas[r].host.core().unwrap().status().halted,
        Some(HaltReason::SafetyRecordInconsistent)
    );
    world.run().unwrap_or_else(|report| panic!("{report}"));
}

#[test]
fn f24_record_corruption_and_loss() {
    sweep("F24", scenarios::f24, |world| {
        assert_f24_restored_keys(world);
        // An image rollback (SR46) leaves the victim among the faults: if it halts, it halts
        // because its record does not cover a verified own signature.
        for r in 0..world.replicas.len() {
            if let Some(reason) = world.replicas[r]
                .host
                .core()
                .and_then(|core| core.status().halted)
                && world.machines[world.replicas[r].machine].byz
                && world.seed % 8 == 7
            {
                assert_eq!(
                    reason,
                    crate::api::HaltReason::SafetyRecordInconsistent,
                    "seed {}: replica {r}",
                    world.seed
                );
            }
        }
        // R2 works under every variant (forged, replayed and relayed echoes, rolled-back key
        // stores, reinstalled keys): every honest node that lost a record anchors again.
        for r in world.honest() {
            let Some(core) = world.replicas[r].host.core() else {
                continue;
            };
            let status = core.status();
            assert!(
                status.halted.is_some() || !status.unanchored,
                "seed {}: replica {r} is still unanchored at the end",
                world.seed
            );
        }
    });
}
scenario_test!(f25_relay_tampering, "F25", scenarios::f25);
scenario_test!(f26_byzantine_responders, "F26", scenarios::f26);
scenario_test!(f27_storage_faults, "F27", scenarios::f27);
scenario_test!(f28_key_rotation, "F28", scenarios::f28);

/// The original lost-predecessor failure stays covered by every ordinary short run.
#[test]
fn f28_seed177_restored_empty_body_want_catches_up() {
    if let Err(report) = run(scenarios::f28(177)) {
        panic!("{report}");
    }
}

scenario_test!(f29_cpu_flood, "F29", scenarios::f29);
scenario_test!(f32_cluster_restart_lock_or_cqc, "F32", scenarios::f32);
scenario_test!(f33_hidden_pqc, "F33", scenarios::f33);
scenario_test!(f34_late_entrants, "F34", scenarios::f34);

/// The retained 10,000-seed failure completes every original height target on time.
#[test]
fn f34_seed6117_completes_original_live_obligations() {
    let mut world = World::new(scenarios::f34(6_117));
    let minimum = world.duration;
    world.run_until(minimum);
    assert!(world.failure.is_none());
    assert!(world.honest().iter().any(|r| world.committed(*r) < 8));
    world.run().unwrap_or_else(|report| panic!("{report}"));
    assert_eq!(
        world.duration, minimum,
        "retain the minimum observation window"
    );
    assert!(world.now > minimum);
    for replica in world.honest() {
        if world.machines[world.replicas[replica].machine].up {
            assert!(world.committed(replica) >= 8);
        }
    }
}

scenario_test!(f35_local_queue_asymmetry, "F35", scenarios::f35);

/// The original sparse-work failures at n = 22 stay covered even in the default short sweep.
#[test]
fn f35_sparse_local_work_regression_seeds() {
    sweep_seeds("F35 regressions", scenarios::f35, [6, 31, 78, 87], |_| {});
}

/// The F35 leader-turn bound (Appendix E, E62) is not vacuous: holders whose builders never
/// return work (each prices payloads at its own 1.5 s base cost, above `exec_budget`, §9.1)
/// let the first holder turn `v*` fail, and the oracle names that view and its leader.
#[test]
fn leader_turns_flags_holders_without_work() {
    let mut sc = scenarios::f35(0);
    let Perf::LeaderTurns(holders) = sc.checks.perf else {
        panic!("F35 checks the leader-turn bound");
    };
    for m in (0..sc.n).filter(|m| holders & (1 << m) != 0) {
        sc.set_profile(
            m,
            Profile {
                exec_base: 1_500,
                ..Profile::default()
            },
        );
    }
    let Err(report) = run(sc) else {
        panic!("holders without work must fail their turn");
    };
    assert!(
        report.contains("O-PERF LeaderTurns") && report.contains("led by running holder"),
        "{report}"
    );
}

#[test]
fn f36_late_leaders() {
    // `(n, peak start level)` → honest replicas.
    let mut levels = std::collections::BTreeMap::<(usize, u32), usize>::new();
    sweep_observations(
        "F36",
        scenarios::f36,
        |world| {
            let mut levels = std::collections::BTreeMap::<(usize, u32), usize>::new();
            // §9.2: a late but valid proposal or body never raises an honest start level before
            // the deliberate crash. A crash during the next certificate exchange may extend
            // actual body-to-commit latency and legitimately raise it; O-PERF still checks
            // every subsequent commit gap.
            let n = world.instances[0].committee(1).n();
            for r in world.honest() {
                let peak = world.oracle.reps[r].max_start_level_before_heal;
                assert!(
                    peak == 0,
                    "seed {}: replica {r} start level peaked at {peak}",
                    world.seed
                );
                *levels.entry((n, peak)).or_default() += 1;
            }
            levels
        },
        |seed_levels| {
            for (key, count) in seed_levels {
                *levels.entry(key).or_default() += count;
            }
        },
    );
    eprintln!("F36 start levels (n, peak) → replicas: {levels:?}");
}

#[test]
fn det_l30_crashed_proxy_latency_is_not_late_body_latency() {
    use crate::pacemaker::{effective_t_max, view_timeout};

    let mut scenario = scenarios::f36(1813);
    // Bound normal post-body delivery below T(0)/2, while a crashed proxy plus the
    // stage retry and both certificate exchanges crosses it. Explicit link delay makes
    // the positive latency control independent of a particular safety-write event race.
    scenario.net.delay_min = 150;
    scenario.net.delay_max = 150;
    let mut world = World::new(scenario);
    let local = world.instances[0].local;
    let t_max = effective_t_max(&local, &world.instances[0].config(1));
    let honest = world.honest();
    let mut executions = std::collections::BTreeMap::new();
    let mut delayed = vec![[None; 2]; world.replicas.len()];
    // An uncertified Execute requires both the proposal and its body. Observing it
    // gives a lower bound on the time spent waiting for this same view's commit.
    for now in world.heal_at.saturating_sub(t_max)..=world.duration {
        world.run_until(now);
        if world.failure.is_some() {
            break;
        }
        for &r in &honest {
            let replica = &world.replicas[r];
            let Some(core) = replica.host.core() else {
                continue;
            };
            let clock = world.machines[replica.machine].clock;
            if let Some((job, _)) = &replica.exec.running
                && !job.certified
            {
                executions.entry((r, job.bh)).or_insert_with(|| {
                    let status = core.status();
                    (clock.local(now), status.view, status.start_level)
                });
            }
            if now >= world.heal_at
                && world.oracle.reps[r].last_commit == now
                && let Some(qc) = core.committed_qc()
                && let Some(&(started, view, level)) = executions.get(&(r, qc.block_hash))
                && qc.view == view
                && level < 2
                && core.status().start_level == level + 1
                && clock.local(now) - started > view_timeout(local.t_base, t_max, level) / 2
            {
                delayed[r][usize::try_from(level).unwrap()].get_or_insert(qc.height);
            }
        }
    }
    world
        .run()
        .expect("crashed proxy recovery stays within O-PERF");
    for &replica in &honest {
        assert_eq!(
            world.oracle.reps[replica].max_start_level_before_heal, 0,
            "late body delivery alone must not raise replica {replica}'s start level"
        );
    }
    // The same replica must see two different slow heights after the crash.
    assert!(
        delayed
            .iter()
            .any(|heights| matches!(heights, [Some(first), Some(second)] if first < second)),
        "expected two level raises on delayed commits: {delayed:?}"
    );
    let raised = honest
        .into_iter()
        .map(|replica| world.oracle.reps[replica].max_start_level)
        .max();
    assert_eq!(
        raised,
        Some(2),
        "post-body certificate delays through a crashed proxy must raise the start level twice"
    );
}

#[test]
fn det_l30_late_rows_resume_service_after_release() {
    let world = run(scenarios::f36(70)).expect("released rows remain fetchable");
    for replica in world.honest() {
        assert_eq!(
            world.oracle.reps[replica].max_start_level, 0,
            "replica {replica}: F36 delays row release but does not withhold later fetches"
        );
    }
}

/// §7.4 (Restart), §13.1: every `Init` carries a fresh nonce drawn from the seeded PRNG.
#[test]
fn det_r4_fresh_nonce_per_init() {
    let world = World::new(scenarios::smoke(0, 4));
    let a = world.init_for(0).nonce;
    let b = world.init_for(0).nonce;
    let c = world.init_for(1).nonce;
    assert!(a != b && b != c && a != c, "{a} {b} {c}");
    // Deterministic from the seed.
    let again = World::new(scenarios::smoke(0, 4));
    assert_eq!(again.init_for(0).nonce, a);
}

#[test]
fn f30_max_size_blocks() {
    sweep("F30", scenarios::f30, |world| {
        assert_eq!(
            world.stats.oversize, 0,
            "no honest message exceeds the frame limit"
        );
    });
}

#[test]
fn f31_amx_two_phase_commit() {
    sweep("F31", scenarios::f31, |world| {
        let amx = world.amx.as_ref().expect("F31 runs the AMX application");
        assert!(!amx.seen.begun.is_empty(), "AMX begin coverage");
        assert!(!amx.seen.votes.is_empty(), "AMX prepare coverage");
        assert!(
            amx.seen
                .decided
                .values()
                .any(|(outcome, _, _)| *outcome == super::amx::Outcome::Commit),
            "AMX commit coverage"
        );
        assert!(
            amx.seen
                .decided
                .values()
                .any(|(outcome, _, _)| *outcome == super::amx::Outcome::Abort),
            "AMX abort coverage"
        );
        assert!(!amx.seen.settled.is_empty(), "AMX settlement coverage");
        let expected_handoffs = 4 * (world.instances.len() - 1);
        assert_eq!(
            amx.seen.handoffs,
            u64::try_from(expected_handoffs).unwrap(),
            "each dataspace and G authenticate both foreign epoch handoffs"
        );
        assert_eq!(world.machines[0].crashes, 1);
        assert!(world.machines[0].up);
        // While one instance stalls, the other keeps committing.
        for (inst, (from, until)) in [(1usize, (10_000, 30_000)), (0, (40_000, 60_000))] {
            let during = world.oracle.refs[inst]
                .values()
                .filter(|b| (from..until).contains(&b.at))
                .count();
            assert!(
                during >= 10,
                "instance {inst} committed {during} blocks while the other stalled"
            );
        }
    });
}

/// Stalled AMX work may be refused as stale; the original refusal is not an injected fault.
/// Retain the original O-FAULT seed 1475 and its successor 1562 as settlement checks.
/// For seed 1480 the stall of instance 0 begins just before a leader sends a block
/// with due work and ends between two rounds of repeated
/// timeouts. The replicas ask for that block, now more than twenty seconds old, and execute it
/// before they leave its view.
#[test]
fn f31_stale_due_work_refusal_recovers_and_settles() {
    const HEAL: Millis = 29_650;
    for seed in [1_475, 1_562, 1_480] {
        let mut scenario = scenarios::f31(seed);
        if seed == 1_480 {
            let Some(NetRule::StallInstance { from, until, .. }) = scenario
                .net_rules
                .iter_mut()
                .find(|rule| matches!(rule, NetRule::StallInstance { inst: 0, .. }))
            else {
                panic!("F31 must stall instance 0");
            };
            (*from, *until) = (9_200, HEAL);
            let (_, deadline) = scenario
                .checks
                .stalled
                .iter_mut()
                .find(|(inst, _)| *inst == 0)
                .expect("F31 must track recovery of instance 0");
            *deadline = HEAL;
        }
        let mut world = World::new(scenario);
        world.run().unwrap_or_else(|report| panic!("{report}"));
        if seed == 1_480 {
            let guard = world
                .clock_guard
                .as_ref()
                .expect("F31 runs the clock guard");
            assert!(
                guard.events.iter().any(|event| {
                    event.at >= HEAL
                        && world.replicas[event.replica].inst == 0
                        && !event.certified
                        && event.rule == super::world::GuardRule::StaleDueWork
                }),
                "seed {seed} must reach an uncertified CT5 refusal after instance 0 recovers"
            );
        }
        let amx = world.amx.as_ref().unwrap();
        assert!(!amx.seen.settled.is_empty(), "seed {seed}");
        assert!(
            amx.seen
                .decided
                .values()
                .any(|(outcome, _, _)| *outcome == super::amx::Outcome::Commit),
            "seed {seed}"
        );
        assert!(
            amx.seen
                .decided
                .values()
                .any(|(outcome, _, _)| *outcome == super::amx::Outcome::Abort),
            "seed {seed}"
        );
    }
}

/// F39: O-TIME checks every commit under skewed honest wall clocks (§4.5). Every run must
/// make five further commits after convergence or healing, and every honest replica must
/// observe renewed progress before this short run ends.
#[test]
fn f39_clock_guard() {
    sweep("F39", scenarios::f39, |world| {
        let guard = world
            .clock_guard
            .as_ref()
            .expect("F39 runs the clock guard");
        assert!(guard.certified.len() >= 5, "the chain progressed");
        let recovered_at = if world.seed % 3 == 2 {
            world.heal_at
        } else {
            30_000
        };
        assert_eq!(
            world.checks.windows,
            vec![(0, recovered_at, world.duration, 5)],
            "every seed must retain its late progress obligation"
        );
        for replica in world.honest() {
            assert!(
                world.oracle.reps[replica].last_commit >= recovered_at,
                "honest replica {replica} did not commit after recovery at {recovered_at}"
            );
        }
    });
}

/// Deterministically invalid stale proposals cannot spend the original late-progress window
/// retrying a wall-clock refusal (the retained 10,000-seed F39 failure).
#[test]
fn f39_seed2572_invalid_time_floor_does_not_delay_clock_recovery() {
    let mut world = World::new(scenarios::f39(2_572));
    world.run().unwrap_or_else(|report| panic!("{report}"));
    assert_eq!(world.duration, 60_000);
    assert_eq!(world.checks.windows, vec![(0, 30_000, 60_000, 5)]);
    for replica in world.honest() {
        assert!(world.oracle.reps[replica].last_commit >= 30_000);
    }
}

/// F38: a lane instance next to the global one, followed by every machine.
#[test]
fn f38_lane_next_to_global() {
    sweep("F38", scenarios::f38, |world| {
        let lane: Vec<usize> = (0..world.replicas.len())
            .filter(|r| world.replicas[*r].inst == 1)
            .collect();
        assert_eq!(
            lane.len(),
            world.machines.len(),
            "every machine runs the lane: its committee as members, the rest as observers"
        );
        // Every lane replica, observers included, reached the lane's committed tip (minus the
        // heights still in flight at the end of the run).
        let tip = world.oracle.refs[1].keys().max().copied().unwrap_or(0);
        assert!(tip >= 5, "the lane committed {tip} heights");
        for r in lane {
            assert!(
                world.committed(r) + 3 >= tip,
                "lane replica {r} committed {} of {tip}",
                world.committed(r)
            );
        }
    });
}

/// F22 over 100 000 retry intervals (flat memory, no idle blocks). Heavy: run with `--release
/// --ignored`.
#[test]
#[ignore = "heavy: 10^5 retry intervals"]
fn f22_idle_chain_100k_intervals() {
    let world = run(scenarios::f22_intervals(0, 100_000)).unwrap_or_else(|e| panic!("{e}"));
    assert_idle_chain(&world);
    eprintln!(
        "F22 100k: zero committed idle heights, bounded live state, signatures logged {}",
        world.log.lock().expect("signing log").len()
    );
}

/// `det_l12_tick_ahead_of_flood` (ML12, deferred from the state-machine stage): under an
/// ingress flood at the per-peer bound, the fake driver delivers `Tick` ahead of every message
/// (O5), so every tick is handled within `ε_tick` of `next_wakeup()`. The same run with FIFO
/// ingress (the ML12 mutation, a driver property) misses that bound, which shows the check
/// detects it.
#[test]
fn det_l12_tick_ahead_of_flood() {
    let build = |fifo: bool| {
        let mut sc = Scenario::base("det_l12", 12, 4);
        sc.duration = 30_000;
        sc.byz = vec![(
            3,
            vec![
                Strategy::CpuFlood,
                Strategy::Flood,
                Strategy::ForgeVotes,
                Strategy::ForgeCommitQc,
            ],
        )];
        // Verification is expensive enough that the flood saturates the CPU.
        for m in 0..4 {
            sc.set_profile(
                m,
                Profile {
                    cpu_us_per_pairing: 8_000,
                    fifo_ingress: fifo,
                    ..Profile::default()
                },
            );
        }
        sc.checks.perf = Perf::P6;
        sc.checks.progress = 3;
        sc
    };
    let mut world = World::new(build(false));
    let result = world.run();
    let late = |w: &World| -> Millis {
        w.honest()
            .iter()
            .map(|r| w.replicas[*r].max_tick_late)
            .max()
            .unwrap_or(0)
    };
    let eps = world.bounds(0, 0).eps_tick;
    // Four seats, q=3, 8 ms per pairing. Hold the original 2 + (q + 8) * 8
    // deadline even when the manifest table plus its six rows take 112 ms.
    assert!(
        late(&world) <= 90,
        "a queued signed manifest must preserve the 90 ms tick deadline\nactual lateness {} ms",
        late(&world)
    );
    result.unwrap_or_else(|e| panic!("{e}"));
    assert!(
        late(&world) <= eps,
        "priority lanes: {} ≤ {eps}",
        late(&world)
    );
    let mut fifo = World::new(build(true));
    fifo.checks.perf = Perf::None;
    fifo.checks.liveness = false;
    fifo.run_until(30_000);
    eprintln!(
        "maximum tick lateness in ms, priority {}, FIFO {}",
        late(&world),
        late(&fifo)
    );
    assert!(
        late(&fifo) > eps,
        "FIFO ingress must be detected: tick lateness {} vs ε {eps}",
        late(&fifo)
    );
}

/// Performance report: simulated commit latency and messages per height for n = 4 and n = 22
/// in the normal case, with a silent proxy tail, with one crashed set-A member, and with 10 %
/// loss. Run with `cargo test --release -p iroha_sumeragi sim::tests::report -- --ignored
/// --nocapture`.
#[test]
#[ignore = "report"]
fn report() {
    eprintln!(
        "{:<4} {:<22} {:>8} {:>10} {:>10} {:>10} {:>12}",
        "n", "case", "heights", "gap avg", "gap p99", "latency", "msgs/height"
    );
    for n in [4usize, 22] {
        for case in [
            "normal",
            "silent proxy tail",
            "crashed set-A member",
            "10% loss",
        ] {
            let mut sc = Scenario::base("report", 1, n);
            sc.duration = 120_000;
            sc.checks.progress = 0;
            match case {
                "silent proxy tail" => {
                    sc.byz = vec![(1, vec![Strategy::WithholdQcs(super::byz::Deliver::Nobody)])];
                }
                "crashed set-A member" => {
                    // A member that is in set A of height 5 (and not its leader).
                    let (topo, machine_of) = super::world::preview(&sc, 5);
                    let round = topo.round(0);
                    let index = round.set_a().get(1).copied().unwrap_or(0);
                    let m = machine_of[usize::try_from(index).unwrap_or(0)];
                    sc.script.push((0, super::scenario::Fault::Crash(m)));
                }
                "10% loss" => {
                    sc.net.loss_ppm = 100_000;
                    sc.net.post_heal_loss_ppm = 100_000;
                }
                _ => {}
            }
            let world = run(sc).unwrap_or_else(|e| panic!("{e}"));
            let blocks: Vec<_> = world.oracle.refs[0].values().collect();
            let heights = u64::try_from(blocks.len()).unwrap_or(0);
            let mut gaps: Vec<Millis> = blocks.windows(2).map(|w| w[1].at - w[0].at).collect();
            gaps.sort_unstable();
            let avg = gaps.iter().sum::<Millis>() / u64::try_from(gaps.len().max(1)).unwrap_or(1);
            let p99 = gaps
                .get((gaps.len() * 99).div_ceil(100).saturating_sub(1))
                .copied()
                .unwrap_or(0);
            let latency = world.oracle.commit_latency();
            let msgs = world.stats.packets.iter().sum::<u64>() / heights.max(1);
            eprintln!(
                "{n:<4} {case:<22} {heights:>8} {avg:>8}ms {p99:>8}ms {latency:>8}ms {msgs:>12}"
            );
        }
    }
}

std::thread_local! {
    /// Inputs handled by [`Wrapped`] hosts on this test thread.
    static WRAPPED_CALLS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// A trivial external node implementation (§13.5): it delegates every call to the fake driver
/// and counts the inputs it handles.
#[derive(Default)]
struct Wrapped(FakeHost);

impl Host for Wrapped {
    fn start(
        &mut self,
        start: Start,
    ) -> Result<Vec<crate::api::Action>, Box<dyn std::error::Error>> {
        self.0.start(start)
    }

    fn crash(&mut self) {
        self.0.crash();
    }

    fn running(&self) -> bool {
        self.0.running()
    }

    fn receive(
        &mut self,
        from: crate::types::PublicKey,
        msg: crate::message::WireMessage,
        class: crate::message::TrafficClass,
    ) {
        self.0.receive(from, msg, class);
    }

    fn deliver(&mut self, event: crate::api::Event) {
        self.0.deliver(event);
    }

    fn has_input(&self) -> bool {
        self.0.has_input()
    }

    fn next_input(&mut self, now: Millis) -> Option<crate::api::Event> {
        self.0.next_input(now)
    }

    fn handle(&mut self, now: Millis, event: crate::api::Event) -> Vec<crate::api::Action> {
        WRAPPED_CALLS.with(|calls| calls.set(calls.get() + 1));
        self.0.handle(now, event)
    }

    fn next_wakeup(&self) -> Millis {
        self.0.next_wakeup()
    }

    fn persisting(&mut self, write: u64) {
        self.0.persisting(write);
    }

    fn gate(&mut self, effect: crate::api::Action) -> Option<crate::api::Action> {
        self.0.gate(effect)
    }

    fn durable(&mut self, write: u64) -> Vec<crate::api::Action> {
        self.0.durable(write)
    }

    fn core(&self) -> Option<&crate::Core> {
        self.0.core()
    }

    fn held(&self) -> Vec<crate::api::Action> {
        self.0.held()
    }

    fn ingress_drops(&self) -> u64 {
        self.0.ingress_drops()
    }
}

fn wrapped_host(_machine: usize, _instance: usize) -> Box<dyn Host> {
    Box::new(Wrapped::default())
}

/// §13.5 host seam: a scenario runs through an external node implementation (here a wrapper
/// that delegates to the fake driver) with every oracle, and the run is identical to the one on
/// the default host — the seam carries every input and effect, crashes and restarts included
/// (F13 churn).
#[test]
fn host_seam_runs_a_wrapped_host() {
    let cases: [(&str, Builder, u64); 2] = [("F9", scenarios::f09, 3), ("F13", scenarios::f13, 1)];
    for (name, builder, seed) in cases {
        let plain = run(builder(seed)).unwrap_or_else(|e| panic!("{e}"));
        WRAPPED_CALLS.with(|calls| calls.set(0));
        let mut sc = builder(seed);
        sc.host = wrapped_host;
        let wrapped = run(sc).unwrap_or_else(|e| panic!("{e}"));
        let calls = WRAPPED_CALLS.with(std::cell::Cell::get);
        assert_eq!(
            calls, wrapped.stats.events,
            "{name}: every input went through the host"
        );
        assert!(calls > 1_000, "{name}: {calls}");
        assert_eq!(plain.stats.events, wrapped.stats.events, "{name}");
        assert_eq!(plain.stats.bytes, wrapped.stats.bytes, "{name}");
        assert_eq!(plain.stats.crashes, wrapped.stats.crashes, "{name}");
        let chain = |w: &World| -> Vec<_> { w.oracle.refs[0].values().map(|b| b.bh).collect() };
        assert_eq!(
            chain(&plain),
            chain(&wrapped),
            "{name}: the same committed chain"
        );
    }
}

/// §13.5 O2 hook: a machine killed at its `n`-th write completion — just before the write is
/// durable, or right after and before anything waiting for it — for every early completion, with
/// and without the body-store changes that no durable record covers; the oracles (O-PBS above
/// all) hold, the machine restarts and the chain goes on.
#[test]
fn io_kill_at_each_write_completion() {
    use super::scenario::IoKill;
    let plain = run(scenarios::smoke(0, 4)).unwrap_or_else(|e| panic!("{e}"));
    let writes = plain.io_completions[0];
    assert!(writes > 40, "{writes}");
    for nth in 1..=24 {
        for (before_durable, keep) in [(true, false), (false, false), (false, true)] {
            let mut sc = scenarios::smoke(0, 4);
            sc.keep_unfenced_bodies = keep;
            // The kill and the restart precede the heal time (as every crash of F13/F14/F27).
            sc.heal_at = 12_000;
            sc.duration = 30_000;
            sc.io_kill = Some(IoKill {
                machine: 0,
                nth,
                before_durable,
                down: 300,
            });
            let world = run(sc).unwrap_or_else(|e| panic!("nth {nth} {before_durable}: {e}"));
            assert_eq!(world.stats.crashes, 1, "nth {nth}");
            assert!(world.committed(0) >= 5, "nth {nth}: {}", world.committed(0));
        }
    }
}

/// O-CERT counts one exact quorum independently of the production certificate verifier.
#[test]
fn o_cert_requires_exactly_q_signers() {
    use super::crypto::SimSigner;
    use crate::{
        crypto::{Crypto, Signer},
        message::{Qc, TcEntry, TimeoutCert, VoteKind},
        preimage,
        testing::FakeCrypto,
        types::{AggregateSignature, Bitmap, Hash32, SIGNATURE_LEN},
    };
    let world = World::new(scenarios::exact_quorum_adversary(0));
    let instance = &world.instances[0];
    let committee = instance.committee(1);
    let (n, q) = (committee.n(), committee.q());
    let crypto = FakeCrypto::new();
    for count in [q - 1, q, q + 1] {
        let indices: Vec<_> = (n - count..n).map(crate::types::index_of).collect();
        for kind in [VoteKind::Prepare, VoteKind::Commit] {
            let mut qc = Qc {
                kind,
                epoch: instance.config(1).epoch.id,
                instance: instance.id,
                height: 1,
                view: 0,
                block_hash: Hash32([2; 32]),
                result: Hash32([3; 32]),
                signers: Bitmap::from_indices(n, indices.iter().copied()).unwrap(),
                agg_sig: AggregateSignature([0; SIGNATURE_LEN]),
            };
            let signatures: Vec<_> = indices
                .iter()
                .map(|index| {
                    SimSigner::new(
                        committee.get(*index).unwrap().clone(),
                        None,
                        world.log.clone(),
                    )
                    .sign(&qc.preimage())
                    .expect("fixture signing succeeds")
                })
                .collect();
            qc.agg_sig = crypto
                .aggregate(&signatures)
                .expect("fixture aggregation succeeds");
            assert_eq!(
                world.cert_qc(0, &qc).is_ok(),
                count == q,
                "kind={kind:?}, count={count}"
            );
        }
        let preimage =
            preimage::tmo_preimage(&instance.id, &instance.config(1).epoch.id, 1, 0, None);
        let signatures: Vec<_> = indices
            .iter()
            .map(|index| {
                SimSigner::new(
                    committee.get(*index).unwrap().clone(),
                    None,
                    world.log.clone(),
                )
                .sign(&preimage)
                .expect("fixture signing succeeds")
            })
            .collect();
        let tc = TimeoutCert {
            epoch: instance.config(1).epoch.id,
            instance: instance.id,
            height: 1,
            view: 0,
            entries: indices
                .iter()
                .map(|signer| TcEntry {
                    signer: *signer,
                    hq: None,
                })
                .collect(),
            agg_sig: crypto
                .aggregate(&signatures)
                .expect("fixture aggregation succeeds"),
            high_pqc: None,
        };
        assert_eq!(world.cert_tc(0, &tc).is_ok(), count == q, "count={count}");
    }
}

/// Exact-quorum admission rejects genuine signer supersets without stalling honest progress.
#[test]
fn exact_quorum_under_genuine_superset_attack() {
    use crate::crypto::Crypto as _;

    sweep("exact-quorum", scenarios::exact_quorum_adversary, |world| {
        let qc = world.adv.over_received.as_ref().unwrap_or_else(|| {
            panic!(
                "F37 seed {} delivered no genuine signer superset",
                world.seed
            )
        });
        let instance = &world.instances[0];
        let committee = instance.committee(qc.height);
        let keys = committee.keys_of(&qc.signers).unwrap();
        assert_eq!(keys.len(), committee.q() + 1);
        assert_eq!(qc.instance, instance.id);
        assert_eq!(qc.epoch, instance.epoch(qc.height).id);
        let committed = &world.oracle.refs[0][&qc.height];
        assert_eq!((qc.block_hash, qc.result), (committed.bh, committed.result));
        let message = qc.preimage();
        assert!(world.hasher.verify_aggregate(&keys, &message, &qc.agg_sig));
        let log = world.log.lock().expect("signing log");
        assert!(keys.iter().all(|k| log.was_signed(k, &message)));
    });
}
