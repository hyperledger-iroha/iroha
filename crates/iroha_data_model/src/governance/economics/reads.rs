//! Bounded projections served to signed economic queries. An observation
//! is not a certificate or an authorization to execute a transaction.

use super::{
    CurrencyV1, FacilityReceiptV1, FinalityV1, FundingV1, Id, LimitsV1, MandateV1, PurposeV1,
    RefusalV1, StageV1, TotalsV1,
    authority::EconomicActionV1,
    civic::{
        CivicReceiptV1, MAX_MATERIALS, ParticipationReportV1, PetitionPhaseV1, PetitionStatusV1,
        PublicationV1,
    },
    guidance::{BASIS, CapitalResultV1, RegimeV1, SettlementRiskV1},
    read_frame,
};
use crate::{NetworkId, account::AccountId};
use norito::codec::{Decode, Encode};

mod mandate;
pub use mandate::{ApplicationOutcomesV1, ClearingOutcomesV1, MandateReadV1, MandateSummaryV1};

/// Committed review record. The public evidence references exclude the
/// identities of applicants, supporters and authors, and all private claims.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::governance::economics::reads::DocketV1")]
pub struct DocketV1 {
    /// Last committed step, including refusal and appeal clocks.
    pub status: PetitionStatusV1,
    /// Content commitment in the original filing.
    pub evidence: Id,
    /// Public commitments and their relationships in publication order.
    pub materials: Vec<PublicationV1>,
    /// Exact record whose availability the auditor attested. A later
    /// publication clears this field until the new record is attested.
    pub attested_root: Option<Id>,
}

// The journal records the proposed remedy from the first endorsement.
// A partial endorsement, even if later withdrawn, is not an order.
fn public_petition_status(mut status: PetitionStatusV1) -> PetitionStatusV1 {
    if status.hearing_by.is_none() {
        status.order = None;
    }
    status
}

impl DocketV1 {
    /// Project public materials and the current availability attestation.
    /// Only an order that reached quorum appears in the public status.
    #[must_use]
    pub fn project(
        status: PetitionStatusV1,
        evidence: Id,
        materials: Vec<PublicationV1>,
        attested_root: Option<Id>,
    ) -> Self {
        Self {
            status: public_petition_status(status),
            evidence,
            materials,
            attested_root,
        }
    }
}

/// Public progress of one dated petition.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::governance::economics::reads::PetitionReadV1")]
pub struct PetitionReadV1 {
    /// Observed network.
    pub network: NetworkId,
    /// Committed height of the view.
    pub height: u64,
    /// Identifier of the governed facility.
    pub facility: Id,
    /// Exact requested filing digest.
    pub case: Id,
    /// Absent when there is no matching record.
    pub docket: Option<DocketV1>,
}

impl PetitionReadV1 {
    /// Confirm that the record refers to the requested identifiers.
    #[must_use]
    pub fn matches(&self, network: &NetworkId, facility: Id, case: Id) -> bool {
        self.network == *network
            && self.facility == facility
            && self.case == case
            && self.docket.as_ref().is_none_or(|d| {
                d.status.case == case
                    && d.status.received <= self.height
                    && d.materials.len() <= MAX_MATERIALS
                    && d.evidence != [0; 32]
                    && match d.attested_root {
                        None => d.status.phase != PetitionPhaseV1::Closed,
                        Some(root) => {
                            matches!(
                                d.status.phase,
                                PetitionPhaseV1::Hearing | PetitionPhaseV1::Closed
                            ) && root != [0; 32]
                                && root == d.status.record
                                && !d.materials.is_empty()
                        }
                    }
            })
    }
}

/// Results after service close, suppressing undersized cohorts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::governance::economics::reads::ParticipationReadV1")]
pub struct ParticipationReadV1 {
    /// Observed network.
    pub network: NetworkId,
    /// Committed height of the view.
    pub height: u64,
    /// Identifier of the governed facility.
    pub facility: Id,
    /// Aggregate observations only when eligible for publication.
    pub report: Option<ParticipationReportV1>,
    /// Procedure inactive, pending close, or inadequate cohort size.
    pub refusal: Option<RefusalV1>,
}

impl ParticipationReadV1 {
    /// Publish only a completed report or a procedural hold. Internal errors
    /// cannot masquerade as absence.
    ///
    /// # Errors
    /// Rejects a corrupt report or any unexpected execution refusal.
    pub fn project(
        network: NetworkId,
        height: u64,
        facility: Id,
        result: Result<ParticipationReportV1, RefusalV1>,
    ) -> Result<Self, RefusalV1> {
        let (report, refusal) = match result {
            Ok(r) => {
                let substitutes = r
                    .before_seal
                    .checked_add(r.after_seal)
                    .ok_or(RefusalV1::Evidence)?;
                if r.prepaid.invited < 2
                    || r.ordinary.invited < 2
                    || !r.prepaid.consistent()
                    || !r.ordinary.consistent()
                    || usize::from(r.prepaid.invited)
                        + usize::from(r.ordinary.invited)
                        + usize::from(substitutes)
                        > super::civic::MAX_CIVIC_ACCOUNTS
                    || r.alternates.is_some_and(|group| {
                        group.invited < 2
                            || group.invited != substitutes
                            || !group.consistent()
                            || group.paid != 0 && group.attended == 0
                    })
                {
                    return Err(RefusalV1::Evidence);
                }
                (Some(r), None)
            }
            Err(code @ (RefusalV1::Closed | RefusalV1::Pending | RefusalV1::Capacity)) => {
                (None, Some(code))
            }
            Err(code) => return Err(code),
        };
        Ok(Self {
            network,
            height,
            facility,
            report,
            refusal,
        })
    }
}

/// The caller's assigned arrangement, independent of a response or payment.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::governance::economics::reads::InvitationAssignmentV1")]
pub enum InvitationAssignmentV1 {
    /// Reimbursement after attendance.
    #[codec(index = 0)]
    Ordinary,
    /// Assigned advance in minor units. This does not report a balance due.
    #[codec(index = 1)]
    Advance(u64),
    /// Invited as a substitute.
    #[codec(index = 2)]
    Alternate,
}

/// Current experimental backing. No citizenship or voting rights are conveyed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::governance::economics::reads::CampaignBackingV1")]
pub struct CampaignBackingV1 {
    /// Backed amount in the facility's minor units.
    pub principal: u64,
    /// Whether personal funding has replaced the pool.
    pub personal: bool,
    /// Earliest return to the owner, subject to independently held obligations.
    pub withdraw_from: u64,
}

/// Only the verified caller's campaign assignments, without a roster or claims.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::governance::economics::reads::OwnParticipationV1")]
pub struct OwnParticipationV1 {
    /// Governed campaign commitment.
    pub campaign: Id,
    /// Exact allocation pulse and start of any backed tenure.
    pub slot: u64,
    /// Last service claim height, inclusive.
    pub service_end: u64,
    /// First height withholding this individual record.
    pub erase_from: u64,
    /// Original or replacement invitation, even if already answered.
    pub invitation: Option<InvitationAssignmentV1>,
    /// Current backing, independent of any invitation.
    pub backing: Option<CampaignBackingV1>,
}

/// Private response bound to the signing account, never a caller-supplied subject.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::governance::economics::reads::OwnParticipationReadV1")]
pub struct OwnParticipationReadV1 {
    /// Observed network.
    pub network: NetworkId,
    /// Committed height of the view.
    pub height: u64,
    /// Requested facility.
    pub facility: Id,
    /// Verified account of the signed request.
    pub account: AccountId,
    /// Absent for an unassigned caller, unknown facility or withheld record.
    pub assignment: Option<OwnParticipationV1>,
}

impl OwnParticipationReadV1 {
    /// Withhold personal records at the committed cutoff, including when no
    /// subsequent civic action has purged the underlying service rows.
    ///
    /// # Errors
    /// Rejects inconsistent assignments, clocks or principal amounts.
    pub fn project(
        network: NetworkId,
        height: u64,
        facility: Id,
        account: AccountId,
        assignment: Option<OwnParticipationV1>,
    ) -> Result<Self, RefusalV1> {
        let assignment = assignment.filter(|row| height < row.erase_from);
        if let Some(row) = assignment
            && (row.campaign == [0; 32]
                || row.slot == 0
                || row.slot > height
                || row.slot >= row.service_end
                || row.service_end >= row.erase_from
                || (row.invitation.is_none() && row.backing.is_none())
                || row.invitation == Some(InvitationAssignmentV1::Advance(0))
                || row.backing.is_some_and(|b| {
                    b.principal == 0
                        || b.withdraw_from <= row.slot
                        || (!b.personal && b.withdraw_from <= height)
                }))
        {
            return Err(RefusalV1::Evidence);
        }
        Ok(Self {
            network,
            height,
            facility,
            account,
            assignment,
        })
    }
}

