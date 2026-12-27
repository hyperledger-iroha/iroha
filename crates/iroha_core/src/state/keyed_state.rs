//! Complete keyed State versions retained by the original execution/publication owner.
//!
//! A decoded snapshot carries no version. Its published State becomes one only when node
//! preparation rebuilds the complete selected schema from the restored State and that root
//! equals the parent State root its certified successor binds (`specs/sumeragi.md` §16.5,
//! E56). The pre-tail execution of the restored height is never reproduced, so that height
//! serves no row proof.

#[cfg(test)]
mod carrier_transition_tests;
mod game_session_retention;
mod recovery;

pub use game_session_retention::GameSessionProofRetentionV1;

use super::*;
use crate::{
    runtime,
    state::authority_registry::keyed_commitment::selected_schema::{
        SelectedSchemaCache, SelectedSchemaHandle, SelectedStateSchema,
    },
    sumeragi::certified_chain::CommittedBlock,
};
use iroha_data_model::sumeragi_finality::{
    KeyedStateRowV1, KeyedStateRowsV1, MAX_STATE_PROOF_ROWS_V1, MAX_STATE_ROWS_FRAME_BYTES_V1,
    keyed_state::{KeyedStateTreeV1, StateKeyV1},
};

/// The exact post-execution State and the post-publication State can differ.
/// The former serves reads. The latter is the next execution's predecessor.
#[derive(Clone)]
pub(super) struct KeyedCut {
    pub tip: NativeExecutionTip,
    /// `X_h`. Absent only for a published State authenticated from a snapshot: restoration
    /// rebuilds `P_h` and never the pre-tail execution it followed.
    pub execution: Option<KeyedStateTreeV1>,
    pub published: KeyedStateTreeV1,
    pub schema: SelectedSchemaHandle,
    /// Session table selected by this original execution. A restored cut serves no proofs.
    replay_sessions: bool,
    /// Optional local export hints only. Never used for State roots or validation.
    public_stock: Option<Arc<game_session_retention::PublicStockTouches>>,
}

/// What a decoded snapshot claims under the keyed profile: the complete State published at
/// `tip` has the parent State root that the certified successor of `tip` binds. The native
/// tip restore authenticated `tip` and read `certified` from the verified prefix; the State
/// itself stays a claim until [`State::authenticate_restored_keyed_state`] discharges it.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct RestoredKeyedClaim {
    pub tip: NativeExecutionTip,
    pub certified: KeyedStateRoot,
}

/// The previous published version supplies a replacement block's parent. Persistent
/// nodes are shared; the retained interval is independent of the request path.
#[derive(Default)]
pub(super) struct KeyedVersions {
    current: Option<KeyedCut>,
    previous: Option<KeyedCut>,
    /// Local publication notices only. Neither the sender nor its queue owns a State root.
    retention: std::sync::Weak<game_session_retention::Registration>,
    /// Undischarged snapshot claim. While it is present the State has no version at its tip,
    /// so no block executes on it and no row proof is served.
    restored: Option<RestoredKeyedClaim>,
}
impl KeyedVersions {
    /// Record the claim of a State decoded from a snapshot. It grants nothing by itself.
    pub(super) fn claim_restored(&mut self, claim: RestoredKeyedClaim) {
        *self = Self {
            current: None,
            previous: None,
            retention: std::sync::Weak::new(),
            restored: Some(claim),
        };
    }
    pub(super) fn restored_claim(&self) -> Option<RestoredKeyedClaim> {
        self.restored
    }
    pub(super) fn published_at(&self, tip: NativeExecutionTip) -> Option<&KeyedCut> {
        self.current
            .iter()
            .chain(&self.previous)
            .find(|cut| cut.tip == tip)
    }
    pub(super) fn install(&mut self, current: Option<KeyedCut>) -> Self {
        let mut retired = std::mem::take(self);
        self.retention = retired.retention.clone();
        if let Some(next) = current {
            self.previous = if retired
                .current
                .as_ref()
                .is_some_and(|cut| cut.tip.height().checked_add(1) == Some(next.tip.height()))
            {
                retired.current.take()
            } else if retired
                .previous
                .as_ref()
                .is_some_and(|cut| cut.tip.height().checked_add(1) == Some(next.tip.height()))
            {
                retired.previous.take()
            } else {
                None
            };
            self.current = Some(next);
        }
        retired
    }
}

