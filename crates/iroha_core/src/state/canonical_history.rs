//! Fallible, world-state-anchored access to canonical block history.

mod committed_outcome;
mod read_budget;
#[cfg(any(test, feature = "iroha-core-tests"))]
mod taira_history_fixture;
pub use read_budget::CanonicalHistoryReadBudget;

use iroha_allocation::AllocationBudget;
use iroha_data_model::{
    block::{ReservedSharedSignedBlock, SharedSignedBlock},
    sumeragi_finality::MeasuredBlockWire,
};
use std::num::NonZeroUsize;

use iroha_crypto::HashOf;
use iroha_data_model::{
    block::BlockHeader,
    query::error::{CanonicalHistoryError, QueryExecutionFail},
    transaction::signed::TransactionEntrypoint,
};

use super::{StateBlock, StateQueryView, StateTransaction, StateView, TransactionsReadOnly};
use crate::{
    execution_attempt::{ExecutionAttemptError, kura_read_attempt_error},
    kura::{Kura, history_checkpoints::HistoryCheckpoint},
};

/// Non-wire refusal of one authenticated committed Network outcome read.
///
/// Deterministic target work is distinct from an unfinished execution's original
/// decoder or allocation owner. Neither variant establishes a transaction outcome.
#[derive(Debug, thiserror::Error)]
pub enum CommittedOutcomeReadError {
    /// Unchanged deterministic rejection or original local resource refusal.
    #[error(transparent)]
    Execution(#[from] ExecutionAttemptError<QueryExecutionFail>),
    /// The authenticated target alone exceeds the request's finite work allowance.
    #[error("committed target requires {required} work units, exceeding request limit {limit}")]
    TargetWorkBudgetExceeded {
        /// One target frame plus the larger certified input or typed-output count.
        required: u64,
        /// The same request's maximum source work.
        limit: u64,
    },
}

impl From<QueryExecutionFail> for CommittedOutcomeReadError {
    fn from(error: QueryExecutionFail) -> Self {
        Self::Execution(ExecutionAttemptError::Rejected(error))
    }
}

/// Original local capture refusal, separate from execution and canonical history errors.
/// This non-wire event boundary retains the actual physical State release owner;
/// a busy publication never becomes a transaction rejection or allocation demand.
#[derive(Debug, thiserror::Error)]
pub enum FinalizedEventReadError {
    /// Exact original State reader/publication custody or malformed source observation.
    #[error(transparent)]
    StateView(#[from] super::StateViewError),
    /// Unchanged deterministic rejection or original local decoder/allocation refusal.
    #[error(transparent)]
    Execution(#[from] ExecutionAttemptError<QueryExecutionFail>),
}

impl From<QueryExecutionFail> for FinalizedEventReadError {
    fn from(error: QueryExecutionFail) -> Self {
        Self::Execution(ExecutionAttemptError::Rejected(error))
    }
}

fn canonical_source_error(
    error: norito::core::DecodeAttemptError,
) -> ExecutionAttemptError<QueryExecutionFail> {
    crate::execution_attempt::canonical_decode_attempt_error(error, |error| {
        QueryExecutionFail::Conversion(error.to_string())
    })
}

pub(super) fn authenticate_canonical_block(
    height: NonZeroUsize,
    expected: HashOf<BlockHeader>,
    block: Option<iroha_data_model::block::SharedSignedBlock>,
) -> Result<iroha_data_model::block::SharedSignedBlock, CanonicalHistoryError> {
    let height_u64 = u64::try_from(height.get())
        .expect("supported target pointer widths always fit a block height into u64");
    let block = block.ok_or(CanonicalHistoryError::BodyUnavailable {
        height: height_u64,
        expected_hash: expected,
    })?;
    let actual = block.hash();
    if actual != expected {
        return Err(CanonicalHistoryError::BlockHashMismatch {
            height: height_u64,
            expected_hash: expected,
            actual_hash: actual,
        });
    }
    if block.header().height().get() != height_u64 {
        return Err(CanonicalHistoryError::BlockHeightMismatch {
            height: height_u64,
            actual_height: block.header().height().get(),
        });
    }
    Ok(block)
}

pub(super) fn committed_block_from_kura(
    kura: &Kura,
    height: NonZeroUsize,
    expected: HashOf<BlockHeader>,
    budget: &AllocationBudget,
) -> Result<
    Option<iroha_data_model::block::SharedSignedBlock>,
    ExecutionAttemptError<CanonicalHistoryError>,
> {
    let block = kura.get_block(height, budget).map_err(|error| {
        error.map_rejection(|_| CanonicalHistoryError::BodyUnavailable {
            height: height.get() as u64,
            expected_hash: expected,
        })
    })?;
    block
        .map(|block| {
            authenticate_canonical_block(height, expected, Some(block)).map_err(Into::into)
        })
        .transpose()
}

/// Immutable, WSV-anchored source of canonical committed block bodies.
///
/// Every load authenticates both the header hash and one-based header height.
/// An authenticated hash-only snapshot entry is reported as an explicit body
/// availability failure and is never omitted from iteration.
#[derive(Clone)]
pub struct CanonicalHistorySource<'a> {
    kura: &'a Kura,
    block_hashes: &'a dyn super::BlockHashRead,
    tip: Option<super::NativeExecutionTip>,
    budget: AllocationBudget,
    parent_service: bool,
}

/// Where a descending walk starts: the original tip or a verified checkpoint.
#[derive(Clone, Copy)]
struct WalkStart {
    height: u64,
    iroha: HashOf<BlockHeader>,
    core: iroha_sumeragi::types::Hash32,
    result: iroha_sumeragi::types::Hash32,
}

impl WalkStart {
    fn tip(tip: super::NativeExecutionTip) -> Self {
        Self {
            height: tip.height(),
            iroha: tip.iroha_hash(),
            core: tip.core_hash(),
            result: tip.result(),
        }
    }
}

/// The native identity of one committed height, as an authenticated descending
/// walk or the State's own execution tip established it. It is a node-local
/// resumption point for a later walk, never imported, decoded or persisted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AuthenticatedExecutionIdentity {
    height: u64,
    iroha: HashOf<BlockHeader>,
    core: iroha_sumeragi::types::Hash32,
    result: iroha_sumeragi::types::Hash32,
}

impl AuthenticatedExecutionIdentity {
    /// The State's own authenticated execution tip.
    pub(crate) fn tip(tip: super::NativeExecutionTip) -> Self {
        let start = WalkStart::tip(tip);
        Self {
            height: start.height,
            iroha: start.iroha,
            core: start.core,
            result: start.result,
        }
    }

