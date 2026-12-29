//! Deterministic economic calculations for SORA Parliament.
//!
//! Amounts are minor units of one committed denomination unless a quote explicitly
//! converts them. These functions neither grant authority nor certify their inputs.
//! The caller must resolve the selected mandate, verified observations and settled
//! receipts before applying any result to State.

use norito::codec::{Decode, Encode};

use super::RefusalV1;

mod capital;
mod market;
mod paid_cost;
mod phoenix;
mod quota;
mod settlement;

pub use capital::*;
pub use market::*;
pub use paid_cost::*;
pub use phoenix::*;
pub use quota::*;
pub use settlement::*;

/// One unit of a fixed-point factor in basis points.
pub const BASIS: u64 = 10_000;

fn narrow(n: u128) -> Result<u64, RefusalV1> {
    n.try_into().map_err(|_| RefusalV1::Overflow)
}

fn sum(amounts: impl IntoIterator<Item = u64>) -> Result<u64, RefusalV1> {
    amounts
        .into_iter()
        .try_fold(0_u64, |a, b| a.checked_add(b).ok_or(RefusalV1::Overflow))
}

/// Floor a purchase, distribution or other affordable quantity.
///
/// # Errors
/// Rejects a missing denominator or a result outside the settlement unit.
pub fn mul_floor(amount: u64, numerator: u64, denominator: u64) -> Result<u64, RefusalV1> {
    let product = u128::from(amount) * u128::from(numerator);
    narrow(
        product
            .checked_div(u128::from(denominator))
            .ok_or(RefusalV1::InvalidTerms)?,
    )
}

/// Round a maximum liability up, including a partial minor unit.
///
/// # Errors
/// Rejects a missing denominator or a result outside the settlement unit.
pub fn mul_ceil(amount: u64, numerator: u64, denominator: u64) -> Result<u64, RefusalV1> {
    if denominator == 0 {
        return Err(RefusalV1::InvalidTerms);
    }
    narrow((u128::from(amount) * u128::from(numerator)).div_ceil(u128::from(denominator)))
}

/// Stressed loss after the dedicated, collectible portion of protection.
#[must_use]
pub const fn uncovered(stressed_loss: u64, collectible: u64) -> u64 {
    stressed_loss.saturating_sub(collectible)
}

/// Remaining capacity after consuming a request against one independent ceiling.
/// Use the gross historical amount for issuance and the open amount for principal.
///
/// # Errors
/// Returns a limit refusal if realized, reserved and requested amounts cannot fit.
pub fn reserve_room(
    limit: u64,
    realized: u64,
    reserved: u64,
    requested: u64,
) -> Result<u64, RefusalV1> {
    limit
        .checked_sub(realized)
        .and_then(|v| v.checked_sub(reserved))
        .and_then(|v| v.checked_sub(requested))
        .ok_or(RefusalV1::Limit)
}

/// Three layers of a performance loss, payable in the same currency.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PerformanceLossV1 {
    /// Amount charged to the installer under warranty.
    pub installer: u64,
    /// Funded pool's share of the covered tranche.
    pub pool: u64,
    /// All remainder including uncovered losses and any rounding dust.
    pub lender: u64,
}

/// Apply warranty before sharing the next capped tranche.
///
/// # Errors
/// Rejects pool shares above 100 percent.
pub fn performance_loss(
    loss: u64,
    warranty: u64,
    tranche: u64,
    pool_bp: u64,
) -> Result<PerformanceLossV1, RefusalV1> {
    if pool_bp > BASIS {
        return Err(RefusalV1::InvalidTerms);
    }
    let installer = loss.min(warranty);
    let pool = mul_floor((loss - installer).min(tranche), pool_bp, BASIS)?;
    Ok(PerformanceLossV1 {
        installer,
        pool,
        lender: loss - installer - pool,
    })
}

/// Principal and fee shortfalls on an existing-money loan.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LoanShortfallV1 {
    /// Unreturned capital, excluding unearned fees.
    pub principal: u64,
    /// Missed contractual receipts, including fees.
    pub contractual: u64,
}

/// Calculate an existing-money shortfall without capitalizing the fee.
///
/// # Errors
/// Rejects an unrepresentable contractual maximum.
pub fn loan_shortfall(
    principal: u64,
    fee: u64,
    collected: u64,
) -> Result<LoanShortfallV1, RefusalV1> {
    Ok(LoanShortfallV1 {
        principal: principal.saturating_sub(collected),
        contractual: sum([principal, fee])?.saturating_sub(collected),
    })
}

