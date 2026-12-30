//! Bounded allocation and settlement calculations. Inputs are resolved from
//! certified order identities, never the local arrival order.
use std::collections::{BTreeMap, BTreeSet};

use super::{BASIS, Decode, Encode, RefusalV1, mul_ceil, mul_floor, narrow, sum};

const MAX_BOOK: usize = 1024;

/// Purpose priority under the working-capital-first rule.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Encode, Decode, norito::NoritoSchema,
)]
#[norito_schema(name = "iroha_data_model::governance::economics::guidance::PriorityV1")]
pub enum PriorityV1 {
    /// Current production inputs.
    #[codec(index = 0)]
    Running,
    /// New productive plant or eligible improvements.
    #[codec(index = 1)]
    Plant,
}

/// A verified request, or one seller in a single-tier reserve auction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RequestV1 {
    /// Unique certified order identifier used as the final tie-breaker.
    pub id: u64,
    /// Priority selected before admission.
    pub priority: PriorityV1,
    /// Positive maximum eligible units.
    pub amount: u64,
}

/// Proportional rationing within each priority. Assign the indivisible units
/// by descending fractional remainder, then ascending certified identifier.
/// The result includes zero fills and is ordered by identifier.
///
/// # Errors
/// Rejects duplicate, zero or excessive requests.
pub fn allocate(capacity: u64, book: &[RequestV1]) -> Result<BTreeMap<u64, u64>, RefusalV1> {
    if book.len() > MAX_BOOK {
        return Err(RefusalV1::Capacity);
    }
    let mut grants = BTreeMap::new();
    let mut remaining = capacity;
    for priority in [PriorityV1::Running, PriorityV1::Plant] {
        let tier = book.iter().filter(|r| r.priority == priority);
        let total: u128 = tier.clone().map(|r| u128::from(r.amount)).sum();
        if tier.clone().any(|r| r.amount == 0) {
            return Err(RefusalV1::InvalidTerms);
        }
        let spend = u128::from(remaining).min(total);
        let mut units = spend;
        let mut residues = Vec::new();
        for r in tier {
            let weighted = spend * u128::from(r.amount);
            let fill = weighted / total;
            if grants.insert(r.id, narrow(fill)?).is_some() {
                return Err(RefusalV1::Duplicate);
            }
            residues.push((std::cmp::Reverse(weighted % total), r.id));
            units -= fill;
        }
        residues.sort_unstable();
        for (_, id) in residues
            .into_iter()
            .take(usize::try_from(units).map_err(|_| RefusalV1::Overflow)?)
        {
            let fill = grants.get_mut(&id).ok_or(RefusalV1::Evidence)?;
            *fill = fill.checked_add(1).ok_or(RefusalV1::Overflow)?;
        }
        remaining -= narrow(spend)?;
    }
    Ok(grants)
}

/// Actual paid costs claimed for reimbursement under one mandate.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::governance::economics::guidance::PaidCostV1")]
pub struct PaidCostV1 {
    /// Independently verified eligible expenditure, including any sponsored part.
    pub paid: u64,
    /// Sponsor-paid costs, including separately funded land or site wages.
    pub sponsored: u64,
    /// Producer funds retained in the project.
    pub own: u64,
    /// Existing financing against this eligible amount.
    pub funded: u64,
    /// First-loss funds still available for this claim.
    pub first_loss: u64,
    /// Only new productive inputs and improvements qualify.
    pub purpose: CostPurposeV1,
}

/// Eligible costs must be separated from excluded uses before admission.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::governance::economics::guidance::CostPurposeV1")]
pub enum CostPurposeV1 {
    /// Newly produced inputs or improvements.
    #[codec(index = 0)]
    Production,
    /// Transfer of an existing asset.
    #[codec(index = 1)]
    ExistingAsset,
    /// Replacement of debt.
    #[codec(index = 2)]
    Refinancing,
    /// Household consumption.
    #[codec(index = 3)]
    Consumption,
}

