//! Referenda that citizens create under the governed citizen referendum modules
//! (`specs/governance_pipeline.md`, "Citizen referenda").
//!
//! [`iroha_data_model::isi::citizen_referendum::CreateCitizenReferendumV1`]
//! writes an ordinary standalone PLAIN referendum with its policy
//! frozen, and beside it the author and the words. The opening, tally, decision and lock release
//! stay with the first module. `dispatch` answers the two ballot instructions once a root
//! selects the addition: every citizen can vote in a referendum of the citizen table. A ballot
//! for any other selector goes back to the first handlers and needs a permission that names it.

use iroha_config::parameters::actual::Governance;
use iroha_data_model::{
    account::AccountId,
    governance::{
        citizen_referendum::{CitizenReferendumV1, validate_citizen_referendum_text_v1},
        conviction::{PlainConvictionPolicyV1, PlainVotingContextV1, PlainVotingResultV1},
    },
    isi::{
        InstructionBox,
        citizen_referendum::CreateCitizenReferendumV1,
        error::{InstructionExecutionError as Error, InvalidParameterError},
        governance::{CastPlainBallot, UpdatePlainConviction},
    },
};
use iroha_executor_data_model::permission::governance::CanSubmitGovernanceBallot;
use iroha_primitives::numeric::Quantity;
use mv::storage::StorageReadOnly;

use super::{Execute, helpers::account_holds};
use crate::state::{
    GovernanceLockCustody, GovernanceLockRecord, GovernanceReferendumMode,
    GovernanceReferendumRecord, GovernanceReferendumStatus, StateTransaction, WorldReadOnly,
    validate_next_block_governance_lock,
};

/// Why an account cannot create a referendum now, whatever it writes in the instruction.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CitizenReferendumRefusal {
    /// The root does not select the addition.
    #[error("citizen referenda are not selected")]
    NotSelected,
    /// The network's policy turns public ballots off.
    #[error("plain voting mode disabled by policy")]
    PlainVotingDisabled,
    /// The account has no citizenship record at the configured bond.
    #[error("only a citizen at the configured bond can create a referendum")]
    CitizenshipRequired,
    /// The account's previous referendum has not closed.
    #[error("the proposer's referendum `{0}` has not closed")]
    ActiveReferendum(String),
}

/// The voting windows that a creation can choose when a block at one height includes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CitizenReferendumWindows {
    /// Lowest first voting height.
    pub earliest_start: u64,
    /// Highest first voting height.
    pub latest_start: u64,
    /// Fewest voting heights, counting both ends.
    pub minimum_blocks: u64,
    /// Most voting heights, counting both ends.
    pub maximum_blocks: u64,
}

impl CitizenReferendumWindows {
    /// The windows for a creation at `height`.
    ///
    /// `min_enactment_delay` is the notice that voters get and `window_span` bounds the window,
    /// as for every other referendum of the network. A notice longer than the span allows only
    /// the longest window at the one possible start.
    #[must_use]
    pub fn at(governance: &Governance, height: u64) -> Self {
        let maximum_blocks = governance.window_span.max(1);
        let notice = governance.min_enactment_delay.max(1);
        Self {
            earliest_start: height.saturating_add(notice),
            latest_start: height.saturating_add(maximum_blocks.max(notice)),
            minimum_blocks: notice.min(maximum_blocks),
            maximum_blocks,
        }
    }

    fn check(self, start: u64, end: u64) -> Result<(), Error> {
        if !(self.earliest_start..=self.latest_start).contains(&start) {
            return Err(invalid(format!(
                "start_height must be from {} to {}",
                self.earliest_start, self.latest_start
            )));
        }
        let blocks = end
            .checked_sub(start)
            .and_then(|span| span.checked_add(1))
            .unwrap_or(0);
        if !(self.minimum_blocks..=self.maximum_blocks).contains(&blocks) {
            return Err(invalid(format!(
                "the voting window must have from {} to {} blocks",
                self.minimum_blocks, self.maximum_blocks
            )));
        }
        Ok(())
    }
}

fn invalid(reason: impl Into<String>) -> Error {
    Error::InvalidParameter(InvalidParameterError::SmartContract(reason.into()))
}

fn refused(refusal: &CitizenReferendumRefusal) -> Error {
    Error::InvariantViolation(refusal.to_string().into())
}

/// Whether `account` holds a citizenship record at the configured bond.
///
/// A configured bond of zero does not make every account a citizen: a record must exist.
pub fn is_citizen(
    world: &impl WorldReadOnly,
    governance: &Governance,
    account: &AccountId,
) -> bool {
    world
        .citizens()
        .get(account)
        .is_some_and(|record| record.amount >= governance.citizenship_bond_amount)
}

