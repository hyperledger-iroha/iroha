//! The anonymous Parliament tables and their restore check (design §12.3, slice 2).
//!
//! World keeps five tables for the anonymous family, added by the
//! `iroha.governance.parliament.anonymous.v1` release addition:
//!
//! - `world.parliament_anonymous_attempts`: the State of each attempt;
//! - `world.parliament_anonymous_registrations`: the credential of each accepted binding
//!   assignment, keyed by the assignment, whose identifier binds its election and member;
//! - `world.parliament_anonymous_boards`: the board of each sealed binding jury, keyed by its
//!   ballot scope;
//! - `world.parliament_anonymous_due`: the due index, every nonterminal attempt with the
//!   scopes of its boards. Listing reads it, so a block reads at most `K` attempts whatever
//!   the tables keep of terminal ones (design §9). [`store_attempt`] and [`store_board`]
//!   keep it, and restore requires an exact index within the V1 admission ceiling;
//! - `world.parliament_anonymous_runtime_enactments`: the committed G3 receipt of each
//!   attempt the selected result owner executed, keyed by the attempt. The owner writes it in
//!   the effect's own transaction, so the certified World state root binds the receipt
//!   together with the effect (N14). Restore requires exactly one receipt per executed
//!   attempt, equal to the outcome, stage, anchor and State digest that attempt records,
//!   and requires each block's receipts to fit the original G3 result custody.
//!
//! Until a change set activates the addition the tables stay empty and out of snapshots. A
//! restored cut is accepted only if every attempt is one the reducer produces, each retry
//! continues its terminal predecessor with the same purpose and redraw prefix, every election
//! holds exactly the credentials of its accepted binding assignments and they rebuild its
//! ledger, every credential names a registration the cut's history could have executed, every
//! sealed binding jury has exactly the board its attempt and credentials give, and no row
//! belongs to no attempt.
//!
//! Realized lifecycle anchors and ballot corpus entries cannot lie above the restored cut.
//! Future sortition slots and lifecycle deadlines remain pending work, not realized facts.

use std::collections::{BTreeMap, BTreeSet};

use iroha_data_model::{
    NetworkId,
    account::AccountId,
    governance::{
        anonymous_ballot::{
            BallotScopeV1, ParliamentBallotBoardRecordV1, ParliamentBallotParametersV1,
            ParliamentBallotPurposeV1, ParliamentCredentialRecordV1,
        },
        types::{
            AssignmentId, GovernanceAttemptId, GovernanceAttemptStatusV1, ProposalContentId,
            ProposalKind,
        },
    },
};
use iroha_primitives::numeric::Quantity;
use mv::storage::StorageReadOnly;

use super::{
    CitizenshipRecord, GovernanceProposalRecord, GovernanceProposalStatus, WorldReadOnly,
    WorldTransaction,
};
use crate::governance::parliament_anonymous::{
    AnonymousElectionCredentialsV1, AnonymousParliamentAttemptStateV1, AnonymousParliamentErrorV1,
};

/// The World members of the five tables, in registry order.
pub(crate) const MEMBERS: [&str; 5] = [
    "parliament_anonymous_attempts",
    "parliament_anonymous_registrations",
    "parliament_anonymous_boards",
    "parliament_anonymous_due",
    RUNTIME_ENACTMENTS_MEMBER,
];

/// The World member of the committed G3 receipts. A root whose selection does not install it
/// cannot select the G3 result owner.
pub(crate) const RUNTIME_ENACTMENTS_MEMBER: &str = "parliament_anonymous_runtime_enactments";

/// Store `attempt` under `id` and keep the due index: a nonterminal attempt is listed, with
/// the boards it keeps, and a terminal one is not.
pub(crate) fn store_attempt(
    world: &mut WorldTransaction<'_, '_>,
    id: GovernanceAttemptId,
    attempt: AnonymousParliamentAttemptStateV1,
) {
    if attempt.is_terminal() {
        world.parliament_anonymous_due.remove(id);
    } else if world.parliament_anonymous_due.get(&id).is_none() {
        world.parliament_anonymous_due.insert(id, Vec::new());
    }
    world.parliament_anonymous_attempts.insert(id, attempt);
}

