//! Positive oracle fixtures and independent commitment/negative checks.

use super::*;
use iroha_private_swap_math::{DivisionKind, U512};

fn binding(seed: u8) -> PrivateSwapAssetBindingV1 {
    PrivateSwapAssetBindingV1 {
        dataspace_id: u64::from(seed),
        lane_id: u32::from(seed),
        lane_incarnation: [seed; 32],
        note_pool_id: [seed + 1; 32],
        asset_binding_commitment: [seed + 2; 32],
    }
}

fn tree(
    leaves: &[PrivateSwapLeafV1],
    rank: usize,
) -> ([u8; 32], [[u8; 32]; PRIVATE_SWAP_DEPTH_V1]) {
    let mut row: Vec<_> = leaves.iter().map(PrivateSwapLeafV1::digest).collect();
    let mut index = rank;
    let mut path = [[0; 32]; PRIVATE_SWAP_DEPTH_V1];
    for (level, sibling) in path.iter_mut().enumerate() {
        *sibling = row[index ^ 1];
        row = row
            .chunks_exact(2)
            .map(|pair| node_digest_v1(level as u8, &pair[0], &pair[1]))
            .collect();
        index /= 2;
    }
    assert_eq!(row.len(), 1);
    (row[0], path)
}

fn slot(note: &PrivateNotePlaintextV1) -> PrivateSwapSlotV1 {
    PrivateSwapSlotV1 {
        commitment: derive_note_commitment_v1(note)
            .expect("positive fixture note")
            .into_bytes(),
        memo: *note.memo_digest(),
    }
}

pub(crate) fn fixture_v1(
    direction: Direction,
    visits: usize,
) -> (PrivateSwapStatementV1, PrivateSwapWitnessV1) {
    assert!((1..=PROFILE_MAX_VISITS_V1).contains(&visits));
    let ladder = LadderConfigV1 {
        first_bin_id: -32,
        bin_count: 64,
        fee_pips: 1234,
        bin_step: 319,
        base_scale: 2,
        quote_scale: 2,
        max_visits: PROFILE_MAX_VISITS_V1 as u32,
    };
    let active_rank = 32;
    let mut leaves: Vec<_> = (0..ladder.bin_count)
        .map(|rank| PrivateSwapLeafV1 {
            reserves: LadderBinV1 {
                reserve_base: 700,
                reserve_quote: 720,
            },
            blind: [rank as u8 + 1; 32],
        })
        .collect();

    // The second visit of a three- or four-visit swap is an empty bin. Other
    // nonterminal visits have output liquidity well below the forward quote.
    for index in 0..visits - 1 {
        let available = if index == 1 { 0 } else { 20 };
        match direction {
            Direction::BaseIn => {
                leaves[active_rank as usize - index].reserves.reserve_quote = available
            }
            Direction::QuoteIn => {
                leaves[active_rank as usize + index].reserves.reserve_base = available
            }
        }
    }
    let (s, w) = fixture_from_book_v1(direction, ladder, leaves, active_rank, 500);
    assert_eq!(w.visits.len(), visits);
    (s, w)
}

