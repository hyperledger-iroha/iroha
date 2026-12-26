//! Keep one original field armed through execution, freeze and publication.
//!
//! The aggregate inventory owns this field before preparation starts. Execution
//! can borrow only the original Block; publication requires a private transition
//! of this owner after the aggregate has accepted the complete result.

use iroha_world_tables::PublishTable;
use mv::{BlockCapture, BlockPublication, BlockRetirement, CaptureCleanup, Key, Value};
use norito::json;
use std::ops::{Deref, DerefMut};

mod sealed {
    pub trait Sealed {}
    impl<V: mv::CellValue, C: Send + Sync + 'static> Sealed for mv::cell::Block<'_, V, C> {}
    impl<K: mv::Key, V: mv::Value, M: mv::storage::StorageMode<K, V>> Sealed
        for mv::storage::Block<'_, K, V, M>
    {
    }
}

/// An original MV Block whose consuming transfer creates publication authority.
/// Implementations perform an inert move, without allocation or validation.
pub trait OriginalPublicationBlock: BlockRetirement + sealed::Sealed + Sized {
    /// Exact attached publication owner for this original Block.
    type Publication: BlockPublication;
    /// Exact inert capture slot retaining the original block on refusal/unwind.
    type FreezeCapture: BlockCapture<(), Block = Self, Detached = Self::Frozen>;
    /// Original private generations after their physical writers are released.
    type Frozen;
    /// Same original frozen fields while independent structural readers retain them.
    type FrozenRead;
    /// Distinct mutable suspension owner; ordinary frozen fields never grant it.
    type Suspension: mv::BlockSuspension<Block = Self, Suspended = Self::Suspended>;
    /// Exact mutable journal while every physical execution writer is free.
    type Suspended;
    /// Original-owner reacquisition and its actual deferred release notices.
    type Resumption: mv::BlockResumption<Block = Self, Suspended = Self::Suspended>;
    /// Move only this original executing block into a mutable suspension slot.
    fn into_suspension(self) -> Self::Suspension;
    /// Move the original block into its capture slot without allocation.
    fn into_freeze_capture(self) -> Self::FreezeCapture;
    /// Consume execution authority without releasing any physical writer.
    fn into_publication(self) -> Self::Publication;
}

impl<'a, V: mv::CellValue, C: Send + Sync + 'static> OriginalPublicationBlock
    for mv::cell::Block<'a, V, C>
{
    type Publication = mv::cell::BlockPublicationSlot<'a, V, C>;
    type FreezeCapture = mv::cell::BlockCaptureSlot<'a, V, (), C>;
    type Frozen = mv::cell::Detached<V, (), C>;
    type FrozenRead = mv::cell::FrozenDetached<V, (), C>;
    type Suspension = mv::cell::BlockSuspensionSlot<'a, V, C>;
    type Suspended = mv::cell::SuspendedBlock<V, C>;
    type Resumption = mv::cell::BlockResumptionSlot<'a, V, C>;
    fn into_suspension(self) -> Self::Suspension {
        self.suspension_slot()
    }
    fn into_freeze_capture(self) -> Self::FreezeCapture {
        self.capture_slot()
    }
    fn into_publication(self) -> Self::Publication {
        self.publication_slot()
    }
}

impl<'a, K: Key, V: Value, M: mv::storage::StorageMode<K, V>> OriginalPublicationBlock
    for mv::storage::Block<'a, K, V, M>
{
    type Publication = mv::storage::BlockPublicationSlot<'a, K, V, M>;
    type FreezeCapture = mv::storage::BlockCaptureSlot<'a, K, V, (), M>;
    type Frozen = mv::storage::Detached<K, V, (), M>;
    type FrozenRead = mv::storage::FrozenDetached<K, V, (), M>;
    type Suspension = mv::storage::BlockSuspensionSlot<'a, K, V, M>;
    type Suspended = mv::storage::SuspendedBlock<'a, K, V, M>;
    type Resumption = mv::storage::BlockResumptionSlot<'a, K, V, M>;
    fn into_suspension(self) -> Self::Suspension {
        self.suspension_slot()
    }
    fn into_freeze_capture(self) -> Self::FreezeCapture {
        self.capture_slot()
    }
    fn into_publication(self) -> Self::Publication {
        self.publication_slot()
    }
}

