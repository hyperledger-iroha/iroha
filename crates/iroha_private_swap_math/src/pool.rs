//! Sparse transparent book, LP positions, and atomic ledger deltas.

use std::collections::BTreeMap;

use super::*;

const D: U512 = U512::from_u128(10u128.pow(28));

fn add(a: U512, b: U512) -> Result<U512, SwapError> {
    overflow(a.checked_add(&b))
}
fn sub(a: U512, b: U512) -> Result<U512, SwapError> {
    overflow(a.checked_sub(&b))
}
fn ratio(a: U512, b: U512, c: U512, mode: Rounding) -> Result<U512, SwapError> {
    let (q, rem) = overflow(mul(&a, &b)?.div_rem(&c))?;
    if mode == Rounding::Ceil && !rem.is_zero() {
        add(q, U512::ONE)
    } else {
        Ok(q)
    }
}
fn scale28(quantity: Quantity) -> Result<U512, SwapError> {
    overflow(ExactDecimal::from_quantity(quantity).mantissa_at_scale(28))
}
fn tick(scale: u8) -> U512 {
    U512::from_u128(10u128.pow(28 - u32::from(scale)))
}
fn atoms(amount: U512, quantum: U512) -> Result<u128, SwapError> {
    to_u128(&overflow(amount.div_rem(&quantum))?.0)
}

/// Financial state of one indexed bin. The arrays are [base, quote], all at scale 28.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bin {
    /// Price fixed at indexing.
    pub price: BinPrice,
    /// Tradable reserve, including sub-atom residues.
    pub reserve: [U512; 2],
    /// Unpaid fees in custody.
    pub pot: [U512; 2],
    /// LP share supply.
    pub supply: U512,
    /// Cumulative fee per share, rounded down at each distribution.
    pub growth: [U512; 2],
}

impl Bin {
    fn empty(price: BinPrice) -> Self {
        Self {
            price,
            reserve: [U512::ZERO; 2],
            pot: [U512::ZERO; 2],
            supply: U512::ZERO,
            growth: [U512::ZERO; 2],
        }
    }

    fn check_custody(&self, side: usize, quantum: U512) -> Result<(), SwapError> {
        // All external movements are whole atoms. The two accounting buckets
        // may carry complementary fractions after the same trade.
        let (native, fraction) =
            overflow(add(self.reserve[side], self.pot[side])?.div_rem(&quantum))?;
        if !fraction.is_zero() {
            return Err(SwapError::OutcomeMismatch);
        }
        to_u128(&native).map(|_| ())
    }

    fn credit_fee(&mut self, side: usize, fee: U512) -> Result<(), SwapError> {
        if fee.is_zero() {
            return Ok(());
        }
        self.pot[side] = add(self.pot[side], fee)?;
        self.growth[side] = add(
            self.growth[side],
            ratio(fee, D, self.supply, Rounding::Floor)?,
        )?;
        Ok(())
    }

    fn mint(&self, deposit: [U512; 2]) -> Result<U512, SwapError> {
        // These are exact quote values times 10^56. Both terms carry the
        // same denominator, which cancels in the proportional mint.
        let value = |amount: [U512; 2]| {
            add(
                mul(&amount[0], &self.price.numerator)?,
                mul(&amount[1], &D)?,
            )
        };
        let deposited = value(deposit)?;
        let minted = if self.supply.is_zero() {
            overflow(deposited.div_rem(&D))?.0
        } else {
            let total = value(self.reserve)?;
            // Split S = whole*D + fraction. If whole*v = q*V + r,
            // floor(S*v/V) = q*D + floor((r*D + fraction*v)/V).
            // Even for u128::MAX native atoms, whole*v fits in 474 bits;
            // the unsplit product can exceed the model's 512-bit workspace.
            let (whole, fraction) = overflow(self.supply.div_rem(&D))?;
            let (q, r) = overflow(mul(&whole, &deposited)?.div_rem(&total))?;
            let tail = add(mul(&r, &D)?, mul(&fraction, &deposited)?)?;
            add(mul(&q, &D)?, overflow(tail.div_rem(&total))?.0)?
        };
        if minted.is_zero() {
            return Err(SwapError::ZeroLiquidity);
        }
        Ok(minted)
    }

