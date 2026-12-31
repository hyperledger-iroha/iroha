//! Actual allocator refusal and reclamation of the World shell and a shared AMX parent.

use iroha_allocation::AllocationBudget;
use iroha_core::state::{World, WorldBlockFields};
use mv::storage::AdmittedStorageError;
use std::{
    alloc::{GlobalAlloc, Layout, System},
    cell::Cell,
    ptr,
};

#[derive(Clone, Copy)]
struct Observed {
    layout: Layout,
    fail: bool,
    allocations: usize,
    frees: usize,
    pointer: usize,
    original_budget: *const AllocationBudget,
    reserved_at_free: usize,
}
thread_local! {
    static OBSERVED: Cell<Option<Observed>> = const { Cell::new(None) };
}
struct Allocator;

#[allow(unsafe_code)]
unsafe impl GlobalAlloc for Allocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let refuse = OBSERVED
            .try_with(|active| {
                let Some(mut value) = active.get() else {
                    return false;
                };
                if value.layout != layout {
                    return false;
                }
                value.allocations += 1;
                let refuse = value.fail;
                value.fail = false;
                active.set(Some(value));
                refuse
            })
            .unwrap_or(false);
        if refuse {
            return ptr::null_mut();
        }
        // SAFETY: forward the caller's unchanged allocation request.
        let pointer = unsafe { System.alloc(layout) };
        let _ = OBSERVED.try_with(|active| {
            if let Some(mut value) = active.get()
                && value.layout == layout
            {
                value.pointer = pointer as usize;
                active.set(Some(value));
            }
        });
        pointer
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        let _ = OBSERVED.try_with(|active| {
            if let Some(mut value) = active.get()
                && value.layout == layout
                && value.pointer == pointer as usize
            {
                // SAFETY: Scope retains this borrow on this thread until
                // observation is disabled. Each matching owner is destroyed
                // in this scope. No pointer escapes the observer.
                value.reserved_at_free = unsafe { &*value.original_budget }.reserved_bytes();
                value.frees += 1;
                active.set(Some(value));
            }
        });
        // SAFETY: the original pointer/layout pair is returned unchanged.
        unsafe { System.dealloc(pointer, layout) };
    }

    unsafe fn realloc(&self, pointer: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        // SAFETY: preserve the caller's live allocation and requested size.
        unsafe { System.realloc(pointer, layout, size) }
    }
}
#[global_allocator]
static ALLOCATOR: Allocator = Allocator;

struct Scope<'a>(&'a AllocationBudget);
impl<'a> Scope<'a> {
    fn new(source: &'a AllocationBudget, fail: bool) -> Self {
        Self::with_layout(source, fail, Layout::new::<WorldBlockFields<'static>>())
    }
    fn with_layout(source: &'a AllocationBudget, fail: bool, layout: Layout) -> Self {
        assert!(OBSERVED.with(Cell::get).is_none());
        OBSERVED.with(|active| {
            active.set(Some(Observed {
                layout,
                fail,
                allocations: 0,
                frees: 0,
                pointer: 0,
                original_budget: ptr::from_ref(source),
                reserved_at_free: 0,
            }))
        });
        Self(source)
    }
    fn read(&self) -> Observed {
        let _ = self.0;
        OBSERVED.with(Cell::get).unwrap()
    }
}
impl Drop for Scope<'_> {
    fn drop(&mut self) {
        OBSERVED.with(|active| active.set(None));
    }
}

