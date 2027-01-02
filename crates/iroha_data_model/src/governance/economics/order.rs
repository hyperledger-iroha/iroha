//! The signed order protocol. Approval always covers the full order and the
//! selected quote. Claim proofs and releases are distinct operations.
use super::*;

/// Derive the network-wide identity of one producer's order at one facility.
///
/// Order identities share one namespace across every facility, and an
/// application becomes public before it executes. The first half is a salt
/// chosen by the producer. The second half commits to the facility, the producer
/// and that salt, so nobody else can file the same identity first. The leading
/// salt keeps batches easy to sort.
#[must_use]
pub fn order_id(facility: Id, producer: Id, salt: [u8; 16]) -> Id {
    const DOMAIN: &[u8] = b"iroha.governance.economics.order.v1";
    let mut input = Vec::with_capacity(DOMAIN.len() + 80);
    input.extend_from_slice(DOMAIN);
    input.extend_from_slice(&facility);
    input.extend_from_slice(&producer);
    input.extend_from_slice(&salt);
    let commitment: Id = iroha_crypto::Hash::new(input).into();
    let mut id = [0; 32];
    id[..16].copy_from_slice(&salt);
    id[16..].copy_from_slice(&commitment[..16]);
    id
}

/// Check that an order belongs to this facility and the digest of its producer.
pub(super) fn check_order_id(facility: Id, producer: Id, order: Id) -> Result<(), RefusalV1> {
    let mut salt = [0; 16];
    salt.copy_from_slice(&order[..16]);
    if order_id(facility, producer, salt) == order {
        Ok(())
    } else {
        Err(RefusalV1::Evidence)
    }
}

/// A single independently dischargeable milestone in the common unit.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::governance::economics::ClaimV1")]
pub struct ClaimV1 {
    /// Authoritative identity of this partial entitlement.
    pub id: Id,
    /// Agreed performance condition. A report may be due even after a negative test.
    pub condition: Id,
    /// Exact payable amount.
    pub amount: u64,
    /// Part of this draw funded by the provider's existing subordinated principal.
    /// Only a productive loan may mix principal sources. This is spent on the
    /// supplier and is never counted again as first-loss cash in custody.
    pub junior: u64,
    /// First possible release height.
    pub earliest: u64,
    /// Last possible release height.
    pub deadline: u64,
    /// Additional independently certified obligations. A pledged invoice or
    /// outside-currency balance can never substitute for this claim's local cash.
    pub settlement: Option<guidance::SettlementTermsV1>,
}

/// An application open to competing providers. Personal records remain in the originating data space.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::governance::economics::CommitmentV1")]
pub struct CommitmentV1 {
    /// Immutable version governing this order.
    pub mandate: Id,
    /// Persistent business identity.
    pub order: Id,
    /// Authoritative title identity across facilities.
    pub title: Id,
    /// Borrower's disclosed control cluster.
    pub cluster: Id,
    /// Producer responsible for repayment.
    pub producer: AccountId,
    /// Customer liable on the confirmed order.
    pub buyer: AccountId,
    /// Recipient of verified direct input payments.
    pub supplier: AccountId,
    /// Independent inspection authority.
    pub inspector: AccountId,
    /// Independently reviewed control groups of producer, buyer, supplier and inspector in order.
    pub groups: [Id; 4],
    /// Unit of order, both quotes and all claims.
    pub currency: CurrencyV1,
    /// Confirmed business use.
    pub purpose: PurposeV1,
    /// Terms covering acceptance, recourse, inspection and dispute forum.
    pub terms: Id,
    /// Assignment and rights schedule. No transfer is implicit in a payment.
    pub rights: Id,
    /// Frozen comparison procedure, alternatives, return rules and publication consent.
    pub comparison: Id,
    /// Height at which the book closes, inclusive.
    pub quote_until: u64,
    /// Last height of the title confirmation.
    pub title_until: u64,
    /// Credit term measured by the agreed calendar.
    pub days: u32,
    /// Last on-time repayment height, at most `term_blocks` after `quote_until`.
    /// For a paid plant award this is also the inclusive construction long-stop.
    /// Commissioning cannot extend it. Workout starts strictly after this height.
    pub due: u64,
    /// Producer's required existing contribution before any releases.
    pub own: u64,
    /// Up to sixteen customer advances, strictly ordered by account. Each
    /// contributor must fund its own exact amount before work can begin.
    pub deposits: Vec<(AccountId, u64)>,
    /// Required firm dealer commitment, if any.
    pub dealer: u64,
    /// Verified order principal.
    pub principal: u64,
    /// Financially independent providers, in canonical account order.
    pub providers: Vec<AccountId>,
    /// Provider using the proposed settlement service.
    pub service_provider: AccountId,
    /// Milestones in agreed priority order.
    pub schedule: Vec<ClaimV1>,
}

