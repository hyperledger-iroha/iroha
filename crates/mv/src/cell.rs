use std::{alloc::Layout, marker::PhantomData};

use concread::ebrcell::{EbrCellOwned, Untracked};

use crate::{
    BlockMode, CellValue, PublicationCleanup, PublicationPreparationError,
    PublicationPreparationResult, ReleaseGuard, ReleaseNotification,
    publication::{CapturedPublication, NextPublication, Publication},
};

#[cfg(any(test, feature = "test"))]
#[path = "cell/test_support.rs"]
pub mod test_support;

#[path = "cell/initial.rs"]
mod initial;
pub use initial::{CellInitialization, CellInitializationError};

#[path = "cell/generations.rs"]
mod generations;
pub use generations::{CellGenerationBacking, CellGenerationBackingError};

#[path = "cell/frozen_pair.rs"]
mod frozen_pair;
#[path = "cell/frozen_read.rs"]
mod frozen_read;
pub use frozen_pair::{FrozenDetached, FrozenDetachedRead};
#[path = "cell/original_read.rs"]
mod original_read;
pub use original_read::{CommittedCellReadError, CommittedCellView};
#[path = "cell/copy_read.rs"]
mod copy_read;
pub use copy_read::CommittedCellCopy;
#[path = "cell/original_borrow.rs"]
mod original_borrow;
pub use original_borrow::{CommittedCellBorrow, CommittedCellObservation};
#[path = "cell/successor.rs"]
mod successor;
pub use successor::{CellPublicationSuccessor, CellPublicationSuccessorError};

#[path = "cell/detached_publication.rs"]
mod detached_publication;
#[path = "cell/physical.rs"]
mod physical;
pub use detached_publication::DetachedPublicationSlot;
use physical::PreparedCellWriters;
#[path = "cell/acquisition.rs"]
mod acquisition;
pub use acquisition::BlockAcquisitionSlot;
#[path = "cell/capture.rs"]
mod capture;
#[path = "cell/suspension.rs"]
mod suspension;
use acquisition::{CellWriters, OriginalCellWriters};
pub use capture::BlockCaptureSlot;
pub use physical::PublishedPublication;
pub use suspension::{BlockResumptionSlot, BlockSuspensionSlot, SuspendedBlock};
/// Multi-version storage for a single value.
///
/// Charged cells require both original allocation owners before cloning either
/// writer. The untracked convenience API is unavailable in that mode.
/// ```compile_fail
/// use iroha_allocation::{AllocationCharge};
/// use mv::{cell::Cell};
/// fn cannot_skip_admission(cell: &Cell<u64, AllocationCharge>) {
///     let _block = cell.block();
/// }
/// ```
pub struct Cell<V: CellValue, Charge: Send + Sync + 'static = Untracked> {
    /// Process-local identity of the jointly published current/undo pair.
    pub(crate) publication: Publication,
    pub(crate) revert_released: ReleaseNotification,
    pub(crate) blocks_released: ReleaseNotification,
    /// Previous version of value, required to perform revert of the latest changes
    pub(crate) revert: EbrCell<Option<V>, Charge>,
    /// Value which represent aggregated changes of multiple blocks
    pub(crate) blocks: EbrCell<V, Charge>,
}
/// Prepaid ownership for one current and one undo EBR allocation.
///
/// Both owners must exist before either writer clones its payload. These charges
/// cover only the resources their caller actually admitted; the outer allocation
/// layouts do not include nested values, mutation growth, preimage/capture copies,
/// publication identities, release notifications, or epoch collector bookkeeping.
/// Each charge moves into its actual allocation and survives published readers.
pub struct CellAllocationCharges<Charge> {
    current: Charge,
    undo: Charge,
}

impl<Charge> CellAllocationCharges<Charge> {
    /// Bind the original prepaid owners in current/undo order, without cloning.
    pub fn new(current: Charge, undo: Charge) -> Self {
        Self { current, undo }
    }
}

impl CellAllocationCharges<Untracked> {
    pub(crate) fn untracked() -> Self {
        Self::new(Untracked, Untracked)
    }
}

impl<V: CellValue> Cell<V> {
    /// Construct an explicitly untracked cell.
    pub fn new(v: V) -> Self {
        Self::new_charged(v, CellAllocationCharges::untracked())
    }

    /// Replace current at the same logical cut, preserving retained undo.
    /// The caller owns cross-field visibility and replacement authorization.
    pub fn replace_current_preserving_predecessor(&self, value: V) {
        self.current_replacement().publish(value);
    }

    /// Acquire both original writers for an untracked same-cut replacement.
    /// Acquire before enclosing publication fences that another block can need.
    pub fn current_replacement(&self) -> CurrentReplacement<'_, V> {
        self.current_replacement_charged(CellAllocationCharges::untracked())
    }

    /// Create an inert acquisition slot without taking a lock or cloning payloads.
    pub fn block_acquisition(&self) -> BlockAcquisitionSlot<'_, V> {
        self.block_acquisition_charged(CellAllocationCharges::untracked())
    }

    /// Create an untracked block to aggregate updates.
    pub fn block(&self) -> Block<'_, V> {
        self.block_charged(CellAllocationCharges::untracked())
    }

    /// Undo the published tip before staging an untracked replacement block.
    pub fn block_and_revert(&self) -> Block<'_, V> {
        self.block_and_revert_charged(CellAllocationCharges::untracked())
    }
}