impl PaidCostV1 {
    /// Maximum *additional* reimbursement preserving each required margin.
    ///
    /// # Errors
    /// Rejects overlapping or inconsistent contributions and invalid share terms.
    pub fn capacity(
        &self,
        own_bp: u64,
        first_loss_bp: u64,
        funded_bp: u64,
    ) -> Result<u64, RefusalV1> {
        if own_bp > BASIS || first_loss_bp > BASIS || funded_bp > BASIS || first_loss_bp == 0 {
            return Err(RefusalV1::InvalidTerms);
        }
        if self.purpose != CostPurposeV1::Production {
            return Ok(0);
        }
        let eligible = self
            .paid
            .checked_sub(self.sponsored)
            .ok_or(RefusalV1::Evidence)?;
        let remaining = super::reserve_room(eligible, self.own, self.funded, 0)?;
        if self.own < mul_ceil(eligible, own_bp, BASIS)? {
            return Ok(0);
        }
        let funding = mul_floor(eligible, funded_bp, BASIS)?.saturating_sub(self.funded);
        let request = remaining.min(funding);
        if self.first_loss >= mul_ceil(request, first_loss_bp, BASIS)? {
            return Ok(request);
        }
        mul_floor(self.first_loss, BASIS, first_loss_bp)
    }
}

/// A funded outside-currency bid, priced in hundredths per XOR unit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BidV1 {
    /// Certified priority, lowest first.
    pub id: u64,
    /// Maximum XOR units accepted.
    pub quantity: u64,
    /// Outside minor units per 100 XOR units.
    pub price: u64,
    /// Actually available outside funds held for the bid.
    pub held: u64,
    /// Exclusive expiry.
    pub expires_at: u64,
}

/// Conditional primary sale with an independent, unconditional prior sale.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SaleV1 {
    /// Existing holders' firm quantity with unconditional priority.
    pub existing: u64,
    /// Maximum primary units eligible for sale.
    pub cap: u64,
    /// Minimum net outside receipts required for the primary sale.
    pub minimum: u64,
    /// Required matching outside funds.
    pub match_required: u64,
    /// Cleared matching outside funds, independent of bid holds.
    pub matched: u64,
}

/// Per-bid allocation. Amounts returned here must be settled atomically.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FillV1 {
    /// Units purchased from existing sellers.
    pub existing: u64,
    /// Payment to existing sellers.
    pub existing_paid: u64,
    /// Newly issued units.
    pub issued: u64,
    /// Outside payment for the primary purchase.
    pub paid: u64,
    /// Unused bid hold to release on closure or expiry.
    pub refund: u64,
}

/// Result after applying independent priorities and testing all conditions.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SaleResultV1 {
    /// Potential proceeds after satisfying earlier orders.
    pub offered: u64,
    /// Primary issue after enforcing both conditions.
    pub issued: u64,
    /// Bid settlements, in certified priority order.
    pub fills: BTreeMap<u64, FillV1>,
}