impl CommitmentV1 {
    /// Last height reserved to the original inspector and custodian. The
    /// original appeal reviewer can step in strictly later. Every claim uses
    /// the same date, fixed by the signed order even if a draw resolves early.
    ///
    /// # Errors
    /// Rejects an empty schedule, maturity before a deadline or overflow.
    pub fn review_at(&self) -> Result<u64, RefusalV1> {
        let last = self
            .schedule
            .iter()
            .map(|claim| claim.deadline)
            .max()
            .ok_or(RefusalV1::InvalidTerms)?;
        let remaining = self.due.checked_sub(last).ok_or(RefusalV1::InvalidTerms)?;
        last.checked_add(remaining.div_ceil(2).max(1))
            .ok_or(RefusalV1::Overflow)
    }

    /// Every plant draw must leave a block for expiry after its deadline
    /// and a further block to certify the observed commissioning position.
    #[must_use]
    pub fn has_commissioning_window(&self) -> bool {
        !self.schedule.is_empty()
            && self.schedule.iter().all(|c| {
                c.deadline
                    .checked_add(2)
                    .is_some_and(|first| first <= self.due)
            })
    }

    /// Sum of separate third-party advances, excluding the producer's contribution.
    ///
    /// # Errors
    /// Rejects a total outside the order denomination's minor-unit range.
    pub fn deposit_total(&self) -> Result<u64, RefusalV1> {
        self.deposits.iter().try_fold(0u64, |n, (_, amount)| {
            n.checked_add(*amount).ok_or(RefusalV1::Overflow)
        })
    }

    /// Existing underwriter principal, excluding locked first-loss protection.
    ///
    /// # Errors
    /// Refuses a sum outside the committed denomination.
    pub fn junior(&self) -> Result<u64, RefusalV1> {
        self.schedule.iter().try_fold(0_u64, |n, c| {
            n.checked_add(c.junior).ok_or(RefusalV1::Overflow)
        })
    }

