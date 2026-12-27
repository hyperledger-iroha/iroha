//! Caller-owned World acquisition and retirement from the sole field inventory.
//!
//! All inert field slots exist before the first writer is acquired. A callee
//! that unwinds leaves its original partial state in its slot; aggregate Drop
//! releases every physical writer before any slot destroys values or notifies.

use super::{
    WorldBlock,
    block_field::{BlockField, OriginalPublicationBlock},
};
use iroha_world_tables::world_field_operation;
use mv::storage::AdmittedStorageError;
use mv::{BlockAcquisition, BlockMode, BlockRetirement};

mod original_control;
#[cfg(test)]
pub(super) use original_control::OriginalControlSource;
pub(super) use original_control::{
    OriginalWorldFields, WorldPlacement, add_original_control_demand, initialize_original_field,
    original_cell,
};

/// Acquisition adapters retain actual slots and forward physical or policy refusal.
pub(super) trait WorldFieldAcquisition {
    type Block;
    fn try_initialize(&mut self, mode: BlockMode) -> Result<(), AdmittedStorageError>;
    fn release(&mut self);
    fn take_block(&mut self) -> Self::Block;
    #[cfg(test)]
    fn into_block(self) -> Self::Block;
}
pub(super) struct OrdinaryAcquisition<A: BlockAcquisition>(pub(super) A);
impl<A: BlockAcquisition> WorldFieldAcquisition for OrdinaryAcquisition<A> {
    type Block = A::Block;
    fn try_initialize(&mut self, mode: BlockMode) -> Result<(), AdmittedStorageError> {
        self.0.initialize(mode);
        Ok(())
    }
    fn release(&mut self) {
        self.0.release();
    }
    fn take_block(&mut self) -> Self::Block {
        self.0.take_block()
    }
    #[cfg(test)]
    fn into_block(self) -> Self::Block {
        self.0.into_block()
    }
}
// The World still owns every slot, including partially initialized pairs.
// Resolve ordinary model tables at compile time. Prepaid maps, Cells, trigger
// sets and Core-specific tables keep their original acquisition policy.
pub(super) trait InitializeField<const MODEL: bool>: WorldFieldAcquisition {
    fn initialize_field(&mut self, mode: BlockMode) -> Result<(), AdmittedStorageError>;
}

impl<A: WorldFieldAcquisition> InitializeField<false> for A {
    fn initialize_field(&mut self, mode: BlockMode) -> Result<(), AdmittedStorageError> {
        self.try_initialize(mode)
    }
}

impl<A: iroha_world_tables::AcquireTable> InitializeField<true> for OrdinaryAcquisition<A> {
    fn initialize_field(&mut self, mode: BlockMode) -> Result<(), AdmittedStorageError> {
        self.0.initialize_table(mode);
        Ok(())
    }
}

/// Cells retain their original partial pair on nonblocking acquisition refusal.
pub(super) struct CellAcquisition<
    'a,
    V: mv::CellValue,
    C: Send + Sync + 'static = concread::ebrcell::Untracked,
>(pub(super) mv::cell::BlockAcquisitionSlot<'a, V, C>);
impl<'a, V: mv::CellValue, C: Send + Sync + 'static> WorldFieldAcquisition
    for CellAcquisition<'a, V, C>
{
    type Block = mv::cell::Block<'a, V, C>;
    fn try_initialize(&mut self, mode: BlockMode) -> Result<(), AdmittedStorageError> {
        #[cfg(all(test, sumeragi_core_mutation = "HC71"))]
        {
            self.0.initialize(mode);
            return Ok(());
        }
        self.0.try_initialize(mode)
    }
    fn release(&mut self) {
        self.0.release();
    }
    fn take_block(&mut self) -> Self::Block {
        self.0.take_block()
    }
    #[cfg(test)]
    fn into_block(self) -> Self::Block {
        self.0.into_block()
    }
}

/// Admitted maps retain their original pair and aggregate refund scope on refusal.
pub(super) struct PrepaidAcquisition<'a, K, V, P>(
    pub(super) mv::storage::BlockAcquisitionSlot<'a, K, V, concread::bptree::Prepaid<P>>,
)
where
    K: mv::Key,
    V: mv::Value,
    P: mv::storage::AdmittedStoragePolicy
        + concread::bptree::ClonePlanning<K, V>
        + concread::bptree::ClonePlanning<K, Option<V>>;
