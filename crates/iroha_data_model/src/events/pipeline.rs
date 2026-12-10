//! Pipeline events.
//!
//! # Trigger use cases
//!
//! Pipeline events are also the filter surface of *pipeline triggers*. Only a small,
//! deterministic subset is dispatched to them, because trigger execution happens inside
//! block execution and every peer must derive the same set:
//!
//! - `TransactionEvent` with [`TransactionStatus::Approved`] — react to a transaction that
//!   became state, e.g. auto-settle a fee, release an escrow, or emit an off-chain
//!   notification for a confirmed transfer.
//! - `TransactionEvent` with [`TransactionStatus::Rejected`] — compensate for a failed
//!   intent, e.g. refund a prepaid order, un-reserve inventory, or page an operator when a
//!   settlement transaction is rejected by validation.
//! - `BlockEvent` with [`BlockStatus::Approved`] — post-commit bookkeeping that must be
//!   reproducible from the block itself, e.g. rotate a per-block counter, checkpoint a
//!   rolling aggregate, or trigger housekeeping once a block is accepted by every peer.
//!
//! `Queued`/`Expired` transaction statuses and every other block status are node-local or
//! already superseded by execution time, so they are never dispatched; registering a
//! filter that only matches them is rejected instead of silently storing a dead trigger.
//! See [`PipelineEventFilterBox::nondeterministic_dispatch_reason`].
use std::{boxed::Box, format, num::NonZeroU64, string::String, vec::Vec};

use iroha_crypto::HashOf;
use iroha_data_model_derive::model;
use iroha_macro::FromVariant;
use iroha_schema::IntoSchema;
use norito::codec::{Decode, Encode};

pub use self::model::*;
use crate::{
    block::{BlockHeader, consensus::ExecWitnessMsg},
    merge::MergeLedgerEntry,
    nexus::{DataSpaceId, LaneId},
    transaction::SignedTransaction,
};

#[model]
mod model {
    use getset::{CopyGetters, Getters};

    use super::*;

    #[derive(Debug, Clone, PartialEq, Eq, FromVariant, Decode, Encode, IntoSchema)]
    #[cfg_attr(any(feature = "ffi_export", feature = "ffi_import"), ffi_type(opaque))]
    pub enum PipelineEventBox {
        Transaction(TransactionEvent),
        Block(BlockEvent),
        /// Warning emitted by the pipeline (non-forking informational signal).
        Warning(PipelineWarning),
        /// Merge-ledger entry committed by the merge committee.
        Merge(MergeLedgerEvent),
        /// Execution witness produced after block execution.
        Witness(super::ExecWitnessMsg),
    }

    #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Getters, Decode, Encode, IntoSchema)]
    #[cfg_attr(any(feature = "ffi_export", feature = "ffi_import"), ffi_type)]
    #[getset(get = "pub")]
    pub struct BlockEvent {
        pub header: BlockHeader,
        pub status: BlockStatus,
    }

