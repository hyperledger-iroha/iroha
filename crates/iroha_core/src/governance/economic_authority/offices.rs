//! Who a motion excludes from the voters, and their consent.

use producer_finance::office::AuthorityRecords;

use super::*;

/// Rebuild the exclusions using the prior immutable revision and require every signature of
/// the people the motion newly names. One acceptance covers the three votes on one motion.
/// Each was signed no later than the attempt that opened at `created_ms`, and before the
/// review in the block at `started` began, if it did. It returns those people.
pub(super) fn check(
    records: &impl AuthorityRecords,
    proposal: &EconomicProposalV1,
    mandate: &MandateV1,
    created_ms: u64,
    started: Option<u64>,
) -> Checked<Vec<AccountId>> {
    let motion = &proposal.motion;
    check_recusals(records, proposal, mandate).map_err(refused)?;
    let in_force = records.in_force(mandate).map_err(refused)?;
    let named =
        EconomicProposalV1::required_acceptances(&motion.proposer, mandate, in_force.as_ref())
            .map_err(refused)?;
    if named.is_empty() {
        return Ok(named);
    }
    let id = motion
        .digest()
        .map_err(|original| canonical_decode_attempt_error(original, invalid))?;
    let mut missing = Vec::new();
    for account in &named {
        let signed = records.acceptance(id, account).map_err(refused)?;
        if signed.is_none_or(|row| {
            row.motion != id
                || row.account != *account
                || row.timestamp_ms > created_ms
                || started.is_some_and(|height| row.height >= height)
        }) {
            missing.push(account.to_string());
        }
    }
    if missing.is_empty() {
        Ok(named)
    } else {
        Err(ExecutionAttemptError::Rejected(invalid(format_args!(
            "this motion names people who have not signed their acceptance: {}",
            missing.join(", ")
        ))))
    }
}

/// Refuse a motion that names an account that does not exist. It could pass its votes, and
/// then have no effect.
pub(super) fn check_registered(world: &impl WorldReadOnly, nominees: &[AccountId]) -> Checked<()> {
    let missing: Vec<_> = nominees
        .iter()
        .filter(|account| world.accounts().get(*account).is_none())
        .map(ToString::to_string)
        .collect();
    if missing.is_empty() {
        Ok(())
    } else {
        Err(ExecutionAttemptError::Rejected(invalid(format_args!(
            "this motion names accounts that do not exist: {}",
            missing.join(", ")
        ))))
    }
}

/// The attempt that opened at `created_ms` keeps the account of each of its `nominees`.
pub(super) fn check_kept(
    records: &impl AuthorityRecords,
    nominees: &[AccountId],
    created_ms: u64,
) -> Checked<()> {
    let until = producer_finance::office::nominees_until(created_ms).map_err(refused)?;
    for account in nominees {
        if records
            .kept_until(account)
            .map_err(refused)?
            .is_none_or(|kept| kept < until)
        {
            return Err(refused(RefusalV1::Evidence));
        }
    }
    Ok(())
}

/// For fixed nominees the exclusion list is deterministic, so a motion cannot leave out or
/// add anyone.
pub(super) fn check_recusals(
    records: &impl AuthorityRecords,
    proposal: &EconomicProposalV1,
    mandate: &MandateV1,
) -> Result<(), RefusalV1> {
    let prior = mandate
        .predecessor
        .map(|id| records.mandate(id)?.ok_or(RefusalV1::Evidence))
        .transpose()?;
    let expected =
        EconomicProposalV1::required_recusals(&proposal.motion.proposer, mandate, prior.as_ref())?;
    if expected != proposal.motion.recusals {
        return Err(RefusalV1::Conflict);
    }
    Ok(())
}
