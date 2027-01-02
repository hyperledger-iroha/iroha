//! Governed change sets: admission, validator attestation and activation
//! (`specs/live_runtime_upgrades.md` §6).
//!
//! SORA Parliament approves a change set for the universal root. Approval schedules it at its
//! effective height with the notice frozen at proposal time and the support window frozen
//! at approval. Each signing validator attests that its release executes the exact successor.
//! At block start within the window, activation requires elapsed notice in committed time,
//! an applicable successor and support from every validator scheduled to vote at that height.
//! A waiting change holds up later changes. Each change lapses if its last height passes
//! without activation.

use std::{collections::BTreeMap, num::NonZeroU64};

pub(crate) mod anonymous;

use iroha_crypto::PublicKey;
use iroha_data_model::{
    isi::error::InstructionExecutionError as Error,
    parameter::{
        runtime_provenance_policy::RuntimeProvenancePolicyV1,
        runtime_upgrade_policy::RuntimeUpgradePolicyV1,
    },
    runtime::{
        definition::{
            DefinitionDescriptorV1, DefinitionId, DefinitionLookup, RootSelectionV1,
            StorageDescriptorV1, StorageShapeV1,
        },
        lifecycle::{
            AppliedChangeSet, ChangeSetEndorsementV1, ChangeSetId, ChangeSetRecordV1,
            ChangeSetStatusV1, ChangeSetV1, RootScopeV1, RuntimeNoticeV1, RuntimeUpgradeActionV1,
            SelectionTransitionV1, SignedSupportAttestationV1, check_change_set_provenance,
            committee_supports, missing_supporters,
        },
    },
};
use mv::storage::StorageReadOnly;

/// The definitions a World has published, as a [`DefinitionLookup`].
pub struct PublishedDefinitions<'a, S>(pub(crate) &'a S);

impl<S> DefinitionLookup for PublishedDefinitions<'_, S>
where
    S: StorageReadOnly<DefinitionId, DefinitionDescriptorV1>,
{
    fn definition(&self, id: &DefinitionId) -> Option<&DefinitionDescriptorV1> {
        self.0.get(id)
    }
}

/// Whether `change_set` restricts or removes anything, which takes the longer disable notice.
#[must_use]
pub fn needs_disable_notice(change_set: &ChangeSetV1) -> bool {
    change_set.transitions.iter().any(|transition| {
        matches!(
            transition,
            SelectionTransitionV1::Restrict { .. }
                | SelectionTransitionV1::Deactivate(_)
                | SelectionTransitionV1::Unbind(_)
                | SelectionTransitionV1::RetireStorage(_)
        )
    })
}

/// The notice `change_set` must give under `policy`.
#[must_use]
pub fn notice_for(policy: &RuntimeUpgradePolicyV1, change_set: &ChangeSetV1) -> RuntimeNoticeV1 {
    if needs_disable_notice(change_set) {
        policy.disable
    } else {
        policy.activation
    }
}

/// The selection a change set effective at `height` will meet: `current` advanced by every
/// scheduled change set due before `height`, in effective-height then identity order.
///
/// # Errors
/// A scheduled change set no longer applies to the selection it would meet.
#[cfg(test)]
pub fn projected_selection<S>(
    current: &RootSelectionV1,
    scheduled: &BTreeMap<ChangeSetId, ChangeSetRecordV1>,
    height: u64,
    published: &PublishedDefinitions<'_, S>,
) -> Result<
    (
        RootSelectionV1,
        BTreeMap<DefinitionId, DefinitionDescriptorV1>,
    ),
    Error,
>
where
    S: StorageReadOnly<DefinitionId, DefinitionDescriptorV1>,
{
    let due = due_records(scheduled, height);
    project_ordered_records(current, &due, published, EngineRule::Committed)
}

/// The change sets scheduled before `height`, in activation order.
fn due_records(
    scheduled: &BTreeMap<ChangeSetId, ChangeSetRecordV1>,
    height: u64,
) -> Vec<(&ChangeSetId, &ChangeSetRecordV1)> {
    let mut due: Vec<_> = scheduled
        .iter()
        .filter(|(_, record)| {
            record.status == ChangeSetStatusV1::Scheduled
                && record.change_set.effective_height < height
        })
        .collect();
    due.sort_by_key(|(id, record)| (record.change_set.effective_height, **id));
    due
}

/// Which selection must already run the lifecycle engine when a change set is admitted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EngineRule {
    /// The selection the root executes now. Every proposal, attestation and activation.
    Committed,
    /// The selection the change set will meet. Only the authenticated genesis plan, whose
    /// earlier step installs the engine. The predecessor it names already contains that step,
    /// so it lapses with it, and activation judges the committed selection as ever.
    Met,
}

impl EngineRule {
    /// The rule for admission in the block `state_transaction` executes.
    fn of(state_transaction: &crate::state::StateTransaction<'_, '_>) -> Self {
        if state_transaction._curr_block.is_genesis() {
            Self::Met
        } else {
            Self::Committed
        }
    }

    fn judged<'a>(
        self,
        committed: &'a RootSelectionV1,
        meets: &'a RootSelectionV1,
    ) -> &'a RootSelectionV1 {
        match self {
            Self::Committed => committed,
            Self::Met => meets,
        }
    }
}

// The baseline owner retains its existing collection and sorting above. New callers may fund
// their own borrowed ordered index without cloning every historical record and its payload.
fn project_ordered_records<S>(
    current: &RootSelectionV1,
    due: &[(&ChangeSetId, &ChangeSetRecordV1)],
    published: &PublishedDefinitions<'_, S>,
    engine: EngineRule,
) -> Result<
    (
        RootSelectionV1,
        BTreeMap<DefinitionId, DefinitionDescriptorV1>,
    ),
    Error,
>
where
    S: StorageReadOnly<DefinitionId, DefinitionDescriptorV1>,
{
    let mut selection = current.clone();
    let mut added = BTreeMap::new();
    for (id, record) in due {
        let lookup = Staged {
            published,
            added: &added,
        };
        let applied = record
            .change_set
            .apply(&selection, &lookup)
            .map_err(|error| {
                Error::InvariantViolation(
                    format!("scheduled change set {id} no longer applies: {error}").into(),
                )
            })?;
        let judged = engine.judged(current, &selection);
        check_transition_support(&record.change_set, judged, &selection, &applied, &lookup)?;
        added.extend(applied.published);
        selection = applied.selection;
    }
    Ok((selection, added))
}

/// Published definitions plus those scheduled change sets will publish first.
struct Staged<'a, 'p, S> {
    published: &'a PublishedDefinitions<'p, S>,
    added: &'a BTreeMap<DefinitionId, DefinitionDescriptorV1>,
}

impl<S> DefinitionLookup for Staged<'_, '_, S>
where
    S: StorageReadOnly<DefinitionId, DefinitionDescriptorV1>,
{
    fn definition(&self, id: &DefinitionId) -> Option<&DefinitionDescriptorV1> {
        self.added.get(id).or_else(|| self.published.definition(id))
    }
}

/// The exclusive end must exist even for an exact-height certified plan.
pub(super) fn checked_support_window(
    change: &ChangeSetV1,
    width: NonZeroU64,
) -> Result<NonZeroU64, Error> {
    change
        .effective_height
        .checked_add(width.get())
        .ok_or_else(|| {
            Error::InvariantViolation("the runtime support window exceeds the height range".into())
        })?;
    Ok(width)
}