/// The referendum that `account` created and that a block at `height` still finds unclosed.
///
/// An account has one row in the proposer table, for its latest referendum, and cannot create
/// another before that one closes. A missing referendum counts as open.
pub fn open_referendum_of<'world>(
    world: &'world impl WorldReadOnly,
    account: &AccountId,
    height: u64,
) -> Option<&'world String> {
    world
        .citizen_referendum_proposers()
        .get(account)
        .filter(|id| {
            world
                .governance_referenda()
                .get(*id)
                .is_none_or(|record| !record.is_closed_at(height))
        })
}

/// Why a block at `height` accepts no referendum from `account`, or `None`.
///
/// # Errors
/// Refuses a root that selects only a part of the addition.
pub fn creation_refusal(
    world: &impl WorldReadOnly,
    governance: &Governance,
    account: &AccountId,
    height: u64,
) -> Result<Option<CitizenReferendumRefusal>, crate::runtime::CatalogError> {
    use CitizenReferendumRefusal as Refusal;

    if !crate::runtime::citizen_referenda_enabled(world.runtime_selection())? {
        return Ok(Some(Refusal::NotSelected));
    }
    if !governance.plain_voting_enabled {
        return Ok(Some(Refusal::PlainVotingDisabled));
    }
    if !is_citizen(world, governance, account) {
        return Ok(Some(Refusal::CitizenshipRequired));
    }
    Ok(open_referendum_of(world, account, height).map(|id| Refusal::ActiveReferendum(id.clone())))
}

/// The shortest lock, in blocks, of a public ballot that a block at `height` includes.
///
/// A lock lasts one conviction step at least, and until `end_height`. A ballot that replaces the
/// voter's `retained` lock never shortens it.
fn shortest_lock(
    policy: &PlainConvictionPolicyV1,
    end_height: u64,
    height: u64,
    retained: Option<&GovernanceLockRecord>,
) -> u64 {
    let shortest = policy
        .conviction_step_blocks
        .max(end_height.saturating_sub(height));
    retained.map_or(shortest, |lock| {
        shortest
            .max(lock.duration_blocks)
            .max(lock.expiry_height.saturating_sub(height))
    })
}

/// The longest lock, in blocks, of a ballot in a citizen referendum.
///
/// It is the shortest lock with full conviction, or the shortest lock of a ballot in the first
/// voting block if that is longer. More blocks add no weight, and would only hold one of the
/// ledger's bounded places. The limit never depends on the block that includes a ballot, so a
/// ballot stays valid when a later block includes it, and a voter can always raise a retained one.
fn longest_lock(
    policy: &PlainConvictionPolicyV1,
    referendum: &GovernanceReferendumRecord,
    retained: Option<&GovernanceLockRecord>,
) -> u64 {
    let full_conviction = policy
        .max_conviction
        .saturating_sub(1)
        .saturating_mul(policy.conviction_step_blocks);
    shortest_lock(policy, referendum.h_end, referendum.h_start, None)
        .max(full_conviction)
        .max(retained.map_or(0, |lock| lock.duration_blocks))
}

/// Refuse a ballot of `voter` in a citizen referendum whose lock lasts too long.
pub(super) fn ensure_lock_is_not_too_long(
    referendum_id: &String,
    duration_blocks: u64,
    voter: &AccountId,
    stx: &StateTransaction<'_, '_>,
) -> Result<(), Error> {
    let referendum = stx
        .world
        .governance_referenda
        .get(referendum_id)
        .ok_or_else(|| invalid("referendum not found"))?;
    let retained = stx
        .world
        .governance_locks
        .get(referendum_id)
        .and_then(|locks| locks.locks.get(voter));
    let policy = referendum.plain_policy().map_err(invalid)?;
    let longest = longest_lock(policy, referendum, retained);
    if duration_blocks > longest {
        return Err(invalid(format!(
            "duration_blocks must be at most {longest}: a longer lock adds no weight"
        )));
    }
    Ok(())
}

/// Why an account cannot vote in a public referendum in one block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlainBallotRefusal {
    /// The network's policy turns public ballots off.
    PlainVotingDisabled,
    /// The block comes before the first voting height.
    NotOpenYet,
    /// The block comes after the last voting height.
    Closed,
    /// The account has no citizenship record at the configured bond.
    CitizenshipRequired,
    /// The referendum needs a permission that names it, and the account has none.
    PermissionRequired,
    /// The account's ballot was slashed and not restored.
    Slashed,
}