    #[derive(
        Debug,
        Clone,
        PartialEq,
        Eq,
        PartialOrd,
        Ord,
        CopyGetters,
        Getters,
        Decode,
        Encode,
        IntoSchema,
    )]
    #[cfg_attr(any(feature = "ffi_export", feature = "ffi_import"), ffi_type)]
    pub struct TransactionEvent {
        #[getset(get = "pub")]
        pub hash: HashOf<SignedTransaction>,
        #[getset(get_copy = "pub")]
        pub block_height: Option<NonZeroU64>,
        #[getset(get_copy = "pub")]
        pub lane_id: LaneId,
        #[getset(get_copy = "pub")]
        pub dataspace_id: DataSpaceId,
        #[getset(get = "pub")]
        pub status: TransactionStatus,
    }

    /// Report of block's status in the pipeline
    #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Decode, Encode, IntoSchema)]
    #[cfg_attr(any(feature = "ffi_export", feature = "ffi_import"), ffi_type(opaque))]
    pub enum BlockStatus {
        /// Block created (only emitted by the leader node)
        Created,
        /// Block was approved to participate in consensus
        Approved,
        /// Block was rejected by consensus
        Rejected(crate::block::error::BlockRejectionReason),
        /// Block has passed consensus successfully
        Committed,
        /// Changes have been reflected in the WSV
        Applied,
    }

    /// Pipeline warning payload.
    #[derive(Debug, Clone, PartialEq, Eq, Decode, Encode, IntoSchema)]
    #[cfg_attr(any(feature = "ffi_export", feature = "ffi_import"), ffi_type(opaque))]
    pub struct PipelineWarning {
        /// Block header associated with the warning.
        pub header: BlockHeader,
        /// Machine-readable warning kind.
        pub kind: String,
        /// Human-readable details.
        pub details: String,
    }

    /// Merge-ledger entry that was appended to persistent storage.
    #[derive(Debug, Clone, PartialEq, Eq, Decode, Encode, IntoSchema)]
    #[cfg_attr(any(feature = "ffi_export", feature = "ffi_import"), ffi_type)]
    pub struct MergeLedgerEvent {
        /// Merge-ledger entry payload.
        pub entry: MergeLedgerEntry,
    }

    /// Report of transaction's status in the pipeline
    #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Decode, Encode, IntoSchema)]
    #[cfg_attr(any(feature = "ffi_export", feature = "ffi_import"), ffi_type(opaque))]
    pub enum TransactionStatus {
        /// Transaction was received and enqueued
        Queued,
        /// Transaction was dropped(not stored in a block)
        Expired,
        /// Transaction was stored in the block as valid
        Approved,
        /// Transaction was stored in the block as invalid
        Rejected(Box<crate::transaction::error::TransactionRejectionReason>),
    }

    #[derive(
        Debug, Clone, PartialEq, Eq, PartialOrd, Ord, FromVariant, Decode, Encode, IntoSchema,
    )]
    #[cfg_attr(any(feature = "ffi_export", feature = "ffi_import"), ffi_type)]
    pub enum PipelineEventFilterBox {
        Transaction(TransactionEventFilter),
        Block(BlockEventFilter),
        Merge(MergeLedgerEventFilter),
        Witness(WitnessEventFilter),
    }

    #[derive(
        Debug,
        Clone,
        PartialEq,
        Eq,
        PartialOrd,
        Ord,
        Default,
        CopyGetters,
        Getters,
        Decode,
        Encode,
        IntoSchema,
    )]
    #[cfg_attr(any(feature = "ffi_export", feature = "ffi_import"), ffi_type)]
    pub struct BlockEventFilter {
        #[getset(get_copy = "pub")]
        pub height: Option<NonZeroU64>,
        #[getset(get = "pub")]
        pub status: Option<BlockStatus>,
    }

    #[derive(
        Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Default, Getters, Decode, Encode, IntoSchema,
    )]
    #[cfg_attr(any(feature = "ffi_export", feature = "ffi_import"), ffi_type)]
    pub struct TransactionEventFilter {
        #[getset(get = "pub")]
        pub hash: Option<HashOf<SignedTransaction>>,
        #[getset(get_copy = "pub")]
        pub block_height: Option<Option<NonZeroU64>>,
        #[getset(get_copy = "pub")]
        pub lane_id: Option<LaneId>,
        #[getset(get_copy = "pub")]
        pub dataspace_id: Option<DataSpaceId>,
        #[getset(get = "pub")]
        pub status: Option<TransactionStatus>,
    }

    /// Filter merge-ledger events by epoch.
    #[derive(
        Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Default, Getters, Decode, Encode, IntoSchema,
    )]
    #[cfg_attr(any(feature = "ffi_export", feature = "ffi_import"), ffi_type)]
    pub struct MergeLedgerEventFilter {
        #[getset(get_copy = "pub")]
        pub epoch_id: Option<u64>,
    }

    /// Filter witness events by block metadata.
    #[derive(
        Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Default, Getters, Decode, Encode, IntoSchema,
    )]
    #[cfg_attr(any(feature = "ffi_export", feature = "ffi_import"), ffi_type)]
    #[getset(get = "pub")]
    pub struct WitnessEventFilter {
        /// Block hash associated with the witness event.
        pub block_hash: Option<HashOf<BlockHeader>>,
        #[getset(get_copy = "pub")]
        /// Optional block height filter.
        pub height: Option<NonZeroU64>,
        #[getset(get_copy = "pub")]
        /// Optional view filter.
        pub view: Option<u64>,
    }

    impl MergeLedgerEventFilter {
        /// Match only merge-ledger events for the given epoch identifier.
        #[must_use]
        pub fn for_epoch(mut self, epoch_id: u64) -> Self {
            self.epoch_id = Some(epoch_id);
            self
        }
    }

    impl WitnessEventFilter {
        /// Match only witnesses for the given block hash.
        #[must_use]
        pub fn for_block_hash(mut self, block_hash: HashOf<BlockHeader>) -> Self {
            self.block_hash = Some(block_hash);
            self
        }

        /// Match only witnesses at the specified block height.
        #[must_use]
        pub fn for_height(mut self, height: NonZeroU64) -> Self {
            self.height = Some(height);
            self
        }

        /// Match only witnesses emitted in the specified view.
        #[must_use]
        pub fn for_view(mut self, view: u64) -> Self {
            self.view = Some(view);
            self
        }

        /// Returns `true` when the witness event satisfies the stored filter predicates.
        pub fn matches(&self, event: &super::ExecWitnessMsg) -> bool {
            self.block_hash
                .as_ref()
                .is_none_or(|hash| hash == &event.block_hash)
                && self.height.is_none_or(|h| h.get() == event.height)
                && self.view.is_none_or(|v| v == event.view)
        }
    }
}

