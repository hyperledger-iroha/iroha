//! Prepaid execution allocation plans and parent-funded backing owners.
//!
//! A parent admits a checked sum of real allocation layouts once. Child leases
//! partition its original credit without another pool admission or any wait.
//! Each backing allocation keeps its charge until its actual deallocation,
//! including when the allocation is retained by an idle cache.
//!
//! Core reserves every root and nested checkout from its State-owned pool:
//! guest images, runtime templates, Merkle trees, call frames, return stacks,
//! and argument and return records. Only explicit observers record access logs.
//!
//! Consensus results, effects and gas depend only on committed inputs. Check
//! each ABI or committed size limit before reserving backing. A deterministic
//! violation follows its protocol error path. Local reservation or allocator
//! refusal within the bound yields [`crate::error::VmDeferral`] and no result.
//!
//! TODO: Fund remaining Core host TLV, decode, result, ISI and query scratch.
//! Infallible allocations can stop the process on exhaustion. Measure those
//! owners, prepared artifacts and retained outputs separately from this plan.

use std::alloc::Layout;

use iroha_allocation::{
    AllocationBudget, AllocationCharge, AllocationRefusal, AllocationReservation, ChargedBuffer,
    InsufficientReservation, PrepaidBufferError,
};

/// Allocation-free checked demand for explicitly enumerated backing layouts.
/// Referenced payloads and scratch must be enumerated separately by their owner.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ExecutionMemoryPlan {
    bytes: usize,
}

impl ExecutionMemoryPlan {
    /// Include one concrete backing layout; overflow leaves this plan unchanged.
    pub fn include(&mut self, layout: Layout) -> Result<(), AllocationRefusal> {
        self.bytes = self
            .bytes
            .checked_add(layout.size())
            .ok_or(AllocationRefusal::DemandOverflow)?;
        Ok(())
    }

    /// Include a complete child component plan without allocating a layout list.
    pub fn include_child(&mut self, child: Self) -> Result<(), AllocationRefusal> {
        self.bytes = self
            .bytes
            .checked_add(child.bytes)
            .ok_or(AllocationRefusal::DemandOverflow)?;
        Ok(())
    }

    /// Plan one fixed array's exact backing allocation.
    pub fn array<T>(capacity: usize) -> Result<Self, AllocationRefusal> {
        let layout = Layout::array::<T>(capacity).map_err(|_| AllocationRefusal::DemandOverflow)?;
        Ok(Self {
            bytes: layout.size(),
        })
    }

    /// Checked sum of requested backing bytes, not RSS or allocator overhead.
    pub const fn requested_bytes(self) -> usize {
        self.bytes
    }
}

/// Portable allowance for one fixed owner, including its control block and padding.
/// Core checks its runtime row against this value where the private row type lives.
pub const RUNTIME_OWNER_BYTES: usize = 64 * 1024;
/// Portable upper bound on one protected frame slot, checked beside the layout.
pub(crate) const FRAME_SLOT_BYTES: usize = 512;
/// Maximum expansion of a validated interface byte into immutable callable layouts.
pub(crate) const CALL_LAYOUT_BYTES_PER_BYTE: usize = 16;

const fn image_pair_bytes() -> usize {
    use crate::{Memory, memory::MERKLE_CHUNK_BYTES};

    // One image and two dirty bitmaps per VM and per pristine template.
    // The register trees have nodes only. A memory commitment also holds the
    // complete leaf array. Only the running VM builds that tree in Core.
    let stack = Memory::STACK_SIZE as usize;
    let image = (Memory::STACK_START + Memory::STACK_SLOP) as usize + stack;
    let leaves = image.div_ceil(MERKLE_CHUNK_BYTES);
    let bitmap = leaves.div_ceil(64) * size_of::<u64>();
    let node = size_of::<Option<iroha_crypto::HashOf<[u8; 32]>>>();
    let registers = 2 * crate::parallel::REGISTER_COUNT.next_power_of_two() * node;
    let tree = leaves * size_of::<[u8; 32]>() + 2 * leaves.next_power_of_two() * node;

    2 * (image + 2 * bitmap + registers) + tree
}