// The successor passed closure validation. Read the incoming ledger owner from its signed
// publications and the projected timeline, independently of the executing release's catalog.
fn spartan_cutover(
    previous: &RootSelectionV1,
    applied: &AppliedChangeSet,
    published: &impl DefinitionLookup,
) -> bool {
    use iroha_data_model::{
        isi::kagemusha_wallet::KagemushaWalletLedgerV1, runtime::definition::ImplementationCodeV1,
    };

    let owner = |selection: &RootSelectionV1| {
        selection
            .bindings
            .iter()
            .find(|binding| binding.wire_id == KagemushaWalletLedgerV1::WIRE_ID)
            .map(|binding| binding.implementation)
    };
    let Some(next) = owner(&applied.selection) else {
        return false;
    };
    if owner(previous) == Some(next) {
        return false;
    }
    let Some(DefinitionDescriptorV1::Implementation(implementation)) = applied
        .published
        .get(&next)
        .or_else(|| published.definition(&next))
    else {
        return false;
    };
    matches!(
        &implementation.code,
        ImplementationCodeV1::Native { module, .. }
            if module == super::catalog::additions::KAGEMUSHA_SPARTAN.module
    )
}

/// Structural admission for fixtures that schedule a single eligible height.
#[cfg(test)]
pub fn admit<S>(
    change_set: &ChangeSetV1,
    network: &iroha_data_model::NetworkId,
    height: u64,
    notice: RuntimeNoticeV1,
    current: &RootSelectionV1,
    scheduled: &BTreeMap<ChangeSetId, ChangeSetRecordV1>,
    published: &PublishedDefinitions<'_, S>,
) -> Result<ChangeSetId, Error>
where
    S: StorageReadOnly<DefinitionId, DefinitionDescriptorV1>,
{
    let (id, _) = admit_projection(
        change_set,
        network,
        height,
        notice,
        current,
        scheduled,
        published,
        EngineRule::Committed,
    )?;
    checked_support_window(change_set, NonZeroU64::MIN)?;
    Ok(id)
}

/// Check a proposed or approved change set (§6): it targets this network's universal root,
/// gives at least `notice.blocks` of notice from `height`, and applies to the selection it will
/// meet, producing its declared closed successor. Return the projected Spartan
/// cutover flag so callers can check the exact window before accepting the proposal.
///
/// A release does not need to execute the successor to admit it: nodes store and authenticate
/// definitions they cannot execute, and only activation needs every validator's support.
///
/// # Errors
/// The first rule the change set violates.
#[expect(
    clippy::too_many_arguments,
    reason = "each argument is one independent input of the admission"
)]
fn admit_projection<S>(
    change_set: &ChangeSetV1,
    network: &iroha_data_model::NetworkId,
    height: u64,
    notice: RuntimeNoticeV1,
    current: &RootSelectionV1,
    scheduled: &BTreeMap<ChangeSetId, ChangeSetRecordV1>,
    published: &PublishedDefinitions<'_, S>,
    engine: EngineRule,
) -> Result<(ChangeSetId, bool), Error>
where
    S: StorageReadOnly<DefinitionId, DefinitionDescriptorV1>,
{
    if change_set.network != *network {
        return Err(Error::InvariantViolation(
            "the change set belongs to another network".into(),
        ));
    }
    if change_set.root != RootScopeV1::Universal {
        // Preserve the installed Parliament admission contract. The separately selected
        // child-admin handler authenticates its own root and invokes successor resolution.
        return Err(Error::InvariantViolation(
            "this release implements change sets of the universal root only".into(),
        ));
    }
    if change_set.effective_height < height.saturating_add(notice.blocks) {
        return Err(Error::InvariantViolation(
            format!(
                "the change set takes effect before its notice of {} blocks",
                notice.blocks
            )
            .into(),
        ));
    }
    let id = change_set
        .id()
        .map_err(|error| Error::Conversion(error.to_string()))?;
    let projection = successor_under(change_set, id, current, scheduled, published, engine)?;
    Ok((id, projection.spartan_cutover))
}

/// The successor selection `change_set` produces: applied to the selection it will meet,
/// `current` advanced by every scheduled change set due before its effective height.
///
/// # Errors
/// A scheduled change set or `change_set` itself no longer applies.
#[cfg(test)]
pub fn successor<S>(
    change_set: &ChangeSetV1,
    id: ChangeSetId,
    current: &RootSelectionV1,
    scheduled: &BTreeMap<ChangeSetId, ChangeSetRecordV1>,
    published: &PublishedDefinitions<'_, S>,
) -> Result<RootSelectionV1, Error>
where
    S: StorageReadOnly<DefinitionId, DefinitionDescriptorV1>,
{
    successor_with_definitions(change_set, id, current, scheduled, published)
        .map(|projection| projection.selection)
}

/// The original scheduled and target publications retained for selection-aware support.
#[derive(Debug)]
pub(super) struct SuccessorProjection {
    /// The exact predecessor after applying all earlier scheduled records.
    pub(super) previous: RootSelectionV1,
    pub(super) spartan_cutover: bool,
    pub(super) selection: RootSelectionV1,
    staged: BTreeMap<DefinitionId, DefinitionDescriptorV1>,
    added: BTreeMap<DefinitionId, DefinitionDescriptorV1>,
}
impl SuccessorProjection {
    pub(super) fn definitions<'a>(
        &'a self,
        published: &'a impl DefinitionLookup,
    ) -> impl DefinitionLookup + 'a {
        struct Original<'a, L> {
            published: &'a L,
            staged: &'a BTreeMap<DefinitionId, DefinitionDescriptorV1>,
            added: &'a BTreeMap<DefinitionId, DefinitionDescriptorV1>,
        }
        impl<L: DefinitionLookup> DefinitionLookup for Original<'_, L> {
            fn definition(&self, id: &DefinitionId) -> Option<&DefinitionDescriptorV1> {
                self.added
                    .get(id)
                    .or_else(|| self.staged.get(id))
                    .or_else(|| self.published.definition(id))
            }
        }
        Original {
            published,
            staged: &self.staged,
            added: &self.added,
        }
    }
}

pub(super) fn successor_with_definitions<S>(
    change_set: &ChangeSetV1,
    id: ChangeSetId,
    current: &RootSelectionV1,
    scheduled: &BTreeMap<ChangeSetId, ChangeSetRecordV1>,
    published: &PublishedDefinitions<'_, S>,
) -> Result<SuccessorProjection, Error>
where
    S: StorageReadOnly<DefinitionId, DefinitionDescriptorV1>,
{
    successor_under(
        change_set,
        id,
        current,
        scheduled,
        published,
        EngineRule::Committed,
    )
}

fn successor_under<S>(
    change_set: &ChangeSetV1,
    id: ChangeSetId,
    current: &RootSelectionV1,
    scheduled: &BTreeMap<ChangeSetId, ChangeSetRecordV1>,
    published: &PublishedDefinitions<'_, S>,
    engine: EngineRule,
) -> Result<SuccessorProjection, Error>
where
    S: StorageReadOnly<DefinitionId, DefinitionDescriptorV1>,
{
    let due = due_records(scheduled, change_set.effective_height);
    let (meets, staged) = project_ordered_records(current, &due, published, engine)?;
    successor_at_projection(change_set, id, current, meets, staged, published, engine)
}

