//! Direct trace checks, transcript isolation and serial APX1 measurements.

use std::time::{Duration, Instant};

use iroha_measurement::probe::ProcessSnapshot;
use iroha_private_swap_math::Direction;
use rand::SeedableRng as _;
use rand_chacha::ChaCha12Rng;
use rayon::ThreadPoolBuilder;

use super::{
    ResolvedPrivateSwapStatementV1,
    ledger::{resolve_private_swap_statement_v1, tests::ledger_inputs_v1},
    relation::{
        PROFILE_MAX_VISITS_V1,
        tests::{
            boundary_fixture_v1, changed_statements_v1, corruptions_v1, extreme_id_fixtures_v1,
            fixture_v1, zero_crossing_fixtures_v1,
        },
    },
    stark::{
        check_trace_v1, construct_v1, geometry_v1, private_swap_proof_wire_bound_v1,
        private_swap_statement_digest_v1, prove_private_swap_stark_v1_with_rng, release_v1,
        trace_rows_v1, verify_private_swap_stark_v1,
    },
};
use crate::privacy_engines::{
    atomic_private_settlement::{
        funded_quotient_proof_fixture, prove_atomic_private_settlement_intent_v1_with_rng,
        verify_atomic_private_settlement_intent_v1,
    },
    proof_managed_note_stark::ProofManagedNoteStarkErrorV1,
};

#[test]
fn direct_trace_accepts_each_visit_count_in_both_directions() {
    for direction in [Direction::BaseIn, Direction::QuoteIn] {
        for visits in 1..=PROFILE_MAX_VISITS_V1 {
            let (s, w) = fixture_v1(direction, visits);
            check_trace_v1(&s, &w)
                .unwrap_or_else(|e| panic!("{direction:?}, {visits} visits: {e}"));
        }
        for exact in [true, false] {
            let (s, w) = boundary_fixture_v1(direction, exact);
            check_trace_v1(&s, &w)
                .unwrap_or_else(|e| panic!("boundary {direction:?}, exact={exact}: {e}"));
        }
    }
}

#[test]
fn direct_trace_accepts_zero_crossing_and_extreme_id_walks() {
    for (direction, s, w) in zero_crossing_fixtures_v1() {
        check_trace_v1(&s, &w).unwrap_or_else(|e| panic!("crossing id 0, {direction:?}: {e}"));
    }
    for (extreme, s, w) in extreme_id_fixtures_v1() {
        check_trace_v1(&s, &w).unwrap_or_else(|e| panic!("walk at id {extreme}: {e}"));
    }
}

#[test]
fn endpoint_price_above_twenty_thousand_is_refused_before_proving() {
    let (mut s, w) = fixture_v1(Direction::BaseIn, 1);
    // Ids 41..=104: 1.1^104 exceeds the power bound 20 000.
    s.config.ladder.first_bin_id = 41;
    s.config.ladder.bin_step = 100_000;
    s.config_digest = s.config.digest(&s.pool_id);
    assert!(s.validate().is_err());
    assert!(ResolvedPrivateSwapStatementV1::new(s.clone()).is_err());
    let (statement, config) = ledger_inputs_v1(&s);
    assert!(resolve_private_swap_statement_v1(&statement, &config).is_err());
    assert!(super::air::compile(&s, None).is_err());
    let mut rng = ChaCha12Rng::seed_from_u64(0x4150_5832);
    assert_eq!(
        construct_v1(&s, &w, &mut rng).err(),
        Some(ProofManagedNoteStarkErrorV1::InvalidTrace)
    );
}

#[test]
fn statement_digest_and_wire_bound_are_functions_of_the_resolved_statement() {
    let mut bounds = std::collections::BTreeSet::new();
    for direction in [Direction::BaseIn, Direction::QuoteIn] {
        for visits in 1..=PROFILE_MAX_VISITS_V1 {
            let (s, _) = fixture_v1(direction, visits);
            let resolved = ResolvedPrivateSwapStatementV1::new(s.clone()).expect("resolves");
            let digest = private_swap_statement_digest_v1(&resolved).expect("digest");
            let (statement, config) = ledger_inputs_v1(&s);
            let via_ledger = resolve_private_swap_statement_v1(&statement, &config).unwrap();
            assert_eq!(private_swap_statement_digest_v1(&via_ledger), Ok(digest));
            bounds.insert(private_swap_proof_wire_bound_v1(&resolved).expect("bound"));
            for (name, changed) in changed_statements_v1(&s) {
                if let Ok(other) = ResolvedPrivateSwapStatementV1::new(changed) {
                    assert_ne!(
                        private_swap_statement_digest_v1(&other),
                        Ok(digest),
                        "{name}"
                    );
                }
            }
        }
    }
    // One fixed wire length for every APX1 statement.
    assert_eq!(bounds.into_iter().collect::<Vec<_>>(), [2_529_520]);
}

