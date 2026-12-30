//! Unit, conformance and deterministic property tests.

use super::*;
use std::collections::BTreeMap;

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn big(value: u128) -> U512 {
    U512::from(value)
}

fn p10(exponent: u32) -> U512 {
    U512::checked_pow10(exponent).unwrap()
}

fn m(left: U512, right: U512) -> U512 {
    left.checked_mul(&right).unwrap()
}

/// Parse a non-negative decimal string into a quantity.
fn q(text: &str) -> Quantity {
    let (whole, fraction) = text.split_once('.').unwrap_or((text, ""));
    let digits = format!("{whole}{fraction}");
    Quantity::new(
        digits.parse().unwrap(),
        u8::try_from(fraction.len()).unwrap(),
    )
}

/// A decimal string in minor units of an asset with `scale`.
fn units(text: &str, scale: u8) -> u128 {
    quantity_to_minor_units(q(text), scale).unwrap()
}

fn config(fee_pips: u32, bin_step: u32, base_scale: u8, quote_scale: u8) -> PoolConfig {
    PoolConfig {
        fee_pips,
        bin_step,
        base_scale,
        quote_scale,
        min_reserve_base: Quantity::ZERO,
        min_reserve_quote: Quantity::ZERO,
        max_bins_per_swap: 64,
        impact_cap_bps: 0,
        bin_liquidity_cap: Quantity::ZERO,
    }
}

fn request(direction: Direction, amount_in: u128, min_out: u128, full: bool) -> SwapRequest {
    SwapRequest {
        direction,
        amount_in,
        min_out,
        require_full_fill: full,
    }
}

// ---------------------------------------------------------------------------
// Function-level unit tests
// ---------------------------------------------------------------------------

#[test]
fn contract_codes_are_stable() {
    let pairs = [
        (SwapError::InvalidFeePips, Some(2)),
        (SwapError::InvalidBinStep, Some(3)),
        (SwapError::InvalidBinId, Some(4)),
        (SwapError::InvalidMaxBinsPerSwap, Some(6)),
        (SwapError::BinCapBelowBaseFloor, Some(7)),
        (SwapError::BinCapBelowQuoteFloor, Some(8)),
        (SwapError::TooManyBins, Some(11)),
        (SwapError::BinIndexCorrupt, Some(12)),
        (SwapError::NoExecutableLiquidity, Some(13)),
        (SwapError::InsufficientInputUsed, Some(29)),
        (SwapError::PartialFill, Some(30)),
        (SwapError::Slippage, Some(31)),
        (SwapError::InvalidAmount, Some(36)),
        (SwapError::InvalidAssetPrecision, Some(40)),
        (SwapError::WrongSide, Some(43)),
        (SwapError::QuantityOutOfDomain, None),
        (SwapError::Overflow, None),
        (SwapError::OutcomeMismatch, None),
    ];
    for (error, code) in pairs {
        assert_eq!(error.contract_code(), code);
    }
    assert_eq!(
        SwapError::Slippage.to_string(),
        "Slippage (DlmmPoolError 31)"
    );
    assert_eq!(SwapError::Overflow.to_string(), "Overflow");
}

#[test]
fn quantity_helpers() {
    assert!(Quantity::ZERO.is_zero());
    assert!(!Quantity::new(1, 3).is_zero());
    assert_eq!(q("10.02"), Quantity::new(1002, 2));
    assert_eq!(
        quantity_to_minor_units(q("10.02"), 18),
        Ok(10_020_000_000_000_000_000)
    );
    assert_eq!(quantity_to_minor_units(q("10.000"), 2), Ok(1000));
    assert_eq!(
        quantity_to_minor_units(q("10.001"), 2),
        Err(SwapError::InvalidAmount)
    );
    assert_eq!(
        quantity_to_minor_units(q("1"), 29),
        Err(SwapError::InvalidAssetPrecision)
    );
    assert_eq!(
        quantity_to_minor_units(Quantity::new(1, 29), 2),
        Err(SwapError::QuantityOutOfDomain)
    );
    assert_eq!(
        quantity_to_minor_units(Quantity::new(u128::MAX, 0), 1),
        Err(SwapError::Overflow)
    );
}

#[test]
fn exact_decimal_operations() {
    let a = ExactDecimal::from_minor_units(1002, 2);
    let b = ExactDecimal::from_quantity(q("10.020"));
    assert_eq!(a.cmp_value(&b), Ordering::Equal);
    assert_ne!(a, b, "derived equality compares representations");
    assert_eq!(a.mantissa_at_scale(4), Some(big(100_200)));
    assert_eq!(a.mantissa_at_scale(1), None);
    let c = ExactDecimal::from_quantity(q("0.005"));
    assert_eq!(a.checked_sub(&c), Some(ExactDecimal::new(big(10_015), 3)));
    assert_eq!(c.checked_sub(&a), None);
    assert!(ExactDecimal::default().is_zero());
    assert_eq!(a.clone().min_value(c.clone()), c);
    assert_eq!(a.clone().min_value(b.clone()), a, "left wins a tie");
}