    fn available(&self, side: usize, config: &PoolConfig) -> Result<u128, SwapError> {
        let floor = [config.min_reserve_base, config.min_reserve_quote][side];
        let reserve = self.reserve[side]
            .checked_sub(&scale28(floor)?)
            .unwrap_or_default();
        atoms(reserve, tick([config.base_scale, config.quote_scale][side]))
    }
}

/// Share balance and accrued fees. The model's position id represents an authenticated owner.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Position {
    /// The bin to which this position is bound.
    pub bin_id: i32,
    /// Shares in scale-28 units.
    pub shares: U512,
    /// Earned, uncollected fees in scale-28 units.
    pub credit: [U512; 2],
    debt: [U512; 2],
}

impl Position {
    fn payable(&self, config: &PoolConfig) -> Result<[u128; 2], SwapError> {
        Ok([
            atoms(self.credit[0], tick(config.base_scale))?,
            atoms(self.credit[1], tick(config.quote_scale))?,
        ])
    }

    fn accrue(&mut self, bin: &Bin) -> Result<(), SwapError> {
        for i in 0..2 {
            let growth = sub(bin.growth[i], self.debt[i])?;
            self.credit[i] = add(
                self.credit[i],
                ratio(self.shares, growth, D, Rounding::Floor)?,
            )?;
        }
        self.debt = bin.growth;
        Ok(())
    }
}

/// Exact-input selector arguments, expressed in input/output asset atoms.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SwapRequest {
    /// Input asset.
    pub direction: Direction,
    /// Maximum gross input.
    pub amount_in: u128,
    /// Minimum total output.
    pub min_out: u128,
    /// Require the entire input to trade.
    pub require_full_fill: bool,
}

/// A successful fill and its shared arithmetic trace.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BinFill {
    /// Indexed id in which a trade occurred.
    pub bin_id: i32,
    /// Gross input in native asset atoms.
    pub gross_in: u128,
    /// Output in native asset atoms.
    pub out: u128,
    /// Input fee diverted from the reserve, at scale 28.
    pub fee_paid: U512,
    /// Single-bin arithmetic divisions.
    pub steps: Vec<DivisionWitness>,
}

/// Executable quote and post-swap active id.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SwapOutcome {
    /// Gross input debited.
    pub used: u128,
    /// Output paid.
    pub out: u128,
    /// Every actual trade in execution order.
    pub fills: Vec<BinFill>,
    /// Number of indexed bins examined, including empty and impact-blocked bins.
    pub visited: usize,
    /// The last bin where a trade executed.
    pub active_bin_after: i32,
}

/// Transparent DLMM state. Failed transitions leave the previous state intact.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PoolState {
    pub(super) config: PoolConfig,
    pub(super) active: i32,
    active_price: BinPrice,
    pub(super) bins: BTreeMap<i32, Bin>,
    pub(super) positions: BTreeMap<u64, Position>,
}

