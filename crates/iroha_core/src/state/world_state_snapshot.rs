//! Cold complete element publication at one original certified pre-tail World cut.
//!
//! Normal execution retains the accumulator and funded touched-hash journal. This
//! on-demand path borrows target values from the same locked World overlay and
//! funds every retained snapshot entry with the original finite operation pool.
//! Only private journal preimages can undo deterministic post-result writes. The
//! complete reconstructed root/count must match certified R; current typed targets
//! that changed in the tail are refused. Decoded restoration requires native replay.

#[path = "world_state_snapshot/amx_approval.rs"]
mod amx_approval;
#[path = "world_state_snapshot/ironwood_replay.rs"]
mod ironwood_replay;
#[path = "world_state_snapshot/kagemusha_fee.rs"]
mod kagemusha_fee;
#[cfg(feature = "iroha-core-tests")]
#[path = "world_state_snapshot/lifecycle_fixture.rs"]
mod lifecycle_fixture;
#[path = "world_state_snapshot/private_settlement.rs"]
mod private_settlement;
#[path = "world_state_snapshot/reserve_account.rs"]
mod reserve_account;
#[path = "world_state_snapshot/reserve_policy.rs"]
mod reserve_policy;
use super::world_state_cut::CutCapsule;
use super::*;
use crate::{
    state::{
        AssetDefinitionAliasBindingRecord, State, StateReadOnly, StateView, StateViewError,
        WorldReadOnly, is_stable_state_view_generation,
    },
    sumeragi::certified_chain::{CommittedBlock, CurrentCertifiedCut},
};
use iroha_allocation::{AllocationBudget, AllocationCharge, ChargedBuffer};
use iroha_data_model::{
    account::AccountId,
    asset::{AssetDefinition, AssetDefinitionId},
    sumeragi_finality::{
        MAX_WORLD_STATE_SNAPSHOT_BYTES_V1, MAX_WORLD_STATE_SNAPSHOT_ENTRIES_V1,
        WorldStateRootReferenceV1, WorldStateSnapshotEntryV1, WorldStateSnapshotV1,
    },
};
use iroha_model_base::state_path::StatePath;
use std::alloc::Layout;
#[path = "world_state_snapshot/retained_provider.rs"]
mod retained_provider;
pub use retained_provider::NativeProviderSnapshotV1;