    /// Validate amounts, evidence, independent institutions, calendar and partial identities.
    ///
    /// # Errors
    /// Refuses unreviewable orders. Signing and finality checks belong to execution.
    pub fn validate(&self, m: &MandateV1) -> Result<(), RefusalV1> {
        if m.id()? != self.mandate {
            return Err(RefusalV1::Stale);
        }
        if self.currency != m.currency {
            return Err(RefusalV1::Currency);
        }
        if self.purpose != m.purpose
            || self.days == 0
            || self.days > m.limits.term_days
            || self.due == u64::MAX
            || !(m.starts..self.due).contains(&self.quote_until)
            || self.due - self.quote_until > m.limits.term_blocks
            // Choosing a provider requires a later height with intake still open.
            || self.quote_until >= m.review
            || self.title_until <= self.quote_until
            || self.deposits.len() > 16
            || self.principal == 0
            || !(1..=16).contains(&self.schedule.len())
            || !(2..=8).contains(&self.providers.len())
            || !self.providers.contains(&self.service_provider)
            || self.providers.windows(2).any(|w| w[0] >= w[1])
        {
            return Err(RefusalV1::InvalidTerms);
        }
        if [
            self.order,
            self.title,
            self.cluster,
            self.terms,
            self.rights,
            self.comparison,
        ]
        .contains(&[0; 32])
            || self.groups.contains(&[0; 32])
            || self.cluster != self.groups[0]
        {
            return Err(RefusalV1::Evidence);
        }
        check_order_id(m.facility, digest(&self.producer)?, self.order)?;
        let roles = [&self.producer, &self.buyer, &self.supplier, &self.inspector];
        for (i, a) in roles.iter().copied().chain(&self.providers).enumerate() {
            if roles[..i.min(roles.len())].contains(&a)
                || m.roles().contains(&a)
                || a.class() == crate::account::AccountClass::Protocol
                || (i < 4 && self.groups[..i].contains(&self.groups[i]))
            {
                return Err(RefusalV1::Conflict);
            }
        }
        for (i, (payer, amount)) in self.deposits.iter().enumerate() {
            if *amount == 0 {
                return Err(RefusalV1::InvalidTerms);
            }
            if (i > 0 && self.deposits[i - 1].0 >= *payer)
                || [&self.producer, &self.supplier, &self.inspector].contains(&payer)
                || self.providers.contains(payer)
                || m.roles().contains(&payer)
                || payer.class() == crate::account::AccountClass::Protocol
            {
                return Err(RefusalV1::Conflict);
            }
        }
        let last_release = m.expires.min(self.title_until).min(self.due);
        let review_at = self.review_at()?;
        let mut sum = 0u64;
        for (i, c) in self.schedule.iter().enumerate() {
            if c.id == [0; 32]
                || c.condition == [0; 32]
                || c.amount == 0
                || c.junior > c.amount
                || (c.junior != 0 && m.funding != FundingV1::Productive)
                || c.earliest <= self.quote_until
                || !(c.earliest..=last_release).contains(&c.deadline)
                || (c.earliest - m.starts) / m.limits.period
                    != (c.deadline - m.starts) / m.limits.period
                || (i > 0 && c.earliest < self.schedule[i - 1].earliest)
            {
                return Err(RefusalV1::InvalidTerms);
            }
            if let Some(terms) = c.settlement {
                terms.validate()?;
                if let Some(foreign) = terms.foreign {
                    // The overseas supplier may also be the named payee. The
                    // producer, its lenders and mandate officers cannot give
                    // the foreign consent that releases their own order.
                    for party in m
                        .roles()
                        .into_iter()
                        .chain([&self.producer])
                        .chain(&self.providers)
                    {
                        if foreign == digest(party)? {
                            return Err(RefusalV1::Conflict);
                        }
                    }
                }
                if terms.mandate != self.mandate
                    || terms.order != self.order
                    || (terms.claim, terms.deadline) != (c.id, c.deadline)
                    || terms.custodian != digest(&m.custodian)?
                    || terms.reviewer != digest(&m.appeal)?
                    || terms.review_at != review_at
                    || terms.inspector != digest(&self.inspector)?
                    || terms.local != digest(&self.buyer)?
                    || terms.common != digest(&m.auditor)?
                {
                    return Err(RefusalV1::Evidence);
                }
            }
            if c.id == self.title || self.schedule[..i].iter().any(|p| p.id == c.id) {
                return Err(RefusalV1::Duplicate);
            }
            sum = sum.checked_add(c.amount).ok_or(RefusalV1::Overflow)?;
        }
        if sum != self.principal || self.junior()? >= self.principal {
            return Err(RefusalV1::InvalidTerms);
        }
        self.deposit_total()?
            .checked_add(self.own)
            .and_then(|v| v.checked_add(sum))
            .ok_or(RefusalV1::Overflow)?;
        frame(self).map(|_| ())
    }
}

/// An invited provider's signed terms. No rights outside the application are conferred.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::governance::economics::QuoteV1")]
pub struct QuoteV1 {
    /// Full commitment digest.
    pub application: Id,
    /// Provider's independently reviewed control cluster.
    pub group: Id,
    /// Confirmed dealer amount.
    pub dealer: u64,
    /// Amount of existing, separately locked protection.
    pub protection: u64,
    /// Fee on full performance only.
    pub fee: u64,
    /// Last acceptance height.
    pub valid_until: u64,
    /// Quoted rights must match the application.
    pub rights: Id,
    /// Firm quote bundle including expenses, subsidies, inspection and late payment terms.
    pub evidence: Id,
    /// Executable FX quote only, absent where a comparison cannot be made.
    pub fx: Option<Id>,
}

/// An inspector's proof for one entitled release.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::governance::economics::ReleaseV1")]
pub struct ReleaseV1 {
    /// Partial claim identity.
    pub claim: Id,
    /// Frozen performance condition.
    pub condition: Id,
    /// Published independent inspection result.
    pub inspection: Id,
    /// Verified satisfaction of the condition, independent of the test's commercial result.
    pub accepted: bool,
}

/// Pending, confirmed and compensated external settlements never imply local funds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::governance::economics::FinalityV1")]
pub enum FinalityV1 {
    /// Submitted for reconciliation.
    Pending,
    /// Certified final funds or a funded and enforceable guarantee.
    Covered,
    /// Finality was not obtained before the deadline.
    Expired,
    /// An independent resolver recorded compensation.
    Compensated,
}