/// New owners may supply a funded borrowed index instead of cloning the scheduled table.
/// The index must contain only due scheduled records, strictly ordered by height then identity.
/// Completeness remains the original committed-table reader's responsibility.
pub(super) fn successor_from_ordered_records<S>(
    change_set: &ChangeSetV1,
    id: ChangeSetId,
    current: &RootSelectionV1,
    due: &[(&ChangeSetId, &ChangeSetRecordV1)],
    published: &PublishedDefinitions<'_, S>,
) -> Result<SuccessorProjection, Error>
where
    S: StorageReadOnly<DefinitionId, DefinitionDescriptorV1>,
{
    if due.iter().any(|(_, record)| {
        record.status != ChangeSetStatusV1::Scheduled
            || record.change_set.effective_height >= change_set.effective_height
    }) || due.windows(2).any(|pair| {
        (pair[0].1.change_set.effective_height, *pair[0].0)
            >= (pair[1].1.change_set.effective_height, *pair[1].0)
    }) {
        return Err(Error::InvariantViolation(
            "scheduled record index is not canonical".into(),
        ));
    }
    let engine = EngineRule::Committed;
    let (meets, staged) = project_ordered_records(current, due, published, engine)?;
    successor_at_projection(change_set, id, current, meets, staged, published, engine)
}

fn successor_at_projection<S>(
    change_set: &ChangeSetV1,
    id: ChangeSetId,
    current: &RootSelectionV1,
    meets: RootSelectionV1,
    staged: BTreeMap<DefinitionId, DefinitionDescriptorV1>,
    published: &PublishedDefinitions<'_, S>,
    engine: EngineRule,
) -> Result<SuccessorProjection, Error>
where
    S: StorageReadOnly<DefinitionId, DefinitionDescriptorV1>,
{
    let lookup = Staged {
        published,
        added: &staged,
    };
    let applied = change_set
        .apply(&meets, &lookup)
        .map_err(|error| Error::InvariantViolation(format!("change set {id}: {error}").into()))?;
    let judged = engine.judged(current, &meets);
    check_transition_support(change_set, judged, &meets, &applied, &lookup)?;
    let projection = SuccessorProjection {
        spartan_cutover: spartan_cutover(&meets, &applied, &lookup),
        previous: meets,
        selection: applied.selection,
        staged,
        added: applied.published,
    };
    // Keep the same immutable publications in a borrowed layered lookup. No second complete
    // descriptor map is constructed just to check the admitted successor.
    if super::ironwood::enabled_with_definitions(
        &projection.previous,
        &Staged {
            published,
            added: &projection.staged,
        },
    ) {
        super::ironwood::validate_admitted_successor(
            &projection.selection,
            &projection.definitions(published),
        )
        .map_err(|error| Error::InvariantViolation(format!("change set {id}: {error}").into()))?;
    }
    Ok(projection)
}

/// Reject transitions whose effects the lifecycle engine of this root cannot perform (§14.8).
///
/// The engine installs storage: a table starts empty and a cell starts at the initial bytes its
/// published definition declares ([`install_cells`]). It runs migrations and retires drained
/// storage once the root has activated the kernel's lifecycle State
/// ([`super::migration::lifecycle_installed`], judged on `committed`, the selection the root
/// executes now), under the structural rules of [`super::migration::unsupported_transition`].
/// It keeps no completion closure in the selection: the kernel's registry holds the closure of
/// every registered obligation ([`super::obligations::registry`]), so retaining or releasing one
/// by a transition stays refused.
///
/// The rule depends only on the change set, the selections and the published definitions, never
/// on this release, so proposal, attestation and activation reject the same transitions on
/// every node; whether a node's release implements the successor is decided separately, when it
/// attests and at activation, where an unsupported node stops instead of executing.
fn check_transition_support(
    change_set: &ChangeSetV1,
    committed: &RootSelectionV1,
    previous: &RootSelectionV1,
    applied: &AppliedChangeSet,
    published: &impl DefinitionLookup,
) -> Result<(), Error> {
    /// Published definitions with those the change set itself publishes.
    struct WithPublished<'a, L> {
        published: &'a L,
        added: &'a BTreeMap<DefinitionId, DefinitionDescriptorV1>,
    }
    impl<L: DefinitionLookup> DefinitionLookup for WithPublished<'_, L> {
        fn definition(&self, id: &DefinitionId) -> Option<&DefinitionDescriptorV1> {
            self.added.get(id).or_else(|| self.published.definition(id))
        }
    }
    if !super::catalog::single_rebind::preserves_poll_foundation(previous, &applied.selection)
        .map_err(|reason| Error::InvariantViolation(reason.to_string().into()))?
    {
        return Err(Error::InvariantViolation(
            "the signed threshold poll foundation must be preserved".into(),
        ));
    }
    super::catalog::ivm_c10::validate_transition(previous, &applied.selection)
        .map_err(|reason| Error::InvariantViolation(reason.into()))?;
    super::keyed_state::validate_transition_with_definitions(
        previous,
        &applied.selection,
        &WithPublished {
            published,
            added: &applied.published,
        },
    )
    .map_err(|reason| Error::InvariantViolation(reason.into()))?;
    check_transition_support_after_keyed(change_set, committed, previous, applied, published)
}

// The same post-keyed rules serve the new typed admission owner. No encoding occurs here.
fn check_transition_support_after_keyed(
    change_set: &ChangeSetV1,
    committed: &RootSelectionV1,
    previous: &RootSelectionV1,
    applied: &AppliedChangeSet,
    published: &impl DefinitionLookup,
) -> Result<(), Error> {
    /// Published definitions with those the change set itself publishes.
    struct WithPublished<'a, L> {
        published: &'a L,
        added: &'a BTreeMap<DefinitionId, DefinitionDescriptorV1>,
    }
    impl<L: DefinitionLookup> DefinitionLookup for WithPublished<'_, L> {
        fn definition(&self, id: &DefinitionId) -> Option<&DefinitionDescriptorV1> {
            self.added.get(id).or_else(|| self.published.definition(id))
        }
    }
    if change_set.transitions.iter().any(|transition| {
        matches!(
            transition,
            SelectionTransitionV1::RetainCompletion(_)
                | SelectionTransitionV1::ReleaseCompletion(_)
        )
    }) {
        return Err(Error::InvariantViolation(
            "runtime transition requires unimplemented selection-level completion closures; the \
             kernel registry holds every completion closure"
                .into(),
        ));
    }
    // The fixed Ironwood migration preserves every original row and undo byte: an identity
    // cutover replaces storage definitions over the same physical fields and moves no row, so
    // it needs no cursor. A superficially identical codec does not prove another invariant or
    // migration contract; every other retirement is the retirement of a drained migration.
    let identity_cutover = super::ironwood::supports_identity_cutover(
        previous,
        &applied.selection,
        published,
        &applied.published,
    );
    match super::migration::unsupported_transition(
        change_set,
        identity_cutover,
        committed,
        previous,
        &applied.selection,
        &WithPublished {
            published,
            added: &applied.published,
        },
    ) {
        Some(reason) => Err(Error::InvariantViolation(reason.into())),
        None => Ok(()),
    }
}