impl SaleV1 {
    /// Apply existing sellers first. Prices round down separately per settlement.
    /// A cancelled primary sale cannot reverse an unconditional prior trade.
    ///
    /// # Errors
    /// Rejects invalid terms, duplicate or unfunded bids and aggregate overflow.
    pub fn clear(&self, now: u64, bids: &[BidV1]) -> Result<SaleResultV1, RefusalV1> {
        if self.minimum == 0 || self.cap == 0 {
            return Err(RefusalV1::InvalidTerms);
        }
        if bids.len() > MAX_BOOK {
            return Err(RefusalV1::Capacity);
        }
        let mut ordered = bids.to_vec();
        ordered.sort_unstable_by_key(|b| b.id);
        let mut fills = BTreeMap::new();
        let mut existing = self.existing;
        let mut capacity = self.cap;
        let mut offered = 0;
        for bid in ordered {
            if bid.quantity == 0 || bid.price == 0 {
                return Err(RefusalV1::InvalidTerms);
            }
            let mut fill = FillV1 {
                refund: bid.held,
                ..FillV1::default()
            };
            if now < bid.expires_at {
                if mul_ceil(bid.quantity, bid.price, 100)? > bid.held {
                    return Err(RefusalV1::Evidence);
                }
                fill.existing = existing.min(bid.quantity);
                fill.existing_paid = mul_floor(fill.existing, bid.price, 100)?;
                if fill.existing > 0 && fill.existing_paid == 0 {
                    return Err(RefusalV1::InvalidTerms);
                }
                existing -= fill.existing;
                fill.issued = capacity.min(bid.quantity - fill.existing);
                fill.paid = mul_floor(fill.issued, bid.price, 100)?;
                if fill.paid == 0 {
                    fill.issued = 0;
                }
                capacity -= fill.issued;
                offered = sum([offered, fill.paid])?;
                fill.refund -= fill.existing_paid + fill.paid;
            }
            if fills.insert(bid.id, fill).is_some() {
                return Err(RefusalV1::Duplicate);
            }
        }
        if offered < self.minimum || self.matched < self.match_required {
            for fill in fills.values_mut() {
                fill.refund += fill.paid;
                fill.issued = 0;
                fill.paid = 0;
            }
            capacity = self.cap;
        }
        Ok(SaleResultV1 {
            offered,
            issued: self.cap - capacity,
            fills,
        })
    }
}

/// Amounts after foreign repayment and a separate final repurchase, if any.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ForeignRecoveryV1 {
    /// Remaining principal in the loan currency.
    pub due: u64,
    /// Cash not spent on a settled repurchase, in the loan currency.
    pub unspent: u64,
    /// Verified XOR retirement only.
    pub retired: u64,
}

/// A reconciled burn receipt from one independent repurchase.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BurnV1 {
    /// Foreign funds actually spent.
    pub spent: u64,
    /// XOR actually retired.
    pub retired: u64,
}

/// A repayment closes foreign principal independently of retirement.
/// Never substitute a bid, including a firm bid, for a final burn receipt.
///
/// # Errors
/// Rejects a malformed burn, overpayment from collections or overretirement.
pub fn foreign_recovery(
    principal: u64,
    issued: u64,
    collected: u64,
    burn: Option<BurnV1>,
) -> Result<ForeignRecoveryV1, RefusalV1> {
    let (spent, retired) = match burn {
        Some(BurnV1 { spent: 0, .. } | BurnV1 { retired: 0, .. }) => {
            return Err(RefusalV1::Evidence);
        }
        Some(BurnV1 { spent, retired }) => (spent, retired),
        None => (0, 0),
    };
    if spent > collected || retired > issued {
        return Err(RefusalV1::Limit);
    }
    Ok(ForeignRecoveryV1 {
        due: principal.saturating_sub(collected),
        unspent: collected - spent,
        retired,
    })
}

/// One uniquely identified same-currency offset against an invoice.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OffsetV1 {
    /// Identity of the underlying receivable or delivery.
    pub id: u64,
    /// Independently verified delivery value.
    pub value: u64,
    /// Contractual timing allowance.
    pub allowance: u64,
    /// Inspection completed and accepted by the entitled party.
    pub accepted: bool,
    /// No competing pledge or assignment.
    pub unassigned: bool,
}

/// Net only accepted unassigned offsets against the original invoice.
/// Replay against the complete admitted list catches duplicate identities.
///
/// # Errors
/// Rejects duplicate or excessive claims and underflow of the original invoice.
pub fn net_invoice(invoice: u64, claims: &[OffsetV1]) -> Result<u64, RefusalV1> {
    if claims.len() > MAX_BOOK {
        return Err(RefusalV1::Capacity);
    }
    let mut seen = BTreeSet::new();
    let mut due = invoice;
    for claim in claims {
        if !seen.insert(claim.id) {
            return Err(RefusalV1::Duplicate);
        }
        if claim.accepted && claim.unassigned {
            due = due
                .checked_sub(sum([claim.value, claim.allowance])?)
                .ok_or(RefusalV1::Limit)?;
        }
    }
    Ok(due)
}
