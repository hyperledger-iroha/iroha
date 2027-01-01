//! One independently certified, working-capital-first batch under a mandate.
//! The issuer commits a single sector and a single backing budget before
//! receiving requests. A calculated fill is an upper bound, never a draw or
//! evidence of cash settlement. Core authenticates and consumes the seal.

use std::collections::{BTreeMap, BTreeSet};

use super::{BASIS, Decode, Encode, PaidCostV1, PriorityV1, RefusalV1, RequestV1, allocate};
use crate::governance::economics::{Id, MandateV1, digest, order::check_order_id};

/// Includes zero fills. A complete worst-case batch fits one economic operation.
pub const MAX_PAID_APPLICATIONS: usize = 64;

/// Precommitted sector envelope for one paid-cost intake.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::governance::economics::guidance::ClearingPolicyV1")]
pub struct ClearingPolicyV1 {
    /// Last height accepting a signed application, inclusive.
    pub deadline: u64,
    /// Exclusive expiration of both the batch and any unused fill.
    pub expires_at: u64,
    /// Backed reimbursement ceiling in the mandate's native minor units.
    pub backed: u64,
    /// Minimum producer contribution in basis points of eligible expenditure.
    pub own_bp: u64,
    /// Required surviving first-loss funds in basis points of the proposed advance.
    pub first_loss_bp: u64,
    /// Maximum total financing in basis points, including existing financing.
    pub funded_bp: u64,
    /// Sector allocation fixed before intake. No borrowing from other sectors.
    pub sector: Id,
}

impl ClearingPolicyV1 {
    /// Verify the policy independently of a particular request list.
    ///
    /// # Errors
    /// Refuses impossible calendars, unnamed sectors and invalid share limits.
    pub fn validate(&self) -> Result<(), RefusalV1> {
        let earliest = self.deadline.checked_add(1).ok_or(RefusalV1::Overflow)?;
        if self.deadline == 0
            || self.expires_at <= earliest
            || self.sector == [0; 32]
            || self.own_bp > BASIS
            || self.funded_bp > BASIS
            || !(1..=BASIS).contains(&self.first_loss_bp)
        {
            return Err(RefusalV1::InvalidTerms);
        }
        Ok(())
    }
}

/// Certified expenditure and the signed maximum for one producing account.
/// The independent certifier must verify the signed cap, receipt, producer,
/// sector and input classification before sealing the complete list.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::governance::economics::guidance::PaidApplicationV1")]
pub struct PaidApplicationV1 {
    /// Order identity derived by [`order_id`](crate::governance::economics::order_id)
    /// from this facility and producer. Also the final tie-breaker.
    pub order: Id,
    /// Original paid receipt, consumed separately from the order identity.
    pub receipt: Id,
    /// Digest of the independently verified producer.
    pub producer: Id,
    /// Sector of the verified expenditure.
    pub sector: Id,
    /// Verified working input or new plant.
    pub priority: PriorityV1,
    /// Positive maximum authorized by the producer.
    pub requested: u64,
    /// Certified minor units in the mandate currency, without any FX assumption.
    pub cost: PaidCostV1,
}

impl PaidApplicationV1 {
    fn eligible(&self, policy: &ClearingPolicyV1) -> Result<u64, RefusalV1> {
        if self.order == [0; 32]
            || self.receipt == [0; 32]
            || self.producer == [0; 32]
            || self.sector != policy.sector
            || self.cost.paid == 0
        {
            return Err(RefusalV1::Evidence);
        }
        if self.requested == 0 {
            return Err(RefusalV1::InvalidTerms);
        }
        // A rejected purpose must not hide inconsistent contributions.
        self.cost
            .paid
            .checked_sub(self.cost.sponsored)
            .and_then(|n| n.checked_sub(self.cost.own))
            .and_then(|n| n.checked_sub(self.cost.funded))
            .ok_or(RefusalV1::Evidence)?;
        let cap = self
            .cost
            .capacity(policy.own_bp, policy.first_loss_bp, policy.funded_bp)?;
        Ok(self.requested.min(cap))
    }
}

/// A complete immutable application book. The canonical frame itself is
/// certified by the intake authority after the governed cutoff.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::governance::economics::guidance::PaidBatchV1")]
pub struct PaidBatchV1 {
    /// Digest of the exact mandate and its denomination.
    pub mandate: Id,
    /// Must match the mandate's committed priority rule.
    pub policy: ClearingPolicyV1,
    /// Strictly ascending order IDs. Paid receipts must also be unique.
    pub applications: Vec<PaidApplicationV1>,
}