/// Aggregate reserve measurements from a single accepted close.
/// No individual exit, institution or protected claim is published.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::governance::economics::reads::ReserveReadV1")]
pub struct ReserveReadV1 {
    /// Computed capital, liquidity and new-credit restriction.
    pub assessment: CapitalResultV1,
    /// Unfilled withdrawals, included in projected exits.
    pub queued: u64,
    /// Unmet stressed import need.
    pub import_gap: u64,
    /// Independent first-loss funds outside the pool.
    pub protection: u64,
}

/// Last committed guidance vintage. The schedule can contain protected draws
/// even when disputed inputs reduce the budget for new approvals to zero.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::governance::economics::reads::GuidanceV1")]
pub struct GuidanceV1 {
    /// Quarter of the observed close.
    pub quarter: u64,
    /// Published vintage for that close.
    pub version: u64,
    /// Exclusive expiry height.
    pub expires_at: u64,
    /// Open objection to the observation.
    pub disputed: bool,
    /// Prior excess issuance to discharge before new approvals.
    pub carry: u64,
    /// Braked guidance for the next quarter, before paying down carry.
    pub budget: u64,
    /// A disputed, unusably shallow or unassessable vintage has no accepted
    /// capital result.
    pub reserves: Option<ReserveReadV1>,
}

impl GuidanceV1 {
    fn consistent(self) -> bool {
        if self.version == 0 || self.expires_at == 0 {
            return false;
        }
        let Some(row) = self.reserves else {
            return self.budget == 0;
        };
        let a = row.assessment;
        !self.disputed
            && a.projected_exits >= row.queued
            && a.distributable <= a.headroom
            && (a.regime == RegimeV1::Green || a.distributable == 0)
            && (a.credit_bp != 0 || (self.budget == 0 && a.headroom == 0))
            && (a.equity >= 0 || a.regime == RegimeV1::Black)
            && (row.import_gap == 0 || a.regime >= RegimeV1::Red)
            && match a.regime {
                RegimeV1::Green => a.credit_bp == BASIS,
                RegimeV1::Yellow => a.credit_bp < BASIS,
                RegimeV1::Red | RegimeV1::Black => a.credit_bp == 0,
            }
    }
}

/// Public quantities independent of borrowers and other individual identities.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::governance::economics::reads::ExposureV1")]
pub struct ExposureV1 {
    /// The administrator has accepted the current mandate terms. The presence
    /// of money reserved for older obligations does not establish consent.
    pub administration_ready: bool,
    /// Open orders across all mandate revisions, including unresolved losses.
    pub live_orders: u64,
    /// Absent if the institution has no committed close.
    pub guidance: Option<GuidanceV1>,
}

/// Internal inputs for the public projection, with civic escrow already
/// deducted from custody at the observed revision.
pub type FacilitySummaryV1 = (MandateV1, EconomicActionV1, TotalsV1, u64, ExposureV1);

impl TotalsV1 {
    fn junior_open(&self, funding: FundingV1) -> Result<u64, RefusalV1> {
        if funding != FundingV1::Productive {
            return if self.junior_released == 0 && self.junior_undrawn == 0 {
                Ok(0)
            } else {
                Err(RefusalV1::Evidence)
            };
        }
        let repaid = self
            .returned
            .checked_sub(self.junior_recovered)
            .ok_or(RefusalV1::Evidence)?;
        self.junior_released
            .checked_sub(self.junior_lost)
            .and_then(|remaining| remaining.checked_sub(repaid))
            .ok_or(RefusalV1::Evidence)
    }

    /// Reconcile the funded and issued principal of one mandate or an entire
    /// facility. Recoveries are included in collections of their original rank.
    ///
    /// # Errors
    /// Refuses inconsistent sources, losses, collections, custody or exposure.
    pub fn validate_principal(&self, funding: FundingV1) -> Result<(), RefusalV1> {
        let t = self;
        let n = u128::from;
        let junior = t.junior_open(funding)?;
        let (collected, prefunded) = match funding {
            FundingV1::Productive => {
                if n(t.issued) + n(t.junior_released) != n(t.released)
                    || n(t.reserved_issue) + n(t.junior_undrawn) != n(t.undrawn)
                {
                    return Err(RefusalV1::Evidence);
                }
                (t.retired, t.junior_undrawn)
            }
            FundingV1::Subscribed if t.issued == 0 && t.reserved_issue == 0 => {
                (t.returned, t.undrawn)
            }
            _ => return Err(RefusalV1::Evidence),
        };
        if t.retired > t.issued
            || t.recovered > t.realized
            || t.recovered > collected
            || t.junior_recovered > t.junior_lost
            || t.junior_lost > t.junior_released
            || junior > t.outstanding
            || t.released.checked_add(t.undrawn).is_none()
        {
            return Err(RefusalV1::Evidence);
        }
        let senior = n(t.outstanding - junior);
        let exposure = senior + n(t.undrawn - t.junior_undrawn);
        // Any reduction of senior risk must be backed by separate first-loss
        // cash. Unused protection and deposits can leave more cash in custody.
        // Reserved income remains in custody but cannot back new principal.
        if senior + n(collected) + n(t.realized - t.recovered) != n(t.released - t.junior_released)
            || n(t.at_risk) > exposure
            || n(t.administration) + n(t.reserved_payouts) + n(prefunded) + exposure
                > n(t.custody) + n(t.at_risk)
        {
            return Err(RefusalV1::Evidence);
        }
        Ok(())
    }
}

/// Public facility amounts and legal authority at one committed revision.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::governance::economics::reads::FacilityHeadV1")]
pub struct FacilityHeadV1 {
    /// Immutable terms digest.
    pub mandate: Id,
    /// Governance revision of the mandate.
    pub sequence: u64,
    /// Last committed action, including suspension or termination.
    pub action: EconomicActionV1,
    /// First and last heights for new authorizations.
    pub starts: u64,
    /// Last authorization height.
    pub expires: u64,
    /// Mandatory review height.
    pub review: u64,
    /// Funding regime.
    pub funding: FundingV1,
    /// Authorized purpose.
    pub purpose: PurposeV1,
    /// Denomination and minor-unit scale.
    pub currency: CurrencyV1,
    /// Committed ceilings.
    pub limits: LimitsV1,
    /// Quantitative annex digest.
    pub annex: Id,
    /// Actual, reserved and historical financial balances excluding civic escrow.
    pub totals: TotalsV1,
    /// Facility operation revision.
    pub revision: u64,
    /// Active orders and the current guidance calculation, if available.
    pub exposure: ExposureV1,
}

impl FacilityHeadV1 {
    /// Unused lifetime issuance authority after all draw reservations. A positive
    /// balance confers no right to issue outside the mandate and period limits.
    ///
    /// # Errors
    /// Refuses a head with issue and reservations exceeding gross authority.
    pub fn unused_authority(&self) -> Result<u64, RefusalV1> {
        self.limits
            .gross_issue
            .checked_sub(self.totals.issued)
            .and_then(|room| room.checked_sub(self.totals.reserved_issue))
            .ok_or(RefusalV1::Evidence)
    }

    /// Issued money still in circulation, including unretired principal after loss.
    ///
    /// # Errors
    /// Refuses a head claiming more retirement than historical issue.
    pub fn net_unretired(&self) -> Result<u64, RefusalV1> {
        self.totals
            .issued
            .checked_sub(self.totals.retired)
            .ok_or(RefusalV1::Evidence)
    }

    /// Public loss still uncompensated after recovery. Recoveries never replenish authority.
    ///
    /// # Errors
    /// Refuses a head claiming more recovery than realized loss.
    pub fn uncompensated_loss(&self) -> Result<u64, RefusalV1> {
        self.totals
            .realized
            .checked_sub(self.totals.recovered)
            .ok_or(RefusalV1::Evidence)
    }

    /// Live funded junior principal after payments and write-offs. In a productive
    /// mandate, total capital returned includes subsequent junior recoveries.
    ///
    /// # Errors
    /// Refuses inconsistent repayment or recovery totals.
    pub fn junior_open(&self) -> Result<u64, RefusalV1> {
        self.totals.junior_open(self.funding)
    }