#[cfg(feature = "json")]
impl_json_via_norito_bytes!(
    PipelineEventBox,
    BlockEvent,
    TransactionEvent,
    BlockStatus,
    PipelineWarning,
    TransactionStatus,
    PipelineEventFilterBox,
    BlockEventFilter,
    TransactionEventFilter,
    MergeLedgerEvent,
    MergeLedgerEventFilter,
    ExecWitnessMsg,
    WitnessEventFilter
);

#[cfg(test)]
#[cfg(feature = "transparent_api")]
mod getter_tests {
    use iroha_crypto::Hash;
    use nonzero_ext::nonzero;

    use super::*;

    #[test]
    fn transaction_event_filter_block_height_getter_works() {
        let h = HashOf::from_untyped_unchecked(Hash::prehashed([0u8; Hash::LENGTH]));
        let filter = TransactionEventFilter::default()
            .for_hash(h)
            .for_status(TransactionStatus::Queued)
            .for_block_height(Some(nonzero!(42_u64)));

        // Use generated getters where available
        assert!(filter.hash().is_some());
        assert!(filter.status().is_some());
        // Access the field directly to avoid name clash with getter generation
        assert_eq!(filter.block_height, Some(Some(nonzero!(42_u64))));
    }
}

impl BlockEventFilter {
    /// Construct new instance
    #[must_use]
    pub const fn new() -> Self {
        Self {
            height: None,
            status: None,
        }
    }

    /// Match only block with the given height
    #[must_use]
    pub fn for_height(mut self, height: NonZeroU64) -> Self {
        self.height = Some(height);
        self
    }

    /// Match only block with the given status
    #[must_use]
    pub fn for_status(mut self, status: BlockStatus) -> Self {
        self.status = Some(status);
        self
    }

    #[cfg(feature = "transparent_api")]
    fn status_matches(filter: Option<&BlockStatus>, event: BlockStatus) -> bool {
        match filter {
            None => true,
            Some(BlockStatus::Rejected(reason)) => match event {
                BlockStatus::Rejected(_)
                    if *reason
                        == crate::block::error::BlockRejectionReason::ConsensusBlockRejection =>
                {
                    true
                }
                BlockStatus::Rejected(actual) => reason == &actual,
                _ => false,
            },
            Some(expected) => *expected == event,
        }
    }
}

impl TransactionEventFilter {
    /// Construct new instance
    #[must_use]
    pub const fn new() -> Self {
        Self {
            hash: None,
            block_height: None,
            lane_id: None,
            dataspace_id: None,
            status: None,
        }
    }