/// A complete World snapshot either retains the original local refusal or rejects its claim.
#[derive(Debug, thiserror::Error)]
pub enum WorldStateSnapshotError {
    /// Original checked projection serializer failure, preserved before any cut recheck.
    #[error("World snapshot projection encoding: {0}")]
    Encoding(#[source] norito::core::DecodeAttemptError),
    /// The original State reader could not be acquired or its runtime was invalid.
    #[error("World snapshot State view: {0}")]
    View(#[from] StateViewError),
    /// The original World overlay retains its exact allocation or physical read refusal.
    #[error("World snapshot acquisition: {0}")]
    Acquisition(#[source] mv::storage::AdmittedStorageError),
    /// The original request pool refused the snapshot's exact retained allocation.
    #[error("World snapshot request allocation: {0}")]
    Allocation(#[from] iroha_allocation::AllocationRefusal),
    /// The original funded buffer retained its precise admission or allocator failure.
    #[error("World snapshot request buffer: {0}")]
    Buffer(#[from] iroha_allocation::ChargedBufferError),
    /// An exactly bounded and admitted snapshot allocation failed at the allocator.
    #[error("World snapshot backing allocation: {0}")]
    Allocator(#[source] std::collections::TryReserveError),
    /// The original prepaid decoder-counter owner refused its control allocation.
    #[error("World snapshot decoder control: {0}")]
    DecodeControl(#[from] iroha_allocation::PrepaidSharedError),
    /// The stored multisig execution terminal failed its own format checks.
    #[error("stored multisig terminal failed to decode")]
    MultisigTerminalDecode,
    /// A local refusal left the terminal or its cancellation target unread.
    #[error("World snapshot multisig terminal read: {0}")]
    MultisigTerminalRead(#[source] norito::core::DecodeLocalRefusal),
    /// Original immutable-root metadata read refused in the canonical routing reader.
    /// No missing or malformed root is converted into this local attempt outcome.
    #[error("World snapshot root metadata read: {0}")]
    RootScopeRead(#[source] crate::execution_attempt::ExecutionDeferred),
    /// Exact AMX validation or checked permission-comparison refusal.
    #[error("World snapshot AMX original: {0}")]
    Amx(#[from] iroha_data_model::sumeragi_amx::AmxError),
    /// Original protected catalog decoder or structural failure at the certified read boundary.
    #[error("World snapshot catalog original: {0}")]
    Catalog(#[from] iroha_data_model::nexus::NexusCatalogValidationError),
    /// Original catalog projection outcome, including its already classified local refusal.
    #[error("World snapshot catalog projection: {0}")]
    CatalogProjection(#[source] crate::state::LaneLifecycleError),
    /// A stable original State view has advanced or not yet reached the requested height.
    #[error(
        "World snapshot cut changed from requested height {requested_height} to observed {observed_height}"
    )]
    CutChanged {
        /// Independently selected certified tip requested by the caller.
        requested_height: u64,
        /// Height of the original stable applied State view; not remote proof authority.
        observed_height: u64,
    },
    /// The certified cut, its typed originals or its bounded encoding was invalid.
    #[error("{0}")]
    Invalid(String),
}

impl From<String> for WorldStateSnapshotError {
    fn from(reason: String) -> Self {
        Self::Invalid(reason)
    }
}
impl From<&str> for WorldStateSnapshotError {
    fn from(reason: &str) -> Self {
        Self::Invalid(reason.into())
    }
}

/// Decode the exact storage frame without exposing the original record on failure.
fn multisig_terminal_record(
    bytes: &[u8],
) -> Result<
    iroha_executor_data_model::isi::multisig::MultisigProposalTerminalExecutionStateV1,
    WorldStateSnapshotError,
> {
    norito::core::classify_decode_attempt(|| {
        let execution =
            norito::with_decode_limits_scope(norito::canonical_decode_limits(bytes.len()), || {
                norito::decode_from_bytes(bytes)
            })?;
        norito::verify_exact_frame(&execution, bytes)?;
        Ok(execution)
    })
    .map_err(|error| match error.into_local_refusal() {
        Ok(owner) => WorldStateSnapshotError::MultisigTerminalRead(owner),
        Err(_) => WorldStateSnapshotError::MultisigTerminalDecode,
    })
}

/// Recognize a cancellation in a finalized proposal. Other instructions are valid
/// here, but a local decoder refusal cannot establish that the target is absent.
fn multisig_cancellation(
    inner: &iroha_data_model::isi::InstructionBox,
) -> Result<Option<iroha_executor_data_model::isi::multisig::MultisigCancel>, WorldStateSnapshotError>
{
    use iroha_executor_data_model::isi::multisig::MultisigInstructionBox;
    match norito::core::classify_decode_attempt(|| MultisigInstructionBox::try_from(inner)) {
        Ok(MultisigInstructionBox::Cancel(cancel)) => Ok(Some(cancel)),
        Ok(_) => Ok(None),
        Err(error) => match error.into_local_refusal() {
            Ok(owner) => Err(WorldStateSnapshotError::MultisigTerminalRead(owner)),
            Err(_) => Ok(None),
        },
    }
}

/// Borrowed exact provider-admission originals from one certified pre-tail World.
/// The consumer still authenticates the complete snapshot and typed preimages.
#[derive(Clone, Copy, Debug)]
pub struct ProviderAdmissionSnapshotOriginalsV1<'a> {
    /// Complete canonical World hash preimages at the selected original decision.
    pub world: &'a WorldStateSnapshotV1,
    /// Original current council head bytes.
    pub council_head: &'a Vec<u8>,
    /// Original immediate council predecessor, absent only for revision one.
    pub council_predecessor: Option<&'a Vec<u8>>,
    /// Older council revision frames after the immediate predecessor, newest first
    /// through the admitted envelope's claimed policy revision.
    pub council_history: &'a [&'a Vec<u8>],
    /// Original current provider head bytes.
    pub provider_head: &'a Vec<u8>,
    /// Original immediate provider predecessor, absent only for revision one.
    pub provider_predecessor: Option<&'a Vec<u8>>,
    /// Original current native provider owner.
    pub owner: &'a iroha_data_model::account::AccountId,
    /// Original current token custody index and control, if configured on this provider.
    pub stream_token: Option<(&'a Vec<u8>, &'a Vec<u8>)>,
}

/// Private move-only snapshot owner; payload fields drop before their exact charges.
pub(super) struct SnapshotCollector<'a> {
    entries: Vec<WorldStateSnapshotEntryV1>,
    charges: ChargedBuffer<AllocationCharge>,
    budget: &'a AllocationBudget,
    expected: usize,
}

impl<'a> SnapshotCollector<'a> {
    fn new(
        budget: &'a AllocationBudget,
        expected: usize,
        fields: usize,
    ) -> Result<Self, WorldStateSnapshotError> {
        if expected > MAX_WORLD_STATE_SNAPSHOT_ENTRIES_V1 {
            return Err("World snapshot exceeds its complete-entry bound".into());
        }
        let mut charges = ChargedBuffer::new(
            expected
                .checked_add(3)
                .ok_or("World snapshot allocation ledger overflows")?,
            budget,
        )?;
        let layouts = [
            Layout::array::<WorldStateSnapshotEntryV1>(expected)
                .map_err(|error| error.to_string())?,
            Layout::array::<bool>(fields).map_err(|error| error.to_string())?,
            Layout::new::<[u16; LANES]>(),
        ];
        let mut reservation = budget.try_reserve_layouts(layouts.iter().copied())?;
        for layout in layouts {
            charges.push_reserved(
                reservation
                    .try_split(layout)
                    .map_err(|error| error.to_string())?,
            );
        }
        let mut entries = Vec::new();
        entries
            .try_reserve_exact(expected)
            .map_err(WorldStateSnapshotError::Allocator)?;
        Ok(Self {
            entries,
            charges,
            budget,
            expected,
        })
    }

    pub(super) fn push(
        &mut self,
        id: &str,
        kind: WorldStateElementKindV1,
        key_hash: Option<Hash>,
        value_hash: Hash,
    ) -> Result<(), WorldStateSnapshotError> {
        if self.entries.len() >= self.expected {
            return Err("World snapshot differs from the original stored entry count".into());
        }
        // Admit the exact field bytes before their sole owned allocation.
        let layout = Layout::array::<u8>(id.len()).map_err(|error| error.to_string())?;
        let charge = self
            .budget
            .try_reserve(layout)?
            .try_split(layout)
            .map_err(|error| error.to_string())?;
        let mut field_id = String::new();
        field_id
            .try_reserve_exact(id.len())
            .map_err(WorldStateSnapshotError::Allocator)?;
        field_id.push_str(id);
        self.charges.push_reserved(charge);
        self.entries.push(WorldStateSnapshotEntryV1 {
            field_id,
            kind,
            key_hash,
            value_hash,
        });
        Ok(())
    }

    fn finish(mut self, schema_hash: Hash) -> Result<CapturedSnapshot, WorldStateSnapshotError> {
        if self.entries.len() != self.expected {
            return Err("World snapshot omits original canonical entries".into());
        }
        self.entries.sort_unstable_by(|a, b| {
            (&a.field_id, a.kind, a.key_hash).cmp(&(&b.field_id, b.kind, b.key_hash))
        });
        if self.entries.windows(2).any(|rows| {
            (&rows[0].field_id, rows[0].kind, rows[0].key_hash)
                == (&rows[1].field_id, rows[1].kind, rows[1].key_hash)
        }) {
            return Err("World snapshot repeats a canonical element identity".into());
        }
        let snapshot = WorldStateSnapshotV1 {
            schema_hash,
            entries: self.entries,
        };
        if norito::canonical_frame_len(&snapshot).map_err(|error| error.to_string())?
            > MAX_WORLD_STATE_SNAPSHOT_BYTES_V1
        {
            return Err("World snapshot exceeds its original canonical byte bound".into());
        }
        Ok(CapturedSnapshot {
            snapshot,
            _charges: self.charges,
        })
    }
}

struct CapturedSnapshot {
    snapshot: WorldStateSnapshotV1,
    _charges: ChargedBuffer<AllocationCharge>,
}

/// One currently acquired names cut retained without a World writer during proof work.
/// The immutable view and funded complete pre-tail snapshot belong to the same
/// original native publication. This owner cannot be constructed from decoded data.
pub struct NativeResourceNamesSnapshotV1<'a> {
    snapshot: CapturedSnapshot,
    view: StateView<'a>,
    state: &'a State,
    authority: &'a AccountId,
    budget: &'a AllocationBudget,
}

impl<'a> NativeResourceNamesSnapshotV1<'a> {
    /// Original coherent view to use for the matching certified tip and attestation.
    #[must_use]
    pub fn view(&self) -> &StateView<'a> {
        &self.view
    }

    /// Publish only complete originals from this retained certified cut.
    /// Later commits cannot mix newer rows into this response. Permission is
    /// checked again against current State before and after encoding; the HTTP
    /// owner must also retain its challenge freshness and final egress checks.
    ///
    /// # Errors
    /// A foreign tip/root, incomplete or changed original, revoked permission,
    /// failed current permission read, or the original allocation/encoding refusal.
    pub fn with_native_resource_names_snapshot_v1<T>(
        &self,
        tip: &CommittedBlock,
        consume: impl FnOnce(
            &WorldStateSnapshotV1,
            &[(&AssetDefinitionId, &AssetDefinitionAliasBindingRecord)],
            &[&iroha_model_base::state_path::StatePath],
            &[(&iroha_model_base::state_path::StatePath, &Vec<u8>)],
        ) -> Result<T, String>,
    ) -> Result<T, WorldStateSnapshotError> {
        require_cut(&self.view, tip)?;
        if tip.commitment().schedule.current.network_id != *self.view.network_id()
            || tip.commitment().execution.world_state_root
                != self
                    .snapshot
                    .snapshot
                    .root()
                    .map_err(|error| error.to_string())?
        {
            return Err("World names retained snapshot differs from certified tip".into());
        }
        require_names_read_authority(&self.state.try_view_once()?.world, self.authority)?;
        let result = with_names_originals(
            &self.snapshot.snapshot,
            &self.view.world,
            self.budget,
            consume,
        )?;
        require_names_read_authority(&self.state.try_view_once()?.world, self.authority)?;
        Ok(result)
    }
}

fn require_same_names_capture(
    original: &StateView<'_>,
    current: &StateView<'_>,
) -> Result<(), WorldStateSnapshotError> {
    let requested_height = original.native_world_snapshot_height_v1()?;
    let observed_height = current.native_world_snapshot_height_v1()?;
    if requested_height != observed_height {
        return Err(WorldStateSnapshotError::CutChanged {
            requested_height,
            observed_height,
        });
    }
    if original.native_execution_tip() != current.native_execution_tip()
        || !is_stable_state_view_generation(
            original.publication_generation,
            current.publication_generation,
        )
    {
        return Err("World names snapshot publication generation changed during capture".into());
    }
    Ok(())
}

fn capture(
    world: &WorldBlock<'_>,
    expected: &WorldStateAccumulator,
    budget: &AllocationBudget,
) -> Result<CapturedSnapshot, WorldStateSnapshotError> {
    let index = field_index().as_ref().map_err(Clone::clone)?;
    let count = usize::try_from(expected.entries()).map_err(|error| error.to_string())?;
    let snapshot = SnapshotCollector::new(budget, count, index.canonical)?;
    let mut builder = Builder {
        index,
        accumulator: WorldStateAccumulator::empty(),
        direction: Direction::Capture,
        visited: vec![false; index.canonical],
        installation: installation(index, world, Direction::Capture)?,
        snapshot: Some(snapshot),
        snapshot_field: None,
    };
    world.project_world(&mut builder)?;
    if builder.visited.iter().any(|visited| !visited) {
        return Err("World snapshot omits a canonical registry field".into());
    }
    if builder.accumulator != *expected {
        return Err("World snapshot does not match the complete stored World accumulator".into());
    }
    builder
        .snapshot
        .take()
        .ok_or("World snapshot collector is absent")?
        .finish(selection_schema(world.runtime_selection.get())?)
}

#[cfg(feature = "dev-tools")]
impl WorldBlock<'_> {
    /// Inspect a complete uncommitted World for offline execution differentials.
    /// Both the native accumulator root and snapshot come from this one overlay.
    /// The borrowed rows retain their allocation charges throughout inspection.
    /// # Errors
    /// Canonical projection, bounded snapshot capture or the consumer refuses.
    pub fn with_execution_snapshot_for_testing<T>(
        &self,
        budget: &AllocationBudget,
        consume: impl FnOnce(&WorldStateSnapshotV1, Hash) -> T,
    ) -> Result<T, WorldStateSnapshotError> {
        let accumulator = WorldStateAccumulator::capture(self)?;
        let root = accumulator.root(self.runtime_selection.get())?;
        let captured = capture(self, &accumulator, budget)?;
        Ok(consume(&captured.snapshot, root))
    }
}

#[cfg(feature = "dev-tools")]
impl crate::state::StateBlock<'_> {
    /// Borrow the original ordered events retained by this execution before publication.
    /// This read-only fixture accessor cannot change the sealed worker state.
    pub fn execution_events_for_testing(&self) -> &[iroha_data_model::events::EventBox] {
        &self.world.external_event_buf
    }
}

// Complete reconstruction uses only private native journal preimages. The
// stored complete World is first independently cold-checked by `capture`.
fn reconstruct(
    captured: &CapturedSnapshot,
    cut: &CutCapsule,
    budget: &AllocationBudget,
) -> Result<CapturedSnapshot, WorldStateSnapshotError> {
    reconstruct_with_reference(captured, cut, budget, None)
}

fn reconstruct_with_reference(
    captured: &CapturedSnapshot,
    cut: &CutCapsule,
    budget: &AllocationBudget,
    reference: Option<&WorldStateRootReferenceV1>,
) -> Result<CapturedSnapshot, WorldStateSnapshotError> {
    let count = usize::try_from(cut.entries).map_err(|e| e.to_string())?;
    let mut collector = SnapshotCollector::new(budget, count, 0)?;
    let mut seen = ChargedBuffer::new(cut.changes().len(), budget)?;
    for _ in 0..cut.changes().len() {
        seen.push_reserved(false);
    }
    for entry in &captured.snapshot.entries {
        let value = if let Some((position, before, after)) =
            cut.change_for(&entry.field_id, entry.kind, entry.key_hash)
        {
            if seen.as_slice()[position] || after != Some(entry.value_hash) {
                return Err("World cut tail differs from the complete applied preimage".into());
            }
            seen.as_mut_slice()[position] = true;
            before
        } else {
            Some(entry.value_hash)
        };
        if let Some(value) = value {
            collector.push(&entry.field_id, entry.kind, entry.key_hash, value)?;
        }
    }
    for (position, (id, kind, key, before, after)) in cut.changes().enumerate() {
        match after {
            Some(_) if !seen.as_slice()[position] => {
                return Err("World cut tail omits a complete applied element".into());
            }
            None if seen.as_slice()[position] => {
                return Err("World cut absent tail appears in the applied World".into());
            }
            None => {
                if let Some(value) = before {
                    collector.push(id, kind, key, value)?;
                }
            }
            Some(_) => {}
        }
    }
    // Selections change at block start, never in an apply-time tail, so the cut keeps the
    // captured World's schema.
    let reconstructed = collector.finish(captured.snapshot.schema_hash)?;
    let root = match reference {
        Some(reference) => reference.root_for(&reconstructed.snapshot),
        None => reconstructed.snapshot.root(),
    };
    if root.map_err(|error| error.to_string())? != cut.root {
        return Err("World cut complete preimages do not reconstruct certified R".into());
    }
    Ok(reconstructed)
}

fn with_names_originals<T>(
    snapshot: &WorldStateSnapshotV1,
    world: &impl WorldReadOnly,
    budget: &AllocationBudget,
    consume: impl FnOnce(
        &WorldStateSnapshotV1,
        &[(&AssetDefinitionId, &AssetDefinitionAliasBindingRecord)],
        &[&iroha_model_base::state_path::StatePath],
        &[(&iroha_model_base::state_path::StatePath, &Vec<u8>)],
    ) -> Result<T, String>,
) -> Result<T, WorldStateSnapshotError> {
    let aliases_len = world.asset_definition_alias_bindings().len();
    let keys_len = world.smart_contract_state().len();
    let _prefix_charge = budget
        .try_reserve_bytes(64)
        .map_err(|error| error.to_string())?;
    let mut prefix = String::new();
    prefix
        .try_reserve_exact(64)
        .map_err(|error| error.to_string())?;
    use std::fmt::Write as _;
    write!(
        &mut prefix,
        "sns/records/{}/",
        iroha_data_model::sns::DATASPACE_ALIAS_SUFFIX_ID
    )
    .map_err(|error| error.to_string())?;
    let sns_len = world
        .smart_contract_state()
        .iter()
        .filter(|(key, _)| key.as_ref().starts_with(&prefix))
        .count();
    require_complete_table_count(
        snapshot,
        "world.asset_definition_alias_bindings",
        aliases_len,
    )?;
    let contract_rows =
        require_complete_table_count(snapshot, "world.smart_contract_state", keys_len)?;
    let mut aliases = ChargedBuffer::new(aliases_len, budget).map_err(|e| e.to_string())?;
    let mut keys = ChargedBuffer::new(keys_len, budget).map_err(|e| e.to_string())?;
    let mut sns = ChargedBuffer::new(sns_len, budget).map_err(|e| e.to_string())?;
    for (key, value) in world.asset_definition_alias_bindings().iter() {
        require_target(
            snapshot,
            "world.asset_definition_alias_bindings",
            WorldStateElementKindV1::Table,
            Some(hash_value(key)?),
            hash_value(value)?,
        )?;
        aliases.push_reserved((key, value));
    }
    // One digest byte selects a slot in this cut's borrowed scratch. Reuse requires
    // the full certified hash and identical Vec<u8> bytes. Metered or nested
    // encodings must still visit every value, even when the bytes repeat.
    let reuse_values = norito::core::unmetered_encode_root();
    let mut verified_values = [None; 256];
    for (key, value) in world.smart_contract_state().iter() {
        // The complete range has already passed the field, kind and key checks.
        let key_hash = hash_value(key)?;
        let expected = contract_rows
            .binary_search_by(|row| row.key_hash.as_ref().cmp(&Some(&key_hash)))
            .ok()
            .map(|index| &contract_rows[index].value_hash);
        let verified = reuse_values
            && expected.is_some_and(|hash| {
                verified_values[usize::from(hash.as_ref()[0])] == Some((hash, value))
            });
        if !verified {
            // Even withheld values must match. Preserve encoding failure precedence
            // when the typed key is absent from the certified execution.
            let actual = hash_value(value)?;
            let Some(hash) = expected.filter(|hash| **hash == actual) else {
                return Err(target_mismatch("world.smart_contract_state").into());
            };
            verified_values[usize::from(hash.as_ref()[0])] = Some((hash, value));
        }
        keys.push_reserved(key);
        if key.as_ref().starts_with(&prefix) {
            sns.push_reserved((key, value));
        }
    }
    consume(
        snapshot,
        aliases.as_slice(),
        keys.as_slice(),
        sns.as_slice(),
    )
    .map_err(WorldStateSnapshotError::from)
}

fn require_target(
    snapshot: &WorldStateSnapshotV1,
    id: &str,
    kind: WorldStateElementKindV1,
    key: Option<Hash>,
    value: Hash,
) -> Result<(), String> {
    let row = snapshot
        .entries
        .binary_search_by(|entry| {
            (entry.field_id.as_str(), entry.kind, entry.key_hash).cmp(&(id, kind, key))
        })
        .ok()
        .and_then(|index| snapshot.entries.get(index));
    if row.is_none_or(|entry| entry.value_hash != value) {
        return Err(target_mismatch(id));
    }
    Ok(())
}

fn target_mismatch(id: &str) -> String {
    format!("World cut exact typed target {id} differs from certified execution")
}

fn require_complete_table_count<'a>(
    snapshot: &'a WorldStateSnapshotV1,
    field: &str,
    count: usize,
) -> Result<&'a [WorldStateSnapshotEntryV1], String> {
    // Reconstruction verifies strict (field, kind, key) order before any consumer runs.
    // Bound by field alone so a cell or missing key still fails before a count mismatch.
    let entries = &snapshot.entries;
    let start = entries.partition_point(|entry| entry.field_id.as_str() < field);
    let tail = &entries[start..];
    let rows = &tail[..tail.partition_point(|entry| entry.field_id == field)];
    if rows
        .iter()
        .any(|entry| entry.kind != WorldStateElementKindV1::Table || entry.key_hash.is_none())
    {
        return Err(format!(
            "World names original {field} has an incompatible native field kind"
        ));
    }
    if rows.len() != count {
        return Err(format!(
            "World names original {field} omits or adds certified keys"
        ));
    }
    Ok(rows)
}

fn require_names_read_authority(
    world: &impl WorldReadOnly,
    authority: &AccountId,
) -> Result<(), String> {
    world
        .account(authority)
        .map_err(|_| "World names read authority is not registered")?;
    let permission: iroha_data_model::permission::Permission =
        iroha_executor_data_model::permission::query::CanReadAllLedgerData.into();
    let originals: iroha_data_model::permission::Permission =
        iroha_executor_data_model::permission::query::CanReadCertifiedOriginals.into();
    let direct = world
        .account_permissions_iter(authority)
        .map_err(|error| error.to_string())?
        .into_iter()
        .any(|stored| stored == &permission || stored == &originals);
    let assigned = world.account_roles_iter(authority).any(|id| {
        world.roles().get(id).is_some_and(|role| {
            role.permissions()
                .any(|stored| stored == &permission || stored == &originals)
        })
    });
    if !direct && !assigned {
        return Err("World names originals require existing native CanReadCertifiedOriginals or CanReadAllLedgerData".into());
    }
    Ok(())
}

fn stable_native_height(
    observed_height: u64,
    latest_hash: Option<iroha_crypto::HashOf<iroha_data_model::block::BlockHeader>>,
    native: Option<crate::state::NativeExecutionTip>,
) -> Result<u64, WorldStateSnapshotError> {
    let native = native.ok_or("World snapshot has no original native execution tip")?;
    if observed_height == 0
        || native.height() != observed_height
        || latest_hash != Some(native.iroha_hash())
    {
        return Err("World snapshot stable native publication is inconsistent".into());
    }
    Ok(observed_height)
}

impl StateView<'_> {
    /// Height of this view's coherent original native publication, including genesis.
    /// This observes the already acquired view and does not acquire or retry another reader.
    /// A differing height is only a read-scheduling observation, never proof authority.
    /// # Errors
    /// The native publication is absent or disagrees with the same view's height/hash.
    pub fn native_world_snapshot_height_v1(&self) -> Result<u64, WorldStateSnapshotError> {
        let height = u64::try_from(self.height()).map_err(|_| "World snapshot height overflow")?;
        stable_native_height(
            height,
            self.latest_block_hash(),
            self.native_execution_tip(),
        )
    }
}

