//! Independent checks on reserve liquidity, marked solvency and junior risk.
//! All operating deposits are segregated from owner deposits.
use norito::codec::{Decode, Encode};
use std::collections::BTreeSet;

use super::{BASIS, RefusalV1, mul_ceil, mul_floor, narrow, sum};

/// Exits have stable identities and retain their original age on partial fills.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExitV1 {
    /// Certified request identity.
    pub id: u64,
    /// Original request quarter.
    pub requested_at: u64,
    /// Principal requested.
    pub amount: u64,
    /// Previously settled principal.
    pub settled: u64,
}

/// FIFO settlement from cash already released for exits. Unfilled claims
/// remain in the returned list. Keep settled rows as replay evidence.
///
/// # Errors
/// Rejects invalid, future, duplicate or excessive exit books.
pub fn settle_exits(now: u64, cash: u64, requests: &[ExitV1]) -> Result<Vec<ExitV1>, RefusalV1> {
    if requests.len() > 1024 {
        return Err(RefusalV1::Capacity);
    }
    let mut seen = BTreeSet::new();
    let mut ordered = requests.to_vec();
    ordered.sort_unstable_by_key(|r| (r.requested_at, r.id));
    let mut free = cash;
    for r in &mut ordered {
        if !seen.insert(r.id) {
            return Err(RefusalV1::Duplicate);
        }
        if r.requested_at > now || r.amount == 0 || r.settled > r.amount {
            return Err(RefusalV1::Evidence);
        }
        let payout = free.min(r.amount - r.settled);
        free -= payout;
        r.settled += payout;
    }
    Ok(ordered)
}

/// A close after settlement of invoices, payroll and operational debt.
/// All values are in the outside minor unit.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::governance::economics::guidance::ImportCloseV1")]
pub struct ImportCloseV1 {
    /// Quarter just closed, starting at one.
    pub quarter: u64,
    /// Imports invoiced.
    pub imports: u64,
    /// Total outward claims including imports.
    pub outward: u64,
    /// Non-reserve capacity after earlier claims.
    pub capacity: u64,
    /// Total missed obligations.
    pub missed: u64,
    /// Any diversion of funds from protected purposes.
    pub diverted: bool,
    /// Any actual reserve draw during the period.
    pub draw: u64,
    /// Owner proceeds available before earmarking.
    pub owner_proceeds: u64,
}

/// Import escrow *after* the final draw. Owner funds never become operating cash.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ImportReserveV1 {
    /// Current free operating deposits in XOR.
    pub operating: u64,
    /// Owner deposits exclusively earmarked for invoice payment in XOR.
    pub owner: u64,
    /// Required ordinary XOR balance.
    pub ordinary: u64,
    /// Full stressed XOR target.
    pub ceiling: u64,
    /// Outside minor units in an executable conversion.
    pub outside: u64,
    /// Corresponding XOR units.
    pub xor: u64,
    /// Exclusive expiry of the FX quote.
    pub expires_at: u64,
}

/// Projection only. Raising the target never creates cash.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ImportReleaseV1 {
    /// Amount to retain in XOR.
    pub target: u64,
    /// Free operating deposits returnable to working balances.
    pub released: u64,
    /// Shortfall in XOR at the selected target.
    pub gap: u64,
}

/// Project the maximum of the recent peak and the latest value plus
/// positive trend capped at a quarter of the latest value.
fn peak(values: &[u64]) -> Result<u64, RefusalV1> {
    let Some((&last, prior)) = values.split_last() else {
        return Err(RefusalV1::Evidence);
    };
    let Some(&first) = prior.first() else {
        return Ok(last);
    };
    let rise = last.saturating_sub(first).div_ceil(prior.len() as u64);
    let forecast = sum([last, rise.min(last.div_ceil(4))])?;
    Ok(values.iter().copied().fold(forecast, u64::max))
}

