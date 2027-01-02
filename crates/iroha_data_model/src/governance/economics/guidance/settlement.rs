//! Evidence for conditional purchases, import cover and in-kind discharge.
//!
//! The caller binds this book to a signed operation and a single order milestone.
//! Only authorized roles may attest, and each new title must also be reserved in
//! the caller's shared title index. Receipts concern existing external resources.
//! These reducers have no custody, transfer, mint or foreign settlement authority.
//! A final finding still requires the separate inspection and finality gates of
//! the order. A cancellation attests to external reconciliation, including any
//! refunds. It preserves the historical effects of accepted parts.

use std::collections::{BTreeMap, BTreeSet};

use super::{Decode, Encode, RefusalV1 as R, reserve_room, sum};
use crate::governance::economics::{Id, digest};

/// Limit on distinct titles in a single settlement book.
pub const MAX_SETTLEMENT_TITLES: usize = 96;
/// Last slot remains available for reconciliation after expiry.
pub const MAX_SETTLEMENT_EVENTS: usize = 128;

/// Immutable quantities, denomination rules and proof requirements.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::governance::economics::guidance::SettlementKindV1")]
pub enum SettlementKindV1 {
    /// A conditional license or purchase funded by customers and a public buyer.
    Design {
        /// Required total of separately segregated payments.
        target: u64,
        /// Maximum already-funded public participation.
        public_cap: u64,
        /// Commitment to a complete reproducible file manifest.
        files: Id,
        /// Commitment to the permitted open rights and verified chain of title.
        rights: Id,
    },
    /// External invoice and any separate local input bill.
    Import {
        /// External value before agreed substitution.
        invoice: u64,
        /// Discharged by independently confirmed local manufacture.
        substitution: u64,
        /// Cost of the local work in its own unit.
        local_due: u64,
        /// Distinct denomination and scale of local labor.
        local_currency: Id,
    },
    /// Invoice payable partly in independently inspected deliveries.
    Offset {
        /// Face value in the settlement unit.
        invoice: u64,
        /// Ceiling on the sum of contractual timing adjustments.
        allowance_cap: u64,
    },
}

/// Commercial party accepting the residual risk of non-atomic delivery.
/// This is a contractual allocation, never an authorization to debit the party.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::governance::economics::guidance::SettlementRiskV1")]
pub enum SettlementRiskV1 {
    /// The local buyer accepts the outstanding risk.
    Local,
    /// The named foreign counterparty accepts the outstanding risk.
    Foreign,
}

/// A single precommitted claim. Role identities are digests of canonical accounts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::governance::economics::guidance::SettlementTermsV1")]
pub struct SettlementTermsV1 {
    /// Mandate version.
    pub mandate: Id,
    /// Order identity.
    pub order: Id,
    /// Milestone identity.
    pub claim: Id,
    /// Inclusive last height for a positive finding.
    pub deadline: u64,
    /// External invoice or purchase denomination, including scale.
    pub currency: Id,
    /// Mandate custodian recording funds, title and reconciliation.
    pub custodian: Id,
    /// Original mandate's appeal reviewer. May only cancel after the wait.
    pub reviewer: Id,
    /// Last height reserved to the custodian for cancellation.
    pub review_at: u64,
    /// Independent inspector of files or deliveries.
    pub inspector: Id,
    /// Local buyer or other affected local institution.
    pub local: Id,
    /// Mandate auditor attesting common consent.
    pub common: Id,
    /// Independent foreign counterparty. Mandatory for imports. Other instruments
    /// may name a foreign party when they cross a border.
    pub foreign: Option<Id>,
    /// The risk bearer specified before any consent or payment.
    pub residual_risk: SettlementRiskV1,
    /// Frozen commercial terms.
    pub kind: SettlementKindV1,
}