/// Exact Cell field types keep aggregate lifetimes covariant. An associated
/// publication projection in the aggregate field type would make them invariant.
pub type CellField<'a, V, C = concread::ebrcell::Untracked> = BlockField<
    mv::cell::Block<'a, V, C>,
    mv::cell::BlockPublicationSlot<'a, V, C>,
    mv::cell::BlockCaptureSlot<'a, V, (), C>,
    mv::cell::Detached<V, (), C>,
    mv::cell::FrozenDetached<V, (), C>,
    mv::cell::BlockSuspensionSlot<'a, V, C>,
    mv::cell::SuspendedBlock<V, C>,
    mv::cell::BlockResumptionSlot<'a, V, C>,
>;

/// Exact Storage phases retain both original map generations and covariance.
pub type StorageField<'a, K, V, M = concread::bptree::Untracked> = BlockField<
    mv::storage::Block<'a, K, V, M>,
    mv::storage::BlockPublicationSlot<'a, K, V, M>,
    mv::storage::BlockCaptureSlot<'a, K, V, (), M>,
    mv::storage::Detached<K, V, (), M>,
    mv::storage::FrozenDetached<K, V, (), M>,
    mv::storage::BlockSuspensionSlot<'a, K, V, M>,
    mv::storage::SuspendedBlock<'a, K, V, M>,
    mv::storage::BlockResumptionSlot<'a, K, V, M>,
>;

enum Phase<B, P, C, F, R, S, T, U> {
    Suspending(S),
    Suspended(T),
    Resuming(U),
    Executing(B),
    Capturing(C),
    Frozen(F),
    // Stored in this exact field while the State publisher owns its row positions.
    Reading(R),
    Publishing(P),
}

/// One original typed field and its mutually exclusive execution/frozen phases.
///
/// Freezing retains the original private generations in this same inline field;
/// it creates no view, wrapper allocation or substitute execution authority.
/// Its enclosing original shell must cover this complete type before execution.
// Every child borrow checks release and execution phase. Keep them together
// ahead of the much larger publication and resumption cleanup slots.
#[repr(C)]
pub struct BlockField<
    B,
    P = <B as OriginalPublicationBlock>::Publication,
    C = <B as OriginalPublicationBlock>::FreezeCapture,
    F = <B as OriginalPublicationBlock>::Frozen,
    R = <B as OriginalPublicationBlock>::FrozenRead,
    S = <B as OriginalPublicationBlock>::Suspension,
    T = <B as OriginalPublicationBlock>::Suspended,
    U = <B as OriginalPublicationBlock>::Resumption,
> where
    B: OriginalPublicationBlock<
            Publication = P,
            FreezeCapture = C,
            Frozen = F,
            FrozenRead = R,
            Suspension = S,
            Suspended = T,
            Resumption = U,
        >,
    P: BlockPublication,
    C: BlockCapture<(), Block = B, Detached = F>,
    S: mv::BlockSuspension<Block = B, Suspended = T>,
    U: mv::BlockResumption<Block = B, Suspended = T>,
{
    released: bool,
    phase: Option<Phase<B, P, C, F, R, S, T, U>>,
    // Normal recovery restores Frozen above while retaining the actual attempt
    // cleanup here until every sibling and enclosing fence has unlocked.
    retry_cleanup: Option<P>,
    // After original payload custody: never notify while a sibling still owns
    // its writer. The enclosing aggregate retires these only after all release.
    freeze_cleanup: CaptureCleanup,
    suspension_cleanup: CaptureCleanup,
    // A resumed Block may still hold every writer; keep its emptied slot until
    // the aggregate next suspends/freezes/releases all siblings and fences.
    resumption_cleanup: Option<U>,
}

impl<B: OriginalPublicationBlock> BlockField<B> {
    pub(crate) fn new(block: B) -> Self {
        Self {
            phase: Some(Phase::Executing(block)),
            released: false,
            retry_cleanup: None,
            freeze_cleanup: CaptureCleanup::default(),
            suspension_cleanup: CaptureCleanup::default(),
            resumption_cleanup: None,
        }
    }

