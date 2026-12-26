//! Measures three-guard selection and both circuit hop lookups on synthetic directories.
//! Each populated relay carries a full-size PQ certificate fixture. Directory setup is untimed.
//!
//! Run with `cargo test --release -p sorafs_orchestrator --lib benchmark_route_selection -- --ignored --nocapture`.

use std::{hint::black_box, time::Instant};

use super::*;

fn benchmark_directory(count: usize, clustered: bool) -> RelayDirectory {
    let entries = (0..count)
        .map(|index| {
            // Permute the input independently of the guards' RTT ranking.
            let rank = (index * 37) % count;
            let id = rank as u8;
            let group = if clustered {
                rank.saturating_sub(count - 3)
            } else {
                rank % 7
            };
            let mut relay = pq_entry_descriptor(
                id,
                (count - rank) as u32,
                vec![Endpoint::new(format!("soranet://relay-{id}"), 0)],
            );
            relay.roles = RelayRoles::new(clustered || rank % 4 != 3, rank % 3 != 1, rank % 3 != 2);
            relay.path_metadata = PathMetadata {
                avg_rtt_ms: Some(5 + rank as u32),
                asn: Some(64512 + group as u32),
                region: Some(format!("region-{group}")),
                validator_lane: !clustered && rank.is_multiple_of(5),
            };
            relay
        })
        .collect();
    RelayDirectory::new(entries)
}

fn time_calls<T>(mut operation: impl FnMut() -> T) -> f64 {
    const RUNS: u32 = 1_024;
    for _ in 0..16 {
        black_box(operation());
    }
    let start = Instant::now();
    for _ in 0..RUNS {
        black_box(operation());
    }
    start.elapsed().as_secs_f64() * 1e9 / f64::from(RUNS)
}

#[test]
#[ignore = "run explicitly in an optimized profile to time route selection"]
fn benchmark_route_selection() {
    const NOW: u64 = 5;
    let policy = AnonymityPolicy::GuardPq;
    for count in [16, 64] {
        for (topology, clustered) in [("mixed", false), ("clustered", true)] {
            let directory = benchmark_directory(count, clustered);
            let selector = GuardSelector::new(NonZeroUsize::new(3).unwrap());
            let select = || {
                selector
                    .select(black_box(&directory), None, NOW, policy)
                    .unwrap()
            };
            let guards = select();
            assert_eq!(guards.len(), 3);
            let entry = &guards.guards()[0];
            let avoid_entry = HashSet::from([entry.path_metadata.asn.unwrap()]);
            let hops = || {
                let middle = select_relay(
                    black_box(&directory),
                    |relay| relay.roles.middle && relay.relay_id != entry.relay_id,
                    NOW,
                    policy,
                    &avoid_entry,
                )
                .unwrap()
                .unwrap();
                let mut avoid_both = avoid_entry.clone();
                avoid_both.insert(middle.path_metadata.asn.unwrap());
                let exit = select_relay(
                    black_box(&directory),
                    |relay| {
                        relay.roles.exit()
                            && relay.relay_id != entry.relay_id
                            && relay.relay_id != middle.relay_id
                    },
                    NOW,
                    policy,
                    &avoid_both,
                )
                .unwrap()
                .unwrap();
                (middle.relay_id, exit.relay_id)
            };
            let (middle, exit) = hops();
            let guard_ids: Vec<_> = guards.iter().map(|guard| guard.relay_id[0]).collect();
            println!(
                "{count} {topology}: guards={guard_ids:?} middle={} exit={} guard_ns={:.0} hop_pair_ns={:.0}",
                middle[0],
                exit[0],
                time_calls(select),
                time_calls(hops),
            );
        }
    }
}