impl<V: CellValue> Cell<V, iroha_allocation::AllocationCharge> {
    /// Attach both original physical generation shells and the exact successor.
    /// Every owner must originate from the enclosing execution pool. Refusal
    /// returns all three unchanged before acquiring any physical writer.
    pub fn try_block_acquisition_with_backing(
        &self,
        backing: CellGenerationBacking<V>,
        successor: CellPublicationSuccessor,
        budget: &iroha_allocation::AllocationBudget,
    ) -> Result<
        BlockAcquisitionSlot<'_, V, iroha_allocation::AllocationCharge>,
        (CellGenerationBacking<V>, CellPublicationSuccessor),
    > {
        if !backing.belongs_to(budget) || !successor.belongs_to(budget) {
            return Err((backing, successor));
        }
        let (current, undo) = backing.into_original();
        Ok(BlockAcquisitionSlot::with_backing(
            self,
            current,
            undo,
            successor.into_original(),
        ))
    }
}

impl<V: CellValue, Charge: Send + Sync + 'static> Cell<V, Charge> {
    /// Exact requested EBR allocation layouts, in current/undo order.
    ///
    /// These are concrete outer layouts, not estimates of nested or total heap
    /// memory. Reserve both before constructing either writer generation.
    pub fn allocation_layouts() -> [Layout; 2] {
        [
            EbrCell::<V, Charge>::allocation_layout(),
            EbrCell::<Option<V>, Charge>::allocation_layout(),
        ]
    }

    /// Construct current and empty undo with their already prepaid charges.
    /// The caller must separately admit any payload before constructing `v`.
    pub fn new_charged(v: V, charges: CellAllocationCharges<Charge>) -> Self {
        Self::from_values_charged(v, None, charges)
    }

    /// Move exact decoded current/undo values into their prepaid EBR allocations.
    /// Payload decoding and nested storage are the caller's separate obligation. Supplied
    /// charges cover only the concrete EBR current/undo layouts actually admitted by the
    /// caller. Publication identity, release notifications and epoch bookkeeping remain
    /// separate obligations; this constructor does not infer or acquire their funding.
    pub fn from_values_charged(
        current_value: V,
        undo_value: Option<V>,
        charges: CellAllocationCharges<Charge>,
    ) -> Self {
        let CellAllocationCharges { current, undo } = charges;
        Self {
            publication: Publication::new(),
            revert_released: ReleaseNotification::default(),
            blocks_released: ReleaseNotification::default(),
            revert: EbrCell::new_charged(undo_value, undo),
            blocks: EbrCell::new_charged(current_value, current),
        }
    }

    /// Create a persistent view of the current value without cloning it.
    pub fn view(&self) -> View<'_, V> {
        View {
            blocks: self.blocks.read(),
            _marker: PhantomData,
        }
    }

    /// Borrow the retained predecessor of the most recently committed block.
    ///
    /// `None` means that block did not change the value. This immutable EBR view
    /// performs no clone. Consumers joining current and predecessor must bind
    /// both reads to their own publication generation; this is not a joint view.
    pub fn predecessor_view(&self) -> View<'_, Option<V>> {
        View {
            blocks: self.revert.read(),
            _marker: PhantomData,
        }
    }

    /// Acquire the original current/undo pair for a same-cut replacement.
    ///
    /// Both charges are owned before either clone. Acquire before enclosing
    /// publication fences that another block can need. Abandonment changes no
    /// value or publication identity. The replacement payload needs separate
    /// admission; this method accounts for the requested EBR allocations only.
    pub fn current_replacement_charged(
        &self,
        charges: CellAllocationCharges<Charge>,
    ) -> CurrentReplacement<'_, V, Charge> {
        CurrentReplacement {
            writers: self.acquire_charged_writers(charges),
            publication: &self.publication,
        }
    }

    /// Retain both original EBR charges in an inert caller-owned acquisition slot.
    /// No mutex, payload clone or generation allocation occurs until initialize.
    /// This API leaves the successor identity explicitly untracked; native
    /// admission uses [`Self::try_block_acquisition_with_successor`] instead.
    pub fn block_acquisition_charged(
        &self,
        charges: CellAllocationCharges<Charge>,
    ) -> BlockAcquisitionSlot<'_, V, Charge> {
        BlockAcquisitionSlot::new(self, charges)
    }

    /// Retain an exact prepaid successor before acquiring either physical writer.
    ///
    /// The token must belong to the original aggregate's execution pool. This
    /// inert transfer allocates and clones nothing. Refusal returns both original
    /// EBR charges and the successor token; equal pool limits are not authority.
    /// The EBR payload/outer charges and notification controls remain separately
    /// admitted obligations; this token funds only the next publication identity.
    pub fn try_block_acquisition_with_successor(
        &self,
        charges: CellAllocationCharges<Charge>,
        successor: CellPublicationSuccessor,
        budget: &iroha_allocation::AllocationBudget,
    ) -> Result<
        BlockAcquisitionSlot<'_, V, Charge>,
        (CellAllocationCharges<Charge>, CellPublicationSuccessor),
    > {
        if !successor.belongs_to(budget) {
            return Err((charges, successor));
        }
        Ok(BlockAcquisitionSlot::with_successor(
            self,
            charges,
            successor.into_original(),
        ))
    }

    /// Create a block using the same caller-owned acquisition kernel.
    pub fn block_charged(&self, charges: CellAllocationCharges<Charge>) -> Block<'_, V, Charge> {
        let mut slot = self.block_acquisition_charged(charges);
        crate::BlockAcquisition::initialize(&mut slot, BlockMode::Ordinary);
        crate::BlockAcquisition::into_block(slot)
    }

    /// Undo the published tip using the same original acquisition kernel.
    pub fn block_and_revert_charged(
        &self,
        charges: CellAllocationCharges<Charge>,
    ) -> Block<'_, V, Charge> {
        let mut slot = self.block_acquisition_charged(charges);
        crate::BlockAcquisition::initialize(&mut slot, BlockMode::Replace);
        crate::BlockAcquisition::into_block(slot)
    }

    fn acquire_charged_writers(
        &self,
        charges: CellAllocationCharges<Charge>,
    ) -> CellWriters<'_, V, Charge> {
        CellWriters::acquire(self, charges)
    }
}