// Private scalar access keeps the original publication/check order for retained
// receipts and the sealed current-cut reader. It grants no new certificate authority.
trait SnapshotCut {
    fn height(&self) -> u64;
    fn block_hash(&self) -> iroha_crypto::HashOf<iroha_data_model::block::BlockHeader>;
    fn core_hash(&self) -> iroha_sumeragi::types::Hash32;
    fn result(&self) -> iroha_sumeragi::types::Hash32;
    fn block_time_ms(&self) -> u64;
    fn network(&self) -> iroha_data_model::id::NetworkId;
    fn world_state_root(&self) -> iroha_data_model::sumeragi_finality::KeyedStateRoot;
    fn consistent(&self) -> bool;
}
impl SnapshotCut for CommittedBlock {
    fn height(&self) -> u64 {
        CommittedBlock::height(self)
    }
    fn block_hash(&self) -> iroha_crypto::HashOf<iroha_data_model::block::BlockHeader> {
        CommittedBlock::block_hash(self)
    }
    fn core_hash(&self) -> iroha_sumeragi::types::Hash32 {
        CommittedBlock::core_hash(self)
    }
    fn result(&self) -> iroha_sumeragi::types::Hash32 {
        CommittedBlock::result(self)
    }
    fn block_time_ms(&self) -> u64 {
        CommittedBlock::block_time_ms(self)
    }
    fn network(&self) -> iroha_data_model::id::NetworkId {
        self.commitment().schedule.current.network_id
    }
    fn world_state_root(&self) -> iroha_data_model::sumeragi_finality::KeyedStateRoot {
        self.commitment().execution.world_state_root
    }
    fn consistent(&self) -> bool {
        self.height() >= 2 && self.header().is_some() && self.commitment().height == self.height()
    }
}
impl SnapshotCut for CurrentCertifiedCut {
    fn height(&self) -> u64 {
        CurrentCertifiedCut::height(self)
    }
    fn block_hash(&self) -> iroha_crypto::HashOf<iroha_data_model::block::BlockHeader> {
        CurrentCertifiedCut::block_hash(self)
    }
    fn core_hash(&self) -> iroha_sumeragi::types::Hash32 {
        CurrentCertifiedCut::core_hash(self)
    }
    fn result(&self) -> iroha_sumeragi::types::Hash32 {
        CurrentCertifiedCut::result(self)
    }
    fn block_time_ms(&self) -> u64 {
        CurrentCertifiedCut::block_time_ms(self)
    }
    fn network(&self) -> iroha_data_model::id::NetworkId {
        CurrentCertifiedCut::network(self)
    }
    fn world_state_root(&self) -> iroha_data_model::sumeragi_finality::KeyedStateRoot {
        CurrentCertifiedCut::world_state_root(self)
    }
    fn consistent(&self) -> bool {
        self.height() >= 2
    }
}

