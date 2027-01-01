//! Exact admitted backing can initialize in place without a whole-value move.

use super::*;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering::SeqCst},
};

struct Part {
    dropped: Arc<AtomicUsize>,
    budget: AllocationBudget,
    expected: usize,
}
impl Drop for Part {
    fn drop(&mut self) {
        assert_eq!(
            self.budget.reserved_bytes(),
            self.expected,
            "real backing remains charged during payload destruction"
        );
        self.dropped.fetch_add(1, SeqCst);
    }
}
struct Pair {
    first: Part,
    second: Part,
}

#[test]
fn exact_placement_retains_allocation_identity_and_charge_through_initialized_drop() {
    let bytes = Layout::new::<Pair>().size();
    let budget = AllocationBudget::new(bytes);
    let foreign = AllocationBudget::new(bytes);
    let mut original = ChargedBuffer::<Pair>::new(1, &budget).unwrap();
    let dropped = Arc::new(AtomicUsize::new(0));
    let pointer = original.spare_capacity_mut()[0].as_mut_ptr();
    // SAFETY: two distinct aligned field projections initialize the complete
    // sole Pair in this original backing. No incomplete Pair reference is made.
    #[allow(unsafe_code)]
    unsafe {
        std::ptr::addr_of_mut!((*pointer).first).write(Part {
            dropped: dropped.clone(),
            budget: budget.clone(),
            expected: bytes,
        });
        std::ptr::addr_of_mut!((*pointer).second).write(Part {
            dropped: dropped.clone(),
            budget: budget.clone(),
            expected: bytes,
        });
        original.set_initialized_len(1);
    }
    assert_eq!(std::ptr::from_ref(&original.as_slice()[0]), pointer);
    assert!(original.spare_capacity_mut().is_empty());
    assert!(original.belongs_to(&budget));
    assert!(!original.belongs_to(&foreign));
    assert_eq!(foreign.reserved_bytes(), 0);
    budget.set_limit_bytes(0);
    drop(original);
    assert_eq!(dropped.load(SeqCst), 2);
    assert_eq!(budget.reserved_bytes(), 0);
}

#[test]
fn partial_placement_never_exposes_or_drops_an_uninitialized_element() {
    let bytes = Layout::new::<Pair>().size();
    let budget = AllocationBudget::new(bytes);
    let mut original = ChargedBuffer::<Pair>::new(1, &budget).unwrap();
    let dropped = Arc::new(AtomicUsize::new(0));
    let pointer = original.spare_capacity_mut()[0].as_mut_ptr();
    // SAFETY: only first is initialized and then destroyed in place. Length
    // stays zero throughout, so no Pair or uninitialized second is ever dropped.
    #[allow(unsafe_code)]
    unsafe {
        std::ptr::addr_of_mut!((*pointer).first).write(Part {
            dropped: dropped.clone(),
            budget: budget.clone(),
            expected: bytes,
        });
        assert!(original.as_slice().is_empty());
        std::ptr::drop_in_place(std::ptr::addr_of_mut!((*pointer).first));
    }
    assert_eq!(dropped.load(SeqCst), 1);
    drop(original);
    assert_eq!(dropped.load(SeqCst), 1);
    assert_eq!(budget.reserved_bytes(), 0);
}

#[test]
fn zeroed_backing_is_initialized_and_keeps_its_original_charge() {
    let budget = AllocationBudget::new(4099);
    let mut reservation = budget.try_reserve_bytes(4099).unwrap();
    let mut zeroed = ChargedBuffer::zeroed_from_reservation(4097, &mut reservation).unwrap();
    assert_eq!(zeroed.as_slice(), &[0; 4097]);
    assert_eq!(zeroed.capacity(), 4097);
    assert_eq!(reservation.remaining_bytes(), 2);
    zeroed.as_mut_slice()[4096] = 9;
    // An unaffordable request spends nothing; an empty one exposes nothing.
    assert!(ChargedBuffer::<u8>::zeroed_from_reservation(3, &mut reservation).is_err());
    assert_eq!(reservation.remaining_bytes(), 2);
    let empty = ChargedBuffer::zeroed_from_reservation(0, &mut reservation).unwrap();
    assert!(empty.as_slice().is_empty());
    drop(reservation);
    assert_eq!(budget.reserved_bytes(), 4097);
    assert_eq!(zeroed.as_slice()[4096], 9);
    drop(zeroed);
    assert_eq!(budget.reserved_bytes(), 0);
}