    /// Match only transactions with the given block height
    #[must_use]
    pub fn for_block_height(mut self, block_height: Option<NonZeroU64>) -> Self {
        self.block_height = Some(block_height);
        self
    }

    /// Match only transactions with the given hash
    #[must_use]
    pub fn for_hash(mut self, hash: HashOf<SignedTransaction>) -> Self {
        self.hash = Some(hash);
        self
    }

    /// Match only transactions with the given status
    #[must_use]
    pub fn for_status(mut self, status: TransactionStatus) -> Self {
        self.status = Some(status);
        self
    }

    /// Match only transactions scheduled on the given lane.
    #[must_use]
    pub fn for_lane_id(mut self, lane_id: LaneId) -> Self {
        self.lane_id = Some(lane_id);
        self
    }

    /// Match only transactions targeting the given dataspace.
    #[must_use]
    pub fn for_dataspace_id(mut self, dataspace_id: DataSpaceId) -> Self {
        self.dataspace_id = Some(dataspace_id);
        self
    }

    // Getter is provided by `getset(get_copy = "pub")` above: `fn block_height(&self)`.
}

#[cfg(feature = "transparent_api")]
impl TransactionEventFilter {
    fn field_matches<T: Eq>(filter: Option<&T>, event: &T) -> bool {
        filter.is_none_or(|field| field == event)
    }
}

#[cfg(feature = "transparent_api")]
impl BlockEventFilter {
    fn field_matches<T: Eq>(filter: Option<&T>, event: &T) -> bool {
        filter.is_none_or(|field| field == event)
    }
}

#[cfg(feature = "transparent_api")]
impl super::EventFilter for PipelineEventFilterBox {
    type Event = PipelineEventBox;

    /// Check if `self` accepts the `event`.
    #[inline]
    fn matches(&self, event: &PipelineEventBox) -> bool {
        match (self, event) {
            (Self::Block(block_filter), PipelineEventBox::Block(block_event)) => [
                BlockEventFilter::field_matches(
                    block_filter.height.as_ref(),
                    &block_event.header.height,
                ),
                BlockEventFilter::status_matches(block_filter.status.as_ref(), block_event.status),
            ]
            .into_iter()
            .all(core::convert::identity),
            (
                Self::Transaction(transaction_filter),
                PipelineEventBox::Transaction(transaction_event),
            ) => [
                TransactionEventFilter::field_matches(
                    transaction_filter.hash.as_ref(),
                    &transaction_event.hash,
                ),
                TransactionEventFilter::field_matches(
                    transaction_filter.block_height.as_ref(),
                    &transaction_event.block_height,
                ),
                TransactionEventFilter::field_matches(
                    transaction_filter.lane_id.as_ref(),
                    &transaction_event.lane_id,
                ),
                TransactionEventFilter::field_matches(
                    transaction_filter.dataspace_id.as_ref(),
                    &transaction_event.dataspace_id,
                ),
                TransactionEventFilter::field_matches(
                    transaction_filter.status.as_ref(),
                    &transaction_event.status,
                ),
            ]
            .into_iter()
            .all(core::convert::identity),
            (Self::Merge(merge_filter), PipelineEventBox::Merge(merge_event)) => merge_filter
                .epoch_id
                .is_none_or(|epoch| epoch == merge_event.entry.epoch_id),
            (Self::Witness(filter), PipelineEventBox::Witness(event)) => filter.matches(event),
            _ => false,
        }
    }
}

impl TransactionStatus {
    /// Whether this status is a pure function of the committed block.
    ///
    /// Only these statuses are ever handed to on-chain triggers: every peer derives
    /// `Approved`/`Rejected` for a transaction from the same block payload, so trigger
    /// execution cannot diverge across peers. `Queued` and `Expired` describe a node's
    /// local mempool and are therefore emitted to subscribers only.
    #[must_use]
    pub fn is_deterministic(&self) -> bool {
        matches!(self, Self::Approved | Self::Rejected(_))
    }
}

