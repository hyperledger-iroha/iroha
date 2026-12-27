//! Exact ML-DSA verification after suite and envelope admission.

use std::ops::Range;

use super::{Error, MlDsaPreparedVerifyingKey, MlDsaSuite};

#[cfg(all(feature = "mldsa-metal", target_os = "macos", target_arch = "aarch64"))]
mod metal;
#[cfg(feature = "rayon")]
mod workers;

#[derive(Clone, Copy, Debug)]
enum Keys {
    Encoded(MlDsaSuite),
    Prepared,
}

const WINDOW: usize = 128;
// A single SHAKE256 block per message leaves no matching table to build.
// Even a full window then covers at most 69 KiB of message data.
const SHORT_WINDOW: usize = 1024;
const SHORT_LIMIT: usize = 136 - 66;
const MAX_BYTES: usize = 8 * 1024 * 1024;
const ENCODED_MIN: usize = 3;

pub(super) fn verify(
    suite: MlDsaSuite,
    messages: &[&[u8]],
    signatures: &[&[u8]],
    keys: &[&[u8]],
) -> Result<(), Error> {
    let singletons = |range: Range<usize>| {
        // Only consume a GPU prefix after every commitment in it has passed.
        // Busy or unavailable hardware and incomplete samples leave the
        // entire unverified suffix to the same bounded CPU path.
        #[cfg(all(feature = "mldsa-metal", target_os = "macos", target_arch = "aarch64"))]
        let range = metal::verify_prefix(suite, messages, signatures, keys, range);

        verify_pairs(
            Keys::Encoded(suite),
            &messages[range.clone()],
            |left, right| {
                let i = range.start + left;
                if let Some(right) = right {
                    let j = range.start + right;
                    soranet_pq::verify_mldsa_pair(
                        suite,
                        [keys[i], keys[j]],
                        [messages[i], messages[j]],
                        [signatures[i], signatures[j]],
                    )
                } else {
                    soranet_pq::verify_mldsa(suite, keys[i], &[], messages[i], signatures[i])
                }
                .map_err(|_| Error::BadSignature)
            },
        )
    };

    // Split at complete repeated runs. Pairing across such a boundary
    // would make the first key of a run pay for a second matrix expansion.
    let mut start = 0;
    let mut i = 0;
    for run in keys.chunk_by(PartialEq::eq) {
        let end = i + run.len();
        if run.len() > 1 {
            singletons(start..i)?;
            let prepared =
                MlDsaPreparedVerifyingKey::new(suite, run[0]).map_err(|_| Error::BadSignature)?;
            verify_prepared(&messages[i..end], &signatures[i..end], |_| &prepared)?;
            start = end;
        }
        i = end;
    }
    singletons(start..i)
}

/// Both a run under one key and a batch of distinct signers can use
/// precomputed matrices. Borrow the selected key at the original index.
pub(super) fn verify_prepared<'a>(
    messages: &[&[u8]],
    signatures: &[&[u8]],
    key: impl Fn(usize) -> &'a MlDsaPreparedVerifyingKey + Sync,
) -> Result<(), Error> {
    verify_pairs(Keys::Prepared, messages, |i, partner| {
        if let Some(j) = partner {
            MlDsaPreparedVerifyingKey::verify_pair(
                [key(i), key(j)],
                [messages[i], messages[j]],
                [signatures[i], signatures[j]],
            )
        } else {
            key(i).verify(&[], messages[i], signatures[i])
        }
        .map_err(|_| Error::BadSignature)
    })
}

// Take the longest prefix within both limits. Only inspect lengths through
// the first message that does not fit. A message larger than the entire
// budget runs alone, so no other verification can start alongside it.
fn window_len(messages: &[&[u8]]) -> usize {
    let mut remaining = MAX_BYTES;
    for (i, message) in messages.iter().take(WINDOW).enumerate() {
        if message.len() > remaining {
            return i.max(1);
        }
        remaining -= message.len();
    }
    messages.len().min(WINDOW)
}

// tr || pure ML-DSA || empty context || message, including SHAKE256 padding.
fn message_blocks(len: usize) -> usize {
    (66 + len) / 136 + 1
}

impl Keys {
    fn savings(self, lengths: [usize; 2]) -> usize {
        match self {
            Self::Encoded(suite) => suite.verification_pair_savings(lengths),
            Self::Prepared => {
                // Omit the fixed commitment gain. A gap of at least two
                // blocks also lets both challenges advance the longer lane.
                let [a, b] = lengths.map(message_blocks);
                a.min(b) + usize::from(a.abs_diff(b) >= 2)
            }
        }
    }
}