/// Store the board `record` under `scope` and list it under its attempt while the attempt
/// is nonterminal.
pub(crate) fn store_board(
    world: &mut WorldTransaction<'_, '_>,
    scope: BallotScopeV1,
    record: ParliamentBallotBoardRecordV1,
) {
    let id = record.context.body_context.governance_attempt_id;
    if let Some(scopes) = world.parliament_anonymous_due.get(&id)
        && !scopes.contains(&scope)
    {
        let mut scopes = scopes.clone();
        scopes.push(scope);
        scopes.sort_unstable();
        world.parliament_anonymous_due.insert(id, scopes);
    }
    world.parliament_anonymous_boards.insert(scope, record);
}

/// The due index the attempts and boards of `world` give: every nonterminal attempt with the
/// scopes of its boards, in key order.
pub(crate) fn derived_due_index(
    world: &(impl WorldReadOnly + ?Sized),
) -> BTreeMap<GovernanceAttemptId, Vec<BallotScopeV1>> {
    let mut due: BTreeMap<GovernanceAttemptId, Vec<BallotScopeV1>> = world
        .parliament_anonymous_attempts()
        .iter()
        .filter(|(_, attempt)| !attempt.is_terminal())
        .map(|(id, _)| (*id, Vec::new()))
        .collect();
    // Boards iterate in scope order, so every list is sorted.
    for (scope, board) in world.parliament_anonymous_boards().iter() {
        if let Some(scopes) = due.get_mut(&board.context.body_context.governance_attempt_id) {
            scopes.push(*scope);
        }
    }
    due
}

/// Fill the due index of a World block whose attempts and boards were written directly.
#[cfg(test)]
pub(crate) fn seed_due_index(block: &mut super::WorldBlock<'_>) {
    for (id, scopes) in derived_due_index(&*block) {
        block.parliament_anonymous_due.insert(id, scopes);
    }
}

#[cfg(feature = "iroha-core-tests")]
mod test_fixtures;

/// The credentials World keeps for the accepted assignments `accepted` of one election, in
/// assignment order. An accepted assignment without a stored credential is left out, and the
/// reducer refuses the incomplete set.
pub(crate) fn election_credentials(
    registrations: &impl StorageReadOnly<AssignmentId, ParliamentCredentialRecordV1>,
    accepted: &BTreeSet<AssignmentId>,
) -> AnonymousElectionCredentialsV1 {
    accepted
        .iter()
        .filter_map(|assignment| {
            registrations
                .get(assignment)
                .map(|record| (*assignment, *record))
        })
        .collect()
}

/// Apply the Parliament citizenship bond floor to a committed registry entry.
pub(crate) fn meets_citizenship_bond(record: &CitizenshipRecord, minimum_bond: &Quantity) -> bool {
    record.amount >= *minimum_bond
}

/// Check the current transaction's anonymous bond obligations before a release or rekey.
/// Only the bounded live index is relevant, including a registration earlier in the same
/// transaction. An oversized index or a dangling live row cannot authorize release.
pub(crate) fn retains_citizenship_bond(
    world: &WorldTransaction<'_, '_>,
    member: &AccountId,
) -> bool {
    let due = &world.parliament_anonymous_due;
    due.len() > usize::from(ParliamentBallotParametersV1::MAX_NONTERMINAL_ATTEMPTS)
        || due.iter().any(|(id, _)| {
            world
                .parliament_anonymous_attempts
                .get(id)
                .is_none_or(|attempt| {
                    attempt.attempt().id != *id || attempt.retains_citizenship_bond(member)
                })
        })
}

/// The citizens whose bond is at least `minimum_bond`, in account order: the candidate snapshot
/// of an anonymous attempt's sortition registrations and of its Confirmation generation
/// (design §8.1). Enrollment and restore keep the registry within the V1 citizen cap, and the
/// reducer checks the snapshot's bounds.
pub(crate) fn eligible_citizens(
    citizens: &impl StorageReadOnly<AccountId, CitizenshipRecord>,
    minimum_bond: &Quantity,
) -> Vec<AccountId> {
    let mut eligible: Vec<AccountId> = citizens
        .iter()
        .filter(|(account, record)| {
            record.owner == **account && meets_citizenship_bond(record, minimum_bond)
        })
        .map(|(account, _)| account.clone())
        .collect();
    eligible.sort_unstable();
    eligible
}

