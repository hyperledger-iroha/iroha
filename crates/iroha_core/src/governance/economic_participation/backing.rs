//! One pooled sponsorship round. Depositors know the common rules before
//! paying. No deposit can name an applicant or be renewed against an individual.

use super::*;
use crate::governance::parliament::aligned_sortition_pulse_height_v1;

#[derive(Clone, Debug, Default, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_core::governance::economic_participation::Backing")]
pub(super) struct Backing {
    pub(super) contributions: BTreeMap<AccountId, u64>,
    pub(super) personal: BTreeMap<AccountId, u64>,
    applicants: BTreeSet<AccountId>,
    selected: BTreeSet<AccountId>,
    draw: Option<Id>,
    recorded: bool,
    held: BTreeSet<AccountId>,
    checked_at: Option<u64>,
}

impl CivicStateV1 {
    /// Refresh from the same verified pulse history used by anonymous
    /// Parliament. No transaction supplies a pulse, chooses a slot, or
    /// bypasses a still-live Parliament reference on withdrawal.
    pub(super) fn sync_pulse(&mut self, state: &StateTransaction<'_, '_>) -> Result<()> {
        let Some(terms) = self.policy.experiment.clone() else {
            return Ok(());
        };
        let now = state.block_height();
        if self.backing.draw.is_none() {
            let period = state
                .world
                .sumeragi_npos_parameters()
                .map_err(|_| Error::Evidence)?
                .ok_or(Error::Evidence)?
                .epoch_length_blocks()
                .get();
            if aligned_sortition_pulse_height_v1(
                terms.cutoff.checked_add(1).ok_or(Error::Overflow)?,
                period,
            ) != Some(terms.slot)
            {
                return Err(Error::InvalidTerms);
            }
            if now < terms.slot {
                return Ok(());
            }
            let network = state.network_id();
            let session = BeaconSessionId::for_network_v1(network);
            if let Some(key) = state
                .world
                .global_beacon_pulse_slots
                .get(&(session, terms.slot))
            {
                let pulse = state
                    .world
                    .global_beacon_pulses
                    .get(key)
                    .ok_or(Error::Evidence)?;
                if pulse.pulse_id != *key {
                    return Err(Error::Evidence);
                }
                let seed =
                    crate::beacon::verified_persisted_global_threshold_beacon_governance_seed_v1(
                        &state.world,
                        network,
                        pulse,
                        terms.slot,
                    )
                    .map_err(|_| Error::Evidence)?;
                self.draw(network, terms.slot, seed)?;
            }
        }
        if now >= terms.maturity {
            use crate::state::{ParliamentMemberReferenceCountsV1, parliament_anonymous_tables};
            self.backing.held = self
                .backing
                .selected
                .iter()
                .filter(|member| {
                    state
                        .world
                        .parliament_member_reference_counts
                        .get(*member)
                        .copied()
                        .is_some_and(ParliamentMemberReferenceCountsV1::retains_citizenship_bond)
                        || parliament_anonymous_tables::retains_citizenship_bond(
                            &state.world,
                            member,
                        )
                })
                .cloned()
                .collect();
            self.backing.checked_at = Some(now);
        }
        Ok(())
    }

    fn draw(&mut self, network: &NetworkId, slot: u64, output: Id) -> Result<()> {
        let terms = self.policy.experiment.as_ref().ok_or(Error::Closed)?;
        if self.backing.draw.is_some() {
            return Err(Error::Duplicate);
        }
        if slot != terms.slot {
            return Err(Error::Stale);
        }
        let key = digest(&(terms.campaign, *network, slot, output))?;
        let available = self.backing.total()? / terms.registration_floor;
        let ranking = rank(&self.backing.applicants, key, 0)?;
        let count = usize::try_from(available).unwrap_or(usize::MAX);
        self.trial.draw(terms, key)?;
        self.backing.selected = ranking.into_iter().take(count).collect();
        self.backing.draw = Some(key);
        Ok(())
    }

    /// Selection within the experiment only. It never substitutes for
    /// account-authenticated registration in the active electorate.
    #[must_use]
    pub fn backed(&self, member: &AccountId) -> bool {
        self.backing.selected.contains(member)
    }

    /// Eligibility under this campaign's frozen election rules. Tenure is
    /// counted from the common slot, including across atomic substitution.
    /// Balances alone establish neither identity nor eligibility.
    #[must_use]
    pub fn eligible_for_service(&self, member: &AccountId, height: u64) -> bool {
        let Some(t) = &self.policy.experiment else {
            return false;
        };
        self.backed(member)
            && height >= self.height
            && height
                .checked_sub(t.slot)
                .is_some_and(|age| age >= t.tenure)
            && self
                .backing
                .personal
                .get(member)
                .copied()
                .or_else(|| (height < t.maturity).then_some(t.registration_floor))
                .is_some_and(|principal| principal >= t.election_floor)
            && self.accreditation.get(member).is_some_and(|a| {
                a.valid_through >= height
                    && a.service_eligible
                    && a.completed_services >= t.required_services
            })
    }