impl SettlementTermsV1 {
    /// Check the schedule, independent authorities and denominated limits.
    /// The caller additionally matches the roles and references to the order.
    ///
    /// # Errors
    /// Rejects omitted evidence, role overlap and invalid amounts or currencies.
    pub fn validate(&self) -> Result<(), R> {
        let roles = [
            self.custodian,
            self.inspector,
            self.local,
            self.common,
            self.reviewer,
        ];
        match self.foreign {
            None if matches!(self.kind, SettlementKindV1::Import { .. })
                || self.residual_risk == SettlementRiskV1::Foreign =>
            {
                return Err(R::InvalidTerms);
            }
            Some(party) if party == [0; 32] => return Err(R::InvalidTerms),
            Some(party) if roles.contains(&party) => return Err(R::Conflict),
            _ => {}
        }
        if self.deadline == 0
            || self.review_at <= self.deadline
            // The first reviewer finding needs a strictly later exclusive expiry.
            || self.review_at >= u64::MAX - 1
            || [self.mandate, self.order, self.claim, self.currency].contains(&[0; 32])
            || roles.contains(&[0; 32])
        {
            return Err(R::InvalidTerms);
        }
        if roles
            .iter()
            .enumerate()
            .any(|(i, r)| roles[..i].contains(r))
        {
            return Err(R::Conflict);
        }
        let valid = match self.kind {
            SettlementKindV1::Design {
                target,
                public_cap,
                files,
                rights,
            } => target > 0 && public_cap <= target && files != [0; 32] && rights != [0; 32],
            SettlementKindV1::Import {
                invoice,
                substitution,
                local_due,
                local_currency,
            } => {
                if local_currency == self.currency || local_currency == [0; 32] {
                    return Err(R::Currency);
                }
                invoice > substitution && (substitution == 0 || local_due > 0)
            }
            SettlementKindV1::Offset {
                invoice,
                allowance_cap,
            } => invoice > 0 && allowance_cap < invoice,
        };
        valid.then_some(()).ok_or(R::InvalidTerms)
    }

    /// Bind each institution's consent to this exact claim, bill and risk allocation.
    ///
    /// # Errors
    /// Refuses invalid or unencodable terms.
    pub fn consent(&self) -> Result<SettlementChangeV1, R> {
        self.validate()?;
        Ok(SettlementChangeV1::Consent {
            terms: digest(self)?,
        })
    }
}

/// Custodian classification of a uniquely encumbered receipt.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::governance::economics::guidance::SettlementSourceV1")]
pub enum SettlementSourceV1 {
    /// Settled private funds already in custody.
    Final,
    /// Separately funded and enforceable guarantee covering the entire claim window.
    Guarantee,
    /// Existing public funds for a design purchase, subject to the public cap.
    Public,
    /// A future invoice or submitted message, ineligible for coverage.
    Unsettled,
}

/// Each action attests one fact on exactly the selected claim.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::governance::economics::guidance::SettlementChangeV1")]
pub enum SettlementChangeV1 {
    /// Independent acceptance by the local, common or named foreign party.
    Consent {
        /// Digest of the complete SettlementTermsV1, including the risk bearer.
        terms: Id,
    },
    /// Verify a distinct existing lock before counting its value.
    Pledge {
        /// Globally unique encumbrance or underlying receipt.
        title: Id,
        /// Funding party commitment.
        owner: Id,
        /// Denomination, including scale.
        currency: Id,
        /// Existing amount held for this claim alone.
        amount: u64,
        /// Custodian's verified backing classification.
        source: SettlementSourceV1,
    },
    /// Inspector independently reproduced the complete delivery under verified rights.
    Reproduce {
        /// Reproduced manifest.
        files: Id,
        /// Verified authority to release the design under the selected open terms.
        rights: Id,
    },
    /// Register the title finding before inspection or discharge.
    RegisterParts {
        /// Identity of the partial entitlement.
        title: Id,
        /// A pre-existing assignment prevents any offset.
        assigned: bool,
    },
    /// Custodian records a later assignment before acceptance.
    Assign {
        /// Previously registered title.
        title: Id,
    },
    /// Independent valuation and inspection, with no payment effect.
    InspectParts {
        /// Previously registered title.
        title: Id,
        /// Value in the original invoice denomination.
        value: u64,
        /// Timing adjustment due under the agreed schedule.
        allowance: u64,
        /// Whether the delivery passed inspection.
        passed: bool,
    },
    /// Buyer accepts an inspected, unassigned delivery exactly once.
    AcceptParts {
        /// Previously registered title.
        title: Id,
    },
    /// Custodian confirms executable cover for both bills and all other conditions.
    Finalize,
    /// The custodian, or the reviewer after the waiting period, reconciles
    /// an unpaid expired claim. Its title history stays reserved.
    Cancel,
}

/// An independently checkable evidence vintage. Exclusive expiry must cover
/// the last possible release. Cancellation uses its own later validity window.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::governance::economics::guidance::SettlementActionV1")]
pub struct SettlementActionV1 {
    /// Unique receipt for this finding and exact commercial terms.
    pub evidence: Id,
    /// First height the receipt was available.
    pub available_at: u64,
    /// Exclusive last bound for use.
    pub expires_at: u64,
    /// Confirmed change on the settlement book.
    pub change: SettlementChangeV1,
}