impl PoolState {
    /// Initialize an empty book relative to the specified active bin.
    pub fn new(config: PoolConfig, active: i32) -> Result<Self, SwapError> {
        let active_price = config.validate_at(active)?;
        Ok(Self {
            config,
            active,
            active_price,
            bins: BTreeMap::new(),
            positions: BTreeMap::new(),
        })
    }
    /// Current price pointer.
    pub fn active_bin(&self) -> i32 {
        self.active
    }
    /// Indexed bin by id.
    pub fn bin(&self, id: i32) -> Option<&Bin> {
        self.bins.get(&id)
    }
    /// LP position by authenticated id.
    pub fn position(&self, id: u64) -> Option<&Position> {
        self.positions.get(&id)
    }
    /// Placement invariant relative to payable output above each floor.
    pub fn placement_holds(&self) -> Result<bool, SwapError> {
        for (&id, bin) in &self.bins {
            if id < self.active && bin.available(0, &self.config)? > 0
                || id > self.active && bin.available(1, &self.config)? > 0
            {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Add native asset atoms to one LP position. Returns the net minted shares.
    pub fn deposit(
        &mut self,
        position_id: u64,
        bin_id: i32,
        amounts: [u128; 2],
        min_shares: U512,
    ) -> Result<U512, SwapError> {
        let mut bin = match self.bins.get(&bin_id) {
            Some(bin) => *bin,
            None => {
                if self.bins.len() >= MAX_INDEXED_BINS {
                    return Err(SwapError::TooManyBins);
                }
                Bin::empty(bin_price(bin_id, self.config.bin_step)?)
            }
        };
        if bin_id < self.active && amounts[0] > 0 || bin_id > self.active && amounts[1] > 0 {
            return Err(SwapError::WrongSide);
        }
        let ticks = [tick(self.config.base_scale), tick(self.config.quote_scale)];
        let mut net = [
            mul(&num(amounts[0]), &ticks[0])?,
            mul(&num(amounts[1]), &ticks[1])?,
        ];
        let mut minted = bin.mint(net)?;
        if !bin.supply.is_zero() && self.config.fee_pips > 0 {
            let provisional_supply = add(bin.supply, minted)?;
            let mut claim = [0; 2];
            for i in 0..2 {
                let reserve = add(bin.reserve[i], net[i])?;
                claim[i] = atoms(
                    ratio(reserve, minted, provisional_supply, Rounding::Floor)?,
                    ticks[i],
                )?;
            }
            let side = if claim[0] > amounts[0] {
                Some(1)
            } else if claim[1] > amounts[1] {
                Some(0)
            } else {
                None
            };
            if let Some(i) = side {
                let x = amounts[i]
                    .checked_sub(claim[i])
                    .ok_or(SwapError::OutcomeMismatch)?;
                let fee_pips = self.config.fee_pips;
                let fee_atoms = ratio(
                    num(x),
                    num(fee_pips),
                    num(PIPS_DENOMINATOR - fee_pips),
                    Rounding::Ceil,
                )?
                .min(num(amounts[i]));
                let fee = mul(&fee_atoms, &ticks[i])?;
                net[i] = sub(net[i], fee)?;
                bin.credit_fee(i, fee)?;
                minted = bin.mint(net)?;
            }
        }
        let cap = scale28(self.config.bin_liquidity_cap)?;
        for i in 0..2 {
            bin.reserve[i] = add(bin.reserve[i], net[i])?;
            if !cap.is_zero() && bin.reserve[i] > cap {
                return Err([SwapError::BaseReserveCap, SwapError::QuoteReserveCap][i]);
            }
            bin.check_custody(i, ticks[i])?;
        }
        if minted < min_shares {
            return Err(SwapError::InsufficientSharesOut);
        }
        let mut position = self
            .positions
            .get(&position_id)
            .cloned()
            .unwrap_or(Position {
                bin_id,
                shares: U512::ZERO,
                credit: [U512::ZERO; 2],
                debt: bin.growth,
            });
        if position.bin_id != bin_id {
            return Err(SwapError::PositionBinMismatch);
        }
        position.accrue(&bin)?;
        bin.supply = add(bin.supply, minted)?;
        position.shares = add(position.shares, minted)?;
        self.bins.insert(bin_id, bin);
        self.positions.insert(position_id, position);
        Ok(minted)
    }

    pub(super) fn position_state(&self, id: u64) -> Result<(Position, Bin), SwapError> {
        let mut position = self
            .positions
            .get(&id)
            .copied()
            .ok_or(SwapError::PositionNotFound)?;
        let bin = self.bins[&position.bin_id];
        position.accrue(&bin)?;
        Ok((position, bin))
    }

    /// Redeem shares from tradable reserves, preserving fee credits.
    pub fn remove(&mut self, position_id: u64, shares: U512) -> Result<[u128; 2], SwapError> {
        let (mut position, mut bin) = self.position_state(position_id)?;
        if shares.is_zero() {
            return Err(SwapError::InvalidShares);
        }
        if shares > position.shares {
            return Err(SwapError::InsufficientPositionShares);
        }
        let ticks = [tick(self.config.base_scale), tick(self.config.quote_scale)];
        let mut payout = [0; 2];
        for i in 0..2 {
            payout[i] = atoms(
                ratio(bin.reserve[i], shares, bin.supply, Rounding::Floor)?,
                ticks[i],
            )?;
            bin.reserve[i] = sub(bin.reserve[i], mul(&num(payout[i]), &ticks[i])?)?;
        }
        if payout == [0; 2] {
            return Err(SwapError::ZeroRemoval);
        }
        bin.supply = sub(bin.supply, shares)?;
        position.shares = sub(position.shares, shares)?;
        self.bins.insert(position.bin_id, bin);
        self.positions.insert(position_id, position);
        Ok(payout)
    }

    /// Quote both accrued fee claims in payable asset atoms.
    pub fn quote_position_fees(&self, position_id: u64) -> Result<[u128; 2], SwapError> {
        self.position_state(position_id)?.0.payable(&self.config)
    }

    /// Collect the payable part of both position claims from their own bin's pots.
    pub fn collect(&mut self, position_id: u64) -> Result<[u128; 2], SwapError> {
        let (mut position, mut bin) = self.position_state(position_id)?;
        let ticks = [tick(self.config.base_scale), tick(self.config.quote_scale)];
        let payout = position.payable(&self.config)?;
        if payout == [0; 2] {
            return Ok(payout);
        }
        for i in 0..2 {
            let debit = mul(&num(payout[i]), &ticks[i])?;
            bin.pot[i] = sub(bin.pot[i], debit)?;
            position.credit[i] = sub(position.credit[i], debit)?;
        }
        self.bins.insert(position.bin_id, bin);
        self.positions.insert(position_id, position);
        Ok(payout)
    }

    /// Quote an exact-input request along the identical execution path.
    pub fn quote(&self, request: SwapRequest) -> Result<SwapOutcome, SwapError> {
        self.clone().execute(request)
    }

    /// Execute the positive, full-fill quote-input public selector.
    pub fn swap_exact_in_quote_public(
        &mut self,
        amount_in: u128,
        min_out: u128,
    ) -> Result<SwapOutcome, SwapError> {
        if amount_in == 0 {
            return Err(SwapError::InvalidAmount);
        }
        self.swap(SwapRequest {
            direction: Direction::QuoteIn,
            amount_in,
            min_out,
            require_full_fill: true,
        })
    }

    /// Execute an exact-input request atomically and return its payable amounts.
    pub fn swap(&mut self, request: SwapRequest) -> Result<SwapOutcome, SwapError> {
        let mut next = self.clone();
        let outcome = next.execute(request)?;
        *self = next;
        Ok(outcome)
    }

    fn execute(&mut self, request: SwapRequest) -> Result<SwapOutcome, SwapError> {
        let direction = request.direction;
        let i = usize::from(direction == Direction::QuoteIn);
        let o = 1 - i;
        let input_scale = direction.input_scale(&self.config);
        let output_scale = direction.output_scale(&self.config);
        let arithmetic = BinArithmetic {
            input_scale,
            output_scale,
            direction,
            fee_pips: self.config.fee_pips,
        };
        let cap = scale28(self.config.bin_liquidity_cap)?;
        let bound = self.config.max_bins_per_swap as usize;
        let ids: Vec<i32> = if i == 0 {
            self.bins
                .range(..=self.active)
                .rev()
                .take(bound)
                .map(|(&id, _)| id)
                .collect()
        } else {
            self.bins
                .range(self.active..)
                .take(bound)
                .map(|(&id, _)| id)
                .collect()
        };
        if ids.is_empty() {
            return Err(SwapError::NoExecutableLiquidity);
        }
        let start_price = self.active_price;
        let mut result = SwapOutcome {
            used: 0,
            out: 0,
            visited: 0,
            active_bin_after: self.active,
            fills: Vec::new(),
        };
        for id in ids {
            let remaining = request.amount_in - result.used;
            if remaining == 0 {
                break;
            }
            result.visited += 1;
            let bin = self.bins.get_mut(&id).ok_or(SwapError::BinIndexCorrupt)?;
            if self.config.impact_cap_bps > 0
                && price_impact_bps(&start_price, &bin.price)?.0 > num(self.config.impact_cap_bps)
            {
                break;
            }
            let available = bin.available(o, &self.config)?;
            if available == 0 {
                continue;
            }
            let mut limit = ExactDecimal::from_minor_units(remaining, input_scale);
            if !cap.is_zero() {
                let room = cap.checked_sub(&bin.reserve[i]).unwrap_or_default();
                limit = limit.min_value(ExactDecimal::new(room, 28));
            }
            let mut steps = Vec::new();
            let trade = trade_with_exhaustion(
                &arithmetic,
                &bin.price,
                &ExactDecimal::from_minor_units(available, output_scale),
                &limit,
                &mut steps,
                true,
            )?;
            if !trade.is_trade() {
                break;
            }
            let gross = mul(&num(trade.gross_in), &tick(input_scale))?;
            let fee = trade.fee_paid.mantissa;
            bin.reserve[i] = add(bin.reserve[i], sub(gross, fee)?)?;
            bin.reserve[o] = sub(bin.reserve[o], mul(&num(trade.out), &tick(output_scale))?)?;
            bin.credit_fee(i, fee)?;
            bin.check_custody(i, tick(input_scale))?;
            result.used = result
                .used
                .checked_add(trade.gross_in)
                .ok_or(SwapError::Overflow)?;
            result.out = result
                .out
                .checked_add(trade.out)
                .ok_or(SwapError::Overflow)?;
            result.fills.push(BinFill {
                bin_id: id,
                gross_in: trade.gross_in,
                out: trade.out,
                fee_paid: fee,
                steps,
            });
            self.active = id;
            self.active_price = bin.price;
            if trade.out < available {
                break;
            }
        }
        if result.used == 0 {
            return Err(SwapError::InsufficientInputUsed);
        }
        if request.require_full_fill && result.used != request.amount_in {
            return Err(SwapError::PartialFill);
        }
        if result.out < request.min_out {
            return Err(SwapError::Slippage);
        }
        result.active_bin_after = self.active;
        Ok(result)
    }

    /// Apply the fee clamp and drift rule of a due governor tick.
    /// Bit 0 records a fee clamp, bit 1 a move, and bit 2 a blocked move.
    pub fn governor_tick(
        &mut self,
        target: i32,
        max_drift: u32,
        max_fee: u32,
    ) -> Result<u8, SwapError> {
        fee_multiplier(max_fee)?;
        bin_price(target, self.config.bin_step)?;
        let mut action = u8::from(self.config.fee_pips > max_fee);
        if max_drift > 0 && self.active.abs_diff(target) > max_drift {
            let mut allowed = self.bins.contains_key(&target);
            for (&id, bin) in &self.bins {
                if target < id && id <= self.active && bin.available(1, &self.config)? > 0
                    || self.active <= id && id < target && bin.available(0, &self.config)? > 0
                {
                    allowed = false;
                    break;
                }
            }
            if allowed {
                self.active = target;
                self.active_price = self.bins[&target].price;
                action |= 2;
            } else {
                action |= 4;
            }
        }
        self.config.fee_pips = self.config.fee_pips.min(max_fee);
        Ok(action)
    }
}