/// Match descending lengths in linear time after sorting. Up to fixed terms,
/// twice the pair cost is f(d) = max(d - 2B, d mod 2) for block gap d,
/// where B counts matrix and challenge squeezes (one for prepared keys).
///
/// Among optima minimize squared index distances. For same-parity x and
/// x+2, f(|x+2-y|) - f(|x-y|) decreases from 2 to 0 to -2 as y increases.
/// Thus same-parity vertices on disjoint edges have ordered partners.
/// Swapping inverted partners never costs more and shortens squared distances.
/// A same-parity edge must therefore be consecutive within its parity.
/// A mixed edge (a,b) must be consecutive overall. If a < c < b has a's parity,
/// its partner d follows b. Replacing (a,b),(c,d) by (a,c),(b,d) reduces
/// the first penalty by at least one, increases the second by at most one
/// and shortens both edges. The other parity is symmetric.
fn choose_pairs(keys: Keys, window: &[&[u8]], order: &[usize]) -> [[usize; 2]; WINDOW / 2] {
    let count = order.len().div_ceil(2);
    let parity = |i: usize, dummy| {
        order
            .get(i)
            .map_or(dummy, |&j| message_blocks(window[j].len()) % 2)
    };
    let gain = |i: usize, j: usize| {
        if j == order.len() {
            return 0; // The dummy's partner is the singleton.
        }
        keys.savings([i, j].map(|p| window[order[p]].len()))
    };

    // At an even boundary either no edge is open, or one per parity is
    // open. Each open endpoint is the last occurrence of its parity.
    // A mixed edge can only start with neither open, hence at a boundary.
    let solve = |dummy| {
        let (mut closed, mut open) = (0, None);
        let mut last = [0; 2];
        let mut direct = [false; WINDOW / 2];
        for (k, immediate) in direct[..count].iter_mut().enumerate() {
            let (a, b) = (2 * k, 2 * k + 1);
            let [u, v] = [a, b].map(|i| parity(i, dummy));
            let adjacent = closed + gain(a, b);
            if u == v {
                open = open.map(|s| s + gain(last[u], a));
                closed = adjacent;
            } else {
                let finish = open.map_or(0, |s| s + gain(last[u], a) + gain(last[v], b));
                *immediate = adjacent >= finish;
                open = Some(closed);
                closed = adjacent.max(finish);
            }
            last[u] = a;
            last[v] = b;
        }
        (closed, direct)
    };
    // Pairing two singletons always saves work. For an odd window, add a
    // zero-gain endpoint shorter than all real chains. With S the serial
    // suffix (zero for prepared messages), its conceptual length is S-B.
    // The pair cost max(x, B + ceil((x+S-B)/2)) is then exactly the
    // one-shot cost of x, so the same ordering proof applies.
    // Try both parities so this layer need not reproduce suite parameters.
    let (best, mut direct) = solve(0);
    let mut dummy = 0;
    if !order.len().is_multiple_of(2) {
        let (other, choices) = solve(1);
        if other > best {
            direct = choices;
            dummy = 1;
        }
    }

    // Reverse traversal emits jobs in reverse order of their longer input.
    let mut jobs = [[0; 2]; WINDOW / 2];
    let mut next = count;
    let mut emit = |i, j| {
        next -= 1;
        jobs[next] = [i, j];
    };
    let mut pending = [None; 2];
    for (k, &immediate) in direct[..count].iter().enumerate().rev() {
        let (a, b) = (2 * k, 2 * k + 1);
        if immediate && pending == [None; 2] {
            emit(a, b);
        } else {
            for i in [b, a] {
                let slot = &mut pending[parity(i, dummy)];
                if let Some(j) = slot.take() {
                    emit(i, j);
                } else {
                    *slot = Some(i);
                }
            }
        }
    }
    debug_assert_eq!(next, 0);
    jobs
}