/// Write the initial value of every cell `change_set` installs (§4, "Add storage"): the bytes
/// its published storage definition declares, decoded by the release that adds the cell.
///
/// A table starts empty and needs no write. A node whose release does not implement an installed
/// cell has no installer for it and stops at the end of block start, because the successor
/// relies on a definition its release lacks.
///
/// # Errors
/// The release's installer refuses the published bytes: a defect of the release, since the
/// catalog published exactly those bytes.
pub(super) fn install_cells(
    wtx: &mut crate::state::WorldTransaction<'_, '_>,
    change_set: &ChangeSetV1,
    catalog: &crate::runtime::ReleaseCatalog,
    height: u64,
) -> Result<(), crate::state::StateStorageAdmissionError> {
    for transition in &change_set.transitions {
        let SelectionTransitionV1::InstallStorage(storage) = transition else {
            continue;
        };
        let Some(DefinitionDescriptorV1::Storage(StorageDescriptorV1 {
            shape: StorageShapeV1::Cell,
            initial: Some(initial),
            ..
        })) = wtx.runtime_definitions.get(storage).cloned()
        else {
            continue;
        };
        let Some(install) = catalog.cell_installer(storage) else {
            continue;
        };
        install(wtx, &initial).map_err(|reason| {
            crate::state::StateStorageAdmissionError::UnsupportedRuntime {
                height,
                reason: format!("installing cell {storage} failed: {reason}"),
            }
        })?;
    }
    Ok(())
}

/// Check one validator's attestation of a scheduled change set (§6, "Attest").
///
/// Admission requires the validator key in the supplied committee. An admitted statement
/// can still count at activation after a roster change, including when the key leaves and
/// rejoins before activation.
///
/// # Errors
/// The record is not scheduled, the attestation names another change set, selection, network
/// or root, its validator is not a current committee member, it does not cover the frozen
/// support window, it would regress the validator's signed expiry and checkpoint pair, or its
/// signature does not verify.
pub fn check_attestation(
    record: &ChangeSetRecordV1,
    id: ChangeSetId,
    signed: &SignedSupportAttestationV1,
    committee: &[PublicKey],
) -> Result<(), Error> {
    let invalid = |reason: &str| Error::InvariantViolation(format!("attestation: {reason}").into());
    if record.status != ChangeSetStatusV1::Scheduled {
        return Err(invalid("the change set is not scheduled"));
    }
    let attestation = &signed.attestation;
    let change_set = &record.change_set;
    if attestation.change_set != id
        || attestation.predecessor != change_set.predecessor
        || attestation.successor != change_set.successor
        || attestation.network != change_set.network
        || attestation.root != change_set.root
    {
        return Err(invalid("it names another change set or selection"));
    }
    if !committee.contains(&attestation.validator) {
        return Err(invalid("its validator is not in the current committee"));
    }
    let end = record
        .support_window_end()
        .ok_or_else(|| invalid("support window end overflows"))?;
    if !attestation.covers(id, change_set.effective_height, end) {
        return Err(invalid("it does not cover the support window"));
    }
    let incoming = (attestation.valid_until, attestation.tested_checkpoint);
    if record.attestations.iter().any(|existing| {
        let prior = &existing.attestation;
        let retained = (prior.valid_until, prior.tested_checkpoint);
        prior.validator == attestation.validator && incoming < retained
    }) {
        return Err(invalid("older support for this validator"));
    }
    signed
        .verify()
        .map_err(|_| invalid("the signature does not verify"))
}

/// Insert an attestation admitted by [`check_attestation`]. Keep one statement per key
/// in validator order, including when the admitted statement ties the previous one.
pub fn record_attestation(record: &mut ChangeSetRecordV1, signed: SignedSupportAttestationV1) {
    let validator = signed.attestation.validator.clone();
    match record
        .attestations
        .binary_search_by(|existing| existing.attestation.validator.cmp(&validator))
    {
        Ok(index) => record.attestations[index] = signed,
        Err(index) => record.attestations.insert(index, signed),
    }
}

/// Check the frozen support window and notice at committed time `now_ms` and support
/// from every member of the committee at this height. Applicability and outstanding
/// obligations are separate activation checks.
#[must_use]
pub fn ready(
    record: &ChangeSetRecordV1,
    id: ChangeSetId,
    height: u64,
    now_ms: u64,
    committee: &[PublicKey],
) -> bool {
    record.status == ChangeSetStatusV1::Scheduled
        && record.in_support_window(height)
        && record.notice_elapsed(now_ms)
        && committee_supports(committee, &record.attestations, id, height)
}