/// The anonymous attempts that are not terminal, as the due index lists them. Each holds one
/// casting position until it ends, so their number is what the admission cap bounds
/// (design §9).
pub(crate) fn nonterminal_attempts(
    due: &impl StorageReadOnly<GovernanceAttemptId, Vec<BallotScopeV1>>,
) -> usize {
    due.len()
}

/// Why the anonymous Parliament tables of a restored cut are refused.
#[derive(Debug)]
pub(crate) enum AnonymousTablesRestoreError {
    /// The tables hold an entry the reducer does not produce.
    Invalid(String),
    /// The node could not rebuild a seal or board: a local failure, never a verdict.
    Local(AnonymousParliamentErrorV1),
    /// The original local refusal while reading or recomputing authenticated state.
    Authority(crate::execution_attempt::ExecutionDeferred),
}

/// Preserve a typed codec refusal before collapsing other local verifier failures.
fn restore_attempt_refusal(
    id: &GovernanceAttemptId,
    error: AnonymousParliamentErrorV1,
) -> AnonymousTablesRestoreError {
    if let Some(original) = error.original_codec_refusal() {
        AnonymousTablesRestoreError::Authority(original.clone().into())
    } else if error.is_local() {
        AnonymousTablesRestoreError::Local(error)
    } else {
        AnonymousTablesRestoreError::Invalid(format!(
            "anonymous Parliament attempt {id:?}: {error}"
        ))
    }
}

/// Failure to recompute a receipt under local allocation pressure is retryable.
fn restore_digest_refusal(
    id: &GovernanceAttemptId,
    error: iroha_data_model::governance::anonymous_ballot::AnonymousBallotCodecErrorV1,
) -> AnonymousTablesRestoreError {
    use iroha_data_model::governance::anonymous_ballot::AnonymousBallotCodecErrorV1;

    match error {
        AnonymousBallotCodecErrorV1::DecodeUnavailable(original) => {
            AnonymousTablesRestoreError::Authority(original.into())
        }
        other => AnonymousTablesRestoreError::Invalid(format!(
            "runtime enactment receipt {id:?}: attempt State digest: {other}"
        )),
    }
}

/// Join the stored SCCP proposal to this network and its exact, qualified Parliament
/// attempt. A candidate-testing or bootstrap attempt cannot own a production proposal.
pub(crate) fn sccp_proposal<'a>(
    world: &'a (impl WorldReadOnly + ?Sized),
    attempt: &AnonymousParliamentAttemptStateV1,
    network_id: &NetworkId,
) -> Result<&'a GovernanceProposalRecord, &'static str> {
    let ProposalKind::SccpRouteGovernance(payload) = attempt.proposal() else {
        return Err("SCCP attempt names another proposal kind");
    };
    let (risk, pipeline) =
        crate::smartcontracts::isi::parliament_anonymous::anonymous_pipeline_v1(attempt.proposal());
    if payload.proposal.network_id != *network_id
        || attempt.attempt().risk_tier != risk
        || !attempt
            .policy()
            .required_bodies
            .iter()
            .map(|entry| entry.body)
            .eq(pipeline)
    {
        return Err("SCCP attempt names another network, risk tier or body pipeline");
    }
    if !matches!(attempt.purpose(), ParliamentBallotPurposeV1::Qualified(_))
        || attempt.purpose().require_production().is_err()
    {
        return Err("SCCP attempt lacks a qualified binding ballot");
    }
    world
        .governance_proposals()
        .get(attempt.attempt().proposal_content_id.as_bytes())
        .filter(|row| &row.kind == attempt.proposal())
        .ok_or("SCCP attempt does not match the original governance proposal")
}