impl BlockStatus {
    /// Whether this status is a pure function of the block *and* observable during the
    /// block execution phase in which triggers run.
    ///
    /// `Approved` is derived from block validation on every peer, so it is the one block
    /// status a trigger may observe. `Created` is proposer-local, `Rejected` means the
    /// block never became state, and `Committed`/`Applied` are only observed once
    /// execution has already finished — none of them are dispatched to triggers.
    #[must_use]
    pub fn is_deterministic(&self) -> bool {
        matches!(self, Self::Approved)
    }
}

impl PipelineEventFilterBox {
    /// Why this filter may not be registered as a trigger filter, if it may not.
    ///
    /// Registration rejects filters that can only ever match pipeline statuses which are
    /// never dispatched to triggers, so that a registration never silently stores a
    /// trigger that can never fire.
    ///
    /// Filtering on `lane_id`/`dataspace_id` is rejected as well: trigger events are
    /// canonicalised to the universal lane and dataspace so that block validation and
    /// block replay derive byte-identical trigger arguments, while the queue's routing
    /// decision is node-local.
    #[must_use]
    pub fn nondeterministic_dispatch_reason(&self) -> Option<&'static str> {
        match self {
            Self::Transaction(filter) => {
                if filter.lane_id.is_some() || filter.dataspace_id.is_some() {
                    return Some(
                        "pipeline trigger filters may not match on lane_id/dataspace_id; \
                         trigger events are canonicalised to the universal lane and dataspace",
                    );
                }
                // An unset status is a wildcard over whatever is dispatched, which is
                // exactly the deterministic set, so it stays registrable.
                filter
                    .status
                    .as_ref()
                    .is_some_and(|status| !status.is_deterministic())
                    .then_some(
                        "pipeline trigger filters may only match transaction status Approved or Rejected",
                    )
            }
            Self::Block(filter) => filter
                .status
                .as_ref()
                .is_some_and(|status| !status.is_deterministic())
                .then_some("pipeline trigger filters may only match block status Approved"),
            Self::Merge(_) => Some("merge-ledger pipeline events are not dispatched to triggers"),
            Self::Witness(_) => {
                Some("execution-witness pipeline events are not dispatched to triggers")
            }
        }
    }
}

/// Exports common structs and enums from this module.
pub mod prelude {
    pub use super::{
        BlockEvent, BlockStatus, MergeLedgerEvent, MergeLedgerEventFilter, PipelineEventBox,
        PipelineEventFilterBox, TransactionEvent, TransactionStatus, WitnessEventFilter,
    };
}

#[cfg(test)]
#[cfg(feature = "transparent_api")]
mod tests {
    use std::vec::Vec;

    use iroha_crypto::Hash;
    use nonzero_ext::nonzero;

    use super::{super::EventFilter, *};
    use crate::{
        ValidationFail, merge::MergeQuorumCertificate,
        transaction::error::TransactionRejectionReason::*,
    };