/// Evaluate due changes in (effective height, identity) order at block start.
///
/// An applicable change missing support or notice waits through its penultimate
/// height. Once a row waits, later rows cannot pass it during this block, even
/// when a publication preserves the selection identity. A blocked row at its
/// deadline still lapses. No waiting row publishes a write or an event.
///
/// Structural rejection of a ready change is terminal. An unfinished local
/// check returns the original refusal without committing any outcomes.
///
/// # Errors
/// This release cannot execute the resulting selection. The node stops before executing the
/// block instead of judging it (§6, "Stop the unsupported").
pub fn activate_due(
    wtx: &mut crate::state::WorldTransaction<'_, '_>,
    height: u64,
    now_ms: u64,
    committee: &[PublicKey],
) -> Result<(), crate::state::StateStorageAdmissionError> {
    use iroha_data_model::events::data::runtime_upgrade::{
        RuntimeUpgradeActivated, RuntimeUpgradeEvent, RuntimeUpgradeLapsed,
    };
    let mut due: Vec<(u64, ChangeSetId)> = wtx
        .runtime_change_sets
        .iter()
        .filter(|(_, record)| {
            record.status == ChangeSetStatusV1::Scheduled
                && record.change_set.effective_height <= height
        })
        .map(|(id, record)| (record.change_set.effective_height, *id))
        .collect();
    due.sort_unstable();
    let catalog = crate::runtime::release_catalog().map_err(|error| {
        crate::state::StateStorageAdmissionError::UnsupportedRuntime {
            height,
            reason: error.to_string(),
        }
    })?;
    let holding = super::containment::holding(wtx);
    // Inventory is needed only when an applicable change reaches the stranding
    // check. It includes obligations acquired after the scheduled height.
    let mut live = None;
    let mut waiting = false;
    for (_, id) in due {
        let Some(mut record) = wtx.runtime_change_sets.get(&id).cloned() else {
            continue;
        };
        let current = wtx.runtime_selection.get().clone();
        let can_activate = !waiting && ready(&record, id, height, now_ms, committee);
        if !can_activate
            && record.has_later_height(height)
            && (waiting
                || iroha_data_model::runtime::lifecycle::checked_selection_id_v1(&current)
                    .map_err(|original| {
                        super::attestation::ReleaseSupportError::Codec(original)
                            .into_block_start(height)
                    })?
                    == record.change_set.predecessor)
        {
            waiting = true;
            continue;
        }
        let mut support_refusal = None;
        let mut replication_index = std::collections::BTreeMap::new();
        let applied = if can_activate {
            record
                .change_set
                .apply(&current, &PublishedDefinitions(&wtx.runtime_definitions))
                .ok()
                .filter(|applied| {
                    // A permanent census cannot make a supported activation exceed its
                    // unchanged capacity. Lapse before publishing any descriptor or cell.
                    if let Err(reason) = super::retirement::check_publication_capacity(
                        &*wtx,
                        &applied.selection,
                        &applied.published,
                        &record.change_set.transitions,
                    ) {
                        iroha_logger::warn!(change_set = %id, %reason, "change set lapses");
                        return false;
                    }
                    if let Err(reason) = check_transition_support(
                        &record.change_set,
                        &current,
                        &current,
                        applied,
                        &PublishedDefinitions(&wtx.runtime_definitions),
                    ) {
                        iroha_logger::warn!(change_set = %id, %reason, "change set lapses");
                        return false;
                    }
                    // A cutover waits for its staged copy and a retirement for its drain (§5.4).
                    if let Some(reason) = super::migration::blocked(
                        wtx,
                        &record.change_set,
                        &current,
                        &Staged {
                            published: &PublishedDefinitions(&wtx.runtime_definitions),
                            added: &applied.published,
                        },
                    ) {
                        iroha_logger::warn!(change_set = %id, %reason, "change set lapses");
                        return false;
                    }
                    // An SCCP corridor may still have outstanding proofs and refunds. A
                    // successor must keep its active verifier under the new services.
                    if !super::catalog::sccp::retains_profiles(&*wtx, &applied.selection) {
                        iroha_logger::warn!(change_set = %id, "change set would strand an active SCCP verifier");
                        return false;
                    }
                    // A successor that strands a live obligation never activates (§7.2).
                    let stranded = super::obligations::stranded(
                        &current,
                        &applied.selection,
                        &PublishedDefinitions(&wtx.runtime_definitions),
                        live.get_or_insert_with(|| {
                            super::obligations::LiveObligations::for_activation(wtx).with_registered(wtx, now_ms)
                        }),
                    );
                    if let Some(reason) = &stranded {
                        iroha_logger::warn!(change_set = %id, %reason, "change set lapses");
                    } else {
                        // A local AMX refusal aborts block start before the change can lapse,
                        // including when this node could not encode an original opening.
                        match super::native_amx_capture::activation_lapse(wtx, &current, &applied.selection) {
                            Ok(None) => {}
                            Ok(Some(amx_gap)) => {
                                iroha_logger::warn!(change_set = %id, %amx_gap, "change set lapses");
                                return false;
                            }
                            Err(amx_refusal) => {
                                support_refusal = Some(amx_refusal);
                                return false;
                            }
                        }
                    }
                    stranded.is_none()
                })
                .filter(|applied| {
                    // A later row could remove the missing definition before the final
                    // release check. Stop here, before staging a selection whose native
                    // checks this release cannot perform. Never invent a local lapse.
                    match super::attestation::release_support_with_definitions(
                        catalog, &applied.selection,
                        &Staged { published: &PublishedDefinitions(&wtx.runtime_definitions), added: &applied.published },
                    ) {
                        Ok(super::attestation::ReleaseSupport::Missing(definition)) => {
                            let named = record.change_set.successor;
                            support_refusal = Some(crate::state::StateStorageAdmissionError::UnsupportedRuntime {
                                height,
                                reason: format!(
                                    "selection {named} relies on definition {definition}, which this release does not implement"
                                ),
                            });
                            return false;
                        }
                        Ok(super::attestation::ReleaseSupport::Supported) => {},
                        Err(original) => {
                            support_refusal = Some(original.into_block_start(height));
                            return false;
                        }
                    }
                    match crate::governance::parliament_anonymous::ballot_capacity::installation_lapse(&*wtx, &current, &applied.selection, height) {
                        Ok(None) => {},
                        Ok(Some(reason)) => {
                            iroha_logger::warn!(change_set = %id, %reason, "change set lapses");
                            return false;
                        },
                        Err(original) => {
                            support_refusal = Some(original);
                            return false;
                        }
                    }
                    // SCCP resolves the accounting owner and Parliament tables through
                    // this release's catalog. Only a supporting release can judge them.
                    if !crate::smartcontracts::isi::sccp::risk::preserves_obligations(&*wtx, &applied.selection) {
                        iroha_logger::warn!(change_set = %id, "change set would strand SCCP accounting");
                        return false;
                    }
                    if let Err(reason) = super::soracloud_service_permission::check_transition(
                        &*wtx, &current, &applied.selection,
                    ) {
                        iroha_logger::warn!(change_set = %id, %reason, "change set lapses");
                        return false;
                    }
                    if let Err(reason) = super::vault_deposit_query::validate_transition(
                        catalog, &record.change_set, &current, &applied.selection,
                    ) {
                        iroha_logger::warn!(change_set = %id, %reason, "change set lapses");
                        return false;
                    }
                    let scoped_before = super::state_scope_permission::selected(&current);
                    let scoped_after = super::state_scope_permission::selected(&applied.selection);
                    if scoped_after && !super::keyed_state::selected(&applied.selection) {
                        iroha_logger::warn!(change_set = %id, "scoped reads require keyed State");
                        return false;
                    }
                    let loses_revoke = scoped_before && scoped_after
                        && super::state_scope_permission::revocation_executable(&current)
                        && !super::state_scope_permission::revocation_executable(&applied.selection);
                    if (scoped_before != scoped_after || loses_revoke)
                        && let Err(reason) = super::state_scope_permission::validate_activation_inventory(&*wtx)
                    {
                        iroha_logger::warn!(change_set = %id, %reason, "change set lapses");
                        return false;
                    }
                    if !super::state_row_permission::selected(&current)
                        && super::state_row_permission::selected(&applied.selection)
                        && let Err(reason) = super::state_row_permission::validate_activation_inventory(&*wtx)
                    {
                        iroha_logger::warn!(change_set = %id, %reason, "change set lapses");
                        return false;
                    }
                    if !super::content_publish_permission::selected(&current)
                        && super::content_publish_permission::selected(&applied.selection)
                        && let Err(reason) = super::content_publish_permission::validate_activation_inventory(&*wtx)
                    {
                        iroha_logger::warn!(change_set = %id, %reason, "change set lapses");
                        return false;
                    }
                    if matches!(
                        (
                            super::sorafs_authority_enabled(&current),
                            super::sorafs_authority_enabled(&applied.selection),
                        ),
                        (Ok(false), Ok(true))
                    ) {
                        if let Err(reason) = crate::smartcontracts::isi::sorafs_authority::validate_activation_inventory(&*wtx) {
                            iroha_logger::warn!(change_set = %id, %reason, "change set lapses");
                            return false;
                        }
                    }
                    if let Err(reason) = crate::kagemusha_wallet_v1::redemption::check_transition(&*wtx, &applied.selection, record.change_set.effective_height) {
                        iroha_logger::warn!(change_set = %id, %reason, "change set violates ordinary redemption accounting");
                        return false;
                    }
                    if let Err(reason) = crate::kagemusha_wallet_v1::spartan::validate_cutover(&current, &applied.selection, record.change_set.effective_height)
                        .and_then(|()| crate::kagemusha_wallet_v1::spartan::check_transition(&*wtx, &applied.selection))
                    {
                        iroha_logger::warn!(change_set = %id, %reason, "change set violates the Spartan reserve binding");
                        return false;
                    }
                    if let Err(reason) = super::catalog::parliament_runtime_enactment::check_transition(&*wtx, &current, &applied.selection) {
                        iroha_logger::warn!(change_set = %id, %reason, "change set lapses");
                        return false;
                    }
                    if let Err(reason) = super::deferred_consent::check_transition(&*wtx, &current, &applied.selection) {
                        iroha_logger::warn!(change_set = %id, %reason, "change set lapses");
                        return false;
                    }
                    if let Err(reason) = super::catalog::private_sponsorship::check_governed_transition(&*wtx, &current, &applied.selection, record.change_set.effective_height) {
                        iroha_logger::warn!(change_set = %id, %reason, "change set lapses");
                        return false;
                    }
                    if let Err(reason) = super::catalog::private_settlement_padding::check_transition(&*wtx, &current, &applied.selection) {
                        iroha_logger::warn!(change_set = %id, %reason, "change set lapses");
                        return false;
                    }
                    replication_index = match super::sorafs_reliability::check_transition(&*wtx, &current, &applied.selection, now_ms) {
                        Ok(index) => index,
                        Err(reason) => {
                            iroha_logger::warn!(change_set = %id, %reason, "change set lapses");
                            return false;
                        }
                    };
                    if let Err(reason) = super::native_amx_capture::check_transition(&*wtx, &current, &applied.selection) {
                        iroha_logger::warn!(change_set = %id, %reason, "change set lapses");
                        return false;
                    }
                    if let Err(reason) = super::native_game_capture::check_transition(&*wtx, &current, &applied.selection) {
                        iroha_logger::warn!(change_set = %id, %reason, "change set lapses");
                        return false;
                    }
                    if let Err(reason) = super::retirement::check_transition(&*wtx, &current, &applied.selection) {
                        iroha_logger::warn!(change_set = %id, %reason, "change set lapses");
                        return false;
                    }
                    if let Err(reason) = super::native_escrow_capture::check_transition(&*wtx, &current, &applied.selection) {
                        iroha_logger::warn!(change_set = %id, %reason, "change set lapses");
                        return false;
                    }
                    if let Err(reason) = super::committed_policy::check_retirement(
                        &*wtx,
                        &current,
                        &applied.selection,
                    ) {
                        iroha_logger::warn!(change_set = %id, %reason, "change set lapses");
                        return false;
                    }
                    if let Err(reason) = super::content_publish_permission::check_retirement(
                        &*wtx,
                        &current,
                        &applied.selection,
                    ) {
                        iroha_logger::warn!(change_set = %id, %reason, "change set lapses");
                        return false;
                    }
                    if let Err(reason) = super::content_publish_permission::check_cleanup(
                        &*wtx,
                        &current,
                        &applied.selection,
                    ) {
                        iroha_logger::warn!(change_set = %id, %reason, "change set lapses");
                        return false;
                    }
                    super::ironwood::validate_cutover(
                        &current,
                        &applied.selection,
                        &Staged {
                            published: &PublishedDefinitions(&wtx.runtime_definitions),
                            added: &applied.published,
                        },
                    )
                    .is_ok()
                })
        } else {
            None
        };
        // An incomplete local support check does not lapse or publish the governed change.
        if let Some(original) = support_refusal {
            return Err(original);
        }
        let event = if let Some(applied) = applied {
            // A later change can close this service in the same block. Check this
            // successor after the lapse checks and before installing any of its rows.
            super::lifecycle_support::projected_output_support(&*wtx, &applied.selection).map_err(
                |reason| crate::state::StateStorageAdmissionError::UnsupportedRuntime {
                    height,
                    reason: format!("selection {}: {reason}", record.change_set.successor),
                },
            )?;
            for (key, value) in replication_index {
                wtx.smart_contract_state.insert(key, value);
            }
            for (definition, descriptor) in applied.published {
                wtx.runtime_definitions.insert(definition, descriptor);
            }
            super::committed_policy::install(wtx, &applied.selection, catalog, height)?;
            *wtx.runtime_selection.get_mut() = applied.selection;
            install_cells(wtx, &record.change_set, catalog, height)?;
            super::retirement::record_governed_exclusions(
                wtx,
                &current,
                &record.change_set,
                height,
                now_ms,
            )?;
            super::migration::activated(wtx, &record.change_set, height);
            record.status = ChangeSetStatusV1::Activated(height);
            RuntimeUpgradeEvent::Activated(RuntimeUpgradeActivated {
                id,
                height,
                successor: record.change_set.successor,
            })
        } else {
            record.status = ChangeSetStatusV1::Lapsed(height);
            RuntimeUpgradeEvent::Lapsed(RuntimeUpgradeLapsed { id, height })
        };
        wtx.runtime_change_sets.insert(id, record);
        wtx.emit_events(Some(event));
    }
    super::containment::resolve_taken_over(wtx, height, &holding);
    let selection = wtx.runtime_selection.get();
    let support = super::attestation::release_support_with_definitions(
        catalog,
        selection,
        &PublishedDefinitions(&wtx.runtime_definitions),
    )
    .map_err(|original| original.into_block_start(height))?;
    if let super::attestation::ReleaseSupport::Missing(definition) = support {
        let named = selection.id().map_or_else(
            |error| format!("whose identity cannot be encoded ({error})"),
            |id| id.to_string(),
        );
        return Err(
            crate::state::StateStorageAdmissionError::UnsupportedRuntime {
                height,
                reason: format!(
                    "selection {named} relies on definition {definition}, which this release does \
                     not implement"
                ),
            },
        );
    }
    // This is local release support, like the unsupported-definition stop above:
    // it never rewrites a governed activation into a different ledger result.
    let block = wtx.parameters.get().block();
    super::lifecycle_support::selected_output_support(
        &*wtx,
        block.execution_output(),
        block.fastpq_source(),
    )
    .map_err(
        |reason| crate::state::StateStorageAdmissionError::UnsupportedRuntime { height, reason },
    )?;
    super::retirement::record_block(wtx, height, now_ms)?;
    Ok(())
}