#[test]
fn direct_trace_rejects_corrupt_openings_and_arithmetic() {
    let (s, w) = fixture_v1(Direction::BaseIn, PROFILE_MAX_VISITS_V1);
    for (name, changed, witness) in corruptions_v1(&s, &w) {
        if changed.visit_count().ok() != Some(witness.visits.len()) {
            // A changed interval length has no trace with this witness shape.
            assert!(check_trace_v1(&changed, &witness).is_err(), "{name}");
        } else {
            let result = check_trace_v1(&changed, &witness);
            assert!(
                matches!(
                    result,
                    Err(ProofManagedNoteStarkErrorV1::Constraint
                        | ProofManagedNoteStarkErrorV1::Copy)
                ),
                "{name} must fail an AIR equation: {result:?}"
            );
        }
    }
}

#[test]
fn honest_maximum_swap_proof_binds_all_public_fields_and_is_profile_separated() {
    ThreadPoolBuilder::new()
        .num_threads(4)
        .build()
        .unwrap()
        .install(|| {
            let (s, w) = fixture_v1(Direction::BaseIn, PROFILE_MAX_VISITS_V1);
            let resolved = ResolvedPrivateSwapStatementV1::new(s.clone()).expect("resolves");
            let mut rng = ChaCha12Rng::seed_from_u64(0x4150_5831);
            let swap = prove_private_swap_stark_v1_with_rng(&resolved, &w, &mut rng)
                .expect("released APX1 proof");
            assert_eq!(swap.get(..4), Some(b"APX1".as_slice()));
            assert_eq!(Ok(swap.len()), private_swap_proof_wire_bound_v1(&resolved));
            verify_private_swap_stark_v1(&resolved, &swap).expect("public APX1 verification");
            // The ledger's resolution of the same statement accepts the same wire.
            let (statement, config) = ledger_inputs_v1(&s);
            let via_ledger =
                resolve_private_swap_statement_v1(&statement, &config).expect("ledger resolves");
            verify_private_swap_stark_v1(&via_ledger, &swap).expect("ledger-side verification");
            // Exactly the bound: a longer or shorter wire is refused.
            let mut longer = swap.clone();
            longer.push(0);
            assert!(verify_private_swap_stark_v1(&resolved, &longer).is_err());
            assert!(verify_private_swap_stark_v1(&resolved, &swap[..swap.len() - 1]).is_err());
            // Every single public field, the public expiry included, is bound.
            let mut expiry = s.clone();
            expiry.expiry_height += 1;
            let expiry = ResolvedPrivateSwapStatementV1::new(expiry).expect("still resolves");
            assert!(verify_private_swap_stark_v1(&expiry, &swap).is_err());
            for (name, changed) in changed_statements_v1(&s) {
                assert!(
                    ResolvedPrivateSwapStatementV1::new(changed)
                        .map_or(true, |other| verify_private_swap_stark_v1(&other, &swap)
                            .is_err()),
                    "{name}"
                );
            }

            let (intent, leg, witness) = funded_quotient_proof_fixture();
            let genesis = *intent.network_id.as_genesis_hash().as_ref();
            let height = intent.authority_context_height;
            let apz = prove_atomic_private_settlement_intent_v1_with_rng(
                &intent, &leg, genesis, height, &witness, &mut rng,
            )
            .expect("released APZ1 proof");
            assert_eq!(apz.get(..4), Some(b"APZ1".as_slice()));
            let verify_apz = |proof: &[u8]| {
                verify_atomic_private_settlement_intent_v1(&intent, &leg, genesis, height, proof)
            };
            verify_apz(&apz).expect("public APZ1 verification");
            assert!(verify_apz(&swap).is_err());
            assert!(verify_private_swap_stark_v1(&resolved, &apz).is_err());

            let mut relabelled_swap = swap;
            relabelled_swap[..4].copy_from_slice(b"APZ1");
            assert!(verify_apz(&relabelled_swap).is_err());
            let mut relabelled_leg = apz;
            relabelled_leg[..4].copy_from_slice(b"APX1");
            assert!(verify_private_swap_stark_v1(&resolved, &relabelled_leg).is_err());
        });
}