fn fixture_from_book_v1(
    direction: Direction,
    ladder: LadderConfigV1,
    mut leaves: Vec<PrivateSwapLeafV1>,
    active_rank: u32,
    x: u128,
) -> (PrivateSwapStatementV1, PrivateSwapWitnessV1) {
    let config = PrivateSwapConfigV1 {
        ladder,
        base: binding(1),
        quote: binding(21),
    };
    let state = LadderStateV1 {
        active_rank,
        bins: leaves.iter().map(|bin| bin.reserves).collect(),
    };
    let outcome = ladder_swap_v1(&ladder, &state, direction, x, 1).expect("full oracle fill");
    let paying = PrivateNotePlaintextV1::new(x, [2; 32], [3; 32], [4; 32], [5; 32]).unwrap();
    let delivering =
        PrivateNotePlaintextV1::new(outcome.out, [6; 32], [7; 32], [8; 32], [9; 32]).unwrap();
    let pool_id = [11; 32];
    let order = PrivateSwapOrderV1 {
        pool_id,
        direction,
        amount_in: x,
        min_out: outcome.out,
        payee_authority: *delivering.spending_authority(),
        expiry: 1234567,
        blind: [12; 32],
    };

    let old_root = tree(&leaves, active_rank as usize).0;
    let mut openings = Vec::new();
    for step in outcome.visits {
        let rank = step.rank as usize;
        let old = leaves[rank];
        let path = tree(&leaves, rank).1;
        let new = PrivateSwapLeafV1 {
            reserves: step.after,
            blind: if step.used == 0 {
                old.blind
            } else {
                [old.blind[0] + 64; 32]
            },
        };
        leaves[rank] = new;
        openings.push(PrivateSwapVisitV1 {
            old,
            new,
            path,
            steps: step.steps,
        });
    }
    let statement = PrivateSwapStatementV1 {
        protocol: 1,
        profile: *b"APX1",
        chain_id: [42; 32],
        pool_id,
        config,
        config_digest: config.digest(&pool_id),
        direction,
        old_epoch: 17,
        active_rank,
        old_root,
        new_active_rank: outcome.active_rank_after,
        new_root: tree(&leaves, 0).0,
        paying: slot(&paying),
        delivering: slot(&delivering),
        order_cm: order.commitment(),
        intent_digest: [99; 32],
        expiry_height: order.expiry,
    };
    (
        statement,
        PrivateSwapWitnessV1 {
            paying,
            delivering,
            order,
            visits: openings,
        },
    )
}

pub(crate) fn boundary_fixture_v1(
    direction: Direction,
    exact: bool,
) -> (PrivateSwapStatementV1, PrivateSwapWitnessV1) {
    let ladder = LadderConfigV1 {
        first_bin_id: if exact {
            -32
        } else {
            match direction {
                Direction::BaseIn => -31,
                Direction::QuoteIn => -33,
            }
        },
        bin_count: 64,
        fee_pips: 0,
        bin_step: 100_000,
        base_scale: 28,
        quote_scale: 28,
        max_visits: PROFILE_MAX_VISITS_V1 as u32,
    };
    // The first forward quote is either exactly the reserve or exceeds u128.
    // At the second rank the price is one, so the final deltas still fit.
    let x = if exact { 257 } else { u128::MAX / 100 * 95 };
    let leaves = (0..64)
        .map(|rank| {
            let available = if rank == 32 {
                if exact { x } else { 10 }
            } else {
                u128::MAX
            };
            let reserves = match direction {
                Direction::BaseIn => LadderBinV1 {
                    reserve_base: 0,
                    reserve_quote: available,
                },
                Direction::QuoteIn => LadderBinV1 {
                    reserve_base: available,
                    reserve_quote: 0,
                },
            };
            PrivateSwapLeafV1 {
                reserves,
                blind: [rank + 1; 32],
            }
        })
        .collect();
    fixture_from_book_v1(direction, ladder, leaves, 32, x)
}

#[test]
fn exact_equality_skips_inverse_and_wide_forward_quotes_are_clamped() {
    for direction in [Direction::BaseIn, Direction::QuoteIn] {
        for exact in [true, false] {
            let (s, w) = boundary_fixture_v1(direction, exact);
            assert_eq!(check_private_swap_relation_v1(&s, &w), Ok(()));
            let steps = &w.visits[0].steps;
            let forward = steps
                .iter()
                .find(|d| d.kind == DivisionKind::OutputFromNet)
                .unwrap();
            assert_eq!(forward.quotient.to_u128(), exact.then_some(257));
            assert_eq!(
                steps
                    .iter()
                    .any(|d| d.kind == DivisionKind::NetForAvailable),
                !exact
            );
            assert_eq!(w.visits.len(), if exact { 1 } else { 2 });
        }
    }
}

#[test]
fn every_oracle_division_is_checked_including_redundant_scale_price_and_fee_records() {
    let (s, w) = fixture_v1(Direction::BaseIn, PROFILE_MAX_VISITS_V1);
    for (index, visit) in w.visits.iter().enumerate() {
        for step in 0..visit.steps.len() {
            let mut changed = w.clone();
            let record = &mut changed.visits[index].steps[step];
            record.remainder = record.remainder.checked_add(&U512::ONE).unwrap();
            assert!(
                check_private_swap_relation_v1(&s, &changed).is_err(),
                "visit {index}, division {step}"
            );
        }
    }
}

