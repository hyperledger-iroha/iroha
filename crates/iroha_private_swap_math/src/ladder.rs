//! `LadderV1`: the conventional walk of the private swap on a dense bin array.
//!
//! Both walks use the geometric price and [`crate::trade_in_bin`] arithmetic.
//! Base input buys quote at successively lower prices. Quote input buys base
//! at successively higher prices. LadderV1 compounds fees into LP inventory.
//!
//! The pool is a dense array of `B` bins (a power of two, at most 64), rank `r`
//! holding bin id `first_bin_id + r`. There is no minimum reserve, no per-bin
//! liquidity cap and no impact cap: at most `K <= 8` visits bound the price
//! range. The walk starts at the active rank, every visited bin counts as a
//! visit even when it trades nothing, and only an exact full fill succeeds.

use crate::{
    BinArithmetic, BinPrice, Direction, DivisionWitness, ExactDecimal, INTERMEDIATE_SCALE,
    MAX_ABS_BIN_ID, MAX_BIN_STEP, MAX_SCALE, PIPS_DENOMINATOR, SwapError, U512, bin_price,
    trade_in_bin,
};

/// Maximum number of bins in a ladder.
pub const LADDER_MAX_BINS: u32 = 64;
/// Maximum number of visits of one ladder swap.
pub const LADDER_MAX_VISITS: u32 = 8;

/// Errors of a `LadderV1` swap (no contract codes: the contract has no ladder).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LadderErrorV1 {
    /// Fee, step, scale, bin count, visit bound or bin-id range out of bounds.
    InvalidConfig,
    /// The state does not hold exactly `bin_count` bins or the active rank is
    /// outside the array.
    InvalidState,
    /// `amount_in` is zero.
    ZeroAmount,
    /// Input remained at the lowest (base input) or highest (quote input) rank.
    ArrayEdge,
    /// Input remained after `max_visits` visits.
    VisitLimitExceeded,
    /// The output is below `min_out`.
    Slippage,
    /// The total output is zero.
    ZeroOutput,
    /// A `u128` reserve or total overflowed.
    Overflow,
}

impl From<SwapError> for LadderErrorV1 {
    fn from(error: SwapError) -> Self {
        match error {
            SwapError::Overflow => Self::Overflow,
            _ => Self::InvalidConfig,
        }
    }
}

impl core::fmt::Display for LadderErrorV1 {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "{self:?}")
    }
}

impl std::error::Error for LadderErrorV1 {}

/// Ladder parameters.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct LadderConfigV1 {
    /// Bin id of rank 0.
    pub first_bin_id: i32,
    /// Number of bins `B`, a power of two in `1..=64`.
    pub bin_count: u32,
    /// Fee in pips, `0..1_000_000`.
    pub fee_pips: u32,
    /// Bin step in pips, `1..=100_000`.
    pub bin_step: u32,
    /// Base asset scale, `0..=28`.
    pub base_scale: u8,
    /// Quote asset scale, `0..=28`.
    pub quote_scale: u8,
    /// Maximum visits `K`, `1..=8`.
    pub max_visits: u32,
}

impl LadderConfigV1 {
    /// Validate every bound, including that all bin ids are within `±200_000`.
    ///
    /// # Errors
    ///
    /// [`LadderErrorV1::InvalidConfig`].
    pub fn validate(&self) -> Result<(), LadderErrorV1> {
        let count_ok = self.bin_count.is_power_of_two() && self.bin_count <= LADDER_MAX_BINS;
        let visits_ok = (1..=LADDER_MAX_VISITS).contains(&self.max_visits);
        let fee_ok = self.fee_pips < PIPS_DENOMINATOR;
        let step_ok = (1..=MAX_BIN_STEP).contains(&self.bin_step);
        let scales_ok = self.base_scale <= MAX_SCALE && self.quote_scale <= MAX_SCALE;
        let limit = i64::from(MAX_ABS_BIN_ID);
        let first = i64::from(self.first_bin_id);
        let last = first + i64::from(self.bin_count) - 1;
        let ids_ok = first >= -limit && last <= limit;
        if count_ok && visits_ok && fee_ok && step_ok && scales_ok && ids_ok {
            // The geometric power is monotone in |id|. Validating the
            // furthest endpoint covers every rank, including empty bins.
            let endpoint = if first.abs() >= last.abs() {
                first
            } else {
                last
            };
            bin_price(endpoint as i32, self.bin_step)?;
            Ok(())
        } else {
            Err(LadderErrorV1::InvalidConfig)
        }
    }