fn verify_pairs(
    keys: Keys,
    messages: &[&[u8]],
    check: impl Fn(usize, Option<usize>) -> Result<(), Error> + Sync,
) -> Result<(), Error> {
    let mut end = 0;
    while end < messages.len() {
        let start = end;
        // Short fresh-key windows need no sorting or matching scratch.
        // Amortize the worker join across more pairs when the entire
        // candidate fits one padded block per message.
        let candidate = &messages[start..messages.len().min(start + SHORT_WINDOW)];
        let short =
            matches!(keys, Keys::Encoded(_)) && candidate.iter().all(|m| m.len() < SHORT_LIMIT);
        end += if short {
            candidate.len()
        } else {
            window_len(&messages[start..])
        };
        let window = &messages[start..end];
        // Offer one stealable job without waking a full team for two
        // short checks. Outside an installed pool retain the paired hash.
        #[cfg(feature = "rayon")]
        if short && window.len() == 2 && workers::split_two() {
            let (left, right) = rayon::join(|| check(start, None), || check(start + 1, None));
            left?;
            right?;
            continue;
        }
        if window.len() <= 2 {
            check(start, (window.len() == 2).then_some(start + 1))?;
            continue;
        }

        // All short lengths have the same number of digest blocks. There
        // is no benefit to sorting even a mixed odd tail before splitting.
        #[cfg(feature = "rayon")]
        if short && window.len() >= ENCODED_MIN {
            let pairs = workers::short_pairs(window.len(), workers::width());
            if pairs < window.len() / 2 {
                parallel_jobs(window.len() - pairs, &|job| {
                    if job < pairs {
                        let i = start + 2 * job;
                        check(i, Some(i + 1))
                    } else {
                        check(start + pairs + job, None)
                    }
                })?;
                continue;
            }
        }

        // Keep the shortest singleton for odd mixed lengths when sorting
        // within a normal window. Larger short windows always use direct pairs.
        if window.len() > WINDOW
            || (short && window.len().is_multiple_of(2))
            || window.iter().all(|m| m.len() == window[0].len())
        {
            let count = window.len().div_ceil(2);
            run_jobs(keys, window.len(), count, |job| {
                let i = start + 2 * job;
                check(i, (i + 1 < end).then_some(i + 1))
            })?;
            continue;
        }

        let mut order = std::array::from_fn::<_, WINDOW, _>(|i| i);
        let order = &mut order[..window.len()];
        order.sort_unstable_by_key(|&i| std::cmp::Reverse(window[i].len()));
        let jobs = choose_pairs(keys, window, order);
        run_jobs(keys, window.len(), window.len().div_ceil(2), |job| {
            let [i, j] = jobs[job];
            check(start + order[i], order.get(j).map(|p| start + p))
        })?;
    }
    Ok(())
}

fn run_jobs(
    keys: Keys,
    signatures: usize,
    count: usize,
    check: impl Fn(usize) -> Result<(), Error> + Sync,
) -> Result<(), Error> {
    // Matrix expansion amortizes dispatch earlier than prepared verification.
    let threshold = match keys {
        Keys::Encoded(_) => ENCODED_MIN,
        Keys::Prepared => 16,
    };
    #[cfg(feature = "rayon")]
    if signatures >= threshold {
        return parallel_jobs(count, &check);
    }
    #[cfg(not(feature = "rayon"))]
    let _ = (signatures, threshold);
    (0..count).try_for_each(check)
}

