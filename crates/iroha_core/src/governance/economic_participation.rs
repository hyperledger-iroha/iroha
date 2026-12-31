//! Governed civic access, pooled backing and private service accounting.
//!
//! This reducer never mints, awards finance, counts votes or hands out ballot
//! credentials. The transaction owner must commit a returned transfer together
//! with this state or discard both. The sponsorship experiment has its own
//! restricted escrow. It does not enlarge the active Parliament electorate.

use std::collections::{BTreeMap, BTreeSet};

use iroha_data_model::{
    NetworkId,
    account::{AccountClass, AccountId},
    governance::{
        economics::{Id, RefusalV1, civic::*, digest},
        types::BeaconSessionId,
    },
    nexus::FeeSponsorProgramRevisionKey,
};
use mv::storage::StorageReadOnly as _;
use norito::codec::{Decode, Encode};

use crate::state::{StateReadOnly as _, StateTransaction, WorldReadOnly};

mod backing;
pub mod holds;
mod petition;
mod selection;
pub use selection::{ProposedElectorateV1, ProposedRegistrationV1};
mod service;

type Result<T> = std::result::Result<T, RefusalV1>;
use RefusalV1 as Error;

use backing::Backing;
use petition::Case;
use service::Trial;

/// Snapshot of the external inputs read during one admitted civic transition.
/// Only the first verified draw stores a pulse. Subsequent holds use one bit
/// per winner in canonical account order, independent of the request signer.
/// These fields never enter a public receipt or a user-supplied action.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_core::governance::economic_participation::CivicObservationV1")]
pub(crate) struct CivicObservationV1 {
    pulse: Option<(u64, Id)>,
    holds: Option<[u64; MAX_CIVIC_ACCOUNTS.div_ceil(64)]>,
}

/// One immutable installation of a civic procedure and the obligations it owes.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_core::governance::economic_participation::CivicStateV1")]
pub struct CivicStateV1 {
    policy: CivicPolicyV1,
    height: u64,
    pending: BTreeMap<AccountId, AccreditationV1>,
    accepted: BTreeSet<AccountId>,
    accreditation: BTreeMap<AccountId, AccreditationV1>,
    last_filing: BTreeMap<AccountId, u64>,
    cases: BTreeMap<Id, Case>,
    investigations: u64,
    investigation_funded: u64,
    investigation_returned: u64,
    backing: Backing,
    trial: Trial,
}

impl CivicStateV1 {
    /// Install the selected rules without funding or admitting anyone.
    ///
    /// # Errors
    /// Refuses invalid policy and conflicting officer assignments.
    pub fn new(policy: CivicPolicyV1) -> Result<Self> {
        policy.validate()?;
        Ok(Self {
            policy,
            height: 0,
            pending: BTreeMap::new(),
            accepted: BTreeSet::new(),
            accreditation: BTreeMap::new(),
            last_filing: BTreeMap::new(),
            cases: BTreeMap::new(),
            investigations: 0,
            investigation_funded: 0,
            investigation_returned: 0,
            backing: Backing::default(),
            trial: Trial::default(),
        })
    }

    /// The governance selection underlying every custody movement.
    #[must_use]
    pub const fn policy(&self) -> &CivicPolicyV1 {
        &self.policy
    }

    /// Dynamic principals still referenced by the committed civic record.
    /// Policy officers are counted separately by the enclosing mandate. This
    /// projection never reads today's block height, so a replay or restored
    /// reverse index sees the same set until the next accepted transition.
    #[must_use]
    pub fn retained_accounts(&self) -> BTreeSet<AccountId> {
        let mut accounts = BTreeSet::new();
        // Even accepted standing is not itself an active duty. Naming a
        // delegate during intake cannot immobilize another account.
        for case in self
            .cases
            .values()
            .filter(|case| case.unresolved(self.height))
        {
            case.retain_parties(&mut accounts);
        }
        self.trial.retain_parties(&mut accounts);
        self.backing.retain_parties(&mut accounts);
        accounts
    }

    /// Whether termination must retain the civic servicing authority. An
    /// unfunded but appealable case can still require an independent hearing.
    #[must_use]
    pub fn outstanding_obligations(&self) -> bool {
        self.escrow_balance() != Ok(0)
            || self.cases.values().any(|case| case.unresolved(self.height))
            || self.trial.awaiting_erasure()
    }

    /// Amount segregated from the facility's operating cash.
    ///
    /// # Errors
    /// Rejects an unrepresentable total.
    pub fn escrow_balance(&self) -> Result<u64> {
        let total = self
            .investigations
            .checked_add(self.trial.cash)
            .ok_or(Error::Overflow)?;
        self.backing
            .contributions
            .values()
            .chain(self.backing.personal.values())
            .try_fold(total, |sum, n| sum.checked_add(*n).ok_or(Error::Overflow))
    }

