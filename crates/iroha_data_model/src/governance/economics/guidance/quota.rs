//! Quarter-close guidance. Every observation is a prior-close vintage.
use super::{
    BASIS, CapitalV1, Decode, Encode, RefusalV1, ReserveStateV1, ReserveTermsV1, narrow,
    reserve_room, sum,
};

/// Published quarter-close report in the units and basket of the signed annex.
/// This is an immutable input. Corrections publish another version.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::governance::economics::guidance::ObservationV1")]
pub struct ObservationV1 {
    /// Commitment to the authenticated publishing authority.
    pub publisher: [u8; 32],
    /// Commitment to the basket, estimator, denominations and scales.
    pub units: [u8; 32],
    /// Commitment to underlying evidence and independent findings.
    pub evidence: [u8; 32],
    /// Quarter ending at this close.
    pub quarter: u64,
    /// Positive revision used for this decision.
    pub version: u64,
    /// Earliest governance time at which the evidence was available.
    pub available_at: u64,
    /// Exclusive validity bound on the governance clock.
    pub expires_at: u64,
    /// Unresolved critical objection.
    pub disputed: bool,
    /// Basket price in the frozen reference currency.
    pub cash_basket: u64,
    /// Four-quarter output in constant-value XOR.
    pub trailing: u64,
    /// Annual living-cost change, in signed basis points.
    pub living_bp: i32,
    /// Average living-cost change over the approved window.
    pub average_bp: i32,
    /// Recognized loan loss ratio, in basis points.
    pub loss_bp: u32,
    /// XOR price gap to target, in signed basis points.
    pub gap_bp: i32,
    /// Executable FX depth in the approved outside unit.
    pub depth: u64,
    /// Realizable unencumbered reserve after haircuts, in the same outside unit.
    pub realizable: u64,
    /// Stressed requirement in that unit. An observed zero is admissible.
    pub required: u64,
    /// Independently attested pool close in the facility denomination.
    pub capital: CapitalV1,
    /// Newly requested principal at this close, distinct from the unfilled queue.
    pub fresh_exits: u64,
}

/// Frozen terms of the path rule. The no-reserve case is a separate selection.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::governance::economics::guidance::PathPolicyV1")]
pub struct PathPolicyV1 {
    /// Authorized publisher commitment.
    pub publisher: [u8; 32],
    /// Authorized basket and units commitment.
    pub units: [u8; 32],
    /// Target four quarters ahead in constant-value XOR.
    pub target: u64,
    /// Credit per additional unit of output, in basis points.
    pub coefficient_bp: u32,
    /// Lower annual bound as a share of trailing output.
    pub floor_bp: u32,
    /// Upper annual bound as a share of trailing output.
    pub cap_bp: u32,
    /// Four-quarter living-cost ceiling.
    pub living_ceiling_bp: i32,
    /// Average living-cost ceiling.
    pub average_ceiling_bp: i32,
    /// Loss ceiling.
    pub loss_ceiling_bp: u32,
    /// Release distance below the relevant ceiling.
    pub band_bp: u32,
    /// Fraction removed per active inflation or loss brake.
    pub cut_bp: u16,
    /// Magnitude of negative gap at which the market brake begins.
    pub brake_start_bp: u32,
    /// Magnitude of negative gap at which new commitments stop.
    pub pause_bp: u32,
    /// Positive coverage target, or explicitly no reserve requirement.
    pub coverage_target_bp: Option<u32>,
    /// Required executable depth before permitting a commitment.
    pub minimum_depth: u64,
    /// Mandatory solvency and cash floors, including in a trial without an FX target.
    pub reserves: ReserveTermsV1,
}

/// Hysteresis state carried between closes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::governance::economics::guidance::BrakeStateV1")]
pub struct BrakeStateV1 {
    /// Living-cost or average threshold tripped.
    pub inflation: bool,
    /// Loss threshold tripped.
    pub loss: bool,
}

/// Deterministic projection of a verified close, before scheduled draws.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QuotaV1 {
    /// Next hysteresis state.
    pub state: BrakeStateV1,
    /// Reserve result and consecutive close history retained for the next decision.
    pub reserves: ReserveStateV1,
    /// Annual clamped level, rounded down for reporting only.
    pub annual: u64,
    /// Market factor at the committed precision.
    pub market_bp: u64,
    /// Coverage factor at the committed precision.
    pub coverage_bp: u64,
    /// Braked quarterly commitment budget.
    pub budget: u64,
}