/// Proposal status is the projection of the most recent attempt, independent of the
/// storage order of attempt identifiers. Only restore scans the retained history.
pub(crate) fn latest_sccp_attempts(
    world: &impl WorldReadOnly,
) -> BTreeMap<ProposalContentId, (u32, GovernanceAttemptStatusV1)> {
    let mut latest = BTreeMap::new();
    for (_, attempt) in world.parliament_anonymous_attempts().iter() {
        if matches!(attempt.proposal(), ProposalKind::SccpRouteGovernance(_)) {
            let record = attempt.attempt();
            let current = latest
                .entry(record.proposal_content_id)
                .or_insert((record.sequence, record.status));
            if record.sequence > current.0 {
                *current = (record.sequence, record.status);
            }
        }
    }
    latest
}

fn validate_sccp_proposals(
    cut: &impl WorldReadOnly,
    network_id: &NetworkId,
) -> Result<(), AnonymousTablesRestoreError> {
    use AnonymousTablesRestoreError::Invalid;
    let latest = latest_sccp_attempts(cut);
    for (_, attempt) in cut.parliament_anonymous_attempts().iter() {
        if matches!(attempt.proposal(), ProposalKind::SccpRouteGovernance(_)) {
            sccp_proposal(cut, attempt, network_id).map_err(|reason| Invalid(reason.into()))?;
        }
    }
    for (id, proposal) in cut.governance_proposals().iter() {
        if matches!(proposal.kind, ProposalKind::SccpRouteGovernance(_)) {
            let expected = latest
                .get(&ProposalContentId::new(*id))
                .map_or(GovernanceProposalStatus::Proposed, |(_, status)| {
                    GovernanceProposalStatus::from_attempt_status(*status)
                });
            if proposal.status != expected {
                return Err(Invalid(
                    "SCCP proposal differs from its latest anonymous attempt".into(),
                ));
            }
        }
    }
    if cut.parliament_attempts().iter().any(|(_, baseline)| {
        cut.governance_proposals()
            .get(baseline.proposal_content_id().as_bytes())
            .is_some_and(|row| matches!(row.kind, ProposalKind::SccpRouteGovernance(_)))
    }) {
        return Err(Invalid("a timed-OVN attempt cannot govern SCCP".into()));
    }
    Ok(())
}

