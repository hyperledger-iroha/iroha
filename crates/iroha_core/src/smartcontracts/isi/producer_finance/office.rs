//! Signed acceptances of an office, and the reads that authority checks share.
//!
//! A motion that names someone as an officer or a reviewer excludes them from the voters. So
//! each person it newly names signs an acceptance of that exact motion first. The record
//! binds the digest of the motion, round included, and never changes afterwards. It
//! confers nothing: without a passed motion nobody holds an office.
//!
//! An account ID that was deleted or replaced cannot take an office, so one person who signed
//! could void three votes. Every attempt that opens therefore keeps the accounts of the
//! people who signed for its motion until its 90 days are over ([`keep_nominees`]).

use std::collections::BTreeSet;

use iroha_data_model::governance::economics::{
    authority::{EconomicMotionV1, EconomicStageV1},
    roll::MOTION_WINDOW_MS_V1,
};

use super::*;

/// One person's signed acceptance of the offices one motion gives them.
#[derive(Debug, Clone, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_core::smartcontracts::isi::producer_finance::OfficeAcceptanceV1")]
pub(crate) struct OfficeAcceptanceV1 {
    /// Digest of the exact motion.
    pub(crate) motion: Id,
    /// Who signed.
    pub(crate) account: AccountId,
    /// Height of the signing block.
    pub(crate) height: u64,
    /// Time of the signing block.
    pub(crate) timestamp_ms: u64,
}

fn acceptance_key(motion: &Id, account: &AccountId) -> Result<String> {
    Ok(format!(
        "accept/{}/{}",
        hex::encode(motion),
        hex::encode(digest(account)?)
    ))
}

/// Economic records that an authority check reads. A live transaction keeps the original
/// refusal of a node that could not decode one. A restored cut has no transaction to defer.
pub(crate) trait AuthorityRecords {
    /// Terms of a retained mandate.
    fn mandate(&self, id: Id) -> Result<Option<MandateV1>>;
    /// The authorization that installed a mandate.
    fn authorization(&self, id: Id) -> Result<Option<AuthorizationV1>>;
    /// The acceptance `account` signed for a motion.
    fn acceptance(&self, motion: Id, account: &AccountId) -> Result<Option<OfficeAcceptanceV1>>;
    /// Until when the motions that `account` signed for keep its ID.
    fn kept_until(&self, account: &AccountId) -> Result<Option<u64>>;

    /// The mandate a motion on `terms` would replace, if it is still in force. Its officers
    /// hold their office. A terminated mandate has none.
    fn in_force(&self, terms: &MandateV1) -> Result<Option<MandateV1>> {
        let Some(id) = terms.predecessor else {
            return Ok(None);
        };
        let prior = self.mandate(id)?.ok_or(R::Evidence)?;
        let action = self.authorization(id)?.ok_or(R::Evidence)?.action;
        Ok((action != EconomicActionV1::Terminate).then_some(prior))
    }
}

/// [`AuthorityRecords`] of a restored or read-only cut.
pub(crate) struct Retained<'a, W>(pub(crate) &'a W);

impl<W: WorldReadOnly> AuthorityRecords for Retained<'_, W> {
    fn mandate(&self, id: Id) -> Result<Option<MandateV1>> {
        mandate(self.0, id)
    }
    fn authorization(&self, id: Id) -> Result<Option<AuthorizationV1>> {
        authorization(self.0, id)
    }
    fn acceptance(&self, motion: Id, account: &AccountId) -> Result<Option<OfficeAcceptanceV1>> {
        self.0
            .economic_records()
            .get(&acceptance_key(&motion, account)?)
            .map(|bytes| decode(bytes))
            .transpose()
    }
    fn kept_until(&self, account: &AccountId) -> Result<Option<u64>> {
        self.0
            .economic_records()
            .get(&key(NOMINEE, digest(account)?))
            .map(|bytes| decode(bytes))
            .transpose()
    }
}

impl AuthorityRecords for WorldTransaction<'_, '_> {
    fn mandate(&self, id: Id) -> Result<Option<MandateV1>> {
        transaction_mandate(self, id)
    }
    fn authorization(&self, id: Id) -> Result<Option<AuthorizationV1>> {
        read_transaction(self, "authorization", id)
    }
    fn acceptance(&self, motion: Id, account: &AccountId) -> Result<Option<OfficeAcceptanceV1>> {
        self.economic_records
            .get(&acceptance_key(&motion, account)?)
            .map(|bytes| request_frame(self, bytes, ROW_LIMIT))
            .transpose()
    }
    fn kept_until(&self, account: &AccountId) -> Result<Option<u64>> {
        self.economic_records
            .get(&bindings::account_row(self, NOMINEE, account)?)
            .map(|bytes| request_frame(self, bytes, ROW_LIMIT))
            .transpose()
    }
}

/// Family of the rows that keep a nominee's account, one per account.
const NOMINEE: &str = "nominee";

/// The end of the 90 days after an attempt opened at `created_ms`. The votes of its motion
/// close no later. An attempt that is still open then keeps the accounts itself.
pub(crate) fn nominees_until(created_ms: u64) -> Result<u64> {
    add(created_ms, MOTION_WINDOW_MS_V1)
}

/// Keep the accounts of `nominees`, who signed for the motion of the attempt that opens at
/// `created_ms`.
pub(crate) fn keep_nominees(
    world: &mut WorldTransaction<'_, '_>,
    nominees: &[AccountId],
    created_ms: u64,
) -> Result<()> {
    let until = nominees_until(created_ms)?;
    for account in nominees {
        if world.kept_until(account)?.is_some_and(|kept| kept >= until) {
            continue;
        }
        let name = bindings::account_row(world, NOMINEE, account)?;
        let bytes = encode_transaction(world, &until)?;
        world.economic_records.insert(name, bytes);
    }
    Ok(())
}