pub(crate) fn schema_for(
    selection: &iroha_data_model::runtime::definition::RootSelectionV1,
) -> Result<Arc<SelectedStateSchema>, String> {
    static CACHE: SelectedSchemaCache = SelectedSchemaCache::new();
    if !runtime::keyed_state::selected(selection) {
        return Err("execution does not select the keyed State commitment".into());
    }
    let catalog = runtime::release_catalog().map_err(|e| e.to_string())?;
    if !catalog
        .keyed_storage
        .iter()
        .all(|id| selection.installed_storage.binary_search(id).is_ok())
    {
        return Err("keyed profile requires every State-level storage owner".into());
    }
    CACHE.get(catalog, selection)
}

fn schema_for_world(
    world: &impl WorldReadOnly,
    budget: &iroha_allocation::AllocationBudget,
    prior: Option<&SelectedSchemaHandle>,
) -> Result<SelectedSchemaHandle, CutError> {
    use crate::execution_attempt::ExecutionAttemptError;
    let selection = world.runtime_selection();
    let catalog =
        runtime::release_catalog().map_err(|error| CutError::Invalid(error.to_string()))?;
    let refusal = |error| match error {
        ExecutionAttemptError::Rejected(error) => CutError::Invalid(error),
        ExecutionAttemptError::Deferred(original) => CutError::Deferred(original),
    };
    if selection.commitment_profile != iroha_data_model::runtime::carrier::keyed::profile_id() {
        return SelectedStateSchema::resolve_native_funded(catalog, selection, budget, prior)
            .map_err(refusal);
    }
    let profile = catalog
        .generic_carriers
        .ok_or_else(|| CutError::Invalid("carrier profile has no source owner".into()))?;
    if selection.kernel != profile.kernel
        || !catalog
            .keyed_storage
            .iter()
            .all(|id| selection.installed_storage.binary_search(id).is_ok())
    {
        return Err(CutError::Invalid(
            "carrier keyed profile requires its exact kernel and every State-level owner".into(),
        ));
    }
    let published = runtime::change_set::PublishedDefinitions(world.runtime_definitions());
    SelectedStateSchema::resolve_carrier_funded(catalog, selection, &published, budget)
        .map_err(refusal)
}

/// A response retaining the producer's original memory reservation until encoding finishes.
pub struct FundedKeyedStateRows {
    rows: KeyedStateRowsV1,
    _reservations: Vec<iroha_allocation::AllocationReservation>,
}
impl std::ops::Deref for FundedKeyedStateRows {
    type Target = KeyedStateRowsV1;
    fn deref(&self) -> &Self::Target {
        &self.rows
    }
}

impl State {
    /// Return originals for the requested keys and witnesses against a single certified
    /// post-execution State. The caller owns authorization and retains the bounded working
    /// set through encoding. A missing native version cannot grant presence or absence.
    ///
    /// # Errors
    /// The proof is not available for this profile or height, the certified block differs
    /// from the original publication, the keys are malformed, or capacity is exhausted.
    pub fn keyed_state_rows(
        &self,
        tip: &CommittedBlock,
        selectors: &[(String, Vec<u8>)],
        budget: &iroha_allocation::AllocationBudget,
    ) -> Result<FundedKeyedStateRows, String> {
        use iroha_data_model::block::consensus::SumeragiRootScope;
        if tip.height() < 2
            || tip.root_scope() != SumeragiRootScope::Global
            || selectors.is_empty()
            || selectors.len() > MAX_STATE_PROOF_ROWS_V1
            || selectors.windows(2).any(|pair| pair[0] >= pair[1])
        {
            return Err("invalid certified State row selection".into());
        }
        let view = self.try_view_once().map_err(|error| error.to_string())?;
        let native = view
            .native_execution_tip()
            .ok_or("no native State publication")?;
        let certified_block_hash = tip.block_hash();
        if native.height() != tip.height()
            || native.iroha_hash() != certified_block_hash
            || native.core_hash() != tip.core_hash()
            || native.result() != tip.result()
            || view.latest_block_hash() != Some(certified_block_hash)
            || *view.network_id() != tip.commitment().schedule.current.network_id
            || !runtime::keyed_state::selected(view.world().runtime_selection())
        {
            return Err(
                "requested execution differs from the current keyed State publication".into(),
            );
        }
        let cut = self
            .keyed_versions
            .lock()
            .published_at(native)
            .cloned()
            .ok_or("no original keyed version for the certified execution")?;
        drop(view);
        // A height authenticated from a snapshot has its published State only.
        let execution = cut
            .execution
            .as_ref()
            .ok_or("no original keyed execution for a State restored at this height")?;
        if &execution.root() != tip.commitment().execution.world_state_root.as_ref() {
            return Err("keyed version differs from the certified execution".into());
        }
        cut.prove_rows(selectors, budget)
    }
}