#[test]
fn division_witness_compute_and_verify() {
    let floor =
        DivisionWitness::compute(DivisionKind::BinPrice, Rounding::Floor, big(7), big(2)).unwrap();
    assert_eq!(
        (floor.quotient.clone(), floor.remainder.clone()),
        (big(3), big(1))
    );
    assert_eq!(floor.result, big(3));
    assert!(floor.verify());
    let ceil =
        DivisionWitness::compute(DivisionKind::BinPrice, Rounding::Ceil, big(7), big(2)).unwrap();
    assert_eq!(ceil.result, big(4));
    assert!(ceil.verify());
    let exact =
        DivisionWitness::compute(DivisionKind::BinPrice, Rounding::Ceil, big(8), big(2)).unwrap();
    assert_eq!(exact.result, big(4));
    assert!(
        DivisionWitness::compute(DivisionKind::BinPrice, Rounding::Ceil, big(8), big(0)).is_none()
    );
    let mut bad = ceil.clone();
    bad.result = big(3);
    assert!(!bad.verify());
    let mut bad = floor.clone();
    bad.remainder = big(3);
    bad.quotient = big(2);
    assert!(!bad.verify(), "remainder must be below the divisor");
    let mut bad = floor;
    bad.dividend = big(8);
    assert!(!bad.verify());
}

#[test]
fn round_to_scale_both_directions() {
    let value = ExactDecimal::from_quantity(q("4.995"));
    let (down, witness) = round_to_scale(
        DivisionKind::OutputToOutputScale,
        &value,
        2,
        Rounding::Floor,
    )
    .unwrap();
    assert_eq!(down, big(499));
    assert_eq!(witness.divisor, big(10));
    let (up, _) =
        round_to_scale(DivisionKind::GrossToInputScale, &value, 0, Rounding::Ceil).unwrap();
    assert_eq!(up, big(5));
    let (wider, witness) = round_to_scale(
        DivisionKind::GrossLimitToInputScale,
        &value,
        5,
        Rounding::Floor,
    )
    .unwrap();
    let huge = ExactDecimal::new(m(big(u128::MAX), p10(100)), 0);
    assert_eq!(
        round_to_scale(
            DivisionKind::GrossLimitToInputScale,
            &huge,
            28,
            Rounding::Floor
        ),
        Err(SwapError::Overflow)
    );
    assert_eq!(wider, big(499_500));
    assert_eq!(witness.divisor, big(1));
}

#[test]
fn direction_accessors() {
    let mut cfg = config(0, 1, 3, 5);
    cfg.min_reserve_base = q("1");
    cfg.min_reserve_quote = q("2");
    assert_eq!(Direction::BaseIn.input_scale(&cfg), 3);
    assert_eq!(Direction::BaseIn.output_scale(&cfg), 5);
    assert_eq!(Direction::QuoteIn.input_scale(&cfg), 5);
    assert_eq!(Direction::QuoteIn.output_scale(&cfg), 3);
    assert_eq!(Direction::BaseIn.output_floor(&cfg), q("2"));
    assert_eq!(Direction::QuoteIn.output_floor(&cfg), q("1"));
}

#[test]
fn config_validation_mirrors_hajimari() {
    let ok = config(3000, 1, 2, 2);
    assert_eq!(ok.validate(), Ok(()));
    let mut c = ok;
    c.fee_pips = 1_000_000;
    assert_eq!(c.validate(), Err(SwapError::InvalidFeePips));
    let mut c = ok;
    c.bin_step = 0;
    assert_eq!(c.validate(), Err(SwapError::InvalidBinStep));
    c.bin_step = 100_001;
    assert_eq!(c.validate(), Err(SwapError::InvalidBinStep));
    let mut c = ok;
    c.max_bins_per_swap = 0;
    assert_eq!(PoolState::new(c, 200_001), Err(SwapError::InvalidBinId));
    c.bin_step = 0;
    assert_eq!(PoolState::new(c, 200_001), Err(SwapError::InvalidBinId));
    c.fee_pips = 1_000_000;
    assert_eq!(PoolState::new(c, 200_001), Err(SwapError::InvalidFeePips));
    let mut c = ok;
    c.max_bins_per_swap = 0;
    assert_eq!(c.validate(), Err(SwapError::InvalidMaxBinsPerSwap));
    c.max_bins_per_swap = 65;
    assert_eq!(c.validate(), Err(SwapError::InvalidMaxBinsPerSwap));
    let mut c = ok;
    c.bin_liquidity_cap = q("5");
    c.min_reserve_base = q("5.01");
    assert_eq!(c.validate(), Err(SwapError::BinCapBelowBaseFloor));
    c.min_reserve_base = q("5");
    c.min_reserve_quote = q("6");
    assert_eq!(c.validate(), Err(SwapError::BinCapBelowQuoteFloor));
    let mut c = ok;
    c.base_scale = 29;
    assert_eq!(c.validate(), Err(SwapError::InvalidAssetPrecision));
    let mut c = ok;
    c.min_reserve_quote = Quantity::new(1, 29);
    assert_eq!(c.validate(), Err(SwapError::QuantityOutOfDomain));
}

#[test]
fn fee_multiplier_bounds() {
    assert_eq!(fee_multiplier(0), Ok((1_000_000, 1_000_000)));
    assert_eq!(fee_multiplier(3000), Ok((997_000, 1_000_000)));
    assert_eq!(fee_multiplier(999_999), Ok((1, 1_000_000)));
    assert_eq!(fee_multiplier(1_000_000), Err(SwapError::InvalidFeePips));
}

#[test]
fn price_impact_rounds_up_twice() {
    let start = bin_price(0, 1000).unwrap();
    let (bps, witnesses) = price_impact_bps(&start, &bin_price(1, 1000).unwrap()).unwrap();
    assert_eq!(bps, big(10));
    assert!(witnesses.iter().all(DivisionWitness::verify));
    let (zero, _) = price_impact_bps(&start, &start).unwrap();
    assert_eq!(zero, big(0));
    // 1 - 0.9990009990009990009990009990 = 0.000999000999...; ceil_12 gives
    // 0.000999001000, times 10^4 = 9.99001, ceil -> 10.
    let (down, witnesses) = price_impact_bps(&start, &bin_price(-1, 1000).unwrap()).unwrap();
    assert_eq!(witnesses[0].result, big(999_001_000));
    assert_eq!(down, big(10));
}