/// Whether a motion that `account` signed for keeps its ID at `now_ms`. A row that this node
/// cannot read keeps it as well.
pub(super) fn keeps_nominee(
    world: &WorldTransaction<'_, '_>,
    account: &AccountId,
    now_ms: u64,
) -> bool {
    !world.economic_records.is_empty()
        && world
            .kept_until(account)
            .map_or(true, |kept| kept.is_some_and(|until| now_ms < until))
}

/// Record the signer's acceptance of the office that `motion` gives them.
pub(super) fn accept(
    state: &mut StateTransaction<'_, '_>,
    signer: &AccountId,
    op: &OperationV1,
    motion: &[u8],
) -> Execution<()> {
    // As for every economic record: without a qualified ballot restore admits none.
    if !crate::governance::economic_authority::ballots_bind() {
        return Err(refusal(R::Unauthorized));
    }
    let world = &state.world;
    let motion: EconomicMotionV1 =
        request_frame(world, motion, MAX_OPERATION_BYTES).map_err(refusal)?;
    // A signature covers the motion across all of its stages. Validate the
    // only possible first stage before retaining an immutable acceptance.
    let stage = if motion.action.constitutional() {
        EconomicStageV1::FirstAssembly
    } else {
        EconomicStageV1::Ordinary
    };
    let proposal = EconomicProposalV1 { motion, stage };
    let invalid = |original| {
        world.attempt_error_to_instruction_error(
            crate::execution_attempt::canonical_decode_attempt_error(original, |_| {
                refusal(R::InvalidTerms)
            }),
        )
    };
    let terms = proposal.checked_mandate().map_err(invalid)?;
    let motion = &proposal.motion;
    let id = motion.digest().map_err(invalid)?;
    if motion.facility != terms.facility
        || motion.root != terms.root
        || &motion.root != state.network_id().as_bytes()
        || op.facility != terms.facility
        || op.business != op.facility
        || op.mandate != terms.id().map_err(refusal)?
        || op.operation != id
        || op.prior != 0
    {
        return Err(refusal(R::Stale));
    }
    let prior = terms
        .predecessor
        .map(|id| transaction_mandate(world, id)?.ok_or(R::Evidence))
        .transpose()
        .map_err(refusal)?;
    let expected = EconomicProposalV1::required_recusals(&motion.proposer, &terms, prior.as_ref())
        .map_err(refusal)?;
    if motion.recusals != expected {
        return Err(refusal(R::Conflict));
    }
    let in_force = world.in_force(&terms).map_err(refusal)?;
    let named =
        EconomicProposalV1::required_acceptances(&motion.proposer, &terms, in_force.as_ref())
            .map_err(refusal)?;
    if named.binary_search(signer).is_err() {
        return Err(refusal(R::Unauthorized));
    }
    let name = acceptance_key(&id, signer).map_err(refusal)?;
    if world.economic_records.get(&name).is_some() {
        return Err(refusal(R::Duplicate));
    }
    let row = OfficeAcceptanceV1 {
        motion: id,
        account: signer.clone(),
        height: state.block_height(),
        timestamp_ms: state.block_unix_timestamp_ms(),
    };
    let bytes = encode_transaction(world, &row).map_err(refusal)?;
    state.world.economic_records.insert(name, bytes);
    Ok(())
}

/// The restored acceptances are the ones their contents name. Which motion needs one is
/// checked with that motion's attempt.
pub(super) fn restore_acceptances(
    world: &impl WorldReadOnly,
    height: u64,
    tip_ms: Option<u64>,
    seen: &mut BTreeSet<String>,
) -> Result<()> {
    for (name, bytes) in world
        .economic_records()
        .iter()
        .filter(|(name, _)| name.starts_with("accept/"))
    {
        let row: OfficeAcceptanceV1 = decode(bytes)?;
        if name != &acceptance_key(&row.motion, &row.account)?
            || row.motion == [0; 32]
            || !(1..=height).contains(&row.height)
            || tip_ms.is_none_or(|tip| row.timestamp_ms > tip)
            || row.account.class() == AccountClass::Protocol
            || !seen.insert(name.clone())
        {
            return Err(R::Evidence);
        }
    }
    Ok(())
}

/// Every row that keeps a nominee's account is the one that the recorded attempts give. That
/// no nominee lacks one is checked with each attempt.
pub(super) fn restore_nominees(
    world: &impl WorldReadOnly,
    seen: &mut BTreeSet<String>,
) -> Result<()> {
    let prefix = format!("{NOMINEE}/");
    let kept = |(name, _): &(&String, &Vec<u8>)| name.starts_with(&prefix);
    if !world.economic_records().iter().any(|row| kept(&row)) {
        return Ok(());
    }
    let mut expected = BTreeMap::<String, u64>::new();
    for (_, attempt) in world.parliament_anonymous_attempts().iter() {
        let Some(proposal) = attempt.economic_proposal() else {
            continue;
        };
        let terms = proposal.checked_mandate().map_err(|_| R::Evidence)?;
        let in_force = Retained(world).in_force(&terms)?;
        let until = nominees_until(attempt.qualification().created_at_ms())?;
        for account in EconomicProposalV1::required_acceptances(
            &proposal.motion.proposer,
            &terms,
            in_force.as_ref(),
        )? {
            let last = expected.entry(key(NOMINEE, digest(&account)?)).or_default();
            *last = until.max(*last);
        }
    }
    for (name, _) in world.economic_records().iter().filter(kept) {
        let until = expected.get(name).ok_or(R::Evidence)?;
        restore::indexed(world, name.clone(), until, seen)?;
    }
    Ok(())
}