impl<'a, K, V, P> WorldFieldAcquisition for PrepaidAcquisition<'a, K, V, P>
where
    K: mv::Key,
    V: mv::Value,
    P: mv::storage::AdmittedStoragePolicy
        + concread::bptree::ClonePlanning<K, V>
        + concread::bptree::ClonePlanning<K, Option<V>>,
{
    type Block = mv::storage::Block<'a, K, V, concread::bptree::Prepaid<P>>;
    fn try_initialize(&mut self, mode: BlockMode) -> Result<(), AdmittedStorageError> {
        self.0.try_initialize(mode)
    }
    fn release(&mut self) {
        self.0.release();
    }
    fn take_block(&mut self) -> Self::Block {
        self.0.take_block()
    }
    #[cfg(test)]
    fn into_block(self) -> Self::Block {
        self.0.into_block()
    }
}

pub(super) trait IntoWorldField {
    type Field;
    fn into_world_field(self) -> Self::Field;
}
impl<B: OriginalPublicationBlock> IntoWorldField for B {
    type Field = BlockField<B>;
    fn into_world_field(self) -> Self::Field {
        BlockField::new(self)
    }
}
impl IntoWorldField for super::TriggerSetBlock<'_> {
    type Field = Self;
    fn into_world_field(self) -> Self {
        self
    }
}

// Admitted tables need a scope argument. The entire aggregate retains
// that original scope until every ordinary and prepaid sibling has released.
macro_rules! install_frozen_world_field {
    ($fields:ident, $target:ident, $scope:expr, runtime_generic_artifacts) => {
        $fields
            .runtime_generic_artifacts
            .install_frozen_publication_owned(&$target.runtime_generic_artifacts, $scope)
    };
    ($fields:ident, $target:ident, $scope:expr, runtime_generic_values) => {
        $fields
            .runtime_generic_values
            .install_frozen_publication_owned(&$target.runtime_generic_values, $scope)
    };
    ($fields:ident, $target:ident, $scope:expr, sccp_light_client_sets) => {
        $fields
            .sccp_light_client_sets
            .install_frozen_publication_owned(&$target.sccp_light_client_sets, $scope)
    };
    ($fields:ident, $target:ident, $scope:expr, sccp_reconciliations) => {
        $fields
            .sccp_reconciliations
            .install_frozen_publication_owned(&$target.sccp_reconciliations, $scope)
    };
    ($fields:ident, $target:ident, $scope:expr, sccp_reconciliation_proven) => {
        $fields
            .sccp_reconciliation_proven
            .install_frozen_publication_owned(&$target.sccp_reconciliation_proven, $scope)
    };
    ($fields:ident, $target:ident, $scope:expr, sccp_pending_refund_amount) => {
        $fields
            .sccp_pending_refund_amount
            .install_frozen_publication_owned(&$target.sccp_pending_refund_amount, $scope)
    };
    ($fields:ident, $target:ident, $scope:expr, sccp_reconciliation_due) => {
        $fields
            .sccp_reconciliation_due
            .install_frozen_publication_owned(&$target.sccp_reconciliation_due, $scope)
    };
    ($fields:ident, $target:ident, $scope:expr, sccp_anchor_chunks) => {
        $fields
            .sccp_anchor_chunks
            .install_frozen_publication_owned(&$target.sccp_anchor_chunks, $scope)
    };
    ($fields:ident, $target:ident, $scope:expr, sccp_committee_generations) => {
        $fields
            .sccp_committee_generations
            .install_frozen_publication_owned(&$target.sccp_committee_generations, $scope)
    };
    ($fields:ident, $target:ident, $scope:expr, sccp_forgery_offences) => {
        $fields
            .sccp_forgery_offences
            .install_frozen_publication_owned(&$target.sccp_forgery_offences, $scope)
    };
    ($fields:ident, $target:ident, $scope:expr, consensus_evidence) => {
        $fields
            .consensus_evidence
            .install_frozen_publication_owned(&$target.consensus_evidence, $scope)
    };
    ($fields:ident, $target:ident, $scope:expr, $field:ident) => {
        $fields.$field.install_frozen_publication(&$target.$field)
    };
}