#[test]
fn fee_adjusted_and_gross_from_net() {
    // 10.07 at scale 2, fee 3000: net = 10.03979 exactly.
    let (net, witness) = fee_adjusted_amount(1007, 2, 3000).unwrap();
    assert_eq!(net, m(big(1_003_979), p10(23)));
    assert!(witness.verify());
    assert_eq!(
        fee_adjusted_amount(1, 29, 0),
        Err(SwapError::InvalidAssetPrecision)
    );
    assert_eq!(
        fee_adjusted_amount(1, 2, 1_000_000),
        Err(SwapError::InvalidFeePips)
    );
    // 5 / 0.997 = 5.01504513540621865596790371113... ceil_28
    let (gross, witness) = gross_from_net(&(m(big(5), p10(28))), 3000).unwrap();
    assert_eq!(gross, big(50_150_451_354_062_186_559_679_037_112));
    assert_eq!(witness.rounding, Rounding::Ceil);
    assert_eq!(
        gross_from_net(&big(1), 1_000_000),
        Err(SwapError::InvalidFeePips)
    );
}

#[test]
fn output_and_net_for_available() {
    let price = bin_price(1, 1000).unwrap();
    let net = m(big(997), p10(26)); // 9.97
    let (out, _) = output_from_net(&net, &price, 2, Direction::BaseIn).unwrap();
    assert_eq!(out, big(997)); // floor_2(9.97997)
    let (out, _) = output_from_net(&net, &price, 2, Direction::QuoteIn).unwrap();
    assert_eq!(out, big(996)); // floor_2(9.96003996...)
    assert_eq!(
        output_from_net(&net, &price, 29, Direction::BaseIn),
        Err(SwapError::InvalidAssetPrecision)
    );
    let available = ExactDecimal::from_minor_units(1002, 2);
    let (nn, _) = net_for_available(&available, &price, Direction::QuoteIn).unwrap();
    assert_eq!(nn, m(big(1_003_002), p10(23))); // 10.02 * 1.001 exactly
    let (nn, witness) = net_for_available(&available, &price, Direction::BaseIn).unwrap();
    assert_eq!(nn, big(100_099_900_099_900_099_900_099_900_100));
    assert_eq!(witness.rounding, Rounding::Ceil);
    let cfg = config(3000, 1, 2, 2);
    let (out, witnesses) = swap_output_from_gross(1000, &cfg, &price, Direction::BaseIn).unwrap();
    assert_eq!(out, big(997));
    assert_eq!(witnesses[0].kind, DivisionKind::NetFromGross);
    assert_eq!(witnesses[1].kind, DivisionKind::OutputFromNet);
}

/// Pool of `runtime_dlmm_tests.rs:299-320`: fee 3000, step 1, active bin `bin`,
/// impact cap 10000, zero minimum reserves, 32 bins, no cap, one seeded bin with
/// `liquidity` of both assets; the quote asset is the two-place fee asset
/// (`validation_fee/tests.rs:34`).
fn runtime_pool(base_scale: u8, bin_id: i32, liquidity: &str) -> (PoolConfig, PoolState) {
    let cfg = PoolConfig {
        fee_pips: 3000,
        bin_step: 1,
        base_scale,
        quote_scale: 2,
        min_reserve_base: Quantity::ZERO,
        min_reserve_quote: Quantity::ZERO,
        max_bins_per_swap: 32,
        impact_cap_bps: 10_000,
        bin_liquidity_cap: Quantity::ZERO,
    };
    let mut state = PoolState::new(cfg, bin_id).unwrap();
    state
        .deposit(
            1,
            bin_id,
            [units(liquidity, base_scale), units(liquidity, 2)],
            U512::ZERO,
        )
        .unwrap();
    (cfg, state)
}

#[test]
fn runtime_dlmm_vectors() {
    // (base_scale, bin, quote_input, input, liquidity, charged input, output)
    let vectors: [(u8, i32, bool, &str, &str, &str, &str); 12] = [
        (2, 1000, true, "10", "1000", "10", "9.96"),   // line 193
        (2, 1000, false, "10", "1000", "10", "9.97"),  // line 194
        (2, -1000, true, "10", "1000", "10", "9.97"),  // line 195
        (2, -1000, false, "10", "1000", "10", "9.96"), // line 196
        (2, 1000, true, "100", "10.02", "10.07", "10.02"), // line 197
        (2, 1000, false, "100", "10.02", "10.05", "10.02"), // line 198
        (18, 1000, true, "10", "1000", "10", "9.960034988318762839"), // line 201
        (18, 1000, false, "10", "1000", "10", "9.97"), // line 202
        (18, -1000, true, "10", "1000", "10", "9.979974981672098001"), // line 203
        (18, -1000, false, "10", "1000", "10", "9.96"), // line 204
        (18, 1000, true, "100", "10.02", "10.07", "10.02"), // line 205
        (
            18,
            1000,
            false,
            "100",
            "10.02",
            "10.040105329323376716",
            "10.02",
        ), // lines 206-214
    ];
    for (base_scale, bin_id, quote_input, input, liquidity, charged, expected) in vectors {
        let (cfg, mut state) = runtime_pool(base_scale, bin_id, liquidity);
        let direction = if quote_input {
            Direction::QuoteIn
        } else {
            Direction::BaseIn
        };
        let input_scale = direction.input_scale(&cfg);
        let output_scale = direction.output_scale(&cfg);
        let amount_in = units(input, input_scale);
        // Entry points of lines 366-374; `min_out` is the expected output (line 378).
        let min_out = units(expected, output_scale);
        let before = state.bin(bin_id).unwrap().clone();
        let req = request(direction, amount_in, min_out, quote_input && input == "10");
        let quote = state.quote(req).unwrap();
        let outcome = if req.direction == Direction::QuoteIn && req.require_full_fill {
            state.swap_exact_in_quote_public(amount_in, min_out)
        } else {
            state.swap(req)
        }
        .unwrap();
        assert_eq!(quote, outcome);
        let label = format!("{base_scale} {bin_id} {quote_input} {input} {liquidity}");
        assert_eq!(outcome.used, units(charged, input_scale), "{label}");
        assert_eq!(outcome.out, units(expected, output_scale), "{label}");
        let i = usize::from(direction == Direction::QuoteIn);
        let o = 1 - i;
        let after = state.bin(bin_id).unwrap();
        assert_eq!(
            add128(after.reserve[i], after.pot[i]),
            add128(
                before.reserve[i],
                m(big(outcome.used), p10(28 - u32::from(input_scale)))
            )
        );
        assert_eq!(
            before.reserve[o],
            add128(
                after.reserve[o],
                m(big(outcome.out), p10(28 - u32::from(output_scale)))
            )
        );
        assert!(
            outcome
                .fills
                .iter()
                .flat_map(|f| &f.steps)
                .all(DivisionWitness::verify)
        );
        assert_eq!(state.active_bin(), bin_id);
    }
}