    /// Borrow the original executing journal without acquiring or changing publication authority.
    pub(in crate::state) fn executing_original(&self) -> Option<&B> {
        match self.phase.as_ref() {
            Some(Phase::Executing(owner)) if !self.released => Some(owner),
            _ => None,
        }
    }

    /// Transfer only an untouched executing owner to the aggregate capture path.
    pub(crate) fn into_executing(mut self) -> B {
        self.take_executing()
    }

    /// Move the exact executing owner out of its heap-resident aggregate field.
    /// The emptied field has no payload or writer to release. It cannot execute,
    /// publish, or transfer again; the returned owner retains all original custody.
    pub(crate) fn take_executing(&mut self) -> B {
        assert!(!self.released, "field was terminally released");
        assert!(
            matches!(self.phase, Some(Phase::Executing(_))),
            "field already entered publication"
        );
        match self.phase.take().expect("original field") {
            Phase::Executing(block) => block,
            _ => unreachable!("checked original execution phase"),
        }
    }

    fn begin_attached_publication(&mut self) -> &mut B::Publication {
        assert!(!self.released, "field was terminally released");
        assert!(
            matches!(self.phase, Some(Phase::Executing(_))),
            "field publication is one-shot"
        );
        let Some(Phase::Executing(block)) = self.phase.take() else {
            unreachable!("checked original execution phase")
        };
        // Only an inert original-owner move occurs outside caller custody.
        self.phase = Some(Phase::Publishing(block.into_publication()));
        let Some(Phase::Publishing(slot)) = self.phase.as_mut() else {
            unreachable!("original publication phase")
        };
        slot
    }

    pub(crate) fn prepare_publication(&mut self) {
        self.begin_attached_publication().prepare_publication();
    }

    fn publication_slot_mut(&mut self) -> &mut B::Publication {
        assert!(!self.released, "field was terminally released");
        let Some(Phase::Publishing(slot)) = self.phase.as_mut() else {
            panic!("original field was not prepared")
        };
        slot
    }

    pub(crate) fn publish_prepared(&mut self) {
        self.publication_slot_mut().publish_prepared();
    }
}

// Keep phase checks, original payloads and all release custody in this field.
// Only the physical MV operation on the borrowed slot crosses the crate boundary.
impl<B: OriginalPublicationBlock> BlockField<B>
where
    B::Publication: PublishTable,
{
    pub(super) fn prepare_attached_table(&mut self) {
        self.begin_attached_publication().prepare_attached_table();
    }

    pub(super) fn publish_table(&mut self) {
        self.publication_slot_mut().publish_table();
    }
}

impl<B: OriginalPublicationBlock> Deref for BlockField<B> {
    type Target = B;
    fn deref(&self) -> &B {
        assert!(!self.released, "field was terminally released");
        match self.phase.as_ref() {
            Some(Phase::Executing(block)) => block,
            _ => panic!("publication field has no execution authority"),
        }
    }
}
impl<B: OriginalPublicationBlock> DerefMut for BlockField<B> {
    fn deref_mut(&mut self) -> &mut B {
        assert!(!self.released, "field was terminally released");
        match self.phase.as_mut() {
            Some(Phase::Executing(block)) => block,
            _ => panic!("publication field has no execution authority"),
        }
    }
}
impl<B, P, C, F, R, S, T, U> BlockRetirement for BlockField<B, P, C, F, R, S, T, U>
where
    B: OriginalPublicationBlock<
            Publication = P,
            FreezeCapture = C,
            Frozen = F,
            FrozenRead = R,
            Suspension = S,
            Suspended = T,
            Resumption = U,
        >,
    P: BlockPublication,
    C: BlockCapture<(), Block = B, Detached = F>,
    S: mv::BlockSuspension<Block = B, Suspended = T>,
    U: mv::BlockResumption<Block = B, Suspended = T>,
{
    fn release_writers(&mut self) {
        self.released = true;
        match self.phase.as_mut() {
            Some(Phase::Executing(block)) => block.release_writers(),
            Some(Phase::Suspending(slot)) => slot.release_writers(),
            Some(Phase::Resuming(slot)) => slot.release_writers(),
            Some(Phase::Capturing(slot)) => slot.release(),
            Some(Phase::Publishing(slot)) => slot.release_writers(),
            Some(Phase::Frozen(_) | Phase::Reading(_) | Phase::Suspended(_)) | None => {}
        }
    }
}
impl<B, P, C, F, R, S, T, U> Drop for BlockField<B, P, C, F, R, S, T, U>
where
    B: OriginalPublicationBlock<
            Publication = P,
            FreezeCapture = C,
            Frozen = F,
            FrozenRead = R,
            Suspension = S,
            Suspended = T,
            Resumption = U,
        >,
    P: BlockPublication,
    C: BlockCapture<(), Block = B, Detached = F>,
    S: mv::BlockSuspension<Block = B, Suspended = T>,
    U: mv::BlockResumption<Block = B, Suspended = T>,
{
    fn drop(&mut self) {
        self.release_writers();
    }
}