    /// A receipt's own identity. Only valid for a receipt an authenticated walk visited.
    pub(crate) fn of(receipt: &crate::sumeragi::certified_chain::CommittedBlock) -> Self {
        Self {
            height: receipt.height(),
            iroha: receipt.block_hash(),
            core: receipt.core_hash(),
            result: receipt.result(),
        }
    }

    /// The identity the parent of an authenticated-walk receipt must present,
    /// or `None` for genesis.
    pub(crate) fn parent_of(
        receipt: &crate::sumeragi::certified_chain::CommittedBlock,
    ) -> Option<Self> {
        let header = receipt.header()?;
        Some(Self {
            height: receipt
                .height()
                .checked_sub(1)
                .filter(|height| *height != 0)?,
            iroha: receipt.block().header().prev_block_hash()?,
            core: header.parent_hash,
            result: header.parent_result,
        })
    }

    pub(crate) const fn height(&self) -> u64 {
        self.height
    }

    pub(crate) const fn iroha_hash(&self) -> HashOf<BlockHeader> {
        self.iroha
    }

    pub(crate) const fn core_hash(&self) -> iroha_sumeragi::types::Hash32 {
        self.core
    }

    pub(crate) const fn result(&self) -> iroha_sumeragi::types::Hash32 {
        self.result
    }

    /// The same height and hashes with another execution result.
    #[cfg(test)]
    pub(crate) const fn with_result_for_test(self, result: iroha_sumeragi::types::Hash32) -> Self {
        Self { result, ..self }
    }
}

impl<'a> CanonicalHistorySource<'a> {
    /// Borrow this exact captured source's physical allocation owner.
    /// No pool is created, replaced or inferred from a later State view.
    pub(crate) fn allocation_budget(&self) -> &AllocationBudget {
        &self.budget
    }

    /// Bind physical source allocations to an already admitted off-chain request.
    ///
    /// A warm body retains its original backing. The captured height, hashes
    /// and native tip stay fixed when binding a cold read to this pool.
    #[must_use]
    pub fn with_frame_pool(mut self, budget: &AllocationBudget) -> Self {
        self.budget = budget.clone();
        self
    }

    /// Bind an off-chain walk to the actual caller's original source backing.
    /// The caller keeps this same budget's synchronous codec scope installed.
    pub(crate) fn with_read_budget(mut self, budget: &CanonicalHistoryReadBudget) -> Self {
        self.budget = budget.frames().clone();
        self
    }
    pub(super) fn new(
        kura: &'a Kura,
        block_hashes: &'a dyn super::BlockHashRead,
        tip: Option<super::NativeExecutionTip>,
        budget: AllocationBudget,
    ) -> Self {
        Self {
            kura,
            block_hashes,
            tip,
            budget,
            parent_service: false,
        }
    }

    /// Only the native parent-service walk may lend a matching, already
    /// funded graph. Off-chain requests retain their own decode and custody.
    pub(crate) fn for_parent_service(mut self) -> Self {
        self.parent_service = true;
        self
    }

    /// Return the committed height captured by this immutable source.
    #[must_use]
    pub fn height(&self) -> usize {
        self.block_hashes.len()
    }

    /// Resolve a committed header hash from the immutable WSV journal.
    #[must_use]
    pub fn block_height_by_hash(&self, hash: HashOf<BlockHeader>) -> Option<NonZeroUsize> {
        self.block_hashes
            .iter()
            .position(|candidate| *candidate == hash)
            .and_then(|index| index.checked_add(1))
            .and_then(NonZeroUsize::new)
    }

    fn expected_hash(
        &self,
        height: NonZeroUsize,
    ) -> Result<HashOf<BlockHeader>, CanonicalHistoryError> {
        self.block_hashes
            .get(height.get() - 1)
            .copied()
            .ok_or_else(|| CanonicalHistoryError::HeightOutsideSnapshot {
                height: u64::try_from(height.get())
                    .expect("supported target pointer widths fit a block height into u64"),
                committed_height: u64::try_from(self.height())
                    .expect("supported target pointer widths fit a block height into u64"),
            })
    }

    fn load(
        &self,
        height: NonZeroUsize,
    ) -> Result<
        iroha_data_model::block::SharedSignedBlock,
        ExecutionAttemptError<CanonicalHistoryError>,
    > {
        let expected_hash = self.expected_hash(height)?;
        if self.kura.is_canonical_body_missing(height) {
            return Err(CanonicalHistoryError::BodyUnavailable {
                height: u64::try_from(height.get())
                    .expect("supported target pointer widths fit a block height into u64"),
                expected_hash,
            }
            .into());
        }
        let block = self.kura.get_block(height, &self.budget).map_err(|error| {
            error.map_rejection(|_| CanonicalHistoryError::BodyUnavailable {
                height: height.get() as u64,
                expected_hash,
            })
        })?;
        authenticate_canonical_block(height, expected_hash, block).map_err(Into::into)
    }

