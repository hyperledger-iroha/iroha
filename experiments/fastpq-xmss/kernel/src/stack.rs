//! Split one virtual Keccak opening into aligned windows of a compact stack.

use crate::{
    E, StackOpening, VerifierError, eq_kernel,
    hash::{STATE_LANES, keccak_prefix},
    keccak::KeccakShape,
    layout::{self, K_BITS, KECCAK_DEPTH, KECCAK_MIN_STEPS_LOG, MAX_STACKED_LOG, MIN_STACKED_LOG},
    require,
    whir::INITIAL_FOLDING_FACTOR,
};

/// A depth-12 reduction uses 50 of 64 slots, one word per instance per slot.
/// The first block starts at zero. The tail's aligned window can overlap the
/// first block as long as no word carries active states of both blocks.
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

// The virtual suffix starts at the zero input. Its second segment is the
// state after the first 12 rounds. All 14 unused slot words are zero here.
fn padding_slices(slots: &[E]) -> [E; K_BITS] {
    let weights = eq_kernel(slots);
    let mut slices = [E::ZERO; K_BITS];
    for (lane, mut word) in StackLayout::padding_state().into_iter().enumerate() {
        while word != 0 {
            slices[word.trailing_zeros() as usize] += weights[STATE_LANES + lane];
            word &= word - 1;
        }
    }
    slices
}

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
        let virtual_log = head_log + usize::from(tail_log.is_some());
        if log > MAX_STACKED_LOG || virtual_log >= usize::BITS as usize {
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

    /// State at the midpoint of every zero-input padding instance.
    pub fn padding_state() -> [u64; STATE_LANES] {
        let mut state = [0; STATE_LANES];
        keccak_prefix(&mut state, KECCAK_DEPTH);
        state
    }

    /// Number of steps in the head (0) or tail (1). An absent tail has size zero.
    pub fn domain_size(&self, index: usize) -> usize {
        match index {
            0 => 1 << (self.head_log - SLOT_BITS),
            1 => self.tail_log.map_or(0, |log| 1 << (log - SLOT_BITS)),
            _ => panic!("unknown Keccak domain"),
        }
    }

    /// First word of a local slot in the joint stack. Spare slots can
    /// overlap the other domain or extend past [`Self::words`], where
    /// omitted words are zero.
    pub fn slot_start(&self, index: usize, slot: usize) -> usize {
        let size = self.domain_size(index);
        assert!(size != 0 && slot < WIDTH);
        if index == 0 {
            slot * size
        } else {
            let local = if self.reverse { WIDTH - 1 - slot } else { slot };
            self.offset + local * size
        }
    }

    /// Number of step coordinates in the virtual Keccak reduction.
    pub(super) fn virtual_steps_log(&self) -> usize {
        self.head_log - SLOT_BITS + usize::from(self.tail_log.is_some())
    }

    /// Split the virtual reduction's 64 bit slices into the local openings
    /// for the joint stack. The point is in low-to-high order, with the six
    /// slot coordinates following the step coordinates. A second block
    /// requires its own 64 slices. Both local views include shared spares.
    ///
    /// # Errors
    /// Rejects incorrect dimensions, missing or unexpected tail slices and
    /// a zero head selector, which cannot determine the head opening.
    pub fn split_opening(
        &self,
        mut point: Vec<E>,
        mut slices: Vec<E>,
        tail: Option<Vec<E>>,
    ) -> Result<Vec<StackOpening>, VerifierError> {
        let steps_log = self.virtual_steps_log();
        require(
            point.len() == steps_log + SLOT_BITS
                && slices.len() == K_BITS
                && tail.is_some() == self.tail_log.is_some(),
            VerifierError::AnnouncedTableSizes,
        )?;
        let (Some(tail_log), Some(tail)) = (self.tail_log, tail) else {
            return Ok(vec![(point, slices)]);
        };
        require(tail.len() == K_BITS, VerifierError::AnnouncedTableSizes)?;
        let h = self.head_log - SLOT_BITS;
        let t = tail_log - SLOT_BITS;
        let (steps, slots) = point.split_at(steps_log);
        let a = E::ONE + steps[h];
        require(a != E::ZERO, VerifierError::KeccakOpening)?;
        let b = steps[t..h].iter().fold(steps[h], |w, &r| w * (E::ONE + r));
        let padding = padding_slices(slots);
        // The low half selects the head. In the high half, only indices
        // with bits t..h all zero belong to the tail. The rest are padding.
        let inv = a.inv();
        let pad = E::ONE + a + b;
        for i in 0..K_BITS {
            slices[i] = (slices[i] + b * tail[i] + pad * padding[i]) * inv;
        }
        let mut tail_point = [&steps[..t], slots].concat();
        point.remove(h);
        self.lift(0, &mut point);
        self.lift(1, &mut tail_point);
        Ok(vec![(point, slices), (tail_point, tail)])
    }

    /// Place the tail into the joint stack and reflect shared spare slots into the tail.
    ///
    /// # Panics
    /// Panics for a one-domain layout or when either buffer differs from its layout size.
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

    #[test]
    fn virtual_suffix_uses_only_the_midpoint_state_of_zero() {
        let mut state = [0u64; STATE_LANES];
        keccak_prefix(&mut state, 1);
        assert_eq!(state[0], 1);
        assert_eq!(state[1..], [0; 24]);
        let mut midpoint = [0; STATE_LANES];
        keccak_prefix(&mut midpoint, 12);
        assert_eq!(StackLayout::padding_state(), midpoint);
        let mut full = [0; STATE_LANES];
        crate::hash::keccak_f(&mut full);
        assert_ne!(midpoint, full);
        for slot in 0..64u64 {
            let point = std::array::from_fn::<_, 6, _>(|bit| E::new((slot >> bit) & 1, 0, 0));
            let word = if (25..50).contains(&slot) {
                midpoint[slot as usize - 25]
            } else {
                0
            };
            for (bit, slice) in padding_slices(&point).into_iter().enumerate() {
                assert_eq!(slice, E::new((word >> bit) & 1, 0, 0));
            }
        }
    }

    #[test]
    fn single_opening_is_unchanged_and_rejects_extra_tail() {
        let layout = StackLayout::new(&[10]).unwrap();
        let point = vec![E::new(6, 7, 8); 16];
        let slices = vec![E::new(2, 3, 4); 64];
        assert_eq!(
            layout.split_opening(point.clone(), slices.clone(), Some(slices.clone())),
            Err(VerifierError::AnnouncedTableSizes)
        );
        assert_eq!(
            layout
                .split_opening(point.clone(), slices.clone(), None)
                .unwrap(),
            vec![(point, slices)]
        );
    }

    #[test]
    fn split_rejects_malformed_openings_and_a_zero_head_selector() {
        let layout = StackLayout::new(&[12, 10]).unwrap();
        for (n, m, k) in [
            (18, 64, Some(64)),
            (20, 64, Some(64)),
            (19, 63, Some(64)),
            (19, 65, Some(64)),
            (19, 64, None),
            (19, 64, Some(63)),
            (19, 64, Some(65)),
        ] {
            let tail = k.map(|len| vec![E::ZERO; len]);
            assert_eq!(
                layout.split_opening(vec![E::ZERO; n], vec![E::ZERO; m], tail),
                Err(VerifierError::AnnouncedTableSizes)
            );
        }
        let mut point = vec![E::ZERO; 19];
        point[12] = E::ONE;
        assert_eq!(
            layout.split_opening(point, vec![E::ZERO; 64], Some(vec![E::ZERO; 64])),
            Err(VerifierError::KeccakOpening)
        );
    }

    #[test]
    fn split_recovers_non_boolean_openings_for_each_placement() {
        for h in 11..=14 {
            let layout = StackLayout::new(&[h, 10]).unwrap();
            let point: Vec<_> = (0..h + 7).map(|i| E::new(13 + i as u64, 7, 5)).collect();
            let slots = &point[h + 1..];
            let head: Vec<_> = (0..64).map(|i| E::new(1, 9, i)).collect();
            let tail: Vec<_> = (0..64).map(|i| E::new(7, i, 3)).collect();
            let pad = padding_slices(slots);
            // Explicitly enumerate all assignments of the differing step
            // coordinates. The upper half starts with one tail-sized block.
            let weights = eq_kernel(&point[10..=h]);
            let mut folded = vec![E::ZERO; 64];
            for (i, &weight) in weights.iter().enumerate() {
                let values = match i.cmp(&(weights.len() / 2)) {
                    std::cmp::Ordering::Less => head.as_slice(),
                    std::cmp::Ordering::Equal => tail.as_slice(),
                    std::cmp::Ordering::Greater => pad.as_slice(),
                };
                for (dst, &value) in folded.iter_mut().zip(values) {
                    *dst += value * weight;
                }
            }
            let mut p = [&point[..h], slots].concat();
            let mut q = [&point[..10], slots].concat();
            layout.lift(0, &mut p);
            layout.lift(1, &mut q);
            assert_eq!(
                layout
                    .split_opening(point, folded, Some(tail.clone()))
                    .unwrap(),
                vec![(p, head), (q, tail)]
            );
        }
    }

    #[test]
    fn canonical_sizes_cover_every_supported_pair() {
        let limit = MAX_STACKED_LOG.min(usize::BITS as usize - 1) - SLOT_BITS;
        for h in 10..=limit {
            let single = StackLayout::new(&[h]).unwrap();
            assert_eq!(single.words(), 50 << h);
            assert_eq!(single.domain_size(0), 1 << h);
            assert_eq!(single.domain_size(1), 0);
            for slot in 0..WIDTH {
                assert_eq!(single.slot_start(0, slot), slot << h);
            }
            for t in 10..h {
                let pair = StackLayout::new(&[h, t]);
                if (h, t) == (limit, limit - 1) || h + 1 + SLOT_BITS >= usize::BITS as usize {
                    assert!(pair.is_none());
                    continue;
                }
                let pair = pair.unwrap();
                assert_eq!(pair.domain_size(0), 1 << h);
                assert_eq!(pair.domain_size(1), 1 << t);
                let live = (50usize << h) + (50usize << t);
                assert_eq!(pair.log, live.next_power_of_two().ilog2() as usize);
                assert!((live..=1 << pair.log).contains(&pair.words()));
                assert!(pair.offset.is_multiple_of(1 << (t + 6)));
                for slot in 0..WIDTH {
                    assert_eq!(pair.slot_start(0, slot), slot << h);
                    let start = pair.slot_start(1, slot);
                    assert!(start.is_multiple_of(1 << t));
                    assert!(start + (1 << t) <= 1 << pair.log);
                    if slot < SLOTS {
                        assert!(start >= 50 << h && start + (1 << t) <= pair.words());
                    }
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
                let size = plan.domain_size(i);
                for (slot, expected) in local.chunks_exact(size).enumerate() {
                    let start = plan.slot_start(i, slot);
                    assert_eq!(&stack[start..start + size], expected);
                }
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
