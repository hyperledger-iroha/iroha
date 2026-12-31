//! SORA Parliament economic mandates and signed operations (P12).
//!
//! Every digest binds one nominal, canonical Norito frame. All money in a facility
//! uses one asset and its committed minor unit. A comparison in a different
//! currency cannot become a payment. Height windows include both endpoints, except observation expiry which is exclusive.

use crate::{
    account::{AccountId, protocol_domains::PRODUCER_FINANCE},
    asset::AssetDefinitionId,
    governance::anonymous_ballot::framing::{decode_enc_bounded, enc_bounded},
};
use norito::codec::{Decode, Encode};

pub mod authority;
pub mod civic;
pub mod guidance;
mod order;
pub mod reads;
pub mod roll;
pub use authority::AuthorizationV1;
pub use order::*;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod vectors;

/// Max bytes of a signed economic operation, including its Norito header.
pub const MAX_OPERATION_BYTES: usize = 32_768;
/// A digest of a business identity, governance record or certified evidence bundle.
pub type Id = [u8; 32];

/// Stable machine-readable refusal. A refused operation never changes a balance or right.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Encode, Decode, norito::NoritoSchema,
)]
#[norito_schema(name = "iroha_data_model::governance::economics::RefusalV1")]
pub enum RefusalV1 {
    /// The exact result is outside the minor-unit range.
    Overflow,
    /// Invalid, incomplete or noncanonical terms.
    InvalidTerms,
    /// A financial limit would be exceeded.
    Limit,
    /// Required evidence is absent, revoked, unavailable or in dispute.
    Evidence,
    /// Wrong asset, precision or units.
    Currency,
    /// Not the authorized actor for this transition.
    Unauthorized,
    /// This identity was already used.
    Duplicate,
    /// Overlapping interests, beneficiary or prior encumbrance.
    Conflict,
    /// A committed deadline has passed.
    Expired,
    /// The proposal, source or prior revision changed.
    Stale,
    /// Insufficient capacity for the requested operation.
    Capacity,
    /// A prerequisite is not yet final.
    Pending,
    /// Terminal state or closed admission.
    Closed,
}

/// Encode a single bounded frame. Never accept ambient JSON as transaction data.
///
/// # Errors
/// Refuses oversized or unencodable records.
pub fn frame<T: norito::NoritoSerialize>(value: &T) -> Result<Vec<u8>, RefusalV1> {
    enc_bounded(value, "economic record", MAX_OPERATION_BYTES).map_err(|_| RefusalV1::InvalidTerms)
}

/// Decode precisely one nominal V1 record.
///
/// # Errors
/// Refuses incorrect schema, flags, trailing data or noncanonical encodings.
pub fn read_frame<T: norito::NoritoSerialize + for<'a> norito::NoritoDeserialize<'a>>(
    bytes: &[u8],
) -> Result<T, RefusalV1> {
    decode_enc_bounded(bytes, "economic record", MAX_OPERATION_BYTES)
        .map_err(|_| RefusalV1::InvalidTerms)
}

/// Identity includes the record's nominal type and complete layout.
///
/// # Errors
/// Refuses a record outside its wire bounds.
pub fn digest<T: norito::NoritoSerialize>(value: &T) -> Result<Id, RefusalV1> {
    Ok(iroha_crypto::Hash::new(frame(value)?).into())
}

/// Priority for signed confirmed orders processed in committed execution order.
/// Paid-cost facilities instead commit the complete `ClearingPolicyV1` digest.
/// An unknown policy cannot admit either class of order.
#[must_use]
pub fn confirmed_order_priority() -> Id {
    iroha_crypto::Hash::new(b"iroha.governance.economics.confirmed.v1").into()
}

/// Distinct legal sources. A funded loan cannot issue tokens on shortage.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::governance::economics::FundingV1")]
pub enum FundingV1 {
    /// Subscribed, segregated existing money.
    Subscribed,
    /// Full-retirement productive issue with locked protection.
    Productive,
    /// A purchase with no principal claim.
    Purchase,
    /// A separately authorized stabilization facility.
    Stabilization,
}

/// Eligible use of a productive loan. An existing site transfer is never a new improvement.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::governance::economics::PurposeV1")]
pub enum PurposeV1 {
    /// New productive capacity for export.
    Export,
    /// Replacement of imports.
    ImportReplacement,
    /// Domestic production.
    Domestic,
}

/// Unit of every limit, commitment and settlement of a facility.
#[derive(Debug, Clone, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::governance::economics::CurrencyV1")]
pub struct CurrencyV1 {
    /// Globally resolved asset identity.
    pub asset: AssetDefinitionId,
    /// Decimal places in one whole unit.
    pub scale: u32,
}

