//! Node-side support attestation and release support (`specs/live_runtime_upgrades.md` §6,
//! "Attest" and "Stop the unsupported").
//!
//! Whether a validator supports a change set is a property of its release, so the node decides
//! it, not its operator: it resolves the successor selection the change set produces from
//! committed State, checks that this release implements every required definition and
//! checks the output capacity for that selection. Only then does it sign the attestation
//! with its own validator key. An operator
//! relays the signed attestation on chain in `AttestRuntimeSupportV1`; the key never leaves the
//! node. The same check tells an operator, before the boundary, which scheduled selection this
//! release cannot execute and which definition it lacks.

use std::collections::BTreeMap;

use iroha_crypto::{Hash, KeyPair, PublicKey};
use iroha_data_model::runtime::{
    definition::{
        DefinitionDescriptorV1, DefinitionId, DefinitionLookup, RootSelectionV1, SelectionId,
    },
    lifecycle::{
        ChangeSetId, ChangeSetRecordV1, ChangeSetStatusV1, LifecycleSignatureError,
        SelectionTransitionV1, SignedSupportAttestationV1, SupportAttestationV1,
    },
    obligation::MigrationStatusV1,
};
use iroha_torii_shared::status::BuildStatus;
use mv::storage::StorageReadOnly;

use super::{
    CatalogError, ReleaseCatalog,
    change_set::{PublishedDefinitions, SuccessorProjection, successor_with_definitions},
    release_catalog,
};
use crate::execution_attempt::ExecutionAttemptError;
use crate::state::WorldReadOnly;
mod support;
pub use support::{
    ReleaseSupportError, committed_release_support, release_support_with_definitions,
};

/// Domain separator of [`release_digest`].
pub const RELEASE_DOMAIN: &[u8] = b"iroha:runtime:release:v1\0";

/// Digest of a release that support attestations bind: `H(RELEASE_DOMAIN ‖ canonical build
/// status ‖ canonical identities of every definition the release implements, in identity
/// order)`.
///
/// The build status names the version, source revision, Cargo features, target and wire-schema
/// identity. Two builds of one source and feature set implement the same definitions and share
/// the digest; a release that changes its build or the definitions it implements gets another.
///
/// # Errors
/// The build status or the definition list cannot be encoded.
pub fn release_digest(
    build: &BuildStatus,
    catalog: &ReleaseCatalog,
) -> Result<[u8; 32], LifecycleSignatureError> {
    // TODO(live_runtime_upgrades.md §3.1): bind the binary digest and toolchain once the build
    // identity carries them.
    let encoding =
        |error: norito::core::Error| LifecycleSignatureError::Encoding(error.to_string());
    let build = norito::encode_canonical(build).map_err(encoding)?;
    let definitions: Vec<DefinitionId> = catalog.definitions.keys().copied().collect();
    let definitions = norito::encode_canonical(&definitions).map_err(encoding)?;
    Ok(Hash::new_from_chunks(&[RELEASE_DOMAIN, &build, &definitions]).into())
}