    /// Load a body whose header hash and height agree with this snapshot.
    ///
    /// Output readers must use `executed_block` to bind attached outputs to
    /// exact finalized bytes; the proposal header does not commit those bytes.
    ///
    /// # Errors
    ///
    /// Returns a typed availability error for a missing or authenticated
    /// hash-only body, and a typed corruption error when the Kura body
    /// contradicts the committed WSV hash journal or slot.
    pub fn block(
        &self,
        height: NonZeroUsize,
    ) -> Result<
        iroha_data_model::block::SharedSignedBlock,
        ExecutionAttemptError<CanonicalHistoryError>,
    > {
        self.load(height)
    }

    /// Load one canonical body after the caller admits its exact durable frame.
    /// Metadata and cache presence cannot authorize unpaid body I/O or decoding.
    /// The caller retains one allocation scope across this and subsequent reads.
    pub(crate) fn block_with_admission(
        &self,
        height: NonZeroUsize,
        mut before_read: impl FnMut(u64, u64) -> Result<(), ExecutionAttemptError<QueryExecutionFail>>,
    ) -> Result<iroha_data_model::block::SharedSignedBlock, ExecutionAttemptError<QueryExecutionFail>>
    {
        self.block_with_original_admission(height, None, &mut before_read, |shell, bytes| {
            let block = iroha_data_model::block::decode_framed_signed_block(bytes)?;
            Ok(shell.initialize(block).into())
        })
        .map(MeasuredBlockWire::into_block)
    }

    /// One shared canonical loader, optionally retaining the consumer's actual
    /// preflight descriptor. A length scalar cannot replace its original slot.
    fn block_with_original_admission(
        &self,
        height: NonZeroUsize,
        original: Option<&mut crate::kura::NativeFrameRead<'_>>,
        mut before_read: impl FnMut(u64, u64) -> Result<(), ExecutionAttemptError<QueryExecutionFail>>,
        decode: impl FnOnce(
            ReservedSharedSignedBlock,
            &[u8],
        ) -> Result<MeasuredBlockWire, norito::core::DecodeAttemptError>,
    ) -> Result<MeasuredBlockWire, ExecutionAttemptError<QueryExecutionFail>> {
        let expected = self
            .expected_hash(height)
            .map_err(QueryExecutionFail::CanonicalHistory)?;
        let height_u64 = height.get() as u64;
        let missing = || {
            ExecutionAttemptError::Rejected(QueryExecutionFail::CanonicalHistory(
                CanonicalHistoryError::BodyUnavailable {
                    height: height_u64,
                    expected_hash: expected,
                },
            ))
        };
        if self.kura.is_canonical_body_missing(height) {
            return Err(missing());
        }
        let storage_error = |error| {
            if !cfg!(all(test, sumeragi_core_mutation = "HC253"))
                && matches!(&error, crate::kura::Error::NativeJournalUnavailable(_, _))
            {
                return missing();
            }
            kura_read_attempt_error(error, |error| {
                // Preserve the existing deterministic diagnostics after classification.
                let reason = match error {
                    crate::kura::Error::NoritoFrame(error) => error.to_string(),
                    crate::kura::Error::CodecAttempt(error) => error.to_string(),
                    error => error.to_string(),
                };
                QueryExecutionFail::Conversion(reason)
            })
        };
        let mut source = self
            .kura
            .native_frame_read(height_u64, expected)
            .map_err(storage_error)?
            .ok_or_else(missing)?;
        // Keep the two archive borrows independent; selecting a mutable handle
        // must not equate the descriptor's lifetime with this captured State view.
        let read = |source: &mut crate::kura::NativeFrameRead<'_>| {
            let wire_len = source.wire_len();
            before_read(1, wire_len)?;
            let shell = SharedSignedBlock::reserve(&self.budget)
                .map_err(|error| ExecutionAttemptError::Deferred(error.into()))?;
            let bytes = source
                .read_original(wire_len, &self.budget)
                .map_err(storage_error)?
                .ok_or_else(missing)?;
            // The parent reader may release this prepaid shell in favor of
            // an identical paid graph. Retire the source before admission of
            // any receipt verification slot.
            let frame = decode(shell, &bytes).map_err(canonical_source_error)?;
            authenticate_canonical_block(height, expected, Some(frame.block().clone())).map_err(
                |error| {
                    ExecutionAttemptError::Rejected(QueryExecutionFail::CanonicalHistory(error))
                },
            )?;
            Ok(frame)
        };
        match original {
            Some(original) if original.same_original_slot(&source) => read(original),
            Some(_) => Err(QueryExecutionFail::Conversion(
                "native event target differs from its original admitted slot".into(),
            )
            .into()),
            None => read(&mut source),
        }
    }

    /// Read execution identity through the original State tip, without inspecting
    /// any local QC. Every source frame is admitted before its bytes are read.
    /// Callbacks retain their original typed local refusal; semantic query errors
    /// stay rejected even when their transport representation is a budget error.
    /// Parent core hash, parent R and Iroha parent hash jointly authenticate the
    /// reverse walk. The finite captured tip bounds its number of source frames.
    pub(crate) fn executed_receipt(
        &self,
        height: NonZeroUsize,
        before_read: impl FnMut(u64, u64) -> Result<(), ExecutionAttemptError<QueryExecutionFail>>,
    ) -> Result<
        crate::sumeragi::certified_chain::CommittedBlock,
        ExecutionAttemptError<QueryExecutionFail>,
    > {
        let mut receipt = None;
        self.visit_executed_backwards(height, height, before_read, |value| {
            receipt = Some(value);
            Ok(())
        })?;
        receipt.ok_or_else(|| {
            ExecutionAttemptError::Rejected(QueryExecutionFail::Conversion(
                "requested execution was absent from its authenticated interval".into(),
            ))
        })
    }