/// Authoritative valuation after collection. No correction of an earlier receipt is implicit.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::governance::economics::RecoveryV1")]
pub struct RecoveryV1 {
    /// Independently valued recovery evidence, distinct from the original
    /// commissioning certificate and workout finding.
    pub valuation: Id,
    /// Expected principal immediately before realizing the loss.
    pub outstanding: u64,
    /// Funded protection to consume.
    pub protected: u64,
}

/// Closed set of order actions. Governance authorization cannot be submitted through this ISI.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::governance::economics::ActionV1")]
#[expect(
    clippy::large_enum_variant,
    reason = "The bounded signed operation stores one inline value and uses the published nominal layout"
)]
pub enum ActionV1 {
    /// Propose a governed change to the facility. The ordinary ballot gate still applies.
    CreateEconomicAttempt {
        /// Canonical `EconomicProposalV1`.
        proposal: Vec<u8>,
        /// Requested attempt number.
        attempt_sequence: u32,
    },
    /// Prefund the complete administration budget. An incumbent may sign a
    /// renewal without another debit. A successor must supply replacement cash
    /// before returning the original payer's reserve in the same transaction.
    FundAdministration,
    /// Return the reserve to its original payer after discharge and sunset.
    /// An owner whose renewal is outstanding may exit once all duties end.
    CloseAdministration,
    /// Open an application and invite the named providers.
    Apply(CommitmentV1),
    /// Submit a comparable firm quote.
    Quote(QuoteV1),
    /// Record an explicit refusal from one provider.
    Refuse(Id),
    /// Select one provider on the application terms.
    Choose(AccountId),
    /// Reject every offer without obligation.
    Decline,
    /// Attest to the selected terms, with evidence from the relevant institution.
    Approve {
        /// Digest of the application, selected provider and offer.
        selection: Id,
        /// Control review, customer security, title or other independent finding.
        evidence: Id,
    },
    /// Lock the exact subscription or first-loss stake.
    Subscribe,
    /// Reserve all authority and encumber the title.
    Reserve,
    /// Fund the producer or customer contribution.
    Deposit,
    /// Pay the contributions directly to the supplier.
    Start,
    /// Record independently inspected performance.
    Inspect(ReleaseV1),
    /// Challenge a single entitlement.
    Dispute {
        /// Milestone under review.
        claim: Id,
        /// Published objection.
        objection: Id,
    },
    /// Independent resolution, preserving the original ceiling.
    Resolve(ReleaseV1),
    /// Reconcile the custodian's external finality evidence.
    Reconcile {
        /// Partial claim.
        claim: Id,
        /// Current settlement state.
        status: FinalityV1,
        /// Signed reference to the custodian's bundle.
        evidence: Id,
    },
    /// Release exactly one confirmed milestone.
    Release(Id),
    /// Refund unused funds after expiry or revocation. Anyone can also retire
    /// the unearned fee reservation after a missed plant commissioning deadline.
    Expire,
    /// Repay this much principal from the signer. Without a plant certificate
    /// only voluntary arrears payments after the construction long-stop are allowed.
    Repay(u64),
    /// Pay earned fees after full repayment.
    PayFee,
    /// Start an arrears workout after maturity. The original manager can file
    /// it, as can the original custodian after expiry or extinguishment.
    Workout(Id),
    /// Apply the approved waterfall and realize a loss.
    WriteOff(RecoveryV1),
    /// Cash recovery linked to the loss record.
    Recover {
        /// Original loss operation.
        loss: Id,
        /// Amount actually received.
        amount: u64,
    },
    /// Publish a prior-close observation for subsequent decisions.
    Observe(guidance::ObservationV1),
    /// Bounded, canonical civic action.
    Civic(Vec<u8>),
    /// Certify the complete list of paid-cost applications after the cutoff.
    /// An award limits a later order and never transfers or issues money.
    SealClearing(guidance::PaidBatchV1),
    /// Attest a precommitted external condition. The signer, height and operation
    /// identity are supplied by execution and cannot be provided as evidence.
    Settlement {
        /// Partial entitlement under the signed order.
        claim: Id,
        /// Exact transition and validity window for the custodian or affected party.
        action: guidance::SettlementActionV1,
    },
    /// After sunset only the selected provider may surrender the exact unpaid
    /// fee on a fully repaid order. No money moves and no fee is earned.
    WaiveFee(u64),
    /// Collect this positive amount of the signer's reserved income. Core
    /// pays only the signer, subject to the ordinary receiving limits.
    ClaimReserved(u64),
    /// Accept the offices one exact motion names the signer for. `operation` is the digest
    /// of the motion and `prior` is zero. The motion cannot be opened before everyone it
    /// newly names has signed, and an acceptance cannot be withdrawn.
    #[codec(index = 30)]
    AcceptOffice {
        /// Canonical `EconomicMotionV1`.
        motion: Vec<u8>,
    },
    /// Certify that the plant entered service. The original inspector can
    /// certify through maturity. After the waiting period the original
    /// appeal reviewer can also certify with a fresh finding.
    #[codec(index = 31)]
    Commission(Id),
}