/// Why this node does not attest a change set, or cannot tell whether it supports it.
#[derive(Debug, thiserror::Error)]
pub enum NodeAttestationError {
    /// The change set is not recorded.
    #[error("change set {0} is not recorded")]
    NotRecorded(ChangeSetId),
    /// The change set is no longer scheduled; attestations count only before it activates.
    #[error("change set {0} is not scheduled")]
    NotScheduled(ChangeSetId),
    /// This node's key is not a member of the current committee.
    #[error("this node's key is not a member of the current committee")]
    NotInCommittee,
    /// The change set no longer applies to the selection it will meet.
    #[error("{0}")]
    NoLongerApplies(String),
    /// An earlier scheduled selection would have to activate first.
    #[error("migration_predecessor_mismatch migration={0}")]
    MigrationPredecessorMismatch(DefinitionId),
    /// The block-start progress rule would currently refuse this migration.
    #[error("migration_not_ready migration={migration} status={status} height={height}")]
    MigrationNotReady {
        /// First migration blocked in transition order.
        migration: DefinitionId,
        /// Exact committed status, or Absent if no record exists.
        status: &'static str,
        /// Height recorded with that status, or a dash for Absent and Running.
        height: String,
    },
    /// This release cannot execute the successor selection.
    #[error(
        "this release cannot execute successor selection {selection}: it does not implement definition {definition}"
    )]
    Unsupported {
        /// The successor selection.
        selection: SelectionId,
        /// The first definition the selection relies on that this release lacks.
        definition: DefinitionId,
    },
    /// The code is present for retained history but this release cannot qualify its activation.
    #[error("definition {definition} is not qualified for activation: {reason}")]
    Unqualified {
        /// The newly selected definition whose lifecycle has not been qualified.
        definition: DefinitionId,
        /// The missing release prerequisite.
        reason: &'static str,
    },
    /// The original selected carrier capability check failed.
    #[error(transparent)]
    Support(#[from] ReleaseSupportError),
    /// The successor cannot execute within the committed output and source policies.
    #[error("successor output support failed: {0}")]
    OutputSupport(String),
    /// The release catalog cannot be built (a build defect).
    #[error(transparent)]
    Catalog(#[from] CatalogError),
    /// The attestation cannot be encoded, or the key cannot sign.
    #[error(transparent)]
    Signature(#[from] LifecycleSignatureError),
}

fn migration_not_ready(
    migration: DefinitionId,
    current: Option<MigrationStatusV1>,
) -> NodeAttestationError {
    use MigrationStatusV1::*;
    let (status, height) = match current {
        None => ("Absent", None),
        Some(Running) => ("Running", None),
        Some(Complete(h)) => ("Complete", Some(h)),
        Some(CutOver(h)) => ("CutOver", Some(h)),
        Some(Drained(h)) => ("Drained", Some(h)),
        Some(Faulted(h)) => ("Faulted", Some(h)),
        Some(StaleWrite(h)) => ("StaleWrite", Some(h)),
        Some(Replaced(h)) => ("Replaced", Some(h)),
    };
    NodeAttestationError::MigrationNotReady {
        migration,
        status,
        height: height.map_or_else(|| "-".into(), |h| h.to_string()),
    }
}

/// Projecting an earlier scheduled migration never proves it has actually
/// run or drained. Apply this extra check only when issuing a signature.
fn check_migration_support(
    world: &impl WorldReadOnly,
    record: &ChangeSetRecordV1,
    projection: &SuccessorProjection,
) -> Result<(), NodeAttestationError> {
    let published = PublishedDefinitions(world.runtime_definitions());
    let lookup = projection.definitions(&published);
    let change = &record.change_set;
    let committed = world.runtime_selection();
    if committed != &projection.previous {
        for transition in &change.transitions {
            let id = match transition {
                SelectionTransitionV1::Activate(id)
                | SelectionTransitionV1::Deactivate(id)
                | SelectionTransitionV1::Restrict { definition: id, .. }
                | SelectionTransitionV1::Lift(id) => id,
                _ => continue,
            };
            if matches!(
                lookup.definition(id),
                Some(DefinitionDescriptorV1::Migration(_))
            ) {
                return Err(NodeAttestationError::MigrationPredecessorMismatch(*id));
            }
        }
        return Ok(());
    }
    let status = |id: &DefinitionId| world.runtime_migrations().get(id).map(|row| row.status);
    if let Some((id, _)) = super::migration::blocking_migration(change, committed, &lookup, status)
    {
        return Err(migration_not_ready(id, status(&id)));
    }
    Ok(())
}

/// Whether this release executes one selection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReleaseSupport {
    /// The release implements every definition the selection relies on.
    Supported,
    /// The first definition the selection relies on that the release lacks.
    Missing(DefinitionId),
}

/// The host profiles `selection` activates, in identity order: what a peer must implement to
/// serve the root (§6, "Handshake").
#[must_use]
pub fn active_host_profiles(
    selection: &RootSelectionV1,
    lookup: &impl DefinitionLookup,
) -> Vec<DefinitionId> {
    selection
        .active
        .iter()
        .copied()
        .filter(|id| {
            matches!(
                lookup.definition(id),
                Some(DefinitionDescriptorV1::HostProfile(_))
            )
        })
        .collect()
}

/// The host profiles the committed selection of `world` activates (§6, "Handshake").
#[must_use]
pub fn committed_host_profiles(world: &impl WorldReadOnly) -> Vec<DefinitionId> {
    active_host_profiles(
        world.runtime_selection(),
        &PublishedDefinitions(world.runtime_definitions()),
    )
}

/// The host profiles `catalog` implements, in identity order: what this release advertises in
/// the handshake.
#[must_use]
pub fn release_host_profiles(catalog: &ReleaseCatalog) -> Vec<DefinitionId> {
    catalog
        .definitions
        .iter()
        .filter(|(_, descriptor)| matches!(descriptor, DefinitionDescriptorV1::HostProfile(_)))
        .filter(|(id, _)| catalog.executes_definition(id))
        .map(|(id, _)| *id)
        .collect()
}

/// Whether `catalog` executes `selection`.
#[must_use]
pub fn release_support(catalog: &ReleaseCatalog, selection: &RootSelectionV1) -> ReleaseSupport {
    catalog
        .unsupported(selection)
        .map_or(ReleaseSupport::Supported, ReleaseSupport::Missing)
}

/// The scheduled change set `id` and the successor selection it produces, resolved from the
/// committed `world` the way admission resolves it: applied to the selection it will meet.
///
/// # Errors
/// The change set is not recorded or not scheduled, or no longer applies to the selection it
/// will meet.
pub fn successor_selection(
    world: &impl WorldReadOnly,
    id: ChangeSetId,
) -> Result<(ChangeSetRecordV1, RootSelectionV1), NodeAttestationError> {
    successor_projection(world, id).map(|(record, projection)| (record, projection.selection))
}

fn successor_projection(
    world: &impl WorldReadOnly,
    id: ChangeSetId,
) -> Result<(ChangeSetRecordV1, SuccessorProjection), NodeAttestationError> {
    let change_sets = world.runtime_change_sets();
    let record = change_sets
        .get(&id)
        .cloned()
        .ok_or(NodeAttestationError::NotRecorded(id))?;
    if record.status != ChangeSetStatusV1::Scheduled {
        return Err(NodeAttestationError::NotScheduled(id));
    }
    let scheduled: BTreeMap<ChangeSetId, ChangeSetRecordV1> = change_sets
        .iter()
        .filter(|(_, record)| record.status == ChangeSetStatusV1::Scheduled)
        .map(|(id, record)| (*id, record.clone()))
        .collect();
    let projection = successor_with_definitions(
        &record.change_set,
        id,
        world.runtime_selection(),
        &scheduled,
        &PublishedDefinitions(world.runtime_definitions()),
    )
    .map_err(|error| NodeAttestationError::NoLongerApplies(error.to_string()))?;
    if let Some(definition) = super::catalog::unqualified_native_activation(
        world.runtime_selection(),
        &projection.selection,
        &release_catalog()?.definitions,
    ) {
        return Err(NodeAttestationError::Unqualified {
            definition,
            reason: super::catalog::UNQUALIFIED_NATIVE_REASON,
        });
    }
    super::vault_deposit_query::validate_transition(
        release_catalog()?,
        &record.change_set,
        &projection.previous,
        &projection.selection,
    )
    .map_err(|reason| NodeAttestationError::NoLongerApplies(reason.to_owned()))?;
    Ok((record, projection))
}

/// The operator observation and validator signature require the same executable successor.
fn projected_release_support(
    world: &impl WorldReadOnly,
    projection: &SuccessorProjection,
) -> Result<ReleaseSupport, ExecutionAttemptError<NodeAttestationError>> {
    let catalog = release_catalog().map_err(NodeAttestationError::from)?;
    let support = release_support_with_definitions(
        catalog,
        &projection.selection,
        &projection.definitions(&PublishedDefinitions(world.runtime_definitions())),
    )
    .map_err(|original| {
        original
            .into_attempt()
            .map_rejection(NodeAttestationError::Support)
    })?;
    if support == ReleaseSupport::Supported {
        super::lifecycle_support::projected_output_support(world, &projection.selection)
            .map_err(NodeAttestationError::OutputSupport)?;
    }
    Ok(support)
}

/// Resolve and check a scheduled successor against its original projected publications.
///
/// # Errors
/// Original projection/qualification failure, insufficient output capacity, capability
/// rejection, or an unchanged local codec refusal. A local refusal is never an unresolved
/// or missing-definition verdict.
pub fn successor_release_support(
    world: &impl WorldReadOnly,
    id: ChangeSetId,
) -> Result<
    (ChangeSetRecordV1, RootSelectionV1, ReleaseSupport),
    ExecutionAttemptError<NodeAttestationError>,
> {
    let (record, projection) = successor_projection(world, id)?;
    let support = projected_release_support(world, &projection)?;
    Ok((record, projection.selection, support))
}

/// Resolve the validator keys authorized to vote at `height` in scheduled order.
///
/// At a handoff the last committed block may have different signers. Both admission
/// and activation use the ready slot in the authenticated parent schedule.
///
/// # Errors
/// Returns the original local deferral on a resource refusal. Rejects an absent,
/// pending or invalid authority before any signature can count.
pub fn support_committee(
    world: &impl WorldReadOnly,
    height: u64,
) -> Result<Vec<PublicKey>, ExecutionAttemptError<crate::sumeragi::schedule::ScheduleError>> {
    let peers = crate::sumeragi::schedule::scheduled_committee(world, height)
        .map_err(schedule_attempt_error)?;
    Ok(peers.iter().map(|peer| peer.public_key().clone()).collect())
}

fn schedule_attempt_error(
    error: crate::sumeragi::schedule::ScheduleError,
) -> ExecutionAttemptError<crate::sumeragi::schedule::ScheduleError> {
    use crate::sumeragi::schedule::ScheduleError;
    match error {
        ScheduleError::Admission(original) => ExecutionAttemptError::Deferred(original.into()),
        ScheduleError::Allocator { requested_bytes } => {
            let original = iroha_allocation::AllocatorRefusal::try_from(
                iroha_allocation::ChargedBufferError::Allocator { requested_bytes },
            )
            .expect("physical schedule allocation refusal");
            ExecutionAttemptError::Deferred(original.into())
        }
        ScheduleError::CommittedSource(_) => {
            ExecutionAttemptError::Deferred(ivm::ExecutionDeferral::LocalInvariantViolation.into())
        }
        invalid => ExecutionAttemptError::Rejected(invalid),
    }
}

/// Sign this node's support for the scheduled change set `id` (§6, "Attest").
///
/// The node attests only a change set whose successor selection this release executes, and only
/// while its key is a member of `committee`. The attestation names this validator, not the
/// committee, so it keeps counting across committee changes while the validator stays a member.
/// Sign the full frozen interval so that the statement also counts after a delayed start.
/// A transaction in the next block needs at least one later block start before expiry.
///
/// # Errors
/// The change set is not scheduled or no longer applies, this node is not in the committee,
/// a migration lacks its committed predecessor or required progress, no usable
/// carrier remains, this release cannot execute the successor, or the
/// attestation cannot be signed or would regress previously admitted support.
pub fn sign_support(
    world: &impl WorldReadOnly,
    committee: &[PublicKey],
    committed_height: u64,
    id: ChangeSetId,
    key_pair: &KeyPair,
    release: [u8; 32],
) -> Result<SignedSupportAttestationV1, ExecutionAttemptError<NodeAttestationError>> {
    let (record, projection) = successor_projection(world, id)?;
    let validator = key_pair.public_key().clone();
    if !committee.contains(&validator) {
        return Err(NodeAttestationError::NotInCommittee.into());
    }
    check_migration_support(world, &record, &projection)?;
    let change_set = &record.change_set;
    let support = projected_release_support(world, &projection)?;
    if let ReleaseSupport::Missing(definition) = support {
        return Err(NodeAttestationError::Unsupported {
            selection: change_set.successor,
            definition,
        }
        .into());
    }
    let effective_height = change_set.effective_height;
    let valid_until = record.support_window_end().ok_or_else(|| {
        NodeAttestationError::NoLongerApplies("support window end overflows".into())
    })?;
    // Block start precedes transactions. A statement first carried at tip + 1
    // can count no earlier than tip + 2, even for a single-height window.
    if committed_height
        .checked_add(2)
        .is_none_or(|start| start >= valid_until)
    {
        return Err(NodeAttestationError::NoLongerApplies(
            "the next carrier leaves no block start before the support window closes".into(),
        )
        .into());
    }
    let signed = SupportAttestationV1 {
        network: change_set.network,
        root: change_set.root,
        change_set: id,
        predecessor: change_set.predecessor,
        successor: change_set.successor,
        // TODO(live_runtime_upgrades.md §7.3): name the checkpoint the release was qualified on
        // once checkpoints exist; until then, the committed height whose State the node resolved
        // the successor against.
        tested_checkpoint: committed_height,
        valid_from: effective_height,
        valid_until,
        release,
        validator,
    }
    .sign(key_pair.private_key())
    .map_err(NodeAttestationError::from)?;
    // An earlier statement can have a later expiry. Apply the same retained
    // order as admission before returning a draft for the operator to relay.
    super::change_set::check_attestation(&record, id, &signed, committee)
        .map_err(|error| NodeAttestationError::NoLongerApplies(error.to_string()))?;
    Ok(signed)
}

#[cfg(test)]
mod tests;