impl SettlementActionV1 {
    /// Newly registered title for the caller's atomic shared title check.
    #[must_use]
    pub const fn title(&self) -> Option<Id> {
        match self.change {
            SettlementChangeV1::Pledge { title, .. }
            | SettlementChangeV1::RegisterParts { title, .. } => Some(title),
            _ => None,
        }
    }

    /// Whether this is the completion-only reconciliation path.
    #[must_use]
    pub const fn is_cancel(&self) -> bool {
        matches!(self.change, SettlementChangeV1::Cancel)
    }
}

/// Event identity, signer and height are supplied by the authenticated journal.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::governance::economics::guidance::SettlementEventV1")]
pub struct SettlementEventV1 {
    /// Original operation identity.
    pub operation: Id,
    /// Digest of the actual signer.
    pub actor: Id,
    /// Actual execution height.
    pub height: u64,
    /// Authenticated, claim-specific observation.
    pub action: SettlementActionV1,
}

/// Bounded journal. Recomputing the projection prevents trusting cached balances.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::governance::economics::guidance::SettlementV1")]
pub struct SettlementV1 {
    terms: SettlementTermsV1,
    history: Vec<SettlementEventV1>,
}

/// Assessment of the exact same invoice for both parties. No supply changes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SettlementViewV1 {
    /// Local institution accepted the terms.
    pub local: bool,
    /// Common institution accepted the terms.
    pub common: bool,
    /// None for a domestic contract. A named party must consent separately.
    pub foreign: Option<bool>,
    /// Reproduction, file manifest and rights verified by the inspector.
    pub reproduced: bool,
    /// Original external bill after substitution or accepted offsets.
    pub due: u64,
    /// Local bill, never reduced by an external receipt.
    pub local_due: u64,
    /// Unfunded external balance.
    pub gap: u64,
    /// Unfunded local balance.
    pub local_gap: u64,
    /// Count of distinct private design buyers.
    pub buyers: usize,
    /// Amount of public funds committed to the design.
    pub public: u64,
    /// Aggregate value discharged by parts including timing adjustments.
    pub discharged: u64,
    /// Timing adjustments included in discharge.
    pub allowance: u64,
    /// Final positive finding has been recorded.
    pub finalized: bool,
    /// Independent terminal reconciliation after failed domestic settlement.
    pub cancelled: bool,
}

impl SettlementV1 {
    /// Open an empty book with no presumptive consent or coverage.
    ///
    /// # Errors
    /// Rejects invalid settlement terms.
    pub fn new(terms: SettlementTermsV1) -> Result<Self, R> {
        terms.validate()?;
        Ok(Self {
            terms,
            history: Vec::new(),
        })
    }

    /// Immutable terms for checking the binding to the original milestone.
    #[must_use]
    pub const fn terms(&self) -> &SettlementTermsV1 {
        &self.terms
    }