#[test]
fn exact_commitment_frames() {
    let leaf = PrivateSwapLeafV1 {
        reserves: LadderBinV1 {
            reserve_base: 0x0102_0304_0506,
            reserve_quote: 0xfedc_ba98_7654_3210,
        },
        blind: core::array::from_fn(|i| i as u8),
    };
    assert_eq!(
        hex::encode(leaf.digest()),
        "17312bfdc30d3b8a79cd9a6f64101e1b9c586766e2a49a1faa980ef389402ff0"
    );
    let right = core::array::from_fn(|i| i as u8 + 32);
    assert_eq!(
        hex::encode(node_digest_v1(5, &leaf.blind, &right)),
        "c90d2e5ccc759b049d74d1813e59712b040021c3815d2bdcd741d748fdbdfce0"
    );
    let order = PrivateSwapOrderV1 {
        pool_id: leaf.blind,
        direction: Direction::BaseIn,
        amount_in: 0x020304,
        min_out: 0x5566,
        payee_authority: [3; 32],
        expiry: 0x8798,
        blind: [4; 32],
    };
    assert_eq!(
        hex::encode(order.commitment()),
        "67bf2a6ee0f207a47ff0f408f183f402e8ceb2a21046114bcabd3f29c7309e2c"
    );
}

#[test]
fn every_public_interval_accepts_an_honest_witness_in_both_directions() {
    for direction in [Direction::BaseIn, Direction::QuoteIn] {
        for visits in 1..=PROFILE_MAX_VISITS_V1 {
            let (s, w) = fixture_v1(direction, visits);
            assert_eq!(s.visit_count(), Ok(visits));
            assert!(s.rank_at(visits).is_err());
            assert_eq!(s.rank_at(visits - 1), Ok(s.new_active_rank));
            assert_eq!(check_private_swap_relation_v1(&s, &w), Ok(()));
            if visits >= 2 {
                assert!(
                    w.visits[0]
                        .steps
                        .iter()
                        .any(|step| step.kind == DivisionKind::NetForAvailable)
                );
            }
            if visits >= 3 {
                assert!(w.visits[1].old == w.visits[1].new);
            }
        }
    }
}

// Name each mutation so the AIR tests can apply the same cases.
pub(crate) fn corruptions_v1(
    original_statement: &PrivateSwapStatementV1,
    original_witness: &PrivateSwapWitnessV1,
) -> Vec<(&'static str, PrivateSwapStatementV1, PrivateSwapWitnessV1)> {
    let mut cases = Vec::new();
    let mut add = |label, edit: fn(&mut PrivateSwapStatementV1, &mut PrivateSwapWitnessV1)| {
        let mut s = original_statement.clone();
        let mut w = original_witness.clone();
        edit(&mut s, &mut w);
        cases.push((label, s, w));
    };
    add("x", |_, w| w.paying.value += 1);
    add("y", |_, w| w.delivering.value += 1);
    add("old root", |s, _| s.old_root[0] ^= 1);
    add("new root", |s, _| s.new_root[0] ^= 1);
    add("old rank", |s, _| s.active_rank ^= 1);
    add("new rank", |s, _| s.new_active_rank ^= 1);
    add("old reserve", |_, w| {
        w.visits[0].old.reserves.reserve_base += 1
    });
    add("new reserve", |_, w| {
        w.visits[0].new.reserves.reserve_quote += 1
    });
    add("old blind", |_, w| w.visits[0].old.blind[0] ^= 1);
    add("new blind", |_, w| w.visits[0].new.blind[0] ^= 1);
    add("sibling", |_, w| w.visits[0].path[1][0] ^= 1);
    add("paying memo", |s, _| s.paying.memo[0] ^= 1);
    add("delivering memo", |s, _| s.delivering.memo[0] ^= 1);
    add("expiry", |_, w| w.order.expiry += 1);
    add("order blind", |_, w| w.order.blind[0] ^= 1);
    add("order pool", |_, w| w.order.pool_id[0] ^= 1);
    add("order direction", |_, w| {
        w.order.direction = match w.order.direction {
            Direction::BaseIn => Direction::QuoteIn,
            Direction::QuoteIn => Direction::BaseIn,
        }
    });
    add("order amount", |_, w| w.order.amount_in += 1);
    add("order minimum", |_, w| w.order.min_out -= 1);
    add("order payee", |_, w| w.order.payee_authority[0] ^= 1);
    add("order commitment", |s, _| s.order_cm[0] ^= 1);
    add("public expiry", |s, _| s.expiry_height += 1);
    add("order expiry with matching commitment", |s, w| {
        w.order.expiry += 1;
        s.order_cm = w.order.commitment();
    });
    add("unmet minimum with matching order", |s, w| {
        w.order.min_out = w.delivering.value + 1;
        s.order_cm = w.order.commitment();
    });
    add("wrong payee with matching note", |s, w| {
        w.delivering.spending_authority[0] ^= 1;
        s.delivering = slot(&w.delivering);
    });
    add("wrong input with matching note", |s, w| {
        w.paying.value += 1;
        s.paying = slot(&w.paying);
    });
    add("wrong output with matching note", |s, w| {
        w.delivering.value += 1;
        s.delivering = slot(&w.delivering);
    });
    add("quotient", |_, w| {
        let div = w.visits[0]
            .steps
            .iter_mut()
            .find(|s| s.kind == DivisionKind::NetFromGross)
            .unwrap();
        div.quotient = div.quotient.checked_add(&U512::ONE).unwrap();
    });
    add("remainder", |_, w| {
        let div = w.visits[0]
            .steps
            .iter_mut()
            .find(|s| s.kind == DivisionKind::NetFromGross)
            .unwrap();
        div.remainder = div.remainder.checked_add(&U512::ONE).unwrap();
    });
    cases
}