impl KeyedCut {
    /// Use only the original execution. Local exports await independent
    /// verification of this exact block and root before use by any signer.
    fn prove_rows(
        &self,
        selectors: &[(String, Vec<u8>)],
        budget: &iroha_allocation::AllocationBudget,
    ) -> Result<FundedKeyedStateRows, String> {
        use iroha_data_model::sumeragi_finality::{
            MAX_STATE_PROOF_KEY_BYTES_V1, MAX_STATE_PROOF_TABLE_BYTES_V1,
        };
        let execution = self
            .execution
            .as_ref()
            .ok_or("no original keyed execution")?;
        if execution.schema_digest() != self.schema.digest {
            return Err("keyed version differs from the selected schema".into());
        }
        let headers = budget
            .try_reserve_bytes(
                selectors.len()
                    * (std::mem::size_of::<KeyedStateRowV1>()
                        + 2 * std::mem::size_of::<iroha_allocation::AllocationReservation>())
                    + std::mem::size_of::<iroha_allocation::AllocationReservation>(),
            )
            .map_err(|e| e.to_string())?;
        let mut rows = Vec::with_capacity(selectors.len());
        let mut retained = Vec::with_capacity(selectors.len() * 2 + 1);
        retained.push(headers);
        let mut bytes = 0usize;
        for (table, key) in selectors {
            if table.len() > MAX_STATE_PROOF_TABLE_BYTES_V1
                || key.len() > MAX_STATE_PROOF_KEY_BYTES_V1
            {
                return Err("State proof selector exceeds its bound".into());
            }
            self.schema
                .schema
                .check_key(table, key)
                .map_err(|error| error.to_string())?;
            let key_charge = budget
                .try_reserve_bytes(table.len() + key.len())
                .map_err(|e| e.to_string())?;
            let position = StateKeyV1 {
                table: table.clone(),
                key: key.clone(),
            };
            let value = execution.get(&position);
            let size = value
                .map_or(0, <[u8]>::len)
                .checked_add(
                    execution
                        .proof_heap_bytes(&position)
                        .map_err(|e| e.to_string())?,
                )
                .ok_or("State response size overflow")?;
            bytes = bytes
                .checked_add(size)
                .ok_or("State response size overflow")?;
            if bytes > MAX_STATE_ROWS_FRAME_BYTES_V1 {
                return Err("State response exceeds its bound".into());
            }
            retained.push(key_charge);
            retained.push(budget.try_reserve_bytes(size).map_err(|e| e.to_string())?);
            let witness = execution
                .prove(&position)
                .map_err(|error| error.to_string())?;
            rows.push(KeyedStateRowV1 {
                position,
                value: value.map(<[u8]>::to_vec),
                witness,
            });
        }
        Ok(FundedKeyedStateRows {
            rows: KeyedStateRowsV1 {
                height: self.tip.height(),
                block_hash: self.tip.iroha_hash(),
                schema_hash: self.schema.digest,
                rows,
            },
            _reservations: retained,
        })
    }
}

use crate::state::authority_registry::original_stream::{
    CaptureError, KeyedCaptureError, capture_keyed_image,
};
use crate::state::world_projection::world_state_accumulator::world_state_cut::CutError;
use iroha_data_model::sumeragi_finality::{KeyedStateRoot, keyed_state::KeyedStateError};

/// Original sealed execution. This value stays with its overlay across local retry and is
/// published only alongside that overlay's native tip.
pub(super) struct ExecutionVersion {
    /// Storage installation alone does not move readers while the copy is staged.
    replay_sessions: bool,
    schema: SelectedSchemaHandle,
    parent: KeyedStateRoot,
    tree: KeyedStateTreeV1,
}