fn timed<T>(run: impl FnOnce() -> T) -> (T, Duration, Duration) {
    let before = ProcessSnapshot::capture().expect("process CPU clock");
    let start = Instant::now();
    let value = run();
    let wall = start.elapsed();
    let cpu = ProcessSnapshot::capture()
        .expect("process CPU clock")
        .cpu_since(before)
        .expect("monotone process CPU clock");
    (value, wall, Duration::from_nanos(cpu))
}

// Read the host load average (1, 5 and 15 minutes) immediately around each
// series. A queued gate can start much later than its caller, and this host is
// shared, so every series carries its own load.
fn print_loadavg(when: &str) {
    let result = std::process::Command::new("sysctl")
        .args(["-n", "vm.loadavg"])
        .output()
        .expect("read host load average");
    assert!(result.status.success());
    print!(
        "APX1 loadavg {when} {}",
        std::str::from_utf8(&result.stdout).expect("load average text")
    );
}

#[test]
#[ignore = "serial full APX1 proofs per direction and visit count: process CPU and wall-clock measurement"]
fn measure_private_swap_stark_v1() {
    const SAMPLES: usize = 3;
    let pool = ThreadPoolBuilder::new().num_threads(4).build().unwrap();
    pool.install(|| {
        println!(
            "APX1 measurement depth=6 rayon_threads={} samples={SAMPLES} debug_assertions={}",
            rayon::current_num_threads(),
            cfg!(debug_assertions)
        );
        for direction in [Direction::BaseIn, Direction::QuoteIn] {
            for visits in 1..=PROFILE_MAX_VISITS_V1 {
                let (statement, witness) = fixture_v1(direction, visits);
                let resolved = ResolvedPrivateSwapStatementV1::new(statement.clone())
                    .expect("fixture resolves");
                let geometry = geometry_v1(&statement, &witness).expect("build trace");
                let rows = trace_rows_v1(&statement, &witness).expect("count trace rows");
                println!("APX1 series direction={direction:?} visits={visits} {geometry}");
                print_loadavg("before");
                for sample in 0..SAMPLES {
                    let seed = 0x4d45_4153_4150_5831 + (sample + 8 * visits) as u64;
                    let mut rng = ChaCha12Rng::seed_from_u64(seed);
                    // The outer timer includes the public producer's mandatory
                    // verification. The nested timer isolates construction.
                    let ((proof, construct_wall, construct_cpu), prove_wall, prove_cpu) =
                        timed(|| {
                            let (candidate, wall, cpu) = timed(|| {
                                construct_v1(&statement, &witness, &mut rng)
                                    .expect("construct APX1")
                            });
                            (
                                release_v1(&statement, candidate).expect("release verified proof"),
                                wall,
                                cpu,
                            )
                        });
                    let ((), verify_wall, verify_cpu) = timed(|| {
                        verify_private_swap_stark_v1(&resolved, &proof).expect("verify APX1")
                    });
                    // The used prefix ends in Merkle frontier hashes; the
                    // trailing zero run is the fixed-length padding (up to a
                    // final zero byte of the last hash).
                    let padding = proof.iter().rev().take_while(|byte| **byte == 0).count();
                    println!(
                        concat!(
                            "APX1 sample direction={:?} visits={} sample={} rows={} proof_bytes={}",
                            " trailing_zero_padding={} construct_wall_s={:.3} construct_cpu_s={:.3}",
                            " prove_wall_s={:.3} prove_cpu_s={:.3} verify_wall_s={:.3} verify_cpu_s={:.3}"
                        ),
                        direction,
                        visits,
                        sample + 1,
                        rows,
                        proof.len(),
                        padding,
                        construct_wall.as_secs_f64(),
                        construct_cpu.as_secs_f64(),
                        prove_wall.as_secs_f64(),
                        prove_cpu.as_secs_f64(),
                        verify_wall.as_secs_f64(),
                        verify_cpu.as_secs_f64(),
                    );
                }
                print_loadavg("after");
            }
        }
    });
}