#[test]
fn each_native_corruption_is_rejected() {
    for direction in [Direction::BaseIn, Direction::QuoteIn] {
        let (s, w) = fixture_v1(direction, PROFILE_MAX_VISITS_V1);
        for (name, changed_s, changed_w) in corruptions_v1(&s, &w) {
            assert!(
                check_private_swap_relation_v1(&changed_s, &changed_w).is_err(),
                "{name}"
            );
        }
    }
}

#[test]
fn filled_leaf_requires_changed_blind_with_consistent_root() {
    let (s, w) = fixture_v1(Direction::QuoteIn, 1);
    let mut changed = w.clone();
    changed.visits[0].new.blind = w.visits[0].old.blind;
    let mut committed = s;
    committed.new_root = changed.visits[0].root(committed.active_rank, &changed.visits[0].new);
    assert!(check_private_swap_relation_v1(&committed, &changed).is_err());
}

pub(crate) fn changed_statements_v1(
    s: &PrivateSwapStatementV1,
) -> Vec<(&'static str, PrivateSwapStatementV1)> {
    let mut cases = Vec::new();
    let mut add = |name, edit: fn(&mut PrivateSwapStatementV1)| {
        let mut s = s.clone();
        edit(&mut s);
        cases.push((name, s));
    };
    add("protocol", |s| s.protocol ^= 1);
    add("profile", |s| s.profile[1] ^= 1);
    add("chain id", |s| s.chain_id[0] ^= 1);
    add("pool", |s| s.pool_id[0] ^= 1);
    add("resolved configuration", |s| s.config.ladder.bin_step += 1);
    add("configuration digest", |s| s.config_digest[0] ^= 1);
    add("direction", |s| {
        s.direction = match s.direction {
            Direction::BaseIn => Direction::QuoteIn,
            Direction::QuoteIn => Direction::BaseIn,
        }
    });
    add("epoch", |s| s.old_epoch += 1);
    add("old rank", |s| s.active_rank ^= 1);
    add("old root", |s| s.old_root[0] ^= 1);
    add("new rank", |s| s.new_active_rank ^= 1);
    add("new root", |s| s.new_root[0] ^= 1);
    add("paying cm", |s| s.paying.commitment[0] ^= 1);
    add("paying memo", |s| s.paying.memo[0] ^= 1);
    add("delivering cm", |s| s.delivering.commitment[0] ^= 1);
    add("delivering memo", |s| s.delivering.memo[0] ^= 1);
    add("order cm", |s| s.order_cm[0] ^= 1);
    add("settlement intent digest", |s| s.intent_digest[0] ^= 1);
    add("expiry height", |s| s.expiry_height += 1);
    cases
}

