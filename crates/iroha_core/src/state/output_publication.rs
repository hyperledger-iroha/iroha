//! Exact local publication surface retained around verified finality preparation.
//!
//! The original MV scopes retain the immutable predecessor. This seal binds their
//! actual net changes, bounded runtime state and deferred publication effects
//! without scanning historical World or transaction membership. It is not finality
//! authority; only the output owner can retain it after verification.

use super::world_projection::{WorldPublicationDelta, hash_value};
use super::*;

/// Fold the local deferred slash surface using bounded inline hashes. This is a
/// local publication seal, not a wire-format or consensus commitment. Neither
/// the slash list nor any per-slash field list needs a temporary allocation.
fn slash_observability_hash(
    slashes: &[PendingPublicLaneSlashObservability],
) -> Result<Hash, String> {
    let mut folded = Hash::new(b"iroha:local-slash-publication:v1");
    for slash in slashes {
        let PendingPublicLaneSlashObservability {
            lane_id,
            #[cfg(feature = "telemetry")]
            previous_status,
            #[cfg(feature = "telemetry")]
            slashed_status,
            bonded_amount,
            pending_unbond_amount,
        } = slash;
        #[cfg(all(test, sumeragi_core_mutation = "HC902"))]
        let pending = hash_value(&())?;
        #[cfg(not(all(test, sumeragi_core_mutation = "HC902")))]
        let pending = hash_value(pending_unbond_amount.get())?;
        #[cfg(all(test, sumeragi_core_mutation = "HC902"))]
        let _ = pending_unbond_amount;
        let parts = [
            hash_value(lane_id)?,
            hash_value(bonded_amount.get())?,
            pending,
        ];
        #[cfg(feature = "telemetry")]
        let parts = (
            parts,
            [hash_value(previous_status)?, hash_value(slashed_status)?],
        );
        folded = hash_value(&(folded, parts))?;
    }
    hash_value(&(
        folded,
        u64::try_from(slashes.len()).map_err(|_| "slash count overflow")?,
    ))
}

#[cfg(test)]
std::thread_local! {
    /// Canonical event-buffer encodings performed by surface captures on this thread.
    static EXTERNAL_EVENT_DIGESTS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// Worker-local injection for the scoped event preparation unwind test.
    static PANIC_AFTER_RETENTION: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// First publication surfaces that actually consumed the early digest.
    pub(in crate::state) static STAGED_EVENT_HITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Borrow the actual event sequence for its World value hash. The V1 vector
/// has a count and one length-prefixed event per element. A small event can
/// supply its prefix and body in one traversal regardless of nesting depth.
struct PublicationEvents<'a>(&'a [EventBox]);

impl norito::core::SerializePayload for PublicationEvents<'_> {
    fn serialize(&self, writer: &mut norito::core::Encoder<'_>) -> Result<(), norito::Error> {
        use norito::core;
        if core::effective_layout() != core::WireLayout::Compact
            || core::encode_work_accounting_active()
            || core::decode_limits_active()
        {
            return core::write_element_slice(writer, self.0);
        }
        core::write_seq_len(
            writer,
            u64::try_from(self.0.len()).map_err(|_| norito::Error::LengthMismatch)?,
        )?;
        let mut scratch = [0; 2048];
        for event in self.0 {
            if let Some(bytes) = crate::sumeragi::commitment::small_event_bytes(event, &mut scratch)
            {
                core::write_len(writer, bytes.len() as u64)?;
                writer.write_all(bytes)?;
            } else {
                core::write_len_prefixed(writer, event)?;
            }
        }
        Ok(())
    }
}

/// Digest of the undelivered external events, plus the immutable payloads it hashed.
///
/// Equality compares only the digest, exactly as before. A first capture retains a
/// handle to every shared data payload it encoded and a copy of every time event. A
/// later capture against that seal skips re-encoding only when it proves it sees the
/// same contents: the same length, every data element's physical payload the retained
/// one, every time element equal to the retained copy, no active Norito meter and an
/// unchanged archive cap. A `SharedDataEvent` grants no mutable access and the retained
/// handle keeps its allocation alive, so equal payload addresses imply equal canonical
/// bytes; a time event is two plain integers whose derived equality is its encoding.
/// Any other element kind or difference recomputes the original digest, with the
/// original verdict and error.
#[derive(Debug)]
pub(in crate::state) struct ExternalEventSeal {
    digest: Hash,
    retained: Option<RetainedEventPayloads>,
}

/// Exact elements of one hashed event buffer and the codec cap it was hashed under.
#[derive(Debug)]
struct RetainedEventPayloads {
    archive_limit: u64,
    payloads: Vec<RetainedEvent>,
    /// An early vector retains its own scratch until after its last handle
    /// drops, including when it moves into the final publication surface.
    _early_credit: Option<iroha_allocation::AllocationCharge>,
}

/// The producer may lend its complete event cut only during source inventory.
/// That code visits the World journals but cannot emit or consume events.
/// Restore the very same allocation before event evidence, even on unwind.
struct InventoryEvents<'a, 'state> {
    /// The original producer, still in its sealing phase.
    state: &'a mut StateBlock<'state>,
    /// Actual pending vector, never a copy of the World.
    events: Vec<EventBox>,
}

impl Drop for InventoryEvents<'_, '_> {
    fn drop(&mut self) {
        // An inventory error may already have poisoned the carrier. Restore
        // the borrowed field directly, without reopening mutable execution.
        self.state
            .fields
            .as_mut()
            .expect("original inventory owner")
            .world
            .external_event_buf = std::mem::take(&mut self.events);
    }
}

/// One provisional digest and all the immutable payloads it actually hashed.
/// Neither a wire identity nor an event count suffices to consume it.
pub(in crate::state) struct StagedEvents {
    /// Address serialization profile of the worker.
    chain: u16,
    /// Moves straight into the existing first publication comparison.
    seal: ExternalEventSeal,
}

impl StagedEvents {
    /// Start the existing worker at the first complete event cut. Borrow
    /// only the payment run scratch, after the last run has retired. This
    /// cannot spend execution, event evidence, result or witness credit.
    pub(in crate::state) fn during_inventory<'state, T, E>(
        state: &mut StateBlock<'state>,
        pool: Option<&rayon::ThreadPool>,
        inventory: impl FnOnce(&mut StateBlock<'state>) -> Result<T, E>,
    ) -> Result<(T, Option<Self>), E> {
        use super::fastpq_quantity_capture::ordered::run::RunLedger;

        let (result, events) = Self::with_credit(state, pool, RunLedger::fund, inventory);
        Ok((result?, events))
    }

    /// Reserve the full backing before a worker may retain the first handle.
    /// A miss runs the original inventory and leaves hashing at first capture.
    fn with_credit<'state, T>(
        state: &mut StateBlock<'state>,
        pool: Option<&rayon::ThreadPool>,
        fund: impl FnOnce(usize) -> Option<iroha_allocation::AllocationReservation>,
        inventory: impl FnOnce(&mut StateBlock<'state>) -> T,
    ) -> (T, Option<Self>) {
        let count = state.world.external_event_buf.len();
        let Some(pool) = pool
            .filter(|pool| ExternalEventSeal::can_prepare(&state.world.external_event_buf, pool))
        else {
            return (inventory(state), None);
        };
        let Some(credit) = std::alloc::Layout::array::<RetainedEvent>(count)
            .ok()
            .and_then(|layout| fund(layout.size())?.try_split(layout).ok())
        else {
            return (inventory(state), None);
        };
        let chain = iroha_data_model::account::address::chain_discriminant();
        let mut cut = InventoryEvents {
            events: state.world.take_external_events(),
            state,
        };
        let InventoryEvents { state, events } = &mut cut;
        let (result, prepared) =
            ExternalEventSeal::prepare_during(events, Some(pool), || inventory(state));
        let staged = prepared.and_then(|mut seal| {
            seal.retained.as_mut()?._early_credit = Some(credit);
            Some(Self { chain, seal })
        });
        (result, staged)
    }

    /// Forward only a candidate to the binder, exactly as the ordinary
    /// worker does. The binder alone compares all ordered payloads and
    /// recomputes the digest on any difference before it can use the hash.
    pub(in crate::state) fn at_capture<T>(
        staged: Option<Self>,
        events: &[EventBox],
        pool: Option<&rayon::ThreadPool>,
        work: impl FnOnce() -> T,
    ) -> (T, Option<ExternalEventSeal>) {
        if let Some(staged) = staged
            && staged.chain == iroha_data_model::account::address::chain_discriminant()
            && ExternalEventSeal::unscoped()
            && staged.seal.retained.as_ref().is_some_and(|retained| {
                retained.archive_limit == norito::core::max_archive_len()
                    && retained.payloads.len() == events.len()
            })
        {
            return (work(), Some(staged.seal));
        }
        ExternalEventSeal::prepare_during(events, pool, work)
    }
}

/// One retained element: data by physical payload, time by value.
#[derive(Debug)]
enum RetainedEvent {
    Data(SharedDataEvent),
    Time(iroha_data_model::events::time::TimeEvent),
}