fn require_cut(
    view: &StateView<'_>,
    tip: &impl SnapshotCut,
) -> Result<(), WorldStateSnapshotError> {
    let observed_height = view.native_world_snapshot_height_v1()?;
    let native = view
        .native_execution_tip()
        .ok_or("World snapshot has no original native execution tip")?;
    if !tip.consistent() {
        return Err("World snapshot requested certified tip is inconsistent".into());
    }
    if observed_height != tip.height() {
        return Err(WorldStateSnapshotError::CutChanged {
            requested_height: tip.height(),
            observed_height,
        });
    }
    if view.latest_block_hash() != Some(tip.block_hash())
        || native.iroha_hash() != tip.block_hash()
        || native.core_hash() != tip.core_hash()
        || native.result() != tip.result()
        || native.creation_time_ms() != tip.block_time_ms()
    {
        return Err(
            "World snapshot certified execution differs from the current applied cut".into(),
        );
    }
    Ok(())
}

/// Derive only the explicitly qualified native storage paths through real catalog changes.
///
/// B is the baseline, S the signed SCCP foundation (`runtime_sccp_foundation_v1`), G game
/// partitions, K account signing keys, and A SoraFS authority. This release compiles no
/// authority services for the accounting that S selects, so S+A is not a path either.
/// The endorsed-proposal addition precedes G but adds no storage. K can also be selected
/// independently or after anonymous Parliament (P), which owns five additional tables.
/// Repair changes only the kernel, so its corresponding paths have the same schema. Neither
/// Ironwood+A nor lifecycle+A is inferred. No subset/powerset of compiled tables is accepted.
///
/// R is citizen referenda. Each historical path has a successor with R. The schema depends
/// only on the commitment profile and the installed storage, regardless of installation order.
/// `B+R` is also the root that `runtime_citizen_referenda_foundation_v1` founds,
/// `S+R` the one that `runtime_sccp_citizen_referenda_foundation_v1` founds, and `B+A+R` the one
/// that selected R before A. Taira also requires P+K, with and without R, on both
/// sides of the Ironwood cutover. Time and restricted read delegation add no storage.
/// `S+K` and `S+K+R` are bridge networks whose accounts register signing keys without G.
/// `S+P`, `S+P+R`, `S+P+K` and `S+P+K+R` are bridge networks that adopt Parliament, and
/// keyless referenda after it, with the keys at any point.
/// `Ironwood+S+K` is the root that `runtime_sccp_testnets_private_payments_foundation_v1`
/// founds. It adopts R, or P and then keyless R.
/// T is the SCCP token registration. `Ironwood+S+K+T` is the root that
/// `runtime_sccp_testnets_private_payments_polls_tokens_foundation_v1` founds, with the same
/// successors. Application polls add no storage, and neither does an SCCP verifier.
fn native_world_schema_selections_v1() -> Result<
    Vec<(
        String,
        iroha_data_model::runtime::definition::RootSelectionV1,
    )>,
    String,
> {
    use crate::runtime::catalog::additions::{
        ACCOUNT_SIGNING_KEYS, CITIZEN_REFERENDA, CITIZEN_REFERENDA_KEYLESS,
        ENDORSED_RUNTIME_UPGRADE_PROPOSAL, GAME_PARTITIONS, PARLIAMENT_ANONYMOUS,
        SCCP_TOKEN_REGISTRATION, SORAFS_AUTHORITY,
    };
    use iroha_data_model::runtime::definition::{
        DefinitionDescriptorV1, DefinitionId, RootSelectionV1,
    };
    type Definitions = std::collections::BTreeMap<DefinitionId, DefinitionDescriptorV1>;
    let catalog = crate::runtime::release_catalog().map_err(|error| error.to_string())?;
    let published: Definitions = catalog
        .baseline_definitions
        .iter()
        .map(|id| {
            catalog
                .definitions
                .get(id)
                .cloned()
                .map(|descriptor| (*id, descriptor))
                .ok_or_else(|| format!("native baseline definition {id} is missing"))
        })
        .collect::<Result<_, _>>()?;
    // These local values are used only to derive immutable selections. They are never signed,
    // submitted, scheduled or returned as qualification/approval. Schema S excludes all of them.
    let network = iroha_data_model::NetworkId::from_genesis_hash(
        iroha_crypto::HashOf::from_untyped_unchecked(Hash::prehashed([0; 32])),
    );
    let advance = |current: &RootSelectionV1,
                   mut definitions: Definitions,
                   module: &str|
     -> Result<(RootSelectionV1, Definitions), String> {
        let change = catalog
            .activation(module, current, &definitions, network, 1, [0; 32])
            .map_err(|error| error.to_string())?;
        let applied = change
            .apply(current, &definitions)
            .map_err(|error| error.to_string())?;
        definitions.extend(applied.published);
        applied
            .selection
            .check_closure(&definitions)
            .map_err(|error| error.to_string())?;
        if let Some(id) = catalog.unsupported(&applied.selection) {
            return Err(format!(
                "native schema path contains unsupported definition {id}"
            ));
        }
        Ok((applied.selection, definitions))
    };
    let sccp = catalog
        .sccp_foundation()
        .map_err(|error| error.to_string())?;
    let mut paths = Vec::new();
    // Exact dependency order, not arbitrary combinations of table identities.
    for (founding, published, plain, authority) in [
        (
            &catalog.baseline,
            &published,
            ["B", "B+G", "B+G+K"],
            Some(["B+A", "B+G+A", "B+G+K+A"]),
        ),
        (
            &sccp.selection,
            &sccp.definitions,
            ["S", "S+G", "S+G+K"],
            None,
        ),
    ] {
        founding
            .check_closure(published)
            .map_err(|error| error.to_string())?;
        let mut prefix = founding.clone();
        let mut definitions = published.clone();
        for (step, name) in plain.into_iter().enumerate() {
            let additions: &[&str] = match step {
                0 => &[],
                1 => &[
                    ENDORSED_RUNTIME_UPGRADE_PROPOSAL.module,
                    GAME_PARTITIONS.module,
                ],
                _ => &[ACCOUNT_SIGNING_KEYS.module],
            };
            for module in additions {
                (prefix, definitions) = advance(&prefix, definitions, module)?;
            }
            paths.push((name, prefix.clone(), definitions.clone()));
            if let Some(names) = authority {
                let (with_authority, definitions) =
                    advance(&prefix, definitions.clone(), SORAFS_AUTHORITY.module)?;
                paths.push((names[step], with_authority, definitions));
            }
        }
    }
    let ironwood = catalog
        .ironwood
        .as_ref()
        .ok_or("native Ironwood schema is not compiled")?;
    ironwood
        .selection
        .check_closure(&catalog.definitions)
        .map_err(|error| error.to_string())?;
    if let Some(id) = catalog.unsupported(&ironwood.selection) {
        return Err(format!(
            "native Ironwood schema contains unsupported definition {id}"
        ));
    }
    paths.push((
        "Ironwood",
        ironwood.selection.clone(),
        catalog.definitions.clone(),
    ));
    let mut selections = Vec::with_capacity(2 * paths.len() + 21);
    let mut successors = Vec::with_capacity(paths.len());
    for (name, selection, definitions) in paths {
        let (with_referenda, _) = advance(&selection, definitions, CITIZEN_REFERENDA.module)?;
        selections.push((name.to_owned(), selection));
        successors.push((format!("{name}+R"), with_referenda));
    }
    selections.append(&mut successors);
    // Qualify only the exact additional paths. Unrelated subsets of the Parliament,
    // signing-key and referendum tables stay outside these paths.
    let (keys, key_definitions) = advance(
        &catalog.baseline,
        published.clone(),
        ACCOUNT_SIGNING_KEYS.module,
    )?;
    let (authority, _) = advance(&keys, key_definitions, SORAFS_AUTHORITY.module)?;
    let (parliament, parliament_definitions) =
        advance(&catalog.baseline, published, PARLIAMENT_ANONYMOUS.module)?;
    let (parliament_keys, definitions) = advance(
        &parliament,
        parliament_definitions,
        ACCOUNT_SIGNING_KEYS.module,
    )?;
    // Taira's keyless custody uses the same two tables as the original module.
    let (with_referenda, _) = advance(
        &parliament_keys,
        definitions,
        CITIZEN_REFERENDA_KEYLESS.module,
    )?;
    // A bridge network takes signing keys without G, with or without citizen referenda.
    let (sccp_keys, definitions) = advance(
        &sccp.selection,
        sccp.definitions.clone(),
        ACCOUNT_SIGNING_KEYS.module,
    )?;
    let (sccp_keys_referenda, _) = advance(&sccp_keys, definitions, CITIZEN_REFERENDA.module)?;
    let (sccp_parliament, definitions) = advance(
        &sccp.selection,
        sccp.definitions.clone(),
        PARLIAMENT_ANONYMOUS.module,
    )?;
    let (sccp_parliament_referenda, _) = advance(
        &sccp_parliament,
        definitions.clone(),
        CITIZEN_REFERENDA_KEYLESS.module,
    )?;
    let (sccp_parliament_keys, definitions) =
        advance(&sccp_parliament, definitions, ACCOUNT_SIGNING_KEYS.module)?;
    let (sccp_parliament_keys_referenda, _) = advance(
        &sccp_parliament_keys,
        definitions,
        CITIZEN_REFERENDA_KEYLESS.module,
    )?;
    // A bridge network founded with private payments has the keys from its first block.
    let payments = catalog
        .private_payments_foundation()
        .map_err(|error| error.to_string())?;
    let (payments_referenda, _) = advance(
        &payments.selection,
        payments.definitions.clone(),
        CITIZEN_REFERENDA.module,
    )?;
    let (payments_parliament, definitions) = advance(
        &payments.selection,
        payments.definitions.clone(),
        PARLIAMENT_ANONYMOUS.module,
    )?;
    let (payments_parliament_referenda, _) = advance(
        &payments_parliament,
        definitions,
        CITIZEN_REFERENDA_KEYLESS.module,
    )?;
    // Taira has the token registration from its first block too.
    let (tokens, token_definitions) = advance(
        &payments.selection,
        payments.definitions.clone(),
        SCCP_TOKEN_REGISTRATION.module,
    )?;
    let (tokens_referenda, _) =
        advance(&tokens, token_definitions.clone(), CITIZEN_REFERENDA.module)?;
    let (tokens_parliament, definitions) =
        advance(&tokens, token_definitions, PARLIAMENT_ANONYMOUS.module)?;
    let (tokens_parliament_referenda, _) = advance(
        &tokens_parliament,
        definitions,
        CITIZEN_REFERENDA_KEYLESS.module,
    )?;
    // Follow the release's combined service order, including the signing-key handler
    // bound to the replacement event grammar. These intermediate steps derive S only.
    let time = catalog
        .clone()
        .lifecycle_successor(&ironwood.selection)
        .map_err(|error| error.to_string())?;
    let (combined, definitions) = advance(
        &time,
        catalog.definitions.clone(),
        PARLIAMENT_ANONYMOUS.module,
    )?;
    let (combined, definitions) = advance(&combined, definitions, ACCOUNT_SIGNING_KEYS.module)?;
    let (combined_referenda, _) =
        advance(&combined, definitions, CITIZEN_REFERENDA_KEYLESS.module)?;
    selections.extend([
        ("B+K".to_owned(), keys),
        ("B+K+A".to_owned(), authority),
        ("B+P".to_owned(), parliament),
        ("B+P+K".to_owned(), parliament_keys),
        ("B+P+K+R".to_owned(), with_referenda),
        ("Ironwood+P+K".to_owned(), combined),
        ("Ironwood+P+K+R".to_owned(), combined_referenda),
        ("S+K".to_owned(), sccp_keys),
        ("S+K+R".to_owned(), sccp_keys_referenda),
        ("S+P".to_owned(), sccp_parliament),
        ("S+P+R".to_owned(), sccp_parliament_referenda),
        ("S+P+K".to_owned(), sccp_parliament_keys),
        ("S+P+K+R".to_owned(), sccp_parliament_keys_referenda),
        ("Ironwood+S+K".to_owned(), payments.selection.clone()),
        ("Ironwood+S+K+R".to_owned(), payments_referenda),
        ("Ironwood+S+P+K".to_owned(), payments_parliament),
        ("Ironwood+S+P+K+R".to_owned(), payments_parliament_referenda),
        ("Ironwood+S+K+T".to_owned(), tokens),
        ("Ironwood+S+K+R+T".to_owned(), tokens_referenda),
        ("Ironwood+S+P+K+T".to_owned(), tokens_parliament),
        ("Ironwood+S+P+K+R+T".to_owned(), tokens_parliament_referenda),
    ]);
    Ok(selections)
}