/// Explain a readiness, transition or inventory refusal during the two-step keyed State rehearsal.
/// The report uses the outcome recorded by [`activate_due`] in its disposable overlay. A newer
/// policy may lapse a change for a reason outside these diagnostics. A local AMX allocation
/// or codec refusal supplies no lapse reason, just as it supplies no activation verdict.
pub fn lapse_reason(
    wtx: &crate::state::WorldTransaction<'_, '_>,
    id: ChangeSetId,
    height: u64,
    now_ms: u64,
    committee: &[PublicKey],
) -> Option<String> {
    let Some(record) = wtx.runtime_change_sets.get(&id) else {
        return Some("the change set is not recorded".into());
    };
    if record.status != ChangeSetStatusV1::Scheduled {
        return Some("the change set is not scheduled".into());
    }
    if !record.in_support_window(height) {
        return Some(format!("height {height} is outside its support window"));
    }
    if !record.notice_elapsed(now_ms) {
        return Some("its notice has not elapsed in committed time".into());
    }
    let missing = missing_supporters(committee, &record.attestations, id, height);
    if !missing.is_empty() {
        let names: Vec<String> = missing.iter().map(ToString::to_string).collect();
        return Some(format!(
            "these committee members have not attested: {}",
            names.join(", ")
        ));
    }
    let current = wtx.runtime_selection.get().clone();
    let published = PublishedDefinitions(&wtx.runtime_definitions);
    let applied = match record.change_set.apply(&current, &published) {
        Ok(applied) => applied,
        Err(error) => return Some(format!("it no longer applies: {error}")),
    };
    if let Err(reason) = super::retirement::check_publication_capacity(
        wtx,
        &applied.selection,
        &applied.published,
        &record.change_set.transitions,
    ) {
        return Some(reason.to_string());
    }
    if let Err(reason) =
        check_transition_support(&record.change_set, &current, &current, &applied, &published)
    {
        return Some(reason.to_string());
    }
    let staged = Staged {
        published: &published,
        added: &applied.published,
    };
    if let Some(reason) = super::migration::blocked(wtx, &record.change_set, &current, &staged) {
        return Some(reason);
    }
    if !super::catalog::sccp::retains_profiles(wtx, &applied.selection) {
        return Some("change set would strand an active SCCP verifier".into());
    }
    let live =
        super::obligations::LiveObligations::for_activation(wtx).with_registered(wtx, now_ms);
    if let Some(reason) =
        super::obligations::stranded(&current, &applied.selection, &published, &live)
    {
        return Some(reason);
    }
    if let Some(reason) =
        super::native_amx_capture::activation_lapse(wtx, &current, &applied.selection).ok()?
    {
        return Some(reason);
    }
    if let Err(reason) = crate::kagemusha_wallet_v1::redemption::check_transition(
        wtx,
        &applied.selection,
        record.change_set.effective_height,
    ) {
        return Some(reason.to_string());
    }
    let catalog = super::release_catalog().ok()?;
    match super::attestation::release_support_with_definitions(catalog, &applied.selection, &staged)
    {
        Ok(super::attestation::ReleaseSupport::Supported) => {}
        // Unsupported selection and interrupted support checks stop the node. The actual
        // activation reports that stop without converting it into a ledger lapse.
        Ok(super::attestation::ReleaseSupport::Missing(_)) | Err(_) => return None,
    }
    if let Err(reason) = super::vault_deposit_query::validate_transition(
        catalog,
        &record.change_set,
        &current,
        &applied.selection,
    ) {
        return Some(reason.to_owned());
    }
    if let Some(reason) =
        crate::governance::parliament_anonymous::ballot_capacity::installation_lapse(
            wtx,
            &current,
            &applied.selection,
            height,
        )
        .ok()?
    {
        return Some(reason.into());
    }
    if !crate::smartcontracts::isi::sccp::risk::preserves_obligations(wtx, &applied.selection) {
        return Some("change set would strand SCCP accounting".into());
    }
    if let Err(reason) =
        super::soracloud_service_permission::check_transition(wtx, &current, &applied.selection)
    {
        return Some(reason);
    }
    if !super::state_row_permission::selected(&current)
        && super::state_row_permission::selected(&applied.selection)
        && let Err(reason) = super::state_row_permission::validate_activation_inventory(wtx)
    {
        return Some(reason);
    }
    if matches!(
        (
            super::sorafs_authority_enabled(&current),
            super::sorafs_authority_enabled(&applied.selection),
        ),
        (Ok(false), Ok(true))
    ) && let Err(reason) =
        crate::smartcontracts::isi::sorafs_authority::validate_activation_inventory(wtx)
    {
        return Some(reason);
    }
    if let Err(reason) = super::catalog::private_sponsorship::check_governed_transition(
        wtx,
        &current,
        &applied.selection,
        record.change_set.effective_height,
    ) {
        return Some(reason.to_string());
    }
    if let Err(reason) = super::catalog::private_settlement_padding::check_transition(
        wtx,
        &current,
        &applied.selection,
    ) {
        return Some(reason.to_string());
    }
    if let Err(reason) =
        super::sorafs_reliability::check_transition(wtx, &current, &applied.selection, now_ms)
    {
        return Some(reason);
    }
    if let Err(reason) =
        super::native_amx_capture::check_transition(wtx, &current, &applied.selection)
    {
        return Some(reason);
    }
    super::ironwood::validate_cutover(&current, &applied.selection, &staged).err()
}