impl RetainedEvent {
    fn of(event: &EventBox) -> Option<Self> {
        match event {
            EventBox::Data(event) => Some(Self::Data(event.clone())),
            EventBox::Time(event) => Some(Self::Time(*event)),
            _ => None,
        }
    }

    fn is_same(&self, event: &EventBox) -> bool {
        match (self, event) {
            (Self::Data(retained), EventBox::Data(event)) => {
                let retained: &iroha_data_model::events::data::DataEvent = retained.as_ref();
                std::ptr::eq(retained, event.as_ref())
            }
            (Self::Time(retained), EventBox::Time(event)) => retained == event,
            _ => false,
        }
    }
}

impl PartialEq for ExternalEventSeal {
    fn eq(&self, other: &Self) -> bool {
        self.digest == other.digest
    }
}

impl ExternalEventSeal {
    /// Neither worker dispatch nor acceptance may cross a caller's codec scope.
    fn unscoped() -> bool {
        norito::core::unmetered_encode_root()
            && norito::core::effective_decode_flags().is_none()
            && !norito::core::prepaid_validation_active()
    }

    /// Both scheduling points require the ordinary event worker's eligibility.
    fn can_prepare(events: &[EventBox], pool: &rayon::ThreadPool) -> bool {
        events.len() >= 256 && pool.current_num_threads() > 1 && Self::unscoped()
    }

    /// Compute the ordered event digest alongside independent work on the State
    /// thread. Only immutable events cross threads. A worker miss is advisory:
    /// capture still reports the original first error at its ordinary position.
    pub(in crate::state) fn prepare_during<T>(
        events: &[EventBox],
        pool: Option<&rayon::ThreadPool>,
        work: impl FnOnce() -> T,
    ) -> (T, Option<Self>) {
        use iroha_data_model::account::address::{ChainDiscriminantGuard, chain_discriminant};

        let Some(pool) = pool.filter(|pool| Self::can_prepare(events, pool)) else {
            return (work(), None);
        };
        let profile = chain_discriminant();
        let mut prepared = None;
        let result = pool.in_place_scope(|scope| {
            let destination = &mut prepared;
            scope.spawn(move |_| {
                let _profile = ChainDiscriminantGuard::enter(profile);
                if Self::unscoped()
                    && let Some(retained) = RetainedEventPayloads::retain(events)
                    && let Ok(digest) = hash_value(&PublicationEvents(events))
                {
                    *destination = Some(Self {
                        digest,
                        retained: Some(retained),
                    });
                }
            });
            work()
        });
        (result, prepared)
    }

    /// Hash the block's complete event buffer as the original `Vec` value.
    fn capture(block: &StateBlock<'_>, prior: Option<&Self>) -> Result<Self, String> {
        let events = &block.world.external_event_buf;
        if let Some(prior) = prior
            && prior.hashed_same_payloads(events)
        {
            return Ok(Self {
                digest: prior.digest,
                retained: None,
            });
        }
        #[cfg(test)]
        EXTERNAL_EVENT_DIGESTS.with(|count| count.set(count.get() + 1));
        let digest = hash_value(&PublicationEvents(events))?;
        // Only a first capture becomes a reference seal; comparison captures are discarded.
        let retained = prior
            .is_none()
            .then(|| RetainedEventPayloads::retain(events))
            .flatten();
        Ok(Self { digest, retained })
    }

    fn hashed_same_payloads(&self, events: &[EventBox]) -> bool {
        let Some(retained) = self.retained.as_ref() else {
            return false;
        };
        retained.archive_limit == norito::core::max_archive_len()
            && !norito::core::decode_limits_active()
            && !norito::core::encode_work_accounting_active()
            && retained.payloads.len() == events.len()
            && retained
                .payloads
                .iter()
                .zip(events)
                .all(|(retained, event)| retained.is_same(event))
    }
}

impl RetainedEventPayloads {
    /// Retention is optional: any other element kind or an unavailable scratch vector
    /// leaves only the digest, and later captures recompute it.
    fn retain(events: &[EventBox]) -> Option<Self> {
        let mut payloads = Vec::new();
        payloads.try_reserve_exact(events.len()).ok()?;
        for event in events {
            payloads.push(RetainedEvent::of(event)?);
        }
        #[cfg(test)]
        if PANIC_AFTER_RETENTION.get() {
            std::panic::panic_any(193_u32);
        }
        Some(Self {
            archive_limit: norito::core::max_archive_len(),
            payloads,
            _early_credit: None,
        })
    }
}

/// Move-only comparison surface for one actual execution carrier.
#[derive(Debug, PartialEq)]
pub(in crate::state) struct FinalizedPublicationSurface {
    /// Recomputed in order, including every fallible hash and journal check.
    checks: PublicationChecks,
    chain_id: iroha_model_base::chain::ChainId,
    runtime: SnapshotNexusRuntime,
    runtime_preimage: Option<SnapshotNexusRuntime>,
    world_dataspaces: DataSpaceCatalog,
    previous_topology: Vec<PeerId>,
    next_topology: Vec<PeerId>,
    lane_catalog: LaneCatalog,
    dataspaces: DataSpaceCatalog,
    lane_config: iroha_config::parameters::actual::LaneConfig,
    routing: LaneRoutingPolicy,
    lane_incarnations: BTreeMap<LaneId, Hash>,
    lane_lineage: BTreeMap<LaneId, LaneIncarnationLineage>,
    lane_activation_heights: BTreeMap<LaneId, u64>,
    sample_history: VecDeque<AutoscaleSampleRecord>,
    axt_transitions: BTreeSet<DataSpaceId>,
    fee_receipt_sources: BTreeSet<[u8; 32]>,
}

/// Values that need projection on each verification. Large ordinary value
/// fields stay in the owning seal and are compared directly with the overlay.
#[derive(Debug, PartialEq)]
struct PublicationChecks {
    network_id: iroha_data_model::NetworkId,
    transactions: storage_transactions::TransactionsPublicationSurface,
    block_hashes: BlockHashSurface,
    native_execution_tip: Option<NativeExecutionTip>,
    #[expect(
        clippy::option_option,
        reason = "MV stores an optional native tip with an independent optional undo; unchanged, genesis absence, and a prior tip must remain distinct."
    )]
    native_execution_tip_preimage: Option<Option<NativeExecutionTip>>,
    state_journals: [mv::BlockPublicationIdentity; 4],
    state_preimages: [Option<Hash>; 2],
    lane_state: Hash,
    lane_state_seal: Option<Hash>,
    world: WorldPublicationDelta,
    world_journals: Vec<mv::BlockPublicationIdentity>,
    external_events: ExternalEventSeal,
    header: BlockHeader,
    execution_policy: [u8; 32],
    last_autoscale_transition: u64,
    manifests: [u8; 32],
    privacy: PrivacyOwnerIdentity,
    da_commitments: Option<(u64, Hash)>,
    da_pins: Option<(u64, Hash, Hash)>,
    lifecycle: Option<LifecycleSurface>,
    sample_history_dirty: bool,
    evaluated_fragment_count: Option<u64>,
    lifecycle_evaluated: bool,
    axt_counters: Hash,
    axt_ratchets_finalized: bool,
    slash_observability: Hash,
    #[cfg(feature = "telemetry")]
    parliament_observability: Hash,
}

/// Original tree family/predecessor and exact appended suffix.
#[derive(Debug, PartialEq)]
struct BlockHashSurface {
    predecessor:
        concread::bptree::BptreeMapRetainedPredecessor<usize, HashOf<BlockHeader>, BlockHashMode>,
    mode: mv::BlockMode,
    visible_len: usize,
    pending: Vec<HashOf<BlockHeader>>,
}
impl BlockHashSurface {
    fn capture(block: &BlockHashesBlock<'_>, expected: &BlockHashes) -> Result<Self, String> {
        if !std::ptr::eq(block.inner, expected) || block.visible_len > block.len() {
            return Err(
                "publication hash journal lost its original prefix or pending suffix".into(),
            );
        }
        Ok(Self {
            predecessor: block.work.predecessor().retain(),
            mode: block.mode,
            visible_len: block.visible_len,
            pending: block.pending().iter().copied().collect(),
        })
    }
}

/// The exact admitted graph is part of this local publication capability.
#[derive(Debug)]
struct PrivacyOwnerIdentity(LanePrivacyRegistry);
impl PartialEq for PrivacyOwnerIdentity {
    fn eq(&self, other: &Self) -> bool {
        LanePrivacyRegistry::ptr_eq(&self.0, &other.0)
    }
}