macro_rules! declare_world_acquisition {
    (; [$($prefix:ident,)*] [$($privacy:ident,)*] [$($suffix:ident,)*]) => {
        // Generic parameter names deliberately follow the single field census.
        #[allow(non_camel_case_types)]
        pub(super) struct WorldAcquisition<
            $($prefix: WorldFieldAcquisition,)*
            $($privacy: WorldFieldAcquisition,)*
            $($suffix: WorldFieldAcquisition,)*
        > {
            $(pub(super) $prefix: Option<$prefix>,)*
            $(pub(super) $privacy: Option<$privacy>,)*
            $(pub(super) $suffix: Option<$suffix>,)*
        }

        #[allow(non_camel_case_types)]
        impl<$($prefix: WorldFieldAcquisition,)* $($privacy: WorldFieldAcquisition,)* $($suffix: WorldFieldAcquisition,)*>
            WorldAcquisition<$($prefix,)* $($privacy,)* $($suffix,)*>
        {
            pub(super) fn release_all(&mut self) {
                $(if let Some(field) = self.$prefix.as_mut() { field.release(); })*
                $(if let Some(field) = self.$privacy.as_mut() { field.release(); })*
                $(if let Some(field) = self.$suffix.as_mut() { field.release(); })*
            }

            pub(super) fn try_initialize(&mut self, mode: BlockMode) -> Result<(), AdmittedStorageError>
            where
                $($prefix: InitializeField<{ iroha_world_tables::is_model_table!($prefix) }>,)*
                $($privacy: InitializeField<{ iroha_world_tables::is_model_table!($privacy) }>,)*
                $($suffix: InitializeField<{ iroha_world_tables::is_model_table!($suffix) }>,)*
            {
                $(InitializeField::<{ iroha_world_tables::is_model_table!($prefix) }>::initialize_field(
                    self.$prefix.as_mut().expect("original field acquisition"), mode,
                )?;)*
                $(InitializeField::<{ iroha_world_tables::is_model_table!($privacy) }>::initialize_field(
                    self.$privacy.as_mut().expect("original field acquisition"), mode,
                )?;)*
                $(InitializeField::<{ iroha_world_tables::is_model_table!($suffix) }>::initialize_field(
                    self.$suffix.as_mut().expect("original field acquisition"), mode,
                )?;)*
                Ok(())
            }
        }

        #[allow(non_camel_case_types)]
        impl<$($prefix: WorldFieldAcquisition,)* $($privacy: WorldFieldAcquisition,)* $($suffix: WorldFieldAcquisition,)*>
            Drop for WorldAcquisition<$($prefix,)* $($privacy,)* $($suffix,)*>
        {
            fn drop(&mut self) {
                self.release_all();
                // Automatic field drop now reclaims payloads/charges and wakes
                // original waiters only after all acquired writers are free.
            }
        }

        #[allow(non_camel_case_types)]
        impl<$($prefix: WorldFieldAcquisition,)* $($privacy: WorldFieldAcquisition,)* $($suffix: WorldFieldAcquisition,)*>
            original_control::ReleaseWorldAcquisition for WorldAcquisition<$($prefix,)* $($privacy,)* $($suffix,)*>
        {
            fn release_all(&mut self) { WorldAcquisition::release_all(self); }
        }

        impl<'world> WorldBlock<'world> {
            /// Install every original field before any physical writer releases.
            /// Retain mutable journals without granting ordinary Frozen any execution authority.
            pub(super) fn begin_suspension(&mut self) {
                self.publication.begin_suspension();
                let fields = self.fields.as_mut().expect("original World block fields");
                $(fields.$prefix.begin_suspension();)*
                $(fields.$privacy.begin_suspension();)*
                $(fields.$suffix.begin_suspension();)*
            }
            pub(super) fn finish_suspension(&mut self) {
                let fields = self.fields.as_mut().expect("original World block fields");
                $(fields.$prefix.finish_suspension();)*
                $(fields.$privacy.finish_suspension();)*
                $(fields.$suffix.finish_suspension();)*
                self.publication.finish_suspension();
            }
            pub(super) fn install_suspended_resumption(&mut self, target: &'world super::World) {
                self.publication.begin_resumption();
                let fields = self.fields.as_mut().expect("original World block fields");
                $(fields.$prefix.install_suspended_resumption(&target.$prefix);)*
                $(fields.$privacy.install_suspended_resumption(&target.$privacy);)*
                $(fields.$suffix.install_suspended_resumption(&target.$suffix);)*
            }
            pub(super) fn try_resume(&mut self) -> Result<(), mv::PublicationPreparationError<core::convert::Infallible>> {
                let fields = self.fields.as_mut().expect("original World block fields");
                $(world_field_operation!(fields.$prefix, try_resume_table, try_resume)?;)*
                $(world_field_operation!(fields.$privacy, try_resume_table, try_resume)?;)*
                $(world_field_operation!(fields.$suffix, try_resume_table, try_resume)?;)*
                Ok(())
            }
            pub(super) fn finish_resumption(&mut self) {
                let fields = self.fields.as_mut().expect("original World block fields");
                $(fields.$prefix.finish_resumption();)*
                $(fields.$privacy.finish_resumption();)*
                $(fields.$suffix.finish_resumption();)*
                self.publication.finish_resumption();
            }
            pub(super) fn recover_resumption(&mut self) {
                let fields = self.fields.as_mut().expect("original World block fields");
                $(fields.$prefix.recover_resumption();)*
                $(fields.$privacy.recover_resumption();)*
                $(fields.$suffix.recover_resumption();)*
                self.publication.recover_resumption();
            }
            pub(super) fn retire_suspension_cleanup(&mut self) {
                let fields = self.fields.as_mut().expect("original World block fields");
                $(fields.$prefix.retire_suspension_cleanup();)*
                $(fields.$privacy.retire_suspension_cleanup();)*
                $(fields.$suffix.retire_suspension_cleanup();)*
            }
            pub(super) fn begin_freeze(&mut self) {
                self.publication.begin_freeze();
                let fields = self.fields.as_mut().expect("original World block fields");
                $(fields.$prefix.begin_freeze();)*
                $(fields.$privacy.begin_freeze();)*
                $(fields.$suffix.begin_freeze();)*
            }
            pub(super) fn finish_freeze(&mut self) {
                let fields = self.fields.as_mut().expect("original World block fields");
                $(fields.$prefix.finish_freeze();)*
                $(fields.$privacy.finish_freeze();)*
                $(fields.$suffix.finish_freeze();)*
                self.publication.finish_freeze();
            }
            /// Keep the original typed shell while binding each exact source.
            pub(super) fn install_frozen_publication(
                &mut self, target: &'world super::World,
            ) -> Result<(), AdmittedStorageError> {
                self.publication.begin_reacquisition();
                let fields: &mut super::WorldBlockFields<'world> = self.fields.as_mut().expect("original World block fields");
                $(install_frozen_world_field!(fields, target, &self._refund_scope, $prefix)?;)*
                $(install_frozen_world_field!(fields, target, &self._refund_scope, $privacy)?;)*
                $(install_frozen_world_field!(fields, target, &self._refund_scope, $suffix)?;)*
                Ok(())
            }
            pub(super) fn try_prepare_frozen_publication(&mut self)
                -> Result<(), mv::PublicationPreparationError<core::convert::Infallible>> {
                let fields = self.fields.as_mut().expect("original World block fields");
                $(world_field_operation!(fields.$prefix, try_prepare_frozen_table, try_prepare_frozen_publication)?;)*
                $(world_field_operation!(fields.$privacy, try_prepare_frozen_table, try_prepare_frozen_publication)?;)*
                $(world_field_operation!(fields.$suffix, try_prepare_frozen_table, try_prepare_frozen_publication)?;)*
                self.publication.finish_reacquisition();
                Ok(())
            }
            pub(super) fn recover_installed_frozen_publication(&mut self) {
                let fields = self.fields.as_mut().expect("original World block fields");
                $(world_field_operation!(fields.$prefix, recover_installed_table, recover_installed_frozen_publication);)*
                $(world_field_operation!(fields.$privacy, recover_installed_table, recover_installed_frozen_publication);)*
                $(world_field_operation!(fields.$suffix, recover_installed_table, recover_installed_frozen_publication);)*
                self.publication.recover_reacquisition();
            }
            /// Call only after all State participants and fences are unlocked.
            pub(super) fn retire_frozen_cleanup(&mut self) {
                self.publication.assert_frozen();
                let fields = self.fields.as_mut().expect("original World block fields");
                $(fields.$prefix.retire_frozen_cleanup();)*
                $(fields.$privacy.retire_frozen_cleanup();)*
                $(fields.$suffix.retire_frozen_cleanup();)*
            }
            pub(super) fn prepare_publication(&mut self) {
                self.publication.begin_preparation();
                let fields = self.fields.as_mut().expect("original World block fields");
                $(world_field_operation!(fields.$prefix, prepare_attached_table, prepare_publication);)*
                $(world_field_operation!(fields.$privacy, prepare_attached_table, prepare_publication);)*
                $(world_field_operation!(fields.$suffix, prepare_attached_table, prepare_publication);)*
                self.publication.finish_preparation();
            }
            pub(super) fn publish_prepared(&mut self) {
                self.publication.begin_publication();
                let fields = self.fields.as_mut().expect("original World block fields");
                $(world_field_operation!(fields.$prefix, publish_table, publish_prepared);)*
                $(world_field_operation!(fields.$privacy, publish_table, publish_prepared);)*
                $(world_field_operation!(fields.$suffix, publish_table, publish_prepared);)*
                self.publication.finish_publication();
            }
        }

        impl BlockRetirement for WorldBlock<'_> {
            fn release_writers(&mut self) {
                self.publication.release();
                if let Some(fields) = self.fields.as_mut() {
                    $(fields.$prefix.release_writers();)*
                    $(fields.$privacy.release_writers();)*
                    $(fields.$suffix.release_writers();)*
                }
            }
        }
    };
}