#[test]
fn public_transcript_and_config_bind_all_fields() {
    let (s, _) = fixture_v1(Direction::BaseIn, 1);
    for (name, changed) in changed_statements_v1(&s) {
        assert!(
            changed.validate().is_err() || s.transcript_bytes() != changed.transcript_bytes(),
            "{name}"
        );
    }
    let base = s.config;
    let mutations: &[fn(&mut PrivateSwapConfigV1)] = &[
        |c| c.base.dataspace_id += 1,
        |c| c.base.lane_id += 1,
        |c| c.base.lane_incarnation[0] ^= 1,
        |c| c.base.note_pool_id[0] ^= 1,
        |c| c.base.asset_binding_commitment[0] ^= 1,
        |c| c.quote.dataspace_id += 1,
        |c| c.quote.lane_id += 1,
        |c| c.quote.lane_incarnation[0] ^= 1,
        |c| c.quote.note_pool_id[0] ^= 1,
        |c| c.quote.asset_binding_commitment[0] ^= 1,
        |c| c.ladder.base_scale += 1,
        |c| c.ladder.quote_scale += 1,
        |c| c.ladder.fee_pips += 1,
        |c| c.ladder.bin_step += 1,
        |c| c.ladder.first_bin_id += 1,
        |c| c.ladder.bin_count /= 2,
        |c| c.ladder.max_visits -= 1,
    ];
    for mutate in mutations {
        let mut changed = base;
        mutate(&mut changed);
        assert_ne!(changed.digest(&s.pool_id), s.config_digest);
    }
    let mut bad = s.clone();
    bad.new_active_rank = u32::MAX;
    assert!(bad.visit_count().is_err());
    bad.active_rank = u32::MAX;
    assert!(bad.validate().is_err());
}

#[test]
fn unequal_scales_match_oracle_and_all_air_rows_in_both_directions() {
    use crate::privacy_engines::private_swap::stark::check_trace_v1;

    let ladder = LadderConfigV1 {
        first_bin_id: -32,
        bin_count: 64,
        fee_pips: 3_871,
        bin_step: 23_117,
        base_scale: 1,
        quote_scale: 3,
        max_visits: 2,
    };
    // The first bin's price is one. A base atom buys roughly 100 quote
    // atoms, while 100 quote atoms buy roughly one base atom. In both cases
    // the small first reserve forces the inverse to round up in input atoms.
    for (direction, first_available, first_used, total_out) in [
        (Direction::BaseIn, 1_234, 13, 97_427),
        (Direction::QuoteIn, 3, 302, 9),
    ] {
        let leaves = (0..64)
            .map(|rank| {
                let available = if rank == 32 { first_available } else { 500_000 };
                let reserves = match direction {
                    Direction::BaseIn => LadderBinV1 {
                        reserve_base: 0,
                        reserve_quote: available,
                    },
                    Direction::QuoteIn => LadderBinV1 {
                        reserve_base: available,
                        reserve_quote: 0,
                    },
                };
                PrivateSwapLeafV1 {
                    reserves,
                    blind: [rank + 1; 32],
                }
            })
            .collect();
        let (statement, witness) = fixture_from_book_v1(direction, ladder, leaves, 32, 1_001);
        assert_eq!(witness.visits.len(), 2);
        let first = &witness.visits[0];
        let conversion = first
            .steps
            .iter()
            .find(|d| d.kind == DivisionKind::GrossToInputScale)
            .expect("inverse scale conversion");
        assert!(!conversion.remainder.is_zero());
        assert_eq!(conversion.result.to_u128(), Some(first_used));
        assert_eq!(witness.delivering.value(), total_out);
        assert_eq!(check_private_swap_relation_v1(&statement, &witness), Ok(()));
        assert_eq!(check_trace_v1(&statement, &witness), Ok(()));
    }
}