type CellWriter<'storage, V, Charge> =
    ReleaseGuard<'storage, concread::ebrcell::EbrCellWriteTxn<'storage, V, Charge>>;

impl<V: CellValue + Default> Default for Cell<V> {
    fn default() -> Self {
        Self::new(V::default())
    }
}
/// Module for [`View`] and it's related impls
mod view {
    use super::*;
    use concread::ebrcell::EbrCellReadTxn;
    use std::ops::Deref;
    /// Consistent view of the storage at the certain version
    pub struct View<'storage, V: CellValue> {
        pub(crate) blocks: EbrCellReadTxn<V>,
        pub(crate) _marker: core::marker::PhantomData<&'storage V>,
    }
    impl<V: CellValue> View<'_, V> {
        /// Read entry from the list up to certain version non-inclusive
        pub fn get(&self) -> &V {
            &self.blocks
        }
    }
    impl<V: CellValue> Deref for View<'_, V> {
        type Target = V;
        fn deref(&self) -> &Self::Target {
            self.get()
        }
    }
}
use concread::EbrCell;
pub use view::View;

/// Owned writers for a current-value replacement which preserves the exact undo.
/// This is physical custody only, not authorization for a new block or State.
#[must_use = "retain this owner until same-cut publication or abandonment"]
pub struct CurrentReplacement<'storage, V: CellValue, Charge: Send + Sync + 'static = Untracked> {
    writers: CellWriters<'storage, V, Charge>,
    publication: &'storage Publication,
}

impl<V: CellValue, Charge: Send + Sync + 'static> CurrentReplacement<'_, V, Charge> {
    /// Borrow the original current value while both writers remain held.
    pub fn get(&self) -> &V {
        &self.writers.as_ref().blocks
    }

    /// Publish the replacement once without changing or clearing retained undo.
    /// The caller must already hold its complete cross-field visibility boundary.
    pub fn publish(self, value: V) {
        let Self {
            mut writers,
            publication,
        } = self;
        *writers.as_mut().blocks.get_mut() = value;
        publish_pair(writers, publication, NextPublication::new(), true, false);
    }
}

/// Borrowed before/after values for a cell touched by an overlay.
///
/// Equal values remain explicit: a mutable borrow is not proof of a semantic
/// change. The consumer owns any canonical encoding and equality policy.
pub struct TouchedValue<'a, V: CellValue> {
    /// Value before the overlay's first mutable access.
    pub before: &'a V,
    /// Current value, including applied child changes.
    pub after: &'a V,
}

/// Original current/undo successor allocations without their execution writers.
///
/// This move-only owner retains the exact payloads, allocation charges, original
/// predecessor identity and next publication identity. It holds no EBR pin or
/// storage lock. Reacquisition never reconstructs or clones a successor; only the
/// enclosing aggregate owner can supply cross-component publication authority.
pub struct Detached<V: CellValue, Admission, Charge: Send + Sync + 'static = Untracked> {
    revert: EbrCellOwned<Option<V>, Charge>,
    blocks: EbrCellOwned<V, Charge>,
    // Capacity outlives both original payload allocations on abandonment.
    metadata: DetachedMetadata<Admission>,
}

struct DetachedMetadata<Admission> {
    predecessor: CapturedPublication,
    mode: BlockMode,
    dirty: bool,
    next: NextPublication,
    admission: Admission,
}

