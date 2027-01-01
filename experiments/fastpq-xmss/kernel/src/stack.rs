//! Place the two Keccak blocks in a single stack and lift their opening points.

use crate::{
    E,
    hash::STATE_LANES,
    keccak::KeccakShape,
    layout::{self, KECCAK_DEPTH, KECCAK_MIN_STEPS_LOG, MAX_STACKED_LOG, MIN_STACKED_LOG},
    whir::INITIAL_FOLDING_FACTOR,
};

/// A depth-12 reduction uses 50 of 64 slots, one word per instance per slot.
/// The first block starts at zero. The tail's aligned window can overlap the
/// first block as long as no word carries active states of both reductions.
#[derive(Clone, Copy, Debug)]
pub struct StackLayout {
    /// Logarithm of the joint multilinear domain in 64-bit words.
    pub log: usize,
    /// Whole lanes transmitted at the first WHIR level.
    pub lanes: usize,
    head_log: usize,
    tail_log: Option<usize>,
    offset: usize,
    reverse: bool,
}

const SLOTS: usize = STATE_LANES * (crate::hash::ROUNDS / KECCAK_DEPTH);
const WIDTH: usize = SLOTS.next_power_of_two();
const SLOT_BITS: usize = WIDTH.ilog2() as usize;
// Revisit the overlapping windows if the pinned Keccak shape changes.
const _: () = assert!(SLOTS == 50 && WIDTH == 64);

impl StackLayout {
    /// Derive the placement from the trusted permutation counts. Reject
    /// unsupported sizes before shifting or reserving memory.
    pub fn new(log_steps: &[usize]) -> Option<Self> {
        let (&head, rest) = log_steps.split_first()?;
        if rest.len() > 1 || rest.first().is_some_and(|&tail| tail >= head) {
            return None;
        }
        for &log in log_steps {
            let shape = KeccakShape {
                log_steps: log,
                depth: KECCAK_DEPTH,
            };
            if log < KECCAK_MIN_STEPS_LOG.max(10)
                || !(MIN_STACKED_LOG..=MAX_STACKED_LOG)
                    .contains(&log.checked_add(shape.slot_bits())?)
            {
                return None;
            }
        }
        let head_log = head + SLOT_BITS;
        let tail_log = rest.first().map(|t| t + SLOT_BITS);
        let reverse = tail_log == Some(head_log - 2);
        let log = head_log + usize::from(tail_log == Some(head_log - 1));
        if log > MAX_STACKED_LOG || log >= usize::BITS as usize {
            return None;
        }
        let used = SLOTS << head;
        let (offset, end) = match tail_log {
            None => (0, used),
            // A quarter-sized window starts at slot 48 of the head. Its
            // first eight local slots coincide with live head slots 48–49.
            // Reversing slot order puts spare slots 63–56 there instead.
            Some(t) if reverse => ((1 << head_log) - (1 << t), 1 << head_log),
            Some(t) => {
                let start = used.next_multiple_of(1 << t);
                (start, start + (SLOTS << (t - SLOT_BITS)))
            }
        };
        debug_assert!(end <= 1 << log);
        Some(Self {
            log,
            lanes: layout::committed_lanes(end as u64, log),
            head_log,
            tail_log,
            offset,
            reverse,
        })
    }

    /// Prefix to commit. WHIR treats omitted complete lanes as zero.
    pub fn words(&self) -> usize {
        self.lanes << (self.log - INITIAL_FOLDING_FACTOR)
    }

    /// Merge the smaller block into the zero-padded joint stack. Each GKR
    /// folds its complete local window, including words owned by its neighbor.
    pub fn place_tail<T: Copy>(&self, stack: &mut [T], tail: &mut [T]) {
        let t = self.tail_log.expect("two Keccak domains");
        assert_eq!(tail.len(), 1 << t);
        assert_eq!(stack.len(), 1 << self.log);
        let window = &mut stack[self.offset..][..tail.len()];
        if !self.reverse {
            window.copy_from_slice(tail);
            return;
        }
        let width = tail.len() / WIDTH;
        for (i, (local, joint)) in tail
            .chunks_exact_mut(width)
            .zip(window.rchunks_exact_mut(width))
            .enumerate()
        {
            if i < SLOTS {
                joint.copy_from_slice(local);
            } else {
                local.copy_from_slice(joint);
            }
        }
    }