/// Check the anonymous Parliament tables of `cut`, a cut at committed `height` on the network
/// `network_id`.
///
/// The checks that need no proof material run first, so a node that cannot rebuild a seal or
/// board still refuses a cut whose rows belong to no attempt.
///
/// # Errors
/// [`AnonymousTablesRestoreError::Invalid`] for the first entry the reducer does not produce,
/// and [`AnonymousTablesRestoreError::Local`] when the node cannot rebuild a seal or board.
pub(crate) fn validate_cut(
    cut: &impl WorldReadOnly,
    chain_id: &iroha_model_base::chain::ChainId,
    network_id: &NetworkId,
    height: u64,
) -> Result<(), AnonymousTablesRestoreError> {
    use AnonymousTablesRestoreError::Invalid;

    let attempts = cut.parliament_anonymous_attempts();
    let registrations = cut.parliament_anonymous_registrations();
    let stored_boards = cut.parliament_anonymous_boards();
    let due = cut.parliament_anonymous_due();
    let enactments = cut.parliament_anonymous_runtime_enactments();

    // A selection that does not install the family holds none of its rows.
    let uninstalled = crate::runtime::uninstalled_world_members(cut.runtime_selection())
        .map_err(Invalid)?
        .members;
    for (member, empty) in MEMBERS.into_iter().zip([
        attempts.is_empty(),
        registrations.is_empty(),
        stored_boards.is_empty(),
        due.is_empty(),
        enactments.is_empty(),
    ]) {
        if !empty && uninstalled.contains(&member) {
            return Err(Invalid(format!(
                "world.{member} holds rows its root selection does not install"
            )));
        }
    }

    // The committed cap can change after admission. No V1 policy could have admitted
    // more than this many live attempts, even if the index matches the tables.
    if due.len() > usize::from(ParliamentBallotParametersV1::MAX_NONTERMINAL_ATTEMPTS) {
        return Err(Invalid(
            "the anonymous Parliament due index exceeds the V1 admission ceiling".to_owned(),
        ));
    }
    let mut accepted = BTreeSet::new();
    let mut proposers = BTreeSet::new();
    let mut pending_production = false;
    for (id, attempt) in attempts.iter() {
        if attempt.attempt().id != *id {
            return Err(Invalid(format!(
                "anonymous Parliament attempt {id:?} is stored under another identifier"
            )));
        }
        attempt
            .validate_restored_height_v1(height)
            .map_err(|error| Invalid(format!("anonymous Parliament attempt {id:?}: {error}")))?;
        if let ProposalKind::EconomicMandate(proposal) = attempt.proposal() {
            crate::governance::economic_authority::validate_retained(
                cut, network_id, attempt, proposal,
            )
            .map_err(|error| match error {
                crate::execution_attempt::ExecutionAttemptError::Deferred(original) => {
                    AnonymousTablesRestoreError::Authority(original)
                }
                crate::execution_attempt::ExecutionAttemptError::Rejected(error) => {
                    Invalid(format!("economic attempt {id:?}: {error}"))
                }
            })?;
            // Admission allows each proposer one open economic motion.
            if !attempt.is_terminal() && !proposers.insert(&proposal.motion.proposer) {
                return Err(Invalid(format!(
                    "economic attempt {id:?}: its proposer has another open motion"
                )));
            }
        }
        if attempt.purpose().is_production() {
            if !crate::governance::parliament_anonymous::supports_production_effect(
                attempt.proposal(),
            ) {
                return Err(Invalid(format!(
                    "production Parliament attempt {id:?} has no G3 effect owner"
                )));
            }
            pending_production |= !attempt.is_terminal();
        }
        accepted.extend(
            attempt
                .generations()
                .iter()
                .flat_map(|generation| generation.elections())
                .flat_map(|election| election.accepted().iter().copied()),
        );
    }
    // Restore the same obligation that admission and activation enforce. A terminal
    // attempt keeps its receipt but no longer needs an unrestricted handler.
    if pending_production {
        crate::runtime::catalog::parliament_runtime_enactment::require_production_support(
            cut.runtime_selection(),
        )
        .map_err(Invalid)?;
    }
    // The due index is exactly the one the attempts and boards give.
    // SPEC: §13.4 HC808 — restore refuses a due index its tables do not give.
    let derived = derived_due_index(cut);
    if (due.len() != derived.len()
        || due
            .iter()
            .zip(&derived)
            .any(|((id, scopes), (expected_id, expected))| id != expected_id || scopes != expected))
        && !cfg!(all(test, sumeragi_core_mutation = "HC808"))
    {
        return Err(Invalid(
            "the anonymous Parliament due index is not the one its attempts and boards give"
                .to_owned(),
        ));
    }
    if !uninstalled.contains(&"parliament_anonymous_attempts") {
        use crate::governance::parliament_anonymous::{
            ballot_capacity, world_pass::AnonymousPassWorldErrorV1 as PassError,
        };
        ballot_capacity::validated_parameters(cut).map_err(|error| match error {
            PassError::Execution(original) => AnonymousTablesRestoreError::Authority(original),
            other => Invalid(other.to_string()),
        })?;
    }
    validate_sccp_proposals(cut, network_id)?;
    validate_runtime_enactments(cut, height)?;
    if let Some((assignment, _)) = registrations
        .iter()
        .find(|(assignment, _)| !accepted.contains(*assignment))
    {
        return Err(Invalid(format!(
            "a credential names the assignment {assignment:?}, which no anonymous Parliament attempt accepted"
        )));
    }
    drop(accepted);
    // The original holds one instruction. Even across different elections, a Network
    // output can witness only one registration. History replay authenticates the hash.
    let mut sources = BTreeSet::new();
    for (_, record) in registrations.iter() {
        let source = record.source;
        let index = u32::try_from(source.input_index).map_err(|_| {
            Invalid("credential source exceeds the Network input index range".to_owned())
        })?;
        if !sources.insert((source.height, index)) {
            return Err(Invalid("two credentials name one signed input".to_owned()));
        }
    }
    drop(sources);
    type StoredBoard<'a> = (&'a BallotScopeV1, &'a ParliamentBallotBoardRecordV1);
    let mut boards: BTreeMap<GovernanceAttemptId, Vec<StoredBoard<'_>>> = BTreeMap::new();
    for (scope, board) in stored_boards.iter() {
        if board.opening.is_some_and(|anchor| anchor.height > height)
            || board
                .casting_clock
                .is_some_and(|clock| clock.height > height)
            || board.entries.iter().any(|entry| entry.height > height)
            || board.closure.as_ref().is_some_and(|closure| {
                closure.opening_anchor.height > height
                    || closure.casting_clock_height > height
                    || closure.closure_anchor.height > height
            })
        {
            return Err(Invalid(format!(
                "anonymous Parliament board {scope:?} records a block above restored height {height}"
            )));
        }
        if board.opening.is_some_and(|opening| opening.height < height)
            && board.casting_clock.is_none()
        {
            return Err(Invalid(format!(
                "anonymous Parliament board {scope:?} is missing its mandatory casting clock at restored height {height}"
            )));
        }
        let attempt = board.context.body_context.governance_attempt_id;
        if attempts.get(&attempt).is_none() {
            return Err(Invalid(format!(
                "a ballot board names the unknown anonymous Parliament attempt {attempt:?}"
            )));
        }
        boards.entry(attempt).or_default().push((scope, board));
    }

    let mut authority = None;
    for (id, attempt) in attempts.iter() {
        let refuse = |error| restore_attempt_refusal(id, error);
        attempt.validate(network_id).map_err(refuse)?;
        attempt
            .validate_restored_retry_v1(|previous| attempts.get(previous))
            .map_err(refuse)?;
        if let ParliamentBallotPurposeV1::NetworkBootstrap(bootstrap) = attempt.purpose() {
            if authority.is_none() {
                authority = crate::runtime::taira_parliament_bootstrap::purpose_authority(
                    cut,
                    chain_id,
                    *network_id,
                    height,
                )
                .map_err(AnonymousTablesRestoreError::Authority)?;
            }
            if authority.as_ref() != Some(bootstrap) {
                return Err(Invalid(format!(
                    "anonymous Parliament attempt {id:?} names no activated network-bootstrap certificate"
                )));
            }
        }
        attempt
            .validate_credentials(
                network_id,
                height,
                |_, accepted| election_credentials(registrations, accepted),
                boards.remove(id).unwrap_or_default(),
            )
            .map_err(refuse)?;
    }
    Ok(())
}