impl<V: CellValue, Admission, Charge: Send + Sync + 'static> Detached<V, Admission, Charge> {
    /// Return how the original block acquired its predecessor.
    pub fn mode(&self) -> BlockMode {
        self.metadata.mode
    }

    /// Return the original block's current-value publication requirement.
    pub fn is_dirty(&self) -> bool {
        self.metadata.dirty
    }

    /// Borrow the exact retained preimage and successor; this never clones.
    pub fn touched_value(&self) -> Option<TouchedValue<'_, V>> {
        self.revert.as_ref().map(|before| TouchedValue {
            before,
            after: &self.blocks,
        })
    }

    /// Borrow the separate reservation returned before original-owner capture.
    /// Actual current/undo allocation charges remain inside their own allocations.
    pub fn admission(&self) -> &Admission {
        &self.metadata.admission
    }

    /// Observe whether this owner's original published pair still matches.
    /// This momentary observation grants no publication authority.
    pub fn matches_current(&self, cell: &Cell<V, Charge>) -> bool {
        self.metadata.predecessor.matches(&cell.publication)
    }

    /// Compare the original predecessor and mode of an already acquired block.
    pub fn matches_block_predecessor(&self, block: &Block<'_, V, Charge>) -> bool {
        self.metadata.mode == block.mode && self.metadata.predecessor.same_as(&block.predecessor)
    }

    /// Install this original detached pair before any physical preparation.
    /// Construction moves original custody and performs no lock or admission.
    /// The aggregate must release every slot before dropping any slot cleanup.
    pub fn publication_slot<'target, Installation>(
        self,
        target: &'target Cell<V, Charge>,
    ) -> DetachedPublicationSlot<'target, V, Admission, Installation, Charge> {
        DetachedPublicationSlot::new(self, target)
    }

    /// Reacquire both original writers around the exact owned successors.
    ///
    /// No successor clone or generation allocation occurs. The original charges
    /// and prebuilt publication identity survive every refusal and abort. The
    /// callback may retain separately prepaid temporary installation resources;
    /// it must not refund or reacquire the actual generation charges.
    ///
    /// Original predecessor identity is checked before admission and again under
    /// both writers. Every refusal returns the same payload and allocation owners.
    /// An aggregate caller must join all components and external authorization
    /// before invoking any component's publish.
    #[expect(
        clippy::result_large_err,
        reason = "refusal returns original current/undo allocations and deferred cleanup inline; boxing would allocate during local resource failure"
    )]
    pub fn try_prepare_publication<'target, Installation, E>(
        self,
        target: &'target Cell<V, Charge>,
        admit: impl FnOnce(&Self, &Cell<V, Charge>) -> Result<Installation, E>,
    ) -> PublicationPreparationResult<
        PreparedPublication<'target, V, Admission, Installation, Charge>,
        Self,
        E,
        Installation,
    > {
        let mut slot = self.publication_slot(target);
        match slot.try_prepare(admit) {
            Ok(()) => Ok(slot.into_prepared()),
            Err(error) => {
                let original = slot.recover_original();
                Err((original, error, slot.into_cleanup()))
            }
        }
    }
}

/// Original successors held under both exact target writers.
/// Drop abandons them without publication; abort returns the same allocations.
#[must_use = "preparation must be published or aborted by its aggregate owner"]
pub struct PreparedPublication<
    'target,
    V: CellValue,
    Admission,
    Installation,
    Charge: Send + Sync + 'static = Untracked,
> {
    writers: PreparedCellWriters<'target, V, Charge>,
    metadata: DetachedMetadata<Admission>,
    // Release temporary resources after the original writers and payloads.
    installation: Installation,
}

impl<V: CellValue, Admission, Installation, Charge: Send + Sync + 'static>
    PreparedPublication<'_, V, Admission, Installation, Charge>
{
    /// Release both writers and return the original journals and deferred cleanup.
    /// Retain the cleanup until every enclosing component and fence has unlocked.
    pub fn abort(
        self,
    ) -> (
        Detached<V, Admission, Charge>,
        PublicationCleanup<Installation>,
    ) {
        let Self {
            writers,
            metadata,
            installation,
        } = self;
        let (blocks, revert, retirement) = writers.abort(installation);
        (
            Detached {
                revert,
                blocks,
                metadata,
            },
            retirement,
        )
    }

    /// Publish once, returning capture and temporary installation reservations.
    ///
    /// Actual generation charges stay inside the published/retired allocations.
    /// The original next identity was allocated before detachment. Collector and
    /// other control bookkeeping still require their own admission; this method
    /// makes no complete heap-budget or allocation-free commit guarantee.
    pub fn publish(self) -> PublishedPublication<V, Admission, Installation, Charge> {
        let Self {
            writers,
            metadata,
            installation,
        } = self;
        let DetachedMetadata {
            predecessor: _,
            mode: _,
            dirty: _,
            next,
            admission,
        } = metadata;
        writers.publish(next, admission, installation)
    }
}

// The original EBR generations transfer without pinning the collector or
// invoking callbacks. Both physical writers survive through identity rotation;
// only the returned retirement owners may pin and schedule old generations.
fn publish_pair<'a, V: CellValue, Charge: Send + Sync + 'static>(
    writers: CellWriters<'a, V, Charge>,
    publication: &Publication,
    next: NextPublication,
    publish_current: bool,
    publish_undo: bool,
) {
    let retirement = publication.publish_retaining(
        next,
        || {
            // Retain the complete joint owner until the fallible identity-lock
            // acquisition above succeeds. Native preparation and publication
            // below neither allocate nor execute payload or collector callbacks.
            let OriginalCellWriters { revert, blocks } = writers.into_original();
            let (blocks, unchanged_blocks) = if publish_current {
                (
                    Some(blocks.map_preserving_release(|writer| writer.prepare_commit())),
                    None,
                )
            } else {
                (None, Some(blocks))
            };
            let (revert, unchanged_revert) = if publish_undo {
                (
                    Some(revert.map_preserving_release(|writer| writer.prepare_commit())),
                    None,
                )
            } else {
                (None, Some(revert))
            };
            let blocks =
                blocks.map(|writer| writer.map_preserving_release(|prepared| prepared.publish()));
            let revert =
                revert.map(|writer| writer.map_preserving_release(|prepared| prepared.publish()));
            (blocks, revert, unchanged_blocks, unchanged_revert)
        },
        |(blocks, revert, unchanged_blocks, unchanged_revert)| {
            let blocks =
                blocks.map(|writer| writer.release_retaining(|published| published.release()));
            let revert =
                revert.map(|writer| writer.release_retaining(|published| published.release()));
            let unchanged_blocks =
                unchanged_blocks.map(|writer| writer.release_retaining(|writer| writer.detach()));
            let unchanged_revert =
                unchanged_revert.map(|writer| writer.release_retaining(|writer| writer.detach()));
            (blocks, revert, unchanged_blocks, unchanged_revert)
        },
    );
    drop(retirement);
}