    impl BlockHeader {
        fn dummy(height: NonZeroU64) -> Self {
            let merkle_root = HashOf::from_untyped_unchecked(Hash::prehashed([1_u8; Hash::LENGTH]));
            Self {
                height,
                prev_block_hash: None,
                merkle_root: Some(merkle_root),
                result_merkle_root: None,
                da_proof_policies_hash: None,
                da_commitments_hash: None,
                da_pin_intents_hash: None,
                prev_roster_evidence_hash: None,
                execution_context_hash: None,
                sccp_commitment_root: None,
                creation_time_ms: 0,
                view_change_index: 0,
                confidential_features: None,
            }
        }
    }
    fn sample_pipeline_events() -> Vec<PipelineEventBox> {
        let merge_entry = MergeLedgerEntry {
            epoch_id: 42,
            lane_snapshots: vec![crate::merge::MergeLaneSnapshot {
                lane_id: LaneId::SINGLE,
                dataspace_id: DataSpaceId::UNIVERSAL,
                lane_block_height: 9,
                tip_hash: HashOf::from_untyped_unchecked(Hash::prehashed([3_u8; Hash::LENGTH])),
                merge_hint_root: Hash::new(b"hint"),
            }],
            global_state_root: Hash::new(b"global"),
            merge_qc: MergeQuorumCertificate::new(
                7,
                42,
                vec![0x01],
                vec![0xAA],
                Hash::new(b"digest"),
            ),
        };

        let tx_queued: PipelineEventBox = TransactionEvent {
            hash: HashOf::from_untyped_unchecked(Hash::prehashed([0_u8; Hash::LENGTH])),
            block_height: None,
            lane_id: LaneId::SINGLE,
            dataspace_id: DataSpaceId::UNIVERSAL,
            status: TransactionStatus::Queued,
        }
        .into();
        let tx_rejected: PipelineEventBox = TransactionEvent {
            hash: HashOf::from_untyped_unchecked(Hash::prehashed([0_u8; Hash::LENGTH])),
            block_height: Some(nonzero!(3_u64)),
            lane_id: LaneId::SINGLE,
            dataspace_id: DataSpaceId::UNIVERSAL,
            status: TransactionStatus::Rejected(Box::new(Validation(ValidationFail::TooComplex))),
        }
        .into();
        let tx_approved: PipelineEventBox = TransactionEvent {
            hash: HashOf::from_untyped_unchecked(Hash::prehashed([2_u8; Hash::LENGTH])),
            block_height: None,
            lane_id: LaneId::SINGLE,
            dataspace_id: DataSpaceId::UNIVERSAL,
            status: TransactionStatus::Approved,
        }
        .into();
        let block_committed: PipelineEventBox = BlockEvent {
            header: BlockHeader::dummy(nonzero!(7_u64)),
            status: BlockStatus::Committed,
        }
        .into();
        let merge_event: PipelineEventBox = MergeLedgerEvent { entry: merge_entry }.into();
        let witness_event: PipelineEventBox = ExecWitnessMsg {
            block_hash: HashOf::from_untyped_unchecked(Hash::prehashed([4_u8; Hash::LENGTH])),
            height: 2,
            view: 1,
            epoch: 0,
            witness: crate::block::consensus::ExecWitness {
                reads: Vec::new(),
                writes: Vec::new(),
                fastpq_transcripts: Vec::new(),
                fastpq_batches: Vec::new(),
            },
        }
        .into();

        let events = vec![
            tx_queued.clone(),
            tx_rejected.clone(),
            tx_approved.clone(),
            block_committed.clone(),
            merge_event.clone(),
            witness_event.clone(),
        ];

        events
    }

    fn apply_filter(
        events: &[PipelineEventBox],
        filter: &PipelineEventFilterBox,
    ) -> Vec<PipelineEventBox> {
        events
            .iter()
            .filter(|event| filter.matches(event))
            .cloned()
            .collect()
    }

    #[test]
    fn transaction_filters_match_expected_hashes() {
        let events = sample_pipeline_events();
        let filter: PipelineEventFilterBox = TransactionEventFilter::default()
            .for_hash(HashOf::from_untyped_unchecked(Hash::prehashed(
                [0_u8; Hash::LENGTH],
            )))
            .into();

        let matched = apply_filter(&events, &filter);
        assert_eq!(matched, vec![events[0].clone(), events[1].clone()]);
    }

    #[test]
    fn block_filters_match_committed_events() {
        let events = sample_pipeline_events();
        let filter: PipelineEventFilterBox = BlockEventFilter::default().into();

        let matched = apply_filter(&events, &filter);
        assert_eq!(matched, vec![events[3].clone()]);
    }

    #[test]
    fn transaction_filters_match_other_hash() {
        let events = sample_pipeline_events();
        let filter: PipelineEventFilterBox = TransactionEventFilter::default()
            .for_hash(HashOf::from_untyped_unchecked(Hash::prehashed(
                [2_u8; Hash::LENGTH],
            )))
            .into();

        let matched = apply_filter(&events, &filter);
        assert_eq!(matched, vec![events[2].clone()]);
    }

    #[test]
    fn merge_filters_match_epoch() {
        let events = sample_pipeline_events();
        let filter: PipelineEventFilterBox = MergeLedgerEventFilter::default().for_epoch(42).into();

        let matched = apply_filter(&events, &filter);
        assert_eq!(matched, vec![events[4].clone()]);
    }

