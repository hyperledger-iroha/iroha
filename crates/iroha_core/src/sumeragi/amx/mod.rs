//! AMX two-phase commit on the global chain (`specs/sumeragi.md` §11).
//!
//! The global chain `G` keeps its AMX state in the World cell `sumeragi_amx`
//! ([`iroha_data_model::sumeragi_amx::SumeragiAmxState`]). Each edit prepares a complete immutable
//! successor under the original execution pool before publishing it. Overlay, undo and reader
//! copies share the old generation until its last owner retires.
//! The executor requires the authenticated global root for all five coordinator
//! instructions, including genesis; a private dataspace bootstrap cannot install this role:
//!
//! - `RegisterAmxDataspaceV1` registers a participant dataspace with a foreign-committee tracker
//!   anchored at an authenticated epoch context of its consensus instance (in genesis, or by an
//!   authority holding `CanSetParameters`);
//! - `BeginAmxV1` records the transaction, participants, height deadline and signed time expiry.
//! - `RelayAmxPreparedV1` verifies a participant's `Prepared` record proof with its tracker; the
//!   first `No` decides `Abort`. Completing the `Yes` votes at height `≤ d` and strictly before
//!   expiry decides `Commit`. Later proofs are ignored.
//! - `ExpireAmxV1` lets a funded carrier obtain an Abort for a due, unresolved obligation.
//! - `RelayAmxHandoffV1` advances a participant's tracker by one epoch;
//! - after every block's transactions, `StateBlock::advance_sumeragi_amx` (the output seal's
//!   finalizer) aborts pending obligations and prunes due entries at the first height `> d`
//!   or ledger time at or above the signed expiry.
//!
//! Every record (`Begin`, `Decision`) is also written into the block's execution witness under
//! its reserved key (`crate::exec_witness::record_write_amx_record`), so the ordinary-write root
//! of the block's certified result `R` commits it and a participant verifies it with a record
//! proof, without any change to `R`'s layout. Instruction writes land in the transaction's
//! witness overlay and roll back with a rejected transaction.
//! The mandatory native context archive persists each original complete write set under its
//! exact carrier. [`amx_record_proof`] authenticates that carrier and its complete write root
//! before constructing a historical record proof, including after deadline pruning and replay.
//!
//! **Participants.** Native private roots use an original-pool charged immutable participant
//! graph and dedicated monetary custody. Signed-genesis installation authenticates the complete
//! canonical global genesis and its real H2 successor through the native prefix verifier;
//! the source frames, derived authority and exact original transfer records remain retained.
//! Prepare and Settle consume the component protocol over a separately funded candidate before
//! protected monetary effects. Host failure retains the original participant for retry.
//! Decoding a snapshot admits memory without granting the unencoded execution capability;
//! authenticated participant restoration currently requires genuine genesis/journal replay.
//! Inherited decoder limits remain typed local refusals through anchors, records and certified
//! proofs. An executing instruction retains that refusal outside its canonical result, including
//! when contract code catches the inner error; a refused attempt cannot publish World effects.
//! Each daemon supervises its signed root with an independent State and mandatory native
//! context archive. Lane instances still share `G`'s State (`specs/sumeragi_lanes.md` §0).
//! Managed bootstrap retains the authenticated G1/H2 source; explicit administrative parent
//! registration retains its original transaction and independently verified native outcome.
//! TODO(S6): qualify that managed lifecycle, complete outbound proof custody and durable
//! validator relaying for pending proofs (§11.4), then qualify native monetary and
//! whole-network commit/abort/deadline/restart behavior across independent root daemons.
//! The resumable AMX reader retains its original carrier, archive descriptor and acquired bytes
//! through local refusal. Its move-only source can outlive the original StateView after the
//! same reader certifies the carrier and pins the archive descriptor. It prepays the complete
//! portable proof graph and tree scratch from
//! the same finite pool; its canonical InstructionBox successor retains those charges through
//! local signed admission, Queue and payload clones. Receiving decoder/envelope custody, other
//! native receipt proof graphs, historical reader internals and durable outbound relay remain
//! distinct open resource and whole-network qualification boundaries.

pub use crate::query::native_receipts::amx_record_proof;

use iroha_data_model::{
    account::AccountId,
    isi::{
        error::InstructionExecutionError as Error,
        sumeragi_amx::{
            BeginAmxV1, ExpireAmxV1, RegisterAmxDataspaceV1, RelayAmxHandoffV1, RelayAmxPreparedV1,
        },
    },
    permission::Permission,
    sumeragi::epoch::ValidatorEpochContextV1,
    sumeragi_amx::{
        AmxDataspaceV1, AmxDecisionV1, AmxError, AmxForeignInstanceV1, AmxOutcomeV1, AmxRecordV1,
        MAX_AMX_DATASPACES,
    },
    sumeragi_finality::MAX_RESULT_PREIMAGE_BYTES,
};
use mv::storage::StorageReadOnly;