#[cfg(test)]
#[path = "cell/publication_tests.rs"]
mod publication_tests;

/// Module for [`Block`] and it's related impls
mod block {
    use super::*;
    use std::ops::{Deref, DerefMut};
    /// Batched update to the storage that can be reverted later
    pub struct Block<'storage, V: CellValue, Charge: Send + Sync + 'static = Untracked> {
        pub(super) writers: CellWriters<'storage, V, Charge>,
        pub(super) dirty: bool,
        pub(super) publication: &'storage Publication,
        pub(super) predecessor: CapturedPublication,
        pub(super) mode: BlockMode,
        // Retained before original physical acquisition; capture/publication never allocate it.
        pub(super) next: Option<NextPublication>,
    }
    impl<'storage, V: CellValue, Charge: Send + Sync + 'static> Block<'storage, V, Charge> {
        pub(super) fn new(
            writers: CellWriters<'storage, V, Charge>,
            dirty: bool,
            publication: &'storage Publication,
            predecessor: CapturedPublication,
            mode: BlockMode,
            next: NextPublication,
        ) -> Self {
            Self {
                writers,
                dirty,
                publication,
                predecessor,
                mode,
                next: Some(next),
            }
        }
        /// Create transaction for the block
        pub fn transaction<'block>(&'block mut self) -> Transaction<'block, 'storage, V, Charge>
        where
            'storage: 'block,
        {
            Transaction {
                applied: false,
                dirty_before: self.dirty,
                block: self,
                revert: None,
            }
        }
        /// Apply aggregated changes to the storage
        pub fn commit(mut self) {
            self.prepare_attached_publication();
            self.publish_attached_prepared();
        }

        /// Admit metadata retention, then release writers around their original allocations.
        ///
        /// Both successor payloads and charges move into the detached owner
        /// without cloning. The next publication identity was retained before
        /// original writer acquisition and survives installation retries. Payload allocation
        /// custody was already required before this block's original acquisition;
        /// this callback cannot retroactively fund execution or nested values.
        pub fn try_detach<Admission, E>(
            self,
            admit: impl FnOnce(&Self) -> Result<Admission, E>,
        ) -> Result<Detached<V, Admission, Charge>, E> {
            let mut slot = self.capture_slot();
            crate::BlockCapture::try_capture(&mut slot, admit)?;
            let (journal, cleanup) = crate::BlockCapture::into_detached(slot);
            drop(cleanup);
            Ok(journal)
        }
        /// Read the value before this block's first mutable access.
        ///
        /// Applied children preserve this first preimage; aborted children do
        /// not alter it. For `block_and_revert`, it is the value after undoing
        /// the prior block, not that discarded block's final value.
        pub fn get_before_block(&self) -> &V {
            self.writers
                .as_ref()
                .revert
                .as_ref()
                .unwrap_or_else(|| self.get())
        }

        /// Borrow the exact block preimage and current value, if touched.
        ///
        /// This performs no clone or allocation. An unchanged mutable borrow
        /// still returns `Some`; untouched and aborted-only overlays return
        /// `None`. Reverting a previous block happens before this overlay starts
        /// and does not by itself count as a touch.
        pub fn touched_value(&self) -> Option<TouchedValue<'_, V>> {
            self.writers
                .as_ref()
                .revert
                .as_ref()
                .map(|before| TouchedValue {
                    before,
                    after: self.get(),
                })
        }

        /// Return the actual acquisition mode, including an untouched replacement.
        pub fn mode(&self) -> BlockMode {
            self.mode
        }

        /// Observe this block's original owner, current/undo predecessor and mode.
        /// The opaque identity permits only local equality, never publication.
        pub fn publication_identity(&self) -> crate::BlockPublicationIdentity {
            crate::BlockPublicationIdentity::capture(&self.predecessor, self.mode)
        }

        /// Check the original cell owner without reading values or taking locks.
        /// This observation grants no mutation or publication authority.
        pub fn belongs_to(&self, cell: &Cell<V, Charge>) -> bool {
            self.predecessor.belongs_to(&cell.publication)
        }

        /// Return whether this block has staged a value mutation.
        pub fn is_dirty(&self) -> bool {
            self.dirty
        }
        /// Get mutable access to the value stored in
        pub fn get_mut(&mut self) -> &mut V {
            let OriginalCellWriters { revert, blocks } = self.writers.as_mut();
            let value = blocks.get_mut();
            revert.get_or_insert_with(|| value.clone());
            self.dirty = true;
            value
        }
        /// Borrow the exact undo image for canonical snapshot serialization.
        pub fn original_undo(&self) -> &Option<V> {
            &self.writers.as_ref().revert
        }
        /// Read entry from the storage up to certain version non-inclusive
        pub fn get(&self) -> &V {
            &self.writers.as_ref().blocks
        }
    }
    impl<V: CellValue, Charge: Send + Sync + 'static> Deref for Block<'_, V, Charge> {
        type Target = V;
        fn deref(&self) -> &Self::Target {
            self.get()
        }
    }
    impl<V: CellValue, Charge: Send + Sync + 'static> DerefMut for Block<'_, V, Charge> {
        fn deref_mut(&mut self) -> &mut Self::Target {
            self.get_mut()
        }
    }
    /// Part of block's aggregated changes which applied or aborted at the same time
    pub struct Transaction<
        'block,
        'storage,
        V: CellValue,
        Charge: Send + Sync + 'static = Untracked,
    > {
        pub(crate) applied: bool,
        pub(crate) dirty_before: bool,
        pub(crate) revert: Option<V>,
        pub(crate) block: &'block mut Block<'storage, V, Charge>,
    }
    impl<'block, 'storage: 'block, V: CellValue, Charge: Send + Sync + 'static>
        Transaction<'block, 'storage, V, Charge>
    {
        /// Read the value before the parent block's first mutable access.
        ///
        /// Both the block and open transaction journals participate, so a
        /// still-unapplied mutation cannot replace the block preimage.
        pub fn get_before_block(&self) -> &V {
            self.block
                .writers
                .as_ref()
                .revert
                .as_ref()
                .or(self.revert.as_ref())
                .unwrap_or_else(|| self.get())
        }

        /// Read the value before this transaction's first mutable access.
        /// Earlier applied siblings are already part of this value.
        pub fn get_before_transaction(&self) -> &V {
            self.revert.as_ref().unwrap_or_else(|| self.get())
        }

        /// Borrow this transaction's preimage and current value, if touched.
        ///
        /// The record is independent of earlier sibling touches. It contains
        /// no copied value, and no-op mutable access is reported explicitly.
        /// Apply preserves the block's original preimage; drop restores this
        /// transaction's `before` value without adding it to the block journal.
        pub fn touched_value(&self) -> Option<TouchedValue<'_, V>> {
            self.revert.as_ref().map(|before| TouchedValue {
                before,
                after: self.get(),
            })
        }

        /// Apply aggregated changes of [`Transaction`] to the [`Block`]
        #[inline(always)]
        pub fn apply(mut self) {
            // Keep the inline undo at its original address, including on
            // the edited path. A World child normally reads most cells.
            if self.revert.is_some() {
                self.apply_edited();
            }
            // Only the borrow and flags remain. Until the handoff above
            // returns, the ordinary rollback destructor is still armed.
            let Self {
                applied: _,
                dirty_before: _,
                revert,
                block: _,
            } = &self;
            debug_assert!(revert.is_none());
            core::mem::forget(self);
        }

        #[cold]
        #[inline(never)]
        fn apply_edited(&mut self) {
            let previous = self.revert.take().expect("edited cell holds its preimage");
            self.block.writers.as_mut().revert.get_or_insert(previous);
            self.applied = true;
        }
        /// Replace the current value, moving its original into the transaction journal.
        ///
        /// Unlike mutable access, replacement needs no cloned preimage. Later writes
        /// retain the same transaction original, and apply preserves the block's oldest
        /// original. The existing current and undo allocation charges stay with their
        /// physical owners. Dropping an unapplied transaction restores its original.
        pub fn replace(&mut self, replacement: V) {
            let value = self.block.writers.as_mut().blocks.get_mut();
            let previous = core::mem::replace(value, replacement);
            self.block.dirty = true;
            if self.revert.is_none() {
                self.revert = Some(previous);
            }
        }

        /// Get mutable access to the value stored in cell
        pub fn get_mut(&mut self) -> &mut V {
            let value = self.block.writers.as_mut().blocks.get_mut();
            self.revert.get_or_insert_with(|| value.clone());
            self.block.dirty = true;
            value
        }
        /// Read entry from the cell
        pub fn get(&self) -> &V {
            &self.block.writers.as_ref().blocks
        }
    }
    impl<'block, 'store: 'block, V: CellValue, Charge: Send + Sync + 'static> Drop
        for Transaction<'block, 'store, V, Charge>
    {
        fn drop(&mut self) {
            if self.applied {
                return;
            }
            // revert changes made so far by current transaction
            // if transaction was applied set would be empty
            if let Some(prev_value) = core::mem::take(&mut self.revert) {
                *self.block.writers.as_mut().blocks.get_mut() = prev_value;
            }
            self.block.dirty = self.dirty_before;
        }
    }
    impl<V: CellValue, Charge: Send + Sync + 'static> Deref for Transaction<'_, '_, V, Charge> {
        type Target = V;
        fn deref(&self) -> &Self::Target {
            self.get()
        }
    }
    impl<V: CellValue, Charge: Send + Sync + 'static> DerefMut for Transaction<'_, '_, V, Charge> {
        fn deref_mut(&mut self) -> &mut Self::Target {
            self.get_mut()
        }
    }
}
pub use block::{Block, Transaction};
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn wide_cell_siblings_keep_the_first_undo_through_read_edit_and_rollback() {
        let cell = Cell::new([3_u64; 256]);
        let mut block = cell.block();
        for i in 4..=6 {
            let mut write = block.transaction();
            write.replace([i; 256]);
            crate::allocation_test_support::without_allocations(|| write.apply());
            let read = block.transaction();
            assert_eq!(read.get_before_block(), &[3; 256]);
            assert_eq!(read.get_before_transaction(), &[i; 256]);
            crate::allocation_test_support::without_allocations(|| read.apply());
            block.transaction().replace([99; 256]);
            assert_eq!(block.get(), &[i; 256]);
            assert_eq!(block.original_undo(), &Some([3; 256]));
            assert!(block.is_dirty());
        }
    }

    #[test]
    fn read_only_siblings_preserve_dirty_and_the_oldest_cell_preimage() {
        let cell = Cell::new(vec![1_u8; 16]);
        let mut block = cell.block();
        for version in 1..=3 {
            let child = block.transaction();
            assert_eq!(child.get(), &[version; 16]);
            assert!(child.touched_value().is_none());
            crate::allocation_test_support::without_allocations(|| child.apply());
            assert_eq!(block.is_dirty(), version != 1);
            assert_eq!(
                block.original_undo().as_deref(),
                (version != 1).then_some(&[1; 16][..])
            );
            let mut edit = block.transaction();
            edit.replace(vec![version + 1; 16]);
            edit.apply();
        }
        assert_eq!(block.get(), &[4; 16]);
        assert_eq!(block.original_undo().as_deref(), Some(&[1; 16][..]));
    }

    #[test]
    fn transaction_replace_moves_preimage_and_keeps_original_across_repeated_writes() {
        let cell = Cell::new(vec![0_u8; 17]);
        let mut block = cell.block();
        let mut transaction = block.transaction();
        let original = transaction.get().as_ptr();
        let first = vec![1; 19];
        let second = vec![2; 23];
        crate::allocation_test_support::without_allocations(|| {
            transaction.replace(first);
            assert_eq!(transaction.get_before_transaction().as_ptr(), original);
            assert_eq!(transaction.get_before_block().as_ptr(), original);
            transaction.get_mut()[0] = 3;
            transaction.replace(second);
            assert_eq!(transaction.get_before_transaction().as_ptr(), original);
            assert_eq!(
                transaction.touched_value().unwrap().before.as_ptr(),
                original
            );
            assert_eq!(transaction.get(), &[2; 23]);
            drop(transaction);
        });
        assert_eq!(block.get().as_ptr(), original);
        assert!(!block.dirty);
        assert!(block.original_undo().is_none());
    }

    #[test]
    fn transaction_replace_and_mutable_access_preserve_apply_drop_and_oldest_block_undo() {
        for prior_dirty in [false, true] {
            for mutable_first in [false, true] {
                for apply in [false, true] {
                    let cell = Cell::new(vec![0_u8]);
                    let mut block = cell.block();
                    if prior_dirty {
                        let mut sibling = block.transaction();
                        sibling.replace(vec![1]);
                        sibling.apply();
                    }
                    let before = if prior_dirty { 1 } else { 0 };
                    let mut transaction = block.transaction();
                    if mutable_first {
                        transaction.get_mut()[0] = 2;
                    }
                    let original = transaction.get_before_transaction().as_ptr();
                    let replacement = vec![3];
                    let repeated = vec![4];
                    crate::allocation_test_support::without_allocations(|| {
                        transaction.replace(replacement);
                        transaction.replace(repeated);
                        transaction.get_mut()[0] = 5;
                        assert_eq!(transaction.get_before_transaction(), &[before]);
                        assert_eq!(transaction.get_before_transaction().as_ptr(), original);
                        assert_eq!(transaction.get_before_block(), &[0]);
                        if apply {
                            transaction.apply();
                        } else {
                            drop(transaction);
                        }
                    });
                    assert_eq!(block.get(), &[if apply { 5 } else { before }]);
                    assert_eq!(block.dirty, prior_dirty || apply);
                    if prior_dirty || apply {
                        assert_eq!(block.original_undo().as_deref(), Some(&[0][..]));
                    } else {
                        assert!(block.original_undo().is_none());
                    }
                    block.commit();
                    assert_eq!(cell.view().get(), &[if apply { 5 } else { before }]);
                    if prior_dirty || apply {
                        assert_eq!(cell.predecessor_view().get().as_deref(), Some(&[0][..]));
                    } else {
                        assert!(cell.predecessor_view().get().is_none());
                    }
                }
            }
        }
    }

    #[test]
    fn transaction_replace_retains_both_original_physical_charge_owners() {
        use std::sync::Arc;
        let current = Arc::new(());
        let undo = Arc::new(());
        let cell = Cell::new_charged(
            vec![0_u8],
            CellAllocationCharges::new(Arc::clone(&current), Arc::clone(&undo)),
        );
        let mut block = cell.block_charged(CellAllocationCharges::new(
            Arc::clone(&current),
            Arc::clone(&undo),
        ));
        let counts = (Arc::strong_count(&current), Arc::strong_count(&undo));
        let mut transaction = block.transaction();
        let replacement = vec![1];
        crate::allocation_test_support::without_allocations(|| {
            transaction.replace(replacement);
            assert_eq!(
                (Arc::strong_count(&current), Arc::strong_count(&undo)),
                counts
            );
            drop(transaction);
            assert_eq!(
                (Arc::strong_count(&current), Arc::strong_count(&undo)),
                counts
            );
        });
        assert_eq!(block.get(), &[0]);
    }

    #[test]
    fn original_undo_distinguishes_untouched_and_original_empty_value() {
        let cell = Cell::new(None::<u64>);
        let mut block = cell.block();
        assert_eq!(block.original_undo(), &None);
        *block.get_mut() = Some(7);
        assert_eq!(block.original_undo(), &Some(None));
        assert_eq!(block.get(), &Some(7));
        block.commit();
        assert_eq!(cell.view().get(), &Some(7));
        assert_eq!(cell.predecessor_view().get(), &Some(None));
    }
    #[test]
    fn get() {
        let cell = Cell::new(0_u64);
        let view0 = cell.view();
        {
            let mut block = cell.block();
            *block.get_mut() = 1;
            block.commit()
        }
        let view1 = cell.view();
        {
            let mut block = cell.block();
            *block.get_mut() = 2;
            block.commit()
        }
        let view2 = cell.view();
        {
            let mut block = cell.block();
            *block.get_mut() = 3;
            block.commit()
        }
        let view3 = cell.view();
        assert_eq!(view0.get(), &0);
        assert_eq!(view1.get(), &1);
        assert_eq!(view2.get(), &2);
        assert_eq!(view3.get(), &3);
    }
    #[test]
    fn transaction_step() {
        let cell = Cell::new(0_u64);
        let mut block = cell.block();
        // Successful transaction
        {
            let mut transaction = block.transaction();
            *transaction.get_mut() = 1;
            transaction.apply();
        }
        // Aborted step
        {
            let mut transaction = block.transaction();
            *transaction.get_mut() = 2;
        }
        // Check that aborted transaction changes don't visible for subsequent transactions
        {
            let transaction = block.transaction();
            assert_eq!(transaction.get(), &1);
        }
        block.commit();
        // Check that effect of aborted step is not visible in the storage after committing transaction
        {
            let view = cell.view();
            assert_eq!(view.get(), &1);
        }
    }
    #[test]
    fn revert() {
        let cell = Cell::new(0_u64);
        {
            let mut block = cell.block();
            *block.get_mut() = 1;
            block.commit()
        }
        {
            let mut block = cell.block();
            *block.get_mut() = 2;
            block.commit()
        }
        let view1 = cell.view();
        {
            let block = cell.block_and_revert();
            block.commit();
        }
        let view2 = cell.view();
        // View is persistent so revert is not visible
        assert_eq!(view1.get(), &2);
        // Revert is visible in the view created after revert was applied
        assert_eq!(view2.get(), &1);
    }
    #[test]
    fn noop_commit_clears_revert_history() {
        let cell = Cell::new(0_u64);
        {
            let mut block = cell.block();
            *block.get_mut() = 1;
            block.commit();
        }
        {
            let block = cell.block();
            block.commit();
        }
        {
            let block = cell.block_and_revert();
            block.commit();
        }
        let view = cell.view();
        assert_eq!(view.get(), &1);
    }
    #[test]
    fn block_dirty_flag_tracks_staged_mutation() {
        let cell = Cell::new(0_u64);
        let mut block = cell.block();
        assert!(!block.is_dirty());
        assert_eq!(block.get(), &0);
        assert!(
            !block.is_dirty(),
            "read-only access must keep the block clean"
        );
        *block.get_mut() = 1;
        assert!(block.is_dirty());
    }
    #[test]
    fn aborted_transaction_dirty_commit_keeps_state_unchanged() {
        let cell = Cell::new(0_u64);
        {
            let mut block = cell.block();
            {
                let mut transaction = block.transaction();
                *transaction.get_mut() = 1;
            }
            assert!(!block.is_dirty());
            block.commit();
        }
        let view = cell.view();
        assert_eq!(view.get(), &0);
    }
    #[test]
    fn aborted_transaction_preserves_existing_dirty_state() {
        let cell = Cell::new(0_u64);
        {
            let mut block = cell.block();
            *block.get_mut() = 1;
            {
                let mut transaction = block.transaction();
                *transaction.get_mut() = 2;
            }
            assert!(block.is_dirty());
            block.commit();
        }
        let view = cell.view();
        assert_eq!(view.get(), &1);
    }
}