const fn resident_runtime_bytes() -> usize {
    use crate::{Memory, limits::MAX_CONTRACT_CALL_DEPTH};
    use ivm_abi::{call::MAX_CALL_TABLE_BYTES_V1, metadata::MAX_PROGRAM_IMAGE_BYTES_V1};

    // Last growth holds both the 1024 old slots and the 1025 new ones.
    // Disjoint aligned frames partition the stack. Each child's results
    // borrow its own parent's frame. Only the root has an external table.
    const {
        use ivm_abi::call::{CALL_WORD_BYTES_V1, MAX_CALL_WORDS_V1};
        assert!(MAX_CALL_TABLE_BYTES_V1 == MAX_CALL_WORDS_V1 * CALL_WORD_BYTES_V1);
    }
    let slots = (2 * MAX_CONTRACT_CALL_DEPTH + 1) * FRAME_SLOT_BYTES;
    let bits = (2 * Memory::STACK_SIZE as usize + MAX_CALL_TABLE_BYTES_V1).div_ceil(8);
    let pcs = MAX_CONTRACT_CALL_DEPTH * size_of::<u64>();

    // CNTR is capped before decode. Each CS1 node has at least one tag byte.
    // The two four-byte magic strings per callable cover its layout row.
    let call_layouts = MAX_PROGRAM_IMAGE_BYTES_V1 * CALL_LAYOUT_BYTES_PER_BYTE;
    // Runtime row, paired template allocations, callable index owner and
    // both register-log shells while replacing an invocation's empty log.
    let owners = 5 * RUNTIME_OWNER_BYTES;
    image_pair_bytes() + slots + bits + pcs + call_layouts + owners
}

// Portable allowances for the two variable-sized transfer arrays.
const TRANSFER_ATOM_BYTES: usize = 32;
const TRANSFER_CHARGE_BYTES: usize = 24;

const fn boundary_transfer_bytes() -> usize {
    use iroha_data_model::smart_contract::entrypoint::{
        ENTRYPOINT_ARGUMENT_SCHEMA_HASH_DOMAIN_V1, ENTRYPOINT_RETURN_SCHEMA_HASH_DOMAIN_V1,
        ENTRYPOINT_RETURN_TLV_ENVELOPE_BYTES_V1, EntrypointValueAtomV1,
        MAX_ENTRYPOINT_BOUNDARY_BYTES,
    };

    // A handle can expand to many atoms. The capture quotes bound atoms plus
    // TLV bytes by the record ceiling, even on a later serialization failure.
    // Cover the tape, materializer's u64 per atom, every TLV and length, the
    // charge ledger (including the tape), and a complete embedded schema hash.
    const {
        assert!(size_of::<EntrypointValueAtomV1>() <= TRANSFER_ATOM_BYTES);
        assert!(size_of::<AllocationCharge>() <= TRANSFER_CHARGE_BYTES);
        assert!(size_of::<usize>() <= size_of::<u64>());
    }
    let record = MAX_ENTRYPOINT_BOUNDARY_BYTES;
    let pointers = record / ENTRYPOINT_RETURN_TLV_ENVELOPE_BYTES_V1;
    let schema = ivm_abi::metadata::MAX_PROGRAM_IMAGE_BYTES_V1
        + ENTRYPOINT_ARGUMENT_SCHEMA_HASH_DOMAIN_V1.len()
        + ENTRYPOINT_RETURN_SCHEMA_HASH_DOMAIN_V1.len();
    record * (TRANSFER_ATOM_BYTES + size_of::<u64>())
        + record
        + (pointers + 1) * TRANSFER_CHARGE_BYTES
        + pointers * size_of::<u64>()
        + schema
}