impl ExecutionVersion {
    fn transition(
        &self,
        events: &[iroha_data_model::events::EventBox],
        pool: Option<&rayon::ThreadPool>,
    ) -> Result<crate::sumeragi::commitment::WorldStateTransition, CutError> {
        Ok(crate::sumeragi::commitment::WorldStateTransition {
            parent_world_state_root: self.parent,
            world_state_root: self.tree.root().into(),
            event_commitment: crate::sumeragi::commitment::event_commitment_on_pool(events, pool)
                .map_err(|error| CutError::Invalid(error.to_string()))?,
        })
    }
}

fn capture_error(error: KeyedCaptureError) -> CutError {
    match error {
        KeyedCaptureError::Deferred(original) => CutError::Deferred(original),
        KeyedCaptureError::Codec(original) => {
            match crate::execution_attempt::canonical_decode_attempt_error(original, |error| {
                error.to_string()
            }) {
                crate::execution_attempt::ExecutionAttemptError::Rejected(error) => {
                    CutError::Invalid(error)
                }
                crate::execution_attempt::ExecutionAttemptError::Deferred(original) => {
                    CutError::Deferred(original)
                }
            }
        }
        KeyedCaptureError::Tree(KeyedStateError::Admission(original)) => original.into(),
        KeyedCaptureError::Tree(KeyedStateError::Buffer(original))
        | KeyedCaptureError::Source(CaptureError::Allocation(original)) => original.into(),
        KeyedCaptureError::Tree(KeyedStateError::Allocator(original)) => {
            CutError::Deferred(iroha_allocation::AllocatorRefusal::from(original).into())
        }
        KeyedCaptureError::Source(CaptureError::PayloadLimit | CaptureError::CountLimit) => {
            CutError::Deferred(ivm::error::ExecutionDeferral::ActiveMemoryCapacity.into())
        }
        other => CutError::Invalid(other.to_string()),
    }
}

impl StateBlockFields<'_> {
    fn keyed_predecessor(&self) -> Result<Option<KeyedCut>, CutError> {
        if self._curr_block.is_genesis()
            || !runtime::keyed_state::selected(self.world.runtime_selection.get_before_block())
        {
            return Ok(None);
        }
        let tip = self
            .native_execution_tip
            .get_before_block()
            .ok_or_else(|| CutError::Invalid("keyed predecessor has no native tip".into()))?;
        if Some(tip.iroha_hash()) != self._curr_block.prev_block_hash()
            || tip.height().checked_add(1) != Some(self._curr_block.height().get())
        {
            return Err(CutError::Invalid(
                "keyed predecessor does not match the extending block".into(),
            ));
        }
        let cut = self
            .state_ref
            .keyed_versions
            .lock()
            .published_at(tip)
            .cloned()
            .ok_or_else(|| {
                CutError::Invalid("keyed predecessor must be rebuilt by native replay".into())
            })?;
        Ok(Some(cut))
    }

    fn keyed_execution(&self) -> Result<ExecutionVersion, CutError> {
        self.keyed_execution_for(None)
    }

    fn keyed_execution_for(
        &self,
        genesis: Option<&crate::block::AuthenticatedGenesisTransaction>,
    ) -> Result<ExecutionVersion, CutError> {
        let predecessor = self.keyed_predecessor()?;
        let schema = schema_for_world(
            &self.world,
            &self.state_ref.ivm_execution_budget(),
            predecessor.as_ref().map(|cut| &cut.schema),
        )?;
        let parent = if let Some(cut) = &predecessor {
            cut.published.root().into()
        } else if self._curr_block.is_genesis() {
            // The authenticated founding selection is installed on the pristine overlay.
            // Its parent is the empty tree under that schema, even if the unpublished
            // World began with the default selection.
            KeyedStateTreeV1::new(schema.digest, &self.state_ref.ivm_execution_budget())
                .root()
                .into()
        } else {
            self.world
                .state_accumulator
                .get_before_block()
                .root(self.world.runtime_selection.get_before_block())?
                .into()
        };
        let tree = crate::state::authority_registry::original_stream::capture_execution_image(
            self,
            &schema,
            predecessor.as_ref().map(|cut| &cut.published),
            genesis,
        )
        .map_err(capture_error)?;
        Ok(ExecutionVersion {
            replay_sessions: runtime::stock_replay::selected(self.world.runtime_selection.get()),
            parent,
            tree,
            schema,
        })
    }

    pub(super) fn prepare_published_keyed_cut(
        &self,
        execution: &ExecutionVersion,
    ) -> Result<KeyedCut, CutError> {
        let tip = self
            .native_execution_tip
            .get()
            .ok_or_else(|| CutError::Invalid("keyed publication has no native tip".into()))?;
        if tip.height() != self._curr_block.height().get()
            || tip.iroha_hash() != self._curr_block.hash()
        {
            return Err(CutError::Invalid(
                "keyed publication differs from its execution header".into(),
            ));
        }
        let schema = schema_for_world(
            &self.world,
            &self.state_ref.ivm_execution_budget(),
            Some(&execution.schema),
        )?;
        if execution.schema.digest != schema.digest {
            return Err(CutError::Invalid(
                "keyed schema changed after execution was sealed".into(),
            ));
        }
        let predecessor = self.keyed_predecessor()?;
        let published = capture_keyed_image(
            self,
            &schema,
            predecessor.as_ref().map(|cut| &cut.published),
        )
        .map_err(capture_error)?;
        Ok(KeyedCut {
            tip,
            published,
            execution: Some(execution.tree.clone()),
            schema,
            replay_sessions: execution.replay_sessions,
            public_stock: if execution.replay_sessions {
                self.public_stock_touches(tip)
            } else {
                None
            },
        })
    }
}