#[cfg(feature = "rayon")]
fn parallel_jobs(
    count: usize,
    check: &(impl Fn(usize) -> Result<(), Error> + Sync),
) -> Result<(), Error> {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};

    // Each key contributes a separate diagonal block [Â | −t̂₁] acting on
    // [ẑ, ĉ]. Claim a complete pair or singleton with each ticket.
    let next = AtomicUsize::new(0);
    let failed = AtomicBool::new(false);
    let drain = || {
        while !failed.load(Relaxed) {
            let i = next.fetch_add(1, Relaxed);
            if i >= count {
                break;
            }
            if check(i).is_err() {
                failed.store(true, Relaxed);
                break;
            }
        }
    };
    workers::run(drain);
    // Both schedulers join all writers. The counter grants unique tickets and
    // the failure bit only transitions from false to true.
    if failed.load(Relaxed) {
        Err(Error::BadSignature)
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

    use super::*;

    // Cost of the length matcher is measured in permutation calls. Pin
    // these tests to one worker so the independent load-balancing rule
    // cannot split an otherwise optimal pair of one-block messages.
    fn check_serial_schedule(check: impl FnOnce() + Send) {
        #[cfg(feature = "rayon")]
        rayon::ThreadPoolBuilder::new()
            .num_threads(1)
            .build()
            .unwrap()
            .install(check);
        #[cfg(not(feature = "rayon"))]
        check();
    }

    #[test]
    fn length_matching_reaches_the_best_of_all_pairings() {
        check_serial_schedule(check_all_pairings);
    }

    fn check_all_pairings() {
        // Enumerate every subset and every pairing, including non-neighbours
        // and any number of singletons. The exhaustive oracle uses bit masks.
        let storage = vec![0; 131_072];
        for lengths in [
            [32, 70, 69, 4_096, 32_768, 4_096, 16_384, 65_536, 16_384],
            // Consecutive block counts require non-adjacent same-parity
            // pairs. Include repeated lengths and gaps beyond every matrix.
            [0, 70, 206, 342, 69, 205, 131_072, 0, 4_096],
        ] {
            let messages = lengths.map(|n| &storage[..n]);
            for keys in [
                Keys::Encoded(MlDsaSuite::MlDsa44),
                Keys::Encoded(MlDsaSuite::MlDsa65),
                Keys::Encoded(MlDsaSuite::MlDsa87),
                Keys::Prepared,
            ] {
                let gain = |i: usize, j: usize| keys.savings([lengths[i], lengths[j]]);
                let mut best = [0; 1 << 9];
                for mask in 1usize..best.len() {
                    let first = mask.trailing_zeros() as usize;
                    let rest = mask ^ (1 << first);
                    let mut score = best[rest];
                    for j in first + 1..messages.len() {
                        if rest & (1 << j) != 0 {
                            score = score.max(gain(first, j) + best[rest ^ (1 << j)]);
                        }
                    }
                    best[mask] = score;
                    let indices: Vec<_> = (0..messages.len())
                        .filter(|&i| mask & (1 << i) != 0)
                        .collect();
                    let subset: Vec<_> = indices.iter().map(|&i| messages[i]).collect();
                    let actual = AtomicUsize::new(0);
                    let visits = [const { AtomicUsize::new(0) }; 9];
                    verify_pairs(keys, &subset, |i, other| {
                        visits[i].fetch_add(1, Relaxed);
                        if let Some(j) = other {
                            visits[j].fetch_add(1, Relaxed);
                            actual.fetch_add(gain(indices[i], indices[j]), Relaxed);
                        }
                        Ok(())
                    })
                    .unwrap();
                    assert_eq!(
                        actual.load(Relaxed),
                        score,
                        "{keys:?} {lengths:?} subset {mask}"
                    );
                    assert!(visits[..indices.len()].iter().all(|x| x.load(Relaxed) == 1));
                }
            }
        }
    }

    #[test]
    fn nonadjacent_pairs_keep_longest_jobs_first() {
        let data = [0; 1024];
        let messages = [342, 70, 0, 206].map(|n| &data[..n]);
        // Sorted block counts are 4, 3, 2, 1. Pairing equal parities
        // saves one call compared with pairing adjacent lengths.
        for keys in [Keys::Encoded(MlDsaSuite::MlDsa65), Keys::Prepared] {
            let jobs = choose_pairs(keys, &messages, &[0, 3, 1, 2]);
            assert_eq!(&jobs[..2], &[[0, 2], [1, 3]]);
        }
    }

    #[test]
    fn mixed_lengths_minimize_unpaired_message_blocks_without_losing_indices() {
        let storage = [0; 8192];
        let messages = [0, 8192, 70, 4096, 69, 8170, 205, 4120].map(|n| &storage[..n]);
        let visited = [const { AtomicUsize::new(0) }; 8];
        verify_pairs(Keys::Encoded(MlDsaSuite::MlDsa65), &messages, |i, j| {
            let blocks = |k: usize| (messages[k].len() + 66) / 136;
            let j = j.unwrap();
            assert_eq!(blocks(i), blocks(j));
            visited[i].fetch_add(1, Relaxed);
            visited[j].fetch_add(1, Relaxed);
            Ok(())
        })
        .unwrap();
        assert!(visited.iter().all(|n| n.load(Relaxed) == 1));
    }

    #[test]
    fn unpaired_message_is_checked_exactly_once_inside_its_window() {
        check_serial_schedule(check_unpaired_message);
    }

    fn check_unpaired_message() {
        let mut messages = [&b"pair"[..]; 17];
        messages[5] = b"x";
        let visits = [const { AtomicUsize::new(0) }; 17];
        verify_pairs(
            Keys::Encoded(MlDsaSuite::MlDsa65),
            &messages,
            |i, partner| {
                visits[i].fetch_add(1, Relaxed);
                if let Some(j) = partner {
                    visits[j].fetch_add(1, Relaxed);
                } else {
                    assert_eq!(i, 5);
                }
                Ok(())
            },
        )
        .unwrap();
        assert!(visits.iter().all(|n| n.load(Relaxed) == 1));
        assert_eq!(
            verify_pairs(
                Keys::Encoded(MlDsaSuite::MlDsa65),
                &messages,
                |_, partner| partner.map(|_| ()).ok_or(Error::BadSignature)
            ),
            Err(Error::BadSignature)
        );
    }

    #[cfg(feature = "rayon")]
    #[test]
    fn workers_respect_installed_pools_and_propagate_panics_to_the_caller() {
        for n in [1, 3] {
            let visits = AtomicUsize::new(0);
            rayon::ThreadPoolBuilder::new()
                .num_threads(n)
                .build()
                .unwrap()
                .install(|| {
                    assert_eq!(workers::width(), n);
                    super::workers::run(|| {
                        assert_eq!(rayon::current_num_threads(), n);
                        visits.fetch_add(1, Relaxed);
                    });
                });
            assert_eq!(visits.load(Relaxed), n);
        }

        let calls = AtomicUsize::new(0);
        let result = std::panic::catch_unwind(|| {
            super::workers::run(|| {
                assert_ne!(calls.fetch_add(1, Relaxed), 0, "worker failure");
            });
        });
        assert!(result.is_err());
        assert!(calls.load(Relaxed) > 0);
    }

    #[cfg(feature = "rayon")]
    #[test]
    fn short_schedule_maximizes_pairs_at_the_balanced_load() {
        for width in 1..=8 {
            for n in 1..=SHORT_WINDOW {
                let pairs = workers::short_pairs(n, width);
                let mut load = [0; 8];
                for i in 0..n - pairs {
                    let worker = load[..width].iter_mut().min().unwrap();
                    *worker += if i < pairs { 2 } else { 1 };
                }
                let limit = n.div_ceil(width);
                assert_eq!(load.into_iter().max(), Some(limit));
                assert_eq!(load[..width].iter().min().copied(), Some(n / width));
                // No more pairs fit without unbalancing some worker.
                let maximum: usize = load.iter().map(|n| n / 2).sum();
                assert_eq!(pairs, maximum);
            }
        }
    }

    #[cfg(feature = "rayon")]
    #[test]
    fn short_pairs_split_only_when_more_workers_can_help() {
        let message = [0; 70];
        for (threads, len, n, pairs) in [
            (1, 32, 2, 1),
            (2, 32, 2, 0),
            (4, 69, 2, 0),
            (4, 70, 2, 1),
            (1, 32, 4, 2),
            (2, 32, 4, 2),
            (2, 32, 3, 1),
            (4, 32, 3, 0),
            (4, 69, 3, 0),
            (4, 69, 4, 0),
            (4, 69, 5, 1),
            (4, 69, 6, 2),
            (4, 70, 4, 2),
            (4, 32, 7, 3),
            (4, 32, 10, 4),
            (4, 32, 11, 4),
            (4, 32, 12, 4),
            (4, 32, 13, 5),
            (8, 69, 18, 8),
        ] {
            let mut messages = vec![&message[..len]; n];
            if len == 69 {
                messages[0] = &[];
                messages[1] = &message[..32];
            }
            let paired = AtomicUsize::new(0);
            let visits: Vec<_> = (0..n).map(|_| AtomicUsize::new(0)).collect();
            rayon::ThreadPoolBuilder::new()
                .num_threads(threads)
                .build()
                .unwrap()
                .install(|| {
                    verify_pairs(Keys::Encoded(MlDsaSuite::MlDsa65), &messages, |i, j| {
                        visits[i].fetch_add(1, Relaxed);
                        if let Some(j) = j {
                            paired.fetch_add(1, Relaxed);
                            visits[j].fetch_add(1, Relaxed);
                        }
                        Ok(())
                    })
                })
                .unwrap();
            assert_eq!(paired.load(Relaxed), pairs);
            assert!(visits.iter().all(|n| n.load(Relaxed) == 1));
        }
    }

    #[test]
    fn pair_windows_cover_every_position_once_and_stop_at_a_bad_window() {
        let messages = [&[0; SHORT_LIMIT][..]; 258];
        let visits = [const { AtomicUsize::new(0) }; 129];
        verify_pairs(Keys::Encoded(MlDsaSuite::MlDsa65), &messages, |i, j| {
            assert_eq!(j, Some(i + 1));
            assert!(i.is_multiple_of(2));
            visits[i / 2].fetch_add(1, Relaxed);
            Ok(())
        })
        .unwrap();
        assert!(visits.iter().all(|count| count.load(Relaxed) == 1));
        let failed = verify_pairs(Keys::Encoded(MlDsaSuite::MlDsa65), &messages, |i, j| {
            assert_eq!(j, Some(i + 1));
            assert!(i < 128, "started a later window after a failure");
            if i == 2 {
                Err(Error::BadSignature)
            } else {
                Ok(())
            }
        });
        assert_eq!(failed, Err(Error::BadSignature));
    }

    #[test]
    fn short_windows_check_odd_tails_and_do_not_cross_a_failed_window() {
        let bytes = [0; SHORT_LIMIT - 1];
        let messages: Vec<_> = (0..SHORT_WINDOW + 3)
            .map(|i| &bytes[..i % SHORT_LIMIT])
            .collect();
        let keys = Keys::Encoded(MlDsaSuite::MlDsa87);
        let visits = vec![0; messages.len()]
            .into_iter()
            .map(AtomicUsize::new)
            .collect::<Vec<_>>();
        verify_pairs(keys, &messages, |i, j| {
            visits[i].fetch_add(1, Relaxed);
            if let Some(j) = j {
                visits[j].fetch_add(1, Relaxed);
            }
            Ok(())
        })
        .unwrap();
        assert!(visits.iter().all(|v| v.load(Relaxed) == 1));
        assert_eq!(
            verify_pairs(keys, &messages, |i, _| {
                assert!(i < SHORT_WINDOW);
                if i == 0 {
                    Err(Error::BadSignature)
                } else {
                    Ok(())
                }
            }),
            Err(Error::BadSignature)
        );
    }

    #[test]
    fn window_limits_include_exact_fits_and_isolate_oversized_messages() {
        let data = vec![0; MAX_BYTES + 1];
        let exact = [&data[..MAX_BYTES - 1], &data[..1], &[], &data[..1]];
        assert_eq!(window_len(&exact[..3]), 3);
        assert_eq!(window_len(&exact), 3);
        assert_eq!(window_len(&[&b""[..]; WINDOW + 1]), WINDOW);
        let oversized = [&data[..1], data.as_slice(), &[], &data[..1]];
        assert_eq!(window_len(&oversized), 1);
        assert_eq!(window_len(&oversized[1..]), 1);
        let next = AtomicUsize::new(0);
        assert_eq!(
            verify_pairs(Keys::Encoded(MlDsaSuite::MlDsa65), &oversized, |i, j| {
                assert_eq!(i, next.fetch_add(1, Relaxed));
                assert_eq!(j, None);
                if i == 1 {
                    Err(Error::BadSignature)
                } else {
                    Ok(())
                }
            }),
            Err(Error::BadSignature)
        );
        assert_eq!(next.load(Relaxed), 2);
    }

    #[test]
    fn byte_limited_windows_keep_odd_tails_and_stop_on_failure() {
        // Each appearance counts against the budget, even for a shared buffer.
        let large = vec![0; MAX_BYTES / 8];
        let mut messages = [large.as_slice(); 17];
        messages[4] = &[];
        let visits = [const { AtomicUsize::new(0) }; 17];
        verify_pairs(Keys::Encoded(MlDsaSuite::MlDsa65), &messages, |i, j| {
            visits[i].fetch_add(1, Relaxed);
            if let Some(j) = j {
                assert_eq!(i < 9, j < 9);
                visits[j].fetch_add(1, Relaxed);
            } else {
                assert_eq!(i, 4);
            }
            Ok(())
        })
        .unwrap();
        assert!(visits.iter().all(|n| n.load(Relaxed) == 1));

        let failed = verify_pairs(Keys::Encoded(MlDsaSuite::MlDsa65), &messages, |i, j| {
            assert!(i < 9 && j.is_none_or(|j| j < 9));
            j.map(|_| ()).ok_or(Error::BadSignature)
        });
        assert_eq!(failed, Err(Error::BadSignature));
    }
}
