//! Bound speculative work to one batch. Only the caller may publish, in prefix order.

use std::thread;

use eyre::{Result, eyre};
use iroha_data_model::account::address::{ChainDiscriminantGuard, chain_discriminant};

// At most four candidate frames and worker stacks per observer, even for a stale cursor.
pub(super) const MAX_READY: u64 = 4;

/// Visit a contiguous ready range. Stop on a gap or refusal, dropping every later candidate.
/// The common single-height case needs no thread, wait for a batch, or extra request.
pub(super) fn visit<T: Send>(
    first: u64,
    known: u64,
    prepare: impl Fn(u64) -> Result<T> + Sync,
    mut publish: impl FnMut(T) -> Result<bool>,
) -> Result<()> {
    if known <= first {
        if known == first {
            publish(prepare(first)?)?;
        }
        return Ok(());
    }
    let last = known.min(first.saturating_add(MAX_READY - 1));
    let discriminant = chain_discriminant();
    thread::scope(|scope| {
        let mut pending = Vec::new();
        let prepare = &prepare;
        for height in first..=last {
            // Match the portable page verifier's stack allowance for nested block decoding.
            pending.push(
                thread::Builder::new()
                    .stack_size(16 * 1024 * 1024)
                    .spawn_scoped(scope, move || {
                        let _chain = ChainDiscriminantGuard::enter(discriminant);
                        prepare(height)
                    })?,
            );
        }
        for worker in pending {
            let candidate = worker
                .join()
                .map_err(|_| eyre!("proof preparation panicked"))??;
            if !publish(candidate)? {
                break;
            }
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Barrier, Mutex};

    #[test]
    fn overlapping_preparation_is_bounded_and_only_publishes_in_order() {
        let barrier = Barrier::new(usize::try_from(MAX_READY).unwrap());
        let seen = Mutex::new(Vec::new());
        let mut published = Vec::new();
        let _chain = ChainDiscriminantGuard::enter(73);
        visit(
            12,
            u64::MAX,
            |height| {
                barrier.wait();
                assert_eq!(chain_discriminant(), 73);
                seen.lock().unwrap().push(height);
                Ok(height)
            },
            |height| {
                published.push(height);
                Ok(height != 13)
            },
        )
        .unwrap();
        let mut seen = seen.into_inner().unwrap();
        seen.sort_unstable();
        assert_eq!(seen, [12, 13, 14, 15]);
        assert_eq!(published, [12, 13]);
    }

    #[test]
    fn first_failure_wins_and_single_height_stays_on_the_caller() {
        let mut published = Vec::new();
        let error = visit(
            4,
            6,
            |height| {
                if height > 4 {
                    return Err(eyre!("bad height {height}"));
                }
                Ok(height)
            },
            |height| {
                published.push(height);
                Ok(true)
            },
        )
        .unwrap_err();
        assert_eq!(error.to_string(), "bad height 5");
        assert_eq!(published, [4]);
        let caller = thread::current().id();
        visit(
            u64::MAX,
            u64::MAX,
            |height| {
                assert_eq!(caller, thread::current().id());
                Ok(height)
            },
            |height| {
                published.push(height);
                Ok(true)
            },
        )
        .unwrap();
        assert_eq!(published, [4, u64::MAX]);
        visit::<()>(2, 1, |_| unreachable!(), |_| unreachable!()).unwrap();
    }
}