with_world_overlay_fields!(declare_world_acquisition);

// Populate inert slots through a borrowed closure before native initialization.
// Per-field constructor temporaries must leave the stack before payload work;
// the enclosing acquisition owner itself stays in its caller throughout.
#[inline(never)]
pub(super) fn fill_world_acquisition<R>(fill: impl FnOnce() -> R) -> R {
    fill()
}

impl Drop for WorldBlock<'_> {
    fn drop(&mut self) {
        self.release_writers();
    }
}

/// Construct the original notification control from the complete admitted World demand.
/// No writer exists yet, so a physical refusal retires only its unused exact charge.
pub(super) fn original_refund_scope(
    budget: &iroha_allocation::AllocationBudget,
    reservation: &mut iroha_allocation::AllocationReservation,
) -> Result<iroha_allocation::OwnedAllocationScope, AdmittedStorageError> {
    use iroha_allocation::{OwnedAllocationScope, OwnedScopeError};

    if !reservation.belongs_to(budget) {
        return Err(AdmittedStorageError::ScopeIdentity);
    }
    let charge = reservation
        .try_split(OwnedAllocationScope::allocation_layout())
        .map_err(|error| AdmittedStorageError::PolicyDemand {
            expected_bytes: error.requested_bytes,
            remaining_bytes: error.remaining_bytes,
        })?;
    OwnedAllocationScope::try_from_charge(budget, charge).map_err(|(charge, error)| {
        drop(charge);
        match error {
            OwnedScopeError::ForeignPool => AdmittedStorageError::ScopeIdentity,
            OwnedScopeError::LayoutMismatch { expected, actual } => {
                AdmittedStorageError::PolicyDemand {
                    expected_bytes: expected.size(),
                    remaining_bytes: actual.size(),
                }
            }
            OwnedScopeError::Allocator { layout } => AdmittedStorageError::Allocator { layout },
        }
    })
}