impl StateBlock<'_> {
    pub(in crate::state) fn project_keyed_state_transition(
        &self,
    ) -> Result<crate::sumeragi::commitment::WorldStateTransition, CutError> {
        self.project_receipt_transition(None)
    }

    /// A receipt may observe the authenticated, still executing genesis
    /// prefix. This read-only projection never installs a sealed version.
    pub(in crate::state) fn project_receipt_transition(
        &self,
        genesis: Option<&crate::block::AuthenticatedGenesisTransaction>,
    ) -> Result<crate::sumeragi::commitment::WorldStateTransition, CutError> {
        let pool = self.state_ref.pipeline_parallelism().pool();
        if let Some(cut) = &self.keyed_execution {
            return cut.transition(&self.world.external_event_buf, pool.as_deref());
        }
        self.fields
            .as_ref()
            .expect("original executing block")
            .keyed_execution_for(genesis)?
            .transition(&self.world.external_event_buf, pool.as_deref())
    }

    fn check_keyed_execution_policy(&self) -> Result<(), CutError> {
        let fields = self.fields.as_ref().expect("original executing State");
        if let Some(predecessor) = fields.keyed_predecessor()? {
            crate::state::authority_registry::original_stream::verify_keyed_execution_policy(
                fields,
                &predecessor.published,
            )
            .map_err(capture_error)?;
        }
        Ok(())
    }

    pub(super) fn admit_keyed_execution<E: std::fmt::Debug>(
        &self,
    ) -> Result<(), StateBlockStartError<E>> {
        self.check_keyed_execution_policy()
            .map_err(|error| match error {
                CutError::Deferred(reason) => StateBlockStartError::ExecutionDeferred(reason),
                CutError::Invalid(reason) => {
                    StateBlockStartError::Storage(StateStorageAdmissionError::UnsupportedRuntime {
                        height: self._curr_block.height().get(),
                        reason,
                    })
                }
            })
    }

    pub(super) fn admit_keyed_scratch(&self) -> Result<(), MergeLedgerCommitError> {
        self.check_keyed_execution_policy()
            .map_err(|error| match error {
                CutError::Deferred(reason) => MergeLedgerCommitError::ExecutionDeferred(reason),
                CutError::Invalid(reason) => {
                    MergeLedgerCommitError::ExecutionStatePublication(reason)
                }
            })
    }

    pub(crate) fn seal_state_transition(
        &mut self,
    ) -> Result<crate::sumeragi::commitment::WorldStateTransition, CutError> {
        if !runtime::keyed_state::selected(self.world.runtime_selection.get()) {
            return self.world_state_transition().map_err(CutError::Invalid);
        }
        if self.keyed_execution.is_none() {
            self.keyed_execution = Some(
                self.fields
                    .as_ref()
                    .expect("original executing block")
                    .keyed_execution()?,
            );
        }
        self.project_keyed_state_transition()
    }
}