impl State {
    /// Retry a read-only snapshot capture after its original physical publisher releases it.
    ///
    /// Call this from a blocking worker. Each failed capture must release its State view
    /// and World overlay before returning. The caller keeps the same source, deadline
    /// and finite budget for every attempt. Only the original release can authorize
    /// another attempt. The first capture runs even if the deadline has passed.
    ///
    /// # Errors
    /// Returns the original busy refusal if the waiter cannot be admitted or the
    /// deadline expires. A changed cut, invalid source or any other refusal is final.
    pub fn snapshot_after_busy<T>(
        budget: &AllocationBudget,
        deadline: std::time::Instant,
        mut capture: impl FnMut() -> Result<T, WorldStateSnapshotError>,
    ) -> Result<T, WorldStateSnapshotError> {
        use iroha_allocation::release::ReleaseRegistration;
        use std::task::{Context, Waker};

        // Admit the physical waiter before the first snapshot attempt. If it cannot
        // fit, preserve the original one-attempt behavior and its exact refusal.
        let mut registration = budget
            .try_reserve(ReleaseRegistration::allocation_layout())
            .ok()
            .and_then(|mut prepaid| ReleaseRegistration::from_reservation(&mut prepaid).ok());
        if let Some(registration) = &mut registration {
            registration.bind_thread(std::thread::current());
        }
        loop {
            let error = match capture() {
                Ok(value) => return Ok(value),
                Err(error) => error,
            };
            let release = match &error {
                WorldStateSnapshotError::Acquisition(mv::storage::AdmittedStorageError::Busy {
                    release,
                    ..
                })
                | WorldStateSnapshotError::View(StateViewError::Busy(release)) => release,
                _ => return Err(error),
            };
            let Some(registration) = &mut registration else {
                return Err(error);
            };
            let mut context = Context::from_waker(Waker::noop());
            loop {
                let Some(remaining) = deadline.checked_duration_since(std::time::Instant::now())
                else {
                    registration.cancel();
                    return Err(error);
                };
                if remaining.is_zero() {
                    registration.cancel();
                    return Err(error);
                }
                if registration.poll_wait(release, &mut context).is_ready() {
                    registration.cancel();
                    break;
                }
                // The registration wakes this exact blocking worker. Spurious
                // wakes recheck the same release; neither wait nor retry resets time.
                std::thread::park_timeout(remaining);
            }
            if std::time::Instant::now() >= deadline {
                return Err(error);
            }
        }
    }

    /// Bind retirement-only typed originals to the complete original certified pre-tail cut.
    /// This method grants no authority to a caller-edited query view: its State-owned caller
    /// acquires and retains the view privately, and every census element is checked here.
    pub(in crate::state) fn authenticate_runtime_retirement_world(
        &self,
        view: &crate::state::StateQueryView<'_>,
        tip: &CommittedBlock,
    ) -> Result<(), WorldStateSnapshotError> {
        self.with_native_world_state_snapshot_cut_v1(
            tip,
            None,
            &self.ivm_execution_budget(),
            |snapshot, _world| {
                use crate::state::runtime_retirement_cut::original_hash;
                use mv::storage::StorageReadOnly as _;
                for (field, hash) in [
                    (
                        "world.runtime_selection",
                        original_hash(view.world().runtime_selection())?,
                    ),
                    (
                        "world.private_dataspaces",
                        original_hash(view.world().private_dataspaces())?,
                    ),
                ] {
                    require_target(snapshot, field, WorldStateElementKindV1::Cell, None, hash)?;
                }
                require_complete_table_count(
                    snapshot,
                    "world.runtime_definitions",
                    view.world().runtime_definitions().len(),
                )?;
                for (key, value) in view.world().runtime_definitions().iter() {
                    require_target(
                        snapshot,
                        "world.runtime_definitions",
                        WorldStateElementKindV1::Table,
                        Some(original_hash(key)?),
                        original_hash(value)?,
                    )?;
                }
                require_complete_table_count(
                    snapshot,
                    "world.runtime_retirements",
                    view.world().runtime_retirements().len(),
                )?;
                for (key, value) in view.world().runtime_retirements().iter() {
                    require_target(
                        snapshot,
                        "world.runtime_retirements",
                        WorldStateElementKindV1::Table,
                        Some(original_hash(key)?),
                        original_hash(value)?,
                    )?;
                }
                Ok(())
            },
        )
    }