macro_rules! build_world_block_from_fields {
    ($state:expr, $mode:expr, $budget:expr;
        [$($prefix:ident,)*] [$($privacy:ident,)*] [$($suffix:ident,)*]) => {{
        let budget = $budget;
        let mut demand = world_acquisition::OriginalWorldFields::layout().size()
            .checked_add(iroha_allocation::OwnedAllocationScope::allocation_layout().size())
            .ok_or(mv::storage::AdmittedStorageError::Allocation(iroha_allocation::AllocationRefusal::DemandOverflow))?;
        // SPEC: §13.4 HC980 restores a real prematurely admitted refund scope.
        #[cfg(all(test, sumeragi_core_mutation = "HC980"))]
        let refund_scope = {
            let mut early = budget.try_reserve(iroha_allocation::OwnedAllocationScope::allocation_layout())
                .map_err(mv::storage::AdmittedStorageError::Allocation)?;
            demand -= iroha_allocation::OwnedAllocationScope::allocation_layout().size();
            world_acquisition::original_refund_scope(budget, &mut early)?
        };
        // End the complete read-only census frame, including each propagated
        // error temporary, before allocating controls or acquiring any writer.
        world_acquisition::fill_world_acquisition(|| -> Result<(), mv::storage::AdmittedStorageError> {
            $(world_acquisition::add_original_control_demand(&$state.$prefix, &mut demand)?;)*
            $(world_acquisition::add_original_control_demand(&$state.$privacy, &mut demand)?;)*
            $(world_acquisition::add_original_control_demand(&$state.$suffix, &mut demand)?;)*
            Ok(())
        })?;
        // Admit the complete concrete control demand, including the refund scope,
        // before any allocation or physical writer. A capacity refusal must not
        // free its own freshly admitted scope and satisfy its original wait.
        let mut reservation = budget.try_reserve_bytes(demand).map_err(mv::storage::AdmittedStorageError::Allocation)?;
        // Declared before every field owner: all partial values and sibling writers
        // retire before this original notification scope can release.
        #[cfg(not(all(test, sumeragi_core_mutation = "HC980")))]
        let refund_scope = world_acquisition::original_refund_scope(budget, &mut reservation)?;
        let mut fields = world_acquisition::OriginalWorldFields::reserve(&mut reservation)?;
        let mut pending = world_acquisition::WorldAcquisition {
            $($prefix: None,)*
            $($privacy: None,)*
            $($suffix: None,)*
        };
        // Fill the same caller-owned slots one at a time before acquiring any
        // writer, without retaining a full composite initializer temporary.
        world_acquisition::fill_world_acquisition(|| -> Result<(), mv::storage::AdmittedStorageError> {
            $(world_acquisition::initialize_original_field(&mut pending.$prefix, &$state.$prefix, budget, &refund_scope, &mut reservation)?;)*
            $(world_acquisition::initialize_original_field(&mut pending.$privacy, &$state.$privacy, budget, &refund_scope, &mut reservation)?;)*
            $(world_acquisition::initialize_original_field(&mut pending.$suffix, &$state.$suffix, budget, &refund_scope, &mut reservation)?;)*
            Ok(())
        })?;
        assert_eq!(reservation.remaining_bytes(), 0, "complete original World control inventory");
        pending.try_initialize($mode)?;
        world_acquisition::fill_world_acquisition(|| {
            let mut initialization = world_acquisition::WorldPlacement::new(&mut fields, &mut pending);
            let (fields, pending) = initialization.parts();
            let target = fields.uninitialized_pointer();
            // SAFETY: the one original prepaid slot is still length zero. The
            // exhaustive census writes each distinct field exactly once. Its
            // initialized prefix is recorded after each infallible pointer write.
            // The placement guard releases every moved/unmoved writer on unwind
            // before the original owner drops this initialized prefix.
            #[allow(unsafe_code)]
            unsafe {
                fields.write_next(std::ptr::addr_of_mut!((*target).dataspace_catalog), iroha_data_model::nexus::DataSpaceCatalog::default());
                $(fields.take_next(std::ptr::addr_of_mut!((*target).$prefix), pending.$prefix.as_mut().expect("original field acquisition"));)*
                $(fields.take_next(std::ptr::addr_of_mut!((*target).$privacy), pending.$privacy.as_mut().expect("original field acquisition"));)*
                $(fields.take_next(std::ptr::addr_of_mut!((*target).$suffix), pending.$suffix.as_mut().expect("original field acquisition"));)*
                fields.write_next(std::ptr::addr_of_mut!((*target).external_event_buf), Vec::new());
            }
            initialization.finish();
        });
        Ok(WorldBlock {
            quantity_scratch: Default::default(),
            uid_binding_run: None,
            policy_decode_controls: None,
            publication: block_field::AggregatePublication::Executing,
            fields: Some(fields),
            _refund_scope: refund_scope,
        })
    }};
}