impl ImportReserveV1 {
    /// Replay G06 using the last four consecutive closes and up to three
    /// preceding closes for trend estimation, stressing imports by 20%.
    /// The worst qualifying margin controls release.
    ///
    /// # Errors
    /// Rejects expired FX, gaps in history, overflows and inconsistent balances.
    pub fn release(
        &self,
        quarter: u64,
        history: &[ImportCloseV1],
    ) -> Result<ImportReleaseV1, RefusalV1> {
        if self.expires_at <= quarter {
            return Err(RefusalV1::Expired);
        }
        let held = sum([self.operating, self.owner])?;
        if self.xor == 0
            || self.outside == 0
            || self.ordinary > self.ceiling
            || self.ceiling == 0
            || held > self.ceiling
        {
            return Err(RefusalV1::InvalidTerms);
        }
        if history.is_empty()
            || history.len() as u64 != quarter.min(7)
            || history.last().map(|x| x.quarter) != Some(quarter)
        {
            return Err(RefusalV1::Stale);
        }
        let mut outward = Vec::with_capacity(history.len());
        let mut imports = Vec::with_capacity(history.len());
        let mut margin = u64::MAX;
        let mut clean = history.len() >= 4;
        for (i, x) in history.iter().enumerate() {
            if x.imports > x.outward
                || (i > 0 && history[i - 1].quarter.checked_add(1) != Some(x.quarter))
            {
                return Err(RefusalV1::Evidence);
            }
            outward.push(x.outward);
            imports.push(x.imports);
            if i + 4 >= history.len() {
                let projected = sum([
                    peak(&outward[i.saturating_sub(3)..])?,
                    x.imports.div_ceil(5),
                ])?;
                clean &= x.owner_proceeds != 0
                    && x.missed == 0
                    && !x.diverted
                    && x.draw == 0
                    && x.capacity >= projected;
                margin = margin.min(x.capacity.saturating_sub(projected));
            }
        }
        let target = if clean {
            let stressed = mul_ceil(peak(&imports[imports.len() - 4..])?, 6, 5)?;
            mul_ceil(stressed.saturating_sub(margin), self.xor, self.outside)?
                .clamp(self.ordinary, self.ceiling)
        } else {
            self.ceiling
        };
        Ok(ImportReleaseV1 {
            target,
            released: self.operating.min(held.saturating_sub(target)),
            gap: target.saturating_sub(held),
        })
    }
}

/// Constitutional reserve regime ordered by severity.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Encode, Decode, norito::NoritoSchema,
)]
#[norito_schema(name = "iroha_data_model::governance::economics::guidance::RegimeV1")]
pub enum RegimeV1 {
    /// Both coverage tests exceed the adopted buffers.
    #[codec(index = 0)]
    Green,
    /// Minimum coverage remains, with reduced budgets.
    #[codec(index = 1)]
    Yellow,
    /// New commitments stop. Protected completions remain separate.
    #[codec(index = 2)]
    Red,
    /// Resolution only.
    #[codec(index = 3)]
    Black,
}

/// Policy thresholds in the applicable units, frozen before the close.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::governance::economics::guidance::ReserveTermsV1")]
pub struct ReserveTermsV1 {
    /// Minimum marked junior equity.
    pub junior_floor: u64,
    /// Additional junior equity required for Green.
    pub junior_buffer: u64,
    /// Minimum cash above earmarks, arrears, coupon and queued exits.
    pub cash_floor: u64,
    /// Additional free cash required for Green.
    pub cash_buffer: u64,
    /// Minimum independent first-loss protection.
    pub protection_floor: u64,
    /// Consecutive healthy closes required to improve a regime.
    pub recovery_closes: u32,
    /// New exposure fraction for Yellow.
    pub yellow_bp: u16,
}

/// The closing balance sheet. All money is in XOR minor units.
/// Phoenix certificates are never counted as reserve assets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CapitalV1 {
    /// Cleared pool cash, excluding separately segregated escrow.
    pub cash: u64,
    /// Included in cash but unavailable for lending or distribution.
    pub earmarks: u64,
    /// Independently marked collectible value of locked assets.
    pub marked: u64,
    /// Senior principal including any queued senior claims.
    pub senior: u64,
    /// Outstanding senior coupon arrears.
    pub arrears: u64,
    /// Next coupon payable.
    pub coupon: u64,
    /// Aggregate unfilled exit requests.
    pub queued: u64,
    /// Dedicated callable first-loss funds outside the pool.
    pub protection: u64,
    /// Realized revenue net of expenses, losses, provisions and top-ups,
    /// excluding principal repayments and valuation changes.
    pub surplus: u64,
    /// Uncovered stressed import need after finality and FX checks.
    pub import_gap: u64,
    /// All critical data, counterparties and executable quotes remain current.
    pub healthy: bool,
    /// A recovery plan is in effect.
    pub resolution: bool,
}

