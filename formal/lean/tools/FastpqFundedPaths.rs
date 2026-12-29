//! Replay one ordered set of balance keys per input line, with a fresh prepaid arena.
//! The Python runner inserts the production module, its limit helpers and the Rust
//! arena audit. The archive build also inlines the std-only allocation crate.
//! Long refusals emit `stop <before> <after> <paths...>`. The two counters bracket
//! the refused allocation. The paths are those of the successful prefix.
//! With `--tree`, emit the row, attempted key, cumulative steps, assigned path
//! and preorder tree after each call. A dash marks a refusal or a nil edge.
//! With `--slots`, run eight detached-slot operations for each eight-bit seed.
//! Emit seed, step, free head, each slot's five fields and their 25 initialized
//! bytes in address order, followed by the live count. Never inspect padding.

// @extract allocation

use std::io::{self, BufRead};

/// The probe preserves all allocator failures and checks the exact budget error.
#[derive(Debug)]
pub enum Error {
    /// Failed to pay for the arena.
    AllocationAdmission(iroha_allocation::AllocationRefusal),
    /// Failed to materialize the arena.
    AllocationBacking(iroha_allocation::PrepaidBufferError),
    /// Reservation belongs to another pool.
    AllocationForeignPool,
    /// Failed an internal path or counter check.
    TransferInvariant { details: String },
    /// Failed a work or space check.
    VerifierLimitExceeded {
        limit: &'static str,
        actual: usize,
        max: usize,
    },
}

impl From<iroha_allocation::AllocationRefusal> for Error {
    fn from(error: iroha_allocation::AllocationRefusal) -> Self {
        Self::AllocationAdmission(error)
    }
}
impl From<iroha_allocation::PrepaidBufferError> for Error {
    fn from(error: iroha_allocation::PrepaidBufferError) -> Self {
        Self::AllocationBacking(error)
    }
}

type Result<T, E = Error> = std::result::Result<T, E>;

// @extract invariant
// @extract checked_add
// @extract check_limit

mod execution_effect {
    use iroha_allocation::AllocationBudget;

    use super::Error;

    pub(super) mod funded_paths {
        // @extract funded_paths

        use std::collections::BTreeSet;

        // @extract audit

        pub(super) fn intervals(paths: &FundedPaths) -> Vec<(u32, u32)> {
            assert_eq!(paths.nodes.capacity(), paths.key_count);
            // FundedArena models the observed 64-bit prepaid slot layout.
            #[cfg(target_pointer_width = "64")]
            {
                assert_eq!(NONE, 18_446_744_073_709_551_615_usize);
                assert_eq!(std::mem::size_of::<Interval>(), 32);
                assert_eq!(std::mem::align_of::<Interval>(), 8);
                assert_eq!(std::mem::offset_of!(Interval, left), 0);
                assert_eq!(std::mem::offset_of!(Interval, right), 8);
                assert_eq!(std::mem::offset_of!(Interval, start), 16);
                assert_eq!(std::mem::offset_of!(Interval, end), 20);
                assert_eq!(std::mem::offset_of!(Interval, height), 24);
                let base = paths.nodes.as_slice().as_ptr().addr();
                assert_eq!(base % 8, 0);
                assert_ne!(base, 0);
                assert!(base.checked_add(32 * paths.key_count).is_some());
                assert_eq!(
                    FundedPaths::allocation_bytes(paths.key_count).unwrap(),
                    paths.key_count * 32
                );
            }
            audit(paths)
        }

        /// Exercise acquire and release directly, with no attached tree.
        /// A set bit releases the most recently acquired live slot if available.
        pub(crate) fn slots() {
            for seed in 0..256_usize {
                let bytes = FundedPaths::allocation_bytes(8).unwrap();
                let budget = AllocationBudget::new(bytes);
                let mut reservation = budget.try_reserve_bytes(bytes).unwrap();
                let mut paths =
                    FundedPaths::from_reservation(8, &budget, &mut reservation).unwrap();
                assert_eq!(reservation.remaining_bytes(), 0);
                let mut live = Vec::new();
                for step in 0..8 {
                    if live.is_empty() || (seed >> step) & 1 == 0 {
                        live.push(paths.acquire(step, step + 11));
                    } else {
                        paths.release(live.pop().unwrap());
                    }
                    assert_eq!(paths.live, live.len());
                    assert_eq!(paths.nodes.capacity(), 8);
                    assert_eq!(budget.reserved_bytes(), bytes);
                    print!("{seed} {step} {}", paths.free);
                    for n in paths.nodes.as_slice() {
                        print!(" {} {} {} {} {}", n.start, n.end, n.left, n.right, n.height);
                        for byte in n
                            .left
                            .to_ne_bytes()
                            .into_iter()
                            .chain(n.right.to_ne_bytes())
                            .chain(n.start.to_ne_bytes())
                            .chain(n.end.to_ne_bytes())
                            .chain([n.height])
                        {
                            print!(" {byte}");
                        }
                    }
                    println!(" {}", paths.live);
                }
                drop(paths);
                assert_eq!(budget.reserved_bytes(), 0);
            }
        }

        /// Include both child edges and the physical cached height of each node.
        pub(super) fn tree(paths: &FundedPaths) -> String {
            fn walk(paths: &FundedPaths, index: usize, output: &mut Vec<String>) {
                if index == NONE {
                    output.push("-".into());
                    return;
                }
                let node = paths.nodes.as_slice()[index];
                output.push(format!("{}:{}:{}", node.start, node.end, node.height));
                walk(paths, node.left, output);
                walk(paths, node.right, output);
            }
            let mut output = Vec::new();
            walk(paths, paths.root, &mut output);
            output.join(",")
        }
    }