    /// Check the derived exposure balances without altering any historical amount.
    ///
    /// # Errors
    /// Refuses a head with an inconsistent issue, retirement or recovery history.
    pub fn validate_exposure(&self) -> Result<(), RefusalV1> {
        self.unused_authority()?;
        self.totals.validate_principal(self.funding)?;
        let t = self.totals;
        let l = self.limits;
        let n = u128::from;
        let loss_limit = l
            .loss
            .checked_add(l.replenishment)
            .ok_or(RefusalV1::Evidence)?;
        if n(t.outstanding) + n(t.undrawn) > n(l.outstanding)
            || n(t.released) + n(t.undrawn) > n(l.lifetime)
            || n(t.realized) + n(t.at_risk) > n(loss_limit)
            || self
                .exposure
                .guidance
                .is_some_and(|g| self.funding != FundingV1::Productive || !g.consistent())
        {
            return Err(RefusalV1::Evidence);
        }
        Ok(())
    }
}

/// Observation of one exact business identity, including typed absence.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::governance::economics::reads::FacilityReadV1")]
pub struct FacilityReadV1 {
    /// Observed network.
    pub network: NetworkId,
    /// Committed height of the view.
    pub height: u64,
    /// Queried facility.
    pub facility: Id,
    /// Account authenticated by the signed request, even on an absent head.
    pub account: AccountId,
    /// Absent for an uninstalled facility.
    pub head: Option<FacilityHeadV1>,
    /// Income reserved for the authenticated viewer alone. This includes any
    /// private civic payments and can exceed the public financial reserve.
    /// An observation confers no entitlement to payment.
    pub claimable: u64,
}

impl FacilityReadV1 {
    /// Prepare a partial or full claim against the exact reviewed mandate.
    /// An expired or suspended power can still discharge existing obligations.
    /// Only Core can resolve the signed claimant's balance and receiving limits.
    ///
    /// # Errors
    /// Refuses an absent or changed head, an inconsistent balance, inert
    /// identifiers, zero or more than the viewer's observed claimable amount.
    pub fn claim_operation(
        &self,
        reviewed: Id,
        operation: Id,
        amount: u64,
    ) -> Result<super::OperationV1, RefusalV1> {
        let head = self.head.as_ref().ok_or(RefusalV1::Closed)?;
        head.validate_exposure()?;
        if [self.facility, head.mandate, operation].contains(&[0; 32]) || amount == 0 {
            return Err(RefusalV1::InvalidTerms);
        }
        if head.mandate != reviewed {
            return Err(RefusalV1::Stale);
        }
        if amount > self.claimable {
            return Err(RefusalV1::Limit);
        }
        Ok(super::OperationV1 {
            facility: self.facility,
            mandate: head.mandate,
            business: self.facility,
            operation,
            prior: head.revision,
            action: super::ActionV1::ClaimReserved(amount),
        })
    }

    /// Bind a reviewed civic request to the latest observed terms and revision.
    /// The caller provides a fresh operation identifier. Transaction signature,
    /// applicable deadline, conflict and role checks remain mandatory in Core.
    ///
    /// # Errors
    /// Rejects missing facilities, inert identifiers and excessive payloads.
    pub fn civic_operation(
        &self,
        operation: Id,
        request: &super::civic::CivicActionV1,
    ) -> Result<super::OperationV1, RefusalV1> {
        let head = self.head.as_ref().ok_or(RefusalV1::Closed)?;
        head.validate_exposure()?;
        if self.facility == [0; 32] || head.mandate == [0; 32] || operation == [0; 32] {
            return Err(RefusalV1::InvalidTerms);
        }
        let bytes = super::frame(request)?;
        if bytes.len() > super::civic::MAX_CIVIC_COMMAND_BYTES {
            return Err(RefusalV1::Limit);
        }
        Ok(super::OperationV1 {
            facility: self.facility,
            mandate: head.mandate,
            business: self.facility,
            operation,
            prior: head.revision,
            action: super::ActionV1::Civic(bytes),
        })
    }

    /// Bind a committed head to its exact index and remove private records.
    ///
    /// # Errors
    /// Refuses an invalid mandate or a row indexed under the wrong facility.
    pub fn project(
        network: NetworkId,
        height: u64,
        facility: Id,
        account: AccountId,
        row: Option<FacilitySummaryV1>,
    ) -> Result<Self, RefusalV1> {
        let head = if let Some((m, action, totals, revision, exposure)) = row {
            if m.facility != facility {
                return Err(RefusalV1::Evidence);
            }
            let head = FacilityHeadV1 {
                mandate: m.id()?,
                sequence: m.sequence,
                action,
                starts: m.starts,
                expires: m.expires,
                review: m.review,
                funding: m.funding,
                purpose: m.purpose,
                currency: m.currency,
                limits: m.limits,
                annex: m.annex,
                totals,
                revision,
                exposure,
            };
            head.validate_exposure()?;
            Some(head)
        } else {
            None
        };
        Ok(Self {
            network,
            height,
            facility,
            account,
            head,
            claimable: 0,
        })
    }
}

/// Disposition of the local draw associated with a non-atomic exchange.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::governance::economics::reads::ExternalDispositionV1")]
pub enum ExternalDispositionV1 {
    /// No payment, cancellation or completed reconciliation.
    Open,
    /// The local draw was paid.
    Released,
    /// External reconciliation or closure rules exclude further payment.
    Cancelled,
}

/// Public role and status of one outside bill. The original contracting
/// parties can look up the account for this role in their private terms.
/// The proposed risk allocation binds only after all consents are present.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::governance::economics::reads::ExternalClaimV1")]
pub struct ExternalClaimV1 {
    /// Inclusive release deadline in block heights.
    pub deadline: u64,
    /// Buyer accepted these terms.
    pub local_consent: bool,
    /// Common authority accepted these terms.
    pub common_consent: bool,
    /// Absent for a domestic contract. A named counterparty must sign separately.
    pub foreign_consent: Option<bool>,
    /// Commercial party carrying the residual risk under the agreed terms.
    pub residual_risk: SettlementRiskV1,
    /// Both bills have executable cover and the finding has not been cancelled.
    pub backed: bool,
    /// Custody or compensation finding, distinct from payment of the draw.
    pub finality: Option<FinalityV1>,
    /// The milestone has an unresolved objection.
    pub contested: bool,
    /// Disposition of the draw.
    pub disposition: ExternalDispositionV1,
}

impl ExternalClaimV1 {
    /// All required parties accepted the same bill and risk allocation.
    #[must_use]
    pub fn accepted(&self) -> bool {
        self.local_consent && self.common_consent && self.foreign_consent != Some(false)
    }
}

/// Servicing position at a committed height. No parties, quotes, evidence or
/// authorizations are included.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::governance::economics::reads::OrderStatusV1")]
pub struct OrderStatusV1 {
    /// Persistent facility.
    pub facility: Id,
    /// Mandate digest binding the original terms.
    pub mandate: Id,
    /// Business identity of the financed order.
    pub order: Id,
    /// Committed order revision.
    pub revision: u64,
    /// Last committed transition, independent of arrears.
    pub stage: StageV1,
    /// Last on-time repayment height.
    pub due: u64,
    /// Outstanding principal strictly after the due height, otherwise zero.
    pub arrears: u64,
    /// Open receivable.
    pub outstanding: u64,
    /// Approved draws still available.
    pub undrawn: u64,
    /// Historical written-off principal.
    pub lost: u64,
    /// Cash recovered against the write-off.
    pub recovered: u64,
    /// Servicing fees already paid.
    pub fees_paid: u64,
    /// Fee explicitly surrendered by the original payee after sunset, never income.
    pub fee_waived: u64,
    /// Remaining locked first-loss funds, separate from subordinated credit.
    pub protection: u64,
    /// Outstanding junior amount included in total outstanding principal.
    pub junior_open: u64,
    /// Existing junior funds included in undrawn principal.
    pub junior_undrawn: u64,
    /// Written-off junior principal, outside the public loss budget.
    pub junior_lost: u64,
    /// Cash recovered against junior losses, after senior collections.
    pub junior_recovered: u64,
    /// Number of foreign claims still awaiting local payment or cancellation.
    pub unresolved_external_claims: u64,
    /// Milestones awaiting finality, including those without a foreign invoice.
    pub pending_settlements: u64,
    /// Recorded final funds or guarantees, including already paid milestones.
    pub covered_settlements: u64,
    /// Explicit findings that settlement expired without finality.
    pub expired_settlements: u64,
    /// Independently confirmed compensation following uncertain settlement.
    pub compensated_settlements: u64,
    /// Unresolved objections, counted independently of settlement status.
    pub contested_claims: u64,
    /// Outside bills, by the original schedule index. No identities or evidence.
    pub external: [Option<ExternalClaimV1>; 16],
}