/// Maximum funded public runtime and one nested boundary transfer under ABI V1.
///
/// Covers one maximum-stack VM, its unrooted baseline, the first memory
/// commitment and all 1024 protected guest calls. A public invocation has
/// no private witness ranges, diagnostic access logs or proof trace.
#[must_use]
pub const fn worst_case_invocation_plan() -> ExecutionMemoryPlan {
    ExecutionMemoryPlan {
        bytes: resident_runtime_bytes() + boundary_transfer_bytes(),
    }
}

/// Minimum pool for the root and its deepest live public runtime chain, in bytes.
///
/// Core drops captured arguments before running the child and captures results
/// after it returns. At most one boundary transfer is live across the chain.
/// Round up once to a whole MiB for configuration. Other State pool users
/// (including prepared artifacts, retained effects and snapshots) need
/// additional capacity. This is a provisioning floor, never an admission test.
#[must_use]
pub const fn worst_case_transaction_bytes() -> usize {
    let bytes = worst_case_invocation_plan().requested_bytes()
        + crate::limits::MAX_NESTED_CONTRACT_CALL_DEPTH * resident_runtime_bytes();
    bytes.div_ceil(1 << 20) * (1 << 20)
}

/// Move-only prepaid credit, partitioned before starting a nested component.
#[derive(Debug)]
pub struct ExecutionMemoryLease {
    reservation: AllocationReservation,
}

impl ExecutionMemoryLease {
    /// Admit a complete root demand before constructing any covered allocation.
    pub fn reserve(
        budget: &AllocationBudget,
        plan: ExecutionMemoryPlan,
    ) -> Result<Self, AllocationRefusal> {
        budget
            .try_reserve_bytes(plan.bytes)
            .map(|reservation| Self { reservation })
    }

    /// Fund a child entirely from this parent's original reservation.
    /// Refusal leaves the parent's remaining credit unchanged and never waits.
    pub fn partition(
        &mut self,
        plan: ExecutionMemoryPlan,
    ) -> Result<Self, InsufficientReservation> {
        self.reservation
            .try_partition_bytes(plan.bytes)
            .map(|reservation| Self { reservation })
    }

    /// Attach one exact original layout to a component that owns its backing.
    /// The component must drop the backing before this charge, including on unwind.
    pub(crate) fn split_allocation(
        &mut self,
        layout: Layout,
    ) -> Result<AllocationCharge, InsufficientReservation> {
        self.reservation.try_split(layout)
    }

    /// Unspent original credit; this diagnostic never grants a new allocation.
    pub fn remaining_bytes(&self) -> usize {
        self.reservation.remaining_bytes()
    }

    /// Check original pool identity before an internal owner accepts parent credit.
    pub(crate) fn belongs_to(&self, budget: &AllocationBudget) -> bool {
        self.reservation.belongs_to(budget)
    }
}

/// Fixed backing storage holding execution and retention charges together.
///
/// Referenced allocations inside elements need their own funding. This owner
/// cannot be cloned or separated from its backing allocation. Borrowers may
/// share an outer owner;
/// cache eviction then leaves both charges live until the final owner drops.
pub struct ExecutionBuffer<T> {
    storage: ChargedBuffer<T>,
    retention: crate::cache_memory::MemoryReservation,
}

impl<T> ExecutionBuffer<T> {
    /// Allocate an exact fixed backing from original parent credit.
    pub fn new(
        capacity: usize,
        lease: &mut ExecutionMemoryLease,
    ) -> Result<Self, PrepaidBufferError> {
        Self::new_with(capacity, lease, ChargedBuffer::from_reservation)
    }

    fn new_with(
        capacity: usize,
        lease: &mut ExecutionMemoryLease,
        allocate: impl FnOnce(
            usize,
            &mut AllocationReservation,
        ) -> Result<ChargedBuffer<T>, PrepaidBufferError>,
    ) -> Result<Self, PrepaidBufferError> {
        let layout = Layout::array::<T>(capacity).map_err(|_| {
            PrepaidBufferError::Allocation(iroha_allocation::ChargedBufferError::Admission(
                AllocationRefusal::DemandOverflow,
            ))
        })?;
        // Claim both owners before the physical allocation. On refusal, the
        // active accounting owner drops without retaining or publishing bytes.
        let retention = crate::cache_memory::MemoryReservation::active(layout.size());
        let storage = allocate(capacity, &mut lease.reservation)?;
        Ok(Self { storage, retention })
    }