    pub(super) fn bond_action(
        &mut self,
        signer: &AccountId,
        action: CivicActionV1,
    ) -> Result<Option<CivicTransferV1>> {
        use CivicActionV1 as Action;
        let t = self.policy.experiment.as_ref().ok_or(Error::Closed)?;
        let escrow = &self.policy.escrow;
        let now = self.height;
        match action {
            Action::Subscribe(amount) => {
                if now > t.cutoff || self.backing.draw.is_some() {
                    return Err(Error::Closed);
                }
                if amount == 0 {
                    return Err(Error::InvalidTerms);
                }
                let group = self.accredited(signer)?.holder.group;
                if self.backing.applicants.iter().any(|m| {
                    self.accreditation
                        .get(m)
                        .is_none_or(|a| a.holder.group == group)
                }) || self.trial.includes_group(self, group)
                {
                    return Err(Error::Conflict);
                }
                if self
                    .backing
                    .contributions
                    .insert(signer.clone(), amount)
                    .is_some()
                {
                    return Err(Error::Duplicate);
                }
                Ok(Some(transfer(signer, escrow, amount)))
            }
            Action::ApplyForBacking => {
                self.require_applicant(signer, t)?;
                if !self.backing.applicants.insert(signer.clone()) {
                    return Err(Error::Duplicate);
                }
                Ok(None)
            }
            Action::RecordDraw => {
                if self.backing.draw.is_none() {
                    return Err(Error::Pending);
                }
                if self.backing.recorded {
                    return Err(Error::Duplicate);
                }
                self.backing.recorded = true;
                Ok(None)
            }
            Action::SubstitutePersonalBond => {
                if now != t.maturity {
                    return Err(if now < t.maturity {
                        Error::Pending
                    } else {
                        Error::Expired
                    });
                }
                if !self.backed(signer) {
                    return Err(Error::Unauthorized);
                }
                if self
                    .backing
                    .personal
                    .insert(signer.clone(), t.registration_floor)
                    .is_some()
                {
                    return Err(Error::Duplicate);
                }
                Ok(Some(transfer(signer, escrow, t.registration_floor)))
            }
            Action::ReturnSubscription => {
                if now < t.maturity
                    || self.backing.checked_at != Some(now)
                    || self
                        .backing
                        .held
                        .iter()
                        .any(|member| !self.backing.personal.contains_key(member))
                {
                    return Err(Error::Pending);
                }
                let principal = self
                    .backing
                    .contributions
                    .remove(signer)
                    .ok_or(Error::Unauthorized)?;
                Ok(Some(transfer(escrow, signer, principal)))
            }
            Action::ReleasePersonalBond => {
                if now
                    < t.maturity
                        .checked_add(t.withdrawal_delay)
                        .ok_or(Error::Overflow)?
                    || self.backing.checked_at != Some(now)
                    || self.backing.held.contains(signer)
                {
                    return Err(Error::Pending);
                }
                let amount = self
                    .backing
                    .personal
                    .remove(signer)
                    .ok_or(Error::Unauthorized)?;
                Ok(Some(transfer(escrow, signer, amount)))
            }
            _ => Err(Error::InvalidTerms),
        }
    }

    pub(super) fn require_applicant(
        &self,
        signer: &AccountId,
        t: &ParticipationTermsV1,
    ) -> Result<()> {
        if self.height > t.cutoff || self.backing.draw.is_some() {
            return Err(Error::Closed);
        }
        let row = self.accredited(signer)?;
        if !row.service_eligible || row.valid_through < t.slot {
            return Err(Error::Evidence);
        }
        if self.backing.contributions.keys().any(|donor| {
            self.accreditation
                .get(donor)
                .is_none_or(|a| a.holder.group == row.holder.group)
        }) {
            return Err(Error::Conflict);
        }
        Ok(())
    }
}

/// Use separate draw domains for sponsored places, service invitations and
/// treatment assignment. Canonical account order resolves an exact hash tie.
pub(super) fn rank(accounts: &BTreeSet<AccountId>, key: Id, domain: u8) -> Result<Vec<AccountId>> {
    let mut ordered = accounts
        .iter()
        .map(|account| digest(&(key, domain, account.clone())).map(|hash| (hash, account.clone())))
        .collect::<Result<Vec<_>>>()?;
    ordered.sort_unstable();
    Ok(ordered.into_iter().map(|(_, account)| account).collect())
}

impl Backing {
    fn total(&self) -> Result<u64> {
        self.contributions
            .values()
            .try_fold(0u64, |a, b| a.checked_add(*b).ok_or(Error::Overflow))
    }

    pub(super) fn validate(&self, state: &CivicStateV1) -> Result<()> {
        let Some(t) = &state.policy.experiment else {
            return if self == &Self::default() {
                Ok(())
            } else {
                Err(Error::Evidence)
            };
        };
        if self
            .contributions
            .iter()
            .any(|(a, n)| *n == 0 || !state.accreditation.contains_key(a))
            || !self.selected.is_subset(&self.applicants)
            || !self.held.is_subset(&self.selected)
            || self
                .applicants
                .iter()
                .any(|a| !state.accreditation.contains_key(a))
            || self
                .personal
                .iter()
                .any(|(a, n)| *n != t.registration_floor || !self.selected.contains(a))
            || self
                .checked_at
                .is_some_and(|h| h < t.maturity || h > state.height)
            || self.draw.is_none() && (!self.selected.is_empty() || self.recorded)
        {
            return Err(Error::Evidence);
        }
        if let Some(key) = self.draw {
            let ranked = rank(&self.applicants, key, 0)?;
            let expected = if state.height < t.maturity {
                usize::try_from(self.total()? / t.registration_floor)
                    .unwrap_or(usize::MAX)
                    .min(ranked.len())
            } else {
                self.selected.len()
            };
            if ranked.into_iter().take(expected).collect::<BTreeSet<_>>() != self.selected {
                return Err(Error::Evidence);
            }
        }
        Ok(())
    }
}