/// Independent equity, liquidity and distribution measurements.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CapitalResultV1 {
    /// Signed marked equity after senior debt and arrears.
    pub equity: i128,
    /// Immediate free cash after earmarks, arrears, coupon and queued claims.
    pub liquid: u64,
    /// Pending plus projected gross withdrawals.
    pub projected_exits: u64,
    /// Maximum discretionary investment after all protection.
    pub headroom: u64,
    /// Maximum realized surplus available for a series, before series limits.
    pub distributable: u64,
    /// Severity after applying the downgrade and recovery rules.
    pub regime: RegimeV1,
    /// New lending fraction applied after other ceilings.
    pub credit_bp: u64,
}

impl CapitalV1 {
    /// Project eleven quarters of exits using one to four recent observations.
    /// Worsening is immediate. Improvements require a completed run of healthy
    /// closes, including the current close, supplied from prior State.
    ///
    /// # Errors
    /// Rejects missing history, inconsistent assets or unrepresentable obligations.
    pub fn assess(
        &self,
        terms: ReserveTermsV1,
        previous: RegimeV1,
        healthy_closes: u32,
        fresh: &[u64],
    ) -> Result<CapitalResultV1, RefusalV1> {
        if self.earmarks > self.cash
            || terms.recovery_closes == 0
            || u64::from(terms.yellow_bp) >= BASIS
        {
            return Err(RefusalV1::InvalidTerms);
        }
        if fresh.is_empty() || fresh.len() > 4 {
            return Err(RefusalV1::Evidence);
        }
        let forecast = mul_ceil(sum(fresh.iter().copied())?, 11, fresh.len() as u64)?;
        let projected_exits = sum([self.queued, forecast])?;
        let equity = i128::from(self.cash - self.earmarks) + i128::from(self.marked)
            - i128::from(self.senior)
            - i128::from(self.arrears);
        let due = sum([self.earmarks, self.arrears, self.coupon, self.queued])?;
        let liquid = self.cash.saturating_sub(due);
        let candidate = if self.resolution || equity < 0 {
            RegimeV1::Black
        } else if !self.healthy
            || self.import_gap != 0
            || self.cash < due
            || self.protection < terms.protection_floor
            || liquid < terms.cash_floor
            || equity < i128::from(terms.junior_floor)
        {
            RegimeV1::Red
        } else if liquid <= sum([terms.cash_floor, terms.cash_buffer])?
            || equity <= i128::from(sum([terms.junior_floor, terms.junior_buffer])?)
        {
            RegimeV1::Yellow
        } else {
            RegimeV1::Green
        };
        let regime = if healthy_closes >= terms.recovery_closes {
            candidate
        } else {
            candidate.max(previous)
        };
        let credit_bp = match regime {
            RegimeV1::Green => BASIS,
            RegimeV1::Yellow => u64::from(terms.yellow_bp),
            RegimeV1::Red | RegimeV1::Black => 0,
        };
        let protected = sum([terms.junior_floor, self.coupon, projected_exits])?;
        let equity_room = u128::try_from((equity - i128::from(protected)).max(0))
            .map_err(|_| RefusalV1::Overflow)?;
        let cash_room = liquid
            .saturating_sub(terms.cash_floor)
            .saturating_sub(forecast);
        let headroom = mul_floor(
            narrow(equity_room.min(u128::from(cash_room)))?,
            credit_bp,
            BASIS,
        )?;
        let distributable = if regime == RegimeV1::Green {
            self.surplus.min(headroom)
        } else {
            0
        };
        Ok(CapitalResultV1 {
            equity,
            liquid,
            projected_exits,
            headroom,
            distributable,
            regime,
            credit_bp,
        })
    }
}