/// Fill only quarters *before inception* with the approved opening level.
/// A missing actual quarter is a hard evidence failure.
///
/// # Errors
/// Refuses a gap, extra observation or unrepresentable annual total.
pub fn trailing_output(
    opening_quarter: u64,
    completed: u64,
    latest: &[u64],
) -> Result<u64, RefusalV1> {
    let count = completed.min(4);
    if latest.len() as u64 != count {
        return Err(RefusalV1::Evidence);
    }
    let initial = opening_quarter
        .checked_mul(4 - count)
        .ok_or(RefusalV1::Overflow)?;
    sum(latest.iter().copied().chain([initial]))
}

/// Strict entry and inclusive release at the lower bound.
#[must_use]
pub fn brake_active(on: bool, value: i64, ceiling: i64, band: u32) -> bool {
    let cut = if on { band } else { 0 };
    i128::from(value) > i128::from(ceiling) - i128::from(cut)
}

/// Linear XOR market brake, with both endpoints included.
///
/// # Errors
/// Rejects a reversed or empty band.
pub fn market_factor(gap: i32, start: u32, pause: u32) -> Result<u64, RefusalV1> {
    if start >= pause {
        return Err(RefusalV1::InvalidTerms);
    }
    let span = i64::from(pause - start);
    let active = (i64::from(pause) + i64::from(gap)).clamp(0, span);
    super::mul_floor(BASIS, active.unsigned_abs(), span.unsigned_abs())
}

/// Coverage brake in basis points. Reserve and requirement share a unit.
///
/// # Errors
/// A selected reserve mandate must have a positive target.
pub fn coverage_factor(
    reserve: u64,
    required: u64,
    target_bp: Option<u32>,
) -> Result<u64, RefusalV1> {
    let Some(target) = target_bp else {
        return Ok(BASIS);
    };
    if target == 0 {
        return Err(RefusalV1::InvalidTerms);
    }
    if required == 0 {
        return Ok(BASIS);
    }
    let unit = u128::from(BASIS);
    narrow(
        (u128::from(reserve) * unit * unit / (u128::from(required) * u128::from(target))).min(unit),
    )
}

impl PathPolicyV1 {
    /// Check fixed commitments and brake ranges before granting the mandate.
    ///
    /// # Errors
    /// Refuses a missing publisher or unit definition, reversed bounds,
    /// invalid cut, empty market band, or a zero reserve target disguised
    /// as a reserve-backed policy.
    pub fn validate(&self) -> Result<(), RefusalV1> {
        if self.publisher == [0; 32]
            || self.units == [0; 32]
            || self.floor_bp > self.cap_bp
            || u64::from(self.cut_bp) > BASIS
            || self.brake_start_bp >= self.pause_bp
            || self.coverage_target_bp == Some(0)
        {
            return Err(RefusalV1::InvalidTerms);
        }
        self.reserves.validate()
    }

