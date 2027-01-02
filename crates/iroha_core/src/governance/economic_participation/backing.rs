//! One pooled sponsorship round. Depositors know the common rules before
//! paying. No deposit can name an applicant or be renewed against an individual.

use super::*;
use crate::governance::parliament::aligned_sortition_pulse_height_v1;
use iroha_data_model::governance::anonymous_ballot::ParliamentBallotParametersV1;
use selection::CampaignStanding;

#[derive(Clone, Debug, Default, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_core::governance::economic_participation::Backing")]
pub(super) struct Backing {
    pub(super) contributions: BTreeMap<AccountId, u64>,
    // Restoring a post-maturity record must still recover the original draw size.
    returned: u64,
    pub(super) personal: BTreeMap<AccountId, u64>,
    pub(super) applicants: BTreeMap<AccountId, CampaignStanding>,
    pub(super) selected: BTreeSet<AccountId>,
    pub(super) draw: Option<Id>,
    recorded: bool,
    held: BTreeSet<AccountId>,
    checked_at: Option<u64>,
}

// The first successful civic action may be much later than maturity. Each
// selected account has its own latest request height. Remove accounts that
// still owe service, keeping the working set bounded by the campaign size.
pub(super) fn exclude_references(
    world: &crate::state::WorldTransaction<'_, '_>,
    available: &mut BTreeMap<&AccountId, u64>,
    now: u64,
) {
    // The aggregate index has no start dates. Top-ups retain bonded_height,
    // and an original registration cannot end while any reference is live.
    // Without evidence of a new funded interval, keep an ambiguous hold.
    available.retain(|&member, cutoff| {
        !world
            .parliament_member_reference_counts
            .get(member)
            .is_some_and(|counts| counts.retains_citizenship_bond())
            || world.citizens.get(member).is_some_and(|bond| {
                bond.owner == *member
                    && !bond.amount.is_zero()
                    && *cutoff < bond.bonded_height
                    && bond.bonded_height <= now
            })
    });
    let due = &world.parliament_anonymous_due;
    if due.len() > usize::from(ParliamentBallotParametersV1::MAX_NONTERMINAL_ATTEMPTS) {
        available.clear();
        return;
    }
    for (id, _) in due.iter() {
        if available.is_empty() {
            break;
        }
        let Some(attempt) = world
            .parliament_anonymous_attempts
            .get(id)
            .filter(|a| a.attempt().id == *id)
        else {
            available.clear();
            return;
        };
        attempt.exclude_retained_bonds(available);
    }
}

impl CivicStateV1 {
    /// Refresh from the same verified pulse history used by anonymous
    /// Parliament. No transaction supplies a pulse, chooses a slot, or
    /// bypasses a still-live Parliament reference on withdrawal.
    pub(crate) fn sync_pulse(
        &mut self,
        state: &StateTransaction<'_, '_>,
    ) -> Result<CivicObservationV1> {
        let Some(terms) = self.policy.experiment else {
            return Ok(CivicObservationV1::default());
        };
        let now = state.block_height();
        let mut observation = CivicObservationV1::default();
        // Before cutoff the rules must schedule a genuine future native pulse.
        // Later changes in the epoch calendar cannot reassign that slot or
        // strand repayments and appeals under a previously selected rule.
        if now <= terms.cutoff {
            let period = state
                .world
                .sumeragi_npos_parameters()
                .map_err(|error| match error {
                    crate::execution_attempt::ExecutionAttemptError::Rejected(_) => Error::Evidence,
                    crate::execution_attempt::ExecutionAttemptError::Deferred(reason) => {
                        state.world.record_execution_deferral(reason);
                        Error::Pending
                    }
                })?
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
            let schedule = state.world.consensus_schedule();
            let epoch = &schedule.ready(now).map_err(|_| Error::Evidence)?.epoch;
            if epoch.mode != iroha_data_model::parameter::system::ConsensusMode::Npos
                || epoch.authorization.last_height % period != 0
            {
                return Err(Error::InvalidTerms);
            }
        }
        if self.backing.draw.is_none()
            && self.backing.returned == 0
            && (terms.slot..=terms.maturity).contains(&now)
        {
            let network = state.network_id();
            let session = BeaconSessionId::for_network_checked_v1(network).map_err(|error| {
                if let Some(reason) = error.local_refusal() {
                    state.world.record_execution_deferral(reason);
                    Error::Pending
                } else {
                    Error::Evidence
                }
            })?;
            if let Some(seed) = Self::verified_seed(state.world(), network, session, terms.slot)? {
                self.draw(network, terms.slot, seed, now)?;
                observation.pulse = Some((terms.slot, seed));
            }
        }
        if now >= terms.maturity {
            self.refresh_references(now, terms.maturity, |available| {
                exclude_references(state.world(), available, now);
            });
            observation.holds = Some(self.hold_mask()?);
        }
        Ok(observation)
    }