    #[test]
    fn witness_filters_match_metadata() {
        let events = sample_pipeline_events();
        let filter: PipelineEventFilterBox = WitnessEventFilter::default()
            .for_block_hash(HashOf::from_untyped_unchecked(Hash::prehashed(
                [4_u8; Hash::LENGTH],
            )))
            .for_height(nonzero!(2_u64))
            .for_view(1)
            .into();

        let matched = apply_filter(&events, &filter);
        assert_eq!(matched, vec![events[5].clone()]);
    }

    #[test]
    fn only_in_block_transaction_statuses_are_deterministic() {
        let rejected = crate::transaction::error::TransactionRejectionReason::Validation(
            ValidationFail::InternalError("boom".to_owned()),
        );
        assert!(TransactionStatus::Approved.is_deterministic());
        assert!(TransactionStatus::Rejected(Box::new(rejected)).is_deterministic());

        assert!(!TransactionStatus::Queued.is_deterministic());
        assert!(!TransactionStatus::Expired.is_deterministic());
    }

    #[test]
    fn only_block_approved_is_deterministic() {
        assert!(BlockStatus::Approved.is_deterministic());

        assert!(!BlockStatus::Created.is_deterministic());
        assert!(!BlockStatus::Committed.is_deterministic());
        assert!(!BlockStatus::Applied.is_deterministic());
        assert!(
            !BlockStatus::Rejected(crate::block::error::BlockRejectionReason::EmptyBlock)
                .is_deterministic()
        );
    }

    #[test]
    fn registration_accepts_deterministic_pipeline_filters() {
        let rejected_tx = crate::transaction::error::TransactionRejectionReason::Validation(
            ValidationFail::InternalError("boom".to_owned()),
        );
        let accepted: Vec<PipelineEventFilterBox> = vec![
            TransactionEventFilter::new().into(),
            TransactionEventFilter::new()
                .for_status(TransactionStatus::Approved)
                .into(),
            TransactionEventFilter::new()
                .for_status(TransactionStatus::Rejected(Box::new(rejected_tx)))
                .into(),
            BlockEventFilter::default().into(),
            BlockEventFilter::default()
                .for_status(BlockStatus::Approved)
                .into(),
        ];

        for filter in accepted {
            assert_eq!(
                filter.nondeterministic_dispatch_reason(),
                None,
                "filter {filter:?} must be registrable"
            );
        }
    }

    #[test]
    fn registration_rejects_filters_that_can_never_fire() {
        let rejected: Vec<PipelineEventFilterBox> = vec![
            TransactionEventFilter::new()
                .for_status(TransactionStatus::Queued)
                .into(),
            TransactionEventFilter::new()
                .for_status(TransactionStatus::Expired)
                .into(),
            TransactionEventFilter::new()
                .for_status(TransactionStatus::Approved)
                .for_lane_id(LaneId::SINGLE)
                .into(),
            BlockEventFilter::default()
                .for_status(BlockStatus::Created)
                .into(),
            BlockEventFilter::default()
                .for_status(BlockStatus::Committed)
                .into(),
            BlockEventFilter::default()
                .for_status(BlockStatus::Applied)
                .into(),
            MergeLedgerEventFilter::default().into(),
            WitnessEventFilter::default().into(),
        ];

        for filter in rejected {
            assert!(
                filter.nondeterministic_dispatch_reason().is_some(),
                "filter {filter:?} must be rejected at registration"
            );
        }
    }

    #[test]
    fn nondeterministic_dispatch_reason_names_the_offending_field() {
        let reason = PipelineEventFilterBox::Transaction(
            TransactionEventFilter::new().for_status(TransactionStatus::Queued),
        )
        .nondeterministic_dispatch_reason()
        .expect("queued transaction status is not dispatchable");
        assert!(reason.contains("Approved or Rejected"), "{reason}");

        let reason = PipelineEventFilterBox::Transaction(
            TransactionEventFilter::new().for_lane_id(LaneId::SINGLE),
        )
        .nondeterministic_dispatch_reason()
        .expect("lane pinning is not dispatchable");
        assert!(reason.contains("lane_id/dataspace_id"), "{reason}");
    }
}