#[test]
fn all_configuration_widths_fit_the_trace_domain() {
    // Bound the existing radix-2^16 product emitter independently of its
    // coefficients: saturate every public digit, even leading and low digits
    // which are zero in actual prices. Longer vectors and denser constants
    // monotonically increase the term count. Each diagonal has up to three
    // incoming and three outgoing carry bytes, two addend and two output
    // bytes, and two copy cells for every nonzero constant digit.
    let product = |input: usize, factor: usize, add: usize, output: usize| {
        let x = input.div_ceil(2);
        let c = factor.div_ceil(2);
        let diagonals = (x + c).max(add.div_ceil(2)).max(output.div_ceil(2));
        (0..diagonals)
            .map(|i| {
                let digits = (0..c).filter(|&j| j <= i && i - j < x).count();
                let carries = 3 * (usize::from(i > 0) + usize::from(i + 1 < diagonals));
                (4 + carries + 2 * digits).div_ceil(8)
            })
            .sum::<usize>()
    };
    let division = |input: usize, m: usize, c: usize, q: usize, ceil: bool| {
        let a = input + m;
        let comparison = c.div_ceil(2) + 1;
        let rounding = if ceil {
            c.div_ceil(2) + q.div_ceil(2) + 1 + q.div_ceil(4)
        } else {
            0
        };
        product(input, m, 0, a) + product(q, c, c, a) + comparison + rounding
    };
    // t_in*h <= 10^34 (15 bytes); M and h <= 10^6 (3).
    // The price P <= 20000 * 10^28 is 14 bytes and 10^s_out <= 10^28 is 12,
    // so the forward multiplier is at most 14 bytes. The forward divisor
    // D * t_out = 10^(56 - s_out) is at most 24 bytes and P at most 14.
    // The inverse swaps the two. t_in <= 10^28 (12).
    let fee = division(16, 15, 3, 28, false);
    let forward = division(28, 14, 24, 30, false);
    let inverse_net = division(16, 24, 14, 30, true);
    let gross = division(30, 3, 3, 32, true);
    let atoms = division(32, 1, 12, 32, true);
    // Comparisons, selections and checked reserve updates in visit().
    let pricing = 2 * fee + 2 * forward + inverse_net + gross + atoms + 208;
    let non_pricing = 1_059 + 1_963 * PROFILE_MAX_VISITS_V1;
    let bound = pricing * PROFILE_MAX_VISITS_V1 + non_pricing;
    assert!(bound <= super::air::SIZE, "uniform APX1 row bound {bound}");

    // Build verifier topologies at both extremes of bin id, price and scale
    // and with a dense rounded negative price. The visited ranks 29..=35
    // lie inside each array, so their prices are within one array of the
    // extreme. The bound above covers every intervening coefficient and
    // every legal fee, step and scale.
    for direction in [Direction::BaseIn, Direction::QuoteIn] {
        let (mut s, _) = fixture_v1(direction, PROFILE_MAX_VISITS_V1);
        for (first_bin_id, base_scale, quote_scale, fee_pips, bin_step) in [
            (-200_000, 0, 28, 1234, 1),
            (-103, 28, 0, 999_999, 100_000),
            (-160, 28, 28, 51, 877),
            (199_937, 28, 0, 0, 1),
            (40, 0, 28, 675_341, 100_000),
            (-9_908, 28, 0, 3_000, 1_000),
        ] {
            let ladder = &mut s.config.ladder;
            ladder.first_bin_id = first_bin_id;
            ladder.base_scale = base_scale;
            ladder.quote_scale = quote_scale;
            ladder.fee_pips = fee_pips;
            ladder.bin_step = bin_step;
            s.config_digest = s.config.digest(&s.pool_id);
            let built = super::air::compile(&s, None).expect("admitted public topology fits");
            let arithmetic = built.counts["pricing and reserve arithmetic"];
            let total: usize = built.counts.values().sum();
            assert_eq!(total - arithmetic, non_pricing);
            assert!(arithmetic <= pricing * PROFILE_MAX_VISITS_V1);
            assert!(total <= bound);
        }
    }
}

#[test]
fn shortened_rank_interval_with_matching_witness_shape_still_fails_the_air() {
    let (statement, witness) = fixture_v1(Direction::BaseIn, PROFILE_MAX_VISITS_V1);
    // Omit the final fill: the submitted witness now has exactly the public
    // length but still owes input and output atoms at the terminal boundary.
    let mut shorter = statement.clone();
    shorter.new_active_rank += 1;
    let mut truncated = witness.clone();
    truncated.visits.pop();
    assert_eq!(shorter.visit_count(), Ok(truncated.visits.len()));
    assert_eq!(
        check_trace_v1(&shorter, &truncated),
        Err(ProofManagedNoteStarkErrorV1::Constraint)
    );

    // Omit the first fill: the next old path authenticates to the intermediate
    // root, while the public predecessor remains the original book.
    let mut delayed = statement;
    delayed.active_rank -= 1;
    let mut shifted = witness;
    shifted.visits.remove(0);
    assert_eq!(delayed.visit_count(), Ok(shifted.visits.len()));
    assert_eq!(
        check_trace_v1(&delayed, &shifted),
        Err(ProofManagedNoteStarkErrorV1::Constraint)
    );
}