#[cfg(test)]
pub mod test_support;
#[cfg(test)]
mod tests;

/// The committed provenance policy of the universal root, if one is committed (§6, "Who
/// governs").
///
/// # Errors
/// The committed policy is malformed; it never falls back to no requirement.
pub fn committed_provenance(
    parameters: &iroha_data_model::parameter::Parameters,
) -> Result<Option<RuntimeProvenancePolicyV1>, Error> {
    parameters
        .custom()
        .get(RuntimeProvenancePolicyV1::parameter_id())
        .map(|custom| {
            RuntimeProvenancePolicyV1::from_custom_parameter(custom)
                .map_err(|error| Error::InvariantViolation(error.to_string().into()))
        })
        .transpose()
}

/// Check the endorsements a runtime-upgrade proposal carries against the committed provenance
/// policy (§6, "Who governs"). A proposal to schedule a change set needs valid endorsements of its
/// identity from `threshold` distinct trusted release signers, and carries at most one
/// endorsement per trusted signer. Without a committed policy, and for a cancellation, which
/// publishes nothing, a proposal carries no endorsements.
///
/// # Errors
/// The policy is malformed, the proposal carries endorsements nothing judges or more than the
/// policy trusts signers, the change set has no identity, or the endorsements fall short.
pub fn check_provenance(
    action: &RuntimeUpgradeActionV1,
    provenance: &[ChangeSetEndorsementV1],
    parameters: &iroha_data_model::parameter::Parameters,
) -> Result<(), Error> {
    let (RuntimeUpgradeActionV1::Schedule(change_set), Some(policy)) =
        (action, committed_provenance(parameters)?)
    else {
        return if provenance.is_empty() {
            Ok(())
        } else {
            Err(Error::InvariantViolation(
                "endorsements accompany only a change set a committed provenance policy judges"
                    .into(),
            ))
        };
    };
    if provenance.len() > policy.signers.len() {
        return Err(Error::InvariantViolation(
            format!(
                "{} endorsements exceed the {} trusted release signers",
                provenance.len(),
                policy.signers.len()
            )
            .into(),
        ));
    }
    let id = change_set
        .id()
        .map_err(|error| Error::Conversion(error.to_string()))?;
    let threshold = usize::try_from(policy.threshold)
        .map_err(|_| Error::InvariantViolation("the provenance threshold exceeds usize".into()))?;
    check_change_set_provenance(id, &policy.signers, threshold, provenance).map_err(|shortfall| {
        Error::InvariantViolation(format!("change set {id} provenance: {shortfall}").into())
    })
}

/// Committed time of the executing block, in milliseconds.
pub(crate) fn block_ms(state_transaction: &crate::state::StateTransaction<'_, '_>) -> u64 {
    u64::try_from(state_transaction._curr_block.creation_time().as_millis()).unwrap_or(u64::MAX)
}

/// Scheduled change sets of the World, by identity.
fn scheduled_records(
    state_transaction: &crate::state::StateTransaction<'_, '_>,
) -> BTreeMap<ChangeSetId, ChangeSetRecordV1> {
    state_transaction
        .world
        .runtime_change_sets
        .iter()
        .filter(|(_, record)| record.status == ChangeSetStatusV1::Scheduled)
        .map(|(id, record)| (*id, record.clone()))
        .collect()
}