fn add128(a: U512, b: U512) -> U512 {
    a.checked_add(&b).unwrap()
}

// Bit lengths at the extreme corners
// ---------------------------------------------------------------------------

fn check_bits(
    witness: &DivisionWitness,
    observed: &mut std::collections::BTreeMap<String, [u32; 3]>,
) {
    let kind = witness.kind;
    assert!(
        witness.dividend.bits() <= kind.max_dividend_bits(),
        "{kind:?} {witness:?}"
    );
    assert!(
        witness.divisor.bits() <= kind.max_divisor_bits(),
        "{kind:?} {witness:?}"
    );
    assert!(
        witness.result.bits() <= kind.max_result_bits(),
        "{kind:?} {witness:?}"
    );
    let entry = observed.entry(format!("{kind:?}")).or_default();
    entry[0] = entry[0].max(witness.dividend.bits());
    entry[1] = entry[1].max(witness.divisor.bits());
    entry[2] = entry[2].max(witness.result.bits());
}

#[test]
fn intermediate_bit_lengths_at_extreme_bounds() {
    let mut observed = std::collections::BTreeMap::new();
    let max_price = BinPrice {
        bin_id: 1,
        numerator: m(big(20_000), p10(28)),
        scale: 28,
        witness: None,
    };
    let min_price = BinPrice {
        bin_id: -1,
        numerator: big(5 * 10u128.pow(23)),
        scale: 28,
        witness: None,
    };
    for price in [&max_price, &min_price, &bin_price(-1, 1).unwrap()] {
        if let Some(w) = &price.witness {
            check_bits(w, &mut observed);
        }
    }
    for (start, current) in [(&min_price, &max_price), (&max_price, &min_price)] {
        for w in price_impact_bps(start, current).unwrap().1 {
            check_bits(&w, &mut observed);
        }
    }
    let amount = u128::MAX;
    let biggest_28 = ExactDecimal::new(m(big(amount), p10(28)), 28);
    for direction in [Direction::BaseIn, Direction::QuoteIn] {
        for price in [&max_price, &min_price] {
            for fee in [0, 999_999] {
                for (s_in, s_out) in [(0u8, 28u8), (28, 0), (0, 0), (28, 28)] {
                    let (net, w) = fee_adjusted_amount(amount, s_in, fee).unwrap();
                    check_bits(&w, &mut observed);
                    check_bits(
                        &output_from_net(&net, price, s_out, direction).unwrap().1,
                        &mut observed,
                    );
                    for avail in [
                        ExactDecimal::from_minor_units(amount, 0),
                        biggest_28.clone(),
                    ] {
                        let (nn, w) = net_for_available(&avail, price, direction).unwrap();
                        check_bits(&w, &mut observed);
                        let (gg, w) = gross_from_net(&nn, fee).unwrap();
                        check_bits(&w, &mut observed);
                        let (_, w) = round_to_scale(
                            DivisionKind::GrossToInputScale,
                            &ExactDecimal::new(gg, 28),
                            u32::from(s_in),
                            Rounding::Ceil,
                        )
                        .unwrap();
                        check_bits(&w, &mut observed);
                    }
                }
            }
        }
    }
    for kind in [
        DivisionKind::GrossLimitToInputScale,
        DivisionKind::OutputToOutputScale,
    ] {
        // The rounded value never exceeds the amount (gross limit) or the
        // reserve (output), both below 2^128 minor units at the target scale;
        // its mantissa may sit at scale 28 when a cap or minimum reserve does.
        for (value, scale) in [
            (biggest_28, 0),
            (ExactDecimal::from_minor_units(amount, 0), 0),
            (ExactDecimal::from_minor_units(amount, 28), 28),
        ] {
            check_bits(
                &round_to_scale(kind, &value, scale, Rounding::Floor)
                    .unwrap()
                    .1,
                &mut observed,
            );
        }
    }
    println!("observed maximum bit lengths [dividend, divisor, result]: {observed:?}");
}

// ---------------------------------------------------------------------------
// 3. Deterministic pseudo-random property tests
// ---------------------------------------------------------------------------