/// Constitutional and operating limits. Gross issuance and realized losses are historical.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::governance::economics::LimitsV1")]
pub struct LimitsV1 {
    /// Gross issuance over all vintages of this facility.
    pub gross_issue: u64,
    /// Actual issues in each calendar period.
    pub period_issue: u64,
    /// Total advanced, including paid-off loans.
    pub lifetime: u64,
    /// Sum of open and committed principal.
    pub outstanding: u64,
    /// Realized losses plus uncovered exposure.
    pub loss: u64,
    /// Expressly approved cumulative addition to loss authority.
    pub replenishment: u64,
    /// Aggregate outstanding and undrawn principal of one control group.
    pub cluster: u64,
    /// Maximum costs per order in minor units.
    pub fee: u64,
    /// Maximum calendar days of credit.
    pub term_days: u32,
    /// Maximum heights between the close of the quote book and the last on-time
    /// repayment. The ledger enforces maturity by height, so the voted number of
    /// calendar days alone could not bound it.
    pub term_blocks: u64,
    /// Length of a hard budget period in block heights, anchored at the first height.
    pub period: u64,
    /// Required prefunding for administration through the last dispute.
    pub administration: u64,
}

/// Published, independently retrievable annexes. Digests identify immutable records,
/// never self-attestations that a requirement was satisfied.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::governance::economics::RulesV1")]
pub struct RulesV1 {
    /// Beneficiary criteria and control group disclosure.
    pub eligibility: Id,
    /// Commitment to confirmed-order priority or a single paid-cost clearing policy.
    pub priority: Id,
    /// Required evidence, calendar, oracle and finality rules.
    pub evidence: Id,
    /// Instrument terms, ranks, retirement and maturities.
    pub instrument: Id,
    /// Conflict exclusions and complaints procedure.
    pub complaints: Id,
    /// Emergency powers and restrictions.
    pub emergency: Id,
    /// Funded administration, refunds and consent conditions.
    pub closeout: Id,
}

/// Immutable terms. Only a governed successor can select different terms.
#[derive(Debug, Clone, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::governance::economics::MandateV1")]
pub struct MandateV1 {
    /// Governing network identity.
    pub root: Id,
    /// Persistent identity across revisions.
    pub facility: Id,
    /// Starts at one.
    pub sequence: u64,
    /// Exact previous mandate, absent only for the first grant.
    pub predecessor: Option<Id>,
    /// Quantitative annex covering economic, governance and producer risks.
    pub annex: Id,
    /// First authorized block height.
    pub starts: u64,
    /// Last authorized height for new work and issue. A later height must
    /// remain representable for expiry and return of administration funds.
    pub expires: u64,
    /// Last admission height before mandatory review.
    pub review: u64,
    /// Selected money source.
    pub funding: FundingV1,
    /// Eligible activity.
    pub purpose: PurposeV1,
    /// Account and supply unit.
    pub currency: CurrencyV1,
    /// All enforceable ceilings.
    pub limits: LimitsV1,
    /// Policy references.
    pub rules: RulesV1,
    /// Accountable facility operator.
    pub manager: AccountId,
    /// Independent title and settlement institution.
    pub custodian: AccountId,
    /// Independent verifier of performance, cost and control groups.
    pub auditor: AccountId,
    /// Disjoint statutory review panel.
    pub appeal: AccountId,
    /// Authorized reporter of the observation vintage.
    pub publisher: AccountId,
    /// Mandatory prior-close guidance for productive issuance.
    pub path: Option<guidance::PathPolicyV1>,
    /// Optional canonical civic policy frame, frozen for the life of this installation.
    pub civic_policy: Option<Vec<u8>>,
}

impl MandateV1 {
    /// Validate the legal source, role separation, calendar and ceilings.
    ///
    /// # Errors
    /// Returns the first structural refusal. Runtime also checks actual control groups,
    /// asset scale, selected authority, current head and existing obligations.
    pub fn validate(&self) -> Result<(), RefusalV1> {
        let r = &self.rules;
        let l = &self.limits;
        if [
            self.root,
            self.facility,
            self.annex,
            r.eligibility,
            r.priority,
            r.evidence,
            r.instrument,
            r.complaints,
            r.emergency,
            r.closeout,
        ]
        .contains(&[0; 32])
            || self.sequence == 0
            || (self.sequence == 1) != self.predecessor.is_none()
            || self.predecessor == Some([0; 32])
            || self.starts == 0
            || self.starts > self.review
            || self.review > self.expires
            || self.expires == u64::MAX
            || l.period == 0
            || l.term_days == 0
            || l.term_blocks == 0
            || l.administration == 0
            || l.cluster == 0
            || l.cluster > l.outstanding
            || l.outstanding > l.lifetime
            || l.period_issue > l.gross_issue
            || l.gross_issue > l.lifetime
            || (self.funding == FundingV1::Productive) != (l.gross_issue > 0)
            || (l.gross_issue > 0 && l.period_issue == 0)
            || (self.funding == FundingV1::Productive) != self.path.is_some()
            || self
                .path
                .is_some_and(|p| Some(p.publisher) != digest(&self.publisher).ok())
        {
            return Err(RefusalV1::InvalidTerms);
        }
        if let Some(p) = self.path {
            p.validate()?;
        }
        l.loss
            .checked_add(l.replenishment)
            .ok_or(RefusalV1::Overflow)?;
        if self.currency.scale > iroha_primitives::numeric::MAX_DECIMAL_SCALE {
            return Err(RefusalV1::Currency);
        }
        let roles = self.roles();
        for (i, role) in roles.iter().enumerate() {
            if roles[..i].contains(role) || role.class() == crate::account::AccountClass::Protocol {
                return Err(RefusalV1::Conflict);
            }
        }
        if let Some(bytes) = &self.civic_policy {
            let policy: civic::CivicPolicyV1 = read_frame(bytes)?;
            policy.validate()?;
            if !(self.starts..=self.expires).contains(&policy.filing_end) {
                return Err(RefusalV1::InvalidTerms);
            }
            if [
                &policy.registrar,
                &policy.auditor,
                &policy.agenda,
                &policy.investigation_treasury,
            ]
            .into_iter()
            .chain(&policy.reviewers)
            .any(|officer| roles.contains(&&officer.account))
            {
                return Err(RefusalV1::Conflict);
            }
            // The only personal substitution block is maturity. Like enrollment
            // it needs open intake, including under a successor. The validated
            // cutoff < slot < maturity also puts the draw inside this window.
            // Service claims and returns may outlive intake.
            if policy
                .experiment
                .is_some_and(|t| t.cutoff < self.starts || t.maturity > self.review)
            {
                return Err(RefusalV1::InvalidTerms);
            }
            if policy.escrow != self.custody() {
                return Err(RefusalV1::Conflict);
            }
        }
        frame(self).map(|_| ())
    }