impl OrderStatusV1 {
    // Called only for a commissioning observation. Domestic draws are
    // anonymous in this projection. Their exact amounts and release dates
    // require the original schedule.
    fn valid_commissioning(&self, height: u64) -> bool {
        // Apply, two provider responses, Choose, five approvals, Subscribe,
        // Reserve and Start. Count one Reconcile per finding, plus Pending
        // before compensation. Raw counters may still be out of bounds.
        let mut operations = 12_u128
            + u128::from(self.covered_settlements)
            + u128::from(self.expired_settlements)
            + 2 * u128::from(self.compensated_settlements);
        let mut released = 0_u128;
        let mut cancelled_covered = 0;
        let mut expired = self.expired_settlements != 0 || self.compensated_settlements != 0;
        for bill in self.external.iter().flatten() {
            if bill
                .deadline
                .checked_add(2)
                .is_none_or(|first| first > self.due)
            {
                return false;
            }
            let consents = u128::from(bill.local_consent)
                + u128::from(bill.common_consent)
                + u128::from(bill.foreign_consent == Some(true));
            operations += consents;
            if bill.finality == Some(FinalityV1::Covered) {
                // At least one backing action followed by Finalize.
                operations += 2;
            }
            match bill.disposition {
                ExternalDispositionV1::Released => released += 1,
                ExternalDispositionV1::Cancelled => {
                    expired = true;
                    // Even termination preserves a nonempty settlement
                    // book through its deadline. An empty book can lapse
                    // early. After the deadline consents alone can expire
                    // without an explicit cancellation.
                    if consents != 0 && height <= bill.deadline {
                        return false;
                    }
                    if bill.finality == Some(FinalityV1::Covered) {
                        // A backed book also needs an explicit cancellation.
                        operations += 1;
                        cancelled_covered += 1;
                    }
                }
                ExternalDispositionV1::Open => return false,
            }
        }
        // Inspect and Release at least once. One Expire may void multiple
        // unpaid claims. Historical coverage of a void claim funds no release.
        operations += 2 * released.max(1) + u128::from(expired);
        u128::from(self.revision) >= operations
            && (cancelled_covered == 0 || self.covered_settlements > cancelled_covered)
    }

    // Domestic draws can contribute to each finality count as well.
    // Every unresolved outside bill must be represented exactly once.
    fn valid_external(&self, height: u64) -> bool {
        let mut open = 0;
        let mut contested = 0;
        let mut pending = 0;
        let mut covered = 0;
        let mut expired = 0;
        let mut compensated = 0;
        for bill in self.external.iter().flatten() {
            if bill.deadline == 0
                || bill.deadline > self.due
                || (bill.residual_risk == SettlementRiskV1::Foreign
                    && bill.foreign_consent.is_none())
                // Cancellation withdraws executable cover. A historical finding
                // of coverage still requires the original parties' consents.
                || ((bill.backed || bill.finality == Some(FinalityV1::Covered))
                    && !bill.accepted())
                || (matches!(self.stage, StageV1::Quoting | StageV1::Selected)
                    && (bill.disposition != ExternalDispositionV1::Open
                        || bill.local_consent
                        || bill.common_consent
                        || bill.foreign_consent == Some(true)))
                || (bill.finality == Some(FinalityV1::Expired) && height <= bill.deadline)
            {
                return false;
            }
            match bill.disposition {
                ExternalDispositionV1::Open => {
                    if !matches!(
                        self.stage,
                        StageV1::Quoting | StageV1::Selected | StageV1::Reserved | StageV1::Working
                    ) || (bill.finality == Some(FinalityV1::Covered) && !bill.backed)
                    {
                        return false;
                    }
                    open += 1;
                }
                ExternalDispositionV1::Released => {
                    if !bill.backed || bill.contested || bill.finality != Some(FinalityV1::Covered)
                    {
                        return false;
                    }
                }
                ExternalDispositionV1::Cancelled if bill.backed => return false,
                ExternalDispositionV1::Cancelled => {}
            }
            contested += u64::from(bill.contested);
            match bill.finality {
                Some(FinalityV1::Covered) => covered += 1,
                Some(FinalityV1::Pending) => pending += 1,
                Some(FinalityV1::Expired) => expired += 1,
                Some(FinalityV1::Compensated) => compensated += 1,
                None => {}
            }
        }
        open == self.unresolved_external_claims
            && contested <= self.contested_claims
            && pending <= self.pending_settlements
            && covered <= self.covered_settlements
            && expired <= self.expired_settlements
            && compensated <= self.compensated_settlements
    }
}

/// Observation of a specific order, including typed absence.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::governance::economics::reads::OrderReadV1")]
pub struct OrderReadV1 {
    /// Observed network.
    pub network: NetworkId,
    /// Committed height of the view.
    pub height: u64,
    /// Exact queried order identifier.
    pub order: Id,
    /// Current public status, absent for an unknown order.
    pub status: Option<OrderStatusV1>,
}

impl OrderReadV1 {
    /// Bind a servicing position to its lookup key and the same committed clock.
    ///
    /// # Errors
    /// Refuses mismatched keys, impossible recoveries, invalid milestone counts
    /// and inconsistent arrears.
    pub fn project(
        network: NetworkId,
        height: u64,
        order: Id,
        status: Option<OrderStatusV1>,
    ) -> Result<Self, RefusalV1> {
        if let Some(s) = status {
            let arrears = if height > s.due { s.outstanding } else { 0 };
            // CommitmentV1 permits sixteen milestones. Each has at most one
            // finality status. Objections and foreign claims may overlap it.
            let settlements = u128::from(s.pending_settlements)
                + u128::from(s.covered_settlements)
                + u128::from(s.expired_settlements)
                + u128::from(s.compensated_settlements);
            if !s.valid_external(height)
                || s.order != order
                || (s.fee_waived != 0
                    && (s.fees_paid != 0
                        || s.stage != StageV1::Closed
                        || s.lost != 0
                        || s.junior_lost != 0
                        || s.outstanding != 0
                        || s.undrawn != 0))
                || s.stage == StageV1::Facility
                || (s.stage == StageV1::Commissioning
                    && (s.protection == 0
                        || s.covered_settlements == 0
                        || s.due == u64::MAX
                        || !s.valid_commissioning(height)
                        || s.undrawn != 0
                        || s.outstanding == 0
                        || s.lost != 0
                        || s.junior_lost != 0
                        || s.junior_open != 0
                        || s.fees_paid != 0))
                || s.recovered > s.lost
                || s.junior_open > s.outstanding
                || s.junior_undrawn > s.undrawn
                || s.junior_recovered > s.junior_lost
                || settlements
                    + s.external
                        .iter()
                        .flatten()
                        .filter(|bill| bill.finality.is_none())
                        .count() as u128
                    > 16
                || s.contested_claims > 16
                || s.unresolved_external_claims > 16
                || s.stage != StageV1::Working
                    && (s.pending_settlements != 0 || s.contested_claims != 0)
                || matches!(
                    s.stage,
                    StageV1::Quoting | StageV1::Selected | StageV1::Reserved
                ) && settlements != 0
                || s.arrears != arrears
            {
                return Err(RefusalV1::Evidence);
            }
        }
        Ok(Self {
            network,
            height,
            order,
            status,
        })
    }
}

/// Public outcome. Civic transfer identities, service details, ballots and
/// borrower evidence cannot be carried by this record.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::governance::economics::reads::PublicReceiptV1")]
pub struct PublicReceiptV1 {
    /// Financial request digest, withheld for every civic action to prevent
    /// matching a guessed participant or a low-entropy service choice.
    pub request: Option<Id>,
    /// Persistent facility.
    pub facility: Id,
    /// Exact governing terms.
    pub mandate: Id,
    /// Business identity.
    pub business: Id,
    /// Settlement height.
    pub height: u64,
    /// New revision.
    pub revision: u64,
    /// Order state after execution.
    pub stage: StageV1,
    /// Balances after financial execution, excluding civic escrow at that
    /// revision. Civic receipts omit balances altogether.
    pub totals: Option<TotalsV1>,
    /// Public remedy status including appeal clocks, when applicable.
    pub petition: Option<PetitionStatusV1>,
}

/// Signed query observation of an exact operation, including typed absence.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::governance::economics::reads::ReceiptReadV1")]
pub struct ReceiptReadV1 {
    /// Observed network.
    pub network: NetworkId,
    /// Committed height of the view.
    pub height: u64,
    /// Queried operation.
    pub operation: Id,
    /// Absent if this operation has no committed receipt.
    pub receipt: Option<PublicReceiptV1>,
}