struct XorShift(u64);

impl XorShift {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    fn below(&mut self, bound: u64) -> u64 {
        self.next() % bound
    }
}

fn shares(n: u128) -> U512 {
    m(big(n), p10(28))
}

fn held(bin: &Bin, side: usize) -> U512 {
    add128(bin.reserve[side], bin.pot[side])
}

#[test]
fn geometric_price_and_invalid_exponent() {
    assert_eq!(
        bin_price(2, 100_000).unwrap().numerator_at_28(),
        m(big(121), p10(26))
    );
    assert_eq!(bin_price(104, 100_000), Err(SwapError::InvalidBinId));
    assert_eq!(bin_price(-200001, 1), Err(SwapError::InvalidBinId));
    assert_eq!(bin_price(0, 0), Err(SwapError::InvalidBinStep));
    assert_eq!(bin_price(0, 100001), Err(SwapError::InvalidBinStep));
    let neg = bin_price(-2, 100000).unwrap();
    assert_eq!(
        neg.numerator,
        m(big(100), p10(28)).div_rem(&big(121)).unwrap().0
    );
    assert!(neg.witness.unwrap().verify());
}

#[test]
fn prices_strictly_increase_at_every_valid_id() {
    for step in [1, 1000, 2500, 100_000] {
        let at_zero = bin_price(0, step).unwrap().numerator;
        let (mut lo, mut hi) = (at_zero, at_zero);
        for id in 1..=200_000 {
            let positive = bin_price(id, step);
            let negative = bin_price(-id, step);
            if positive == Err(SwapError::InvalidBinId) {
                assert_eq!(negative, Err(SwapError::InvalidBinId));
                assert_eq!(bin_price(200_000, step), Err(SwapError::InvalidBinId));
                break;
            }
            let (prev, next) = (negative.unwrap().numerator, positive.unwrap().numerator);
            assert!(prev < lo && hi < next, "step {step}, |id| {id}");
            (lo, hi) = (prev, next);
        }
    }
}

#[test]
fn indexed_bins_and_placement_are_atomic() {
    let mut pool = PoolState::new(config(0, 1, 2, 2), 0).unwrap();
    assert_eq!(
        pool.deposit(1, 1, [0, 100], U512::ZERO),
        Err(SwapError::WrongSide)
    );
    assert_eq!(
        pool.deposit(1, -1, [100, 0], U512::ZERO),
        Err(SwapError::WrongSide)
    );
    assert!(pool.bins.is_empty());
    assert_eq!(
        pool.swap_exact_in_quote_public(0, 0),
        Err(SwapError::InvalidAmount)
    );
    for i in 0..64 {
        pool.deposit(i, i as i32, [100, 0], U512::ZERO).unwrap();
    }
    assert_eq!(
        pool.deposit(64, 64, [100, 0], U512::ZERO),
        Err(SwapError::TooManyBins)
    );
    assert_eq!(
        pool.deposit(0, 1, [1, 0], U512::ZERO),
        Err(SwapError::PositionBinMismatch)
    );
    assert!(pool.placement_holds().unwrap());
}

#[test]
fn sparse_direction_impact_visits_and_last_fill() {
    for (direction, side) in [(Direction::BaseIn, -1), (Direction::QuoteIn, 1)] {
        let mut cfg = config(0, 1000, 0, 0);
        cfg.max_bins_per_swap = 2;
        let mut pool = PoolState::new(cfg, 0).unwrap();
        let mut add_bin = |n: i32| {
            let amount = if direction == Direction::BaseIn {
                [0, 10]
            } else {
                [10, 0]
            };
            pool.deposit(n as u64, n * side, amount, U512::ZERO)
                .unwrap()
        };
        add_bin(0);
        add_bin(1);
        add_bin(3);
        let req = request(direction, 30, 0, false);
        let init = pool.clone();
        let o = pool.swap(req).unwrap();
        assert_eq!((o.visited, o.active_bin_after, o.out), (2, side, 20));
        assert_eq!(
            o.fills.iter().map(|f| f.bin_id).collect::<Vec<_>>(),
            [0, side]
        );
        assert!(pool.placement_holds().unwrap());
        let mut limited = init;
        limited.config.impact_cap_bps = 8;
        let o = limited.swap(req).unwrap();
        assert_eq!((o.visited, o.active_bin_after, o.out), (2, 0, 10));
        let mut sparse = PoolState::new(limited.config, 0).unwrap();
        sparse
            .deposit(
                1,
                side,
                if side < 0 { [0, 10] } else { [10, 0] },
                U512::ZERO,
            )
            .unwrap();
        assert_eq!(sparse.swap(req), Err(SwapError::InsufficientInputUsed));
        sparse.config.impact_cap_bps = 0;
        assert_eq!(sparse.swap(req).unwrap().active_bin_after, side);
    }
}

#[test]
fn empty_bins_consume_visits_and_cap_stops_progress() {
    let mut cfg = config(0, 1, 0, 0);
    cfg.max_bins_per_swap = 1;
    cfg.bin_liquidity_cap = q("10");
    let mut pool = PoolState::new(cfg, 0).unwrap();
    pool.deposit(1, 0, [10, 0], U512::ZERO).unwrap();
    pool.deposit(2, -3, [0, 10], U512::ZERO).unwrap();
    let req = request(Direction::BaseIn, 5, 0, false);
    assert_eq!(pool.quote(req), Err(SwapError::InsufficientInputUsed));
    pool.config.max_bins_per_swap = 3;
    assert_eq!(pool.quote(req).unwrap().visited, 2);
    pool.deposit(3, 0, [0, 10], U512::ZERO).unwrap();
    assert_eq!(pool.swap(req), Err(SwapError::InsufficientInputUsed));
    pool.config.bin_liquidity_cap = q("13.5");
    let o = pool.swap(req).unwrap();
    assert_eq!((o.used, o.visited, o.active_bin_after), (3, 1, 0));
}