    /// Bin id of `rank`.
    pub fn bin_id(&self, rank: u32) -> i32 {
        // Ranks are below 64 and validated ids fit in ±200_000.
        self.first_bin_id.saturating_add(rank.cast_signed())
    }

    fn arithmetic(&self, direction: Direction) -> BinArithmetic {
        let (input_scale, output_scale) = match direction {
            Direction::BaseIn => (self.base_scale, self.quote_scale),
            Direction::QuoteIn => (self.quote_scale, self.base_scale),
        };
        BinArithmetic {
            fee_pips: self.fee_pips,
            input_scale,
            output_scale,
            direction,
        }
    }
}

/// Reserves of one ladder bin, in minor units.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct LadderBinV1 {
    /// Base reserve.
    pub reserve_base: u128,
    /// Quote reserve.
    pub reserve_quote: u128,
}

/// Ladder state: the active rank and the reserves of every rank.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct LadderStateV1 {
    /// Active rank.
    pub active_rank: u32,
    /// Reserves by rank; exactly `bin_count` entries.
    pub bins: Vec<LadderBinV1>,
}

impl LadderStateV1 {
    /// Check the state against a configuration.
    ///
    /// # Errors
    ///
    /// [`LadderErrorV1::InvalidState`].
    pub fn validate(&self, config: &LadderConfigV1) -> Result<(), LadderErrorV1> {
        if self.bins.len() != config.bin_count as usize || self.active_rank >= config.bin_count {
            return Err(LadderErrorV1::InvalidState);
        }
        Ok(())
    }
}

/// The public constants of the divisions at one rank and direction.
///
/// Every divisor of a ladder visit is a product of these. The price is
/// `p_28 / d`; the [`DivisionWitness`]es use the equal fraction
/// `price_numerator / 10^price_scale` of [`BinPrice`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct LadderConstantsV1 {
    /// Bin id of the rank.
    pub bin_id: i32,
    /// Price numerator `P` at 28 decimals (quote per base).
    pub p_28: U512,
    /// `D = 10^28`.
    pub d: U512,
    /// `M = 10^6`.
    pub m: U512,
    /// Fee complement `h = M - fee_pips`.
    pub h: U512,
    /// `t_in = 10^(28 - s_in)`.
    pub t_in: U512,
    /// `t_out = 10^(28 - s_out)`.
    pub t_out: U512,
    /// Price numerator as used in the witnesses.
    pub price_numerator: U512,
    /// Price scale as used in the witnesses (28).
    pub price_scale: u32,
}

fn pow10(exponent: u32) -> Result<U512, LadderErrorV1> {
    U512::checked_pow10(exponent).ok_or(LadderErrorV1::Overflow)
}

/// Public constants of the divisions at `rank` for `direction`.
///
/// # Errors
///
/// [`LadderErrorV1::InvalidConfig`] for an invalid configuration or a rank
/// outside the array.
pub fn ladder_public_constants_v1(
    config: &LadderConfigV1,
    rank: u32,
    direction: Direction,
) -> Result<LadderConstantsV1, LadderErrorV1> {
    config.validate()?;
    if rank >= config.bin_count {
        return Err(LadderErrorV1::InvalidConfig);
    }
    let bin_id = config.bin_id(rank);
    let price = bin_price(bin_id, config.bin_step)?;
    let arithmetic = config.arithmetic(direction);
    Ok(LadderConstantsV1 {
        bin_id,
        p_28: price.numerator_at_28(),
        d: pow10(INTERMEDIATE_SCALE)?,
        m: U512::from(PIPS_DENOMINATOR),
        h: U512::from(PIPS_DENOMINATOR - config.fee_pips),
        t_in: pow10(INTERMEDIATE_SCALE - u32::from(arithmetic.input_scale))?,
        t_out: pow10(INTERMEDIATE_SCALE - u32::from(arithmetic.output_scale))?,
        price_numerator: price.numerator,
        price_scale: price.scale,
    })
}

/// One visit of a ladder walk.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct LadderVisitV1 {
    /// Rank.
    pub rank: u32,
    /// Bin id.
    pub bin_id: i32,
    /// Input used `U` (zero when the bin traded nothing).
    pub used: u128,
    /// Output `Y` (zero when the bin traded nothing).
    pub out: u128,
    /// Reserves before the visit.
    pub before: LadderBinV1,
    /// Reserves after the visit.
    pub after: LadderBinV1,
    /// Every division in execution order: the negative-bin price (if any),
    /// then the [`crate::trade_in_bin`] divisions.
    pub steps: Vec<DivisionWitness>,
}