/// Replay each restored block's receipt checks against the original rows. World keys
/// by attempt, so order references by height and pass position in one fixed allocation.
/// The original restore pool owns that allocation until this cut's scan ends.
pub(super) fn validate_runtime_enactment_blocks(
    cut: &impl WorldReadOnly,
    budget: &iroha_allocation::AllocationBudget,
) -> Result<(), AnonymousTablesRestoreError> {
    use iroha_allocation::{AllocatorRefusal, ChargedBuffer, ChargedBufferError};
    use iroha_data_model::governance::anonymous_ballot::RuntimeEnactmentResultsV1;

    let enactments = cut.parliament_anonymous_runtime_enactments();
    if enactments.is_empty() {
        return Ok(());
    }
    let mut ordered = ChargedBuffer::new(enactments.len(), budget).map_err(|error| {
        AnonymousTablesRestoreError::Authority(match error {
            ChargedBufferError::Admission(original) => original.into(),
            physical @ ChargedBufferError::Allocator { .. } => AllocatorRefusal::try_from(physical)
                .expect("matched physical receipt ordering refusal")
                .into(),
        })
    })?;
    for (_, receipt) in enactments.iter() {
        ordered.push_reserved(receipt);
    }
    ordered
        .as_mut_slice()
        .sort_unstable_by_key(|r| (r.anchor.height, r.anchor.position));
    for block in ordered
        .as_slice()
        .chunk_by(|a, b| a.anchor.height == b.anchor.height)
    {
        RuntimeEnactmentResultsV1::validate_ordered(block).map_err(|error| {
            AnonymousTablesRestoreError::Invalid(format!(
                "runtime enactments at height {}: {error}",
                block[0].anchor.height
            ))
        })?;
    }
    Ok(())
}