#[test]
fn fee_pots_credit_floor_and_redemption() {
    let mut pool = PoolState::new(config(3000, 1, 2, 2), 0).unwrap();
    let minted = pool.deposit(1, 0, [10000, 10000], U512::ZERO).unwrap();
    pool.deposit(2, 0, [10000, 10000], U512::ZERO).unwrap();
    let before = pool.bin(0).unwrap().clone();
    let o = pool
        .swap(request(Direction::BaseIn, 1000, 0, true))
        .unwrap();
    let traded = pool.bin(0).unwrap().clone();
    let fee = big(3 * 10u128.pow(26));
    assert_eq!(traded.pot, [fee, U512::ZERO]);
    assert_eq!(held(&traded, 0), add128(held(&before, 0), shares(10)));
    assert_eq!(
        add128(held(&traded, 1), m(big(o.out), p10(26))),
        held(&before, 1)
    );
    assert_eq!(pool.quote_position_fees(1), Ok([1, 0]));
    assert_eq!(pool.collect(1), Ok([1, 0]));
    let part = big(5 * 10u128.pow(25));
    assert_eq!(pool.position(1).unwrap().credit[0], part);
    let redemption = pool.remove(1, minted).unwrap();
    let after = pool.bin(0).unwrap();
    assert_eq!(after.pot[0], big(2 * 10u128.pow(26)));
    assert_eq!(
        add128(after.reserve[0], m(big(redemption[0]), p10(26))),
        traded.reserve[0]
    );
    assert_eq!(pool.quote_position_fees(1), Ok([0, 0]));
    let fractional_credit = pool.clone();
    assert_eq!(pool.collect(1), Ok([0, 0]));
    assert_eq!(pool, fractional_credit);
    assert_eq!(pool.collect(2), Ok([1, 0]));
    assert!(pool.placement_holds().unwrap());
}

#[test]
fn composition_charges_only_implicit_input_to_incumbents() {
    let mut pool = PoolState::new(config(100_000, 1, 0, 0), 0).unwrap();
    pool.deposit(1, 0, [100, 100], U512::ZERO).unwrap();
    let minted = pool.deposit(2, 0, [100, 0], U512::ZERO).unwrap();
    // Provisional shares 100, provisional claim [66,33].
    // Selling 34 base pays ceil(34/9)=4 base into the existing shares' pot.
    assert_eq!(minted, shares(96));
    assert_eq!(pool.bin(0).unwrap().pot, [shares(4), U512::ZERO]);
    assert_eq!(pool.remove(2, minted), Ok([63, 32]));
    assert_eq!(pool.collect(2), Ok([0, 0]));
    assert_eq!(pool.collect(1), Ok([4, 0]));
}

#[test]
fn nonpayable_floor_is_exhausted_and_governor_respects_placement() {
    let mut cfg = config(3000, 1000, 2, 2);
    cfg.min_reserve_quote = q("0.005");
    let mut pool = PoolState::new(cfg, 0).unwrap();
    pool.deposit(1, 0, [0, 500], U512::ZERO).unwrap();
    pool.deposit(2, -3, [0, 500], U512::ZERO).unwrap();
    assert_eq!(pool.governor_tick(-3, 1, 0), Ok(5));
    assert_eq!(pool.config.fee_pips, 0);
    assert_eq!(pool.active_bin(), 0);
    let o = pool
        .swap(request(Direction::BaseIn, 500, 0, false))
        .unwrap();
    assert_eq!(o.fills[0].out, 499);
    assert_eq!(pool.governor_tick(-3, 1, 0), Ok(2));
    assert_eq!(pool.active_bin(), -3);
    assert!(pool.placement_holds().unwrap());
    assert_eq!(pool.governor_tick(7, 1, 0), Ok(4));
}

#[test]
fn atomic_rejections_and_minimum_gross_on_equal_output() {
    let mut pool = PoolState::new(config(0, 1, 2, 0), 0).unwrap();
    pool.deposit(1, 0, [0, 1], U512::ZERO).unwrap();
    let before = pool.clone();
    assert_eq!(
        pool.swap(request(Direction::BaseIn, 199, 0, true)),
        Err(SwapError::PartialFill)
    );
    assert_eq!(
        pool.swap(request(Direction::BaseIn, 100, 2, false)),
        Err(SwapError::Slippage)
    );
    assert_eq!(pool, before);
    let o = pool
        .swap(request(Direction::BaseIn, 199, 0, false))
        .unwrap();
    assert_eq!((o.used, o.out), (100, 1));
}

#[test]
fn exact_mint_uses_unrounded_bin_values() {
    let mut pool = PoolState::new(config(0, 100_000, 28, 28), 1).unwrap();
    assert_eq!(pool.deposit(0, 1, [1, 0], U512::ZERO), Ok(U512::ONE));
    // Both deposits have values between quote ticks. The exact ratio is 100.
    assert_eq!(pool.deposit(1, 1, [100, 0], U512::ZERO), Ok(big(100)));

    let mut pool = PoolState::new(config(0, 100_000, 0, 28), 103).unwrap();
    let deposit = [u128::MAX / 2, u128::MAX / 2];
    let minted = pool.deposit(0, 103, deposit, U512::ZERO).unwrap();
    let bin = pool.bin(103).unwrap();
    let value = add128(
        m(bin.reserve[0], bin.price.numerator),
        m(bin.reserve[1], p10(28)),
    );
    assert!(minted.checked_mul(&value).is_none());
    assert_eq!(pool.deposit(1, 103, deposit, U512::ZERO), Ok(minted));
}