    fn verified_seed(
        world: &impl WorldReadOnly,
        network: &NetworkId,
        session: BeaconSessionId,
        slot: u64,
    ) -> Result<Option<Id>> {
        // Both live observation and replay derive the logical session from
        // `network`. Neither may substitute a different epoch's opening.
        if let Some((_, seed)) =
            crate::beacon::verified_pq_governance_pulse_v1(world, network, slot)
        {
            return Ok(Some(seed));
        }
        let Some(key) = world.global_beacon_pulse_slots().get(&(session, slot)) else {
            return Ok(None);
        };
        let pulse = world
            .global_beacon_pulses()
            .get(key)
            .ok_or(Error::Evidence)?;
        if pulse.pulse_id != *key || pulse.network_id != *network || pulse.height != slot {
            return Err(Error::Evidence);
        }
        crate::beacon::verified_persisted_global_threshold_beacon_governance_seed_v1(
            world, network, pulse, slot,
        )
        .map(Some)
        .map_err(|_| Error::Evidence)
    }

    /// Historical observations retain the original hold membership. A later
    /// world can verify the pulse, but a later release cannot erase a prior hold.
    pub(crate) fn replay_pulse(
        &mut self,
        world: &impl WorldReadOnly,
        network: &NetworkId,
        height: u64,
        observation: &CivicObservationV1,
    ) -> Result<()> {
        if let Some((slot, expected)) = observation.pulse {
            let session =
                BeaconSessionId::for_network_checked_v1(network).map_err(|_| Error::Evidence)?;
            if Self::verified_seed(world, network, session, slot)? != Some(expected) {
                return Err(Error::Evidence);
            }
        }
        self.replay_verified(network, height, observation)
    }

    pub(super) fn hold_mask(&self) -> Result<[u64; MAX_CIVIC_ACCOUNTS.div_ceil(64)]> {
        let mut mask = [0_u64; MAX_CIVIC_ACCOUNTS.div_ceil(64)];
        for (index, account) in self.backing.selected.iter().enumerate() {
            if self.backing.held.contains(account) {
                *mask.get_mut(index / 64).ok_or(Error::Capacity)? |= 1 << (index % 64);
            }
        }
        Ok(mask)
    }

    pub(super) fn replay_verified(
        &mut self,
        network: &NetworkId,
        height: u64,
        observation: &CivicObservationV1,
    ) -> Result<()> {
        let Some(terms) = self.policy.experiment else {
            return if *observation == CivicObservationV1::default() {
                Ok(())
            } else {
                Err(Error::Evidence)
            };
        };
        if let Some((slot, seed)) = observation.pulse {
            if !(terms.slot..=terms.maturity).contains(&height) || slot != terms.slot {
                return Err(Error::Evidence);
            }
            self.draw(network, slot, seed, height)?;
        }
        if observation.holds.is_some() != (height >= terms.maturity) {
            return Err(Error::Evidence);
        }
        if let Some(mask) = observation.holds {
            let mut held = BTreeSet::new();
            for (i, account) in self.backing.selected.iter().enumerate() {
                if mask.get(i / 64).ok_or(Error::Capacity)? & (1 << (i % 64)) != 0 {
                    held.insert(account.clone());
                }
            }
            // Reject every out-of-range bit, including unused words.
            if usize::try_from(mask.into_iter().map(u64::count_ones).sum::<u32>()).ok()
                != Some(held.len())
                || held.iter().any(|member| !self.backing.can_hold(member))
            {
                return Err(Error::Evidence);
            }
            self.backing.held = held;
            self.backing.checked_at = Some(height);
        }
        Ok(())
    }

    #[cfg(test)]
    pub(super) fn refresh_holds(&mut self, now: u64, retained: impl Fn(&AccountId) -> bool) {
        self.refresh_references(now, self.policy.experiment.unwrap().maturity, |available| {
            available.retain(|member, _| !retained(member));
        });
    }

    fn refresh_references(
        &mut self,
        now: u64,
        maturity: u64,
        exclude: impl FnOnce(&mut BTreeMap<&AccountId, u64>),
    ) {
        let eligible = self
            .backing
            .selected
            .iter()
            .filter(|member| self.backing.can_hold(member));
        let mut available = eligible
            .clone()
            .map(|member| {
                // A personal bond continues to support later obligations.
                let cutoff = if self.backing.personal.contains_key(member) {
                    u64::MAX
                } else {
                    maturity
                };
                (member, cutoff)
            })
            .collect();
        exclude(&mut available);
        self.backing.held = eligible
            .filter(|member| !available.contains_key(*member))
            .cloned()
            .collect();
        self.backing.checked_at = Some(now);
    }

