//! Move-only initialized values retain their original fixed backing charge.

use super::*;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

struct DropValue(Arc<AtomicUsize>);

impl Drop for DropValue {
    fn drop(&mut self) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }
}

#[test]
fn insertion_moves_the_suffix_inside_its_original_charge() {
    let bytes = 3 * std::mem::size_of::<(u8, DropValue)>();
    let budget = AllocationBudget::new(bytes);
    let mut rows = ChargedBuffer::new(3, &budget).unwrap();
    let original = rows.as_slice().as_ptr();
    let drops = Arc::new(AtomicUsize::new(0));
    let row = |key| (key, DropValue(drops.clone()));
    rows.insert_reserved(0, row(3));
    rows.insert_reserved(0, row(1));
    let past_end = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        rows.insert_reserved(3, row(4));
    }));
    assert!(past_end.is_err());
    rows.insert_reserved(1, row(2));
    let full = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        rows.insert_reserved(0, row(5));
    }));
    assert!(full.is_err());
    assert!(rows.as_slice().iter().map(|row| row.0).eq([1u8, 2, 3]));
    assert_eq!(rows.as_slice().as_ptr(), original);
    assert_eq!(budget.peak_reserved_bytes(), bytes);
    assert_eq!(drops.load(Ordering::Relaxed), 2);
    drop(rows);
    assert_eq!(budget.reserved_bytes(), 0);
    assert_eq!(drops.load(Ordering::Relaxed), 5);

    let mut zst = ChargedBuffer::new(1, &budget).unwrap();
    zst.insert_reserved(0, ());
    assert!(
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            zst.insert_reserved(0, ());
        }))
        .is_err()
    );
    assert_eq!(zst.as_slice(), &[()]);
}

#[test]
fn move_only_elements_keep_exact_backing_charge_through_drain_and_unwind() {
    let bytes = 2 * std::mem::size_of::<DropValue>();
    let budget = AllocationBudget::new(bytes);
    let dropped = Arc::new(AtomicUsize::new(0));
    let empty = ChargedBuffer::<DropValue>::new(0, &budget).unwrap();
    assert_eq!(empty.capacity(), 0);
    assert_eq!(budget.reserved_bytes(), 0);
    drop(empty);

    let mut buffer = ChargedBuffer::new(2, &budget).unwrap();
    buffer.push_reserved(DropValue(Arc::clone(&dropped)));
    buffer.push_reserved(DropValue(Arc::clone(&dropped)));
    assert_eq!(budget.reserved_bytes(), bytes);
    drop(buffer.pop().unwrap());
    assert_eq!(dropped.load(Ordering::Relaxed), 1);
    buffer.push_reserved(DropValue(Arc::clone(&dropped)));
    let moved = buffer.drain_all().next().unwrap();
    assert_eq!(dropped.load(Ordering::Relaxed), 2);
    assert!(buffer.as_slice().is_empty());
    assert_eq!(budget.reserved_bytes(), bytes);
    let unwind = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        let _buffer = buffer;
        panic!("drop charged backing during unwind");
    }));
    assert!(unwind.is_err());
    assert_eq!(budget.reserved_bytes(), 0);
    drop(moved);
    assert_eq!(dropped.load(Ordering::Relaxed), 3);
}