    /// Recheck immutable bindings, resource bounds and custody after restore.
    ///
    /// # Errors
    /// Refuses malformed, inconsistent or overcommitted state.
    pub fn validate(&self) -> Result<()> {
        self.policy.validate()?;
        if self.pending.len() > MAX_CIVIC_ACCOUNTS
            || self
                .accepted
                .iter()
                .any(|id| !self.pending.contains_key(id))
            || self.accreditation.len() > MAX_CIVIC_ACCOUNTS
            || self.last_filing.len() > MAX_CIVIC_ACCOUNTS
            || self.cases.len() > MAX_PETITIONS
        {
            return Err(Error::Capacity);
        }
        let mut subjects = BTreeSet::new();
        for (account, row) in &self.accreditation {
            self.check_disclosure(row)?;
            if &row.holder.account != account || !subjects.insert(row.subject) {
                return Err(Error::Conflict);
            }
        }
        for (account, row) in &self.pending {
            self.check_disclosure(row)?;
            if &row.holder.account != account {
                return Err(Error::Evidence);
            }
        }
        let spent = self.cases.values().filter(|case| case.closed()).count();
        let cost = self
            .policy
            .investigation_cost
            .checked_mul(u64::try_from(spent).map_err(|_| Error::Capacity)?)
            .ok_or(Error::Overflow)?;
        if self
            .investigation_funded
            .checked_sub(cost)
            .and_then(|balance| balance.checked_sub(self.investigation_returned))
            != Some(self.investigations)
            || (self.investigation_returned > 0
                && (self.investigations != 0 || self.investigation_open()))
            || self
                .last_filing
                .iter()
                .any(|(account, n)| !self.accreditation.contains_key(account) || *n > self.height)
        {
            return Err(Error::Evidence);
        }
        for (id, case) in &self.cases {
            case.validate(self, id)?;
        }
        self.unreserved_investigation_cash()?;
        if let Some(terms) = &self.policy.experiment {
            self.validate_enrollment(terms)?;
        }
        self.backing.validate(self)?;
        self.trial.validate(self)?;
        self.escrow_balance()?;
        Ok(())
    }

    /// Apply an unsponsored step at the containing block height. A rejection
    /// has no transfer and leaves the prior state unchanged.
    ///
    /// # Errors
    /// Returns the procedural, custody, or authority refusal before committing.
    pub fn apply(
        &mut self,
        signer: &AccountId,
        height: u64,
        action: CivicActionV1,
    ) -> Result<CivicReceiptV1> {
        self.apply_with_filing_sponsor(signer, height, action, None)
    }

    /// Execution and replay supply the same private fee observation. The
    /// program owner gains no authority to sign and no extra support.
    pub(crate) fn apply_with_filing_sponsor(
        &mut self,
        signer: &AccountId,
        height: u64,
        action: CivicActionV1,
        sponsor: Option<&FeeSponsorProgramRevisionKey>,
    ) -> Result<CivicReceiptV1> {
        if let Some(key) = sponsor
            && (key.revision == 0
                || !matches!(
                    &action,
                    CivicActionV1::Petition(PetitionCommandV1 {
                        step: PetitionStepV1::File(_),
                        ..
                    })
                ))
        {
            return Err(Error::Evidence);
        }
        if signer == &self.policy.escrow || signer.class() == AccountClass::Protocol {
            return Err(Error::Unauthorized);
        }
        if height == 0 || height < self.height {
            return Err(Error::Stale);
        }
        let before = self.escrow_balance()?;
        let mut next = self.clone();
        next.height = height;
        let mut receipt = CivicReceiptV1 {
            height,
            petition: None,
            transfer: None,
        };
        use CivicActionV1 as Action;
        receipt.transfer = match action {
            Action::Accredit(row) => {
                require(signer, &next.policy.registrar.account)?;
                next.check_disclosure(&row)?;
                if row.valid_through < height {
                    return Err(Error::Expired);
                }
                if next.pending.len() >= MAX_CIVIC_ACCOUNTS {
                    return Err(Error::Capacity);
                }
                if next
                    .pending
                    .insert(row.holder.account.clone(), row)
                    .is_some()
                {
                    return Err(Error::Duplicate);
                }
                None
            }
            Action::CancelReview(key) => {
                if signer != &key {
                    require(signer, &next.policy.registrar.account)?;
                }
                next.pending.remove(&key).ok_or(Error::Stale)?;
                next.accepted.remove(&key);
                None
            }
            Action::Accept(row) => {
                require(signer, &row.holder.account)?;
                if next.pending.get(signer) != Some(&row) {
                    return Err(Error::Evidence);
                }
                if height > row.valid_through {
                    return Err(Error::Expired);
                }
                if !next.accepted.insert(signer.clone()) {
                    return Err(Error::Duplicate);
                }
                None
            }
            Action::Confirm(row) => {
                require(signer, &next.policy.auditor.account)?;
                next.confirm(row)?;
                None
            }
            Action::FundInvestigations(amount) => {
                require(signer, &next.policy.investigation_treasury.account)?;
                if height > next.policy.filing_end
                    && !next
                        .funds_pending_hearings(&Action::FundInvestigations(amount), Some(height))
                {
                    return Err(Error::Expired);
                }
                if amount == 0 {
                    return Err(Error::InvalidTerms);
                }
                next.investigations = next
                    .investigations
                    .checked_add(amount)
                    .ok_or(Error::Overflow)?;
                next.investigation_funded = next
                    .investigation_funded
                    .checked_add(amount)
                    .ok_or(Error::Overflow)?;
                Some(transfer(signer, &next.policy.escrow, amount))
            }
            Action::ReturnInvestigationFunds => {
                if next.investigation_open() {
                    return Err(Error::Pending);
                }
                if next.investigations == 0 {
                    return Err(Error::Closed);
                }
                next.investigation_returned = std::mem::take(&mut next.investigations);
                Some(transfer(
                    &next.policy.escrow,
                    &next.policy.investigation_treasury.account,
                    next.investigation_returned,
                ))
            }
            Action::Petition(command) => {
                let (status, effect) = next.petition(signer, command, sponsor)?;
                receipt.petition = Some(status);
                effect
            }
            Action::Service(step) => next.service(signer, step)?,
            action => next.bond_action(signer, action)?,
        };
        let expected = match &receipt.transfer {
            Some(t) if t.amount == 0 || t.from == t.to => return Err(Error::InvalidTerms),
            Some(t) if &t.from == signer && t.to == self.policy.escrow => {
                before.checked_add(t.amount).ok_or(Error::Overflow)?
            }
            Some(t) if t.from == self.policy.escrow => {
                before.checked_sub(t.amount).ok_or(Error::Limit)?
            }
            Some(_) => return Err(Error::Unauthorized),
            None => before,
        };
        if next.escrow_balance()? != expected {
            return Err(Error::Evidence);
        }
        // Explicit Purge can advance a quiet campaign. Every other accepted
        // transition enforces the same cutoff even when nobody requests it.
        if !next.trial.archived()
            && next
                .policy
                .experiment
                .as_ref()
                .is_some_and(|terms| height >= terms.erase_from)
        {
            next.trial.purge()?;
        }
        *self = next;
        Ok(receipt)
    }