/// All inputs to the deferred catalog/geometry publication, including its undo.
#[derive(Debug, PartialEq)]
struct LifecycleSurface {
    previous_catalog: LaneCatalog,
    previous_dataspaces: DataSpaceCatalog,
    updated_dataspaces: DataSpaceCatalog,
    previous_routing: LaneRoutingPolicy,
    previous_autoscale: Vec<u64>,
    updated_catalog: LaneCatalog,
    previous_lane_config: iroha_config::parameters::actual::LaneConfig,
    updated_lane_config: iroha_config::parameters::actual::LaneConfig,
    previous_incarnations: BTreeMap<LaneId, Hash>,
    updated_incarnations: BTreeMap<LaneId, Hash>,
    previous_lineage: BTreeMap<LaneId, LaneIncarnationLineage>,
    updated_lineage: BTreeMap<LaneId, LaneIncarnationLineage>,
    previous_activation_heights: BTreeMap<LaneId, u64>,
    updated_activation_heights: BTreeMap<LaneId, u64>,
    lanes_to_reset: BTreeSet<LaneId>,
    replaced_lanes: BTreeSet<LaneId>,
    manifests: [u8; 32],
    privacy: PrivacyOwnerIdentity,
    plan: Hash,
    transition: PendingAutoscaleTransition,
    transition_height: u64,
    incarnation_root: Hash,
    runtime_catalog: Option<Hash>,
}

impl LifecycleSurface {
    fn capture(pending: &PendingAutoscaleLaneLifecycle) -> Result<Self, String> {
        // Exhaustive destructuring makes a new publication input a compile-time
        // obligation, rather than silently omitting it from this local seal.
        let PendingAutoscaleLaneLifecycle {
            catalog_update,
            updated_lane_manifests,
            updated_lane_privacy,
            plan,
            transition,
            transition_height,
            expected_incarnation_root,
            runtime_catalog,
        } = pending;
        let LaneLifecycleCatalogUpdate {
            previous_catalog,
            previous_dataspace_catalog,
            updated_dataspace_catalog,
            previous_routing_policy,
            previous_autoscale,
            updated_catalog,
            previous_lane_config,
            updated_lane_config,
            previous_lane_incarnations,
            updated_lane_incarnations,
            previous_lane_incarnation_lineage,
            updated_lane_incarnation_lineage,
            previous_lane_incarnation_activation_heights,
            updated_lane_incarnation_activation_heights,
            lanes_to_reset,
            replaced_lane_ids,
        } = catalog_update;
        let iroha_config::parameters::actual::Autoscale {
            enabled,
            min_lane_id,
            max_lane_id_exclusive,
            target_block_ms,
            scale_out_latency_ratio,
            scale_in_latency_ratio,
            scale_out_utilization_ratio,
            scale_in_utilization_ratio,
            scale_out_window_blocks,
            scale_in_window_blocks,
            cooldown_blocks,
            per_lane_target_tps,
            last_transition_height,
        } = previous_autoscale;
        Ok(Self {
            previous_catalog: previous_catalog.clone(),
            previous_dataspaces: previous_dataspace_catalog.clone(),
            updated_dataspaces: updated_dataspace_catalog.clone(),
            previous_routing: previous_routing_policy.clone(),
            previous_autoscale: vec![
                u64::from(*enabled),
                u64::from(min_lane_id.get()),
                u64::from(max_lane_id_exclusive.get()),
                target_block_ms.get(),
                scale_out_latency_ratio.to_bits(),
                scale_in_latency_ratio.to_bits(),
                scale_out_utilization_ratio.to_bits(),
                scale_in_utilization_ratio.to_bits(),
                u64::from(scale_out_window_blocks.get()),
                u64::from(scale_in_window_blocks.get()),
                u64::from(cooldown_blocks.get()),
                u64::from(per_lane_target_tps.get()),
                *last_transition_height,
            ],
            updated_catalog: updated_catalog.clone(),
            previous_lane_config: previous_lane_config.clone(),
            updated_lane_config: updated_lane_config.clone(),
            previous_incarnations: previous_lane_incarnations.clone(),
            updated_incarnations: updated_lane_incarnations.clone(),
            previous_lineage: previous_lane_incarnation_lineage.clone(),
            updated_lineage: updated_lane_incarnation_lineage.clone(),
            previous_activation_heights: previous_lane_incarnation_activation_heights.clone(),
            updated_activation_heights: updated_lane_incarnation_activation_heights.clone(),
            lanes_to_reset: lanes_to_reset.clone(),
            replaced_lanes: replaced_lane_ids.clone(),
            manifests: updated_lane_manifests.consensus_policy_digest(),
            privacy: PrivacyOwnerIdentity(updated_lane_privacy.clone()),
            plan: hash_value(plan)?,
            transition: transition.clone(),
            transition_height: *transition_height,
            incarnation_root: *expected_incarnation_root,
            runtime_catalog: runtime_catalog.as_ref().map(hash_value).transpose()?,
        })
    }
}

impl FinalizedPublicationSurface {
    /// Capture actual journals and deferred effects before or after metadata.
    /// Event bytes remain separate because they are outside the World journals.
    pub(in crate::state) fn capture(block: &StateBlock<'_>) -> Result<Self, String> {
        Self::capture_against(block, None, None)
    }

    /// A comparison capture may reuse `reference`'s event digest only for provably the
    /// same immutable event payloads; every other field is captured as before.
    pub(in crate::state) fn capture_against(
        block: &StateBlock<'_>,
        reference: Option<&ExternalEventSeal>,
        prepared: Option<ExternalEventSeal>,
    ) -> Result<Self, String> {
        Ok(Self {
            checks: PublicationChecks::capture(block, reference, prepared)?,
            chain_id: block.chain_id.clone(),
            runtime: block.canonical_runtime.get().clone(),
            runtime_preimage: block
                .canonical_runtime
                .touched_value()
                .map(|value| value.before.clone()),
            world_dataspaces: block.world.dataspace_catalog.clone(),
            previous_topology: block.prev_commit_topology.get().clone(),
            next_topology: block.commit_topology.get().clone(),
            lane_catalog: block.nexus.lane_catalog.clone(),
            dataspaces: block.nexus.dataspace_catalog.clone(),
            lane_config: block.nexus.lane_config.clone(),
            routing: block.nexus.routing_policy.clone(),
            lane_incarnations: block.lane_incarnations.clone(),
            lane_lineage: block.lane_incarnation_lineage.clone(),
            lane_activation_heights: block.lane_incarnation_activation_heights.clone(),
            sample_history: block.autoscale_sample_history.clone(),
            axt_transitions: block.axt_authorization_transitioned.clone(),
            fee_receipt_sources: block.pending_nexus_fee_receipt_source_ids.clone(),
        })
    }

    /// Verify against this borrow of the live overlay. Complete every fallible
    /// projection before reporting a difference, as in a second owned capture.
    /// Exhaustive destructuring keeps a newly retained field from being omitted.
    pub(in crate::state) fn verify(&self, block: &StateBlock<'_>) -> Result<(), String> {
        let Self {
            checks,
            chain_id,
            runtime,
            runtime_preimage,
            world_dataspaces,
            previous_topology,
            next_topology,
            lane_catalog,
            dataspaces,
            lane_config,
            routing,
            lane_incarnations,
            lane_lineage,
            lane_activation_heights,
            sample_history,
            axt_transitions,
            fee_receipt_sources,
        } = self;
        let live = PublicationChecks::capture(block, Some(&checks.external_events), None)?;
        if checks == &live
            && chain_id == &block.chain_id
            && runtime == block.canonical_runtime.get()
            && runtime_preimage.as_ref()
                == block
                    .canonical_runtime
                    .touched_value()
                    .map(|value| value.before)
            && world_dataspaces == &block.world.dataspace_catalog
            && previous_topology == block.prev_commit_topology.get()
            && next_topology == block.commit_topology.get()
            && lane_catalog == &block.nexus.lane_catalog
            && dataspaces == &block.nexus.dataspace_catalog
            && lane_config == &block.nexus.lane_config
            && routing == &block.nexus.routing_policy
            && lane_incarnations == &block.lane_incarnations
            && lane_lineage == &block.lane_incarnation_lineage
            && lane_activation_heights == &block.lane_incarnation_activation_heights
            && sample_history == &block.autoscale_sample_history
            && axt_transitions == &block.axt_authorization_transitioned
            && fee_receipt_sources == &block.pending_nexus_fee_receipt_source_ids
        {
            return Ok(());
        }
        Err("finalized execution publication surface changed".into())
    }
}