/// Check the committed G3 receipts of `cut` against the attempts it keeps: every receipt
/// belongs to a stored attempt whose recorded execution it describes exactly (anchor at or
/// below the restored `height`, outcome, stage and the digest of the attempt State), and every
/// executed attempt holds its receipt. The selected result owner writes both in one
/// transaction, so a cut with one and not the other is not one this release produces.
///
/// # Errors
/// [`AnonymousTablesRestoreError::Invalid`] for the first receipt or executed attempt that
/// breaks the rule.
fn validate_runtime_enactments(
    cut: &impl WorldReadOnly,
    height: u64,
) -> Result<(), AnonymousTablesRestoreError> {
    use AnonymousTablesRestoreError::Invalid;
    let attempts = cut.parliament_anonymous_attempts();
    let enactments = cut.parliament_anonymous_runtime_enactments();
    for (id, receipt) in enactments.iter() {
        if receipt.governance_attempt_id != *id {
            return Err(Invalid(format!(
                "runtime enactment receipt {id:?} is stored under another attempt"
            )));
        }
        receipt
            .validate()
            .map_err(|error| Invalid(format!("runtime enactment receipt {id:?}: {error}")))?;
        if receipt.anchor.height > height {
            return Err(Invalid(format!(
                "runtime enactment receipt {id:?} records a block above restored height {height}"
            )));
        }
        let attempt = attempts.get(id).ok_or_else(|| {
            Invalid(format!(
                "runtime enactment receipt {id:?} names no stored anonymous Parliament attempt"
            ))
        })?;
        let executed = attempt.execution().ok_or_else(|| {
            Invalid(format!(
                "runtime enactment receipt {id:?} names an attempt that recorded no execution"
            ))
        })?;
        let digest =
            iroha_data_model::governance::anonymous_ballot::digests::attempt_state_digest_v1(
                attempt,
            )
            .map_err(|error| restore_digest_refusal(id, error))?;
        if executed.at != receipt.anchor
            || attempt.attempt().status != receipt.status
            || attempt.attempt().stage != receipt.stage
            || digest != receipt.attempt_state_digest
        {
            return Err(Invalid(format!(
                "runtime enactment receipt {id:?} is not the result its attempt records"
            )));
        }
    }
    if let Some((id, _)) = attempts
        .iter()
        .find(|(id, attempt)| attempt.execution().is_some() && enactments.get(*id).is_none())
    {
        return Err(Invalid(format!(
            "anonymous Parliament attempt {id:?} recorded an execution without its committed receipt"
        )));
    }
    Ok(())
}

#[test]
fn parliament_restore_preserves_original_attempt_and_receipt_codec_refusals() {
    use iroha_data_model::governance::anonymous_ballot::AnonymousBallotCodecErrorV1;

    let id = GovernanceAttemptId::new([0x51; 32]);
    let refusal = norito::core::with_decode_limits_scope(
        norito::core::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, 0, usize::MAX),
        || norito::core::classify_decode_attempt(|| norito::core::reserve_decode_allocation(1)),
    )
    .unwrap_err();
    let original = refusal.local_refusal().unwrap();
    for classified in [
        restore_attempt_refusal(&id, refusal.into()),
        restore_digest_refusal(
            &id,
            AnonymousBallotCodecErrorV1::DecodeUnavailable(original.clone()),
        ),
    ] {
        let AnonymousTablesRestoreError::Authority(deferred) = classified else {
            panic!("restore must defer with the original owner");
        };
        assert_eq!(deferred.decode_refusal(), Some(&original));
    }
    assert!(matches!(
        restore_attempt_refusal(&id, AnonymousParliamentErrorV1::StaleItem),
        AnonymousTablesRestoreError::Invalid(_)
    ));
    assert!(matches!(
        restore_digest_refusal(&id, AnonymousBallotCodecErrorV1::InvalidTag),
        AnonymousTablesRestoreError::Invalid(_)
    ));
}