impl ReceiptReadV1 {
    /// Decode a civic envelope only to extract a public petition. Never forward
    /// arbitrary bytes or disbursement details to an observer.
    ///
    /// # Errors
    /// Refuses an inconsistent height, index, or malformed civic record.
    pub fn project(
        network: NetworkId,
        height: u64,
        operation: Id,
        row: Option<FacilityReceiptV1>,
    ) -> Result<Self, RefusalV1> {
        let receipt = if let Some(r) = row {
            if r.operation != operation || r.height > height {
                return Err(RefusalV1::Evidence);
            }
            let financial = r.civic.is_none();
            let petition = if let Some(bytes) = r.civic {
                let civic: CivicReceiptV1 = read_frame(&bytes)?;
                if civic.height != r.height
                    || r.stage != StageV1::Facility
                    || r.business != r.facility
                {
                    return Err(RefusalV1::Evidence);
                }
                civic.petition.map(public_petition_status)
            } else {
                None
            };
            Some(PublicReceiptV1 {
                request: financial.then_some(r.request),
                facility: r.facility,
                mandate: r.mandate,
                business: r.business,
                height: r.height,
                revision: r.revision,
                stage: r.stage,
                totals: financial.then_some(r.totals),
                petition,
            })
        } else {
            None
        };
        Ok(Self {
            network,
            height,
            operation,
            receipt,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        block::BlockHeader,
        governance::economics::{civic::CivicTransferV1, frame, sample_mandate},
    };
    use iroha_crypto::{Hash, HashOf};

    #[test]
    fn own_participation_is_bound_to_the_signer_and_withheld_at_erasure() {
        let network = NetworkId::from_genesis_hash(HashOf::<BlockHeader>::from_untyped_unchecked(
            Hash::prehashed([19; 32]),
        ));
        let m = sample_mandate();
        let row = OwnParticipationV1 {
            campaign: [7; 32],
            slot: 10,
            service_end: 20,
            erase_from: 25,
            invitation: Some(InvitationAssignmentV1::Advance(20)),
            backing: Some(CampaignBackingV1 {
                principal: 500,
                personal: false,
                withdraw_from: 30,
            }),
        };
        let project = |at, row| {
            OwnParticipationReadV1::project(network, at, m.facility, m.manager.clone(), row)
        };
        let current = project(24, Some(row)).unwrap();
        assert_eq!(current.account, m.manager);
        assert_eq!(current.assignment, Some(row));
        assert_eq!(
            read_frame::<OwnParticipationReadV1>(&frame(&current).unwrap()),
            Ok(current)
        );
        assert_eq!(project(25, Some(row)), project(25, None));
        assert_eq!(project(9, Some(row)), Err(RefusalV1::Evidence));
        let mut invalid = row;
        invalid.backing.as_mut().unwrap().withdraw_from = 24;
        assert_eq!(project(24, Some(invalid)), Err(RefusalV1::Evidence));
        invalid.backing.as_mut().unwrap().personal = true;
        assert!(project(24, Some(invalid)).is_ok());
        invalid.invitation = Some(InvitationAssignmentV1::Advance(0));
        assert_eq!(project(24, Some(invalid)), Err(RefusalV1::Evidence));
    }

    #[test]
    fn civic_drafts_bind_the_facility_and_current_revision() {
        use crate::governance::economics::{ActionV1, civic::CivicActionV1};
        let network = NetworkId::from_genesis_hash(HashOf::<BlockHeader>::from_untyped_unchecked(
            Hash::prehashed([19; 32]),
        ));
        let mandate = sample_mandate();
        let facility = mandate.facility;
        let row = (
            mandate,
            EconomicActionV1::Grant,
            TotalsV1::default(),
            7,
            ExposureV1::default(),
        );
        let mut view =
            FacilityReadV1::project(network, 45, facility, row.0.manager.clone(), Some(row))
                .unwrap();
        let action = CivicActionV1::ReturnSubscription(sample_mandate().manager);
        let request = view.civic_operation([12; 32], &action).unwrap();
        assert_eq!(request.business, facility);
        assert_eq!(request.prior, 7);
        assert_eq!(request.operation, [12; 32]);
        assert_eq!(request.mandate, view.head.as_ref().unwrap().mandate);
        assert_eq!(request.action, ActionV1::Civic(frame(&action).unwrap()));
        assert_eq!(
            view.civic_operation([0; 32], &action),
            Err(RefusalV1::InvalidTerms)
        );
        view.head = None;
        assert_eq!(
            view.civic_operation([12; 32], &action),
            Err(RefusalV1::Closed)
        );
    }

    #[test]
    fn claim_binds_only_the_signers_amount_and_observed_revision() {
        use crate::governance::economics::{ActionV1, OperationV1};
        let network = NetworkId::from_genesis_hash(HashOf::<BlockHeader>::from_untyped_unchecked(
            Hash::prehashed([19; 32]),
        ));
        let m = sample_mandate();
        let id = m.id().unwrap();
        let facility = m.facility;
        let totals = TotalsV1 {
            custody: 3,
            reserved_payouts: 3,
            ..Default::default()
        };
        let row = (
            m,
            EconomicActionV1::Terminate,
            totals,
            14,
            ExposureV1::default(),
        );
        let mut view =
            FacilityReadV1::project(network, 700, facility, row.0.manager.clone(), Some(row))
                .unwrap();
        let operation = [12; 32];
        assert_eq!(view.claimable, 0);
        assert_eq!(
            view.claim_operation(id, operation, 1),
            Err(RefusalV1::Limit)
        );
        // A viewer may also be owed private civic income.
        view.claimable = 8;
        assert_eq!(
            read_frame::<FacilityReadV1>(&frame(&view).unwrap()),
            Ok(view.clone())
        );
        for amount in [1, 8] {
            let request = view.claim_operation(id, operation, amount).unwrap();
            assert_eq!(
                request,
                OperationV1 {
                    facility,
                    business: facility,
                    mandate: id,
                    operation,
                    prior: 14,
                    action: ActionV1::ClaimReserved(amount),
                }
            );
            assert_eq!(
                read_frame::<OperationV1>(&frame(&request).unwrap()),
                Ok(request)
            );
        }
        assert_eq!(
            view.claim_operation(id, operation, 0),
            Err(RefusalV1::InvalidTerms)
        );
        assert_eq!(
            view.claim_operation(id, [0; 32], 1),
            Err(RefusalV1::InvalidTerms)
        );
        assert_eq!(
            view.claim_operation([17; 32], operation, 1),
            Err(RefusalV1::Stale)
        );
        assert_eq!(
            view.claim_operation(id, operation, 9),
            Err(RefusalV1::Limit)
        );
        view.head.as_mut().unwrap().totals.custody -= 1;
        assert_eq!(
            view.claim_operation(id, operation, 1),
            Err(RefusalV1::Evidence)
        );
        view.head = None;
        assert_eq!(
            view.claim_operation(id, operation, 1),
            Err(RefusalV1::Closed)
        );
    }

    #[test]
    fn reserved_income_cannot_back_undrawn_principal_or_first_loss() {
        for funding in [FundingV1::Subscribed, FundingV1::Productive] {
            let mut t = TotalsV1 {
                administration: 4,
                reserved_payouts: 7,
                undrawn: 10,
                at_risk: 8,
                custody: 4 + 7 + 2,
                ..Default::default()
            };
            if funding == FundingV1::Subscribed {
                t.custody += t.undrawn;
            } else {
                t.reserved_issue = t.undrawn;
            }
            assert_eq!(t.validate_principal(funding), Ok(()));
            t.reserved_payouts += 1;
            assert_eq!(t.validate_principal(funding), Err(RefusalV1::Evidence));
            t.reserved_payouts = u64::MAX;
            t.custody = u64::MAX;
            assert_eq!(t.validate_principal(funding), Err(RefusalV1::Evidence));
        }
    }

    #[test]
    fn principal_reconciles_each_source_and_the_remaining_risk() {
        let paid = TotalsV1 {
            released: 100,
            returned: 65,
            outstanding: 20,
            realized: 20,
            recovered: 5,
            custody: 14,
            administration: 4,
            undrawn: 10,
            at_risk: 30,
            ..Default::default()
        };
        let funded = |t: TotalsV1| t.validate_principal(FundingV1::Subscribed);
        assert_eq!(funded(paid), Ok(()));
        for bad in [
            TotalsV1 {
                returned: 64,
                ..paid
            },
            TotalsV1 { issued: 1, ..paid },
            TotalsV1 { retired: 1, ..paid },
            TotalsV1 {
                reserved_issue: 1,
                ..paid
            },
            TotalsV1 {
                custody: 13,
                ..paid
            },
            TotalsV1 {
                at_risk: 31,
                ..paid
            },
            // Net figures still add up, but actual collections cannot
            // include five recovered units if only four ever returned.
            TotalsV1 {
                returned: 4,
                outstanding: 81,
                ..paid
            },
            TotalsV1 {
                returned: u64::MAX,
                ..paid
            },
        ] {
            assert_eq!(funded(bad), Err(RefusalV1::Evidence));
        }
        let issued = TotalsV1 {
            issued: 90,
            retired: 61,
            returned: 4,
            junior_released: 10,
            junior_undrawn: 2,
            reserved_issue: 8,
            at_risk: 22,
            custody: 6,
            ..paid
        };
        let productive = |t: TotalsV1| t.validate_principal(FundingV1::Productive);
        assert_eq!(productive(issued), Ok(()));
        for bad in [
            TotalsV1 {
                issued: 91,
                ..issued
            },
            TotalsV1 {
                reserved_issue: 9,
                ..issued
            },
            TotalsV1 {
                custody: 5,
                ..issued
            },
            TotalsV1 {
                at_risk: 23,
                ..issued
            },
            TotalsV1 {
                retired: 4,
                outstanding: 77,
                ..issued
            },
            TotalsV1 {
                retired: 54,
                returned: 11,
                ..issued
            },
        ] {
            assert_eq!(productive(bad), Err(RefusalV1::Evidence));
        }
    }

    #[test]
    fn protection_cannot_reuse_administration_or_undrawn_funds() {
        for funding in [FundingV1::Subscribed, FundingV1::Productive] {
            let mut t = TotalsV1 {
                administration: 4,
                undrawn: 100,
                custody: 104,
                ..Default::default()
            };
            if funding == FundingV1::Productive {
                t.junior_undrawn = 20;
                t.reserved_issue = 80;
            } else {
                t.custody += 100;
            }
            assert_eq!(t.validate_principal(funding), Ok(()));
            t.custody -= 1;
            assert_eq!(t.validate_principal(funding), Err(RefusalV1::Evidence));
            t.at_risk = 1;
            assert_eq!(t.validate_principal(funding), Ok(()));
            // Cancellation can reduce exposure before excess protection returns.
            t.custody += 2;
            assert_eq!(t.validate_principal(funding), Ok(()));
        }
        let mut t = TotalsV1 {
            custody: u64::MAX,
            undrawn: u64::MAX,
            at_risk: u64::MAX,
            ..Default::default()
        };
        assert_eq!(t.validate_principal(FundingV1::Subscribed), Ok(()));
        t.at_risk -= 1;
        assert_eq!(
            t.validate_principal(FundingV1::Subscribed),
            Err(RefusalV1::Evidence)
        );
    }

    #[test]
    fn projections_keep_reserved_issue_paid_losses_and_recoveries_separate() {
        let network = NetworkId::from_genesis_hash(HashOf::<BlockHeader>::from_untyped_unchecked(
            Hash::prehashed([4; 32]),
        ));
        let mandate = sample_mandate();
        let facility = mandate.facility;
        let row = (
            mandate,
            EconomicActionV1::Grant,
            TotalsV1::default(),
            1,
            ExposureV1::default(),
        );
        let mut h =
            FacilityReadV1::project(network, 100, facility, row.0.manager.clone(), Some(row))
                .unwrap()
                .head
                .unwrap();
        h.funding = FundingV1::Productive;
        h.limits.gross_issue = 500;
        assert!(h.exposure.guidance.is_none());
        assert!(!h.exposure.administration_ready);
        h.exposure = ExposureV1 {
            administration_ready: true,
            live_orders: 2,
            guidance: Some(GuidanceV1 {
                quarter: 1,
                version: 2,
                expires_at: 300,
                disputed: true,
                reserves: None,
                carry: 125,
                budget: 0,
            }),
        };
        h.totals = TotalsV1 {
            issued: 300,
            outstanding: 196,
            released: 315,
            undrawn: 125,
            returned: 11,
            reserved_issue: 125,
            retired: 75,
            realized: 60,
            recovered: 30,
            junior_released: 15,
            junior_lost: 14,
            junior_recovered: 11,
            administration: h.limits.administration,
            custody: h.limits.administration + 320,
            ..Default::default()
        };
        assert_eq!(h.validate_exposure(), Ok(()));
        assert_eq!(h.unused_authority(), Ok(75));
        assert_eq!(h.net_unretired(), Ok(225));
        assert_eq!(h.uncompensated_loss(), Ok(30));
        assert_eq!(h.junior_open(), Ok(1));
        let mut exact = h.clone();
        exact.limits.gross_issue = 425;
        exact.limits.period_issue = 300;
        exact.limits.cluster = 320;
        exact.limits.outstanding = 321;
        exact.limits.lifetime = 440;
        exact.limits.loss = 60;
        assert_eq!(exact.validate_exposure(), Ok(()));
        for limits in [
            LimitsV1 {
                outstanding: 320,
                ..exact.limits
            },
            LimitsV1 {
                lifetime: 439,
                ..exact.limits
            },
            LimitsV1 {
                loss: 59,
                ..exact.limits
            },
            LimitsV1 {
                replenishment: u64::MAX,
                ..exact.limits
            },
        ] {
            let mut exceeded = exact.clone();
            exceeded.limits = limits;
            assert_eq!(exceeded.validate_exposure(), Err(RefusalV1::Evidence));
        }
        assert_eq!(
            read_frame::<FacilityHeadV1>(&frame(&h).unwrap()).unwrap(),
            h
        );
        h.totals.returned = 12;
        assert_eq!(h.junior_open(), Ok(0));
        assert_eq!(h.validate_exposure(), Err(RefusalV1::Evidence));
        h.totals.outstanding -= 1;
        assert_eq!(h.validate_exposure(), Ok(()));
        h.totals.outstanding += 1;
        h.totals.returned = 10;
        assert_eq!(h.junior_open(), Err(RefusalV1::Evidence));
        h.totals.returned = 11;
        h.exposure.guidance.as_mut().unwrap().budget = 100;
        assert_eq!(h.validate_exposure(), Err(RefusalV1::Evidence));
        let mut g = h.exposure.guidance.unwrap();
        g.budget = 0;
        g.reserves = Some(ReserveReadV1 {
            queued: 4,
            protection: 5,
            import_gap: 1,
            assessment: CapitalResultV1 {
                equity: -1,
                liquid: 2,
                projected_exits: 4,
                headroom: 0,
                distributable: 0,
                regime: RegimeV1::Black,
                credit_bp: 0,
            },
        });
        assert!(!g.consistent());
        g.disputed = false;
        assert!(g.consistent());
        assert_eq!(read_frame::<GuidanceV1>(&frame(&g).unwrap()), Ok(g));
        let mut altered = g;
        altered.reserves.as_mut().unwrap().assessment.credit_bp = BASIS;
        assert!(!altered.consistent());
        altered = g;
        altered.reserves.as_mut().unwrap().queued += 1;
        assert!(!altered.consistent());
        h.exposure.guidance = Some(g);
        h.totals.junior_recovered = 15;
        assert_eq!(h.validate_exposure(), Err(RefusalV1::Evidence));
        h.totals.reserved_issue = u64::MAX;
        h.totals.retired = 301;
        h.totals.recovered = 61;
        assert_eq!(h.unused_authority(), Err(RefusalV1::Evidence));
        assert_eq!(h.net_unretired(), Err(RefusalV1::Evidence));
        assert_eq!(h.uncompensated_loss(), Err(RefusalV1::Evidence));
    }

    fn current_order() -> (NetworkId, OrderStatusV1) {
        let network = NetworkId::from_genesis_hash(HashOf::<BlockHeader>::from_untyped_unchecked(
            Hash::prehashed([5; 32]),
        ));
        let status = OrderStatusV1 {
            order: [8; 32],
            facility: [9; 32],
            mandate: [10; 32],
            revision: 7,
            stage: StageV1::Current,
            due: 88,
            arrears: 0,
            outstanding: 100,
            undrawn: 0,
            lost: 0,
            recovered: 0,
            fees_paid: 3,
            fee_waived: 0,
            protection: 40,
            junior_open: 10,
            junior_undrawn: 0,
            junior_lost: 0,
            junior_recovered: 0,
            unresolved_external_claims: 0,
            pending_settlements: 0,
            covered_settlements: 1,
            expired_settlements: 1,
            compensated_settlements: 1,
            contested_claims: 0,
            external: [None; 16],
        };
        (network, status)
    }

    #[test]
    fn commissioning_preserves_any_external_consent_through_the_claim_deadline() {
        let (network, current) = current_order();
        let empty = ExternalClaimV1 {
            deadline: 30,
            local_consent: false,
            common_consent: false,
            foreign_consent: Some(false),
            residual_risk: SettlementRiskV1::Foreign,
            backed: false,
            finality: None,
            contested: false,
            disposition: ExternalDispositionV1::Cancelled,
        };
        let observe = |height, bill, revision| {
            let mut status = OrderStatusV1 {
                revision,
                stage: StageV1::Commissioning,
                expired_settlements: 0,
                compensated_settlements: 0,
                fees_paid: 0,
                junior_open: 0,
                ..current
            };
            status.external[0] = Some(bill);
            OrderReadV1::project(network, height, status.order, Some(status))
        };
        // One domestic release, plus Expire on an extinguished mandate.
        assert!(observe(29, empty, 16).is_ok());
        assert!(observe(30, empty, 16).is_ok());
        for consent in [
            ExternalClaimV1 {
                local_consent: true,
                ..empty
            },
            ExternalClaimV1 {
                common_consent: true,
                ..empty
            },
            ExternalClaimV1 {
                foreign_consent: Some(true),
                ..empty
            },
        ] {
            assert_eq!(observe(29, consent, 17), Err(RefusalV1::Evidence));
            assert_eq!(observe(30, consent, 17), Err(RefusalV1::Evidence));
            assert!(observe(31, consent, 17).is_ok());
        }
    }

    #[test]
    fn projections_bind_order_arrears_to_the_read_height_and_keep_the_last_stage() {
        let (network, mut s) = current_order();
        let order = s.order;
        let observe = |height, row| OrderReadV1::project(network, height, order, row);
        assert!(observe(99, None).unwrap().status.is_none());
        assert_eq!(observe(88, Some(s)).unwrap().status, Some(s));
        assert_eq!(observe(89, Some(s)), Err(RefusalV1::Evidence));
        s.arrears = 100;
        assert_eq!(observe(88, Some(s)), Err(RefusalV1::Evidence));
        let view = observe(89, Some(s)).unwrap();
        assert_eq!(view.status.unwrap().stage, StageV1::Current);
        assert_eq!(read_frame::<OrderReadV1>(&frame(&view).unwrap()), Ok(view));
        let mut plant = OrderStatusV1 {
            revision: 15,
            stage: StageV1::Commissioning,
            expired_settlements: 0,
            compensated_settlements: 0,
            fees_paid: 0,
            junior_open: 0,
            ..s
        };
        let waiting = observe(89, Some(plant)).unwrap();
        assert_eq!(
            read_frame::<OrderReadV1>(&frame(&waiting).unwrap()),
            Ok(waiting)
        );
        for impossible in [
            OrderStatusV1 {
                revision: 14,
                ..plant
            },
            OrderStatusV1 {
                protection: 0,
                ..plant
            },
            OrderStatusV1 {
                covered_settlements: 0,
                ..plant
            },
        ] {
            assert_eq!(observe(89, Some(impossible)), Err(RefusalV1::Evidence));
        }
        plant.undrawn = 1;
        assert_eq!(observe(89, Some(plant)), Err(RefusalV1::Evidence));
        plant.undrawn = 0;
        plant.outstanding = 0;
        plant.arrears = 0;
        assert_eq!(observe(89, Some(plant)), Err(RefusalV1::Evidence));
        let mut position = s;
        let bill = ExternalClaimV1 {
            deadline: 75,
            local_consent: true,
            common_consent: true,
            foreign_consent: Some(true),
            residual_risk: SettlementRiskV1::Foreign,
            backed: true,
            finality: Some(FinalityV1::Covered),
            contested: false,
            disposition: ExternalDispositionV1::Released,
        };
        position.external[15] = Some(bill);
        let mut cancelled = position;
        let historical = ExternalClaimV1 {
            disposition: ExternalDispositionV1::Cancelled,
            backed: false,
            ..bill
        };
        cancelled.external[15] = Some(historical);
        assert!(observe(89, Some(cancelled)).is_ok());

        let mut imported = waiting.status.unwrap();
        imported.revision = 20; // Three consents, one pledge and Finalize.
        imported.external[0] = Some(ExternalClaimV1 {
            deadline: imported.due - 2,
            ..bill
        });
        assert!(observe(89, Some(imported)).is_ok());
        imported.revision -= 1;
        assert_eq!(observe(89, Some(imported)), Err(RefusalV1::Evidence));
        imported.revision = 23;
        imported.external[0].as_mut().unwrap().deadline += 1;
        assert_eq!(observe(89, Some(imported)), Err(RefusalV1::Evidence));
        imported.external[0] = Some(historical);
        assert_eq!(observe(89, Some(imported)), Err(RefusalV1::Evidence));
        // A separate domestic release can still support the principal.
        imported.covered_settlements = 2;
        assert!(observe(89, Some(imported)).is_ok());
        cancelled.external[15] = Some(ExternalClaimV1 {
            foreign_consent: Some(false),
            ..historical
        });
        assert_eq!(observe(89, Some(cancelled)), Err(RefusalV1::Evidence));
        let mut reopened = position;
        reopened.unresolved_external_claims = 1;
        reopened.external[15] = Some(ExternalClaimV1 {
            disposition: ExternalDispositionV1::Open,
            ..bill
        });
        for stage in [
            StageV1::Current,
            StageV1::Commissioning,
            StageV1::Workout,
            StageV1::Impaired,
            StageV1::Closed,
        ] {
            reopened.stage = stage;
            assert_eq!(observe(89, Some(reopened)), Err(RefusalV1::Evidence));
        }
        reopened.stage = StageV1::Working;
        assert!(observe(89, Some(reopened)).is_ok());
        let projected = observe(89, Some(position)).unwrap();
        let bytes = frame(&projected).unwrap();
        assert_eq!(read_frame::<OrderReadV1>(&bytes).unwrap(), projected);
        for inconsistent in [
            ExternalClaimV1 {
                foreign_consent: None,
                ..bill
            },
            ExternalClaimV1 {
                foreign_consent: Some(false),
                ..bill
            },
            ExternalClaimV1 {
                local_consent: false,
                ..bill
            },
            ExternalClaimV1 {
                common_consent: false,
                ..bill
            },
            ExternalClaimV1 {
                contested: true,
                ..bill
            },
            ExternalClaimV1 {
                deadline: 89,
                ..bill
            },
            ExternalClaimV1 {
                disposition: ExternalDispositionV1::Open,
                ..bill
            },
            ExternalClaimV1 {
                disposition: ExternalDispositionV1::Cancelled,
                ..bill
            },
            ExternalClaimV1 {
                backed: false,
                ..bill
            },
            ExternalClaimV1 {
                finality: Some(FinalityV1::Expired),
                ..bill
            },
        ] {
            position.external[15] = Some(inconsistent);
            assert_eq!(observe(89, Some(position)), Err(RefusalV1::Evidence));
        }
        position.external = [Some(bill); 16];
        assert_eq!(observe(89, Some(position)), Err(RefusalV1::Evidence));
        position.covered_settlements = 16;
        position.expired_settlements = 0;
        position.compensated_settlements = 0;
        let full = observe(89, Some(position)).unwrap();
        assert_eq!(read_frame::<OrderReadV1>(&frame(&full).unwrap()), Ok(full));
        let active = OrderStatusV1 {
            stage: StageV1::Working,
            pending_settlements: 13,
            contested_claims: 16,
            ..s
        };
        let pending = observe(89, Some(active)).unwrap();
        assert_eq!(
            read_frame::<OrderReadV1>(&frame(&pending).unwrap()),
            Ok(pending)
        );
        for invalid in [
            OrderStatusV1 {
                order: [0; 32],
                ..s
            },
            OrderStatusV1 { recovered: 1, ..s },
            OrderStatusV1 { fee_waived: 3, ..s },
            OrderStatusV1 {
                pending_settlements: 1,
                ..s
            },
            OrderStatusV1 {
                contested_claims: 1,
                ..s
            },
            OrderStatusV1 {
                stage: StageV1::Reserved,
                ..s
            },
            OrderStatusV1 {
                expired_settlements: 2,
                ..active
            },
            OrderStatusV1 {
                covered_settlements: u64::MAX,
                ..active
            },
            OrderStatusV1 {
                contested_claims: 17,
                ..active
            },
            OrderStatusV1 {
                unresolved_external_claims: 17,
                ..active
            },
            OrderStatusV1 {
                stage: StageV1::Closed,
                unresolved_external_claims: 1,
                ..s
            },
            OrderStatusV1 {
                junior_open: 101,
                ..s
            },
            OrderStatusV1 {
                junior_undrawn: 1,
                ..s
            },
            OrderStatusV1 {
                junior_recovered: 1,
                ..s
            },
            OrderStatusV1 {
                stage: StageV1::Facility,
                ..s
            },
        ] {
            assert_eq!(observe(89, Some(invalid)), Err(RefusalV1::Evidence));
        }
    }

    #[test]
    fn participation_read_suppresses_small_groups_and_keeps_errors_distinct() {
        use crate::governance::economics::civic::CohortV1;

        let network = NetworkId::from_genesis_hash(HashOf::<BlockHeader>::from_untyped_unchecked(
            Hash::prehashed([29; 32]),
        ));
        let project = |result| ParticipationReadV1::project(network, 10, [12; 32], result);
        let mut totals = ParticipationReportV1::default();
        totals.prepaid.invited = 5;
        assert_eq!(project(Ok(totals)), Err(RefusalV1::Evidence));
        assert_eq!(project(Err(RefusalV1::Overflow)), Err(RefusalV1::Overflow));
        let small = project(Err(RefusalV1::Capacity)).unwrap();
        assert!(small.report.is_none());
        assert_eq!(small.refusal, Some(RefusalV1::Capacity));
        totals.ordinary.invited = 7;
        let public = project(Ok(totals)).unwrap();
        assert_eq!(
            read_frame::<ParticipationReadV1>(&frame(&public).unwrap()),
            Ok(public)
        );
        totals.before_seal = 1;
        totals.alternates = Some(CohortV1 {
            invited: 1,
            ..Default::default()
        });
        assert_eq!(project(Ok(totals)), Err(RefusalV1::Evidence));
        totals.after_seal = 1;
        assert_eq!(project(Ok(totals)), Err(RefusalV1::Evidence));
        let group = CohortV1 {
            invited: 2,
            declined: 1,
            ..Default::default()
        };
        totals.alternates = Some(group);
        let zero = project(Ok(totals)).unwrap();
        assert_eq!(
            read_frame::<ParticipationReadV1>(&frame(&zero).unwrap())
                .unwrap()
                .report
                .unwrap()
                .alternates,
            Some(group)
        );
        for bad in [
            CohortV1 {
                invited: 3,
                ..group
            },
            CohortV1 {
                available: 2,
                ..group
            },
            CohortV1 {
                attended: 1,
                ..group
            },
            CohortV1 { paid: 1, ..group },
        ] {
            totals.alternates = Some(bad);
            assert_eq!(project(Ok(totals)), Err(RefusalV1::Evidence));
        }
        let observation = PetitionReadV1 {
            network,
            height: 10,
            facility: [12; 32],
            case: [45; 32],
            docket: None,
        };
        assert!(observation.matches(&network, [12; 32], [45; 32]));
        assert!(!observation.matches(&network, [12; 32], [46; 32]));
        assert_eq!(
            read_frame::<PetitionReadV1>(&frame(&observation).unwrap()),
            Ok(observation)
        );
    }

    #[test]
    fn petition_reads_distinguish_pending_endorsement_and_exact_attestation() {
        use crate::governance::economics::{civic::MaterialKindV1 as Kind, digest};

        let network = NetworkId::from_genesis_hash(HashOf::<BlockHeader>::from_untyped_unchecked(
            Hash::prehashed([9; 32]),
        ));
        let case = [1; 32];
        let appeal = [2; 32];
        let order = digest(&(case, appeal)).unwrap();
        let mut status = PetitionStatusV1 {
            case,
            received: 10,
            eligibility: [3; 32],
            threshold: 2,
            support: 2,
            phase: PetitionPhaseV1::Appealed,
            decision_by: 14,
            appeal_from: 15,
            appeal_until: 20,
            review_by: 52,
            hearing_by: None,
            deferrals: Vec::new(),
            refusal: None,
            reason: None,
            appeal: Some(appeal),
            withdrawal: None,
            order: Some(order),
            record: case,
            unanswered: 0,
        };
        let facility = [4; 32];
        let mut receipt = FacilityReceiptV1 {
            operation: [5; 32],
            request: [6; 32],
            facility,
            mandate: [7; 32],
            business: facility,
            height: 16,
            revision: 9,
            stage: StageV1::Facility,
            totals: TotalsV1::default(),
            civic: None,
        };
        let evidence = [8; 32];
        let mut docket = DocketV1::project(status.clone(), evidence, Vec::new(), None);
        assert_eq!(docket.status.order, None);
        for phase in [PetitionPhaseV1::Appealed, PetitionPhaseV1::Hearing] {
            status.phase = phase;
            status.hearing_by = (phase == PetitionPhaseV1::Hearing).then_some(48);
            receipt.civic = Some(
                frame(&CivicReceiptV1 {
                    height: receipt.height,
                    petition: Some(status.clone()),
                    transfer: None,
                })
                .unwrap(),
            );
            let view =
                ReceiptReadV1::project(network, 21, receipt.operation, Some(receipt.clone()))
                    .unwrap();
            docket = DocketV1::project(status.clone(), evidence, Vec::new(), None);
            assert_eq!(
                docket.status.order,
                (phase == PetitionPhaseV1::Hearing).then_some(order)
            );
            assert_eq!(
                view.receipt.unwrap().petition.as_ref(),
                Some(&docket.status)
            );
        }
        let root = [9; 32];
        docket.status.record = root;
        docket.attested_root = Some(root);
        docket.materials = [
            Kind::Proposal,
            Kind::Competing,
            Kind::NoAction,
            Kind::Investigation,
            Kind::Translation([10; 32]),
        ]
        .into_iter()
        .zip(10..)
        .map(|(kind, i)| PublicationV1 {
            kind,
            content: [i; 32],
        })
        .collect();
        let mut view = PetitionReadV1 {
            network,
            height: 21,
            facility,
            case,
            docket: Some(docket),
        };
        assert!(view.matches(&network, facility, case));
        assert_eq!(
            read_frame::<PetitionReadV1>(&frame(&view).unwrap()).unwrap(),
            view
        );
        view.docket.as_mut().unwrap().status.record = [99; 32];
        assert!(!view.matches(&network, facility, case));
        view.docket.as_mut().unwrap().attested_root = None;
        assert!(view.matches(&network, facility, case));
        view.docket.as_mut().unwrap().status.phase = PetitionPhaseV1::Closed;
        assert!(!view.matches(&network, facility, case));
    }

    #[test]
    fn projections_bind_the_query_and_exclude_private_cash_recipients() {
        let network = NetworkId::from_genesis_hash(HashOf::<BlockHeader>::from_untyped_unchecked(
            Hash::prehashed([9; 32]),
        ));
        let m = sample_mandate();
        let facility = m.facility;
        let row = (
            m.clone(),
            EconomicActionV1::Grant,
            TotalsV1::default(),
            2,
            ExposureV1::default(),
        );
        let absent =
            FacilityReadV1::project(network, 100, facility, m.auditor.clone(), None).unwrap();
        assert_eq!(absent.account, m.auditor);
        assert!(absent.head.is_none());
        assert_eq!(absent.claimable, 0);
        let view =
            FacilityReadV1::project(network, 100, facility, m.manager.clone(), Some(row.clone()))
                .unwrap();
        assert_eq!(view.account, m.manager);
        assert_eq!(
            read_frame::<FacilityReadV1>(&frame(&view).unwrap()),
            Ok(view)
        );
        assert_eq!(
            FacilityReadV1::project(network, 100, [0; 32], m.manager.clone(), Some(row)),
            Err(RefusalV1::Evidence)
        );
        let movement = CivicTransferV1 {
            from: m.custody(),
            to: m.manager,
            amount: 91,
        };
        let mut r = FacilityReceiptV1 {
            operation: [23; 32],
            request: [22; 32],
            facility,
            mandate: [19; 32],
            business: facility,
            height: 99,
            revision: 4,
            stage: StageV1::Facility,
            totals: TotalsV1::default(),
            civic: None,
        };
        let expected = ReceiptReadV1::project(network, 100, r.operation, Some(r.clone())).unwrap();
        r.civic = Some(
            frame(&CivicReceiptV1 {
                height: 99,
                petition: None,
                transfer: Some(movement),
            })
            .unwrap(),
        );
        let view = ReceiptReadV1::project(network, 100, r.operation, Some(r.clone())).unwrap();
        assert_eq!(expected.receipt.as_ref().unwrap().request, Some(r.request));
        assert_eq!(expected.receipt.as_ref().unwrap().totals, Some(r.totals));
        assert!(view.receipt.as_ref().unwrap().request.is_none());
        assert!(view.receipt.as_ref().unwrap().totals.is_none());
        r.request = [44; 32];
        r.totals.custody = 1_000_000;
        assert_eq!(
            ReceiptReadV1::project(network, 100, r.operation, Some(r.clone())).unwrap(),
            view
        );
        assert_eq!(
            read_frame::<ReceiptReadV1>(&frame(&view).unwrap()),
            Ok(view)
        );
        assert_eq!(
            ReceiptReadV1::project(network, 99, [0; 32], Some(r.clone())),
            Err(RefusalV1::Evidence)
        );
        assert_eq!(
            ReceiptReadV1::project(network, 98, r.operation, Some(r.clone())),
            Err(RefusalV1::Evidence)
        );
        r.civic = Some(vec![1, 2, 3]);
        assert!(ReceiptReadV1::project(network, 100, r.operation, Some(r)).is_err());
    }
}
