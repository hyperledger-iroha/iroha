//! Timing harness for the fixed-slot and relay data-count VPN cover planners.
//!
//! Run `cargo test --release -p iroha_data_model --lib benchmark_vpn_cover_plans -- --ignored --nocapture`.

use std::{hint::black_box, time::Instant};

use super::VpnCoverScheduleV1;

fn ns_per_call<T>(iterations: usize, mut plan: impl FnMut([u8; 32]) -> T) -> f64 {
    for counter in 0..16 {
        black_box(plan([counter; 32]));
    }
    let start = Instant::now();
    for counter in 0..iterations {
        let seed = [1 + (counter % 31) as u8; 32];
        black_box(plan(black_box(seed)));
    }
    // Every caller runs at most 65,536 iterations; a `u32` count converts to `f64` exactly.
    let iterations = u32::try_from(iterations).expect("benchmark iteration count fits u32");
    start.elapsed().as_secs_f64() * 1e9 / f64::from(iterations)
}

#[test]
#[ignore = "run explicitly in an optimized profile to measure cover plan generation"]
fn benchmark_vpn_cover_plans() {
    for (profile, ratio, burst) in [("default", 250, 3), ("low", 10, 64), ("full", 1000, 3)] {
        let schedule = VpnCoverScheduleV1 {
            cover_to_data_per_mille: ratio,
            heartbeat_ms: 500,
            max_cover_burst: burst,
            jitter_ms: 10,
        };
        for count in [1, 16, 256] {
            let fixed_ns = ns_per_call(32_768 / count, |seed| schedule.plan(seed, count));
            let worst_case_slots = count * (1 + usize::from(burst));
            let data_ns = ns_per_call((65_536 / worst_case_slots).max(32), |seed| {
                schedule.plan_for_data(seed, count)
            });
            println!("{profile} {count} fixed_ns={fixed_ns:.0} data_ns={data_ns:.0}");
        }
    }
}