/// Admit a runtime-upgrade proposal to SORA Parliament: the notice the committed policy requires,
/// frozen for the proposal, and the committed time of admission.
///
/// `provenance` is `Some` for an endorsed proposal (the release addition
/// `ProposeEndorsedRuntimeUpgradeProposal`): a change set to schedule then needs the endorsements
/// the committed provenance policy requires. The baseline `ProposeRuntimeUpgradeProposal` passes
/// `None` and executes as the frozen baseline does, without a provenance check.
///
/// # Errors
/// The policy is not committed, a change set to schedule fails admission or an endorsed
/// proposal's provenance falls short, or a change set to cancel is not scheduled.
pub fn admit_proposal(
    action: &RuntimeUpgradeActionV1,
    provenance: Option<&[ChangeSetEndorsementV1]>,
    state_transaction: &crate::state::StateTransaction<'_, '_>,
) -> Result<(RuntimeNoticeV1, u64), Error> {
    let policy = anonymous::upgrade_policy(state_transaction).map_err(|error| {
        state_transaction
            .world
            .attempt_error_to_instruction_error(error)
    })?;
    if let Some(provenance) = provenance {
        check_provenance(
            action,
            provenance,
            crate::state::WorldReadOnly::parameters(&state_transaction.world),
        )?;
    }
    let now_ms = block_ms(state_transaction);
    match action {
        RuntimeUpgradeActionV1::Schedule(change_set) => {
            let notice = notice_for(&policy, change_set);
            let (_, spartan) = admit_projection(
                change_set,
                &state_transaction.network_id,
                state_transaction._curr_block.height().get(),
                notice,
                state_transaction.world.runtime_selection.get(),
                &scheduled_records(state_transaction),
                &PublishedDefinitions(&state_transaction.world.runtime_definitions),
                EngineRule::of(state_transaction),
            )?;
            checked_support_window(
                change_set,
                if spartan {
                    NonZeroU64::MIN
                } else {
                    policy.support_window_blocks
                },
            )?;
            Ok((notice, now_ms))
        }
        RuntimeUpgradeActionV1::Cancel(id) => {
            scheduled(state_transaction, id)?;
            Ok((policy.activation, now_ms))
        }
    }
}

fn scheduled(
    state_transaction: &crate::state::StateTransaction<'_, '_>,
    id: &ChangeSetId,
) -> Result<ChangeSetRecordV1, Error> {
    match state_transaction.world.runtime_change_sets.get(id) {
        Some(record) if record.status == ChangeSetStatusV1::Scheduled => Ok(record.clone()),
        _ => Err(Error::InvariantViolation(
            format!("change set {id} is not scheduled").into(),
        )),
    }
}

/// Enact a runtime-upgrade proposal SORA Parliament approved (§6, "Activate"): schedule its
/// change set with the notice frozen at proposal time and the support window committed now,
/// or cancel a scheduled one. Certified plans and the Spartan cutover retain one height.
///
/// # Errors
/// The change set no longer applies to the selection it will meet, its effective height is not
/// after the approving block, it is already recorded, or the change set to cancel is not
/// scheduled.
pub fn enact(
    state_transaction: &mut crate::state::StateTransaction<'_, '_>,
    proposal: &iroha_data_model::governance::types::RuntimeUpgradeProposal,
) -> Result<(), Error> {
    use iroha_data_model::events::data::runtime_upgrade::{
        RuntimeUpgradeCanceled, RuntimeUpgradeEvent, RuntimeUpgradeScheduled,
    };
    let height = state_transaction._curr_block.height().get();
    let now_ms = block_ms(state_transaction);
    let event = match &proposal.action {
        RuntimeUpgradeActionV1::Schedule(change_set) => {
            // The block floor counted from the proposal; approval only needs a later height.
            let (id, spartan) = admit_projection(
                change_set,
                &state_transaction.network_id,
                height,
                RuntimeNoticeV1 {
                    blocks: 1,
                    ..proposal.notice
                },
                state_transaction.world.runtime_selection.get(),
                &scheduled_records(state_transaction),
                &PublishedDefinitions(&state_transaction.world.runtime_definitions),
                EngineRule::of(state_transaction),
            )?;
            // These one-shot markers are set only by the original signed boundary. A later
            // Parliament action on the same chain is an ordinary governed upgrade.
            let exact = spartan
                || state_transaction.taira_activation_entrypoint.is_some()
                || state_transaction.taira_keyed_state_entrypoint.is_some();
            let support_window_blocks = checked_support_window(
                change_set,
                if exact {
                    NonZeroU64::MIN
                } else {
                    anonymous::upgrade_policy(state_transaction)
                        .map_err(|error| {
                            state_transaction.attempt_error_to_instruction_error(error)
                        })?
                        .support_window_blocks
                },
            )?;
            if state_transaction
                .world
                .runtime_change_sets
                .get(&id)
                .is_some()
            {
                return Err(Error::InvariantViolation(
                    format!("change set {id} is already recorded").into(),
                ));
            }
            state_transaction.world.runtime_change_sets.insert(
                id,
                ChangeSetRecordV1 {
                    change_set: change_set.clone(),
                    status: ChangeSetStatusV1::Scheduled,
                    proposed_ms: proposal.proposed_ms,
                    approved_height: height,
                    approved_ms: now_ms,
                    notice: proposal.notice,
                    support_window_blocks,
                    attestations: Vec::new(),
                },
            );
            super::containment::record_review(&mut state_transaction.world, id, change_set, height);
            RuntimeUpgradeEvent::Scheduled(RuntimeUpgradeScheduled {
                id,
                effective_height: change_set.effective_height,
            })
        }
        RuntimeUpgradeActionV1::Cancel(id) => {
            let mut record = scheduled(state_transaction, id)?;
            record.status = ChangeSetStatusV1::Cancelled(height);
            state_transaction
                .world
                .runtime_change_sets
                .insert(*id, record);
            RuntimeUpgradeEvent::Canceled(RuntimeUpgradeCanceled { id: *id, height })
        }
    };
    state_transaction.world.emit_events(Some(event));
    Ok(())
}

/// Record one validator's support for a scheduled change set (§6, "Attest").
///
/// # Errors
/// See [`check_attestation`].
pub fn attest(
    state_transaction: &mut crate::state::StateTransaction<'_, '_>,
    signed: SignedSupportAttestationV1,
) -> Result<(), Error> {
    use iroha_data_model::events::data::runtime_upgrade::{
        RuntimeUpgradeAttested, RuntimeUpgradeEvent,
    };
    let id = signed.attestation.change_set;
    let mut record = scheduled(state_transaction, &id)?;
    let committee = super::attestation::support_committee(
        &state_transaction.world,
        state_transaction.block_height(),
    )
    .map_err(|error| {
        state_transaction.attempt_error_to_instruction_error(
            error.map_rejection(|reason| Error::InvariantViolation(reason.to_string().into())),
        )
    })?;
    check_attestation(&record, id, &signed, &committee)?;
    let validator = signed.attestation.validator.clone();
    record_attestation(&mut record, signed);
    state_transaction
        .world
        .runtime_change_sets
        .insert(id, record);
    state_transaction
        .world
        .emit_events(Some(RuntimeUpgradeEvent::Attested(
            RuntimeUpgradeAttested { id, validator },
        )));
    Ok(())
}

/// Resolve support when a scheduled row is inside its window. Expired rows
/// lapse before that check. Even on idle heights `activate_due` must still verify
/// the final selection against the running release.
pub(crate) fn activation_committee(
    wtx: &crate::state::WorldTransaction<'_, '_>,
    height: u64,
) -> Result<
    Vec<PublicKey>,
    crate::execution_attempt::ExecutionAttemptError<crate::sumeragi::schedule::ScheduleError>,
> {
    if wtx.runtime_change_sets.iter().any(|(_, record)| {
        record.status == ChangeSetStatusV1::Scheduled && record.in_support_window(height)
    }) {
        super::attestation::support_committee(wtx, height)
    } else {
        Ok(Vec::new())
    }
}