/// What an account can do in a public referendum in one block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlainBallotAdvice {
    /// Why execution refuses every ballot of the account, or `None`.
    pub refusal: Option<PlainBallotRefusal>,
    /// Whether the ledger retains as many ballots as it can, so that it refuses this one as well.
    /// Decided only without another refusal. An account that has a ballot here keeps its place.
    pub at_capacity: bool,
    /// Whether the account raises its retained ballot instead of casting a first one.
    pub update: bool,
    /// Least bond. An update must also raise the bond or the expiry.
    pub minimum_amount: Quantity,
    /// Shortest lock. It gets shorter with every block until the referendum closes.
    pub minimum_duration_blocks: u64,
}

/// What `account` can do in `referendum` in the next block, at `height`.
///
/// # Errors
/// Refuses a referendum that has no public voting policy.
pub fn plain_ballot_advice(
    world: &impl WorldReadOnly,
    governance: &Governance,
    referendum_id: &String,
    referendum: &GovernanceReferendumRecord,
    account: &AccountId,
    height: u64,
) -> Result<PlainBallotAdvice, String> {
    use PlainBallotRefusal as Refusal;

    let policy = referendum.plain_policy()?;
    let retained = world
        .governance_locks()
        .get(referendum_id)
        .and_then(|locks| locks.locks.get(account));
    let by_citizenship = world.citizen_referenda().get(referendum_id).is_some();
    let citizen = is_citizen(world, governance, account)
        || (!by_citizenship && governance.citizenship_bond_amount.is_zero());
    let permitted = || {
        let required = CanSubmitGovernanceBallot {
            referendum_id: referendum_id.clone(),
        }
        .into();
        by_citizenship || account_holds(world, account, |permission| *permission == required)
    };
    let refusal = if !governance.plain_voting_enabled {
        Some(Refusal::PlainVotingDisabled)
    } else if referendum.is_closed_at(height) {
        Some(Refusal::Closed)
    } else if height < referendum.h_start {
        Some(Refusal::NotOpenYet)
    } else if !citizen {
        Some(Refusal::CitizenshipRequired)
    } else if !permitted() {
        Some(Refusal::PermissionRequired)
    } else if retained.is_some_and(|lock| !lock.slashed.is_zero()) {
        Some(Refusal::Slashed)
    } else {
        None
    };
    let mut minimum_amount = policy.minimum_bond.clone();
    if let Some(lock) = retained {
        minimum_amount = minimum_amount.max(lock.amount.clone());
    }
    let minimum_duration_blocks = shortest_lock(policy, referendum.h_end, height, retained);
    let at_capacity = refusal.is_none()
        && validate_next_block_governance_lock(
            world,
            referendum_id,
            account,
            &GovernanceLockCustody::of_plain_ballots(policy),
            height,
        )
        .is_err();
    Ok(PlainBallotAdvice {
        refusal,
        at_capacity,
        update: retained.is_some(),
        minimum_amount,
        minimum_duration_blocks,
    })
}

/// Execute a ballot for a citizen referendum, or return `None` for every other selector.
pub(super) fn dispatch(
    instruction: &InstructionBox,
    authority: &AccountId,
    stx: &mut StateTransaction<'_, '_>,
) -> Option<Result<(), Error>> {
    match crate::runtime::citizen_referenda_enabled(stx.world.runtime_selection()) {
        Ok(true) => {}
        Ok(false) => return Some(Err(refused(&CitizenReferendumRefusal::NotSelected))),
        Err(error) => return Some(Err(Error::InvariantViolation(error.to_string().into()))),
    }
    let any = instruction.as_any();
    if let Some(ballot) = any.downcast_ref::<CastPlainBallot>() {
        stx.world.citizen_referenda.get(&ballot.referendum_id)?;
        return Some(super::world::isi::cast_plain_ballot(
            ballot.clone(),
            super::world::isi::PlainBallotRight::Citizenship,
            authority,
            stx,
        ));
    }
    let update = any.downcast_ref::<UpdatePlainConviction>()?;
    stx.world.citizen_referenda.get(&update.referendum_id)?;
    Some(super::world::isi::update_plain_conviction(
        update.clone(),
        super::world::isi::PlainBallotRight::Citizenship,
        authority,
        stx,
    ))
}