use crate::{
    smartcontracts::Execute,
    state::{StateBlock, StateTransaction, WorldReadOnly},
};

/// Retain decoder refusal outside every deterministic instruction/result carrier.
pub(crate) fn amx_error(error: &AmxError, transaction: &mut StateTransaction<'_, '_>) -> Error {
    if let Some(resource) = classified_decode_refusal(error)
        && !cfg!(all(test, sumeragi_core_mutation = "HC19"))
    {
        transaction.arm_local_storage_refusal(crate::state::StateStorageAdmissionError::AmxDecode(
            resource,
        ));
    }
    Error::InvariantViolation(format!("AMX: {error}").into())
}

/// Retain the original captured decoder owner after its scope retires.
/// Sticky State and native graph custody keep its opaque scope identity; copied
/// diagnostic numbers never replace the cause or create a pool release source.
pub(crate) fn classified_decode_refusal(
    error: &AmxError,
) -> Option<norito::core::DecodeLocalRefusal> {
    let AmxError::Resource(original) = error else {
        return None;
    };
    crate::execution_attempt::canonical_decode_deferral(original)?
        .decode_refusal()
        .cloned()
}

/// Preserve the original refusal across coordinator, participant and finalizer boundaries.
#[derive(Debug, thiserror::Error)]
pub(crate) enum AmxWriteError {
    /// Protocol validation or a refusal carrying its original Norito scope.
    #[error(transparent)]
    Record(#[from] AmxError),
    /// The execution pool or allocator refused a candidate or witness allocation.
    #[error(transparent)]
    Graph(#[from] NativeAmxAdmissionError),
}

impl From<crate::runtime::native_amx_capture::Error> for AmxWriteError {
    fn from(error: crate::runtime::native_amx_capture::Error) -> Self {
        use crate::runtime::native_amx_capture::Error as CaptureError;
        match error {
            CaptureError::Graph(original) => Self::Graph(original),
            CaptureError::Amx(original) => Self::Record(original),
            CaptureError::Rejected(error) => Self::Record(AmxError::Encoding(error.to_string())),
        }
    }
}

impl AmxWriteError {
    fn into_instruction(self, tx: &mut StateTransaction<'_, '_>) -> Error {
        match self {
            Self::Record(error) => amx_error(&error, tx),
            Self::Graph(error) => native::graph_error(&error, tx),
        }
    }
}

/// Record `record` as a World write of the executing block.
fn write(
    record: &AmxRecordV1,
    budget: &iroha_allocation::AllocationBudget,
) -> Result<(), AmxWriteError> {
    crate::exec_witness::record_write_amx_record(record, budget)
}

fn project(
    tx: &mut StateTransaction<'_, '_>,
    edit: native::Edit<'_>,
) -> Result<RetainedGlobalAmx, Error> {
    RetainedGlobalAmx::project(
        tx.world.sumeragi_amx(),
        edit,
        tx.pipeline_ivm_prepared_cache.execution_budget(),
    )
    .map_err(|error| native::graph_error(&error, tx))
}

/// Borrow the exact canonical `CanSetParameters` grant, directly or through a role.
/// Constructing a token would allocate JSON under the caller's inherited decoder limit.
fn has_permission(world: &impl WorldReadOnly, authority: &AccountId) -> bool {
    let matches = |permission: &Permission| {
        permission.name() == "CanSetParameters" && permission.payload().get().as_str() == "null"
    };
    world
        .account_permissions_iter(authority)
        .is_ok_and(|permissions| permissions.into_iter().any(matches))
        || world.account_roles_iter(authority).any(|role| {
            world
                .roles()
                .get(role)
                .is_some_and(|role| role.permissions().any(matches))
        })
}

/// Decode a trust anchor: one canonical `ValidatorEpochContextV1` frame within the bound of a
/// result preimage, under the same cumulative limits as the certified results that carry it.
fn decode_anchor(bytes: &[u8]) -> Result<ValidatorEpochContextV1, AmxError> {
    if bytes.is_empty() || bytes.len() > MAX_RESULT_PREIMAGE_BYTES {
        return Err(AmxError::Anchor("the anchor exceeds its bound".into()));
    }
    let canonical = norito::canonical_decode_limits(bytes.len());
    norito::core::classify_decode_attempt(|| {
        norito::decode_canonical_with_limits(
            bytes,
            norito::DecodeLimits::new(
                96,
                MAX_RESULT_PREIMAGE_BYTES,
                canonical.max_total_elements(),
                canonical.max_total_allocated_bytes(),
                32,
            ),
        )
    })
    .map_err(|error| {
        if error.kind() != norito::core::DecodeAttemptErrorKind::Invalid {
            return AmxError::Resource(error);
        }
        AmxError::Anchor(error.to_string())
    })
}

impl Execute for RegisterAmxDataspaceV1 {
    fn execute(
        self,
        authority: &AccountId,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        if !state_transaction._curr_block.is_genesis()
            && !has_permission(&state_transaction.world, authority)
        {
            return Err(amx_error(
                &AmxError::State("registering an AMX dataspace needs genesis or CanSetParameters"),
                state_transaction,
            ));
        }
        let anchor =
            decode_anchor(&self.anchor).map_err(|error| amx_error(&error, state_transaction))?;
        let tracker = AmxForeignInstanceV1::new(
            self.instance,
            anchor,
            iroha_data_model::sumeragi_finality::CertifiedResultScope::NonGlobal,
        )
        .map_err(|error| amx_error(&error, state_transaction))?;
        // The constructor above validated the tracker and fixed its non-global scope.
        let entries = &state_transaction.world.sumeragi_amx().dataspaces;
        let Err(slot) = entries.binary_search_by_key(&self.dataspace, |entry| entry.dataspace)
        else {
            return Err(amx_error(
                &AmxError::State("the dataspace is already registered"),
                state_transaction,
            ));
        };
        if entries.len() >= MAX_AMX_DATASPACES {
            return Err(amx_error(
                &AmxError::State("the dataspace registry is full"),
                state_transaction,
            ));
        }
        let entry = AmxDataspaceV1 {
            dataspace: self.dataspace,
            tracker,
        };
        let next = project(state_transaction, native::Edit::Register(slot, &entry))?;
        *state_transaction.world.sumeragi_amx.get_mut() = next;
        Ok(())
    }
}

impl Execute for BeginAmxV1 {
    fn execute(
        self,
        _authority: &AccountId,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        let height = state_transaction._curr_block.height().get();
        let block_time_ms = state_transaction
            ._curr_block
            .creation_time()
            .as_millis()
            .try_into()
            .map_err(|_| {
                amx_error(
                    &AmxError::State("AMX block time overflows"),
                    state_transaction,
                )
            })?;
        let cadence_ms = state_transaction
            .world
            .parameters()
            .sumeragi()
            .block_cadence_ms
            .get();
        captured::begin(
            state_transaction,
            &self.transaction,
            height,
            block_time_ms,
            cadence_ms,
        )
    }
}

impl Execute for ExpireAmxV1 {
    fn execute(
        self,
        _authority: &AccountId,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        let height = state_transaction._curr_block.height().get();
        let block_time_ms = state_transaction
            ._curr_block
            .creation_time()
            .as_millis()
            .try_into()
            .map_err(|_| {
                amx_error(
                    &AmxError::State("AMX block time overflows"),
                    state_transaction,
                )
            })?;
        captured::expire(state_transaction, self.tx, height, block_time_ms)
    }
}

impl Execute for RelayAmxPreparedV1 {
    fn execute(
        self,
        authority: &AccountId,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        execute_relay_prepared_original(&self, authority, state_transaction)
    }
}

/// Execute the actual registered AMX fields without cloning their retained proof graph.
pub(crate) fn execute_relay_prepared_original(
    instruction: &RelayAmxPreparedV1,
    _authority: &AccountId,
    state_transaction: &mut StateTransaction<'_, '_>,
) -> Result<(), Error> {
    let height = state_transaction._curr_block.height().get();
    let block_time_ms = state_transaction
        ._curr_block
        .creation_time()
        .as_millis()
        .try_into()
        .map_err(|_| {
            amx_error(
                &AmxError::State("AMX block time overflows"),
                state_transaction,
            )
        })?;
    // Proofs of unknown or decided transactions are ignored without touching the cell.
    let known = state_transaction
        .world
        .sumeragi_amx()
        .transaction(&instruction.proof.record.tx())
        .is_some_and(|entry| entry.decided.is_none());
    if !known {
        return Ok(());
    }
    captured::relay(state_transaction, &instruction.proof, height, block_time_ms)
}

impl Execute for RelayAmxHandoffV1 {
    fn execute(
        self,
        _authority: &AccountId,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        crate::runtime::native_amx_capture::guard_global_handoff(
            state_transaction,
            self.dataspace,
        )?;
        let entries = &state_transaction.world.sumeragi_amx().dataspaces;
        let Ok(slot) = entries.binary_search_by_key(&self.dataspace, |entry| entry.dataspace)
        else {
            return Err(amx_error(
                &AmxError::State("the dataspace is not registered"),
                state_transaction,
            ));
        };
        let Some(context) = entries[slot]
            .tracker
            .verify_handoff(&self.proof)
            .map_err(|error| amx_error(&error, state_transaction))?
        else {
            return Ok(());
        };
        let next = project(state_transaction, native::Edit::Handoff(slot, &context))?;
        *state_transaction.world.sumeragi_amx.get_mut() = next;
        Ok(())
    }
}

impl StateBlock<'_> {
    /// The AMX deadline step of the block this overlay executes (§11.5), run by the output
    /// seal's finalizer after the block's transactions: every transaction whose deadline passed
    /// without a decision is aborted and its `Decision` recorded, and every transaction whose
    /// deadline passed is dropped from the state. A block that has nothing to expire leaves the
    /// cell untouched.
    ///
    /// # Errors
    /// Preserve the original record/allocator refusal. No pending entry is removed before
    /// every decision write completes. The whole batch stays private until then.
    pub(crate) fn advance_sumeragi_amx(&mut self) -> Result<usize, AmxWriteError> {
        let budget = self.pipeline_ivm_prepared_cache.execution_budget().clone();
        let mut batch = crate::exec_witness::AmxWrites::default();
        let outcome = self.advance_sumeragi_amx_with(|record| batch.record(record, &budget));
        match &outcome {
            Ok(_) => batch.publish(),
            Err(AmxWriteError::Graph(error)) => self.arm_local_storage_refusal(
                crate::state::StateStorageAdmissionError::NativeAmx(error.clone()),
            ),
            Err(AmxWriteError::Record(_)) => {}
        }
        outcome
    }

    /// The same deadline owner accepts an injected record writer in unit controls.
    fn advance_sumeragi_amx_with(
        &mut self,
        mut record: impl FnMut(&AmxRecordV1) -> Result<(), AmxWriteError>,
    ) -> Result<usize, AmxWriteError> {
        let height = self._curr_block.height().get();
        let block_time_ms = self
            ._curr_block
            .creation_time()
            .as_millis()
            .try_into()
            .map_err(|_| AmxError::State("AMX block time overflows"))?;
        if !self
            .world
            .sumeragi_amx
            .get()
            .transactions
            .iter()
            .any(|entry| entry.begin.is_due(height, block_time_ms))
        {
            return Ok(0);
        }
        let captures =
            crate::runtime::native_amx_capture::prepare_deadline(self, height, block_time_ms)?;
        let outcome = (|| {
            let original = self.world.sumeragi_amx.get();
            let next = RetainedGlobalAmx::project(
                original,
                native::Edit::Prune(height, block_time_ms),
                self.pipeline_ivm_prepared_cache.execution_budget(),
            )?;
            let mut decisions = 0;
            for entry in &original.transactions {
                if entry.decided.is_none() && entry.begin.is_due(height, block_time_ms) {
                    record(&AmxRecordV1::Decision(AmxDecisionV1 {
                        tx: entry.begin.tx,
                        outcome: AmxOutcomeV1::Abort,
                    }))?;
                    decisions += 1;
                }
            }
            *self.world.sumeragi_amx.get_mut() = next;
            captures.publish(self);
            Ok::<_, AmxWriteError>(decisions)
        })();
        #[cfg(all(test, sumeragi_core_mutation = "HC161"))]
        {
            outcome.map_err(|error| AmxError::Encoding(error.to_string()).into())
        }
        #[cfg(not(all(test, sumeragi_core_mutation = "HC161")))]
        {
            outcome
        }
    }
}

#[cfg(test)]
mod proof_tests;
#[cfg(test)]
mod tests;

mod captured;
mod native;
pub(crate) use native::VerifiedAmxMovement;
pub(crate) use native::admit_world_state;
pub(crate) use native::authenticate_game_peer;
pub(crate) use native::empty_participant_cell;
pub use native::{NativeAmxAdmissionError, RetainedGlobalAmx, RetainedNativeAmx};
pub(crate) use native::{NativeAmxLegExecution, NativeAmxLegPreparations};
pub(crate) use native::{ensure_retained_definitions, retained_account};
pub(crate) use native::{execute_prepare_original, execute_settle_original};

#[cfg(test)]
pub(crate) use native::{
    NativeLegExecutionError, NativeLegRetryObservation, with_paid_global_begin_fixture,
    with_paid_prepare_pruning_fixture, with_paid_prepare_retry_fixture,
};