/// Book of 64 bins whose walk from `active_rank` trades in `visits` bins:
/// every visited bin but the last holds `small` output atoms, every other
/// bin `large`. Input-side reserves are arbitrary.
fn ladder_book_v1(
    direction: Direction,
    active_rank: u32,
    visits: usize,
    small: u128,
    large: u128,
) -> Vec<PrivateSwapLeafV1> {
    (0..64u32)
        .map(|rank| {
            let index = match direction {
                Direction::BaseIn => active_rank.checked_sub(rank),
                Direction::QuoteIn => rank.checked_sub(active_rank),
            };
            let output = if index.is_some_and(|index| (index as usize) + 1 < visits) {
                small
            } else {
                large
            };
            let reserves = match direction {
                Direction::BaseIn => LadderBinV1 {
                    reserve_base: 500,
                    reserve_quote: output,
                },
                Direction::QuoteIn => LadderBinV1 {
                    reserve_base: output,
                    reserve_quote: 500,
                },
            };
            PrivateSwapLeafV1 {
                reserves,
                blind: [rank as u8 + 1; 32],
            }
        })
        .collect()
}

/// Smallest power-of-two input whose walk trades in exactly `visits` bins.
fn walking_input_v1(
    ladder: &LadderConfigV1,
    leaves: &[PrivateSwapLeafV1],
    direction: Direction,
    active_rank: u32,
    visits: usize,
) -> u128 {
    let state = LadderStateV1 {
        active_rank,
        bins: leaves.iter().map(|leaf| leaf.reserves).collect(),
    };
    (0..127)
        .map(|k| 1u128 << k)
        .find(|&x| {
            ladder_swap_v1(ladder, &state, direction, x, 1).is_ok_and(|outcome| {
                outcome.visits.len() == visits && outcome.visits.iter().all(|v| v.used > 0)
            })
        })
        .expect("some input walks the requested bins")
}

/// Four trading visits from `active_rank` with unequal scales and a fee.
pub(crate) fn walk_fixture_v1(
    direction: Direction,
    first_bin_id: i32,
    bin_step: u32,
    active_rank: u32,
) -> (PrivateSwapStatementV1, PrivateSwapWitnessV1) {
    let ladder = LadderConfigV1 {
        first_bin_id,
        bin_count: 64,
        fee_pips: 3_000,
        bin_step,
        base_scale: 6,
        quote_scale: 2,
        max_visits: PROFILE_MAX_VISITS_V1 as u32,
    };
    let leaves = ladder_book_v1(
        direction,
        active_rank,
        PROFILE_MAX_VISITS_V1,
        1_000,
        1 << 100,
    );
    let x = walking_input_v1(
        &ladder,
        &leaves,
        direction,
        active_rank,
        PROFILE_MAX_VISITS_V1,
    );
    fixture_from_book_v1(direction, ladder, leaves, active_rank, x)
}

fn visited_ids_v1(s: &PrivateSwapStatementV1) -> Vec<i32> {
    (0..s.visit_count().expect("valid interval"))
        .map(|index| {
            s.config
                .ladder
                .bin_id(s.rank_at(index).expect("visited rank"))
        })
        .collect()
}

/// Walks that cross id 0, so one swap prices negative and positive bins.
pub(crate) fn zero_crossing_fixtures_v1()
-> Vec<(Direction, PrivateSwapStatementV1, PrivateSwapWitnessV1)> {
    [(Direction::BaseIn, -30), (Direction::QuoteIn, -34)]
        .into_iter()
        .map(|(direction, first_bin_id)| {
            let (s, w) = walk_fixture_v1(direction, first_bin_id, 2_500, 32);
            (direction, s, w)
        })
        .collect()
}

/// Swaps that start or end at the largest admissible |id| for the largest
/// and the smallest bin step (power bound 103 for step 100 000; id bound
/// 200 000 for step 1).
pub(crate) fn extreme_id_fixtures_v1() -> Vec<(i32, PrivateSwapStatementV1, PrivateSwapWitnessV1)> {
    [
        (Direction::BaseIn, -103, 100_000, 3, -103),
        (Direction::BaseIn, 40, 100_000, 63, 103),
        (Direction::QuoteIn, 40, 100_000, 60, 103),
        (Direction::QuoteIn, -103, 100_000, 0, -103),
        (Direction::BaseIn, -200_000, 1, 3, -200_000),
        (Direction::BaseIn, 199_937, 1, 63, 200_000),
        (Direction::QuoteIn, 199_937, 1, 60, 200_000),
        (Direction::QuoteIn, -200_000, 1, 0, -200_000),
    ]
    .into_iter()
    .map(
        |(direction, first_bin_id, bin_step, active_rank, extreme)| {
            let (s, w) = walk_fixture_v1(direction, first_bin_id, bin_step, active_rank);
            (extreme, s, w)
        },
    )
    .collect()
}