    /// Translate a local multilinear point to the shared stack. Complementing
    /// slot coordinates reverses the order of slots without moving instances.
    /// Fixed high bits then select the aligned window.
    pub fn lift(&self, index: usize, point: &mut Vec<E>) {
        let offset = match index {
            0 => {
                assert_eq!(point.len(), self.head_log);
                0
            }
            1 => {
                let log = self.tail_log.expect("two Keccak domains");
                assert_eq!(point.len(), log);
                if self.reverse {
                    for bit in &mut point[log - SLOT_BITS..] {
                        *bit += E::ONE;
                    }
                }
                self.offset
            }
            _ => panic!("unknown Keccak domain"),
        };
        for bit in point.len()..self.log {
            point.push(if offset >> bit & 1 == 0 {
                E::ZERO
            } else {
                E::ONE
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::eq_kernel;

    #[test]
    fn canonical_sizes_cover_every_supported_pair() {
        let limit = MAX_STACKED_LOG.min(usize::BITS as usize - 1) - SLOT_BITS;
        for h in 10..=limit {
            let single = StackLayout::new(&[h]).unwrap();
            assert_eq!(single.words(), 50 << h);
            for t in 10..h {
                let pair = StackLayout::new(&[h, t]);
                if (h, t) == (limit, limit - 1) {
                    assert!(pair.is_none());
                    continue;
                }
                let pair = pair.unwrap();
                let live = (50usize << h) + (50usize << t);
                assert_eq!(pair.log, live.next_power_of_two().ilog2() as usize);
                assert!((live..=1 << pair.log).contains(&pair.words()));
                assert!(pair.offset.is_multiple_of(1 << (t + 6)));
                for slot in 0..50 {
                    let local = if pair.reverse { 63 - slot } else { slot };
                    let start = pair.offset + (local << t);
                    assert!(start >= 50 << h && start + (1 << t) <= pair.words());
                }
            }
        }
    }

    #[test]
    fn lifted_points_recover_both_local_views_including_shared_spares() {
        for head in [11, 12, 13, 14] {
            let plan = StackLayout::new(&[head, 10]).unwrap();
            let mut stack = vec![0u8; 1 << plan.log];
            stack[..50 << head].fill(1);
            let mut tail = vec![0; 64 << 10];
            for (i, chunk) in tail[..50 << 10].chunks_mut(1024).enumerate() {
                chunk.fill(2 + i as u8);
            }
            plan.place_tail(&mut stack, &mut tail);
            assert!(stack[..50 << head].iter().all(|&x| x == 1));
            assert!(stack[plan.words()..].iter().all(|&x| x == 0));
            // Drop the common ten low coordinates and check every block
            // coefficient at a non-Boolean point, including the unused slots.
            for (i, local) in [&stack[..64 << head], &tail[..]].into_iter().enumerate() {
                let mut z: Vec<_> = (0..local.len().ilog2())
                    .map(|j| E::new(23 + j as u64, 5, 9))
                    .collect();
                let coeff = eq_kernel(&z[10..]);
                plan.lift(i, &mut z);
                assert_eq!(z.len(), plan.log);
                let mut expected = vec![E::ZERO; 52];
                for (&c, chunk) in coeff.iter().zip(local.as_chunks::<1024>().0) {
                    expected[chunk[0] as usize] += c;
                }
                let mut actual = vec![E::ZERO; 52];
                for (&c, chunk) in eq_kernel(&z[10..]).iter().zip(stack.as_chunks::<1024>().0) {
                    actual[chunk[0] as usize] += c;
                }
                assert_eq!(actual, expected);
            }
        }
    }
}