    /// Validate the prior-close vintage and apply all five factors in one rounding.
    /// Corrections use the preceding quarter's history, never their own earlier revision.
    /// The caller resolves the record by its authenticated evidence commitment.
    ///
    /// # Errors
    /// Fails closed for an unavailable, disputed, stale or mismatched observation,
    /// malformed policy or out-of-range annual quota.
    pub fn quota(
        &self,
        period: u64,
        now: u64,
        previous: BrakeStateV1,
        prior_reserves: Option<&ReserveStateV1>,
        observation: Option<&ObservationV1>,
    ) -> Result<QuotaV1, RefusalV1> {
        self.validate()?;
        let x = observation.ok_or(RefusalV1::Evidence)?;
        if x.publisher != self.publisher {
            return Err(RefusalV1::Unauthorized);
        }
        if x.units != self.units {
            return Err(RefusalV1::Currency);
        }
        if x.evidence == [0; 32]
            || x.cash_basket == 0
            || x.version == 0
            || x.available_at >= x.expires_at
        {
            return Err(RefusalV1::Evidence);
        }
        if x.disputed {
            return Err(RefusalV1::Conflict);
        }
        if x.quarter.checked_add(1) != Some(period) {
            return Err(RefusalV1::Stale);
        }
        if x.available_at > now {
            return Err(RefusalV1::Pending);
        }
        if now >= x.expires_at {
            return Err(RefusalV1::Expired);
        }
        if x.depth < self.minimum_depth {
            return Err(RefusalV1::Capacity);
        }
        let inflation = brake_active(
            previous.inflation,
            x.living_bp.into(),
            self.living_ceiling_bp.into(),
            self.band_bp,
        ) || brake_active(
            previous.inflation,
            x.average_bp.into(),
            self.average_ceiling_bp.into(),
            self.band_bp,
        );
        let loss = brake_active(
            previous.loss,
            x.loss_bp.into(),
            self.loss_ceiling_bp.into(),
            self.band_bp,
        );
        let market_bp = market_factor(x.gap_bp, self.brake_start_bp, self.pause_bp)?;
        let coverage_bp = coverage_factor(x.realizable, x.required, self.coverage_target_bp)?;
        let output = u128::from(x.trailing);
        let path =
            u128::from(self.target.saturating_sub(x.trailing)) * u128::from(self.coefficient_bp);
        // A zero base has a zero cap. A negative path gap clamps to the floor.
        let annual_scaled = path.clamp(
            output * u128::from(self.floor_bp),
            output * u128::from(self.cap_bp),
        );
        let unit = u128::from(BASIS);
        let annual = narrow(annual_scaled / unit)?;
        let factor = |active| {
            if active {
                BASIS - u64::from(self.cut_bp)
            } else {
                BASIS
            }
        };
        let reserves = x
            .capital
            .close(self.reserves, x.quarter, x.fresh_exits, prior_reserves)?;
        let factors = [
            factor(inflation),
            factor(loss),
            market_bp,
            coverage_bp,
            reserves.result.credit_bp,
        ]
        .into_iter()
        .map(u128::from)
        .product::<u128>();
        // Six fixed-point factors, including the path coefficient, can overflow
        // u128 in one product. Divide the annual input into two limbs. After
        // checking the annual amount fits u64 the high product is < 2^64 * 10^16.
        // Dropping only a fraction of the final numerator preserves its floor.
        let radix = unit * unit;
        let scaled = (annual_scaled / radix) * factors + (annual_scaled % radix) * factors / radix;
        let budget = narrow(scaled / (4 * unit.pow(4)))?;
        Ok(QuotaV1 {
            state: BrakeStateV1 { inflation, loss },
            reserves,
            annual,
            market_bp,
            coverage_bp,
            budget,
        })
    }
}

/// Prior commitments are senior to new approvals. Unused room never carries.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QuarterCloseV1 {
    /// Overshoot charged to the next approved budget.
    pub carry: u64,
    /// Room for new commitments.
    pub available: u64,
}

/// Reconcile committed draws with the braked guidance amount.
///
/// # Errors
/// Refuses unrepresentable carry.
pub fn quarter_close(carry: u64, due: u64, budget: u64) -> Result<QuarterCloseV1, RefusalV1> {
    let due = u128::from(carry) + u128::from(due);
    let budget = u128::from(budget);
    Ok(QuarterCloseV1 {
        carry: narrow(due.saturating_sub(budget))?,
        available: narrow(budget.saturating_sub(due))?,
    })
}

/// All amounts in a dated slot are mint obligations net of segregated prefunding.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DrawSlotV1 {
    /// Existing commitments or actual draws when the slot is current.
    pub due: u64,
    /// New draw proposed for this quarter.
    pub proposed: u64,
    /// Independent hard dated ceiling, when the mandate sets one.
    pub hard_cap: Option<u64>,
}

/// Check an entire ordered schedule under flat guidance before booking any slot.
/// The first positive issue must absorb at least the carry outstanding at approval.
/// A delayed start cannot claim credit for intervening budgets before they close.
/// Returns cumulative *new* issuance to reserve against the gross ceiling.
///
/// # Errors
/// Rejects an empty or unbounded horizon, zero request, excessive proposal
/// or a breach of any hard dated cap by the combined book.
pub fn project_schedule(
    mut carry: u64,
    budget: u64,
    slots: &[DrawSlotV1],
) -> Result<u64, RefusalV1> {
    if slots.is_empty() || slots.len() > 256 {
        return Err(RefusalV1::InvalidTerms);
    }
    let initial_carry = carry;
    let mut requested = 0;
    for slot in slots {
        if let Some(cap) = slot.hard_cap {
            reserve_room(cap, slot.due, 0, slot.proposed)?;
        }
        if requested == 0 && slot.proposed > 0 {
            // Existing commitments may have increased the projected overshoot.
            carry = carry.max(initial_carry);
        }
        let close = quarter_close(carry, slot.due, budget)?;
        if slot.proposed > close.available {
            return Err(RefusalV1::Limit);
        }
        requested = sum([requested, slot.proposed])?;
        carry = close.carry;
    }
    if requested == 0 {
        return Err(RefusalV1::InvalidTerms);
    }
    Ok(requested)
}