#[test]
fn exact_original_world_shell_allocator_refusal_and_release_in_both_modes() {
    for replacement in [false, true] {
        let original_limit = 64 * 1024 * 1024;
        let source = AllocationBudget::new(original_limit);
        // Prepaid current roots must already belong to the source being observed.
        // Keep World construction outside the shell allocator observation itself.
        let world = World::try_with_execution_budget([], [], [], &source).unwrap();
        let baseline = source.reserved_bytes();
        assert!(
            baseline > 0,
            "live World retains its original current roots"
        );
        let foreign = AllocationBudget::new(source.limit_bytes());
        {
            let observed = Scope::new(&source, true);
            let result = if replacement {
                world.try_block_and_revert(&source)
            } else {
                world.try_block(&source)
            };
            let error = match result {
                Ok(_) => panic!("actual shell allocator must refuse"),
                Err(error) => error,
            };
            assert_eq!(
                error,
                AdmittedStorageError::Allocator {
                    layout: Layout::new::<WorldBlockFields<'static>>()
                }
            );
            assert!(
                error.release_wait().is_none(),
                "no fabricated capacity observation"
            );
            assert_eq!(observed.read().allocations, 1);
            assert_eq!(observed.read().frees, 0, "no backing exists on refusal");
            assert_eq!(source.reserved_bytes(), baseline);
            assert_eq!(foreign.reserved_bytes(), 0);
        }
        {
            let observed = Scope::new(&source, false);
            let original = if replacement {
                world.try_block_and_revert(&source)
            } else {
                world.try_block(&source)
            }
            .unwrap();
            assert_eq!(observed.read().allocations, 1);
            assert_eq!(observed.read().pointer, ptr::from_ref(&*original) as usize);
            let occupied = source.reserved_bytes();
            assert!(occupied > baseline + Layout::new::<WorldBlockFields<'static>>().size());
            source.set_limit_bytes(0);
            assert_eq!(source.reserved_bytes(), occupied);
            drop(original);
            assert_eq!(observed.read().frees, 1);
            assert!(
                observed.read().reserved_at_free
                    >= baseline + Layout::new::<WorldBlockFields<'static>>().size(),
                "original backing remains charged until its real deallocation"
            );
            assert_eq!(source.reserved_bytes(), baseline);
            assert_eq!(foreign.reserved_bytes(), 0);
        }
        // A foreign pool cannot supply the retained current roots' authority, even
        // though it still has its original capacity while the source limit is zero.
        assert!(matches!(
            if replacement {
                world.try_block_and_revert(&foreign)
            } else {
                world.try_block(&foreign)
            },
            Err(AdmittedStorageError::ScopeIdentity)
        ));
        assert_eq!(foreign.reserved_bytes(), 0);
        assert_eq!(source.reserved_bytes(), baseline);
        assert_eq!(source.limit_bytes(), 0);
        // Restore only the initial ceiling for the final reuse. Every actual field
        // writer must be available after physical refusal, abort and wrong-pool refusal.
        source.set_limit_bytes(original_limit);
        // The final reuse also retains the parameter cell's value. A clone shares the
        // original graph allocation, which the World charged to this source, without
        // charging it again; it lets the graph's own charge be observed after the cell
        // generations retire.
        let parameters = {
            let block = world.try_block(&source).unwrap();
            block.parameters.get().clone()
        };
        assert_eq!(source.reserved_bytes(), baseline);
        let retirement_pin = crossbeam_epoch::pin();
        drop(world);
        retirement_pin.flush();
        let pinned = source.reserved_bytes();
        drop(retirement_pin);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
        while pinned.checked_sub(source.reserved_bytes()) != Some(world_cell_generation_bytes()) {
            assert!(
                std::time::Instant::now() < deadline,
                "original World EBR charges did not retire"
            );
            crossbeam_epoch::pin().flush();
            std::thread::yield_now();
        }
        let parameter_graph = source.reserved_bytes();
        assert!(
            parameter_graph > 0,
            "the parameter graph stays charged while a retained owner shares it"
        );
        drop(parameters);
        assert_eq!(source.reserved_bytes(), 0);
        assert_eq!(
            pinned,
            world_cell_generation_bytes() + parameter_graph,
            "all nine funded current/undo pairs and the parameter graph they own retain their original charges while pinned"
        );
        assert_eq!(foreign.reserved_bytes(), 0);
    }
}

// These are the nine funded Cell types of the initial World; the integration
// boundary does not expose their private fields or treat their values as charges.
fn world_cell_generation_bytes() -> usize {
    use iroha_allocation::AllocationCharge;
    use iroha_core::{
        smartcontracts::isi::sccp::anchor_record::RetainedSccpAnchors,
        state::RetainedStateParameters,
        sumeragi::amx::{RetainedGlobalAmx, RetainedNativeAmx},
    };
    use mv::cell::Cell;
    [
        Cell::<RetainedStateParameters, AllocationCharge>::allocation_layouts(),
        Cell::<RetainedGlobalAmx, AllocationCharge>::allocation_layouts(),
        Cell::<RetainedNativeAmx, AllocationCharge>::allocation_layouts(),
        Cell::<u64, AllocationCharge>::allocation_layouts(), // Musubi shortfall releases.
        Cell::<u64, AllocationCharge>::allocation_layouts(), // SCCP current committee.
        Cell::<u64, AllocationCharge>::allocation_layouts(), // SCCP liability clock.
        Cell::<u32, AllocationCharge>::allocation_layouts(), // SCCP degraded run.
        Cell::<RetainedSccpAnchors, AllocationCharge>::allocation_layouts(),
        Cell::<Option<u64>, AllocationCharge>::allocation_layouts(), // SCCP forgery maximum.
    ]
    .into_iter()
    .flatten()
    .map(|layout| layout.size())
    .sum()
}

#[test]
fn native_amx_parent_allocator_refusal_retains_the_live_world_and_original_source() {
    use iroha_allocation::{ChargedBuffer, ChargedBufferError};
    use iroha_crypto::{Algorithm, Hash, HashOf, KeyPair};
    use iroha_data_model::{
        NetworkId,
        block::{
            BlockHeader, PreparedSignatureBlockError, PreparedSignedBlockSignaturesDecode,
            SharedSignedBlock, builder::BlockBuilder,
        },
        prelude::{AccountId, Level, Log, TransactionBuilder},
        transaction::FeePaymentIntent,
    };

    let budget = AllocationBudget::new(64 << 20);
    let world = World::try_with_execution_budget([], [], [], &budget).unwrap();
    let live = world.try_block(&budget).unwrap();
    let baseline = budget.reserved_bytes();
    let key = KeyPair::try_from_seed(vec![0x57; 32], Algorithm::Ed25519).unwrap();
    let network = NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new(
        b"AMX parent test genesis",
    )));
    let mut builder = BlockBuilder::new(BlockHeader::new(
        std::num::NonZeroU64::new(2).unwrap(),
        Some(HashOf::from_untyped_unchecked(Hash::new(
            b"AMX parent test predecessor",
        ))),
        None,
        1_000,
        0,
    ));
    // The odd table length distinguishes the requested backing from controls
    // or temporary vectors that use power-of-two capacities.
    for index in 0..7 {
        let mut tx = TransactionBuilder::new(
            network,
            AccountId::new(key.public_key().clone()),
            FeePaymentIntent::authority(vec![], None),
        );
        tx.set_creation_time(std::time::Duration::from_millis(900));
        builder.push_transaction(
            tx.with_instructions([Log::new(Level::INFO, format!("parent {index}"))])
                .sign(key.private_key()),
        );
    }
    let block = builder.build_with_signature(0, key.private_key());
    let table = Layout::for_value(block.external_entrypoints_slice());
    let wire = block.encode_wire().unwrap();
    drop(block);
    let mut input = ChargedBuffer::new(wire.len(), &budget).unwrap();
    input.append(&wire).unwrap();
    let mut decoder = PreparedSignedBlockSignaturesDecode::new(&budget).unwrap();
    let decode = |decoder: &mut PreparedSignedBlockSignaturesDecode| {
        decoder.decode_shared_wire(&input, SharedSignedBlock::reserve(&budget).unwrap())
    };
    {
        let scope = Scope::with_layout(&budget, true, table);
        assert!(
            matches!(decode(&mut decoder), Err(PreparedSignatureBlockError::Storage(
            ChargedBufferError::Allocator { requested_bytes }
        )) if requested_bytes == table.size())
        );
        assert_eq!(scope.read().allocations, 1);
        assert_eq!(scope.read().frees, 0);
        assert_eq!(input.as_slice(), wire);
    }
    {
        let scope = Scope::with_layout(&budget, false, table);
        let shared = decode(&mut decoder).unwrap();
        let last = shared.clone();
        assert_eq!(
            scope.read().pointer,
            last.external_entrypoints_slice().as_ptr() as usize
        );
        drop(shared);
        drop(decoder);
        drop(input);
        assert_eq!(scope.read().frees, 0);
        drop(last);
        let observed = scope.read();
        assert_eq!((observed.allocations, observed.frees), (1, 1));
        assert!(
            observed.reserved_at_free
                >= baseline + table.size() + SharedSignedBlock::allocation_layout().size()
        );
    }
    assert_eq!(budget.reserved_bytes(), baseline);
    assert!(budget.peak_reserved_bytes() > baseline + table.size() + wire.len());
    drop(live);
}