    /// No party has registered an observation for this claim.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.history.is_empty()
    }

    /// Only institutional consents have been filed. There is no delivery,
    /// pledge or other performance to discharge. This excludes an empty history.
    #[must_use]
    pub fn consents_only(&self) -> bool {
        !self.history.is_empty()
            && self
                .history
                .iter()
                .all(|event| matches!(event.action.change, SettlementChangeV1::Consent { .. }))
    }

    /// Whether a prior settlement observation used this evidence, even if cancelled.
    #[must_use]
    pub fn contains_evidence(&self, evidence: Id) -> bool {
        self.history
            .iter()
            .any(|event| event.action.evidence == evidence)
    }

    /// All reserved title identities, including closed or reconciled ones.
    pub fn active_titles(&self) -> impl Iterator<Item = Id> + '_ {
        self.history.iter().filter_map(|event| event.action.title())
    }

    /// Reconstruct all accounting directly from the ordered journal.
    ///
    /// # Errors
    /// Rejects any invalid or reordered event in the supplied state.
    pub fn view(&self) -> Result<SettlementViewV1, R> {
        self.fold(None)
    }

    /// Every required receipt is present and no later cancellation has occurred.
    #[must_use]
    pub fn backed(&self) -> bool {
        self.view().is_ok_and(|v| v.finalized && !v.cancelled)
    }

    /// A terminal reconciliation is on file.
    #[must_use]
    pub fn cancelled(&self) -> bool {
        self.view().is_ok_and(|v| v.cancelled)
    }

    /// Check a signed finding against all prior receipts before publication.
    ///
    /// # Errors
    /// Rejects stale evidence, a wrong signer, duplicate or assigned title,
    /// insufficient coverage, conflicting terms or an exhausted event bound.
    pub fn apply(&mut self, event: SettlementEventV1) -> Result<(), R> {
        self.fold(Some(event))?;
        self.history.push(event);
        Ok(())
    }

    fn fold(&self, extra: Option<SettlementEventV1>) -> Result<SettlementViewV1, R> {
        let t = &self.terms;
        t.validate()?;
        if self.history.len() > MAX_SETTLEMENT_EVENTS {
            return Err(R::Capacity);
        }
        let (due, local_due) = match t.kind {
            SettlementKindV1::Design { target, .. } => (target, 0),
            SettlementKindV1::Import {
                invoice,
                substitution,
                local_due,
                ..
            } => (invoice - substitution, local_due),
            SettlementKindV1::Offset { invoice, .. } => (invoice, 0),
        };
        let mut projection = Projection {
            view: SettlementViewV1 {
                foreign: t.foreign.map(|_| false),
                due,
                local_due,
                gap: due,
                local_gap: local_due,
                ..SettlementViewV1::default()
            },
            ..Projection::default()
        };
        let mut last = 0;
        let mut operations = BTreeSet::new();
        let mut evidence = BTreeSet::new();
        let mut titles = BTreeSet::new();
        for (index, event) in self.history.iter().copied().chain(extra).enumerate() {
            let action = event.action;
            if index >= MAX_SETTLEMENT_EVENTS
                || (index == MAX_SETTLEMENT_EVENTS - 1 && !action.is_cancel())
            {
                return Err(R::Capacity);
            }
            if event.height < last {
                return Err(R::Stale);
            }
            last = event.height;
            if event.operation == [0; 32] || action.evidence == [0; 32] {
                return Err(R::Evidence);
            }
            if !operations.insert(event.operation) || !evidence.insert(action.evidence) {
                return Err(R::Duplicate);
            }
            if projection.view.cancelled || (projection.view.finalized && !action.is_cancel()) {
                return Err(R::Closed);
            }
            if action.available_at > event.height
                || action.expires_at <= event.height.max(t.deadline)
            {
                return Err(R::Evidence);
            }
            if event.height > t.deadline && !action.is_cancel() {
                return Err(R::Expired);
            }
            if let Some(title) = action.title() {
                if [0; 32] == title || title == t.claim || title == t.order {
                    return Err(R::Conflict);
                }
                if !titles.insert(title) {
                    return Err(R::Duplicate);
                }
                if titles.len() > MAX_SETTLEMENT_TITLES {
                    return Err(R::Capacity);
                }
            }
            projection.step(t, event)?;
        }
        Ok(projection.view)
    }
}

#[derive(Default)]
struct Delivery {
    assigned: bool,
    inspected: Option<(u64, u64, bool)>,
    accepted: bool,
}

#[derive(Default)]
struct Projection {
    view: SettlementViewV1,
    buyers: BTreeSet<Id>,
    parts: BTreeMap<Id, Delivery>,
}