/// Freeze the selected asset and its own decimal scale. The keyless implementation
/// always denominates new citizen ballots in the citizenship bond asset. The original
/// module and standalone ballots retain the configured voting asset.
fn frozen_policy(
    stx: &mut StateTransaction<'_, '_>,
    keyless: bool,
) -> Result<PlainConvictionPolicyV1, Error> {
    let asset = if keyless {
        stx.gov.citizenship_asset_id.clone()
    } else {
        stx.gov.voting_asset_id.clone()
    };
    let asset_scale = stx
        .numeric_spec_for(&asset)
        .map_err(Error::from)?
        .scale()
        .ok_or_else(|| invalid("the voting asset has no fixed decimal scale"))?;
    let governance = &stx.gov;
    Ok(PlainConvictionPolicyV1 {
        asset_definition_id: asset,
        asset_scale,
        conviction_step_blocks: governance.conviction_step_blocks,
        max_conviction: governance.max_conviction,
        approval_threshold_numerator: governance.approval_threshold_q_num,
        approval_threshold_denominator: governance.approval_threshold_q_den,
        minimum_turnout: governance.min_turnout,
        minimum_bond: governance.min_bond_amount.clone(),
        bond_escrow_account: governance.bond_escrow_account.clone(),
        slash_receiver_account: governance.slash_receiver_account.clone(),
    })
}

impl Execute for CreateCitizenReferendumV1 {
    fn execute(
        self,
        authority: &AccountId,
        stx: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        let created_at_height = stx._curr_block.height().get();
        if let Some(refusal) = creation_refusal(&stx.world, &stx.gov, authority, created_at_height)
            .map_err(|error| Error::InvariantViolation(error.to_string().into()))?
        {
            return Err(refused(&refusal));
        }
        validate_citizen_referendum_text_v1(&self.referendum_id, &self.title, &self.question)
            .map_err(|error| invalid(error.to_string()))?;
        CitizenReferendumWindows::at(&stx.gov, created_at_height)
            .check(self.start_height, self.end_height)?;
        let world = &stx.world;
        if world
            .governance_referenda
            .get(&self.referendum_id)
            .is_some()
            || world.citizen_referenda.get(&self.referendum_id).is_some()
            || world.elections.get(&self.referendum_id).is_some()
            || world.governance_locks.get(&self.referendum_id).is_some()
        {
            return Err(Error::InvariantViolation(
                "referendum_id is already used".into(),
            ));
        }
        let custody =
            crate::runtime::citizen_referenda_keyless_custody(stx.world.runtime_selection())
                .map_err(|error| Error::InvariantViolation(error.to_string().into()))?;
        let mut policy = frozen_policy(stx, custody.is_some())?;
        if let Some((escrow, receiver)) = &custody {
            // Both IDs are derived by the selected implementation. Neither the proposer nor
            // a local configuration supplies them. An existing controller is inconsistent.
            if escrow == receiver
                || [escrow, receiver].into_iter().any(|id| {
                    id.class() != iroha_data_model::account::AccountClass::Protocol
                        || stx.world.account_controller(id).is_some()
                })
            {
                return Err(Error::InvariantViolation(
                    "citizen ballot custody requires distinct protocol accounts".into(),
                ));
            }
            policy.bond_escrow_account.clone_from(escrow);
            policy.slash_receiver_account.clone_from(receiver);
        }
        let referendum = GovernanceReferendumRecord {
            h_start: self.start_height,
            h_end: self.end_height,
            status: GovernanceReferendumStatus::Proposed,
            mode: GovernanceReferendumMode::Plain,
            plain_context: PlainVotingContextV1::Conviction(policy),
            plain_result: PlainVotingResultV1::Pending,
        };
        referendum.validate_context().map_err(invalid)?;
        // Install the two controller-free rows only after every creation check. Existing
        // rows, balances, genesis policy and custody of earlier referenda remain untouched.
        if let Some((escrow, receiver)) = custody {
            super::helpers::ensure_custody_account(&escrow, stx)?;
            super::helpers::ensure_custody_account(&receiver, stx)?;
        }
        stx.world
            .governance_referenda
            .insert(self.referendum_id.clone(), referendum);
        stx.world
            .citizen_referendum_proposers
            .insert(authority.clone(), self.referendum_id.clone());
        stx.world.citizen_referenda.insert(
            self.referendum_id,
            CitizenReferendumV1 {
                proposer: authority.clone(),
                title: self.title,
                question: self.question,
                details_digest: self.details_digest,
                created_at_height,
            },
        );
        Ok(())
    }
}

#[cfg(test)]
mod network_tests;
#[cfg(test)]
mod tests;