    /// Append within prepaid capacity; growing the backing is not supported.
    pub fn append(&mut self, values: &[T]) -> std::io::Result<()>
    where
        T: Copy,
    {
        self.storage.append(values)
    }

    /// Move one element into previously prepaid capacity without allocating.
    pub fn push_reserved(&mut self, value: T) {
        self.storage.push_reserved(value);
    }

    /// Remove the last initialized element while keeping the backing charge.
    pub fn pop(&mut self) -> Option<T> {
        self.storage.pop()
    }

    /// Move all initialized elements without releasing the backing charge.
    pub fn drain_all(&mut self) -> std::vec::Drain<'_, T> {
        self.storage.drain_all()
    }

    /// Shorten the initialized prefix while retaining the prepaid backing charge.
    pub fn truncate(&mut self, len: usize) {
        self.storage.truncate(len);
    }

    /// Borrow the initialized prefix while retaining both allocation charges.
    pub fn as_slice(&self) -> &[T] {
        self.storage.as_slice()
    }

    /// Mutate initialized elements without replacing the backing allocation.
    pub fn as_mut_slice(&mut self) -> &mut [T] {
        self.storage.as_mut_slice()
    }

    /// Number of elements admitted in this fixed backing.
    pub fn capacity(&self) -> usize {
        self.storage.capacity()
    }

    /// Admit this same backing allocation to cache retention without refunding
    /// its original execution credit. Refusal requires cold destruction.
    pub fn try_retain(&self) -> bool {
        self.retention.try_retain()
    }

    /// Return to active accounting while preserving the original execution charge.
    pub fn activate(&self) {
        self.retention.make_active();
    }

    pub(crate) fn mark_unmeasured(&mut self) {
        self.retention.mark_unmeasured();
    }

    /// Restore the exact measure of this fixed backing after active work.
    pub(crate) fn remeasure_fixed(&mut self) {
        self.retention.remeasure_fixed();
    }
}