#[cfg(test)]
#[path = "cell/overlay_preimage_tests.rs"]
mod overlay_preimage_tests;

#[cfg(test)]
#[path = "cell/predecessor_view_tests.rs"]
mod predecessor_view_tests;

#[cfg(test)]
#[path = "cell/detached_tests.rs"]
mod detached_tests;

#[cfg(test)]
#[path = "cell/charged_allocation_tests.rs"]
mod charged_allocation_tests;

#[cfg(test)]
#[path = "cell/fresh_pair_acquisition_tests.rs"]
mod fresh_pair_acquisition_tests;

impl<V: CellValue, Charge: Send + Sync + 'static> crate::BlockRetirement for Block<'_, V, Charge> {
    fn release_writers(&mut self) {
        self.writers.release();
    }
}

#[cfg(test)]
#[path = "cell/aggregate_acquisition_tests.rs"]
mod aggregate_acquisition_tests;

#[cfg(test)]
#[path = "cell/executing_writers_tests.rs"]
mod executing_writers_tests;

#[cfg(test)]
#[path = "cell/partial_acquisition_tests.rs"]
mod partial_acquisition_tests;

impl<V: CellValue, Charge: Send + Sync + 'static> Block<'_, V, Charge> {
    pub(super) fn prepare_attached_publication(&mut self) {
        self.writers.as_ref();
        let next = self.next.take().expect("original Cell successor identity");
        self.writers
            .prepare_publication(self.publication, &self.predecessor, self.dirty, next);
    }

    pub(super) fn publish_attached_prepared(&mut self) {
        self.writers.publish_prepared();
    }
}

#[path = "cell/publication_slot.rs"]
mod publication_slot;
pub use publication_slot::BlockPublicationSlot;