/// A successful ladder swap.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct LadderOutcomeV1 {
    /// Input side.
    pub direction: Direction,
    /// Input used; always equals `amount_in`.
    pub used: u128,
    /// Total output.
    pub out: u128,
    /// Every visit in walk order.
    pub visits: Vec<LadderVisitV1>,
    /// Number of visits.
    pub visit_count: u32,
    /// Active rank after the swap: the rank of the last visit.
    pub active_rank_after: u32,
}

impl LadderOutcomeV1 {
    /// Iterate over every division witness in execution order.
    pub fn witnesses(&self) -> impl Iterator<Item = &DivisionWitness> {
        self.visits.iter().flat_map(|visit| visit.steps.iter())
    }
}

/// Execute an exact-input, exact-full-fill `LadderV1` swap without mutating
/// `state`; apply the result with [`apply_ladder_outcome_v1`].
///
/// After a visit that leaves input, the visit bound is checked before the
/// array edge.
///
/// # Errors
///
/// A [`LadderErrorV1`] for invalid inputs, an unfilled swap, slippage or
/// overflow.
pub fn ladder_swap_v1(
    config: &LadderConfigV1,
    state: &LadderStateV1,
    direction: Direction,
    amount_in: u128,
    min_out: u128,
) -> Result<LadderOutcomeV1, LadderErrorV1> {
    config.validate()?;
    state.validate(config)?;
    if amount_in == 0 {
        return Err(LadderErrorV1::ZeroAmount);
    }
    let arithmetic = config.arithmetic(direction);
    let mut rank = state.active_rank;
    let mut remaining = amount_in;
    let mut out = 0u128;
    let mut visits = Vec::new();
    loop {
        let before = state.bins[rank as usize];
        let (reserve_in, reserve_out) = match direction {
            Direction::BaseIn => (before.reserve_base, before.reserve_quote),
            Direction::QuoteIn => (before.reserve_quote, before.reserve_base),
        };
        let bin_id = config.bin_id(rank);
        let price: BinPrice = bin_price(bin_id, config.bin_step)?;
        let mut steps: Vec<DivisionWitness> = price.witness.into_iter().collect();
        let trade = trade_in_bin(
            &arithmetic,
            &price,
            &ExactDecimal::from_minor_units(reserve_out, arithmetic.output_scale),
            &ExactDecimal::from_minor_units(remaining, arithmetic.input_scale),
            &mut steps,
        )?;
        let mut after = before;
        if trade.is_trade() {
            let new_in = reserve_in
                .checked_add(trade.gross_in)
                .ok_or(LadderErrorV1::Overflow)?;
            let new_out = reserve_out
                .checked_sub(trade.out)
                .ok_or(LadderErrorV1::Overflow)?;
            after = match direction {
                Direction::BaseIn => LadderBinV1 {
                    reserve_base: new_in,
                    reserve_quote: new_out,
                },
                Direction::QuoteIn => LadderBinV1 {
                    reserve_base: new_out,
                    reserve_quote: new_in,
                },
            };
            remaining -= trade.gross_in;
            out = out.checked_add(trade.out).ok_or(LadderErrorV1::Overflow)?;
        }
        visits.push(LadderVisitV1 {
            rank,
            bin_id,
            used: if trade.is_trade() { trade.gross_in } else { 0 },
            out: if trade.is_trade() { trade.out } else { 0 },
            before,
            after,
            steps,
        });
        if remaining == 0 {
            break;
        }
        if visits.len() >= config.max_visits as usize {
            return Err(LadderErrorV1::VisitLimitExceeded);
        }
        rank = match direction {
            Direction::BaseIn => rank.checked_sub(1),
            Direction::QuoteIn => Some(rank + 1).filter(|next| *next < config.bin_count),
        }
        .ok_or(LadderErrorV1::ArrayEdge)?;
    }
    if out == 0 {
        return Err(LadderErrorV1::ZeroOutput);
    }
    if out < min_out {
        return Err(LadderErrorV1::Slippage);
    }
    Ok(LadderOutcomeV1 {
        direction,
        used: amount_in,
        out,
        visit_count: u32::try_from(visits.len()).map_err(|_| LadderErrorV1::Overflow)?,
        visits,
        active_rank_after: rank,
    })
}