#[test]
fn generated_composition_preserves_value_and_swap_bound() {
    let mut rng = XorShift(0x73a3155fd56111a8);
    let mut compared = [0; 2];
    for k in 0..6000 {
        let scales = match k % 6 {
            0 => (0, 28),
            1 => (28, 0),
            2 => (rng.below(29) as u8, rng.below(29) as u8),
            _ => (rng.below(5) as u8, rng.below(5) as u8),
        };
        let id = rng.below(207) as i32 - 103;
        let cfg = config(
            1 + rng.below(990_000) as u32,
            1 + rng.below(100000) as u32,
            scales.0,
            scales.1,
        );
        let mut pool = PoolState::new(cfg, id).unwrap();
        pool.deposit(
            0,
            id,
            [1 + rng.below(50000) as u128, 1 + rng.below(50000) as u128],
            U512::ZERO,
        )
        .unwrap();
        let before = pool.bin(id).unwrap().clone();
        let side = (k % 2) as usize;
        let mut deposit = [rng.below(50000) as u128, rng.below(50000) as u128];
        if k % 3 != 0 {
            deposit[1 - side] = 0;
        }
        let Ok(minted) = pool.deposit(1, id, deposit, U512::ZERO) else {
            continue;
        };
        let after = pool.bin(id).unwrap();
        let value = |b: &Bin| add128(m(b.reserve[0], b.price.numerator), m(b.reserve[1], p10(28)));
        let before_value = value(&before);
        let gross_entitlement = m(value(after), before.supply);
        let issued = m(before_value, after.supply);
        assert!(issued <= gross_entitlement);
        // The old holders gain less than one share tick of value from rounding.
        assert!(gross_entitlement.checked_sub(&issued).unwrap() < before_value);
        let Ok(paid) = pool.remove(1, minted) else {
            continue;
        };
        for (i, dir) in [(0, Direction::BaseIn), (1, Direction::QuoteIn)] {
            if paid[1 - i] <= deposit[1 - i] {
                continue;
            }
            compared[i] += 1;
            let x = deposit[i] - paid[i];
            let (out, _) = swap_output_from_gross(x, &cfg, &before.price, dir).unwrap();
            assert!(
                big(paid[1 - i] - deposit[1 - i]) <= out,
                "{cfg:?} {id} {deposit:?} {paid:?}"
            );
        }
    }
    assert!(compared.iter().all(|n| *n >= 100));
}

#[test]
fn generated_state_machine_preserves_placement_and_custody() {
    let mut rng = XorShift(0x7242308434da9aa7);
    let mut successes = [0; 5];
    for _ in 0..32 {
        let mut cfg = config(3000, 1000, 2, 2);
        cfg.min_reserve_base = q("0.005");
        cfg.min_reserve_quote = q("0.007");
        let mut pool = PoolState::new(cfg, 0).unwrap();
        let mut vault = BTreeMap::<(i32, usize), U512>::new();
        for _ in 0..256 {
            let id = rng.below(9) as i32 - 4;
            let owner = (id + 4) as u64 * 3 + rng.below(3);
            let choice = rng.below(5) as usize;
            let before = pool.clone();
            let mut deposit = Vec::new();
            let mut debit = Vec::new();
            let success = match choice {
                0 => {
                    let amount = [
                        if id >= pool.active {
                            rng.below(500) as u128
                        } else {
                            0
                        },
                        if id <= pool.active {
                            rng.below(500) as u128
                        } else {
                            0
                        },
                    ];
                    for i in 0..2 {
                        deposit.push((id, i, amount[i]));
                    }
                    pool.deposit(owner, id, amount, U512::ZERO).is_ok()
                }
                1 => {
                    let i = rng.below(2) as usize;
                    let req = request(
                        [Direction::BaseIn, Direction::QuoteIn][i],
                        rng.below(800) as u128,
                        rng.below(5) as u128,
                        rng.below(2) == 0,
                    );
                    let quote = pool.quote(req);
                    let exec = pool.swap(req);
                    assert_eq!(quote, exec);
                    if let Ok(o) = exec {
                        for f in o.fills {
                            deposit.push((f.bin_id, i, f.gross_in));
                            debit.push((f.bin_id, 1 - i, f.out));
                        }
                        true
                    } else {
                        false
                    }
                }
                2 | 3 => {
                    let payout = if choice == 2 {
                        let shares = pool.position(owner).map_or(U512::ZERO, |p| {
                            p.shares.div_rem(&big(1 + rng.below(4) as u128)).unwrap().0
                        });
                        pool.remove(owner, shares)
                    } else {
                        let quoted = pool.quote_position_fees(owner);
                        let paid = pool.collect(owner);
                        assert_eq!(paid, quoted);
                        paid
                    };
                    if let Ok(a) = payout {
                        for i in 0..2 {
                            debit.push((id, i, a[i]));
                        }
                        true
                    } else {
                        false
                    }
                }
                _ => pool.governor_tick(id, 1, 3000).is_ok(),
            };
            if success {
                successes[choice] += 1;
                for (id, i, n) in deposit {
                    let a = vault.entry((id, i)).or_default();
                    *a = add128(*a, m(big(n), p10(26)));
                }
                for (id, i, n) in debit {
                    let a = vault.entry((id, i)).or_default();
                    *a = a.checked_sub(&m(big(n), p10(26))).unwrap();
                }
            } else {
                assert_eq!(pool, before);
            }
            assert!(pool.placement_holds().unwrap());
            for (&id, bin) in &pool.bins {
                for i in 0..2 {
                    assert_eq!(
                        held(bin, i),
                        vault.get(&(id, i)).copied().unwrap_or_default()
                    );
                    let mut owed = U512::ZERO;
                    for (&owner, position) in &pool.positions {
                        if position.bin_id == id {
                            owed = add128(owed, pool.position_state(owner).unwrap().0.credit[i]);
                        }
                    }
                    assert!(owed <= bin.pot[i]);
                }
            }
        }
    }
    assert!(successes.iter().all(|n| *n > 0), "{successes:?}");
}