    pub(super) fn draw(
        &mut self,
        network: &NetworkId,
        slot: u64,
        output: Id,
        height: u64,
    ) -> Result<()> {
        let terms = self.policy.experiment.as_ref().ok_or(Error::Closed)?;
        if self.backing.draw.is_some() || self.backing.returned != 0 {
            return Err(Error::Duplicate);
        }
        if slot != terms.slot || !(slot..=terms.maturity).contains(&height) {
            return Err(Error::Stale);
        }
        let key = digest(&(terms.campaign, *network, slot, output))?;
        let available = self.backing.total()? / terms.registration_floor;
        let ranking = rank_enrolled(&self.backing.applicants, terms.slot, key, 0)?;
        let count = usize::try_from(available).unwrap_or(usize::MAX);
        // The pulse identifies the draw. Only its observation height determines
        // whether a new service invitation can still be acted on. self.height
        // still refers to the preceding civic action during sync and replay.
        if !self.trial.archived() && height <= terms.service_end {
            self.trial.draw(terms, key)?;
        }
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
                if self.backing.applicants.keys().any(|m| {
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
                let standing = self.require_applicant(signer, t)?;
                if self
                    .backing
                    .applicants
                    .insert(signer.clone(), standing)
                    .is_some()
                {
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
            Action::ReturnSubscription(owner) => {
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
                    .remove(&owner)
                    .ok_or(Error::Unauthorized)?;
                self.backing.returned = self
                    .backing
                    .returned
                    .checked_add(principal)
                    .ok_or(Error::Overflow)?;
                Ok(Some(transfer(escrow, &owner, principal)))
            }
            Action::ReleasePersonalBond(owner) => {
                if now
                    < t.maturity
                        .checked_add(t.withdrawal_delay)
                        .ok_or(Error::Overflow)?
                    || self.backing.checked_at != Some(now)
                    || self.backing.held.contains(&owner)
                {
                    return Err(Error::Pending);
                }
                let amount = self
                    .backing
                    .personal
                    .remove(&owner)
                    .ok_or(Error::Unauthorized)?;
                Ok(Some(transfer(escrow, &owner, amount)))
            }
            _ => Err(Error::InvalidTerms),
        }
    }

    pub(super) fn require_applicant(
        &self,
        signer: &AccountId,
        t: &ParticipationTermsV1,
    ) -> Result<CampaignStanding> {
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
        Ok(row.into())
    }
}

// A corrected enrollment stays in the intake record, but a decision made
// before cutoff can disqualify it from both independent draws.
pub(super) fn rank_enrolled(
    enrolled: &BTreeMap<AccountId, CampaignStanding>,
    slot: u64,
    key: Id,
    domain: u8,
) -> Result<Vec<AccountId>> {
    let eligible = enrolled
        .iter()
        .filter(|(_, row)| row.eligible(slot))
        .map(|(id, _)| id.clone())
        .collect();
    rank(&eligible, key, domain)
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
    // Once a selected member's pooled hold has ended it cannot revive, even
    // in the same block. Personal substitution changes the collateral owner.
    fn can_hold(&self, member: &AccountId) -> bool {
        self.checked_at.is_none()
            || self.held.contains(member)
            || self.personal.contains_key(member)
    }

    pub(super) fn retain_parties(&self, accounts: &mut BTreeSet<AccountId>) {
        accounts.extend(self.contributions.keys().cloned());
        accounts.extend(self.personal.keys().cloned());
        if !self.contributions.is_empty() {
            if self.draw.is_some() {
                accounts.extend(self.selected.iter().cloned());
            } else {
                accounts.extend(self.applicants.keys().cloned());
            }
        }
    }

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
            || !self.held.is_subset(&self.selected)
            || self
                .personal
                .iter()
                .any(|(a, n)| *n != t.registration_floor || !self.selected.contains(a))
            || self
                .checked_at
                .is_some_and(|h| h < t.maturity || h > state.height)
            || self.returned > 0 && state.height < t.maturity
            || !self.personal.is_empty() && state.height < t.maturity
            || self.draw.is_some() && state.height < t.slot
            || self.draw.is_none() && (!self.selected.is_empty() || self.recorded)
        {
            return Err(Error::Evidence);
        }
        if let Some(key) = self.draw {
            let ranked = rank_enrolled(&self.applicants, t.slot, key, 0)?;
            let total = self
                .total()?
                .checked_add(self.returned)
                .ok_or(Error::Overflow)?;
            let expected = usize::try_from(total / t.registration_floor)
                .unwrap_or(usize::MAX)
                .min(ranked.len());
            if ranked.into_iter().take(expected).collect::<BTreeSet<_>>() != self.selected {
                return Err(Error::Evidence);
            }
        }
        Ok(())
    }
}