impl PublicationChecks {
    /// Preserve the journal ownership checks, traversal and codec error order.
    fn capture(
        block: &StateBlock<'_>,
        reference: Option<&ExternalEventSeal>,
        prepared: Option<ExternalEventSeal>,
    ) -> Result<Self, String> {
        let expected = block.state_ref;
        let mode = block.block_hashes.mode;
        if !block.transactions.belongs_to(&expected.transactions)
            || block.transactions.mode() != mode
        {
            return Err("publication membership journal has foreign owner or mode".into());
        }
        macro_rules! state_journal {
            ($field:ident) => {{
                if !block.$field.belongs_to(&expected.$field) || block.$field.mode() != mode {
                    return Err(concat!(
                        "publication State journal has foreign owner or mode: ",
                        stringify!($field)
                    )
                    .into());
                }
                block.$field.publication_identity()
            }};
        }
        let state_journals = [
            state_journal!(canonical_runtime),
            state_journal!(native_execution_tip),
            state_journal!(commit_topology),
            state_journal!(prev_commit_topology),
        ];
        let world_journals = block.world.publication_identities(&expected.world, mode)?;
        let da_commitments = block
            .pending_da_commitments
            .as_ref()
            .map(|pending| {
                let PendingDaCommitmentBundle {
                    block_height,
                    bundle,
                } = pending;
                Ok::<_, String>((*block_height, hash_value(bundle)?))
            })
            .transpose()?;
        let da_pins = block
            .pending_da_pin_intents
            .as_ref()
            .map(|pending| {
                let PendingDaPinIntentBundle {
                    block_height,
                    intents,
                    quota_writes,
                } = pending;
                Ok::<_, String>((
                    *block_height,
                    hash_value(intents)?,
                    hash_value(quota_writes)?,
                ))
            })
            .transpose()?;
        Ok(Self {
            network_id: block.network_id,
            transactions: block.transactions.publication_surface(),
            block_hashes: BlockHashSurface::capture(&block.block_hashes, &expected.block_hashes)?,
            native_execution_tip: *block.native_execution_tip.get(),
            native_execution_tip_preimage: block
                .native_execution_tip
                .touched_value()
                .map(|value| *value.before),
            state_journals,
            state_preimages: [
                block
                    .commit_topology
                    .touched_value()
                    .map(|value| hash_value(value.before))
                    .transpose()?,
                block
                    .prev_commit_topology
                    .touched_value()
                    .map(|value| hash_value(value.before))
                    .transpose()?,
            ],
            lane_state:
                iroha_data_model::sumeragi_finality::SumeragiLaneStateCommitment::from_state(
                    block.network_id,
                    block._curr_block.height().get(),
                    block.world.sumeragi_lanes(),
                )?
                .state_hash(),
            lane_state_seal: block.sumeragi_lane_state_seal,
            world: block.world.publication_state_delta()?,
            world_journals,
            external_events: match prepared {
                Some(seal)
                    if reference.is_none()
                        && ExternalEventSeal::unscoped()
                        && seal.hashed_same_payloads(&block.world.external_event_buf) =>
                {
                    #[cfg(test)]
                    if seal.retained.as_ref().unwrap()._early_credit.is_some() {
                        STAGED_EVENT_HITS.set(STAGED_EVENT_HITS.get() + 1);
                    }
                    seal
                }
                _ => ExternalEventSeal::capture(block, reference)?,
            },
            header: block._curr_block,
            execution_policy: compute_execution_policy_digest_v1(
                &block.chain_id,
                &block.pipeline,
                &block.oracle,
                &block.nexus,
                block.world.parameters.get_before_block().root_fees(),
                &block.lane_manifests,
                block.lane_compliance.as_deref(),
                &block.fraud_monitoring,
                &block.zk,
                &block.gov,
                &block.content,
                &block.settlement,
            )
            .map_err(|error| error.to_string())?,
            last_autoscale_transition: block.nexus.autoscale.last_transition_height,
            manifests: block.lane_manifests.consensus_policy_digest(),
            privacy: PrivacyOwnerIdentity(block.lane_privacy_registry.clone()),
            da_commitments,
            da_pins,
            lifecycle: block
                .pending_autoscale_lifecycle
                .as_ref()
                .map(LifecycleSurface::capture)
                .transpose()?,
            sample_history_dirty: block.autoscale_sample_history_dirty,
            evaluated_fragment_count: block.autoscale_evaluated_committed_fragment_count,
            lifecycle_evaluated: block.autoscale_lifecycle_evaluated,
            axt_counters: hash_value(&block.axt_next_handle_counters)?,
            axt_ratchets_finalized: block.axt_policy_transition_ratchets_finalized,
            slash_observability: slash_observability_hash(
                &block.pending_public_lane_slash_observability,
            )?,
            #[cfg(feature = "telemetry")]
            parliament_observability: hash_value(&block.pending_parliament_telemetry_events)?,
        })
    }
}