/// Waterfall for a loan with junior funding and full retirement of issued principal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ServiceV1 {
    /// Collected principal allocated to retirement.
    pub retired: u64,
    /// Returned junior principal.
    pub junior_repaid: u64,
    /// Unreturned junior principal.
    pub junior_loss: u64,
    /// Cash fee remaining after both principal claims.
    pub fee_paid: u64,
    /// Cash left to the producer.
    pub producer: u64,
    /// Issuance still in circulation.
    pub unretired: u64,
}

/// Allocate cumulative verified domestic collections in seniority order.
/// For a partial settlement apply only the change from the previous allocation.
///
/// # Errors
/// Rejects total contractual exposure outside the denomination.
pub fn service(
    issued: u64,
    contributed: u64,
    fee: u64,
    collected: u64,
) -> Result<ServiceV1, RefusalV1> {
    sum([issued, contributed, fee])?;
    let retired = issued.min(collected);
    let junior_repaid = contributed.min(collected - retired);
    let after_principal = collected - retired - junior_repaid;
    let fee_paid = fee.min(after_principal);
    Ok(ServiceV1 {
        retired,
        junior_repaid,
        junior_loss: contributed - junior_repaid,
        fee_paid,
        producer: after_principal - fee_paid,
        unretired: issued - retired,
    })
}

/// Terms frozen at approval. The split is a separate experiment which requires
/// an independent change of authority under the initial constitution.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::governance::economics::guidance::RetirementV1")]
pub enum RetirementV1 {
    /// All collected issued principal is retired.
    #[codec(index = 0)]
    Full,
    /// Separately authorized repayment-funded reward and purchase caps.
    #[codec(index = 1)]
    Split {
        /// Reward as a share of collected principal, in basis points.
        reward_bp: u16,
        /// Maximum Phoenix purchase as a share of collected principal, in basis points.
        purchase_bp: u16,
    },
}

/// Final purchased and retired Phoenix units and their settled XOR cost.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::governance::economics::guidance::PhoenixFillV1")]
pub struct PhoenixFillV1 {
    /// XOR actually paid.
    pub spent: u64,
    /// Phoenix units actually retired, in the purchased series.
    pub retired: u64,
}

/// Reconciliation of principal paid in XOR.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RetirementReceiptV1 {
    /// XOR retired.
    pub retired: u64,
    /// XOR paid as a reward.
    pub reward: u64,
    /// Settled Phoenix trade or no fill.
    pub purchase: Option<PhoenixFillV1>,
}

/// Allocate collected principal only. A write-off has zero collections and
/// unused purchase authority goes to XOR retirement.
///
/// # Errors
/// Rejects unapproved, invalid or excessive purchases and inconsistent shares.
pub fn retire_principal(
    repaid: u64,
    rule: RetirementV1,
    fill: Option<PhoenixFillV1>,
) -> Result<RetirementReceiptV1, RefusalV1> {
    let (reward, cap) = match rule {
        RetirementV1::Full => {
            if fill.is_some() {
                return Err(RefusalV1::Unauthorized);
            }
            (0, 0)
        }
        RetirementV1::Split {
            reward_bp,
            purchase_bp,
        } => {
            let (reward_bp, purchase_bp) = (u64::from(reward_bp), u64::from(purchase_bp));
            if reward_bp + purchase_bp > BASIS {
                return Err(RefusalV1::InvalidTerms);
            }
            (
                mul_floor(repaid, reward_bp, BASIS)?,
                mul_floor(repaid, purchase_bp, BASIS)?,
            )
        }
    };
    let spent = if let Some(trade) = fill {
        if trade.spent == 0 || trade.retired == 0 {
            return Err(RefusalV1::Evidence);
        }
        if trade.spent > cap {
            return Err(RefusalV1::Limit);
        }
        trade.spent
    } else {
        0
    };
    Ok(RetirementReceiptV1 {
        retired: repaid - reward - spent,
        reward,
        purchase: fill,
    })
}

/// Assets available on termination and the subset with transfer consent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WindDownV1 {
    /// Funds outside custody, other obligations and administration.
    pub free: u64,
    /// Unencumbered amount for which consent is held.
    pub transferable: u64,
}

/// Segregate completion costs before considering any succession.
///
/// # Errors
/// Rejects insufficient cover or consent in excess of free funds.
pub fn wind_down(
    balance: u64,
    custody: u64,
    contracts: u64,
    administration: u64,
    consented: u64,
) -> Result<WindDownV1, RefusalV1> {
    let free = reserve_room(balance, custody, contracts, administration)?;
    if consented > free {
        return Err(RefusalV1::Limit);
    }
    Ok(WindDownV1 {
        free,
        transferable: consented,
    })
}

#[cfg(test)]
mod tests;
