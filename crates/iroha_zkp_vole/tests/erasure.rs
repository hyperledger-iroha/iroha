//! Heap buffers that held the prover's values are zero when they are released.
//!
//! The allocator of this test reads a block of a watched size just before it passes it
//! on to the system, while the block is still live. That says nothing about registers,
//! the stack or buffers of other sizes.

use iroha_zkp_vole::{
    params::{FAEST_128F, FAEST_256F},
    vole::{commit, convert_to_vole},
};
use watch::{Released, released_by};

#[allow(unsafe_code)]
mod watch {
    use std::{
        alloc::{GlobalAlloc, Layout, System},
        cell::Cell,
    };

    /// What became of the blocks of one size.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct Released {
        /// Blocks released.
        pub blocks: usize,
        /// Those of them that held a byte other than zero.
        pub dirty: usize,
    }

    const NONE: Released = Released {
        blocks: 0,
        dirty: 0,
    };

    thread_local! {
        /// The watched sizes of this thread; no block has size zero.
        static SIZES: Cell<[usize; 2]> = const { Cell::new([0; 2]) };
        static RELEASED: Cell<[Released; 2]> = const { Cell::new([NONE; 2]) };
    }

    struct Observer;

    #[global_allocator]
    static ALLOCATOR: Observer = Observer;

    // SAFETY: every call goes to the system allocator with its arguments unchanged. The
    // provided `realloc` is made of these functions.
    unsafe impl GlobalAlloc for Observer {
        unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
            // SAFETY: the caller keeps the contract of `alloc`.
            unsafe { System.alloc(layout) }
        }

        unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
            // SAFETY: the caller keeps the contract of `alloc_zeroed`.
            unsafe { System.alloc_zeroed(layout) }
        }

        unsafe fn dealloc(&self, block: *mut u8, layout: Layout) {
            // SAFETY: the block is live until the call below, which releases it once.
            unsafe {
                observe(block, layout.size());
                System.dealloc(block, layout);
            }
        }
    }

    /// Count the block if its size is watched.
    ///
    /// # Safety
    /// `block` is live and has `size` bytes. If `size` is watched all are initialised.
    unsafe fn observe(block: *const u8, size: usize) {
        // A thread that ends releases blocks after its variables are gone.
        let Ok(sizes) = SIZES.try_with(Cell::get) else {
            return;
        };
        let Some(slot) = sizes.iter().position(|watched| *watched == size) else {
            return;
        };
        let dirty = (0..size).any(|offset| {
            // SAFETY: `offset` is inside the block, which the caller vouches for.
            unsafe { block.add(offset).read_volatile() != 0 }
        });
        let mut released = RELEASED.get();
        released[slot].blocks += 1;
        released[slot].dirty += usize::from(dirty);
        RELEASED.set(released);
    }

    /// What this thread released of the two sizes while `work` ran. Every buffer of a
    /// watched size must have been written in full.
    pub fn released_by(sizes: [usize; 2], work: impl FnOnce()) -> [Released; 2] {
        RELEASED.set([NONE; 2]);
        SIZES.set(sizes);
        work();
        SIZES.set([0; 2]);
        RELEASED.get()
    }
}

/// Bytes without a zero among them.
fn secret(len: usize) -> Vec<u8> {
    (0..len)
        .map(|index| u8::try_from(index * 109 % 255 + 1).expect("at most 255"))
        .collect()
}

#[test]
fn the_observer_tells_a_used_block_from_an_erased_one() {
    let released = released_by([77, 78], || {
        drop(std::hint::black_box(secret(77)));
        drop(std::hint::black_box(vec![0u8; 78]));
        drop(std::hint::black_box(secret(79)));
    });
    let block = |dirty| Released { blocks: 1, dirty };
    assert_eq!(released, [block(1), block(0)]);
}

/// The strings of a group of leaves and the partial sums of the fold.
#[test]
fn the_fold_releases_erased_buffers() {
    let params = FAEST_128F.vole();
    let (bits, width) = (173, 22);
    let depth = params.depth(0).expect("instance");
    let seeds = secret(params.leaves_of(0).expect("instance") * params.lambda().bytes());
    let (mut u, mut v) = (vec![0; width], vec![0; depth * width]);
    let released = released_by([4 * width, (params.d0() - 2) * width], || {
        convert_to_vole(params, 0, &[7; 16], &seeds, bits, &mut u, &mut v).expect("valid call");
    });
    assert!(u.iter().chain(&v).any(|byte| *byte != 0));
    assert_eq!(
        released,
        [Released {
            blocks: 1,
            dirty: 0
        }; 2]
    );
}

/// The subset tables and the row sums of the lift, whose sizes no other buffer of a
/// commitment has.
#[test]
fn the_lift_releases_erased_buffers() {
    const STRIP: usize = 64;
    let params = FAEST_256F.proof();
    let (tables, sums) = (8 * 16 * STRIP, 256 * STRIP);
    let released = released_by([tables, sums], || {
        let commitment = commit(params, &secret(32), &[7; 16]).expect("valid call");
        assert!(commitment.v().iter().any(|byte| *byte != 0));
    });
    for size in released {
        assert!(size.blocks >= 1, "{released:?}");
        assert_eq!(size.dirty, 0, "{released:?}");
    }
}