/// One signed operation. Retransmission keeps the operation identifier.
/// Opening a later ballot attempt creates a new operation.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::governance::economics::OperationV1")]
pub struct OperationV1 {
    /// Persistent facility.
    pub facility: Id,
    /// Immutable mandate id.
    pub mandate: Id,
    /// Order or, for facility-wide operations, facility id.
    pub business: Id,
    /// Unique operation id. For a ballot submission use the canonical anonymous
    /// attempt ID derived from this exact proposal and attempt sequence.
    pub operation: Id,
    /// Last accepted revision of the business record.
    pub prior: u64,
    /// Financial or civic action.
    pub action: ActionV1,
}

/// Observable stages. Expired authority never cancels a settled payment.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::governance::economics::StageV1")]
pub enum StageV1 {
    /// No application attached.
    Facility,
    /// Comparing offers.
    Quoting,
    /// Selected, awaiting independent approvals.
    Selected,
    /// Encumbered before work.
    Reserved,
    /// At least the private contribution was paid.
    Working,
    /// No remaining scheduled draws and ordinary service is permitted.
    Current,
    /// Under independent recovery review.
    Workout,
    /// Written off, later recoveries remain linked.
    Impaired,
    /// Principal and contractual fees discharged or application declined.
    Closed,
    /// All draws are resolved. Plant service still needs an inspector's certificate.
    Commissioning,
}

/// Amounts after an operation. No aggregate crosses an asset or facility boundary.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::governance::economics::TotalsV1")]
pub struct TotalsV1 {
    /// Historical issue.
    pub issued: u64,
    /// Actual retired supply.
    pub retired: u64,
    /// Unissued authority locked to claims.
    pub reserved_issue: u64,
    /// All outstanding loans.
    pub outstanding: u64,
    /// Approved but undrawn principal.
    pub undrawn: u64,
    /// Historical releases.
    pub released: u64,
    /// Worst-case uncovered loss on live commitments.
    pub at_risk: u64,
    /// Cumulative charge against loss authority.
    pub realized: u64,
    /// Recoveries after write-off. These do not replenish loss authority.
    pub recovered: u64,
    /// Returned existing pool capital.
    pub returned: u64,
    /// Earned compensation.
    pub fees: u64,
    /// Unspent custody including protection and administration. Public
    /// financial balances exclude the segregated civic escrow.
    pub custody: u64,
    /// Earmarked administrative funds within custody.
    pub administration: u64,
    /// Existing provider funds reserved inside productive orders.
    pub junior_undrawn: u64,
    /// Cumulative existing subordinated principal paid to suppliers.
    pub junior_released: u64,
    /// Subordinated principal lost, separate from public loss authority.
    pub junior_lost: u64,
    /// Later receipts returned to subordinated capital after senior collection.
    pub junior_recovered: u64,
    /// Earned payments reserved inside custody and unavailable to back credit.
    /// Public totals exclude civic reserves. Origination ledgers exclude both.
    pub reserved_payouts: u64,
}

/// Auditable outcome, independent of personal evidence and ballots.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::governance::economics::FacilityReceiptV1")]
pub struct FacilityReceiptV1 {
    /// Full request including its immutable parent.
    pub request: Id,
    /// Persistent facility.
    pub facility: Id,
    /// Current order's governing mandate.
    pub mandate: Id,
    /// Business order or facility.
    pub business: Id,
    /// One replay identity.
    pub operation: Id,
    /// Height of the receipt.
    pub height: u64,
    /// Post-operation revision.
    pub revision: u64,
    /// Resulting order state.
    pub stage: StageV1,
    /// Financial receipts exclude civic escrow at this revision. Internal
    /// civic receipts retain full custody and withhold these totals on reads.
    pub totals: TotalsV1,
    /// Nested canonical civic receipt, if applicable.
    pub civic: Option<Vec<u8>>,
}