/// Apply a ladder outcome to the state it was computed against.
///
/// # Errors
///
/// [`LadderErrorV1::InvalidState`] for an empty or miscounted visit list,
/// mismatched active ranks, out-of-range visits or inconsistent pre-trade reserves.
pub fn apply_ladder_outcome_v1(
    state: &LadderStateV1,
    outcome: &LadderOutcomeV1,
) -> Result<LadderStateV1, LadderErrorV1> {
    if outcome.visits.len() != outcome.visit_count as usize
        || outcome.visits.first().map(|v| v.rank) != Some(state.active_rank)
        || outcome.visits.last().map(|v| v.rank) != Some(outcome.active_rank_after)
    {
        return Err(LadderErrorV1::InvalidState);
    }
    let mut next = state.clone();
    for visit in &outcome.visits {
        let bin = next
            .bins
            .get_mut(visit.rank as usize)
            .ok_or(LadderErrorV1::InvalidState)?;
        if *bin != visit.before {
            return Err(LadderErrorV1::InvalidState);
        }
        *bin = visit.after;
    }
    next.active_rank = outcome.active_rank_after;
    Ok(next)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{PoolConfig, PoolState, Quantity, SwapRequest};

    fn ladder(
        first_bin_id: i32,
        bin_count: u32,
        fee_pips: u32,
        bin_step: u32,
        scales: (u8, u8),
        max_visits: u32,
    ) -> LadderConfigV1 {
        LadderConfigV1 {
            first_bin_id,
            bin_count,
            fee_pips,
            bin_step,
            base_scale: scales.0,
            quote_scale: scales.1,
            max_visits,
        }
    }

    fn state(active_rank: u32, reserves: &[(u128, u128)]) -> LadderStateV1 {
        LadderStateV1 {
            active_rank,
            bins: reserves
                .iter()
                .map(|(reserve_base, reserve_quote)| LadderBinV1 {
                    reserve_base: *reserve_base,
                    reserve_quote: *reserve_quote,
                })
                .collect(),
        }
    }

    fn trades(outcome: &LadderOutcomeV1) -> Vec<(u32, u128, u128)> {
        outcome
            .visits
            .iter()
            .map(|visit| (visit.rank, visit.used, visit.out))
            .collect()
    }

    fn check(outcome: &LadderOutcomeV1, amount_in: u128) {
        for w in outcome.witnesses() {
            assert!(w.verify());
            assert!(w.dividend.bits() <= w.kind.max_dividend_bits());
            assert!(w.divisor.bits() <= w.kind.max_divisor_bits());
            assert!(w.result.bits() <= w.kind.max_result_bits());
        }
        assert_eq!(
            outcome.visits.iter().map(|v| v.used).sum::<u128>(),
            amount_in
        );
        assert_eq!(
            outcome.visits.iter().map(|v| v.out).sum::<u128>(),
            outcome.out
        );
        assert_eq!(outcome.visit_count as usize, outcome.visits.len());
        assert_eq!(
            outcome.active_rank_after,
            outcome.visits.last().unwrap().rank
        );
        assert!(outcome.visits.last().unwrap().used > 0);
    }

    #[test]
    fn config_and_state_validation() {
        let ok = ladder(0, 4, 3000, 1, (2, 2), 8);
        assert_eq!(ok.validate(), Ok(()));
        assert_eq!(ok.bin_id(3), 3);
        for bad in [
            LadderConfigV1 { bin_count: 3, ..ok },
            LadderConfigV1 {
                bin_count: 128,
                ..ok
            },
            LadderConfigV1 { bin_count: 0, ..ok },
            LadderConfigV1 {
                max_visits: 0,
                ..ok
            },
            LadderConfigV1 {
                max_visits: 9,
                ..ok
            },
            LadderConfigV1 {
                fee_pips: 1_000_000,
                ..ok
            },
            LadderConfigV1 { bin_step: 0, ..ok },
            LadderConfigV1 {
                base_scale: 29,
                ..ok
            },
            LadderConfigV1 {
                first_bin_id: 199_998,
                ..ok
            },
            LadderConfigV1 {
                first_bin_id: -200_001,
                ..ok
            },
        ] {
            assert_eq!(bad.validate(), Err(LadderErrorV1::InvalidConfig), "{bad:?}");
        }
        assert_eq!(
            LadderConfigV1 {
                first_bin_id: 199_997,
                ..ok
            }
            .validate(),
            Ok(())
        );
        assert_eq!(state(0, &[(0, 0); 4]).validate(&ok), Ok(()));
        assert_eq!(
            state(4, &[(0, 0); 4]).validate(&ok),
            Err(LadderErrorV1::InvalidState)
        );
        assert_eq!(
            state(0, &[(0, 0); 3]).validate(&ok),
            Err(LadderErrorV1::InvalidState)
        );
        assert_eq!(
            LadderErrorV1::from(SwapError::Overflow),
            LadderErrorV1::Overflow
        );
        assert_eq!(
            LadderErrorV1::from(SwapError::InvalidBinStep),
            LadderErrorV1::InvalidConfig
        );
        assert_eq!(LadderErrorV1::ArrayEdge.to_string(), "ArrayEdge");
    }

    #[test]
    fn public_constants() {
        let cfg = ladder(-1, 2, 3000, 1000, (18, 2), 2);
        let negative = ladder_public_constants_v1(&cfg, 0, Direction::BaseIn).unwrap();
        assert_eq!(negative.bin_id, -1);
        assert_eq!(
            negative.p_28,
            U512::from(9_990_009_990_009_990_009_990_009_990u128)
        );
        assert_eq!(negative.d, U512::checked_pow10(28).unwrap());
        assert_eq!(negative.m, U512::from(1_000_000u32));
        assert_eq!(negative.h, U512::from(997_000u32));
        assert_eq!(negative.t_in, U512::checked_pow10(10).unwrap());
        assert_eq!(negative.t_out, U512::checked_pow10(26).unwrap());
        assert_eq!(negative.price_scale, 28);
        let positive = ladder_public_constants_v1(&cfg, 1, Direction::QuoteIn).unwrap();
        assert_eq!(positive.p_28, U512::checked_pow10(28).unwrap());
        assert_eq!(positive.t_in, U512::checked_pow10(26).unwrap());
        assert_eq!(
            (positive.price_numerator, positive.price_scale),
            (positive.d, 28)
        );
        assert_eq!(
            ladder_public_constants_v1(&cfg, 2, Direction::BaseIn),
            Err(LadderErrorV1::InvalidConfig)
        );
        // Every divisor of a visit is built from these constants.
        let st = state(1, &[(0, 1000), (0, 1000)]);
        let outcome = ladder_swap_v1(&cfg, &st, Direction::BaseIn, 15 * 10u128.pow(18), 0).unwrap();
        for visit in &outcome.visits {
            let c = ladder_public_constants_v1(&cfg, visit.rank, Direction::BaseIn).unwrap();
            let allowed = [
                c.m,
                c.h,
                U512::ONE,
                c.t_in,
                c.t_out,
                U512::from(10u32),
                c.d.checked_mul(&c.t_out).unwrap(),
                c.p_28,
            ];
            for step in &visit.steps {
                assert!(allowed.contains(&step.divisor), "{step:?}");
            }
        }
    }

    #[test]
    fn single_bin_matches_contract_walk() {
        // Full-fill vectors of runtime_dlmm_tests.rs:193-204 (one bin suffices).
        let vectors: [(u8, i32, Direction, &str, &str); 8] = [
            (2, 1000, Direction::QuoteIn, "10", "9.96"),
            (2, 1000, Direction::BaseIn, "10", "9.97"),
            (2, -1000, Direction::QuoteIn, "10", "9.97"),
            (2, -1000, Direction::BaseIn, "10", "9.96"),
            (18, 1000, Direction::QuoteIn, "10", "9.960034988318762839"),
            (18, 1000, Direction::BaseIn, "10", "9.97"),
            (18, -1000, Direction::QuoteIn, "10", "9.979974981672098001"),
            (18, -1000, Direction::BaseIn, "10", "9.96"),
        ];
        let units = |text: &str, scale: u8| {
            let (whole, fraction) = text.split_once('.').unwrap_or((text, ""));
            let digits: u128 = format!("{whole}{fraction}").parse().unwrap();
            digits * 10u128.pow(u32::from(scale) - fraction.len() as u32)
        };
        for (base_scale, bin_id, direction, input, expected) in vectors {
            let cfg = ladder(bin_id, 1, 3000, 1, (base_scale, 2), 1);
            let reserves = (units("1000", base_scale), units("1000", 2));
            let st = state(0, &[reserves]);
            let (s_in, s_out) = match direction {
                Direction::BaseIn => (base_scale, 2),
                Direction::QuoteIn => (2, base_scale),
            };
            let amount = units(input, s_in);
            let outcome = ladder_swap_v1(&cfg, &st, direction, amount, 0).unwrap();
            assert_eq!(outcome.out, units(expected, s_out));
            check(&outcome, amount);
            let contract_cfg = PoolConfig {
                fee_pips: 3000,
                bin_step: 1,
                base_scale,
                quote_scale: 2,
                min_reserve_base: Quantity::ZERO,
                min_reserve_quote: Quantity::ZERO,
                max_bins_per_swap: 32,
                impact_cap_bps: 0,
                bin_liquidity_cap: Quantity::ZERO,
            };
            let mut pool = PoolState::new(contract_cfg, bin_id).unwrap();
            pool.deposit(1, bin_id, [reserves.0, reserves.1], U512::ZERO)
                .unwrap();
            let contract = pool
                .swap(SwapRequest {
                    direction,
                    amount_in: amount,
                    min_out: 0,
                    require_full_fill: true,
                })
                .unwrap();
            assert_eq!((outcome.used, outcome.out), (contract.used, contract.out));
            let offset = usize::from(bin_id < 0);
            assert_eq!(outcome.visits[0].steps[offset..], contract.fills[0].steps);
        }
    }

    #[test]
    fn base_input_two_and_four_bins() {
        // Step 0.1%, fee 0, whole units, quote reserve 10 per bin.
        let cfg = ladder(0, 2, 0, 1000, (0, 0), 8);
        let st = state(1, &[(0, 10), (0, 10)]);
        // Rank 1 (p = 1.001): F(15) = 15 > 10 -> gross ceil(ceil_28(10/1.001)) = 10,
        // Y = floor(10.01) = 10. Rank 0 (p = 1): Y = 5.
        let o = ladder_swap_v1(&cfg, &st, Direction::BaseIn, 15, 0).unwrap();
        assert_eq!(trades(&o), vec![(1, 10, 10), (0, 5, 5)]);
        assert_eq!((o.out, o.active_rank_after), (15, 0));
        check(&o, 15);
        let after = apply_ladder_outcome_v1(&st, &o).unwrap();
        assert_eq!(after, state(0, &[(5, 5), (10, 0)]));
        // Ids -2..=1, active rank 3 (id 1). Rank 1 (id -1, p = 0.99900099...):
        // F(15) = 14 > 10 -> 10/p = 10.01000...01 -> gross 11, Y = floor(10.989) = 10.
        // Rank 0 (id -2, p = 0.998003992...): Y = floor(3.992) = 3.
        let cfg = ladder(-2, 4, 0, 1000, (0, 0), 8);
        let st = state(3, &[(0, 10); 4]);
        let o = ladder_swap_v1(&cfg, &st, Direction::BaseIn, 35, 0).unwrap();
        assert_eq!(
            trades(&o),
            vec![(3, 10, 10), (2, 10, 10), (1, 11, 10), (0, 4, 3)]
        );
        assert_eq!(o.out, 33);
        check(&o, 35);
    }

    #[test]
    fn quote_input_two_and_four_bins() {
        let cfg = ladder(0, 2, 0, 1000, (0, 0), 8);
        let st = state(0, &[(10, 0), (10, 0)]);
        // Rank 0 (p = 1): gross 10, Y = 10. Rank 1 (p = 1.001): floor(5/1.001) = 4.
        let o = ladder_swap_v1(&cfg, &st, Direction::QuoteIn, 15, 0).unwrap();
        assert_eq!(trades(&o), vec![(0, 10, 10), (1, 5, 4)]);
        assert_eq!((o.out, o.active_rank_after), (14, 1));
        check(&o, 15);
        // Ids -2..=1 from rank 0: ids -2, -1, 0 each give 10 for 10
        // (nn = 10p exact, gross ceil 10, floor(10/p) = 10), id 1 gives floor(5/1.001) = 4.
        let cfg = ladder(-2, 4, 0, 1000, (0, 0), 8);
        let st = state(0, &[(10, 0); 4]);
        let o = ladder_swap_v1(&cfg, &st, Direction::QuoteIn, 35, 0).unwrap();
        assert_eq!(
            trades(&o),
            vec![(0, 10, 10), (1, 10, 10), (2, 10, 10), (3, 5, 4)]
        );
        assert_eq!((o.out, o.active_rank_after), (34, 3));
        check(&o, 35);
    }

    #[test]
    fn each_next_bin_is_worse_for_the_taker() {
        let cfg = ladder(-4, 8, 3000, 2500, (2, 6), 8);
        let rich = state(4, &[(1_000, 1_000_000); 8]);
        for (direction, amount) in [(Direction::BaseIn, 350), (Direction::QuoteIn, 25_000_000)] {
            let o = ladder_swap_v1(&cfg, &rich, direction, amount, 0).unwrap();
            assert!(o.visits.len() > 2, "{direction:?}");
            let prices: Vec<U512> = o
                .visits
                .iter()
                .map(|v| bin_price(v.bin_id, cfg.bin_step).unwrap().numerator_at_28())
                .collect();
            for pair in prices.windows(2) {
                match direction {
                    // Quote per base received falls: non-increasing.
                    Direction::BaseIn => assert!(pair[1] <= pair[0]),
                    // Quote per base paid rises: non-decreasing.
                    Direction::QuoteIn => assert!(pair[1] >= pair[0]),
                }
            }
        }
    }

    #[test]
    fn empty_bins_consume_visits() {
        let st = state(3, &[(0, 0), (0, 10), (0, 0), (0, 0)]);
        let cfg = ladder(0, 4, 0, 1000, (0, 0), 2);
        assert_eq!(
            ladder_swap_v1(&cfg, &st, Direction::BaseIn, 5, 0),
            Err(LadderErrorV1::VisitLimitExceeded)
        );
        let cfg = ladder(0, 4, 0, 1000, (0, 0), 3);
        let o = ladder_swap_v1(&cfg, &st, Direction::BaseIn, 5, 0).unwrap();
        assert_eq!(trades(&o), vec![(3, 0, 0), (2, 0, 0), (1, 5, 5)]);
        assert_eq!(o.visits[0].before, o.visits[0].after);
        assert_eq!(o.active_rank_after, 1);
        check(&o, 5);
        // An output that rounds to zero is also an empty visit: 0.5 base buys
        // 0 whole quote at rank 1, then rank 0 cannot complete either.
        let cfg = ladder(0, 2, 0, 1000, (2, 0), 8);
        let st = state(1, &[(0, 10), (0, 10)]);
        assert_eq!(
            ladder_swap_v1(&cfg, &st, Direction::BaseIn, 50, 0),
            Err(LadderErrorV1::ArrayEdge)
        );
    }

    #[test]
    fn edge_limit_slippage_and_zero() {
        let cfg = ladder(0, 2, 0, 1000, (0, 0), 8);
        let st = state(0, &[(10, 10), (10, 10)]);
        assert_eq!(
            ladder_swap_v1(&cfg, &st, Direction::BaseIn, 11, 0),
            Err(LadderErrorV1::ArrayEdge)
        );
        let top = state(1, &[(10, 10), (10, 10)]);
        assert_eq!(
            ladder_swap_v1(&cfg, &top, Direction::QuoteIn, 12, 0),
            Err(LadderErrorV1::ArrayEdge)
        );
        let one = ladder(0, 2, 0, 1000, (0, 0), 1);
        assert_eq!(
            ladder_swap_v1(&one, &top, Direction::BaseIn, 11, 0),
            Err(LadderErrorV1::VisitLimitExceeded)
        );
        assert_eq!(
            ladder_swap_v1(&cfg, &st, Direction::BaseIn, 10, 11),
            Err(LadderErrorV1::Slippage)
        );
        assert_eq!(
            ladder_swap_v1(&cfg, &st, Direction::BaseIn, 0, 0),
            Err(LadderErrorV1::ZeroAmount)
        );
        assert_eq!(
            ladder_swap_v1(&cfg, &state(2, &[(0, 0); 2]), Direction::BaseIn, 1, 0),
            Err(LadderErrorV1::InvalidState)
        );
    }

    #[test]
    fn apply_rejects_mismatched_state() {
        let cfg = ladder(0, 2, 0, 1000, (0, 0), 8);
        let st = state(1, &[(0, 10), (0, 10)]);
        let o = ladder_swap_v1(&cfg, &st, Direction::BaseIn, 15, 0).unwrap();
        let other = state(1, &[(0, 10), (0, 11)]);
        assert_eq!(
            apply_ladder_outcome_v1(&other, &o),
            Err(LadderErrorV1::InvalidState)
        );
        let mut bad = o;
        bad.active_rank_after = 5;
        assert_eq!(
            apply_ladder_outcome_v1(&st, &bad),
            Err(LadderErrorV1::InvalidState)
        );
    }

    #[test]
    fn apply_validates_visit_endpoints_and_count() {
        let cfg = ladder(0, 2, 0, 1000, (0, 0), 2);
        let st = state(1, &[(0, 10), (0, 10)]);
        let outcome = ladder_swap_v1(&cfg, &st, Direction::BaseIn, 15, 0).unwrap();
        let mut mismatched_start = st.clone();
        mismatched_start.active_rank = 0;
        let mut mismatched_end = outcome.clone();
        mismatched_end.active_rank_after = 1;
        let mut empty = outcome.clone();
        empty.visit_count = 0;
        empty.visits.clear();
        let mut mismatched_count = outcome.clone();
        mismatched_count.visit_count -= 1;
        for (source, result) in [
            (&mismatched_start, &outcome),
            (&st, &mismatched_end),
            (&st, &empty),
            (&st, &mismatched_count),
        ] {
            assert_eq!(
                apply_ladder_outcome_v1(source, result).err(),
                Some(LadderErrorV1::InvalidState)
            );
        }
        assert_eq!(
            apply_ladder_outcome_v1(&st, &outcome).unwrap().active_rank,
            0
        );
    }

    struct XorShift(u64);

    impl XorShift {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }

        fn below(&mut self, bound: u64) -> u64 {
            self.next() % bound
        }

        fn bits(&mut self, max_bits: u32) -> u128 {
            let bits = self.below(u64::from(max_bits) + 1) as u32;
            let raw = (u128::from(self.next()) << 64) | u128::from(self.next());
            match bits {
                0 => 0,
                128.. => raw,
                _ => raw & ((1u128 << bits) - 1),
            }
        }
    }

    #[test]
    fn property_random_ladder_swaps() {
        let mut rng = XorShift(0x2545_F491_4F6C_DD1D);
        let mut successes = 0u32;
        for _ in 0..12_000 {
            let bin_count = 1u32 << rng.below(7);
            let first = rng.below(100).cast_signed() - 75;
            let cfg = LadderConfigV1 {
                first_bin_id: i32::try_from(first).unwrap(),
                bin_count,
                fee_pips: match rng.below(3) {
                    0 => 0,
                    1 => 3000,
                    _ => rng.below(1_000_000) as u32,
                },
                bin_step: 1 + rng.below(100_000) as u32,
                base_scale: rng.below(29) as u8,
                quote_scale: rng.below(29) as u8,
                max_visits: 1 + rng.below(8) as u32,
            };
            let reserve_bits = 1 + rng.below(128) as u32;
            let st = LadderStateV1 {
                active_rank: rng.below(u64::from(bin_count)) as u32,
                bins: (0..bin_count)
                    .map(|_| LadderBinV1 {
                        reserve_base: rng.bits(reserve_bits),
                        reserve_quote: rng.bits(reserve_bits),
                    })
                    .collect(),
            };
            let direction = if rng.below(2) == 0 {
                Direction::BaseIn
            } else {
                Direction::QuoteIn
            };
            let amount = rng.bits(reserve_bits + 8);
            let min_out = if rng.below(4) == 0 { rng.bits(64) } else { 0 };
            match ladder_swap_v1(&cfg, &st, direction, amount, min_out) {
                Ok(o) => {
                    successes += 1;
                    check(&o, amount);
                    assert!(o.out >= min_out && o.out > 0);
                    assert!(o.visit_count <= cfg.max_visits);
                    for visit in &o.visits {
                        let (b, a) = (visit.before, visit.after);
                        let (din, dout) = match direction {
                            Direction::BaseIn => (
                                (b.reserve_base, a.reserve_base),
                                (b.reserve_quote, a.reserve_quote),
                            ),
                            Direction::QuoteIn => (
                                (b.reserve_quote, a.reserve_quote),
                                (b.reserve_base, a.reserve_base),
                            ),
                        };
                        assert_eq!(din.1, din.0 + visit.used);
                        assert_eq!(dout.1 + visit.out, dout.0);
                    }
                    let after = apply_ladder_outcome_v1(&st, &o).unwrap();
                    assert_eq!(after.active_rank, o.active_rank_after);
                }
                Err(error) => assert!(
                    matches!(
                        error,
                        LadderErrorV1::ArrayEdge
                            | LadderErrorV1::VisitLimitExceeded
                            | LadderErrorV1::Slippage
                            | LadderErrorV1::ZeroAmount
                            | LadderErrorV1::Overflow
                    ),
                    "{error:?}"
                ),
            }
        }
        assert!(
            successes > 1_000,
            "only {successes} successful ladder swaps"
        );
    }
}