    /// [`Self::executed_receipt`] for off-chain readers: the same authenticated read, starting at
    /// the nearest verified checkpoint at or above `height` instead of the tip. Source work then
    /// depends on node-local checkpoints, so this must never feed on-chain metering.
    pub(crate) fn executed_receipt_from_checkpoints(
        &self,
        height: NonZeroUsize,
    ) -> Result<
        crate::sumeragi::certified_chain::CommittedBlock,
        ExecutionAttemptError<QueryExecutionFail>,
    > {
        let mut receipt = None;
        self.visit_executed_backwards_from_checkpoints(
            height,
            height,
            |_, _| Ok(()),
            |value| {
                receipt = Some(value);
                Ok(core::ops::ControlFlow::Break(()))
            },
        )?;
        receipt.ok_or_else(|| {
            ExecutionAttemptError::Rejected(QueryExecutionFail::Conversion(
                "requested execution was absent from its authenticated interval".into(),
            ))
        })
    }

    /// Visit one inclusive execution interval in descending height order after a single
    /// authenticated walk from this source's original native tip. Every physical source
    /// is charged before reading; only authenticated receipts in the selected interval
    /// reach the visitor. No local certificate is parsed or trusted.
    pub(crate) fn visit_executed_backwards(
        &self,
        first: NonZeroUsize,
        last: NonZeroUsize,
        before_read: impl FnMut(u64, u64) -> Result<(), ExecutionAttemptError<QueryExecutionFail>>,
        mut visit: impl FnMut(
            crate::sumeragi::certified_chain::CommittedBlock,
        ) -> Result<(), ExecutionAttemptError<QueryExecutionFail>>,
    ) -> Result<(), ExecutionAttemptError<QueryExecutionFail>> {
        self.visit_executed_backwards_until(first, last, before_read, |value| {
            visit(value).map(|()| core::ops::ControlFlow::Continue(()))
        })
        .map(drop)
    }

    /// Authenticate one ancestry walk, stopping before older source I/O when requested.
    ///
    /// Returns whether the selected interval was exhausted. Skipped ancestors still
    /// consume admitted source work and bytes before reading; every visited receipt
    /// is bound to this original State tip through its exact parent identities.
    pub(crate) fn visit_executed_backwards_until(
        &self,
        first: NonZeroUsize,
        last: NonZeroUsize,
        before_read: impl FnMut(u64, u64) -> Result<(), ExecutionAttemptError<QueryExecutionFail>>,
        mut visit: impl FnMut(
            crate::sumeragi::certified_chain::CommittedBlock,
        ) -> Result<
            core::ops::ControlFlow<()>,
            ExecutionAttemptError<QueryExecutionFail>,
        >,
    ) -> Result<bool, ExecutionAttemptError<QueryExecutionFail>> {
        self.visit_executed_backwards_admitted_until(first, last, before_read, |receipt| {
            visit(receipt.into_owned())
        })
    }

    /// The same original-tip walk, retaining exact receipt slots from this source's pool.
    /// Only the selected consumer may retain slots; each skipped ancestor retires in place.
    /// Source, ancestry, checkpoints and complete result validation use the common kernel.
    pub(crate) fn visit_executed_backwards_admitted_until(
        &self,
        first: NonZeroUsize,
        last: NonZeroUsize,
        before_read: impl FnMut(u64, u64) -> Result<(), ExecutionAttemptError<QueryExecutionFail>>,
        visit: impl FnMut(
            crate::sumeragi::certified_chain::AdmittedCommittedBlock,
        ) -> Result<
            core::ops::ControlFlow<()>,
            ExecutionAttemptError<QueryExecutionFail>,
        >,
    ) -> Result<bool, ExecutionAttemptError<QueryExecutionFail>> {
        let tip = self.walk_tip(first, last)?;
        self.walk_backwards(WalkStart::tip(tip), first, last, None, before_read, visit)
    }

    /// The same authenticated walk, with the target's original native descriptor.
    /// The original slot is rechecked before target admission or body I/O; unrelated
    /// ancestors use the existing loader and exact source/refusal rules unchanged.
    pub(crate) fn visit_executed_backwards_with_original_target(
        &self,
        first: NonZeroUsize,
        last: NonZeroUsize,
        original_target: &mut crate::kura::NativeFrameRead<'_>,
        before_read: impl FnMut(u64, u64) -> Result<(), ExecutionAttemptError<QueryExecutionFail>>,
        mut visit: impl FnMut(
            crate::sumeragi::certified_chain::CommittedBlock,
        ) -> Result<(), ExecutionAttemptError<QueryExecutionFail>>,
    ) -> Result<(), ExecutionAttemptError<QueryExecutionFail>> {
        let tip = self.walk_tip(first, last)?;
        self.walk_backwards(
            WalkStart::tip(tip),
            first,
            last,
            Some(original_target),
            before_read,
            |value| visit(value.into_owned()).map(|()| core::ops::ControlFlow::Continue(())),
        )
        .map(drop)
    }

    /// One bounded chunk of a descending walk resumed below an identity that an
    /// earlier authenticated walk of this same history returned, instead of at
    /// the tip. The start must still be this source's journal entry; every frame
    /// from it down to `first` is read and checked exactly as from the tip.
    /// Node-local resumption only: it must never feed on-chain metering.
    pub(crate) fn visit_executed_backwards_from_identity(
        &self,
        start: AuthenticatedExecutionIdentity,
        first: NonZeroUsize,
        before_read: impl FnMut(u64, u64) -> Result<(), ExecutionAttemptError<QueryExecutionFail>>,
        mut visit: impl FnMut(
            crate::sumeragi::certified_chain::CommittedBlock,
        ) -> Result<(), ExecutionAttemptError<QueryExecutionFail>>,
    ) -> Result<(), ExecutionAttemptError<QueryExecutionFail>> {
        let last = usize::try_from(start.height)
            .ok()
            .and_then(NonZeroUsize::new)
            .ok_or(QueryExecutionFail::GasBudgetExceeded)?;
        // The captured tip only supplies the native root scope; the walk itself
        // rechecks the start and every lower frame against this journal.
        self.walk_tip(first, last)?;
        self.walk_backwards(
            WalkStart {
                height: start.height,
                iroha: start.iroha,
                core: start.core,
                result: start.result,
            },
            first,
            last,
            None,
            before_read,
            |value| visit(value.into_owned()).map(|()| core::ops::ControlFlow::Continue(())),
        )
        .map(drop)
    }