    /// Exercise the final representable write and checked addition at each
    /// of the four lookup sites without constructing a huge input batch.
    pub(super) fn check_counter() {
        use funded_paths::{FundedPaths, intervals};

        let bytes = FundedPaths::allocation_bytes(2).unwrap();
        let budget = AllocationBudget::new(bytes);
        let mut reservation = budget.try_reserve_bytes(bytes).unwrap();
        let mut paths = FundedPaths::from_reservation(2, &budget, &mut reservation).unwrap();
        let mut steps = usize::MAX - 3;
        assert_eq!(
            paths.allocate(u32::MAX, &mut steps, usize::MAX).unwrap(),
            u32::MAX
        );
        assert_eq!(steps, usize::MAX);
        let prior = intervals(&paths);
        for remaining in 0..4 {
            steps = usize::MAX - remaining;
            assert!(matches!(
                paths.allocate(u32::MAX, &mut steps, usize::MAX),
                Err(Error::TransferInvariant { details })
                    if details == "public transfer resource count overflows"
            ));
            assert_eq!(steps, usize::MAX);
            assert_eq!(intervals(&paths), prior);
        }
        steps = usize::MAX - 3;
        assert!(matches!(
            paths.allocate(u32::MAX, &mut steps, usize::MAX - 1),
            Err(Error::VerifierLimitExceeded {
                limit: "max_public_transfer_allocation_steps",
                actual: usize::MAX,
                max
            }) if max == usize::MAX - 1
        ));
        assert_eq!(steps, usize::MAX);
        assert_eq!(intervals(&paths), prior);
        steps = usize::MAX - 4;
        assert_eq!(paths.allocate(u32::MAX, &mut steps, usize::MAX).unwrap(), 0);
        assert_eq!(steps, usize::MAX);
        assert_eq!(intervals(&paths), [(0, 0), (u32::MAX, u32::MAX)]);
        drop(paths);
        assert_eq!(budget.reserved_bytes(), 0);
    }

    pub(super) fn run(
        limit: usize,
        bases: &[u32],
        tree_row: Option<usize>,
    ) -> (Vec<u32>, usize, usize) {
        use funded_paths::{FundedPaths, intervals, tree};

        let bytes = FundedPaths::allocation_bytes(bases.len()).unwrap();
        let budget = AllocationBudget::new(bytes);
        let mut reservation = budget.try_reserve_bytes(bytes).unwrap();
        let mut paths =
            FundedPaths::from_reservation(bases.len(), &budget, &mut reservation).unwrap();
        assert_eq!(reservation.remaining_bytes(), 0);
        let mut steps = 0;
        let mut committed = 0;
        let mut allocated = Vec::new();
        for (ordinal, &base) in bases.iter().enumerate() {
            let prior = intervals(&paths);
            match paths.allocate(base, &mut steps, limit) {
                Ok(path) => {
                    committed = steps;
                    allocated.push(path);
                    let mut sorted = allocated.clone();
                    sorted.sort_unstable();
                    let occupied: Vec<_> = intervals(&paths)
                        .into_iter()
                        .flat_map(|(low, high)| {
                            assert!(((high - low) as usize) < bases.len());
                            low..=high
                        })
                        .collect();
                    assert_eq!(occupied, sorted);
                    if let Some(row) = tree_row {
                        println!("{row} {ordinal} {steps} {path} {}", tree(&paths));
                    }
                }
                Err(Error::VerifierLimitExceeded {
                    limit: "max_public_transfer_allocation_steps",
                    actual,
                    max,
                }) => {
                    assert_eq!((actual, max), (steps, limit));
                    assert_eq!(steps, limit + 1);
                    assert_eq!(intervals(&paths), prior);
                    if let Some(row) = tree_row {
                        println!("{row} {ordinal} {steps} - {}", tree(&paths));
                    }
                    break;
                }
                Err(error) => panic!("unexpected allocation error {error:?}"),
            }
        }
        assert_eq!(budget.reserved_bytes(), bytes);
        drop(paths);
        assert_eq!(budget.reserved_bytes(), 0);
        (allocated, committed, steps)
    }
}

fn main() {
    let mut args = std::env::args().skip(1);
    let trace = match args.next().as_deref() {
        None => false,
        Some("--tree") => true,
        Some("--slots") => {
            assert!(args.next().is_none());
            return execution_effect::funded_paths::slots();
        }
        Some(other) => panic!("unknown argument {other}"),
    };
    assert!(args.next().is_none());
    execution_effect::check_counter();
    for (row, line) in io::stdin().lock().lines().enumerate() {
        let line = line.unwrap();
        let mut fields = line.split_ascii_whitespace();
        let limit = fields.next().unwrap().parse().unwrap();
        let mut bases = vec![fields.next().unwrap().parse().unwrap()];
        let second = fields.next().unwrap();
        if second != "-" {
            bases.push(second.parse().unwrap());
        }
        if second == "-" {
            assert!(fields.next().is_none());
        } else {
            bases.extend(fields.map(|word| word.parse::<u32>().unwrap()));
        }
        let (paths, committed, steps) = execution_effect::run(limit, &bases, trace.then_some(row));
        if trace {
            continue;
        }
        let done = paths.len() == bases.len();
        if bases.len() > 2 {
            if done {
                print!("ok {steps}");
            } else {
                print!("stop {committed} {steps}");
            }
        } else if done {
            print!("some");
        } else {
            println!("none");
            continue;
        }
        for path in paths {
            print!(" {path}");
        }
        println!();
    }
}