impl Projection {
    fn step(&mut self, t: &SettlementTermsV1, event: SettlementEventV1) -> Result<(), R> {
        use SettlementChangeV1::*;
        let v = &mut self.view;
        let change = event.action.change;
        let actor = event.actor;
        let signer = match change {
            Consent { .. } if actor == t.common || Some(actor) == t.foreign => actor,
            Consent { .. } | AcceptParts { .. } => t.local,
            InspectParts { .. } | Reproduce { .. } => t.inspector,
            Cancel if actor == t.reviewer => t.reviewer,
            _ => t.custodian,
        };
        if actor != signer {
            return Err(R::Unauthorized);
        }
        if !(v.local && v.common && v.foreign != Some(false))
            && !matches!(change, Consent { .. } | Cancel)
        {
            return Err(R::Pending);
        }
        match change {
            Consent { terms } => {
                if digest(t)? != terms {
                    return Err(R::Evidence);
                }
                let flag = if actor == t.local {
                    &mut v.local
                } else if actor == t.common {
                    &mut v.common
                } else {
                    v.foreign.as_mut().ok_or(R::Unauthorized)?
                };
                if *flag {
                    return Err(R::Duplicate);
                }
                *flag = true;
            }
            Pledge {
                owner,
                currency,
                amount,
                source,
                ..
            } => {
                self.pledge(t, owner, currency, amount, source)?;
            }
            Reproduce { files, rights } => {
                if v.reproduced {
                    return Err(R::Duplicate);
                }
                if !matches!(t.kind, SettlementKindV1::Design { files: f, rights: r, .. }
                    if f == files && r == rights)
                {
                    return Err(R::Evidence);
                }
                v.reproduced = true;
            }
            RegisterParts { title, assigned } => {
                if !matches!(t.kind, SettlementKindV1::Offset { .. }) {
                    return Err(R::InvalidTerms);
                }
                self.parts.insert(
                    title,
                    Delivery {
                        assigned,
                        ..Delivery::default()
                    },
                );
            }
            Assign { title } => {
                let p = self.parts.get_mut(&title).ok_or(R::Pending)?;
                if p.accepted || p.assigned {
                    return Err(R::Conflict);
                }
                p.assigned = true;
            }
            InspectParts {
                title,
                value,
                allowance,
                passed,
            } => {
                let p = self.parts.get_mut(&title).ok_or(R::Pending)?;
                if p.inspected.is_some() {
                    return Err(R::Duplicate);
                }
                if value == 0 && passed {
                    return Err(R::InvalidTerms);
                }
                p.inspected = Some((value, allowance, passed));
            }
            AcceptParts { title } => {
                let SettlementKindV1::Offset { allowance_cap, .. } = t.kind else {
                    return Err(R::InvalidTerms);
                };
                let p = self.parts.get_mut(&title).ok_or(R::Pending)?;
                if p.accepted {
                    return Err(R::Duplicate);
                }
                if p.assigned {
                    return Err(R::Conflict);
                }
                let (value, allowance, passed) = p.inspected.ok_or(R::Pending)?;
                if !passed {
                    return Err(R::Evidence);
                }
                let discharge = sum([value, allowance])?;
                reserve_room(allowance_cap, v.allowance, 0, allowance)?;
                // Existing irrevocable cover may never be silently repurposed.
                v.gap = v.gap.checked_sub(discharge).ok_or(R::Limit)?;
                v.due -= discharge;
                v.discharged += discharge;
                v.allowance += allowance;
                p.accepted = true;
            }
            Finalize => {
                if v.gap != 0 || v.local_gap != 0 {
                    return Err(R::Pending);
                }
                match t.kind {
                    SettlementKindV1::Design { .. } if !v.reproduced => return Err(R::Evidence),
                    SettlementKindV1::Offset { .. } if v.discharged == 0 => {
                        return Err(R::Evidence);
                    }
                    _ => {}
                }
                v.finalized = true;
            }
            Cancel => {
                let after = if actor == t.reviewer {
                    t.review_at
                } else {
                    t.deadline
                };
                if event.height <= after || event.action.available_at <= after {
                    return Err(R::Pending);
                }
                v.cancelled = true;
            }
        }
        Ok(())
    }

    fn pledge(
        &mut self,
        t: &SettlementTermsV1,
        owner: Id,
        currency: Id,
        amount: u64,
        source: SettlementSourceV1,
    ) -> Result<(), R> {
        if owner == [0; 32] || amount == 0 {
            return Err(R::InvalidTerms);
        }
        if source == SettlementSourceV1::Unsettled {
            return Err(R::Evidence);
        }
        let v = &mut self.view;
        let local = matches!(t.kind,
            SettlementKindV1::Import { local_currency, .. } if currency == local_currency);
        if !local && currency != t.currency {
            return Err(R::Currency);
        }
        match (t.kind, source) {
            (SettlementKindV1::Design { public_cap, .. }, SettlementSourceV1::Public) => {
                reserve_room(public_cap, v.public, 0, amount)?;
                v.public += amount;
            }
            (_, SettlementSourceV1::Public)
            | (SettlementKindV1::Design { .. }, SettlementSourceV1::Guarantee) => {
                return Err(R::InvalidTerms);
            }
            (SettlementKindV1::Design { .. }, SettlementSourceV1::Final) => {
                self.buyers.insert(owner);
                v.buyers = self.buyers.len();
            }
            _ => {}
        }
        let gap = if local { &mut v.local_gap } else { &mut v.gap };
        *gap = gap.checked_sub(amount).ok_or(R::Limit)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests;