    fn check_disclosure(&self, row: &AccreditationV1) -> Result<()> {
        let p = &self.policy;
        let holder = &row.holder;
        if row.subject == [0; 32]
            || row.evidence == [0; 32]
            || holder.group == [0; 32]
            || row.valid_through == 0
            || row
                .delegate
                .as_ref()
                .is_some_and(|(id, case)| id == &holder.account || *case == [0; 32])
            || holder.account.class() == AccountClass::Protocol
            || holder.account == p.escrow
            || [
                &p.registrar,
                &p.auditor,
                &p.agenda,
                &p.investigation_treasury,
            ]
            .into_iter()
            .chain(&p.reviewers)
            .any(|officer| officer.account == holder.account)
            || [
                p.registrar.group,
                p.auditor.group,
                p.investigation_treasury.group,
            ]
            .contains(&holder.group)
        {
            return Err(Error::Conflict);
        }
        Ok(())
    }

    fn confirm(&mut self, row: AccreditationV1) -> Result<()> {
        let key = &row.holder.account;
        if self.pending.get(key) != Some(&row) {
            return Err(Error::Evidence);
        }
        if !self.accepted.remove(key) {
            return Err(Error::Pending);
        }
        if row.valid_through < self.height {
            return Err(Error::Expired);
        }
        if let Some(old) = self.accreditation.get(key) {
            if old.subject != row.subject || old.holder != row.holder {
                return Err(Error::Conflict);
            }
            if old.evidence == row.evidence {
                return Err(Error::Duplicate);
            }
        } else if self.accreditation.len() >= MAX_CIVIC_ACCOUNTS {
            return Err(Error::Capacity);
        }
        if self
            .accreditation
            .iter()
            .any(|(id, current)| id != key && current.subject == row.subject)
        {
            return Err(Error::Duplicate);
        }
        self.correct_enrollment(&row)?;
        self.pending.remove(key);
        self.accreditation.insert(key.clone(), row);
        Ok(())
    }

    fn accredited(&self, key: &AccountId) -> Result<&AccreditationV1> {
        let row = self.accreditation.get(key).ok_or(Error::Unauthorized)?;
        if row.valid_through < self.height {
            return Err(Error::Expired);
        }
        Ok(row)
    }
}

fn transfer(from: &AccountId, to: &AccountId, amount: u64) -> CivicTransferV1 {
    CivicTransferV1 {
        from: from.clone(),
        to: to.clone(),
        amount,
    }
}

fn require(signer: &AccountId, expected: &AccountId) -> Result<()> {
    if signer == expected {
        Ok(())
    } else {
        Err(Error::Unauthorized)
    }
}

fn evidence(id: Id) -> Result<()> {
    if id == [0; 32] {
        Err(Error::Evidence)
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests;