impl ExecutionBuffer<u8> {
    /// Fixed, prepaid zero bytes. A guest image is megabytes of which a run touches
    /// a few pages, so the allocator supplies the zeroes instead of a write here.
    pub(crate) fn zeroed(
        capacity: usize,
        lease: &mut ExecutionMemoryLease,
    ) -> Result<Self, PrepaidBufferError> {
        Self::new_with(capacity, lease, ChargedBuffer::zeroed_from_reservation)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn compiled_plan_covers_maximum_stack_commitment_and_every_active_frame() {
        use crate::{
            IVM, Memory,
            byte_merkle_tree::ByteMerkleTree,
            call_frame::{CallFrameShape, CallTables},
            contract_return_stack::ContractReturnStack,
            limits::MAX_CONTRACT_CALL_DEPTH,
            memory::MERKLE_CHUNK_BYTES,
        };
        use ivm_abi::call::MAX_CALL_WORDS_V1;

        let budget = AllocationBudget::new(resident_runtime_bytes());
        let mut vm = IVM::try_new_with_memory_budget(u64::MAX, &budget).unwrap();
        vm.set_zk_trace_enabled(false);
        assert_eq!(vm.memory.stack_limit(), Memory::STACK_SIZE);
        let image = Memory::image_bytes_for_stack_limit(Memory::STACK_SIZE).unwrap();
        let leaves = image.div_ceil(MERKLE_CHUNK_BYTES);
        let unrooted = vm
            .memory
            .runtime_template_memory_plan()
            .unwrap()
            .requested_bytes();
        assert_eq!(unrooted, image + 2 * leaves.div_ceil(64) * size_of::<u64>());
        let registers = crate::registers::Registers::initial_tree_allocation_bytes().unwrap();
        let shell = crate::zk::SharedRegLog::allocation_layout().size();
        assert!(shell <= RUNTIME_OWNER_BYTES);
        let original = budget.reserved_bytes();
        assert_eq!(original, unrooted + registers + shell);
        let template = vm.try_runtime_template().unwrap();
        let owner = budget.reserved_bytes() - original - unrooted - registers;
        assert!((1..=RUNTIME_OWNER_BYTES).contains(&owner));
        let before_tree = budget.reserved_bytes();
        let tree = ByteMerkleTree::memory_plan(leaves)
            .unwrap()
            .requested_bytes();
        assert_eq!(image_pair_bytes(), 2 * (unrooted + registers) + tree);
        budget.set_limit_bytes(before_tree + tree - 1);
        assert!(matches!(
            vm.memory.root(),
            Err(crate::VMError::Deferred(
                crate::error::VmDeferral::AllocationDeferred(AllocationRefusal::Capacity { .. })
            ))
        ));
        assert_eq!(budget.reserved_bytes(), before_tree);
        assert!(!vm.memory.merkle_storage_allocated());
        budget.set_limit_bytes(resident_runtime_bytes());
        vm.memory.root().unwrap();
        let before_frames = before_tree + tree;
        assert_eq!(budget.reserved_bytes(), before_frames);
        assert_eq!(
            vm.memory
                .runtime_template_memory_plan()
                .unwrap()
                .requested_bytes(),
            unrooted + tree
        );

        // Use the whole stack. Every child borrows all of its caller's
        // frame for results, and the last child needs no stack of its own.
        let top = Memory::STACK_START + Memory::STACK_SIZE;
        let stride = Memory::STACK_SIZE / MAX_CONTRACT_CALL_DEPTH as u64;
        let frame = CallFrameShape {
            entry_pc: 0,
            frame_bytes: u32::try_from(stride).unwrap(),
            argument_words: 0,
            result_words: MAX_CALL_WORDS_V1,
        };
        let tables = CallTables {
            argument_base: 0,
            argument_words: 0,
            result_base: Memory::HEAP_START,
            result_words: MAX_CALL_WORDS_V1 as u64,
        };
        let mut returns = ContractReturnStack::with_memory_budget(&budget);
        vm.memory
            .call_frames
            .enter_root(top, &frame, tables, top)
            .unwrap();
        for depth in 1..=MAX_CONTRACT_CALL_DEPTH {
            let base = top - stride * depth as u64;
            let child = CallFrameShape {
                result_words: (stride / 8) as usize,
                frame_bytes: if depth == MAX_CONTRACT_CALL_DEPTH {
                    0
                } else {
                    frame.frame_bytes
                },
                ..frame
            };
            returns.preflight_one().unwrap();
            vm.memory
                .call_frames
                .enter_child(
                    base,
                    &child,
                    CallTables {
                        result_base: base,
                        result_words: child.result_words as u64,
                        ..tables
                    },
                    top,
                )
                .unwrap();
            returns.push_reserved(4);
        }
        assert_eq!(returns.len(), MAX_CONTRACT_CALL_DEPTH);
        assert!(matches!(
            returns.preflight_one(),
            Err(crate::VMError::Trap(
                crate::error::VmTrap::CallDepthExceeded
            ))
        ));
        let frame_bytes =
            (2 * MAX_CONTRACT_CALL_DEPTH + 1) * crate::call_frame::frame_backing_bytes_for_test();
        let bitmap_bytes = 2 * Memory::STACK_SIZE as usize / 8 + MAX_CALL_WORDS_V1;
        let pcs = MAX_CONTRACT_CALL_DEPTH * size_of::<u64>();
        assert_eq!(
            budget.peak_reserved_bytes(),
            before_frames + frame_bytes + bitmap_bytes + pcs
        );
        assert!(budget.peak_reserved_bytes() <= resident_runtime_bytes());
        drop((returns, vm, template));
        assert_eq!(budget.reserved_bytes(), 0);
    }

    #[test]
    fn compiled_plan_includes_one_live_boundary_transfer_for_the_chain() {
        use crate::limits::MAX_NESTED_CONTRACT_CALL_DEPTH;
        use iroha_data_model::smart_contract::entrypoint::{
            ENTRYPOINT_RETURN_TLV_ENVELOPE_BYTES_V1, EntrypointValueAtomV1,
            MAX_ENTRYPOINT_BOUNDARY_BYTES,
        };
        let atoms = MAX_ENTRYPOINT_BOUNDARY_BYTES;
        let pointers = atoms / ENTRYPOINT_RETURN_TLV_ENVELOPE_BYTES_V1;
        let mut demand = ExecutionMemoryPlan::array::<EntrypointValueAtomV1>(atoms).unwrap();
        for layout in [
            Layout::array::<u8>(MAX_ENTRYPOINT_BOUNDARY_BYTES).unwrap(),
            Layout::array::<AllocationCharge>(pointers + 1).unwrap(),
            Layout::array::<usize>(pointers).unwrap(),
            Layout::array::<u64>(atoms).unwrap(),
        ] {
            demand.include(layout).unwrap();
        }
        assert!(demand.requested_bytes() <= boundary_transfer_bytes());
        let one = worst_case_invocation_plan().requested_bytes();
        assert_eq!(one, resident_runtime_bytes() + boundary_transfer_bytes());
        let chain = (MAX_NESTED_CONTRACT_CALL_DEPTH + 1) * resident_runtime_bytes()
            + boundary_transfer_bytes();
        assert!((chain..chain + (1 << 20)).contains(&worst_case_transaction_bytes()));
    }

    struct MoveOnly(u64);

    #[test]
    fn move_only_backing_uses_original_credit_until_final_borrower_drops() {
        let bytes = 2 * std::mem::size_of::<MoveOnly>();
        let budget = AllocationBudget::new(bytes);
        let mut lease = ExecutionMemoryLease::reserve(
            &budget,
            ExecutionMemoryPlan::array::<MoveOnly>(2).unwrap(),
        )
        .unwrap();
        let mut buffer = ExecutionBuffer::<MoveOnly>::new(2, &mut lease).unwrap();
        buffer.push_reserved(MoveOnly(7));
        buffer.push_reserved(MoveOnly(9));
        assert_eq!(buffer.capacity(), 2);
        assert_eq!(buffer.pop().unwrap().0, 9);
        assert_eq!(buffer.drain_all().next().unwrap().0, 7);
        assert!(buffer.as_slice().is_empty());
        let owner = Arc::new(buffer);
        let borrower = Arc::clone(&owner);
        drop(lease);
        drop(owner);
        assert_eq!(budget.reserved_bytes(), bytes);
        drop(borrower);
        assert_eq!(budget.reserved_bytes(), 0);
    }

    #[test]
    fn plans_check_layout_overflow_without_losing_existing_demand() {
        let mut plan = ExecutionMemoryPlan::array::<u64>(4).unwrap();
        assert_eq!(plan.requested_bytes(), 32);
        let previous = plan;
        assert!(ExecutionMemoryPlan::array::<u64>(usize::MAX).is_err());
        plan.bytes = usize::MAX;
        assert_eq!(
            plan.include_child(previous),
            Err(AllocationRefusal::DemandOverflow)
        );
        assert_eq!(plan.requested_bytes(), usize::MAX);
    }

    #[test]
    fn nested_allocations_use_prepaid_parent_credit_without_reacquisition() {
        let budget = AllocationBudget::new(32);
        let plan = ExecutionMemoryPlan::array::<u64>(4).unwrap();
        let mut parent = ExecutionMemoryLease::reserve(&budget, plan).unwrap();
        assert!(matches!(
            budget.try_reserve_bytes(1),
            Err(AllocationRefusal::Capacity { .. })
        ));
        let mut child = parent
            .partition(ExecutionMemoryPlan::array::<u64>(3).unwrap())
            .unwrap();
        let mut buffer = ExecutionBuffer::new(3, &mut child).unwrap();
        buffer.append(&[3_u64, 5, 8]).unwrap();
        buffer.as_mut_slice()[1] = 13;
        assert_eq!(buffer.as_slice(), &[3, 13, 8]);
        assert!(buffer.append(&[21]).is_err());
        assert_eq!(parent.remaining_bytes(), 8);
        assert_eq!(child.remaining_bytes(), 0);
        assert_eq!(budget.reserved_bytes(), 32);
        drop(parent);
        drop(child);
        assert_eq!(budget.reserved_bytes(), 24);
        drop(buffer);
        assert_eq!(budget.reserved_bytes(), 0);
    }

    #[test]
    fn truncating_a_buffer_keeps_its_prepaid_charge_until_drop() {
        let budget = AllocationBudget::new(16);
        let mut lease =
            ExecutionMemoryLease::reserve(&budget, ExecutionMemoryPlan::array::<u64>(2).unwrap())
                .unwrap();
        let mut buffer = ExecutionBuffer::<u64>::new(2, &mut lease).unwrap();
        buffer.append(&[3, 5]).unwrap();
        buffer.truncate(1);
        assert_eq!(buffer.as_slice(), &[3]);
        assert_eq!(budget.reserved_bytes(), 16);
        drop(lease);
        drop(buffer);
        assert_eq!(budget.reserved_bytes(), 0);
    }

    #[test]
    fn eviction_and_unwind_leave_the_original_charge_with_shared_backing() {
        let budget = AllocationBudget::new(16);
        let mut lease =
            ExecutionMemoryLease::reserve(&budget, ExecutionMemoryPlan::array::<u64>(2).unwrap())
                .unwrap();
        let retained = Arc::new(ExecutionBuffer::<u64>::new(2, &mut lease).unwrap());
        drop(lease);
        let borrower = Arc::clone(&retained);
        drop(retained);
        assert_eq!(budget.reserved_bytes(), 16);
        let unwind = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _borrower = borrower;
            panic!("abandon active execution");
        }));
        assert!(unwind.is_err());
        assert_eq!(budget.reserved_bytes(), 0);
    }

    #[test]
    fn child_refusal_preserves_parent_and_zero_never_means_unlimited() {
        let budget = AllocationBudget::new(8);
        let mut parent =
            ExecutionMemoryLease::reserve(&budget, ExecutionMemoryPlan::array::<u64>(1).unwrap())
                .unwrap();
        assert!(
            parent
                .partition(ExecutionMemoryPlan::array::<u64>(2).unwrap())
                .is_err()
        );
        assert!(ExecutionBuffer::<u64>::new(2, &mut parent).is_err());
        assert!(ExecutionBuffer::<u64>::new(usize::MAX, &mut parent).is_err());
        assert_eq!(parent.remaining_bytes(), 8);
        assert_eq!(budget.reserved_bytes(), 8);
        let zero = AllocationBudget::new(0);
        assert!(
            ExecutionMemoryLease::reserve(&zero, ExecutionMemoryPlan::array::<u8>(1).unwrap())
                .is_err()
        );
        let mut empty =
            ExecutionMemoryLease::reserve(&zero, ExecutionMemoryPlan::default()).unwrap();
        let buffer = ExecutionBuffer::<u8>::new(0, &mut empty).unwrap();
        assert!(buffer.as_slice().is_empty());
        assert_eq!(zero.reserved_bytes(), 0);
    }

    #[test]
    fn zeroed_fixed_backing_keeps_original_charge_until_owner_drop() {
        let budget = AllocationBudget::new(8193);
        let mut lease =
            ExecutionMemoryLease::reserve(&budget, ExecutionMemoryPlan::array::<u8>(8193).unwrap())
                .unwrap();
        let mut image = ExecutionBuffer::<u8>::zeroed(8193, &mut lease).unwrap();
        assert_eq!(image.as_slice(), &[0; 8193]);
        image.as_mut_slice()[8192] = 7;
        drop(lease);
        assert_eq!(budget.reserved_bytes(), 8193);
        assert_eq!(image.as_slice()[8192], 7);
        drop(image);
        assert_eq!(budget.reserved_bytes(), 0);
    }
}