macro_rules! build_world_block {
    ($state:expr, $mode:expr, $budget:expr) => {
        with_world_overlay_fields!(build_world_block_from_fields, $state, ($mode), ($budget))
    };
}

#[cfg(test)]
#[path = "world_acquisition/admission_tests.rs"]
mod admission_tests;
#[cfg(test)]
#[path = "world_acquisition/original_control_tests.rs"]
mod original_control_tests;
#[cfg(test)]
pub(super) use original_control_tests::prepaid_world_table_writer_bytes;

/// Test accounting follows the same complete inventory as actual acquisition.
#[cfg(test)]
pub(super) fn original_world_cell_control_bytes(world: &super::World) -> usize {
    macro_rules! sum_successors {
        ($owner:ident; [$($prefix:ident,)*] [$($privacy:ident,)*] [$($suffix:ident,)*]) => {{
            let mut bytes = 0;
            $(bytes += $owner.$prefix.generation_layouts().into_iter().chain([$owner.$prefix.successor_layout()]).flatten().map(|layout: std::alloc::Layout| layout.size()).sum::<usize>();)*
            $(bytes += $owner.$privacy.generation_layouts().into_iter().chain([$owner.$privacy.successor_layout()]).flatten().map(|layout: std::alloc::Layout| layout.size()).sum::<usize>();)*
            $(bytes += $owner.$suffix.generation_layouts().into_iter().chain([$owner.$suffix.successor_layout()]).flatten().map(|layout: std::alloc::Layout| layout.size()).sum::<usize>();)*
            bytes
        }};
    }
    with_world_overlay_fields!(sum_successors, world)
}