    /// [`Self::visit_executed_backwards_until`] for off-chain readers: the walk
    /// starts at the nearest verified checkpoint at or above `last` instead of
    /// the tip, so it reads at most
    /// [`HISTORY_CHECKPOINT_INTERVAL`](crate::kura::history_checkpoints::HISTORY_CHECKPOINT_INTERVAL)
    /// blocks above the interval. Source work then depends on node-local
    /// checkpoints, so this must never feed on-chain metering.
    pub(crate) fn visit_executed_backwards_from_checkpoints(
        &self,
        first: NonZeroUsize,
        last: NonZeroUsize,
        before_read: impl FnMut(u64, u64) -> Result<(), ExecutionAttemptError<QueryExecutionFail>>,
        mut visit: impl FnMut(
            crate::sumeragi::certified_chain::CommittedBlock,
        ) -> Result<
            core::ops::ControlFlow<()>,
            ExecutionAttemptError<QueryExecutionFail>,
        >,
    ) -> Result<bool, ExecutionAttemptError<QueryExecutionFail>> {
        let (start, _) = self.checkpoint_walk_start(first, last)?;
        self.walk_backwards(start, first, last, None, before_read, |receipt| {
            visit(receipt.into_owned())
        })
    }

    fn checkpoint_walk_start(
        &self,
        first: NonZeroUsize,
        last: NonZeroUsize,
    ) -> Result<(WalkStart, u64), ExecutionAttemptError<QueryExecutionFail>> {
        let tip = self.walk_tip(first, last)?;
        let selected_last =
            u64::try_from(last.get()).map_err(|_| QueryExecutionFail::GasBudgetExceeded)?;
        let start = self
            .checkpoint_start(selected_last, tip.height())
            .unwrap_or_else(|| WalkStart::tip(tip));
        Ok((start, selected_last))
    }

    /// An off-chain transaction page can afford either of two adjacent frames
    /// without being able to afford both. Retain the identity the last verified
    /// child commits to, so the next page can start by reading its parent.
    pub(crate) fn visit_transaction_page_from_checkpoints(
        &self,
        first: NonZeroUsize,
        last: NonZeroUsize,
        before_read: impl FnMut(u64, u64) -> Result<(), ExecutionAttemptError<QueryExecutionFail>>,
        mut visit: impl FnMut(
            crate::sumeragi::certified_chain::CommittedBlock,
        ) -> Result<
            core::ops::ControlFlow<()>,
            ExecutionAttemptError<QueryExecutionFail>,
        >,
    ) -> Result<bool, ExecutionAttemptError<QueryExecutionFail>> {
        let (start, selected_last) = self.checkpoint_walk_start(first, last)?;
        let highest = usize::try_from(start.height)
            .ok()
            .and_then(NonZeroUsize::new)
            .ok_or(QueryExecutionFail::GasBudgetExceeded)?;
        // Observe authenticated ancestry too. A cold request can run out of
        // credit before reaching the first selected height. Never deliver a
        // skipped ancestor to the caller or count it as completed page work.
        let mut parent = None;
        let result = self.walk_backwards(start, first, highest, None, before_read, |receipt| {
            parent = AuthenticatedExecutionIdentity::parent_of(&receipt);
            if receipt.height() > selected_last {
                return Ok(core::ops::ControlFlow::Continue(()));
            }
            visit(receipt.into_owned())
        });
        // Even on refusal, the preceding child authenticated these three hashes.
        // No parent bytes are read here. Lookup rechecks the journal and the
        // next walk must admit and validate the complete parent receipt.
        if let Some(parent) = parent
            && let Ok(index) = usize::try_from(parent.height)
            && let Some(index) = NonZeroUsize::new(index)
            && index >= self.kura.first_readable_height()
            && self.expected_hash(index).ok() == Some(parent.iroha)
        {
            self.kura.history_checkpoints().record_parent(
                parent.height,
                HistoryCheckpoint {
                    iroha_hash: parent.iroha,
                    core_hash: parent.core,
                    result: parent.result,
                },
            );
        }
        result
    }

    /// The authenticated tip of this captured history, after checking the interval.
    fn walk_tip(
        &self,
        first: NonZeroUsize,
        last: NonZeroUsize,
    ) -> Result<super::NativeExecutionTip, ExecutionAttemptError<QueryExecutionFail>> {
        if first > last {
            return Err(QueryExecutionFail::Conversion(
                "native execution interval is reversed".into(),
            )
            .into());
        }
        // CONSENSUS RULE CHANGE: a walk that needs an archived block is refused before any read.
        self.kura.require_readable(first)?;
        self.expected_hash(first)
            .and_then(|_| self.expected_hash(last))
            .map_err(QueryExecutionFail::CanonicalHistory)?;
        let invalid = |message: &str| {
            ExecutionAttemptError::Rejected(QueryExecutionFail::Conversion(message.into()))
        };
        let tip = self
            .tip
            .ok_or_else(|| invalid("State has no authenticated native execution tip"))?;
        if usize::try_from(tip.height()).ok() != Some(self.height()) {
            return Err(invalid(
                "native execution tip differs from the captured State history cut",
            ));
        }
        Ok(tip)
    }