#[test]
fn walk_across_id_zero_prices_negative_and_positive_bins() {
    for (direction, s, w) in zero_crossing_fixtures_v1() {
        let ids = visited_ids_v1(&s);
        assert!(ids.contains(&0), "{direction:?} {ids:?}");
        assert!(ids.iter().any(|id| *id < 0) && ids.iter().any(|id| *id > 0));
        assert_eq!(w.visits.len(), PROFILE_MAX_VISITS_V1);
        // Only negative ids carry the public reciprocal-digit record.
        for (id, visit) in ids.iter().zip(&w.visits) {
            assert_eq!(
                visit.steps[0].kind == DivisionKind::BinPrice,
                *id < 0,
                "{direction:?} id {id}"
            );
        }
        assert_eq!(check_private_swap_relation_v1(&s, &w), Ok(()));
    }
}

#[test]
fn swaps_at_the_largest_admissible_ids_check_natively() {
    for (extreme, s, w) in extreme_id_fixtures_v1() {
        let ids = visited_ids_v1(&s);
        assert!(ids.contains(&extreme), "{extreme} {ids:?}");
        assert!(w.visits.iter().all(|visit| visit.old != visit.new));
        assert_eq!(check_private_swap_relation_v1(&s, &w), Ok(()), "{extreme}");
    }
}

#[test]
fn endpoint_price_above_twenty_thousand_is_refused() {
    let (s, w) = fixture_v1(Direction::BaseIn, 1);
    // The largest admissible |id| per step: 200 000 (id bound) for step 1,
    // 99 039 for 100, 9 908 for 1 000, 995 for 10 000 and 103 for 100 000.
    // Both endpoints of the 64-bin array are checked.
    for (first_bin_id, bin_step, admitted) in [
        (199_937, 1, true),
        (199_938, 1, false),
        (99_039 - 63, 100, true),
        (99_040 - 63, 100, false),
        (-9_908, 1_000, true),
        (-9_909, 1_000, false),
        (995 - 63, 10_000, true),
        (996 - 63, 10_000, false),
        (40, 100_000, true),
        (41, 100_000, false),
        (-103, 100_000, true),
        (-104, 100_000, false),
    ] {
        let mut changed = s.clone();
        changed.config.ladder.first_bin_id = first_bin_id;
        changed.config.ladder.bin_step = bin_step;
        changed.config_digest = changed.config.digest(&changed.pool_id);
        assert_eq!(
            changed.validate().is_ok(),
            admitted,
            "first id {first_bin_id}, step {bin_step}"
        );
        if !admitted {
            assert_eq!(
                check_private_swap_relation_v1(&changed, &w),
                Err(PrivateSwapRelationErrorV1::Statement)
            );
        }
    }
}

#[test]
fn order_expiry_must_equal_the_public_expiry() {
    let (s, w) = fixture_v1(Direction::QuoteIn, 2);
    let committed = w.order.expiry;
    assert_eq!(s.expiry_height, committed);
    for public in [0, committed - 1, committed, committed + 1, u64::MAX] {
        let mut changed = s.clone();
        changed.expiry_height = public;
        assert_eq!(
            check_private_swap_relation_v1(&changed, &w).is_ok(),
            public == committed,
            "public expiry {public}"
        );
    }
    // Re-committing the order to another expiry needs the same public value.
    let mut reordered = w.clone();
    reordered.order.expiry = committed + 7;
    let mut statement = s.clone();
    statement.order_cm = reordered.order.commitment();
    assert!(check_private_swap_relation_v1(&statement, &reordered).is_err());
    statement.expiry_height = committed + 7;
    assert_eq!(
        check_private_swap_relation_v1(&statement, &reordered),
        Ok(())
    );
}