/// Exact current/undo layouts and successor controls of every funded World Cell.
#[cfg(test)]
pub(super) fn original_world_funded_cell_bytes(world: &super::World) -> (usize, usize) {
    macro_rules! sum_funded {
        ($owner:ident; [$($prefix:ident,)*] [$($privacy:ident,)*] [$($suffix:ident,)*]) => {{
            let mut generations = 0;
            let mut successors = 0;
            $(for layout in $owner.$prefix.generation_layouts().into_iter().flatten() { generations += layout.size(); }
            if $owner.$prefix.generation_layouts().iter().any(Option::is_some) { successors += $owner.$prefix.successor_layout().unwrap().size(); })*
            $(for layout in $owner.$privacy.generation_layouts().into_iter().flatten() { generations += layout.size(); }
            if $owner.$privacy.generation_layouts().iter().any(Option::is_some) { successors += $owner.$privacy.successor_layout().unwrap().size(); })*
            $(for layout in $owner.$suffix.generation_layouts().into_iter().flatten() { generations += layout.size(); }
            if $owner.$suffix.generation_layouts().iter().any(Option::is_some) { successors += $owner.$suffix.successor_layout().unwrap().size(); })*
            (generations, successors)
        }};
    }
    with_world_overlay_fields!(sum_funded, world)
}

/// Validate fixed original pools before a State accepts ownership of its World.
/// This uses the sole field inventory and reads only pool identity handles: it
/// allocates nothing, obtains no physical writer and never rebinds stored roots.
pub(super) fn validate_world_original_pools(
    world: &super::World,
    budget: &iroha_allocation::AllocationBudget,
) -> Result<(), AdmittedStorageError> {
    macro_rules! validate_pools {
        ($owner:ident, $budget:ident; [$($prefix:ident,)*] [$($privacy:ident,)*] [$($suffix:ident,)*]) => {{
            $(if !original_control::OriginalControlSource::original_pool_matches(&$owner.$prefix, $budget) { return Err(AdmittedStorageError::ScopeIdentity); })*
            $(if !original_control::OriginalControlSource::original_pool_matches(&$owner.$privacy, $budget) { return Err(AdmittedStorageError::ScopeIdentity); })*
            $(if !original_control::OriginalControlSource::original_pool_matches(&$owner.$suffix, $budget) { return Err(AdmittedStorageError::ScopeIdentity); })*
            Ok(())
        }};
    }
    with_world_overlay_fields!(validate_pools, world, budget)
}

#[cfg(test)]
#[path = "world_acquisition/pool_identity_tests.rs"]
mod pool_identity_tests;

#[cfg(test)]
#[path = "world_acquisition/model_tests.rs"]
mod model_tests;