    /// Capture one current names cut before doing certificate or attestation work.
    /// The complete World and native pre-tail journal are checked while the short
    /// physical overlay is held. Both original height/generation fences run before
    /// it returns; only immutable readers and funded snapshot bytes remain alive.
    ///
    /// # Errors
    /// Missing native execution/cut, concurrent publication, revoked read authority,
    /// original physical acquisition refusal, or the finite snapshot allocation bound.
    pub fn capture_native_resource_names_snapshot_v1<'a>(
        &'a self,
        authority: &'a AccountId,
        budget: &'a AllocationBudget,
    ) -> Result<NativeResourceNamesSnapshotV1<'a>, WorldStateSnapshotError> {
        let (view, snapshot, _) = self.capture_original_snapshot(None, Some(authority), budget)?;
        Ok(NativeResourceNamesSnapshotV1 {
            snapshot,
            view,
            state: self,
            authority,
            budget,
        })
    }

    fn capture_original_snapshot<'a>(
        &'a self,
        height: Option<u64>,
        authority: Option<&AccountId>,
        budget: &AllocationBudget,
    ) -> Result<(StateView<'a>, CapturedSnapshot, Hash), WorldStateSnapshotError> {
        let view = self.try_view_once()?;
        let observed_height = view.native_world_snapshot_height_v1()?;
        if let Some(requested_height) = height
            && requested_height != observed_height
        {
            return Err(WorldStateSnapshotError::CutChanged {
                requested_height,
                observed_height,
            });
        }
        if observed_height < 2 {
            return Err("World snapshot requires a certified successor".into());
        }
        let cut = self.native_world_cut.lock().as_ref().cloned()
            .ok_or("World snapshot has no original certified pre-tail capture; restored state requires native replay")?;
        if cut.generation != view.publication_generation
            || Some(cut.tip) != view.native_execution_tip()
        {
            return Err(capture_mismatch_error(|| {
                require_same_names_capture(&view, &self.try_view_once()?)
            }));
        }
        if let Some(authority) = authority {
            require_names_read_authority(&view.world, authority)?;
        }
        let snapshot = {
            let execution_budget = self.ivm_execution_budget();
            let world = self
                .world
                .try_block(&execution_budget)
                .map_err(WorldStateSnapshotError::Acquisition)?;
            let expected = world.state_accumulator.get();
            if expected.root(world.runtime_selection.get())? != cut.applied_root
                || expected.entries() != cut.applied_entries
            {
                return Err("World snapshot acquired another complete applied World".into());
            }
            if let Some(authority) = authority {
                require_names_read_authority(&world, authority)?;
            }
            let captured = capture(&world, expected, budget)?;
            reconstruct(&captured, &cut, budget)?
        };
        require_same_names_capture(&view, &self.try_view_once()?)?;
        // Reconstruction compared the complete original rows to this same immutable cut.
        Ok((view, snapshot, cut.root))
    }

    /// Schema commitment `S` of the baseline selection a World of this release is founded on
    /// (`specs/live_runtime_upgrades.md` §5.5). A snapshot taken after a change set installed
    /// storage carries the `S` of the selection at its height instead; consumers compare a
    /// snapshot's schema with the selection they trust before assigning typed meaning to a field
    /// or proving that a typed key is absent.
    /// # Errors
    /// The release catalog or its commitment profile is invalid.
    pub fn native_world_schema_hash_v1() -> Result<Hash, String> {
        let catalog = crate::runtime::release_catalog().map_err(|error| error.to_string())?;
        selection_schema(&catalog.baseline)
    }

    /// Qualified complete-World schemas with the native typed field meanings of this release.
    /// Readers select from this set using each proof's candidate schema, then authenticate the
    /// unchanged complete proof against the independently selected block at its own height.
    /// This supports both sides of activation without trusting a current/latest schema for history.
    /// Recognition grants no activation authority: game, signing-key and SoraFS changes still
    /// require their independent governed approval, qualification and activation checks.
    /// # Errors
    /// A compiled selection or its commitment profile is invalid.
    pub fn native_world_schema_hashes_v1() -> Result<Vec<Hash>, String> {
        // Catalog construction and closure checking happen once, not for every proof read.
        static SCHEMAS: std::sync::OnceLock<Result<Vec<Hash>, String>> = std::sync::OnceLock::new();
        SCHEMAS
            .get_or_init(|| {
                let mut schemas = native_world_schema_selections_v1()?
                    .iter()
                    .map(|(_, selection)| selection_schema(selection))
                    .collect::<Result<Vec<_>, _>>()?;
                schemas.sort_unstable();
                schemas.dedup();
                Ok(schemas)
            })
            .clone()
    }

    /// Expand a qualified installation anchor only within this release's known native schema
    /// family. An explicitly qualified foreign registry remains a singleton; it never acquires
    /// authority to interpret any other schema. Installation metadata itself is unchanged.
    /// # Errors
    /// The compiled native schema family cannot be constructed.
    pub fn native_world_schemas_for_anchor_v1(anchor: Hash) -> Result<Vec<Hash>, String> {
        let schemas = Self::native_world_schema_hashes_v1()?;
        Ok(if schemas.contains(&anchor) {
            schemas
        } else {
            vec![anchor]
        })
    }

    /// Select a compiled native schema candidate for a typed proof verifier. This does not
    /// authenticate the candidate: the verifier must still bind its complete snapshot to the
    /// independently selected certified block and verify every requested typed preimage.
    /// # Errors
    /// The candidate schema is not implemented by this release.
    pub fn select_native_world_schema_v1(candidate: Hash) -> Result<Hash, String> {
        use iroha_data_model::sumeragi_finality::WorldStateSchemaPolicyV1 as _;
        Self::native_world_schema_hashes_v1()?
            .as_slice()
            .select_schema(candidate)
            .map_err(|error| error.to_string())
    }

    /// Publish complete current-state evidence and exact provider authority originals.
    ///
    /// This uses the same original certified pre-tail capture as other complete
    /// World projections. It cannot publish a post-tail substitution or reconstruct
    /// authority from a restored cache. The callback must only produce response
    /// data and must fund any retained copies from its original operation budget.
    /// # Errors
    /// Missing or malformed native heads/owner, changed typed preimages, foreign
    /// or unstable certified cut, or exhausted allocation/wire bounds.
    pub fn with_native_provider_admission_snapshot_v1<T>(
        &self,
        tip: &CommittedBlock,
        provider: iroha_data_model::sorafs::capacity::ProviderId,
        budget: &AllocationBudget,
        consume: impl FnOnce(ProviderAdmissionSnapshotOriginalsV1<'_>) -> Result<T, String>,
    ) -> Result<T, WorldStateSnapshotError> {
        self.with_native_world_state_snapshot_cut_v1(tip, None, budget, |snapshot, world| {
            retained_provider::with_admission_rows(snapshot, world, provider, budget, |rows| {
                consume(rows).map_err(WorldStateSnapshotError::from)
            })
        })
    }

    /// Publish native custody presence or absence independently of provider admission.
    /// The callback receives only borrowed data from the original certified World cut.
    /// It must retain all allocation charges and must not perform authorization or side effects.
    /// # Errors
    /// Missing owner, private/unbound root, corrupt native history, tail-modified originals,
    /// unavailable or changed certified cut, or exhausted finite allocation bounds.
    pub fn with_native_stream_token_custody_snapshot_v1<T>(
        &self,
        tip: &CommittedBlock,
        provider: iroha_data_model::sorafs::capacity::ProviderId,
        budget: &AllocationBudget,
        consume: impl FnOnce(
            &WorldStateSnapshotV1,
            &AccountId,
            Option<(&Vec<u8>, &Vec<u8>)>,
        ) -> Result<T, String>,
    ) -> Result<T, WorldStateSnapshotError> {
        self.with_native_world_state_snapshot_cut_v1(tip, None, budget, |snapshot, world| {
            let (owner, current) =
                retained_provider::custody_rows(snapshot, world, provider, budget)?;
            consume(snapshot, owner, current).map_err(WorldStateSnapshotError::from)
        })
    }

    /// Exercise the original full-body input in byte and error parity tests only.
    #[cfg(test)]
    pub(crate) fn with_sns_lease_snapshot_reference_for_test<T>(
        &self,
        tip: &CommittedBlock,
        selector: &iroha_data_model::sns::NameSelectorV1,
        budget: &AllocationBudget,
        consume: impl FnOnce(&WorldStateSnapshotV1, &Vec<u8>) -> Result<T, String>,
    ) -> Result<T, WorldStateSnapshotError> {
        self.with_native_sns_lease_publication_v1(tip, selector, budget, consume)
    }

    /// Publish original SNS bytes using a sealed fully verified current-cut projection.
    /// The source's complete transaction graphs have already retired.
    ///
    /// This is data publication only. The independent recipient selects its finality decision,
    /// qualified native schema, expected owner and current lease-validity time.
    /// Obtain the cut through [`crate::sumeragi::certified_chain::read_current_certified_cut`].
    /// # Errors
    /// Private or unbound root, noncanonical selector, absent or tail-modified record, changed
    /// certified cut, unavailable original publication custody, or finite allocation bounds.
    pub fn with_native_sns_lease_cut_v1<T>(
        &self,
        tip: &CurrentCertifiedCut,
        selector: &iroha_data_model::sns::NameSelectorV1,
        budget: &AllocationBudget,
        consume: impl FnOnce(&WorldStateSnapshotV1, &Vec<u8>) -> Result<T, String>,
    ) -> Result<T, WorldStateSnapshotError> {
        if tip.root_scope() != iroha_data_model::block::consensus::SumeragiRootScope::Global {
            return Err("SNS lease projection requires a certified global cut".into());
        }
        self.with_native_sns_lease_publication_v1(tip, selector, budget, consume)
    }

    fn with_native_sns_lease_publication_v1<T>(
        &self,
        tip: &impl SnapshotCut,
        selector: &iroha_data_model::sns::NameSelectorV1,
        budget: &AllocationBudget,
        consume: impl FnOnce(&WorldStateSnapshotV1, &Vec<u8>) -> Result<T, String>,
    ) -> Result<T, WorldStateSnapshotError> {
        use iroha_data_model::{
            block::consensus::SumeragiRootScope,
            sns::{NameSelectorV1, lease::MAX_SNS_LEASE_RECORD_BYTES_V1, record_storage_key},
        };
        if NameSelectorV1::new(selector.suffix_id, &selector.label).map_err(|e| e.to_string())?
            != *selector
        {
            return Err("SNS lease selector is not canonical".into());
        }
        self.with_native_world_state_snapshot_cut_v1(tip, None, budget, |snapshot, world| {
            if crate::sumeragi::lanes::routing::committed_root_scope(world)
                != Some(SumeragiRootScope::Global)
            {
                return Err("SNS lease projection requires the authenticated global root".into());
            }
            let key = record_storage_key(selector);
            let bytes = world
                .smart_contract_state
                .get(&key)
                .ok_or("SNS lease record is absent")?;
            if bytes.is_empty() || bytes.len() > MAX_SNS_LEASE_RECORD_BYTES_V1 {
                return Err("SNS lease original exceeds its finite bound".into());
            }
            require_target(
                snapshot,
                "world.smart_contract_state",
                WorldStateElementKindV1::Table,
                Some(hash_value(&key)?),
                hash_value(bytes)?,
            )?;
            consume(snapshot, bytes).map_err(WorldStateSnapshotError::from)
        })
    }

    /// Borrow two distinct immutable execution record originals at one certified cut.
    /// Missing, oversized, post-result or changed originals refuse publication.
    /// The original native cut owner retains network, root, generation and capacity checks.
    ///
    /// # Errors
    /// Returns an error for identical keys, missing or oversized records, records
    /// that do not match the certified cut, an absent or changed original cut,
    /// State or allocation refusal, snapshot bounds, or a consumer error.
    pub fn with_native_execution_records_snapshot_v1<T>(
        &self,
        tip: &CommittedBlock,
        keys: &[iroha_model_base::state_path::StatePath; 2],
        budget: &AllocationBudget,
        consume: impl FnOnce(&WorldStateSnapshotV1, &Vec<u8>, &Vec<u8>) -> Result<T, String>,
    ) -> Result<T, WorldStateSnapshotError> {
        if keys[0] == keys[1] {
            return Err("World snapshot target keys must differ".into());
        }
        self.with_native_world_state_snapshot_cut_v1(tip, None, budget, |snapshot, world| {
            let first = world
                .smart_contract_state
                .get(&keys[0])
                .ok_or("World snapshot first immutable execution record is absent")?;
            let second = world
                .smart_contract_state
                .get(&keys[1])
                .ok_or("World snapshot second immutable execution record is absent")?;
            if first.len() > 64 * 1024 || second.len() > 64 * 1024 {
                return Err(
                    "World snapshot immutable execution record exceeds its reader bound".into(),
                );
            }
            for (key, value) in [(&keys[0], first), (&keys[1], second)] {
                require_target(
                    snapshot,
                    "world.smart_contract_state",
                    WorldStateElementKindV1::Table,
                    Some(hash_value(key)?),
                    hash_value(value)?,
                )?;
            }
            consume(snapshot, first, second).map_err(WorldStateSnapshotError::from)
        })
    }

    /// Borrow wrapper execution originals and, for a cancellation, its exact target original
    /// from the same certified cut. All originals remain untrusted publication data.
    ///
    /// # Errors
    /// Returns an error for identical wrapper keys, absent required records,
    /// empty, oversized or uncertified originals, malformed or noncanonical terminal records, or a
    /// cancellation target that aliases a wrapper key. Also propagates cut,
    /// State acquisition, allocation, snapshot bounds and consumer errors.
    pub fn with_native_multisig_execution_snapshot_v1<T>(
        &self,
        tip: &CommittedBlock,
        keys: &[iroha_model_base::state_path::StatePath; 2],
        budget: &AllocationBudget,
        consume: impl FnOnce(
            &WorldStateSnapshotV1,
            Option<&Vec<u8>>,
            &Vec<u8>,
            Option<&Vec<u8>>,
        ) -> Result<T, String>,
    ) -> Result<T, WorldStateSnapshotError> {
        self.with_native_multisig_execution_snapshot_with_reference_v1(
            tip, keys, budget, None, consume,
        )
    }

    /// Publish the same complete certified cut with optional precomputed World arithmetic.
    ///
    /// # Errors
    /// Propagates the original tip, state, acquisition, allocation and consumer checks.
    pub fn with_native_multisig_execution_snapshot_with_reference_v1<T>(
        &self,
        tip: &CommittedBlock,
        keys: &[iroha_model_base::state_path::StatePath; 2],
        budget: &AllocationBudget,
        reference: Option<&WorldStateRootReferenceV1>,
        consume: impl FnOnce(
            &WorldStateSnapshotV1,
            Option<&Vec<u8>>,
            &Vec<u8>,
            Option<&Vec<u8>>,
        ) -> Result<T, String>,
    ) -> Result<T, WorldStateSnapshotError> {
        use crate::smartcontracts::isi::multisig::multisig_proposal_terminal_execution_state_key;
        use iroha_executor_data_model::isi::multisig::MultisigProposalTerminalStatus;
        if keys[0] == keys[1] {
            return Err("World snapshot target keys must differ".into());
        }
        self.with_native_world_state_snapshot_cut_with_reference_v1(
            tip,
            None,
            budget,
            reference,
            |snapshot, world| {
                let _decode_scratch = budget.try_reserve_bytes(512 * 1024)?;
                let original =
                    |key: &iroha_model_base::state_path::StatePath| -> Result<&Vec<u8>, String> {
                        let bytes = world
                            .smart_contract_state
                            .get(key)
                            .ok_or("immutable multisig execution record is absent")?;
                        if bytes.is_empty() || bytes.len() > 64 * 1024 {
                            return Err("multisig execution original exceeds bound".into());
                        }
                        require_target(
                            snapshot,
                            "world.smart_contract_state",
                            WorldStateElementKindV1::Table,
                            Some(hash_value(key)?),
                            hash_value(bytes)?,
                        )?;
                        Ok(bytes)
                    };
                let outcome = world
                    .smart_contract_state
                    .get(&keys[0])
                    .map(|_| original(&keys[0]))
                    .transpose()?;
                let terminal = original(&keys[1])?;
                let execution = multisig_terminal_record(terminal)?;
                let target = if execution.terminal.status
                    == MultisigProposalTerminalStatus::Finalized
                    && let [inner] = execution.terminal.proposal.instructions.as_slice()
                    && let Some(cancel) = multisig_cancellation(inner)?
                {
                    let key = multisig_proposal_terminal_execution_state_key(
                        execution.terminal_entrypoint_hash,
                        &cancel.account,
                        &cancel.proposal_id,
                    );
                    if keys.contains(&key) {
                        return Err("cancellation target equals wrapper record".into());
                    }
                    Some(original(&key)?)
                } else {
                    None
                };
                consume(snapshot, outcome, terminal, target).map_err(WorldStateSnapshotError::from)
            },
        )
    }

    /// Publish complete canonical alias bindings and smart-contract key originals
    /// to a currently registered native ledger-wide reader at one certified cut.
    ///
    /// The signed HTTP corridor must authenticate `authority` independently.
    /// This method requires its exact existing `CanReadCertifiedOriginals` or
    /// `CanReadAllLedgerData` token under
    /// the same locked World overlay, including directly held or assigned-role
    /// permissions. It never grants or delegates either capability.
    /// All canonical binding values and all smart-contract keys must match the
    /// reconstructed certified snapshot. Only dataspace SNS values are exposed;
    /// unrelated smart-contract values remain withheld. Callback storage and all
    /// snapshot entries are charged to the caller's original finite operation pool.
    ///
    /// # Errors
    /// Absent or revoked read root, uncertified/changed cut, incomplete originals,
    /// post-result changed originals, finite allocation or canonical wire bounds.
    pub fn with_native_resource_names_snapshot_v1<T>(
        &self,
        tip: &CommittedBlock,
        authority: &AccountId,
        budget: &AllocationBudget,
        consume: impl FnOnce(
            &WorldStateSnapshotV1,
            &[(&AssetDefinitionId, &AssetDefinitionAliasBindingRecord)],
            &[&iroha_model_base::state_path::StatePath],
            &[(&iroha_model_base::state_path::StatePath, &Vec<u8>)],
        ) -> Result<T, String>,
    ) -> Result<T, WorldStateSnapshotError> {
        self.with_native_world_state_snapshot_cut_v1(
            tip,
            Some(authority),
            budget,
            |snapshot, world| with_names_originals(snapshot, world, budget, consume),
        )
    }

    /// Capture a real executed fee row at its complete certified cut for component tests.
    /// The production surface remains unchanged: this owner never fabricates a row, root,
    /// read permission or finality decision, and the callback must retain its finite charges.
    #[cfg(test)]
    pub(crate) fn with_native_kagemusha_fee_snapshot_for_testing<T>(
        &self,
        tip: &CommittedBlock,
        scheme: [u8; 32],
        payout: &iroha_data_model::kagemusha::KagemushaWalletPayoutRecordV1,
        budget: &AllocationBudget,
        consume: impl FnOnce(&WorldStateSnapshotV1) -> Result<T, String>,
    ) -> Result<T, WorldStateSnapshotError> {
        use iroha_data_model::{
            block::consensus::SumeragiRootScope, kagemusha::KagemushaWalletPayoutKeyV1,
        };
        if tip.height() < 2
            || tip.root_scope() != SumeragiRootScope::Global
            || !matches!(payout.key, KagemushaWalletPayoutKeyV1::Fee(_))
            || payout.amount == 0
            || payout.source == [0; 32]
            || payout.transaction == [0; 32]
        {
            return Err("Fee snapshot requires an actual successor Global payout".into());
        }
        self.with_native_world_state_snapshot_cut_v1(tip, None, budget, |snapshot, world| {
            let key = payout.key.ledger_key(scheme);
            let bytes = world
                .kagemusha_wallet_ledger()
                .get(&key)
                .ok_or("Fee snapshot payout row is absent")?;
            let _row_charge = budget
                .try_reserve_bytes(4096)
                .map_err(|error| error.to_string())?;
            let expected = norito::to_bytes(payout).map_err(|error| error.to_string())?;
            if expected.len() > 4096 {
                return Err("Fee snapshot payout frame exceeds test bound".into());
            }
            if bytes != &expected {
                return Err("Fee snapshot differs from exact executed payout".into());
            }
            require_target(
                snapshot,
                "world.kagemusha_wallet_ledger",
                WorldStateElementKindV1::Table,
                Some(hash_value(&key)?),
                hash_value(bytes)?,
            )?;
            consume(snapshot).map_err(WorldStateSnapshotError::from)
        })
    }

    /// Inspect the complete original LtHash World at a certified fixture block.
    #[cfg(test)]
    pub(crate) fn with_world_snapshot_for_testing<T>(
        &self,
        tip: &CommittedBlock,
        consume: impl FnOnce(&WorldStateSnapshotV1, &WorldBlock<'_>) -> T,
    ) -> Result<T, WorldStateSnapshotError> {
        self.with_native_world_state_snapshot_cut_v1(
            tip,
            None,
            &self.ivm_execution_budget(),
            |snapshot, world| Ok(consume(snapshot, world)),
        )
    }

    fn with_native_world_state_snapshot_cut_v1<T>(
        &self,
        tip: &impl SnapshotCut,
        read_authority: Option<&AccountId>,
        budget: &AllocationBudget,
        consume: impl FnOnce(
            &WorldStateSnapshotV1,
            &WorldBlock<'_>,
        ) -> Result<T, WorldStateSnapshotError>,
    ) -> Result<T, WorldStateSnapshotError> {
        self.with_native_world_state_snapshot_cut_with_reference_v1(
            tip,
            read_authority,
            budget,
            None,
            consume,
        )
    }

    fn with_native_world_state_snapshot_cut_with_reference_v1<T>(
        &self,
        tip: &impl SnapshotCut,
        read_authority: Option<&AccountId>,
        budget: &AllocationBudget,
        reference: Option<&WorldStateRootReferenceV1>,
        consume: impl FnOnce(
            &WorldStateSnapshotV1,
            &WorldBlock<'_>,
        ) -> Result<T, WorldStateSnapshotError>,
    ) -> Result<T, WorldStateSnapshotError> {
        let publication_release = self.view_publication_release();
        let generation = self.state_view_generation();
        if !generation.is_multiple_of(2) {
            return Err(StateViewError::Busy(publication_release).into());
        }
        if tip.network() != *self.network_id_ref() {
            return Err("World snapshot native tip belongs to another network".into());
        }
        #[cfg(test)]
        run_snapshot_before_first_view_hook();
        let generation = {
            let view = self.try_view_once()?;
            require_cut(&view, tip)?;
            // Bind capture to the original coherent view, not the preliminary
            // contention observation made before a legitimate publication.
            view.publication_generation
        };
        let cut = self.native_world_cut.lock().as_ref().cloned()
            .ok_or("World snapshot has no original certified pre-tail capture; restored state requires native replay")?;
        if cut.generation != generation
            || cut.tip.height() != tip.height()
            || cut.tip.iroha_hash() != tip.block_hash()
            || cut.tip.core_hash() != tip.core_hash()
            || cut.tip.result() != tip.result()
            || cut.tip.creation_time_ms() != tip.block_time_ms()
            || tip.world_state_root() != cut.root
        {
            // A real commit may publish between the first view and this capture.
            // Only the current original native publication can establish that race.
            // Missing captures and same-height source corruption remain terminal.
            return Err(capture_mismatch_error(|| {
                let view = self.try_view_once()?;
                require_cut(&view, tip)
            }));
        }
        // Keep acquisition, verification and destruction of the entire World
        // in Core. A generic response writer here would otherwise instantiate
        // every table's block cleanup in each downstream consumer.
        let mut consume = Some(consume);
        let mut result = None;
        self.visit_world_snapshot(
            &cut,
            read_authority,
            budget,
            reference,
            &mut |snapshot, world| {
                let consume = consume.take().ok_or("repeated World snapshot visit")?;
                result = Some(consume(snapshot, world));
                Ok(())
            },
        )?;
        let result = result.ok_or("missing World snapshot visit")?;
        finish_snapshot_result(result, || {
            let view = self.try_view_once()?;
            require_cut(&view, tip)?;
            if !is_stable_state_view_generation(generation, view.publication_generation) {
                return Err("World snapshot publication generation changed".into());
            }
            Ok(())
        })
    }

    fn visit_world_snapshot(
        &self,
        cut: &CutCapsule,
        read_authority: Option<&AccountId>,
        budget: &AllocationBudget,
        reference: Option<&WorldStateRootReferenceV1>,
        visit: &mut dyn FnMut(
            &WorldStateSnapshotV1,
            &WorldBlock<'_>,
        ) -> Result<(), WorldStateSnapshotError>,
    ) -> Result<(), WorldStateSnapshotError> {
        // Storage controls belong to the State's original execution pool. The
        // caller's separate budget still funds snapshot and response material.
        // State::block would also initialize height-bound execution state.
        let execution_budget = self.ivm_execution_budget();
        let world = self
            .world
            .try_block(&execution_budget)
            .map_err(WorldStateSnapshotError::Acquisition)?;
        let expected = world.state_accumulator.get();
        if expected.root(world.runtime_selection.get())? != cut.applied_root
            || expected.entries() != cut.applied_entries
        {
            return Err("World snapshot acquired another complete applied World".into());
        }
        if let Some(authority) = read_authority {
            require_names_read_authority(&world, authority)?;
        }
        let captured = capture(&world, expected, budget)?;
        let certified = reconstruct_with_reference(&captured, cut, budget, reference)?;
        visit(&certified.snapshot, &world)
    }
}

// One-shot thread-local scheduling seam for the original read boundary only.
// Tests publish a genuine certified suffix; no view, result or certificate is forged here.
#[cfg(test)]
std::thread_local! {
    static SNAPSHOT_BEFORE_FIRST_VIEW: std::cell::RefCell<Option<Box<dyn FnOnce()>>> =
        const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
fn run_snapshot_before_first_view_hook() {
    let hook = SNAPSHOT_BEFORE_FIRST_VIEW.with(|slot| slot.borrow_mut().take());
    if let Some(hook) = hook {
        hook();
    }
}

fn capture_mismatch_error(
    recheck: impl FnOnce() -> Result<(), WorldStateSnapshotError>,
) -> WorldStateSnapshotError {
    match recheck() {
        Err(error @ WorldStateSnapshotError::CutChanged { .. }) => error,
        // A refused reacquisition cannot prove a causal new cut. Preserve the
        // already observed mismatch rather than masking it with later capacity.
        _ => "World snapshot original journal belongs to another certified generation".into(),
    }
}

fn finish_snapshot_result<T>(
    result: Result<T, WorldStateSnapshotError>,
    recheck: impl FnOnce() -> Result<(), WorldStateSnapshotError>,
) -> Result<T, WorldStateSnapshotError> {
    // Once a producer rejected the original content, later local publication
    // progress cannot turn that terminal verdict into retryable acquisition.
    let result = result?;
    recheck()?;
    Ok(result)
}

#[cfg(test)]
mod cut_observation_tests {
    use super::*;
    use crate::state::World;
    use crate::sumeragi::test_chain::{CertifiedTestChain, TestChainConfig};

    #[test]
    fn capture_mismatch_requires_a_completed_causal_cut_recheck() {
        let rejected = capture_mismatch_error(|| Err(StateViewError::Changed.into()));
        assert!(matches!(rejected, WorldStateSnapshotError::Invalid(_)));
        let unchanged = capture_mismatch_error(|| Ok(()));
        assert!(matches!(unchanged, WorldStateSnapshotError::Invalid(_)));
        let changed = capture_mismatch_error(|| {
            Err(WorldStateSnapshotError::CutChanged {
                requested_height: 2,
                observed_height: 3,
            })
        });
        assert!(matches!(
            changed,
            WorldStateSnapshotError::CutChanged {
                requested_height: 2,
                observed_height: 3
            }
        ));
    }
    #[test]
    fn snapshot_height_observation_rejects_invalid_publication_and_allows_genesis_lag() {
        let chain = CertifiedTestChain::start(TestChainConfig::new(World::new(), 1_000)).unwrap();
        let view = chain.state().view();
        let native = view.native_execution_tip();
        assert_eq!(view.native_world_snapshot_height_v1().unwrap(), 1);
        for result in [
            stable_native_height(1, view.latest_block_hash(), None),
            stable_native_height(2, view.latest_block_hash(), native),
            stable_native_height(1, None, native),
        ] {
            assert!(matches!(result, Err(WorldStateSnapshotError::Invalid(_))));
        }
    }

    #[test]
    fn original_typed_consumer_refusal_wins_without_rechecking_a_later_cut() {
        let request = AllocationBudget::new(1024);
        let occupied = request.try_reserve_bytes(1024).unwrap();
        let original = request.try_reserve_bytes(1).unwrap_err();
        let result = finish_snapshot_result::<()>(
            Err(WorldStateSnapshotError::Allocation(original.clone())),
            || panic!("a rejected producer must not reacquire or replace its cause"),
        );
        assert!(
            matches!(result, Err(WorldStateSnapshotError::Allocation(actual)) if actual == original)
        );
        drop(occupied);
        assert_eq!(request.reserved_bytes(), 0);
    }

    #[test]
    fn original_projection_codec_failure_wins_before_any_cut_recheck() {
        let original =
            norito::core::classify_decode_attempt(|| norito::decode_canonical::<u64>(&[]))
                .unwrap_err();
        assert_eq!(
            original.kind(),
            norito::core::DecodeAttemptErrorKind::Invalid
        );
        let result =
            finish_snapshot_result::<()>(Err(WorldStateSnapshotError::Encoding(original)), || {
                panic!("a failed original encoder must not reacquire the cut")
            });
        assert!(
            matches!(result, Err(WorldStateSnapshotError::Encoding(cause))
            if cause.kind() == norito::core::DecodeAttemptErrorKind::Invalid)
        );
    }

    #[test]
    fn original_snapshot_rejection_cannot_be_replaced_by_later_cut_change() {
        let error = finish_snapshot_result::<()>(
            Err("original permission binding rejected".into()),
            || {
                Err(WorldStateSnapshotError::CutChanged {
                    requested_height: 2,
                    observed_height: 3,
                })
            },
        )
        .unwrap_err();
        assert!(
            matches!(error, WorldStateSnapshotError::Invalid(message) if message == "original permission binding rejected")
        );
    }

    #[test]
    fn snapshot_stale_height_is_typed_only_after_original_native_validation() {
        let config = TestChainConfig::new(World::new(), 1_000);
        let signer = config.genesis_key.clone();
        let mut chain = CertifiedTestChain::start(config).unwrap();
        for (height, time) in [(2, 2_000), (3, 3_000)] {
            let tx = chain.sign(
                &signer,
                [iroha_data_model::isi::Log::new(
                    iroha_logger::Level::INFO,
                    format!("explicit snapshot cut test work {height}"),
                )
                .into()],
                time - 1,
            );
            assert_eq!(chain.commit_at(time, vec![tx]), vec![true]);
        }
        let original = chain.committed(2);
        let view = chain.state().view();
        let error: WorldStateSnapshotError = require_cut(&view, &original).unwrap_err();
        assert!(matches!(
            error,
            WorldStateSnapshotError::CutChanged {
                requested_height: 2,
                observed_height: 3
            }
        ));
        require_cut(&view, &chain.committed(3)).unwrap();
    }
}

type StreamTokenOriginals<'a> = (&'a Vec<u8>, &'a Vec<u8>);

fn stream_token_originals<'a>(
    snapshot: &WorldStateSnapshotV1,
    world: &'a impl WorldReadOnly,
    provider: iroha_data_model::sorafs::capacity::ProviderId,
    budget: &AllocationBudget,
) -> Result<Option<StreamTokenOriginals<'a>>, String> {
    use crate::query::stream_token_custody::{head_key, height_key, read_active, record_key};
    // Current/predecessor controls, enrollment and key-first-use validation have
    // at most eight concurrent 256 KiB bounded decode/encode workspaces.
    let _scratch = budget
        .try_reserve_bytes(2 * 1024 * 1024)
        .map_err(|error| error.to_string())?;
    let Some(active) = read_active(world, provider).map_err(|e| e.to_string())? else {
        return Ok(None);
    };
    let original = |key: StatePath| -> Result<&'a Vec<u8>, String> {
        let bytes = world
            .smart_contract_state()
            .get(&key)
            .ok_or("World snapshot token custody original is absent")?;
        require_target(
            snapshot,
            "world.smart_contract_state",
            WorldStateElementKindV1::Table,
            Some(hash_value(&key)?),
            hash_value(bytes)?,
        )?;
        Ok(bytes)
    };
    let head = original(head_key(provider))?;
    let record = original(record_key(provider, active.index.revision))?;
    original(height_key(
        provider,
        active.index.height,
        active.index.ordinal,
    ))?;
    Ok(Some((head, record)))
}
#[path = "world_state_snapshot/authority_originals.rs"]
mod authority_originals;

#[cfg(test)]
#[path = "world_state_snapshot_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "world_state_snapshot_multisig_tests.rs"]
mod multisig_tests;