#[path = "block_field/suspended.rs"]
mod suspended;

#[path = "block_field/frozen.rs"]
mod frozen;
#[path = "block_field/original_images.rs"]
mod original_images;
#[path = "block_field/read.rs"]
mod read;
#[path = "block_field/retained_read.rs"]
mod retained_read;
pub(super) use retained_read::RetainedReadPhaseError;

#[cfg(test)]
#[path = "block_field_tests.rs"]
mod tests;

/// One aggregate's exclusive permission to prepare and publish its original fields.
#[derive(Debug, PartialEq, Eq)]
pub enum AggregatePublication {
    Executing,
    Suspending,
    Suspended,
    Resuming,
    Capturing,
    Frozen,
    Reacquiring,
    Preparing,
    Prepared,
    Publishing,
    Published,
    Released,
}
impl AggregatePublication {
    pub(crate) fn begin_suspension(&mut self) {
        self.assert_executing();
        *self = Self::Suspending;
    }
    pub(crate) fn finish_suspension(&mut self) {
        assert_eq!(*self, Self::Suspending);
        *self = Self::Suspended;
    }
    pub(crate) fn begin_resumption(&mut self) {
        assert_eq!(*self, Self::Suspended);
        *self = Self::Resuming;
    }
    pub(crate) fn finish_resumption(&mut self) {
        assert_eq!(*self, Self::Resuming);
        *self = Self::Executing;
    }
    pub(crate) fn recover_resumption(&mut self) {
        assert!(matches!(*self, Self::Suspended | Self::Resuming));
        *self = Self::Suspended;
    }

    pub(crate) fn assert_executing(&self) {
        assert_eq!(*self, Self::Executing, "aggregate no longer executes");
    }
    pub(crate) fn begin_freeze(&mut self) {
        self.assert_executing();
        *self = Self::Capturing;
    }
    pub(crate) fn finish_freeze(&mut self) {
        assert_eq!(*self, Self::Capturing);
        *self = Self::Frozen;
    }
    pub(crate) fn begin_reacquisition(&mut self) {
        assert_eq!(*self, Self::Frozen, "original frozen aggregate required");
        *self = Self::Reacquiring;
    }
    pub(crate) fn finish_reacquisition(&mut self) {
        assert_eq!(*self, Self::Reacquiring);
        *self = Self::Prepared;
    }
    pub(crate) fn recover_reacquisition(&mut self) {
        assert!(matches!(
            *self,
            Self::Frozen | Self::Reacquiring | Self::Prepared
        ));
        *self = Self::Frozen;
    }
    pub(crate) fn assert_frozen(&self) {
        assert_eq!(
            *self,
            Self::Frozen,
            "complete original frozen aggregate required"
        );
    }
    pub(crate) fn begin_preparation(&mut self) {
        self.assert_executing();
        *self = Self::Preparing;
    }
    pub(crate) fn finish_preparation(&mut self) {
        assert_eq!(*self, Self::Preparing);
        *self = Self::Prepared;
    }
    pub(crate) fn begin_publication(&mut self) {
        assert_eq!(
            *self,
            Self::Prepared,
            "all original fields must prepare before any publishes"
        );
        *self = Self::Publishing;
    }
    pub(crate) fn finish_publication(&mut self) {
        assert_eq!(*self, Self::Publishing);
        *self = Self::Published;
    }
    pub(crate) fn release(&mut self) {
        *self = Self::Released;
    }
}