    /// The nearest checkpoint at or above `target` that this history's hash
    /// journal confirms; contradicted checkpoints are dropped.
    fn checkpoint_start(&self, target: u64, ceiling: u64) -> Option<WalkStart> {
        let checkpoints = self.kura.history_checkpoints();
        for (height, checkpoint) in checkpoints.candidates(target, ceiling) {
            let journal = usize::try_from(height)
                .ok()
                .and_then(NonZeroUsize::new)
                .and_then(|index| self.expected_hash(index).ok());
            if journal == Some(checkpoint.iroha_hash) {
                return Some(WalkStart {
                    height,
                    iroha: checkpoint.iroha_hash,
                    core: checkpoint.core_hash,
                    result: checkpoint.result,
                });
            }
            checkpoints.forget(height, &checkpoint);
        }
        None
    }

    fn walk_backwards(
        &self,
        start: WalkStart,
        first: NonZeroUsize,
        last: NonZeroUsize,
        original_target: Option<&mut crate::kura::NativeFrameRead<'_>>,
        before_read: impl FnMut(u64, u64) -> Result<(), ExecutionAttemptError<QueryExecutionFail>>,
        visit: impl FnMut(
            crate::sumeragi::certified_chain::AdmittedCommittedBlock,
        ) -> Result<
            core::ops::ControlFlow<()>,
            ExecutionAttemptError<QueryExecutionFail>,
        >,
    ) -> Result<bool, ExecutionAttemptError<QueryExecutionFail>> {
        self.walk_backwards_staged(
            start,
            first,
            last,
            original_target,
            before_read,
            visit,
            |work| work(),
        )
    }

    /// Retire each original full body before reusing the caller's prepaid stage.
    /// The visitor may retain only the workspace's bounded metadata and charged frames.
    pub(crate) fn visit_executed_backwards_staged(
        &self,
        first: NonZeroUsize,
        last: NonZeroUsize,
        before_read: impl FnMut(u64, u64) -> Result<(), ExecutionAttemptError<QueryExecutionFail>>,
        visit: impl FnMut(
            crate::sumeragi::certified_chain::AdmittedCommittedBlock,
        ) -> Result<
            core::ops::ControlFlow<()>,
            ExecutionAttemptError<QueryExecutionFail>,
        >,
        workspace: &crate::sumeragi::finality::FinalityDecodeWorkspace,
    ) -> Result<bool, ExecutionAttemptError<QueryExecutionFail>> {
        let tip = self.walk_tip(first, last)?;
        self.walk_backwards_staged(
            WalkStart::tip(tip),
            first,
            last,
            None,
            before_read,
            visit,
            |work| {
                workspace.stage(|| Ok(work())).map_err(
                    |error: ExecutionAttemptError<
                        crate::sumeragi::certified_chain::ChainReadError,
                    >| {
                        error.map_rejection(|error| {
                            QueryExecutionFail::Conversion(error.to_string())
                        })
                    },
                )?
            },
        )
    }

    fn walk_backwards_staged(
        &self,
        start: WalkStart,
        first: NonZeroUsize,
        last: NonZeroUsize,
        mut original_target: Option<&mut crate::kura::NativeFrameRead<'_>>,
        mut before_read: impl FnMut(u64, u64) -> Result<(), ExecutionAttemptError<QueryExecutionFail>>,
        mut visit: impl FnMut(
            crate::sumeragi::certified_chain::AdmittedCommittedBlock,
        ) -> Result<
            core::ops::ControlFlow<()>,
            ExecutionAttemptError<QueryExecutionFail>,
        >,
        mut stage: impl FnMut(
            &mut dyn FnMut() -> Result<Option<bool>, ExecutionAttemptError<QueryExecutionFail>>,
        )
            -> Result<Option<bool>, ExecutionAttemptError<QueryExecutionFail>>,
    ) -> Result<bool, ExecutionAttemptError<QueryExecutionFail>> {
        let invalid = |message: String| {
            ExecutionAttemptError::Rejected(QueryExecutionFail::Conversion(message))
        };
        let scope = self
            .tip
            .as_ref()
            .ok_or_else(|| {
                invalid("canonical history lacks its authenticated native root scope".into())
            })?
            .root_scope();
        let mut expected_iroha = start.iroha;
        let mut expected_core = start.core;
        let mut expected_result = start.result;
        let target =
            u64::try_from(first.get()).map_err(|_| QueryExecutionFail::GasBudgetExceeded)?;
        let selected_last =
            u64::try_from(last.get()).map_err(|_| QueryExecutionFail::GasBudgetExceeded)?;
        if start.height < selected_last {
            return Err(invalid(
                "requested execution lies beyond the walk's starting height".into(),
            ));
        }
        let checkpoints = self.kura.history_checkpoints();
        // This scope retains at most two fully validated exact context values.
        // It owns no source, certificate, freshness or ancestry verdict and dies
        // with this walk. Every durable frame and parent binding is still read
        // and checked below, including on a warmed or subsequent State view.
        let mut validation = iroha_data_model::sumeragi_finality::EpochValidationScope::new();
        for source_height in (target..=start.height).rev() {
            let outcome = stage(&mut || {
                let index = usize::try_from(source_height)
                    .ok()
                    .and_then(NonZeroUsize::new)
                    .ok_or(QueryExecutionFail::GasBudgetExceeded)?;
                let journal_hash = self
                    .expected_hash(index)
                    .map_err(QueryExecutionFail::CanonicalHistory)?;
                if journal_hash != expected_iroha {
                    return Err(invalid(format!(
                        "native execution parent contradicts State hash at {source_height}"
                    )));
                }
                let original = if source_height == selected_last {
                    original_target.as_deref_mut()
                } else {
                    None
                };
                let block = self.block_with_original_admission(
                    index,
                    original,
                    &mut before_read,
                    |shell, wire| {
                        if self.parent_service {
                            self.kura.parent_frames.decode(
                                shell,
                                wire,
                                &self.budget,
                                self.kura.resident_parent(index),
                            )
                        } else {
                            MeasuredBlockWire::decode(shell, wire)
                        }
                    },
                )?;
                let receipt = crate::sumeragi::certified_chain::AdmittedCommittedBlock::read(
                    block,
                    source_height,
                    scope,
                    &mut validation,
                    &self.budget,
                )
                .map_err(|error| {
                    error.map_rejection(|error| QueryExecutionFail::Conversion(error.to_string()))
                })?;
                Self::require_native_execution_link(&receipt, expected_core, expected_result)?;
                checkpoints.record(
                    source_height,
                    HistoryCheckpoint {
                        iroha_hash: journal_hash,
                        core_hash: expected_core,
                        result: expected_result,
                    },
                );
                if source_height > target {
                    let header = receipt.header().ok_or_else(|| {
                        invalid("genesis cannot precede the requested height".into())
                    })?;
                    expected_core = header.parent_hash;
                    expected_result = header.parent_result;
                    expected_iroha =
                        receipt.block().header().prev_block_hash().ok_or_else(|| {
                            invalid("native successor omits Iroha parent hash".into())
                        })?;
                }
                if source_height <= selected_last && visit(receipt)?.is_break() {
                    return Ok(Some(false));
                }
                if source_height == target {
                    return Ok(Some(true));
                }
                Ok(None)
            })?;
            if let Some(exhausted) = outcome {
                return Ok(exhausted);
            }
        }
        Err(invalid(
            "requested execution lies beyond the original native tip".into(),
        ))
    }