impl PaidBatchV1 {
    fn requests(&self) -> Result<Vec<RequestV1>, RefusalV1> {
        self.policy.validate()?;
        if self.mandate == [0; 32] || self.applications.is_empty() {
            return Err(RefusalV1::InvalidTerms);
        }
        if self.applications.len() > MAX_PAID_APPLICATIONS {
            return Err(RefusalV1::Capacity);
        }
        let mut previous = None;
        let mut receipts = BTreeSet::new();
        let mut requests = Vec::with_capacity(self.applications.len());
        for (index, row) in self.applications.iter().enumerate() {
            if previous == Some(row.order) || !receipts.insert(row.receipt) {
                return Err(RefusalV1::Duplicate);
            }
            if previous.is_some_and(|id| id > row.order) {
                return Err(RefusalV1::InvalidTerms);
            }
            previous = Some(row.order);
            let amount = row.eligible(&self.policy)?;
            // Excluded or exhausted applications retain a zero fill. A zero
            // amount is never sent to the proportional allocation function.
            if amount != 0 {
                requests.push(RequestV1 {
                    // Rank preserves the complete 256-bit ordering without truncating IDs.
                    id: u64::try_from(index).map_err(|_| RefusalV1::Overflow)?,
                    priority: row.priority,
                    amount,
                });
            }
        }
        Ok(requests)
    }

    /// Check structure and certified amounts before any use of the batch.
    ///
    /// # Errors
    /// Refuses malformed evidence, duplicate titles, unsorted or unbounded books.
    pub fn validate(&self) -> Result<(), RefusalV1> {
        self.requests().map(|_| ())
    }

    /// Distribute only committed backing, preserving explicit zero outcomes.
    /// The list, priorities and paid-cost evidence are immutable at sealing.
    /// Core independently checks the signer, seal uniqueness and subsequent use.
    ///
    /// # Errors
    /// Rejects a different mandate, uncommitted policy, invalid evidence, an
    /// order identity of another producer or facility, or an unusable award
    /// under the mandate review and batch expiry clocks.
    pub fn clear(&self, mandate: &MandateV1, height: u64) -> Result<BTreeMap<Id, u64>, RefusalV1> {
        if self.mandate != mandate.id()? || digest(&self.policy)? != mandate.rules.priority {
            return Err(RefusalV1::Stale);
        }
        let requests = self.requests()?;
        // Sealing an identity the producer cannot file would waste its award.
        for row in &self.applications {
            check_order_id(mandate.facility, row.producer, row.order)?;
        }
        let last = self
            .policy
            .expires_at
            .checked_sub(1)
            .ok_or(RefusalV1::InvalidTerms)?;
        if self.policy.deadline < mandate.starts || last > mandate.expires {
            return Err(RefusalV1::InvalidTerms);
        }
        if height <= self.policy.deadline {
            return Err(RefusalV1::Pending);
        }
        if height >= self.policy.expires_at {
            return Err(RefusalV1::Expired);
        }
        let mut grants = allocate(self.policy.backed, &requests)?;
        // A producer can file at the seal height. Its quote window must
        // close strictly later and only then can selection and reservation
        // occur. Review is inclusive and batch expiry is exclusive.
        if grants.values().any(|&fill| fill > 0)
            && height
                .checked_add(2)
                .is_none_or(|first| first > mandate.review || first >= self.policy.expires_at)
        {
            return Err(RefusalV1::Expired);
        }
        if grants.len() != requests.len() {
            return Err(RefusalV1::Evidence);
        }
        let mut fills = BTreeMap::new();
        let mut remaining = self.policy.backed;
        for (index, row) in self.applications.iter().enumerate() {
            let rank = u64::try_from(index).map_err(|_| RefusalV1::Overflow)?;
            let fill = grants.remove(&rank).unwrap_or_default();
            if fill > row.requested {
                return Err(RefusalV1::Limit);
            }
            // At the earliest, quotes close at height + 1 and the draw
            // deadline is height + 2. A plant also needs two more heights
            // before maturity. Zero allocations create no such obligation.
            if fill > 0 && row.priority == PriorityV1::Plant {
                if mandate.limits.term_blocks < 3 {
                    return Err(RefusalV1::InvalidTerms);
                }
                if height.checked_add(4).is_none_or(|due| due == u64::MAX) {
                    return Err(RefusalV1::Expired);
                }
            }
            remaining = remaining.checked_sub(fill).ok_or(RefusalV1::Limit)?;
            fills.insert(row.order, fill);
        }
        if !grants.is_empty() {
            return Err(RefusalV1::Evidence);
        }
        Ok(fills)
    }
}

#[cfg(test)]
mod tests;