#[test]
fn corrected_geometry_descending_walk() {
    let mut state = PoolState::new(config(0, 1000, 2, 2), 0).unwrap();
    state.deposit(1, -1, [0, 500], U512::ZERO).unwrap();
    state.deposit(2, 0, [0, 500], U512::ZERO).unwrap();
    assert_eq!(
        state
            .swap(request(Direction::BaseIn, 700, 0, true))
            .unwrap()
            .active_bin_after,
        -1
    );
}

#[test]
fn corrected_last_executed_bin() {
    let mut cfg = config(0, 1000, 0, 0);
    cfg.max_bins_per_swap = 1;
    let mut state = PoolState::new(cfg, 0).unwrap();
    state.deposit(1, -1, [0, 10], U512::ZERO).unwrap();
    state.deposit(2, 0, [0, 10], U512::ZERO).unwrap();
    state.deposit(3, 1, [10, 0], U512::ZERO).unwrap();
    assert_eq!(
        state
            .swap(request(Direction::BaseIn, 20, 0, false))
            .unwrap()
            .active_bin_after,
        0
    );
}

#[test]
fn corrected_full_bin_stops_walk() {
    let mut cfg = config(0, 1000, 0, 0);
    cfg.bin_liquidity_cap = q("10");
    let mut state = PoolState::new(cfg, 0).unwrap();
    state.deposit(1, -1, [0, 10], U512::ZERO).unwrap();
    state.deposit(2, 0, [10, 10], U512::ZERO).unwrap();
    assert_eq!(
        state.swap(request(Direction::BaseIn, 5, 0, false)),
        Err(SwapError::InsufficientInputUsed)
    );
}

#[test]
fn trading_fees_do_not_increase_reserves() {
    let mut state = PoolState::new(config(300_000, 1, 0, 0), 0).unwrap();
    state.deposit(0, 0, [100, 100], U512::ZERO).unwrap();
    state.swap(request(Direction::BaseIn, 10, 0, true)).unwrap();
    assert_eq!(state.bin(0).unwrap().reserve[0], shares(107));
    assert_eq!(state.bin(0).unwrap().pot[0], shares(3));
}

#[test]
fn inverse_uses_only_payable_output_above_the_floor() {
    let mut cfg = config(0, 1, 18, 2);
    cfg.min_reserve_quote = q("0.005");
    let mut state = PoolState::new(cfg, 0).unwrap();
    state.deposit(0, 0, [0, 500], U512::ZERO).unwrap();
    let o = state
        .swap(request(Direction::BaseIn, units("10", 18), 0, false))
        .unwrap();
    assert_eq!((o.used, o.out), (units("4.99", 18), 499));
}

#[test]
fn final_burn_keeps_subatom_reserves_separate_from_old_fee_claims() {
    let mut pool = PoolState::new(config(3000, 1, 2, 2), 0).unwrap();
    let lp = pool.deposit(0, 0, [1000, 1000], U512::ZERO).unwrap();
    pool.swap(request(Direction::BaseIn, 500, 0, true)).unwrap();
    assert_eq!(pool.remove(0, lp), Ok([1498, 502]));
    assert_eq!(pool.bin(0).unwrap().supply, U512::ZERO);
    assert_eq!(
        pool.bin(0).unwrap().reserve[0],
        p10(25).checked_mul(&big(5)).unwrap()
    );
    let req = request(Direction::QuoteIn, 100, 0, false);
    assert_eq!(pool.quote(req), Err(SwapError::InsufficientInputUsed));
    // Re-indexing is unnecessary and never resets the retired balance's credit.
    pool.deposit(1, 0, [0, 100], U512::ZERO).unwrap();
    assert_eq!(pool.quote_position_fees(1), Ok([0, 0]));
    assert_eq!(pool.collect(0), Ok([1, 0]));
    assert!(pool.placement_holds().unwrap());
}

#[test]
fn checked_native_custody_and_contract_cap_precedence() {
    let mut pool = PoolState::new(config(0, 1, 28, 28), 0).unwrap();
    pool.deposit(0, 0, [u128::MAX, 0], U512::ZERO).unwrap();
    let before = pool.clone();
    assert_eq!(
        pool.deposit(1, 0, [1, 0], U512::ZERO),
        Err(SwapError::Overflow)
    );
    assert_eq!(pool, before);
    let mut cfg = config(100_000, 1, 0, 0);
    cfg.bin_liquidity_cap = q("196");
    let mut pool = PoolState::new(cfg, 0).unwrap();
    pool.deposit(0, 0, [100, 100], U512::ZERO).unwrap();
    assert_eq!(pool.deposit(1, 0, [100, 0], U512::ZERO), Ok(shares(96)));
    assert_eq!(pool.bin(0).unwrap().reserve[0], shares(196));
    assert_eq!(
        pool.deposit(2, 0, [2, 0], shares(100000)),
        Err(SwapError::BaseReserveCap)
    );
}