    /// Load exact original execution bytes; the callback admits actual source
    /// count and bytes, including intermediate parents and a subsequently failed read.
    pub(crate) fn executed_block(
        &self,
        height: NonZeroUsize,
        before_read: impl FnMut(u64, u64) -> Result<(), ExecutionAttemptError<QueryExecutionFail>>,
    ) -> Result<iroha_data_model::block::SharedSignedBlock, ExecutionAttemptError<QueryExecutionFail>>
    {
        self.executed_receipt(height, before_read)
            .map(|receipt| receipt.block().clone())
    }

    /// Iterate every committed slot from `start` through this source's tip.
    ///
    /// The cursor stops after its first error so callers cannot accidentally
    /// resume beyond an unavailable or corrupt canonical slot.
    #[must_use]
    pub fn cursor(self, start: NonZeroUsize) -> CanonicalHistoryCursor<'a> {
        let height = self.height();
        CanonicalHistoryCursor {
            source: self,
            front: start.get(),
            back_inclusive: height,
            done: start.get() > height,
        }
    }
}

/// Fallible double-ended cursor over canonical committed block bodies.
pub struct CanonicalHistoryCursor<'a> {
    source: CanonicalHistorySource<'a>,
    front: usize,
    back_inclusive: usize,
    done: bool,
}

impl CanonicalHistoryCursor<'_> {
    fn stop_on_error(
        &mut self,
        result: Result<
            iroha_data_model::block::SharedSignedBlock,
            ExecutionAttemptError<CanonicalHistoryError>,
        >,
    ) -> Result<
        iroha_data_model::block::SharedSignedBlock,
        ExecutionAttemptError<CanonicalHistoryError>,
    > {
        if result.is_err() {
            self.done = true;
        }
        result
    }
}

impl Iterator for CanonicalHistoryCursor<'_> {
    type Item = Result<
        iroha_data_model::block::SharedSignedBlock,
        ExecutionAttemptError<CanonicalHistoryError>,
    >;

    fn next(&mut self) -> Option<Self::Item> {
        if self.done {
            return None;
        }
        let height = NonZeroUsize::new(self.front)
            .expect("a canonical history cursor starts at a non-zero height");
        if self.front == self.back_inclusive {
            self.done = true;
        } else {
            self.front += 1;
        }
        let result = self.source.block(height);
        Some(self.stop_on_error(result))
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let remaining = if self.done {
            0
        } else {
            self.back_inclusive
                .saturating_sub(self.front)
                .saturating_add(1)
        };
        (0, Some(remaining))
    }
}

impl DoubleEndedIterator for CanonicalHistoryCursor<'_> {
    fn next_back(&mut self) -> Option<Self::Item> {
        if self.done {
            return None;
        }
        let height = NonZeroUsize::new(self.back_inclusive)
            .expect("a canonical history cursor ends at a non-zero height");
        if self.front == self.back_inclusive {
            self.done = true;
        } else {
            self.back_inclusive -= 1;
        }
        let result = self.source.block(height);
        Some(self.stop_on_error(result))
    }
}

impl std::iter::FusedIterator for CanonicalHistoryCursor<'_> {}

#[cfg(test)]
mod admission_tests;
#[cfg(test)]
mod adopted_history_tests;

#[cfg(test)]
mod transaction_page_tests {
    use super::*;
    use crate::{
        state::{State, StateReadOnly, World},
        sumeragi::{
            certified_chain::AdoptedTairaStore,
            test_chain::{CertifiedTestChain, TestChainConfig},
        },
    };
    use std::ops::ControlFlow;

    fn three_block_chain() -> CertifiedTestChain {
        let mut chain =
            CertifiedTestChain::start(TestChainConfig::new(World::new(), 1_000)).unwrap();
        chain.commit(Vec::new());
        chain.commit(Vec::new());
        chain
    }

    #[test]
    fn transaction_page_resumes_with_one_physical_read_per_height() {
        let chain = three_block_chain();
        assert_page_resumption(chain.state(), chain.kura(), 0);
    }