    /// Accounts excluded from holding personal interests in a financed order.
    #[must_use]
    pub fn roles(&self) -> [&AccountId; 5] {
        [
            &self.manager,
            &self.custodian,
            &self.auditor,
            &self.appeal,
            &self.publisher,
        ]
    }

    /// Keyless custody stays stable across the facility's mandate revisions.
    #[must_use]
    pub fn custody(&self) -> AccountId {
        AccountId::protocol(PRODUCER_FINANCE, &[&self.root, &self.facility])
    }

    /// Exact identity of the validated, complete mandate.
    ///
    /// # Errors
    /// Rejects a malformed mandate.
    pub fn id(&self) -> Result<Id, RefusalV1> {
        self.validate()?;
        digest(self)
    }
}

/// Deterministic synthetic funded mandate for conformance tests.
#[cfg(any(test, feature = "test-fixtures"))]
#[must_use]
pub fn sample_mandate() -> MandateV1 {
    let actor = |i| {
        AccountId::new(
            iroha_crypto::KeyPair::from_seed(vec![i; 32], iroha_crypto::Algorithm::Ed25519)
                .public_key()
                .clone(),
        )
    };
    MandateV1 {
        root: [1; 32],
        facility: [2; 32],
        sequence: 1,
        predecessor: None,
        annex: [3; 32],
        starts: 10,
        expires: 500,
        review: 450,
        funding: FundingV1::Subscribed,
        purpose: PurposeV1::ImportReplacement,
        currency: CurrencyV1 {
            asset: AssetDefinitionId::derive_from_components(
                iroha_model_base::domain::DomainId::try_new("island", "universal").unwrap(),
                "shell".parse().unwrap(),
            ),
            scale: 0,
        },
        limits: LimitsV1 {
            gross_issue: 0,
            period_issue: 0,
            lifetime: 5_000,
            outstanding: 2_000,
            loss: 600,
            replenishment: 0,
            cluster: 1_000,
            fee: 40,
            term_days: 180,
            term_blocks: 240,
            period: 100,
            administration: 180,
        },
        rules: RulesV1 {
            eligibility: [4; 32],
            priority: confirmed_order_priority(),
            evidence: [6; 32],
            instrument: [7; 32],
            complaints: [8; 32],
            emergency: [9; 32],
            closeout: [10; 32],
        },
        manager: actor(1),
        custodian: actor(2),
        auditor: actor(3),
        appeal: actor(4),
        publisher: actor(5),
        path: None,
        civic_policy: None,
    }
}

/// Canonical funded mandate, its first request and matching synthetic receipt.
/// The three records bind the same terms and operation across SDKs.
///
/// # Errors
/// Returns a framing or policy error if the synthetic case is no longer valid.
#[cfg(any(test, feature = "test-fixtures"))]
pub fn funded_vectors() -> Result<[(&'static str, Vec<u8>); 3], RefusalV1> {
    let m = sample_mandate();
    let op = OperationV1 {
        facility: m.facility,
        business: m.facility,
        mandate: m.id()?,
        operation: [14; 32],
        prior: 0,
        action: ActionV1::FundAdministration,
    };
    let receipt = FacilityReceiptV1 {
        request: digest(&op)?,
        facility: m.facility,
        mandate: op.mandate,
        operation: op.operation,
        business: m.facility,
        height: m.starts,
        revision: 1,
        stage: StageV1::Facility,
        totals: TotalsV1 {
            administration: m.limits.administration,
            custody: m.limits.administration,
            ..TotalsV1::default()
        },
        civic: None,
    };
    Ok([
        ("parliament_funded_v1.nrt", frame(&m)?),
        ("parliament_administration_v1.nrt", frame(&op)?),
        ("parliament_receipt_v1.nrt", frame(&receipt)?),
    ])
}