impl StateBlock<'_> {
    /// Complete idempotent deterministic tails before retaining the final seal.
    /// No Kura I/O, publication lock, or permission to publish is acquired here.
    pub(in crate::state) fn prepare_finalized_publication_surface(
        &mut self,
    ) -> Result<FinalizedPublicationSurface, String> {
        self.world
            .parameters
            .get()
            .require_crypto_policy()
            .map_err(str::to_owned)?;
        if !self.world.external_event_buf.is_empty() {
            return Err("finalized publication retained undelivered external events".into());
        }
        self.finalize_axt_asset_incarnations()?;
        self.finalize_axt_policy_transition_ratchets()
            .map_err(|error| error.to_string())?;
        self.prune_expired_axt_guards(
            current_axt_slot_from_block(&self._curr_block, self.nexus.axt.slot_length_ms),
            self.nexus.axt.replay_retention_slots.get(),
        );
        // This is also the preview used before replay's checkpoint comparison.
        // Repeating it later cannot mutate the retained net publication surface.
        self.prepare_replay_checkpoint_preview()
            .map_err(|error| error.to_string())?;
        FinalizedPublicationSurface::capture(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_primitives::numeric::{ChargedQuantity, Quantity};

    #[test]
    fn slash_surface_binds_pending_amount_order_and_count_without_scratch() {
        let budget = iroha_allocation::AllocationBudget::new(1024);
        let charged =
            |value: u64| ChargedQuantity::try_copy(&Quantity::from(value), &budget).unwrap();
        let slash = |bonded, pending| PendingPublicLaneSlashObservability {
            lane_id: LaneId::SINGLE,
            #[cfg(feature = "telemetry")]
            previous_status: iroha_data_model::nexus::PublicLaneValidatorStatus::Active,
            #[cfg(feature = "telemetry")]
            slashed_status: iroha_data_model::nexus::PublicLaneValidatorStatus::Slashed(Hash::new(
                b"slash",
            )),
            bonded_amount: charged(bonded),
            pending_unbond_amount: charged(pending),
        };
        let mut values = [slash(4_u64, 7_u64), slash(8_u64, 9_u64)];
        let mut changed = charged(6);
        let reserved = budget.reserved_bytes();
        assert!(reserved > 0);
        let original = slash_observability_hash(&values).unwrap();
        assert_eq!(
            crate::test_allocations::allocations_during(|| {
                assert_eq!(slash_observability_hash(&values).unwrap(), original);
            }),
            0
        );
        std::mem::swap(&mut values[0].pending_unbond_amount, &mut changed);
        assert_ne!(
            slash_observability_hash(&values).unwrap(),
            original,
            "HC902 local slash publication must bind the exact pending-unbond amount"
        );
        std::mem::swap(&mut values[0].pending_unbond_amount, &mut changed);
        std::mem::swap(&mut values[0].bonded_amount, &mut changed);
        assert_ne!(slash_observability_hash(&values).unwrap(), original);
        std::mem::swap(&mut values[0].bonded_amount, &mut changed);
        values.swap(0, 1);
        assert_ne!(slash_observability_hash(&values).unwrap(), original);
        values.swap(0, 1);
        assert_ne!(slash_observability_hash(&values[..1]).unwrap(), original);
        assert_ne!(slash_observability_hash(&[]).unwrap(), original);
        assert_eq!(slash_observability_hash(&values).unwrap(), original);
        assert_eq!(budget.reserved_bytes(), reserved);
        drop((values, changed));
        assert_eq!(budget.reserved_bytes(), 0);
    }

    fn state() -> State {
        State::new_for_testing(
            World::default(),
            Kura::blank_kura_for_testing(),
            crate::query::store::LiveQueryStore::start_test(),
        )
    }

    fn header() -> BlockHeader {
        BlockHeader::new(std::num::NonZeroU64::MIN, None, None, 1, 0)
    }

    /// Compare the borrowed recheck with an independently owned recapture,
    /// including a same-count key replacement and a new runtime undo.
    #[test]
    fn publication_recheck_borrows_live_collections_and_matches_owned_capture() {
        let state = state();
        let mut block = state.block(header());
        for n in 0_u64..4096 {
            let mut key = [0; 32];
            key[..8].copy_from_slice(&n.to_le_bytes());
            block.pending_nexus_fee_receipt_source_ids.insert(key);
        }
        let surface = FinalizedPublicationSurface::capture(&block).unwrap();
        let owned = |block: &StateBlock<'_>| -> Result<(), String> {
            let live = FinalizedPublicationSurface::capture_against(
                block,
                Some(&surface.checks.external_events),
                None,
            )?;
            if live == surface {
                Ok(())
            } else {
                Err("finalized execution publication surface changed".to_owned())
            }
        };
        surface.verify(&block).unwrap();
        owned(&block).unwrap();
        let borrowed_count = crate::test_allocations::allocations_during(|| {
            surface.verify(&block).unwrap();
        });
        let owned_count = crate::test_allocations::allocations_during(|| {
            owned(&block).unwrap();
        });
        assert!(borrowed_count < owned_count);
        assert!(block.pending_nexus_fee_receipt_source_ids.remove(&[0; 32]));
        assert!(
            block
                .pending_nexus_fee_receipt_source_ids
                .insert([0xff; 32])
        );
        assert_eq!(surface.verify(&block), owned(&block));
        assert!(surface.verify(&block).is_err());
        assert!(
            block
                .pending_nexus_fee_receipt_source_ids
                .remove(&[0xff; 32])
        );
        assert!(block.pending_nexus_fee_receipt_source_ids.insert([0; 32]));
        surface.verify(&block).unwrap();
        let _ = block.canonical_runtime.get_mut();
        assert_eq!(surface.verify(&block), owned(&block));
        assert!(surface.verify(&block).is_err());
        block.pending_nexus_fee_receipt_source_ids.clear();
    }

    #[test]
    fn final_publication_surface_binds_topologies_omitted_from_checkpoint() {
        let state = state();
        let mut block = state.block(header());
        let checkpoint = crate::snapshot::canonical_staged_state_snapshot_hash(&block);
        let surface = FinalizedPublicationSurface::capture(&block).unwrap();
        surface.verify(&block).unwrap();
        block.commit_topology.get_mut().push(PeerId::new(
            iroha_test_samples::ALICE_KEYPAIR.public_key().clone(),
        ));
        assert_eq!(
            checkpoint,
            crate::snapshot::canonical_staged_state_snapshot_hash(&block)
        );
        assert!(surface.verify(&block).is_err());
        block.commit_topology.get_mut().clear();
        assert!(surface.verify(&block).is_err());
        let surface = FinalizedPublicationSurface::capture(&block).unwrap();
        block.prev_commit_topology.get_mut().push(PeerId::new(
            iroha_test_samples::ALICE_KEYPAIR.public_key().clone(),
        ));
        assert!(surface.verify(&block).is_err());
    }

    #[test]
    fn final_publication_surface_binds_deferred_da_effects() {
        let state = state();
        let mut block = state.block(header());
        let checkpoint = crate::snapshot::canonical_staged_state_snapshot_hash(&block);
        let surface = FinalizedPublicationSurface::capture(&block).unwrap();
        block.pending_da_commitments = Some(PendingDaCommitmentBundle {
            block_height: 1,
            bundle: iroha_data_model::da::commitment::DaCommitmentBundle::new(Vec::new()),
        });
        assert_eq!(
            checkpoint,
            crate::snapshot::canonical_staged_state_snapshot_hash(&block)
        );
        assert!(surface.verify(&block).is_err());
        block.pending_da_commitments = None;
        surface.verify(&block).unwrap();

        // A local slash seal follows the same original carrier through a
        // temporary move and restore, without cloning its quantity graph.
        let budget = block.execution_budget();
        block
            .pending_public_lane_slash_observability
            .reserve_next(&SlashObservations::default(), &budget)
            .unwrap();
        block.pending_public_lane_slash_observability.push_reserved(
            PendingPublicLaneSlashObservability {
                lane_id: LaneId::SINGLE,
                #[cfg(feature = "telemetry")]
                previous_status: iroha_data_model::nexus::PublicLaneValidatorStatus::Active,
                #[cfg(feature = "telemetry")]
                slashed_status: iroha_data_model::nexus::PublicLaneValidatorStatus::Slashed(
                    Hash::new(b"restored-slash"),
                ),
                bonded_amount: ChargedQuantity::try_copy(&Quantity::from(7_u64), &budget).unwrap(),
                pending_unbond_amount: ChargedQuantity::try_copy(&Quantity::from(11_u64), &budget)
                    .unwrap(),
            },
        );
        let surface = FinalizedPublicationSurface::capture(&block).unwrap();
        let backing = block.pending_public_lane_slash_observability.as_ptr();
        let original = block
            .pending_public_lane_slash_observability
            .0
            .as_mut()
            .unwrap()
            .pop()
            .unwrap();
        assert!(original.bonded_amount.belongs_to(&budget));
        assert!(original.pending_unbond_amount.belongs_to(&budget));
        assert!(surface.verify(&block).is_err());
        block
            .pending_public_lane_slash_observability
            .push_reserved(original);
        assert_eq!(
            block.pending_public_lane_slash_observability.as_ptr(),
            backing
        );
        surface.verify(&block).unwrap();
    }

    #[test]
    fn final_publication_surface_rejects_new_delivery_events() {
        let state = state();
        let mut block = state.block(header());
        let checkpoint = crate::snapshot::canonical_staged_state_snapshot_hash(&block);
        let surface = FinalizedPublicationSurface::capture(&block).unwrap();
        block.world.external_event_buf.push(
            BlockEvent {
                header: header(),
                status: BlockStatus::Applied,
            }
            .into(),
        );
        assert_eq!(
            checkpoint,
            crate::snapshot::canonical_staged_state_snapshot_hash(&block)
        );
        assert!(surface.verify(&block).is_err());
    }

    fn data_event(flag: &str) -> EventBox {
        use iroha_data_model::events::data::prelude::{DataEvent, DomainEvent, MetadataChanged};
        EventBox::Data(SharedDataEvent::from(DataEvent::Domain(
            DomainEvent::MetadataInserted(MetadataChanged {
                target: iroha_model_base::domain::DomainId::try_new("wonderland", "universal")
                    .expect("domain id"),
                key: "flag".parse().expect("metadata key"),
                value: iroha_primitives::json::Json::from(norito::json!(flag)),
            }),
        )))
    }

    fn time_event(since_ms: u64) -> EventBox {
        use iroha_data_model::events::time::{TimeEvent, TimeInterval};
        EventBox::Time(TimeEvent {
            interval: TimeInterval {
                since_ms,
                length_ms: 1,
            },
        })
    }

    fn event_digests_during(check: impl FnOnce()) -> usize {
        let before = EXTERNAL_EVENT_DIGESTS.with(std::cell::Cell::get);
        check();
        EXTERNAL_EVENT_DIGESTS.with(std::cell::Cell::get) - before
    }

    /// A staged miss must not launch another worker outside the layout.
    /// A seal prepared before entering that layout must also miss at the binder.
    #[test]
    fn guarded_event_capture_hashes_once_on_the_caller() {
        use norito::core::{WireLayout, WireLayoutGuard};

        let state = state();
        let mut block = state.block(header());
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(2)
            .build()
            .unwrap();
        block.world.external_event_buf = vec![data_event("guarded"); 256];
        let scratch = iroha_allocation::AllocationBudget::new(256 * size_of::<RetainedEvent>());
        for layout in [WireLayout::Compact, WireLayout::Dense] {
            let (_, staged) = StagedEvents::with_credit(
                &mut block,
                Some(&pool),
                |size| scratch.try_reserve_bytes(size).ok(),
                |_| (),
            );
            assert!(staged.is_some());
            let events = &block.world.external_event_buf;
            let (_, earlier) = ExternalEventSeal::prepare_during(events, Some(&pool), || ());
            assert!(earlier.is_some());
            let expected = hash_value(events).unwrap();
            let _layout = WireLayoutGuard::enter(layout);
            assert!(norito::core::unmetered_encode_root());
            let (_, prepared) = StagedEvents::at_capture(staged, events, Some(&pool), || ());
            assert!(prepared.is_none());
            assert_eq!(scratch.reserved_bytes(), 0);
            for candidate in [prepared, earlier] {
                assert_eq!(
                    event_digests_during(|| {
                        let surface =
                            FinalizedPublicationSurface::capture_against(&block, None, candidate)
                                .unwrap();
                        assert_eq!(surface.checks.external_events.digest, expected);
                    }),
                    1
                );
            }
        }
    }

    /// Compare the early cut with the original worker, including its physical
    /// retention, a scratch refusal and same-value payload substitution.
    #[test]
    fn inventory_events_preserve_original_cut_charge_and_capture_fallback() {
        let state = state();
        let mut block = state.block(header());
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(2)
            .build()
            .unwrap();
        let mut events = vec![data_event("initial"); 257];
        events[13] = time_event(19);
        block.world.external_event_buf = events.clone();
        let pointer = block.world.external_event_buf.as_ptr();
        let bytes = events.len() * size_of::<RetainedEvent>();
        let scratch = iroha_allocation::AllocationBudget::new(bytes);
        let fund = |n| scratch.try_reserve_bytes(n).ok();
        let expected = hash_value(&events).unwrap();
        let (_, absent) = StagedEvents::with_credit(
            &mut block,
            None,
            |_| panic!("no pool must not reserve"),
            |state| assert_eq!(state.world.external_event_buf.as_ptr(), pointer),
        );
        assert!(absent.is_none());
        let held = scratch.try_reserve_bytes(1).unwrap();
        let (seen, early) = StagedEvents::with_credit(&mut block, Some(&pool), fund, |state| {
            state.world.pending_external_events().as_ptr()
        });
        assert_eq!(seen, pointer);
        assert!(early.is_none());
        assert_eq!(scratch.reserved_bytes(), 1);
        drop(held);
        for replace in [false, true] {
            let (result, early) =
                StagedEvents::with_credit(&mut block, Some(&pool), fund, |state| {
                    assert!(state.world.pending_external_events().is_empty());
                    assert_eq!(scratch.reserved_bytes(), bytes);
                    37
                });
            assert_eq!(result, 37);
            assert!(early.is_some());
            assert_eq!(block.world.external_event_buf.as_ptr(), pointer);
            assert_eq!(scratch.reserved_bytes(), bytes);
            if replace {
                block.world.external_event_buf[0] = data_event("initial");
            }
            let before = STAGED_EVENT_HITS.get();
            let (result, seal) = StagedEvents::at_capture(
                early,
                block.world.pending_external_events(),
                Some(&pool),
                || 41,
            );
            assert_eq!(result, 41);
            assert_eq!(seal.as_ref().unwrap().digest, expected);
            let encodings = EXTERNAL_EVENT_DIGESTS.get();
            let surface = FinalizedPublicationSurface::capture_against(&block, None, seal).unwrap();
            assert_eq!(STAGED_EVENT_HITS.get() - before, usize::from(!replace));
            assert_eq!(
                EXTERNAL_EVENT_DIGESTS.get() - encodings,
                usize::from(replace)
            );
            assert_eq!(
                surface,
                FinalizedPublicationSurface::capture(&block).unwrap()
            );
            assert_eq!(scratch.reserved_bytes(), if replace { 0 } else { bytes });
            drop(surface);
            assert_eq!(scratch.reserved_bytes(), 0);
        }
        let (_, early) = StagedEvents::with_credit(&mut block, Some(&pool), fund, |_| ());
        assert!(early.is_some());
        block.world.external_event_buf[13] = time_event(20);
        let (_, seal) = StagedEvents::at_capture(
            early,
            block.world.pending_external_events(),
            Some(&pool),
            || (),
        );
        let before = STAGED_EVENT_HITS.get();
        let surface = FinalizedPublicationSurface::capture_against(&block, None, seal).unwrap();
        assert_eq!(STAGED_EVENT_HITS.get(), before);
        let digest = surface.checks.external_events.digest;
        assert_ne!(digest, expected);
        assert_eq!(digest, hash_value(&block.world.external_event_buf).unwrap());
        assert_eq!(scratch.reserved_bytes(), 0);
    }

    /// The real inventory rejection latches its owner before returning.
    /// Restoring the cut must leave that latch and the first error intact.
    #[test]
    fn poisoned_inventory_keeps_its_original_events_and_error() {
        use crate::state::output_capacity::ExecutionOutputPlanState;

        let state = state();
        let mut block = state.block(header());
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(2)
            .build()
            .unwrap();
        block.world.external_event_buf = vec![data_event("poison"); 256];
        let original = block.world.external_event_buf.as_ptr();
        let result = StagedEvents::during_inventory(&mut block, Some(&pool), |state| {
            assert!(state.world.pending_external_events().is_empty());
            state.execution_output_plan = Some(ExecutionOutputPlanState::Poisoned);
            Err::<(), _>("original inventory error")
        });
        assert!(matches!(result, Err("original inventory error")));
        assert!(matches!(
            block.execution_output_plan,
            Some(ExecutionOutputPlanState::Poisoned)
        ));
        assert_eq!(block.world.pending_external_events().as_ptr(), original);
        assert_eq!(block.world.pending_external_events().len(), 256);
    }

    /// A refused or interrupted inventory cannot strand events or provisional
    /// credit. The worker and caller must propagate the original panic payload.
    #[test]
    fn inventory_events_restore_on_refusal_and_both_unwinds_then_retry() {
        let state = state();
        let mut block = state.block(header());
        block.world.external_event_buf = vec![data_event("retry"); 256];
        let original = block.world.external_event_buf.as_ptr();
        let expected = hash_value(&block.world.external_event_buf).unwrap();
        let scratch = iroha_allocation::AllocationBudget::new(256 * size_of::<RetainedEvent>());
        for fault in [193_u32, 194, 195, 0] {
            let pool = rayon::ThreadPoolBuilder::new()
                .num_threads(2)
                .start_handler(move |_| PANIC_AFTER_RETENTION.set(fault == 193))
                .build()
                .unwrap();
            let attempt = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let (result, early) = StagedEvents::with_credit(
                    &mut block,
                    Some(&pool),
                    |n| scratch.try_reserve_bytes(n).ok(),
                    |_| {
                        if fault == 194 {
                            std::panic::panic_any(fault);
                        }
                        if fault == 195 { Err(fault) } else { Ok(()) }
                    },
                );
                result?;
                Ok::<_, u32>(early.unwrap().seal.digest)
            }));
            match attempt {
                Err(payload) => {
                    assert!(matches!(fault, 193 | 194));
                    assert_eq!(payload.downcast_ref::<u32>(), Some(&fault));
                }
                Ok(Err(error)) => assert_eq!((fault, error), (195, 195)),
                Ok(Ok(hash)) => assert_eq!((fault, hash), (0, expected)),
            }
            assert_eq!(scratch.reserved_bytes(), 0);
            assert_eq!(block.world.external_event_buf.as_ptr(), original);
            assert_eq!(
                hash_value(&block.world.external_event_buf).unwrap(),
                expected
            );
        }
    }

    #[test]
    fn event_hashes_preserve_bare_leaves_and_framed_elements_across_scratch_misses() {
        use crate::sumeragi::commitment::{event_commitment, small_event_bytes};
        use iroha_crypto::{HashOf, MerkleTree};
        use norito::core::{WireLayout, WireLayoutGuard};
        let small = data_event("short");
        let large = data_event(&"x".repeat(4096));
        let mut bytes = [0; 2048];
        assert_eq!(
            small_event_bytes(&small, &mut bytes).unwrap(),
            norito::codec::encode_adaptive(&small)
        );
        assert!(small_event_bytes(&large, &mut bytes).is_none());
        let events = vec![
            small.clone(),
            time_event(1),
            large,
            small,
            BlockEvent {
                header: header(),
                status: BlockStatus::Applied,
            }
            .into(),
        ];
        for n in 0..=events.len() {
            let rows = events[..n].to_vec();
            let expected = hash_value(&rows).unwrap();
            let tree: MerkleTree<EventBox> = rows.iter().map(HashOf::new).collect();
            let check = || {
                assert_eq!(hash_value(&PublicationEvents(&rows)).unwrap(), expected);
                let commitment = event_commitment(&rows).unwrap();
                assert_eq!(commitment.map(|c| *c.root()), tree.root());
            };
            check();
            norito::core::with_decode_limits_scope(norito::canonical_decode_limits(1 << 20), check);
            for layout in [WireLayout::Compact, WireLayout::Dense, WireLayout::Fixed] {
                let _guard = WireLayoutGuard::enter(layout);
                check();
                assert_eq!(
                    norito::codec::encode_bare_with_layout(&PublicationEvents(&rows), layout)
                        .unwrap(),
                    norito::codec::encode_bare_with_layout(&rows, layout).unwrap()
                );
            }
        }
    }

    /// Exercise the independent World root and the publication digest on the
    /// same borrowed events. A retained buffer must detect even an equal
    /// replacement, and the Merkle projection must preserve the odd right edge.
    #[test]
    fn concurrent_event_root_and_publication_require_the_same_ordered_payloads() {
        use crate::sumeragi::commitment::{event_commitment, event_commitment_on_pool};
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(3)
            .build()
            .unwrap();
        let mut events = vec![data_event("first"); 2049];
        events[1] = time_event(7);
        events[2048] = data_event("last");
        let (root, prepared) = ExternalEventSeal::prepare_during(&events, Some(&pool), || {
            event_commitment_on_pool(&events, Some(&pool)).unwrap()
        });
        let prepared = prepared.unwrap();
        assert!(prepared.hashed_same_payloads(&events));
        assert_eq!(prepared.digest, hash_value(&events).unwrap());
        assert_eq!(root, event_commitment(&events).unwrap());
        norito::core::with_decode_limits_scope(norito::canonical_decode_limits(1 << 24), || {
            assert!(!prepared.hashed_same_payloads(&events));
        });
        let original = events[0].clone();
        events[0] = data_event("first");
        assert!(!prepared.hashed_same_payloads(&events));
        assert_eq!(root, event_commitment(&events).unwrap());
        events[0] = original;
        events.swap(1, 2048);
        assert!(!prepared.hashed_same_payloads(&events));
        assert_ne!(root, event_commitment(&events).unwrap());
    }

    #[test]
    fn prepared_publication_events_overlap_only_unmetered_immutable_work() {
        let state = state();
        let mut block = state.block(header());
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(2)
            .build()
            .unwrap();
        let caller = std::thread::current().id();
        let mut events = vec![data_event("first"); 256];
        events[1] = time_event(7);
        events[2] = data_event(&"large".repeat(512));
        block.world.external_event_buf = events.clone();
        let prepare = || {
            let (thread, seal) = ExternalEventSeal::prepare_during(&events, Some(&pool), || {
                std::thread::current().id()
            });
            assert_eq!(thread, caller, "recorder must stay on State");
            seal
        };
        let surface = FinalizedPublicationSurface::capture(&block).unwrap();
        let prepared = prepare().expect("wide data and time events");
        assert_eq!(prepared.digest, hash_value(&events).unwrap());
        assert_eq!(
            event_digests_during(|| {
                let actual =
                    FinalizedPublicationSurface::capture_against(&block, None, Some(prepared))
                        .unwrap();
                assert_eq!(actual, surface);
                actual.verify(&block).unwrap();
            }),
            0
        );
        // An equal new allocation and a reordered sequence both require a fresh traversal.
        block.world.external_event_buf[0] = data_event("first");
        assert_eq!(
            event_digests_during(|| {
                let actual =
                    FinalizedPublicationSurface::capture_against(&block, None, prepare()).unwrap();
                assert_eq!(actual, surface);
            }),
            1
        );
        block.world.external_event_buf = events.clone();
        block.world.external_event_buf.swap(0, 1);
        let changed =
            FinalizedPublicationSurface::capture_against(&block, None, prepare()).unwrap();
        assert_ne!(changed, surface);
        assert_eq!(
            changed,
            FinalizedPublicationSurface::capture(&block).unwrap()
        );
        block.world.external_event_buf = events.clone();
        let prepared = prepare();
        norito::core::with_decode_limits_scope(norito::canonical_decode_limits(1 << 24), || {
            assert!(prepare().is_none());
            assert_eq!(
                event_digests_during(|| {
                    let actual =
                        FinalizedPublicationSurface::capture_against(&block, None, prepared)
                            .unwrap();
                    assert_eq!(actual, surface);
                }),
                1
            );
        });
        assert!(
            ExternalEventSeal::prepare_during(&events[..255], Some(&pool), || ())
                .1
                .is_none()
        );
        assert!(
            ExternalEventSeal::prepare_during(&events, None, || ())
                .1
                .is_none()
        );
        events.push(
            BlockEvent {
                header: header(),
                status: BlockStatus::Applied,
            }
            .into(),
        );
        assert!(
            ExternalEventSeal::prepare_during(&events, Some(&pool), || ())
                .1
                .is_none()
        );
    }

    #[test]
    fn external_event_digest_is_reused_only_for_the_same_retained_payloads() {
        use norito::core::{EncodeWorkLimits, with_bounded_encode_work};
        let state = state();
        let mut block = state.block(header());
        // The execution order: the block's time event, then the data events.
        block.world.external_event_buf = vec![time_event(7), data_event("a"), data_event("b")];
        let original = block.world.external_event_buf.clone();
        let surface = FinalizedPublicationSurface::capture(&block).unwrap();
        assert_eq!(
            surface.checks.external_events.digest,
            hash_value(&block.world.external_event_buf).unwrap(),
            "the retained seal keeps the original digest"
        );
        // The same physical payloads: no second encoding, same verdict.
        assert_eq!(event_digests_during(|| surface.verify(&block).unwrap()), 0);
        // An equal value in another allocation is recomputed and still accepted.
        block.world.external_event_buf[1] = data_event("a");
        assert_eq!(event_digests_during(|| surface.verify(&block).unwrap()), 1);
        block.world.external_event_buf[1] = original[1].clone();
        assert_eq!(event_digests_during(|| surface.verify(&block).unwrap()), 0);
        // An equal time event is the same canonical value.
        block.world.external_event_buf[0] = time_event(7);
        assert_eq!(event_digests_during(|| surface.verify(&block).unwrap()), 0);
        // A changed time or data value, an extra element and another kind are all refused.
        block.world.external_event_buf[0] = time_event(8);
        assert_eq!(
            event_digests_during(|| assert!(surface.verify(&block).is_err())),
            1
        );
        block.world.external_event_buf[0] = original[0].clone();
        block.world.external_event_buf[2] = data_event("c");
        assert_eq!(
            event_digests_during(|| assert!(surface.verify(&block).is_err())),
            1
        );
        block.world.external_event_buf[2] = original[2].clone();
        block.world.external_event_buf.push(original[0].clone());
        assert_eq!(
            event_digests_during(|| assert!(surface.verify(&block).is_err())),
            1
        );
        block.world.external_event_buf.pop();
        block.world.external_event_buf.push(
            BlockEvent {
                header: header(),
                status: BlockStatus::Applied,
            }
            .into(),
        );
        assert_eq!(
            event_digests_during(|| assert!(surface.verify(&block).is_err())),
            1
        );
        block.world.external_event_buf.pop();
        assert_eq!(event_digests_during(|| surface.verify(&block).unwrap()), 0);
        // An active encode meter owes the original metered traversal.
        with_bounded_encode_work(
            EncodeWorkLimits {
                max_frame_bytes: 1 << 28,
                max_byte_visits: usize::MAX,
                max_operations: usize::MAX,
                max_depth: 256,
            },
            || {
                assert_eq!(event_digests_during(|| surface.verify(&block).unwrap()), 1);
                Ok(())
            },
        )
        .unwrap();
        // A comparison capture never becomes a reference seal.
        let comparison = FinalizedPublicationSurface::capture_against(
            &block,
            Some(&surface.checks.external_events),
            None,
        )
        .unwrap();
        assert!(comparison.checks.external_events.retained.is_none());
        assert_eq!(comparison, surface);
    }

    #[test]
    fn external_event_seal_without_retainable_payloads_always_recomputes() {
        let state = state();
        let mut block = state.block(header());
        block.world.external_event_buf = vec![
            data_event("a"),
            BlockEvent {
                header: header(),
                status: BlockStatus::Applied,
            }
            .into(),
        ];
        let surface = FinalizedPublicationSurface::capture(&block).unwrap();
        assert!(surface.checks.external_events.retained.is_none());
        assert_eq!(event_digests_during(|| surface.verify(&block).unwrap()), 1);
        // Empty buffers retain an empty identity and compare without encoding.
        block.world.external_event_buf.clear();
        let empty = FinalizedPublicationSurface::capture(&block).unwrap();
        assert_eq!(event_digests_during(|| empty.verify(&block).unwrap()), 0);
        assert!(surface.verify(&block).is_err());
    }

    #[test]
    fn final_publication_surface_binds_projection_history_and_activation_inputs() {
        let state = state();
        let mut block = state.block(header());
        let surface = FinalizedPublicationSurface::capture(&block).unwrap();
        block.autoscale_sample_history_dirty = true;
        assert!(surface.verify(&block).is_err());
        block.autoscale_sample_history_dirty = false;
        surface.verify(&block).unwrap();
        block.autoscale_lifecycle_evaluated = true;
        assert!(surface.verify(&block).is_err());
        block.autoscale_lifecycle_evaluated = false;
        surface.verify(&block).unwrap();
        block
            .lane_incarnation_activation_heights
            .insert(LaneId::SINGLE, 4);
        assert!(surface.verify(&block).is_err());
    }

    #[test]
    fn final_publication_surface_binds_runtime_and_pending_journals() {
        let state = state();
        let mut block = state.block(header());
        let surface = FinalizedPublicationSurface::capture(&block).unwrap();
        let version = block.canonical_runtime.get().version;
        block.canonical_runtime.get_mut().version = version.wrapping_add(1);
        assert!(surface.verify(&block).is_err());
        block.canonical_runtime.get_mut().version = version;
        assert!(surface.verify(&block).is_err());
        let surface = FinalizedPublicationSurface::capture(&block).unwrap();
        block.block_hashes.push(header().hash());
        assert!(surface.verify(&block).is_err());
        let with_hash = FinalizedPublicationSurface::capture(&block).unwrap();
        block
            .transactions
            .insert_block(BTreeSet::new(), NonZeroUsize::MIN);
        assert!(with_hash.verify(&block).is_err());
    }

    #[test]
    fn final_publication_surface_binds_noop_undo_changes_omitted_from_net_delta() {
        let state = state();
        let mut block = state.block(header());
        let semantic_delta = block.world.net_state_delta().unwrap();
        let checkpoint = crate::snapshot::canonical_staged_state_snapshot_hash(&block);
        let surface = FinalizedPublicationSurface::capture(&block).unwrap();
        block
            .world
            .smart_contract_state
            .remove("publication/absent".parse::<StatePath>().unwrap());
        assert_eq!(semantic_delta, block.world.net_state_delta().unwrap());
        assert_ne!(
            checkpoint,
            crate::snapshot::canonical_staged_state_snapshot_hash(&block)
        );
        assert!(surface.verify(&block).is_err());
        let surface = FinalizedPublicationSurface::capture(&block).unwrap();
        let _ = block.world.soradns_last_publish_ms.get_mut();
        assert_eq!(semantic_delta, block.world.net_state_delta().unwrap());
        assert!(surface.verify(&block).is_err());
        let surface = FinalizedPublicationSurface::capture(&block).unwrap();
        let _ = block.world.sumeragi_lanes.get_mut();
        assert!(surface.verify(&block).is_err());
    }

    #[test]
    fn final_publication_surface_rejects_foreign_original_journals() {
        let state = state();
        let foreign_state = self::state();
        let block = state.block(header());
        let foreign_block = foreign_state.block(header());
        assert_eq!(
            crate::snapshot::canonical_staged_state_snapshot_hash(&block),
            crate::snapshot::canonical_staged_state_snapshot_hash(&foreign_block),
        );
        let surface = FinalizedPublicationSurface::capture(&block).unwrap();
        assert!(surface.verify(&foreign_block).is_err());
    }

    #[test]
    fn final_publication_surface_rejects_identical_foreign_world_journals_at_first_capture() {
        let state = state();
        let foreign_state = self::state();
        let mut block = state.block(header());
        let mut foreign_block = foreign_state.block(header());
        let semantic_delta = block.world.net_state_delta().unwrap();
        let surface = FinalizedPublicationSurface::capture(&block).unwrap();
        macro_rules! reject_foreign {
            ($field:ident) => {
                std::mem::swap(&mut block.world.$field, &mut foreign_block.world.$field);
                assert_eq!(semantic_delta, block.world.net_state_delta().unwrap());
                assert!(FinalizedPublicationSurface::capture(&block).is_err());
                assert!(surface.verify(&block).is_err());
                std::mem::swap(&mut block.world.$field, &mut foreign_block.world.$field);
                surface.verify(&block).unwrap();
            };
        }
        reject_foreign!(parameters);
        reject_foreign!(smart_contract_state);
        reject_foreign!(triggers);
        reject_foreign!(sumeragi_lanes);
    }

    #[test]
    fn final_publication_surface_rejects_identical_foreign_state_journals_at_first_capture() {
        let state = state();
        let foreign_state = self::state();
        let mut block = state.block(header());
        let mut foreign_block = foreign_state.block(header());
        let surface = FinalizedPublicationSurface::capture(&block).unwrap();
        macro_rules! reject_foreign {
            ($field:ident) => {
                std::mem::swap(&mut block.$field, &mut foreign_block.$field);
                assert!(FinalizedPublicationSurface::capture(&block).is_err());
                assert!(surface.verify(&block).is_err());
                std::mem::swap(&mut block.$field, &mut foreign_block.$field);
                surface.verify(&block).unwrap();
            };
        }
        reject_foreign!(canonical_runtime);
        reject_foreign!(native_execution_tip);
        reject_foreign!(commit_topology);
        reject_foreign!(prev_commit_topology);
        reject_foreign!(transactions);
        reject_foreign!(block_hashes);
    }

    #[test]
    fn final_publication_surface_rejects_changed_world_predecessor_and_mixed_modes() {
        let state = state();
        let foreign_state = self::state();
        let mut block = state.block(header());
        let semantic_delta = block.world.net_state_delta().unwrap();
        let surface = FinalizedPublicationSurface::capture(&block).unwrap();
        let original = std::mem::replace(
            &mut block.world.smart_contract_state,
            super::block_field::BlockField::new(foreign_state.world.smart_contract_state.block()),
        );
        original.into_executing().commit();
        block.world.smart_contract_state =
            super::block_field::BlockField::new(state.world.smart_contract_state.block());
        assert_eq!(semantic_delta, block.world.net_state_delta().unwrap());
        assert!(surface.verify(&block).is_err());
        let ordinary = std::mem::replace(
            &mut block.world.smart_contract_state,
            super::block_field::BlockField::new(foreign_state.world.smart_contract_state.block()),
        );
        drop(ordinary);
        block.world.smart_contract_state = super::block_field::BlockField::new(
            state.world.smart_contract_state.block_and_revert(),
        );
        assert!(FinalizedPublicationSurface::capture(&block).is_err());
    }

    #[test]
    fn hash_publication_surface_binds_original_predecessor_and_suffix() {
        let hashes = BlockHashes::default();
        let mut block = hashes.block();
        let empty = BlockHashSurface::capture(&block, &hashes).unwrap();
        block.push(header().hash());
        assert_ne!(empty, BlockHashSurface::capture(&block, &hashes).unwrap());
        let foreign = BlockHashes::default();
        assert!(BlockHashSurface::capture(&block, &foreign).is_err());
        let captured = BlockHashSurface::capture(&block, &hashes).unwrap();
        hashes.block().commit();
        assert_eq!(
            captured,
            BlockHashSurface::capture(&block, &hashes).unwrap()
        );
        assert_ne!(
            captured,
            BlockHashSurface::capture(&hashes.block(), &hashes).unwrap()
        );
    }

    #[test]
    fn final_publication_surface_binds_deferred_geometry_inputs() {
        let state = state();
        let mut block = state.block(header());
        // A no-op deferred plan isolates the local authorization surface from
        // replicated World changes. This never grants lifecycle publication.
        block.pending_autoscale_lifecycle = Some(PendingAutoscaleLaneLifecycle {
            catalog_update: LaneLifecycleCatalogUpdate {
                previous_catalog: block.nexus.lane_catalog.clone(),
                previous_dataspace_catalog: block.nexus.dataspace_catalog.clone(),
                updated_dataspace_catalog: block.nexus.dataspace_catalog.clone(),
                previous_routing_policy: block.nexus.routing_policy.clone(),
                previous_autoscale: block.nexus.autoscale,
                updated_catalog: block.nexus.lane_catalog.clone(),
                previous_lane_config: block.nexus.lane_config.clone(),
                updated_lane_config: block.nexus.lane_config.clone(),
                previous_lane_incarnations: block.lane_incarnations.clone(),
                updated_lane_incarnations: block.lane_incarnations.clone(),
                previous_lane_incarnation_lineage: block.lane_incarnation_lineage.clone(),
                updated_lane_incarnation_lineage: block.lane_incarnation_lineage.clone(),
                previous_lane_incarnation_activation_heights: block
                    .lane_incarnation_activation_heights
                    .clone(),
                updated_lane_incarnation_activation_heights: block
                    .lane_incarnation_activation_heights
                    .clone(),
                lanes_to_reset: BTreeSet::new(),
                replaced_lane_ids: BTreeSet::new(),
            },
            updated_lane_manifests: Arc::clone(&block.lane_manifests),
            updated_lane_privacy: block.lane_privacy_registry.clone(),
            plan: iroha_data_model::nexus::LaneLifecyclePlan {
                additions: Vec::new(),
                retire: Vec::new(),
            },
            transition: PendingAutoscaleTransition::Manual,
            transition_height: 1,
            expected_incarnation_root: Hash::new(b"deferred-geometry-test"),
            runtime_catalog: None,
        });
        let checkpoint = crate::snapshot::canonical_staged_state_snapshot_hash(&block);
        let surface = FinalizedPublicationSurface::capture(&block).unwrap();
        surface.verify(&block).unwrap();
        block
            .pending_autoscale_lifecycle
            .as_mut()
            .unwrap()
            .transition_height = 2;
        assert_eq!(
            checkpoint,
            crate::snapshot::canonical_staged_state_snapshot_hash(&block)
        );
        assert!(surface.verify(&block).is_err());
    }

    #[test]
    fn final_publication_requires_explicit_crypto_policy_before_any_tail_effects() {
        let state = state();
        let original = crate::snapshot::canonical_state_snapshot_bytes(&state);
        let mut block = state.block(header());
        let before = crate::snapshot::canonical_staged_state_snapshot_hash(&block);
        let error = block.prepare_finalized_publication_surface().unwrap_err();
        assert_eq!(
            error,
            "ordinary crypto policy has not been initialized by authenticated genesis"
        );
        assert_eq!(
            crate::snapshot::canonical_staged_state_snapshot_hash(&block),
            before
        );
        drop(block);
        assert_eq!(
            crate::snapshot::canonical_state_snapshot_bytes(&state),
            original
        );
    }

    #[test]
    fn final_publication_preparation_is_idempotent_and_requires_drained_events() {
        let state = state();
        let mut block = state.block(header());
        let selected =
            iroha_data_model::crypto_admission_policy::CryptoAdmissionPolicyV1::new(vec![
                iroha_crypto::Algorithm::Ed25519,
            ])
            .unwrap();
        block
            .world
            .set_parameter_for_testing(selected.into_parameter().unwrap())
            .unwrap();
        let first = block.prepare_finalized_publication_surface().unwrap();
        first.verify(&block).unwrap();
        let repeated = block.prepare_finalized_publication_surface().unwrap();
        assert_eq!(first, repeated);
        block.world.external_event_buf.push(
            BlockEvent {
                header: header(),
                status: BlockStatus::Applied,
            }
            .into(),
        );
        assert!(block.prepare_finalized_publication_surface().is_err());
    }

    #[test]
    fn publication_privacy_seal_binds_original_graph_even_when_values_match() {
        use iroha_crypto::privacy::{LaneCommitmentId, LanePrivacyCommitment, MerkleCommitment};
        let state = state();
        let nexus = state.nexus_snapshot();
        let source = LaneManifestRegistry::from_config(
            &nexus.lane_catalog,
            &nexus.governance,
            &nexus.registry,
        );
        let mut statuses = source.statuses();
        statuses[0]
            .privacy_commitments
            .push(LanePrivacyCommitment::merkle(
                LaneCommitmentId::new(1),
                MerkleCommitment::from_root_bytes([0x12; 32], 16),
            ));
        let pool = state.ivm_execution_budget();
        let owner = LanePrivacyRegistry::try_from_statuses(&statuses, &pool).unwrap();
        let separate = LanePrivacyRegistry::try_from_statuses(&statuses, &pool).unwrap();
        assert_eq!(owner, separate, "same deterministic protocol projection");
        let shared = owner.clone();
        assert_eq!(
            PrivacyOwnerIdentity(owner.clone()),
            PrivacyOwnerIdentity(shared)
        );
        assert_ne!(
            PrivacyOwnerIdentity(owner),
            PrivacyOwnerIdentity(separate),
            "an independently allocated equal graph cannot replace the captured owner"
        );
    }
}