    #[test]
    #[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
    fn adopted_transaction_pages_respect_the_archive_floor() {
        let store = AdoptedTairaStore::new(3, 3);
        assert_page_resumption(store.state(), store.kura(), store.last_archived());
    }

    fn assert_page_resumption(state: &State, kura: &Kura, last_archived: u64) {
        let view = state.view();
        let source = view.canonical_history();
        let checkpoints = kura.history_checkpoints();
        let first = kura.first_readable_height();
        assert_eq!(first.get() as u64, last_archived + 1);
        let tip = first.get() + 2;
        // Refuse the second body both within a page and on its cold ancestry.
        for last in [tip, tip - 1] {
            checkpoints.clear();
            let mut admissions = 0;
            let mut visited = Vec::new();
            let result = source.visit_transaction_page_from_checkpoints(
                first,
                NonZeroUsize::new(last).unwrap(),
                |_, _| {
                    admissions += 1;
                    if admissions > 1 {
                        return Err(QueryExecutionFail::GasBudgetExceeded.into());
                    }
                    Ok(())
                },
                |receipt| {
                    visited.push(receipt.height());
                    Ok(ControlFlow::Continue(()))
                },
            );
            assert!(matches!(
                result,
                Err(ExecutionAttemptError::Rejected(
                    QueryExecutionFail::GasBudgetExceeded
                ))
            ));
            assert_eq!(visited.len(), usize::from(last == tip));
            // Exact, adjacent single-height requests must not reread the child.
            for height in (first.get()..tip).rev() {
                let at = NonZeroUsize::new(height).unwrap();
                kura.reset_canonical_query_reads_for_test();
                let exhausted = source
                    .visit_transaction_page_from_checkpoints(
                        at,
                        at,
                        |_, _| Ok(()),
                        |receipt| {
                            visited.push(receipt.height());
                            Ok(ControlFlow::Continue(()))
                        },
                    )
                    .unwrap();
                assert!(exhausted);
                assert_eq!(kura.canonical_query_reads_for_test().0, 1);
            }
            assert!(
                visited
                    .into_iter()
                    .eq((first.get()..=last).rev().map(|n| n as u64))
            );
            assert!(checkpoints.candidates(1, last_archived).is_empty());
        }
        // Deterministically metered readers still begin at the original tip.
        kura.reset_canonical_query_reads_for_test();
        source.executed_receipt(first, |_, _| Ok(())).unwrap();
        assert_eq!(kura.canonical_query_reads_for_test().0, 3);
    }

    #[test]
    fn transaction_page_parent_identity_does_not_replace_the_body() {
        let store = crate::kura::tests::CanonicalQueryStore::from_chain(three_block_chain());
        let view = store.state.view();
        let source = view.canonical_history();
        let child = NonZeroUsize::new(3).unwrap();
        let parent = NonZeroUsize::new(2).unwrap();
        store.kura.history_checkpoints().clear();
        source
            .visit_transaction_page_from_checkpoints(
                child,
                child,
                |_, _| Ok(()),
                |_| Ok(ControlFlow::Continue(())),
            )
            .unwrap();
        store.corrupt_body(parent);
        store.kura.reset_canonical_query_reads_for_test();
        let result = source.visit_transaction_page_from_checkpoints(
            parent,
            parent,
            |_, _| Ok(()),
            |_| panic!("corrupt parent reached the page"),
        );
        assert!(matches!(result, Err(ExecutionAttemptError::Rejected(_))));
        assert_eq!(store.kura.canonical_query_reads_for_test().0, 1);
    }
}

/// Keep the height of a committed transaction only if its block is archived.
fn archived_height(kura: &Kura, committed: Option<NonZeroUsize>) -> Option<NonZeroUsize> {
    committed.filter(|height| *height < kura.first_readable_height())
}
impl StateView<'_> {
    pub(in crate::state) fn archived_transaction_height_value(
        &self,
        hash: &HashOf<TransactionEntrypoint>,
    ) -> Option<NonZeroUsize> {
        archived_height(self.kura, self.transactions.get(hash))
    }
}
impl StateBlock<'_> {
    pub(in crate::state) fn archived_transaction_height_value(
        &self,
        hash: &HashOf<TransactionEntrypoint>,
    ) -> Option<NonZeroUsize> {
        archived_height(self.kura, self.transactions.get(hash))
    }
}
impl StateQueryView<'_> {
    pub(in crate::state) fn archived_transaction_height_value(
        &self,
        hash: &HashOf<TransactionEntrypoint>,
    ) -> Option<NonZeroUsize> {
        archived_height(self.kura, self.transactions.view().get(hash))
    }
}
impl StateTransaction<'_, '_> {
    pub(in crate::state) fn archived_transaction_height_value(
        &self,
        hash: &HashOf<TransactionEntrypoint>,
    ) -> Option<NonZeroUsize> {
        archived_height(self.kura, self.transactions.get(hash))
    }
}

impl CanonicalHistorySource<'_> {
    /// The shared receipt-to-original-ancestry relation, after canonical hash/height admission.
    /// These expected values come only from an opaque native tip or its verified child header.
    pub(crate) fn require_native_execution_link(
        receipt: &crate::sumeragi::certified_chain::CommittedBlock,
        expected_core: iroha_sumeragi::types::Hash32,
        expected_result: iroha_sumeragi::types::Hash32,
    ) -> Result<(), ExecutionAttemptError<QueryExecutionFail>> {
        if receipt.core_hash() != expected_core || receipt.result() != expected_result {
            return Err(QueryExecutionFail::Conversion(format!(
                "native header or R differs from authenticated execution ancestry at {}",
                receipt.height()
            ))
            .into());
        }
        Ok(())
    }
}
