//! Pair Arm Keccak-f[1600] calls for FIPS 204 matrix expansion, signing masks and verification.
use super::{
    KEY_RATE, MIN_SQUEEZES, N, Poly, RATE_WORDS, matrix_prefix, read_uniform_coefficients,
    unpack_z_into, z_packed_bytes,
};
use keccak::{Keccak, State1600};
use zeroize::Zeroizing;

#[cfg(not(target_abi = "softfloat"))]
#[path = "mldsa_keccak_neon.rs"]
mod keccak_neon;

/// Decode and compact the first 32 or 56 candidates of a SHAKE128 rate.
/// A single maximum verifies that the entire prefix survives rejection sampling.
#[cfg(all(target_feature = "neon", target_endian = "little"))]
#[inline]
fn read_prefix<const COUNT: usize>(state: &State1600, out: &mut [i32; COUNT]) -> usize {
    // SAFETY: decode_prefix passes indices 0..COUNT/4, with COUNT ≤ 56.
    // The last load ends at byte 172 of the 200-byte state. Only the
    // first 12 bytes of each load contribute, all within the 168-byte rate.
    #[allow(unsafe_code)]
    decode_prefix::<COUNT, false>(out, |i, shuffle| unsafe {
        use core::arch::aarch64::{vld1q_u8, vqtbl1q_u8};
        vqtbl1q_u8(vld1q_u8(state.as_ptr().cast::<u8>().add(i * 12)), shuffle)
    })
}

/// In a zipped word pair every second group starts four bytes into the vector.
#[cfg(all(target_feature = "neon", target_endian = "little"))]
#[inline]
fn decode_prefix<const COUNT: usize, const ZIPPED: bool>(
    out: &mut [i32; COUNT],
    load: impl Fn(usize, core::arch::aarch64::uint8x16_t) -> core::arch::aarch64::uint8x16_t,
) -> usize {
    use core::arch::aarch64::{
        vandq_u32, vdupq_n_u32, vld1q_u8, vmaxq_u32, vmaxvq_u32, vreinterpretq_u32_u8, vst1q_u32,
    };
    const { assert!(COUNT == 32 || COUNT == 56) };
    // Index 32 zero-fills the high byte for both one- and two-vector tables.
    const SHUFFLE: [u8; 16] = [0, 1, 2, 32, 3, 4, 5, 32, 6, 7, 8, 32, 9, 10, 11, 32];
    const SECOND: [u8; 16] = [4, 5, 6, 32, 7, 8, 9, 32, 10, 11, 12, 32, 13, 14, 15, 32];
    // SAFETY: both masks have sixteen bytes and each destination holds
    // four words. The cfg guarantees NEON and LE.
    #[allow(unsafe_code)]
    let largest = unsafe {
        let shuffle = vld1q_u8(SHUFFLE.as_ptr());
        let blocks = out.as_chunks_mut::<4>().0;
        let mut decode = |i: usize| {
            let shuffle = if ZIPPED && i % 2 == 1 {
                vld1q_u8(SECOND.as_ptr())
            } else {
                shuffle
            };
            let lanes = vreinterpretq_u32_u8(load(i, shuffle));
            let values = vandq_u32(lanes, vdupq_n_u32(0x7f_ffff));
            vst1q_u32(blocks[i].as_mut_ptr().cast(), values);
            values
        };
        let mut eight = |i: usize| vmaxq_u32(decode(2 * i), decode(2 * i + 1));
        let a = vmaxq_u32(eight(0), eight(1));
        let b = vmaxq_u32(eight(2), eight(3));
        let mut largest = vmaxq_u32(a, b);
        if COUNT == 56 {
            let c = vmaxq_u32(eight(4), eight(5));
            largest = vmaxq_u32(largest, vmaxq_u32(c, eight(6)));
        }
        vmaxvq_u32(largest)
    };
    if largest < super::Q as u32 {
        COUNT
    } else {
        super::compact_uniform(out.as_chunks_mut::<8>().0)
    }
}

#[inline(never)]
fn read_tail(state: &State1600, skip_groups: usize, out: &mut [i32]) -> usize {
    let words = state[..RATE_WORDS].as_chunks::<3>().0;
    read_uniform_coefficients(words[skip_groups..].iter().copied(), out)
}

#[inline]
fn read_rate(state: &State1600, out: &mut [i32]) -> usize {
    #[cfg(all(target_feature = "neon", target_endian = "little"))]
    if let Some(block) = out.first_chunk_mut::<56>() {
        return read_prefix(state, block);
    } else if let Some(prefix) = out.first_chunk_mut::<32>() {
        let count = read_prefix(state, prefix);
        if out.len() == count {
            return count;
        }
        // The first 32 candidates use 12 words. A single rejection
        // leaves one more slot, usually filled by the next candidate.
        let next = (state[12] & 0x7f_ffff) as i32;
        if out.len() == count + 1 && next < super::Q {
            out[count] = next;
            return count + 1;
        }
        return count + read_tail(state, 4, &mut out[count..]);
    }
    read_tail(state, 0, out)
}

/// Keep scheduling, kernel dispatch and permutation counts in agreement.
/// A soft-float ABI cannot use the vector register calling convention.
#[inline]
pub(in super::super) fn has_sha3() -> bool {
    cfg!(not(target_abi = "softfloat")) && std::arch::is_aarch64_feature_detected!("sha3")
}

#[inline]
fn permute<const WIDTH: usize>(states: &mut [State1600; WIDTH]) {
    #[cfg(not(target_abi = "softfloat"))]
    if has_sha3() {
        #[cfg(test)]
        tests::record_calls(WIDTH / 2, WIDTH % 2);
        // SAFETY: the check above establishes the kernel's target feature.
        #[allow(unsafe_code)]
        unsafe {
            keccak_neon::permute_sha3(states);
        }
        return;
    }
    #[cfg(test)]
    tests::record_calls(0, WIDTH);
    Keccak::new().with_f1600(|f| states.iter_mut().for_each(f));
}

// The two 200-byte states stay together in one aligned 512-byte region.
// This avoids crossing a page on every permutation for unlucky caller
// stack offsets. The coefficient buffers are borrowed and need no padding.
#[repr(C, align(512))]
struct RowPair<'a> {
    states: [State1600; 2],
    coefficients: [&'a mut [i32; N]; 2],
}

impl RowPair<'_> {
    #[inline]
    fn run(mut self) {
        finish_pair(&mut self.states, self.coefficients, [0; 2]);
    }
}

/// Complete both streams independently, including arbitrarily many
/// additional squeezes when rejection counts differ between lanes.
#[inline]
fn finish_pair(states: &mut [State1600; 2], out: [&mut [i32; N]; 2], mut filled: [usize; 2]) {
    #[cfg(all(
        not(target_abi = "softfloat"),
        target_feature = "neon",
        target_endian = "little"
    ))]
    if has_sha3() {
        // SAFETY: The runtime check establishes the SHA3 target feature.
        #[allow(unsafe_code)]
        unsafe {
            keccak_neon::sample(states, out, filled);
        }
        return;
    }
    while filled != [N; 2] {
        permute(states);
        for (lane, used) in filled.iter_mut().enumerate() {
            *used += read_rate(&states[lane], &mut out[lane][*used..]);
        }
    }
}

fn matrix_pair_states(prefix: &State1600, first_row: usize, column: usize) -> [State1600; 2] {
    core::array::from_fn(|lane| {
        let mut state = *prefix;
        state[4] |= ((first_row + lane) as u64) << 8 | column as u64;
        state
    })
}

pub(super) fn sample_pair(
    prefix: &State1600,
    first_row: usize,
    column: usize,
    out: &mut [[i32; N]; 2],
) {
    let states = matrix_pair_states(prefix, first_row, column);
    RowPair {
        states,
        coefficients: out.each_mut(),
    }
    .run();
}

// SHAKE256 absorbs 17 words per block. The simultaneous SHAKE128 matrix
// stream has its own rate, capacity, and padding.
type Block = [u8; KEY_RATE];

/// Two independent FIPS 204 ExpandMask streams. Both field widths
/// require five SHAKE256 squeezes and an integral number of output words.
pub(super) fn expand_mask(out: &mut [Poly; 2], gamma1: i32, seed: &[u8; 64], first: u16) {
    let mut states = Zeroizing::new([[0; 25]; 2]);
    let mut bytes = Zeroizing::new([[0; N * 20 / 8]; 2]);
    let len = z_packed_bytes(gamma1);
    for (lane, state) in states.iter_mut().enumerate() {
        // SHAKE256(seed || IntegerToBytes(first + lane, 2)).
        for (word, chunk) in state.iter_mut().zip(seed.as_chunks::<8>().0) {
            *word = u64::from_le_bytes(*chunk);
        }
        state[8] = u64::from(first.wrapping_add(lane as u16)) | (0x1f << 16);
        state[KEY_RATE / 8 - 1] = 1 << 63;
    }
    for start in (0..len).step_by(KEY_RATE) {
        permute(&mut states);
        let end = len.min(start + KEY_RATE);
        for (dest, state) in bytes.iter_mut().zip(states.iter()) {
            for (dst, word) in dest[start..end]
                .as_chunks_mut::<8>()
                .0
                .iter_mut()
                .zip(state)
            {
                *dst = word.to_le_bytes();
            }
        }
    }
    for (poly, encoded) in out.iter_mut().zip(bytes.iter()) {
        unpack_z_into(&encoded[..len], gamma1, poly);
    }
}

/// Stage only the blocks crossing the ML-DSA prefix and the final padding.
/// tr is already in the first eight lanes. The longest allowed context
/// occupies three blocks together with tr and the two domain bytes.
fn message_blocks<'a>(
    context: &[u8],
    message: &'a [u8],
    prefix: &'a mut [u8],
    last: &'a mut Block,
) -> HashBlocks<'a> {
    let length = u8::try_from(context.len()).expect("validated context");
    let start = 66 + context.len();
    let end = start.next_multiple_of(KEY_RATE);
    let take = message.len().min(end - start);
    prefix[..65].fill(0);
    prefix[65] = length;
    prefix[66..start].copy_from_slice(context);
    prefix[start..start + take].copy_from_slice(&message[..take]);
    let (full, tail) = message[take..].as_chunks::<KEY_RATE>();
    let padding = if start + take < end {
        prefix[start + take..end].fill(0);
        prefix[start + take] = 0x1f;
        prefix[end - 1] |= 0x80;
        None
    } else {
        *last = padded_tail(tail);
        Some(&*last)
    };
    HashBlocks {
        head: prefix[..end].as_chunks::<KEY_RATE>().0,
        full,
        last: padding,
        ..HashBlocks::default()
    }
}

fn padded_tail(tail: &[u8]) -> Block {
    let mut block = [0; KEY_RATE];
    block[..tail.len()].copy_from_slice(tail);
    block[tail.len()] = 0x1f;
    block[KEY_RATE - 1] |= 0x80;
    block
}

#[inline]
fn absorb(state: &mut State1600, block: &Block) {
    for (word, bytes) in state.iter_mut().zip(block.as_chunks::<8>().0) {
        *word ^= u64::from_le_bytes(*bytes);
    }
}

fn digest(state: &State1600) -> [u8; 64] {
    let mut out = [0; 64];
    for (dst, word) in out.as_chunks_mut::<8>().0.iter_mut().zip(state) {
        *dst = word.to_le_bytes();
    }
    out
}

/// Absorb the same number of complete SHAKE256 blocks per stream.
/// The caller supplies the padding separately for each stream.
fn absorb_full<const WIDTH: usize>(states: &mut [State1600; WIDTH], blocks: [&[Block]; WIDTH]) {
    const { assert!(WIDTH == 1 || WIDTH == 2) };
    let count = blocks[0].len();
    assert_eq!(count, blocks[WIDTH - 1].len());
    #[cfg(not(target_abi = "softfloat"))]
    if count >= 2 && has_sha3() {
        #[cfg(test)]
        tests::record_calls(count * (WIDTH / 2), count * (WIDTH % 2));
        // SAFETY: has_sha3 checks the target feature before calling the kernel.
        #[allow(unsafe_code)]
        unsafe {
            keccak_neon::absorb_sha3(states, blocks);
        }
        return;
    }
    for i in 0..count {
        for (state, input) in states.iter_mut().zip(blocks) {
            absorb(state, &input[i]);
        }
        permute(states);
    }
}

/// Finish two independent SHAKE256 inputs with the same padded block count.
/// Each lane has its own suffix and padding even when the tails differ.
fn absorb_pair(states: &mut [State1600; 2], inputs: [&[u8]; 2]) {
    let [(a, tail_a), (b, tail_b)] = inputs.map(|x| x.as_chunks::<KEY_RATE>());
    absorb_full(states, [a, b]);
    absorb(&mut states[0], &padded_tail(tail_a));
    absorb(&mut states[1], &padded_tail(tail_b));
    permute(states);
}

fn pair_states(inputs: [&[u8]; 2]) -> [State1600; 2] {
    let mut states = [[0; 25]; 2];
    absorb_pair(&mut states, inputs);
    states
}

/// Both lanes either hash their own public key or start at its prepared digest.
pub(in super::super) enum KeyHashes<'a> {
    Encoded([&'a [u8]; 2]),
    Prepared([&'a [u8; 64]; 2]),
}

/// The two independent SHAKE256 chains retain tr and mu in the first
/// eight words at each transition. Pending blocks borrow their message.
pub(in super::super) struct MessagePair<'a> {
    states: [State1600; 2],
    pending: [HashBlocks<'a>; 2],
}

impl<'a> MessagePair<'a> {
    /// Only the first and last block of each message need staging.
    /// Process one head per lane before either matrix. A malformed response
    /// can never force an unbounded message hash during row expansion.
    pub(in super::super) fn new(
        keys: KeyHashes<'_>,
        messages: [&'a [u8]; 2],
        buffers: &'a mut [Block; 4],
    ) -> Self {
        let mut states = [[0; 25]; 2];
        match keys {
            KeyHashes::Encoded(keys) => absorb_pair(&mut states, keys),
            KeyHashes::Prepared(digests) => {
                for (state, tr) in states.iter_mut().zip(digests) {
                    for (word, bytes) in state.iter_mut().zip(tr.as_chunks::<8>().0) {
                        *word = u64::from_le_bytes(*bytes);
                    }
                }
            }
        }
        let [left_head, right_head, left_tail, right_tail] = buffers;
        let mut left = message_blocks(&[], messages[0], left_head, left_tail);
        let mut right = message_blocks(&[], messages[1], right_head, right_tail);
        for state in &mut states {
            state[8..].fill(0);
        }
        // The empty context always takes one head block. It includes the
        // padding for a short message.
        left.absorb_next(&mut states[0]);
        right.absorb_next(&mut states[1]);
        permute(&mut states);

        Self {
            states,
            pending: [left, right],
        }
    }

    /// Pair each SampleInBall squeeze with a different block of the
    /// longer message if at least two excess blocks are available.
    /// Otherwise the challenges share one call with each other.
    pub(in super::super) fn challenges(&mut self, inputs: [&[u8]; 2], tau: usize) -> [Poly; 2] {
        let [a, b] = self.pending.each_ref().map(HashBlocks::len);
        if a.abs_diff(b) < 2 {
            return challenges(inputs, tau);
        }
        let lane = usize::from(b > a);
        inputs.map(|input| {
            let mut work = [self.states[lane], [0; 25]];
            // If this consumes the padding, keep the digest until finish()
            // clears the capacity and starts the commitment transcript.
            self.pending[lane].absorb_next(&mut work[0]);
            // A challenge seed is at most 64 bytes and fits one SHAKE256 block.
            absorb(&mut work[1], &padded_tail(input));
            permute(&mut work);
            self.states[lane] = work[0];
            challenge_from_state(work[1], tau)
        })
    }

    /// For d remaining excess message blocks, partner the largest even prefix with
    /// matrix squeezes. Each matrix supplies P = 5KL partners and each two
    /// partners save a permutation. The two matrices save min(P, floor(d/2))
    /// calls without retaining another response vector or either matrix.
    pub(in super::super) fn verification_rows<const K: usize, const L: usize>(
        &mut self,
        rho: &[u8; 32],
        mut consume: impl FnMut(usize, &[[i32; N]; L]),
    ) {
        let [a, b] = self.pending.each_ref().map(HashBlocks::len);
        let lane = usize::from(b > a);
        let count = (a.abs_diff(b) & !1).min(K * L * MIN_SQUEEZES);
        let pending = &mut self.pending[lane];
        // Absorb the longer lane's padding here only if the shorter lane
        // finished in its head and all remaining blocks fit. A reset after
        // this padding preserves mu in the eight words used by finish().
        let full = pending
            .full
            .split_off(..count.min(pending.full.len()))
            .expect("prefix fits");
        let last = if count > full.len() {
            pending.last.take()
        } else {
            None
        };
        let mut excess = HashBlocks {
            full,
            last,
            ..HashBlocks::default()
        };
        let prefix = matrix_prefix(rho);
        #[cfg(all(
            target_os = "macos",
            target_endian = "little",
            target_feature = "neon",
            target_pointer_width = "64",
            not(target_abi = "softfloat")
        ))]
        if count == 0 && has_sha3() {
            let mut scratch = [[0; N]; 9];
            for row in 0..K {
                consume(row, grouped_row::<L>(&prefix, 0..K, row, &mut scratch));
            }
            return;
        }
        let mut columns = [[0; N]; K];
        for row in 0..K {
            let entries =
                expand_row::<K, L>(&prefix, row, &mut columns, false, |states, coefficients| {
                    scheduled_pair(
                        &mut self.states[lane],
                        &mut excess,
                        &mut &[][..],
                        states,
                        coefficients.each_mut(),
                    );
                });
            consume(row, entries);
        }
        debug_assert_eq!(excess.len(), 0);
    }

    /// Complete both mu digests and bind each to its own packed rows.
    pub(in super::super) fn finish(&mut self, transcripts: [&[u8]; 2]) -> [[u8; 64]; 2] {
        let Self {
            states,
            pending: [left, right],
        } = self;
        let common = left.full.len().min(right.full.len());
        if common != 0 {
            let a = left.full.split_off(..common).expect("common prefix");
            let b = right.full.split_off(..common).expect("common prefix");
            absorb_full(states, [a, b]);
        }
        // One side may pair its padding with the other's next whole block.
        if left.len() != 0 && right.len() != 0 {
            left.absorb_next(&mut states[0]);
            right.absorb_next(&mut states[1]);
            permute(states);
        }
        // Only the longer message can have blocks left. Padding always
        // belongs to its own lane, including at exact rate boundaries.
        left.finish(&mut states[0]);
        right.finish(&mut states[1]);
        for (state, transcript) in states.iter_mut().zip(transcripts) {
            debug_assert_eq!(&transcript[..64], &[0; 64]);
            state[8..].fill(0);
        }
        absorb_pair(states, transcripts);
        states.each_ref().map(digest)
    }
}

/// SampleInBall uses independent squeezes after the shared first permutation.
fn challenges(inputs: [&[u8]; 2], tau: usize) -> [Poly; 2] {
    pair_states(inputs).map(|state| challenge_from_state(state, tau))
}

fn challenge_from_state(mut state: State1600, tau: usize) -> Poly {
    let mut first = true;
    super::challenge_from_blocks(tau, |block| {
        if !first {
            permute(core::array::from_mut(&mut state));
        }
        first = false;
        for (dst, word) in block.as_chunks_mut::<8>().0.iter_mut().zip(&state) {
            *dst = word.to_le_bytes();
        }
    })
}

/// Pending SHAKE256 blocks for tr and mu. The final block of either
/// digest may share a matrix pair with the start of the next input.
#[derive(Default)]
struct HashBlocks<'a> {
    key: &'a [Block],
    key_last: Option<&'a Block>,
    head: &'a [Block],
    full: &'a [Block],
    last: Option<&'a Block>,
}

impl<'a> HashBlocks<'a> {
    /// Borrow a complete matrix stream's worth of blocks from a single
    /// contiguous input. A padding block or digest handoff must go through
    /// absorb_next instead.
    #[cfg(not(target_abi = "softfloat"))]
    fn take_full_run(&mut self) -> Option<&'a [Block; MIN_SQUEEZES]> {
        let input = if !self.key.is_empty() {
            &mut self.key
        } else if self.key_last.is_none() && self.head.is_empty() {
            &mut self.full
        } else {
            return None;
        };
        let (run, rest) = input.split_first_chunk()?;
        *input = rest;
        Some(run)
    }

    fn len(&self) -> usize {
        self.key.len()
            + usize::from(self.key_last.is_some())
            + self.head.len()
            + self.full.len()
            + usize::from(self.last.is_some())
    }

    /// Finish the last pending digest. No sponge transition remains.
    fn finish(&mut self, hash: &mut State1600) {
        debug_assert!(self.key.is_empty() && self.key_last.is_none());
        let state = core::array::from_mut(hash);
        absorb_full(state, [core::mem::take(&mut self.head)]);
        absorb_full(state, [core::mem::take(&mut self.full)]);
        if let Some(last) = self.last.take() {
            absorb(&mut state[0], last);
            permute(state);
        }
    }

    /// Signal a sponge reset after the permutation of a final padded block.
    /// Short messages include their padding in the prefix itself.
    fn absorb_next(&mut self, state: &mut State1600) -> bool {
        let (block, last) = if let Some((block, rest)) = self.key.split_first() {
            self.key = rest;
            (block, false)
        } else if let Some(last) = self.key_last.take() {
            (last, true)
        } else if let Some((block, rest)) = self.head.split_first() {
            self.head = rest;
            (block, rest.is_empty() && self.last.is_none())
        } else if let Some((block, rest)) = self.full.split_first() {
            self.full = rest;
            (block, false)
        } else {
            (
                self.last.take().expect("scheduled a pending hash block"),
                true,
            )
        };
        absorb(state, block);
        last
    }
}

/// Advance the key, message and commitment in order. Each of the two
/// matrix streams can supply MIN_SQUEEZES partners without a refill.
/// An even prefix balances the streams up to any extra rejection squeezes.
#[inline]
fn scheduled_pair(
    hash: &mut State1600,
    blocks: &mut HashBlocks<'_>,
    ready: &mut &[Block],
    mut states: [State1600; 2],
    out: [&mut [i32; N]; 2],
) {
    let per_lane = ((blocks.len() + ready.len()) / 2).min(MIN_SQUEEZES);
    if per_lane == 0 {
        // Both matrix sponges are already adjacent. Reuse their storage
        // instead of moving them into another aligned pair.
        finish_pair(&mut states, out, [0; 2]);
        return;
    }
    let mut filled = [0; 2];
    let mut work = [*hash, states[0]];
    for (lane, used) in filled.iter_mut().enumerate() {
        work[1] = states[lane];
        #[cfg(not(target_abi = "softfloat"))]
        if per_lane == MIN_SQUEEZES
            && has_sha3()
            && let Some(run) = blocks.take_full_run()
        {
            #[cfg(test)]
            tests::record_calls(MIN_SQUEEZES, 0);
            // SAFETY: the dispatch check establishes the SHA3 target feature.
            #[allow(unsafe_code)]
            unsafe {
                *used = keccak_neon::absorb_and_sample(&mut work, run, out[lane]);
            }
            states[lane] = work[1];
            continue;
        }
        for _ in 0..per_lane {
            let restart = if blocks.len() != 0 {
                blocks.absorb_next(&mut work[0])
            } else {
                let block = ready.split_off_first().expect("scheduled commitment block");
                absorb(&mut work[0], block);
                false
            };
            permute(&mut work);
            if restart {
                // tr and mu are each the first 64 bytes of the next
                // input. XOR a zero prefix into those eight lanes.
                work[0][8..].fill(0);
            }
            *used += read_rate(&work[1], &mut out[lane][*used..]);
        }
        states[lane] = work[1];
    }
    *hash = work[0];
    finish_pair(&mut states, out, filled);
}

/// Expand one complete verification row. On odd rows the final entry may
/// already be in the last slot from the preceding call.
#[inline]
fn expand_row<'a, const K: usize, const L: usize>(
    prefix: &State1600,
    row: usize,
    columns: &'a mut [[i32; N]; K],
    independent: bool,
    mut sample: impl FnMut([State1600; 2], &mut [[i32; N]; 2]),
) -> &'a [[i32; N]; L] {
    const { assert!(matches!((K, L), (4, 4) | (6, 5) | (8, 7))) };
    // For odd L, sample (row,L-1) and (row+1,L-1) together.
    // The latter stays in slot L. Sliding the next row right one slot
    // makes it the final column again, without copying the polynomial.
    let offset = row % 2 * (K - L);
    let active = &mut columns[offset..K - offset];
    let nonce = |col| {
        if col == L {
            ((row + 1) << 8) | (L - 1)
        } else {
            (row << 8) | col
        }
    };
    // Only replace three *independent* pairs. If a SHAKE256 stream
    // needs a partner, retain all the existing two-lane opportunities.
    #[cfg(all(
        target_os = "macos",
        target_endian = "little",
        target_feature = "neon",
        target_pointer_width = "64",
        not(target_abi = "softfloat")
    ))]
    let active = if independent && active.len() >= 6 && has_sha3() {
        let (six, rest) = active.split_first_chunk_mut::<6>().expect("six columns");
        let nonces: [u64; 6] = core::array::from_fn(|i| nonce(i) as u64);
        // SAFETY: the runtime check establishes SHA3 support.
        #[allow(unsafe_code)]
        unsafe {
            keccak_neon::triple::sample(prefix, &nonces, six)
        };
        rest
    } else {
        active
    };
    #[cfg(not(all(
        target_os = "macos",
        target_endian = "little",
        target_feature = "neon",
        target_pointer_width = "64",
        not(target_abi = "softfloat")
    )))]
    let _ = independent;
    let base = K - 2 * offset - active.len();
    for (index, coefficients) in active.as_chunks_mut::<2>().0.iter_mut().enumerate() {
        let col = base + 2 * index;
        let first = nonce(col);
        let second = nonce(col + 1);
        let states = [first, second].map(|nonce| {
            let mut state = *prefix;
            state[4] |= nonce as u64;
            state
        });
        sample(states, coefficients);
    }
    columns[offset..]
        .first_chunk::<L>()
        .expect("one complete row")
}

/// Prepare A and tr together. The padded public key has 10, 15 or 20
/// blocks. Pair its largest even prefix with as many matrix squeezes,
/// leaving just the padding block on its own for ML-DSA-65.
pub(in super::super) fn prepare_matrix<const K: usize, const L: usize>(
    rho: &[u8; 32],
    key: &[u8],
    matrix: &mut [super::PolyVec<L>; K],
) -> [u8; 64] {
    const { assert!(K.is_multiple_of(2)) };
    let prefix = matrix_prefix(rho);
    let mut hash = [0; 25];
    let (full, tail) = key.as_chunks::<KEY_RATE>();
    let padding = padded_tail(tail);
    let mut blocks = HashBlocks {
        full,
        last: Some(&padding),
        ..HashBlocks::default()
    };
    for (index, rows) in matrix.as_chunks_mut::<2>().0.iter_mut().enumerate() {
        for column in 0..L {
            let states = matrix_pair_states(&prefix, 2 * index, column);
            let out = rows.each_mut().map(|row| &mut row.polys[column].coeffs);
            scheduled_pair(&mut hash, &mut blocks, &mut &[][..], states, out);
        }
    }
    blocks.finish(&mut hash);
    digest(&hash)
}

/// SHAKE256(pk) after absorbing one full, unpadded block.
pub(in super::super) struct KeyHash<'a> {
    state: State1600,
    rest: &'a [u8],
    #[cfg(all(
        target_os = "macos",
        target_endian = "little",
        target_feature = "neon",
        target_pointer_width = "64",
        not(target_abi = "softfloat")
    ))]
    early_columns: Option<[State1600; 3]>,
}

/// The first public-key block and SampleInBall are independent. The latter
/// fits in a single padded block and can squeeze again on its own if needed.
/// Supply rho for a short ML-DSA-87 call to start three columns of row six as well.
pub(in super::super) fn start_key_hash<'a>(
    key: &'a [u8],
    challenge: &[u8],
    tau: usize,
    _early_87: Option<&[u8; 32]>,
) -> (KeyHash<'a>, Poly) {
    let (block, rest) = key.split_first_chunk().expect("validated public key");
    #[cfg(all(
        target_os = "macos",
        target_endian = "little",
        target_feature = "neon",
        target_pointer_width = "64",
        not(target_abi = "softfloat")
    ))]
    if let Some(rho) = _early_87
        && has_sha3()
    {
        let mut states = [[0; 25]; 2];
        absorb(&mut states[0], block);
        absorb(&mut states[1], &padded_tail(challenge));
        let prefix = matrix_prefix(rho);
        // SAFETY: the runtime check establishes SHA3 support.
        #[allow(unsafe_code)]
        let early_columns = unsafe { keccak_neon::five::open(&prefix, &mut states) };
        let [state, sampled] = states;
        return (
            KeyHash {
                state,
                rest,
                early_columns: Some(early_columns),
            },
            challenge_from_state(sampled, tau),
        );
    }
    let (state, poly) = start_pair(block, challenge, tau);
    (
        KeyHash {
            state,
            rest,
            #[cfg(all(
                target_os = "macos",
                target_endian = "little",
                target_feature = "neon",
                target_pointer_width = "64",
                not(target_abi = "softfloat")
            ))]
            early_columns: None,
        },
        poly,
    )
}

/// With a prepared key, tr is already known. Pair the challenge with
/// the first block of the message representative instead.
pub(in super::super) fn prepared_message(
    tr: &[u8; 64],
    context: &[u8],
    message: &[u8],
    challenge: &[u8],
    tau: usize,
) -> ([u8; 64], Poly) {
    let mut head = [0; 3 * KEY_RATE];
    let mut last = [0; KEY_RATE];
    let mut mu = message_blocks(context, message, &mut head, &mut last);
    let (block, rest) = mu.head.split_first().expect("message prefix");
    mu.head = rest;
    let mut first = *block;
    first[..64].copy_from_slice(tr);
    let (mut hash, poly) = start_pair(&first, challenge, tau);
    mu.finish(&mut hash);
    (digest(&hash), poly)
}

fn start_pair(first: &Block, challenge: &[u8], tau: usize) -> (State1600, Poly) {
    let mut states = [[0; 25]; 2];
    absorb(&mut states[0], first);
    absorb(&mut states[1], &padded_tail(challenge));
    permute(&mut states);
    let [state, challenge] = states;
    (state, challenge_from_state(challenge, tau))
}

/// Consume the longest multiple of three in this row and precompute
/// the remaining one or two columns across adjacent rows. Placing the
/// saved columns in row-major order lets us slide the next row over the
/// previous row's tail, so no coefficient ever has to move.
#[cfg(all(
    target_os = "macos",
    target_endian = "little",
    target_feature = "neon",
    target_pointer_width = "64",
    not(target_abi = "softfloat")
))]
#[inline]
fn grouped_row<'a, const L: usize>(
    prefix: &State1600,
    rows: core::ops::Range<usize>,
    row: usize,
    scratch: &'a mut [[i32; N]; 9],
) -> &'a [[i32; N]; L] {
    const { assert!(matches!(L, 4 | 5 | 7)) };
    assert!(has_sha3());
    let head = L / 3 * 3;
    let tail = L - head;
    // ML-DSA-44 has four trailing entries (two pairs). Six rows
    // divide exactly into triples. Eight rows end with one pair.
    let group = if L == 4 { 2 } else { 3 };
    let offset = (row - rows.start) % group * tail;
    let sample = |nonces: &[u64], out: &mut [[i32; N]]| {
        // SAFETY: the feature check above covers both calls.
        #[allow(unsafe_code)]
        unsafe {
            keccak_neon::triple::sample(prefix, nonces, out)
        }
    };
    if offset == 0 {
        let n = group.min(rows.end - row) * tail;
        if n == 2 {
            debug_assert_eq!(tail, 1);
            sample_pair(
                prefix,
                row,
                head,
                scratch[head..].first_chunk_mut().expect("two tail entries"),
            );
        } else {
            let mut nonces = [0; 6];
            for (i, nonce) in nonces[..n].iter_mut().enumerate() {
                *nonce = (((row + i / tail) << 8) | (head + i % tail)) as u64;
            }
            sample(&nonces[..n], &mut scratch[head..head + n]);
        }
    }
    let nonces: [u64; 6] = core::array::from_fn(|col| ((row << 8) | col) as u64);
    sample(&nonces[..head], &mut scratch[offset..offset + head]);
    scratch[offset..].first_chunk().expect("one complete row")
}

/// For short ML-DSA-44 and -65, the K trailing matrix entries supply
/// K/2 pairs for exactly 10 or 15 outstanding blocks through mu. For
/// L = 3 + b, store b columns from each of the first K/b rows in slots
/// 3..3+K. Row r's first three entries can overwrite the consumed tail
/// slots, giving a contiguous row at b*r without copying a polynomial.
#[cfg(all(
    target_os = "macos",
    target_endian = "little",
    target_feature = "neon",
    target_pointer_width = "64",
    not(target_abi = "softfloat")
))]
fn short_rows_small<const K: usize, const L: usize>(
    prefix: &State1600,
    hash: &mut State1600,
    mu: &mut HashBlocks<'_>,
    row_bytes: usize,
    transcript: &mut [u8],
    mut pack: impl FnMut(usize, &[[i32; N]; L], &mut [u8]),
) -> usize {
    debug_assert!(matches!((K, L), (4, 4) | (6, 5)));
    let mut scratch = [[0; N]; 9];
    let pairs: &[[u64; 2]] = if K == 4 {
        &[[3, 0x103], [0x203, 0x303]]
    } else {
        &[[3, 4], [0x103, 0x104], [0x203, 0x204]]
    };
    let tail = L - 3;
    let rows = K / tail;
    assert!(has_sha3());
    // SAFETY: the runtime check establishes SHA3 support.
    #[allow(unsafe_code)]
    unsafe {
        keccak_neon::triple::sample_with_message(prefix, hash, mu, pairs, &mut scratch[3..3 + K]);
    }
    for i in 0..K - 1 {
        let at = 64 + i * row_bytes;
        let row = if i < rows {
            let offset = i * tail;
            let nonce = (i << 8) as u64;
            // SAFETY: the SHA3 check above covers every row.
            #[allow(unsafe_code)]
            unsafe {
                keccak_neon::triple::sample(
                    prefix,
                    &[nonce, nonce | 1, nonce | 2],
                    &mut scratch[offset..offset + 3],
                );
            }
            scratch[offset..].first_chunk().expect("one complete row")
        } else {
            // The second group of three ML-DSA-65 rows has six more
            // trailing entries. grouped_row samples them in two triples.
            grouped_row::<L>(prefix, rows..K, i, &mut scratch)
        };
        pack(i, row, &mut transcript[at..at + row_bytes]);
    }
    let end = 64 + (K - 1) * row_bytes;
    let ready = transcript[..end].as_chunks::<KEY_RATE>().0;
    let last = &mut scratch[K - tail..];
    // SAFETY: the same runtime check covers the last three streams.
    #[allow(unsafe_code)]
    unsafe {
        keccak_neon::triple::last_three(
            prefix,
            hash,
            K - 1,
            ready,
            last.first_chunk_mut().expect("three remaining entries"),
        );
    }
    let absorbed = ready.len() * KEY_RATE;
    pack(
        K - 1,
        last.first_chunk().expect("last row"),
        &mut transcript[end..end + row_bytes],
    );
    absorbed
}

// The eighth entry is the last column of the next row.
#[cfg(all(
    target_os = "macos",
    target_endian = "little",
    target_feature = "neon",
    target_pointer_width = "64",
    not(target_abi = "softfloat")
))]
const FIRST_87: [[u64; 2]; 4] = [[0, 1], [2, 3], [4, 5], [6, 0x106]];

/// The short schedule gives four matrix streams to each hash block.
/// Longer messages leave 48 entries for independent triples.
/// Return the number of commitment bytes already absorbed.
#[cfg(all(
    target_os = "macos",
    target_endian = "little",
    target_feature = "neon",
    target_pointer_width = "64",
    not(target_abi = "softfloat")
))]
#[inline]
fn short_rows_87<const L: usize>(
    prefix: &State1600,
    hash: &mut State1600,
    mu: &mut HashBlocks<'_>,
    early_columns: Option<&[State1600; 3]>,
    transcript: &mut [u8],
    take_suffix: impl FnMut(&mut [u8]) -> bool,
    mut pack_row: impl FnMut(usize, &[[i32; N]; L], &mut [u8]),
) -> usize {
    debug_assert_eq!(L, 7);
    let row_bytes = N / 2;
    assert!(has_sha3());
    let mut scratch = [[0; N]; 11];
    if let Some(early_columns) = early_columns {
        // SAFETY: the runtime check above establishes SHA3 support.
        #[allow(unsafe_code)]
        return unsafe {
            keccak_neon::five::rows::<L>(
                prefix,
                hash,
                mu,
                early_columns,
                &mut scratch,
                transcript,
                take_suffix,
                pack_row,
            )
        };
    }
    let scratch = scratch.first_chunk_mut::<9>().unwrap();
    let mut absorbed = 0;
    let sample = |nonces: &[u64], out: &mut [[i32; N]]| {
        // SAFETY: the check above establishes SHA3 support.
        #[allow(unsafe_code)]
        unsafe {
            keccak_neon::triple::sample(prefix, nonces, out)
        }
    };
    for row in 0..8 {
        let at = 64 + row * row_bytes;
        let nonce = |col: usize| ((row << 8) | col) as u64;
        let entries = if row == 0 || row == 7 {
            let available = transcript[..at].as_chunks::<KEY_RATE>().0;
            let mut ready = available;
            for (i, pair) in scratch[..4].as_chunks_mut::<2>().0.iter_mut().enumerate() {
                let states = [0, 1].map(|lane| {
                    let mut state = *prefix;
                    state[4] |= nonce(2 * i + lane);
                    state
                });
                scheduled_pair(hash, mu, &mut ready, states, pair.each_mut());
            }
            absorbed = (available.len() - ready.len()) * KEY_RATE;
            sample(&[nonce(4), nonce(5), nonce(6)], &mut scratch[4..7]);
            &scratch[..7]
        } else {
            &grouped_row::<L>(prefix, 1..7, row, scratch)[..]
        };
        pack_row(
            row,
            entries.first_chunk::<L>().expect("one complete row"),
            &mut transcript[at..at + row_bytes],
        );
    }
    debug_assert_eq!(mu.len(), 0);
    absorbed
}

/// Expand one row at a time, deferring commitment absorption until the
/// final row. With odd L the final column can span multiple rows.
pub(in super::super) fn commitment<const K: usize, const L: usize>(
    rho: &[u8; 32],
    key: KeyHash<'_>,
    row_bytes: usize,
    context: &[u8],
    message: &[u8],
    take_suffix: impl FnMut(&mut [u8]) -> bool,
    pack_row: impl FnMut(usize, &[[i32; N]; L], &mut [u8]),
) -> [u8; 64] {
    with_commitment::<K, L, _>(
        rho,
        key,
        row_bytes,
        context,
        message,
        take_suffix,
        pack_row,
        |mut hash, blocks| {
            absorb_full(core::array::from_mut(&mut hash), [blocks]);
            digest(&hash)
        },
    )
}

/// The remaining padded SHAKE256 blocks after a short one-shot equation.
/// Keep the entire sponge, including the capacity. On the two-lane path
/// the last matrix row leaves 3, 2 or 3 blocks. The wider schedules
/// never leave more. A new schedule can absorb any longer prefix here.
#[cfg(feature = "rayon")]
pub(in crate::mldsa) struct CommitmentTail<'a> {
    pub(in crate::mldsa) expected: &'a [u8],
    state: State1600,
    blocks: [Block; 3],
    count: usize,
}

#[cfg(feature = "rayon")]
impl<'a> CommitmentTail<'a> {
    pub(in crate::mldsa) fn new<const K: usize, const L: usize>(
        expected: &'a [u8],
        rho: &[u8; 32],
        key: KeyHash<'_>,
        row_bytes: usize,
        message: &[u8],
        pack: impl FnMut(usize, &[[i32; N]; L], &mut [u8]),
    ) -> Self {
        with_commitment::<K, L, _>(
            rho,
            key,
            row_bytes,
            &[],
            message,
            |_| false,
            pack,
            |mut state, rest| {
                let mut blocks = [[0; KEY_RATE]; 3];
                let (prefix, last) = rest.split_at(rest.len().saturating_sub(blocks.len()));
                if !prefix.is_empty() {
                    absorb_full(core::array::from_mut(&mut state), [prefix]);
                }
                blocks[..last.len()].copy_from_slice(last);
                Self {
                    expected,
                    state,
                    blocks,
                    count: last.len(),
                }
            },
        )
    }

    /// Each lane starts at its own commitment prefix and consumes its
    /// own output bytes. The two sponges only share SIMD instructions.
    pub(in crate::mldsa) fn finish<const W: usize>(input: [&Self; W]) -> [[u8; 64]; W] {
        let mut states = input.map(|i| i.state);
        absorb_full(&mut states, input.map(|i| &i.blocks[..i.count]));
        states.each_ref().map(digest)
    }
}

fn with_commitment<const K: usize, const L: usize, T>(
    rho: &[u8; 32],
    key: KeyHash<'_>,
    row_bytes: usize,
    context: &[u8],
    message: &[u8],
    mut take_suffix: impl FnMut(&mut [u8]) -> bool,
    mut pack_row: impl FnMut(usize, &[[i32; N]; L], &mut [u8]),
    finish: impl FnOnce(State1600, &[Block]) -> T,
) -> T {
    let prefix = matrix_prefix(rho);
    let mut hash = key.state;
    // Include SHAKE padding in the same buffer so the sequential suffix
    // runs through absorb_full without spilling the state for a tail.
    // ML-DSA-87 fills exactly eight blocks before its padding block.
    let mut transcript = [0u8; 64 + 1024 + KEY_RATE];
    let bytes = 64 + K * row_bytes;
    let limit = (bytes / KEY_RATE + 1) * KEY_RATE;
    let transcript = &mut transcript[..limit];
    transcript[bytes] = 0x1f;
    transcript[limit - 1] |= 0x80;
    let (full, tail) = key.rest.as_chunks::<KEY_RATE>();
    let key_padding = padded_tail(tail);
    let mut head = [0; 3 * KEY_RATE];
    let mut last = [0; KEY_RATE];
    // Both digest prefixes are zero in memory. The corresponding 64
    // bytes of tr and mu stay in the sponge at each transition.
    let mut mu = message_blocks(context, message, &mut head, &mut last);
    mu.key = full;
    mu.key_last = Some(&key_padding);
    // With 20 pending blocks, the five-state schedule overlaps the
    // entire key and message remainder plus seven commitment blocks.
    // Otherwise ML-DSA-87 can reserve four entries at each end of the matrix
    // for the dependent transcript. The first four take 20 blocks.
    // The last four take the largest even prefix of the remaining
    // blocks, including seven ready commitment blocks. Up to 34
    // pending blocks fit because the last odd block can wait.
    // (34 + 7) rounded down to an even number is 8 × 5.
    #[cfg(all(
        target_os = "macos",
        target_endian = "little",
        target_feature = "neon",
        target_pointer_width = "64",
        not(target_abi = "softfloat")
    ))]
    if has_sha3()
        && ((K < 8 && mu.len() == K / 2 * MIN_SQUEEZES)
            || (K == 8 && L == 7 && (mu.len() + 7) / 2 <= 4 * MIN_SQUEEZES))
    {
        let absorbed = if K == 8 {
            short_rows_87::<L>(
                &prefix,
                &mut hash,
                &mut mu,
                key.early_columns.as_ref(),
                transcript,
                take_suffix,
                pack_row,
            )
        } else {
            short_rows_small::<K, L>(&prefix, &mut hash, &mut mu, row_bytes, transcript, pack_row)
        };
        return finish(hash, transcript[absorbed..].as_chunks::<KEY_RATE>().0);
    }
    let mut columns = [[0; N]; K];
    // The last row provides at least 20 matrix squeezes. At most seven
    // commitment blocks are ready before that row. Either the key and
    // message use all earlier partners or they leave at most one pending
    // hash block. In either case, delaying all ready commitment blocks
    // until the last row preserves the maximum even overlap.
    for row in 0..(K - 1) {
        let end = 64 + row * row_bytes;
        if K == 8
            && matches!(row, 4 | 6)
            && mu.len() == 0
            && take_suffix(&mut transcript[end..bytes])
        {
            return finish(hash, transcript.as_chunks::<KEY_RATE>().0);
        }
        // Only ML-DSA-87 has six free columns on consecutive rows.
        let entries = if mu.len() > 1 {
            expand_row::<K, L>(&prefix, row, &mut columns, false, |states, out| {
                scheduled_pair(&mut hash, &mut mu, &mut &[][..], states, out.each_mut())
            })
        } else {
            expand_row::<K, L>(&prefix, row, &mut columns, K == 8, |mut states, out| {
                finish_pair(&mut states, out.each_mut(), [0; 2])
            })
        };
        pack_row(row, entries, &mut transcript[end..end + row_bytes]);
    }
    let end = 64 + (K - 1) * row_bytes;
    let available = transcript[..end].as_chunks::<KEY_RATE>().0;
    let mut ready = available;
    let entries = expand_row::<K, L>(&prefix, K - 1, &mut columns, false, |states, out| {
        scheduled_pair(&mut hash, &mut mu, &mut ready, states, out.each_mut())
    });
    let absorbed = (available.len() - ready.len()) * KEY_RATE;
    pack_row(K - 1, entries, &mut transcript[end..end + row_bytes]);
    if mu.len() != 0 {
        // A long message can outlast every available matrix stream.
        mu.finish(&mut hash);
        hash[8..].fill(0);
    }
    finish(hash, transcript[absorbed..].as_chunks::<KEY_RATE>().0)
}

/// Absorb a ready prefix of the commitment without padding. Only complete
/// SHAKE256 blocks can be detached from the remaining transcript.
pub(in crate::mldsa) fn start_commitment(input: &[u8]) -> State1600 {
    let (blocks, tail) = input.as_chunks::<KEY_RATE>();
    assert!(
        tail.is_empty(),
        "commitment prefix must contain whole blocks"
    );
    let mut hash = [0; 25];
    absorb_full(core::array::from_mut(&mut hash), [blocks]);
    hash
}

pub(in super::super) fn finish_commitment(mut hash: State1600, input: &[u8]) -> [u8; 64] {
    let (full, tail) = input.as_chunks::<KEY_RATE>();
    absorb_full(core::array::from_mut(&mut hash), [full]);
    absorb(&mut hash, &padded_tail(tail));
    permute(core::array::from_mut(&mut hash));
    digest(&hash)
}

/// Expand both rows before consulting the response. On Apple silicon,
/// expand the first five columns of each row together, then pair columns
/// 5 and 6 across rows. Elsewhere pair all seven columns across rows.
pub(in crate::mldsa) fn expand_pair_87(rho: &[u8; 32], pair: usize, rows: &mut [[[i32; N]; 7]; 2]) {
    debug_assert!(pair < 4);
    let prefix = matrix_prefix(rho);
    let columns = 0..7;
    #[cfg(all(
        target_os = "macos",
        target_endian = "little",
        target_feature = "neon",
        target_pointer_width = "64",
        not(target_abi = "softfloat")
    ))]
    let columns = if has_sha3() {
        for (lane, row) in rows.iter_mut().enumerate() {
            // SAFETY: the runtime check establishes SHA3 support.
            #[allow(unsafe_code)]
            unsafe {
                keccak_neon::five::columns(
                    &prefix,
                    2 * pair + lane,
                    row.first_chunk_mut().unwrap(),
                );
            }
        }
        5..7
    } else {
        columns
    };
    for column in columns {
        let mut states = matrix_pair_states(&prefix, 2 * pair, column);
        finish_pair(
            &mut states,
            rows.each_mut().map(|row| &mut row[column]),
            [0; 2],
        );
    }
}

/// Pair the 20 remaining blocks of tr and mu with the first eight matrix
/// entries. Slots 0..7 hold row zero and slot 7 holds column six of row one.
/// At five squeezes per entry this takes 20 triple calls or 30 paired calls.
pub(in crate::mldsa) fn short_mu_with_head_87(
    key: KeyHash<'_>,
    context: &[u8],
    message: &[u8],
    rho: &[u8; 32],
    entries: &mut [[i32; N]; 8],
) -> [u8; 64] {
    short_mu_with_rows_87(key, context, message, rho, entries, None)
}

/// A single helper can leave rows 4 and 5 to the caller. In that case
/// hash the message alongside 16 entries and finish six more in triples.
pub(in crate::mldsa) fn short_mu_with_rows_87(
    key: KeyHash<'_>,
    context: &[u8],
    message: &[u8],
    rho: &[u8; 32],
    entries: &mut [[i32; N]; 8],
    extra: Option<&mut [[[i32; N]; 7]; 2]>,
) -> [u8; 64] {
    let prefix = matrix_prefix(rho);
    let mut hash = key.state;
    let (full, tail) = key.rest.as_chunks::<KEY_RATE>();
    let padding = padded_tail(tail);
    let mut head = [0; KEY_RATE];
    let mut last = [0; KEY_RATE];
    let mut mu = message_blocks(context, message, &mut head, &mut last);
    mu.key = full;
    mu.key_last = Some(&padding);
    debug_assert_eq!(mu.len(), 4 * MIN_SQUEEZES);
    #[cfg(all(
        target_os = "macos",
        target_endian = "little",
        target_feature = "neon",
        target_pointer_width = "64",
        not(target_abi = "softfloat")
    ))]
    if has_sha3() {
        // SAFETY: the runtime check establishes SHA3 support.
        #[allow(unsafe_code)]
        unsafe {
            if let Some(middle) = extra {
                keccak_neon::five::head(&prefix, &mut hash, &mut mu, entries, middle);
            } else {
                keccak_neon::triple::sample_with_message(
                    &prefix, &mut hash, &mut mu, &FIRST_87, entries,
                );
            }
        }
        return digest(&hash);
    }
    if let Some(middle) = extra {
        expand_pair_87(rho, 2, middle);
    }
    // The first four streams each take five partners from the hash chain.
    // The remaining four streams pair with each other.
    expand_row::<8, 7>(&prefix, 0, entries, false, |states, out| {
        scheduled_pair(&mut hash, &mut mu, &mut &[][..], states, out.each_mut());
    });
    debug_assert_eq!(mu.len(), 0);
    digest(&hash)
}

/// Sample adjacent columns of one row with independent rejection cursors.
#[inline]
fn adjacent_columns(prefix: &State1600, row: usize, first: usize, out: &mut [[i32; N]; 2]) {
    let mut states = [0, 1].map(|lane| {
        let mut state = *prefix;
        state[4] |= ((row << 8) | (first + lane)) as u64;
        state
    });
    finish_pair(&mut states, out.each_mut(), [0; 2]);
}

/// The three column pairs of row one omitted from the caller's first eight entries.
pub(in crate::mldsa) fn row_one_columns_87(rho: &[u8; 32], i: usize) -> [[i32; N]; 2] {
    debug_assert!(i < 3);
    let mut columns = [[0; N]; 2];
    adjacent_columns(&matrix_prefix(rho), 1, 2 * i, &mut columns);
    columns
}

/// Expand exactly one row, without sampling an entry from a neighboring row.
/// Seven streams fit a group of five and a pair, or three pairs and one single.
pub(in crate::mldsa) fn expand_row_87(rho: &[u8; 32], row: usize, out: &mut [[i32; N]; 7]) {
    debug_assert!(row < 8);
    let prefix = matrix_prefix(rho);
    let first = 0;
    #[cfg(all(
        target_os = "macos",
        target_endian = "little",
        target_feature = "neon",
        target_pointer_width = "64",
        not(target_abi = "softfloat")
    ))]
    let first = if has_sha3() {
        // SAFETY: the runtime check establishes SHA3 support.
        #[allow(unsafe_code)]
        unsafe {
            keccak_neon::five::columns(&prefix, row, out.first_chunk_mut().unwrap());
        }
        5
    } else {
        first
    };
    let (pairs, tail) = out[first..].as_chunks_mut::<2>();
    for (i, columns) in pairs.iter_mut().enumerate() {
        adjacent_columns(&prefix, row, first + 2 * i, columns);
    }
    if let [last] = tail {
        let mut state = prefix;
        state[4] |= ((row << 8) | 6) as u64;
        let mut filled = 0;
        while filled < N {
            permute(core::array::from_mut(&mut state));
            filled += read_rate(&state, &mut last[filled..]);
        }
    }
}

/// Finish tr and mu while every matrix stream runs independently.
pub(in crate::mldsa) fn short_mu(key: KeyHash<'_>, context: &[u8], message: &[u8]) -> [u8; 64] {
    let mut hash = key.state;
    let (full, tail) = key.rest.as_chunks::<KEY_RATE>();
    absorb_full(core::array::from_mut(&mut hash), [full]);
    absorb(&mut hash, &padded_tail(tail));
    permute(core::array::from_mut(&mut hash));
    // Preserve tr in the first eight lanes of the otherwise fresh sponge.
    hash[8..].fill(0);
    let mut prefix = [0; KEY_RATE];
    let mut last = [0; KEY_RATE];
    let mut blocks = message_blocks(context, message, &mut prefix, &mut last);
    debug_assert_eq!(blocks.len(), 1);
    blocks.finish(&mut hash);
    digest(&hash)
}

#[cfg(all(
    test,
    feature = "rayon",
    feature = "simd",
    target_arch = "aarch64",
    target_os = "macos",
    target_endian = "little",
    target_feature = "neon",
    target_pointer_width = "64",
    not(target_abi = "softfloat")
))]
#[path = "mldsa_fractional_matrix.rs"]
pub(in crate::mldsa) mod fractional;

/// Expand a contiguous group of rows. Odd-width matrices carry the
/// last column across adjacent rows, so their groups contain whole pairs.
/// The leading group also hashes the remaining public key and message.
#[cfg(feature = "rayon")]
pub(in crate::mldsa) fn row_block<const K: usize, const L: usize>(
    rho: &[u8; 32],
    range: core::ops::Range<usize>,
    job: Option<(KeyHash<'_>, &[u8])>,
    mut pack: impl FnMut(usize, &[[i32; N]; L]),
) -> [u8; 64] {
    const { assert!(matches!((K, L), (4, 4) | (6, 5) | (8, 7))) }
    debug_assert!(K == L || (range.start.is_multiple_of(2) && range.end.is_multiple_of(2)));
    let mut hash = [0; 25];
    let mut pending = HashBlocks::default();
    let padding;
    let mut head = [0; KEY_RATE];
    let mut last = [0; KEY_RATE];
    if let Some((key, message)) = job {
        hash = key.state;
        let (full, tail) = key.rest.as_chunks::<KEY_RATE>();
        padding = padded_tail(tail);
        pending = message_blocks(&[], message, &mut head, &mut last);
        pending.key = full;
        pending.key_last = Some(&padding);
    }
    let prefix = matrix_prefix(rho);
    let mut scratch = [[0; N]; K];
    // After start_key_hash there are 10, 15 or 20 blocks left through
    // mu. Even with triples, the first 2, 2 or 4 rows respectively
    // retain 4, 2 or 2 pairs, each covering up to ten hash blocks.
    for row in range {
        let entries = expand_row::<K, L>(&prefix, row, &mut scratch, true, |states, out| {
            scheduled_pair(
                &mut hash,
                &mut pending,
                &mut &[][..],
                states,
                out.each_mut(),
            );
        });
        pack(row, entries);
    }
    assert!(pending.key.is_empty() && pending.key_last.is_none());
    pending.finish(&mut hash);
    digest(&hash)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Pairs, singles, triples, groups of five and unused positions.
    type Widths = (usize, usize, usize, usize, usize);
    thread_local! {
        // Count actual calls by width before comparing the scheduling bound.
        static CALLS: core::cell::Cell<Widths> = const { core::cell::Cell::new((0, 0, 0, 0, 0)) };
    }

    pub(super) fn record_calls(pairs: usize, singles: usize) {
        let (p, s, t, f, spare) = CALLS.get();
        CALLS.set((p + pairs, s + singles, t, f, spare));
    }

    #[cfg(all(
        target_os = "macos",
        target_endian = "little",
        target_feature = "neon",
        target_pointer_width = "64",
        not(target_abi = "softfloat")
    ))]
    pub(super) fn record_triple() {
        let (p, s, t, f, spare) = CALLS.get();
        CALLS.set((p, s, t + 1, f, spare));
    }

    #[cfg(all(
        target_os = "macos",
        target_endian = "little",
        target_feature = "neon",
        target_pointer_width = "64",
        not(target_abi = "softfloat")
    ))]
    pub(super) fn record_five() {
        let (p, s, t, f, spare) = CALLS.get();
        CALLS.set((p, s, t, f + 1, spare));
    }

    #[cfg(all(
        target_os = "macos",
        target_endian = "little",
        target_feature = "neon",
        target_pointer_width = "64",
        not(target_abi = "softfloat")
    ))]
    pub(super) fn record_spare() {
        let (p, s, t, f, spare) = CALLS.get();
        CALLS.set((p, s, t, f, spare + 1));
    }

    // On these fixtures all matrix streams finish in five squeezes.
    // Regroup the work into pairs for the two-lane bound.
    fn two_lane_units() -> (usize, usize) {
        let (p, s, t, f, spare) = CALLS.get();
        // Keep the serial suffix separate. Only useful parallel
        // permutations count when comparing different widths.
        let useful = 3 * t + 5 * f - spare;
        (p + useful / 2, s + useful % 2)
    }

    #[test]
    fn both_permutation_widths_match_independent_keccak_states() {
        // Sweep every input bit in both lanes. Include distinct dense states
        // to exercise nonlinear combinations and catch cross-lane mixing.
        let check = |input: [State1600; 2]| {
            let mut expected = input;
            Keccak::new().with_f1600(|f| expected.iter_mut().for_each(f));
            let mut pair = input;
            permute(&mut pair);
            assert_eq!(pair, expected);
            for (mut state, reference) in input.into_iter().zip(expected) {
                permute(core::array::from_mut(&mut state));
                assert_eq!(state, reference);
            }
        };
        check([[0; 25]; 2]);
        check([[u64::MAX; 25], [0; 25]]);
        let mut dense = 0x715c_bca9_3e57_a46b_u64;
        for bit in 0..1600 {
            let mut pair = [[0; 25], [u64::MAX; 25]];
            pair[0][bit / 64] = 1 << (bit % 64);
            pair[1][24 - bit / 64] ^= 1 << (63 - bit % 64);
            check(pair);
            check(core::array::from_fn(|_| {
                core::array::from_fn(|_| {
                    dense ^= dense << 13;
                    dense ^= dense >> 7;
                    dense ^= dense << 17;
                    dense
                })
            }));
        }
    }

    #[test]
    fn whole_blocks_keep_rate_and_capacity_independent_across_permutations() {
        let data: [[Block; 23]; 2] = core::array::from_fn(|i| {
            core::array::from_fn(|j| core::array::from_fn(|k| (i * 113 + j * 71 + k * 19) as u8))
        });
        let initial: [State1600; 2] = core::array::from_fn(|i| {
            core::array::from_fn(|j| (i as u64 + 7).rotate_left((j * 9) as u32))
        });
        for count in [0, 1, 2, 3, 7, 8, 20, 23] {
            let mut expected = initial;
            Keccak::new().with_f1600(|f| {
                for (state, blocks) in expected.iter_mut().zip(&data) {
                    for block in &blocks[..count] {
                        absorb(state, block);
                        f(state);
                    }
                }
            });
            let mut pair = initial;
            absorb_full(&mut pair, [&data[0][..count], &data[1][..count]]);
            assert_eq!(pair, expected);
            for i in 0..2 {
                let mut single = [initial[i]];
                absorb_full(&mut single, [&data[i][..count]]);
                assert_eq!(single[0], expected[i]);
            }
        }
    }

    #[test]
    fn preparation_pairs_the_key_hash_with_matrix_squeezes() {
        fn check<const K: usize, const L: usize>(expected_calls: usize) {
            let key: Vec<_> = (0..32 + K * super::super::T1_PACKED_BYTES)
                .map(|i| (i * 71 + 13) as u8)
                .collect();
            let rho = key.first_chunk().unwrap();
            let mut matrix =
                core::array::from_fn::<_, K, _>(|_| super::super::PolyVec::<L>::default());
            CALLS.set(Widths::default());
            let tr = prepare_matrix(rho, &key, &mut matrix);
            let (pairs, singles) = two_lane_units();
            if has_sha3() {
                let useful = K * L * MIN_SQUEEZES + key.len() / KEY_RATE + 1;
                assert_eq!(2 * pairs + singles, useful);
                assert_eq!(pairs + singles, useful.div_ceil(2));
                assert_eq!(pairs + singles, expected_calls);
            }
            let mut expected = [0; 64];
            super::super::super::backend::shake256_into(&mut expected, &[&key]);
            assert_eq!(tr, expected);
            for (i, row) in matrix.iter().enumerate() {
                for (j, poly) in row.polys.iter().enumerate() {
                    assert_eq!(poly.coeffs, super::super::matrix_entry(rho, i, j).coeffs);
                }
            }
        }
        check::<4, 4>(45);
        check::<6, 5>(83);
        check::<8, 7>(150);
    }

    #[cfg(feature = "rayon")]
    #[test]
    fn short_commitment_tails_preserve_independent_sponges() {
        use super::super::super::backend::shake256_into;

        if !has_sha3() {
            return;
        }
        fn check<const K: usize, const L: usize>(row_bytes: usize, tau: usize) {
            let seeds = [[0x39; 64], [0x86; 64]];
            let mut expected = [[0u8; 64]; 2];
            let tails = [0, 1].map(|lane| {
                let marker = seeds[lane][0];
                let key: Vec<_> = (0..32 + 320 * K).map(|i| marker ^ i as u8).collect();
                let rho = key.first_chunk().unwrap();
                let seed = &seeds[lane][..8 * K];
                let message = vec![marker; lane * 69];
                let (hash, _) = start_key_hash(&key, seed, tau, (K == 8).then_some(rho));
                let packed: Vec<_> = (0..K * row_bytes)
                    .map(|i| marker ^ (i / row_bytes) as u8)
                    .collect();
                let mut tr = [0u8; 64];
                let mut mu = [0u8; 64];
                shake256_into(&mut tr, &[&key]);
                shake256_into(&mut mu, &[&tr, &[0, 0], &message]);
                shake256_into(&mut expected[lane], &[&mu, &packed]);
                CommitmentTail::new::<K, L>(seed, rho, hash, row_bytes, &message, |i, row, out| {
                    for (j, entry) in row.iter().enumerate() {
                        assert_eq!(*entry, super::super::matrix_entry(rho, i, j).coeffs);
                    }
                    out.fill(marker ^ i as u8);
                })
            });
            let count = tails[0].count;
            assert!((2..=3).contains(&count));
            CALLS.set(Widths::default());
            assert_eq!(CommitmentTail::finish(tails.each_ref()), expected);
            assert_eq!(CALLS.get(), (count, 0, 0, 0, 0));
            CALLS.set(Widths::default());
            assert_eq!(CommitmentTail::finish([&tails[1]]), [expected[1]]);
            assert_eq!(CALLS.get(), (0, count, 0, 0, 0));
        }
        check::<4, 4>(192, 39);
        check::<6, 5>(128, 49);
        check::<8, 7>(128, 60);
    }

    #[test]
    fn one_shot_reaches_the_bound_in_two_state_units() {
        use crate::{
            MlDsaSuite::*, generate_mldsa_keypair_from_fips_seed, sign_mldsa_deterministic,
            verify_mldsa,
        };
        if !has_sha3() {
            return;
        }
        for (suite, k, l, row_bytes, target) in [
            (MlDsa44, 4, 4, 192, 52),
            (MlDsa65, 6, 5, 128, 89),
            (MlDsa87, 8, 7, 128, 157),
        ] {
            let keys = generate_mldsa_keypair_from_fips_seed(suite, &[0x6d; 32]).unwrap();
            let key_blocks = keys.public_key().len() / KEY_RATE + 1;
            let matrix = k * l * MIN_SQUEEZES;
            let commitment = (64 + k * row_bytes) / KEY_RATE + 1;
            let early = (64 + (k - 1) * row_bytes) / KEY_RATE;
            let suffix = commitment - early;
            let check = |context: &[u8], len: usize| {
                let message = vec![0x3c; len];
                let sig =
                    sign_mldsa_deterministic(suite, keys.secret_key(), context, &message).unwrap();
                CALLS.set(Widths::default());
                verify_mldsa(suite, keys.public_key(), context, &message, sig.as_bytes()).unwrap();
                let (paired, single) = two_lane_units();
                let chain = key_blocks + (66 + context.len() + len) / KEY_RATE + 1 + commitment;
                // These fixtures need five squeezes per matrix entry and
                // one challenge squeeze. Count actual calls of each width.
                let useful = matrix + 1 + chain;
                assert_eq!(2 * paired + single, useful, "{suite:?}, {len}");
                let (pairs, singles, triples, fives, spare) = CALLS.get();
                let executed = 2 * pairs + singles + 3 * triples + 5 * fives;
                assert_eq!(executed - spare, useful);
                if suite == MlDsa87 && fives != 0 && context.len() + len < 70 {
                    let minimum = suffix + (useful - suffix).div_ceil(5);
                    assert_eq!((useful, executed, minimum), (311, 312, 64));
                    assert_eq!(pairs + singles + triples + fives, minimum);
                }
                let bound = chain.max(suffix + (useful - suffix).div_ceil(2));
                assert_eq!(paired + single, bound, "{suite:?}, {len}");
                (paired, single)
            };
            // The 66-byte prefix leaves 69 message bytes before padding
            // requires a second block. ML-DSA-87 fills one more lane there.
            for len in [0, 32, 69, 70] {
                let counts = check(&[], len);
                #[cfg(all(
                    target_os = "macos",
                    target_endian = "little",
                    target_feature = "neon",
                    target_pointer_width = "64",
                    not(target_abi = "softfloat")
                ))]
                if len < 70 {
                    let expected = match suite {
                        MlDsa44 => (3, 3, 30, 0, 0),
                        MlDsa65 => (5, 2, 54, 0, 0),
                        MlDsa87 => (0, 2, 0, 62, 1),
                    };
                    assert_eq!(CALLS.get(), expected);
                } else if suite == MlDsa87 {
                    assert_eq!(CALLS.get(), (35, 2, 80, 0, 0));
                }
                if suite == MlDsa87 {
                    assert_eq!(counts, if len < 70 { (154, 3) } else { (155, 2) });
                }
            }
            for len in [0, 64, 65, 128, 201, 4096, 65_536] {
                let (paired, single) = check(b"bench", len);
                if len == 128 {
                    assert_eq!(paired + single, target);
                }
            }
            // At the crossover all matrix and challenge squeezes have
            // partners. Only the serial commitment suffix remains unpaired.
            for context in [&[][..], b"bench", &[0x5a; 255]] {
                #[cfg(all(
                    target_os = "macos",
                    target_endian = "little",
                    target_feature = "neon",
                    target_pointer_width = "64",
                    not(target_abi = "softfloat")
                ))]
                if suite == MlDsa87 {
                    // At 1,974 bytes including context, the key and
                    // message need a 35th block after the initial pair.
                    let crossover = 1_974 - context.len();
                    check(context, crossover - 1);
                    assert_eq!(CALLS.get().2, 80);
                    check(context, crossover);
                    assert_eq!(CALLS.get().2, 60);
                }
                let boundary = (matrix - key_blocks - early) * KEY_RATE - 66 - context.len();
                assert_eq!(check(context, boundary - 1), (matrix, suffix + 1));
                assert_eq!(check(context, boundary), (matrix + 1, suffix));
                assert_eq!(check(context, boundary + 1), (matrix + 1, suffix));
                assert_eq!(
                    check(context, boundary + KEY_RATE),
                    (matrix + 1, suffix + 1)
                );
            }
        }
    }

    #[test]
    fn distinct_keys_use_matrix_squeezes_for_excess_blocks_in_either_lane() {
        use crate::{
            MlDsaSuite::*, generate_mldsa_keypair_from_fips_seed, sign_mldsa_deterministic,
            verify_mldsa, verify_mldsa_pair,
        };
        if !has_sha3() {
            return;
        }
        for (suite, matrix, commitment) in [(MlDsa44, 80, 7), (MlDsa65, 150, 7), (MlDsa87, 280, 9)]
        {
            let boundary = |n: usize| n * KEY_RATE - 66;
            let pairs = [0x37, 0xc9]
                .map(|b| generate_mldsa_keypair_from_fips_seed(suite, &[b; 32]).unwrap());
            let keys = pairs.each_ref().map(|k| k.public_key());
            let prepared =
                keys.map(|key| crate::MlDsaPreparedVerifyingKey::new(suite, key).unwrap());
            for lengths in [
                [32, 32],
                [69, 70],
                [0, 205],
                [206, 0],
                [70, 342],
                [0, boundary(matrix) - 1],
                [boundary(matrix), 0],
                [0, boundary(matrix + 2)],
                [boundary(2 * matrix) - 1, 0],
                [0, boundary(2 * matrix)],
                [boundary(2 * matrix + 1), 0],
                [0, boundary(2 * matrix + 2)],
                [boundary(2 * matrix + 3), 0],
                [0, boundary(2 * matrix + 4)],
                [0, 65536],
                [65536, 49152],
                [65536, 65536],
            ] {
                let inputs = [vec![0x51; lengths[0]], vec![0x6a; lengths[1]]];
                let messages = inputs.each_ref().map(Vec::as_slice);
                let signed = [0, 1].map(|i| {
                    sign_mldsa_deterministic(suite, pairs[i].secret_key(), &[], messages[i])
                        .unwrap()
                });
                let signatures = signed.each_ref().map(|s| s.as_bytes());
                // Convert each verification separately. An odd number of
                // useful permutations leaves one lane idle in this model.
                let (mut paired, mut single) = (0, 0);
                for i in 0..2 {
                    CALLS.set(Widths::default());
                    verify_mldsa(suite, keys[i], &[], messages[i], signatures[i]).unwrap();
                    let (p, s) = two_lane_units();
                    paired += p;
                    single += s;
                }
                CALLS.set(Widths::default());
                verify_mldsa_pair(suite, keys, messages, signatures).unwrap();
                #[cfg(all(
                    target_os = "macos",
                    target_endian = "little",
                    target_feature = "neon",
                    target_pointer_width = "64",
                    not(target_abi = "softfloat")
                ))]
                if lengths == [32, 32] {
                    // With no excess blocks, the row groups cover
                    // 12, 30 or 54 matrix entries in triples per key.
                    let triples = match suite {
                        MlDsa44 => 4,
                        MlDsa65 => 10,
                        MlDsa87 => 18,
                    };
                    assert_eq!(CALLS.get().2, 2 * triples * MIN_SQUEEZES);
                }
                let (p, s) = two_lane_units();
                let [a, b] = lengths.map(|n| (66 + n) / KEY_RATE + 1);
                // Five squeezes per matrix entry and one per challenge
                // suffice on these fixtures. No permutation may disappear.
                assert_eq!(2 * p + s, 2 * paired + single);
                let key = keys[0].len() / KEY_RATE + 1;
                let longest = key + a.max(b) + commitment;
                let work = 2 * paired + single;
                assert_eq!(
                    p + s,
                    longest.max(work.div_ceil(2)),
                    "{suite:?} {lengths:?}"
                );
                assert!(p + s < paired + single);
                assert_eq!(
                    paired + single - p - s,
                    suite.verification_pair_savings(lengths)
                );
                CALLS.set(Widths::default());
                crate::MlDsaPreparedVerifyingKey::verify_pair(
                    prepared.each_ref(),
                    messages,
                    signatures,
                )
                .unwrap();
                let (p, s) = two_lane_units();
                let prepared_work = 2 + a + b + 2 * commitment;
                assert_eq!(2 * p + s, prepared_work);
                assert_eq!(p + s, (longest - key).max(prepared_work.div_ceil(2)));
                if lengths == [0, boundary(2 * matrix + 2)]
                    || lengths == [boundary(2 * matrix + 1), 0]
                {
                    for i in 0..2 {
                        let mut bad = signatures[i].to_vec();
                        let mut pair = signatures;
                        bad[0] ^= 1;
                        pair[i] = &bad;
                        assert!(verify_mldsa_pair(suite, keys, messages, pair).is_err());
                        let mut malformed = signatures[i].to_vec();
                        *malformed.last_mut().unwrap() = u8::MAX;
                        pair[i] = &malformed;
                        // Neither malformed response may trigger an unbounded
                        // message hash. Only keys, challenges, heads, and up to
                        // one matrix's worth of excess blocks have run.
                        CALLS.set(Widths::default());
                        assert!(verify_mldsa_pair(suite, keys, messages, pair).is_err());
                        let initial = 2 + key + 1;
                        assert_eq!(two_lane_units(), (initial + i * matrix, 0));
                    }
                }
            }
        }
    }

    #[test]
    fn paired_messages_borrow_whole_blocks_and_use_fixed_scratch() {
        let message = vec![0x9c; 1024 * 1024];
        let mut buffers = [[0; KEY_RATE]; 4];
        let chains = MessagePair::new(
            KeyHashes::Prepared([&[0; 64]; 2]),
            [&message, &[]],
            &mut buffers,
        );
        let remaining = message[KEY_RATE - 66..].as_chunks::<KEY_RATE>().0;
        assert!(core::ptr::eq(chains.pending[0].full, remaining));
        assert_eq!(chains.pending[1].len(), 0);
        assert!(size_of_val(&chains) + size_of_val(&buffers) <= 1152);
    }

    #[test]
    fn paired_commitments_share_every_common_permutation_and_match_separate_hashes() {
        use super::super::super::backend::shake256_into;
        let keys = [&[0x21; 1952][..], &[0xa8; 1952][..]];
        let mut transcripts = [[0x62; 64 + 768], [0x6a; 64 + 768]];
        for t in &mut transcripts {
            t[..64].fill(0);
        }
        for [a, b] in [
            [0, 69],
            [70, 205],
            [206, 206],
            [1022, 1023],
            [4096, 4096],
            [65536, 65536],
            [65536, 49152],
            [49152, 65536],
        ] {
            let messages = [vec![0x32; a], vec![0x94; b]];
            CALLS.set(Widths::default());
            let actual = MessagePair::new(
                KeyHashes::Encoded(keys),
                messages.each_ref().map(Vec::as_slice),
                &mut [[0; KEY_RATE]; 4],
            )
            .finish(transcripts.each_ref().map(|t| t.as_slice()));
            if has_sha3() {
                let [x, y] = [a, b].map(|n| (66 + n) / KEY_RATE + 1);
                let fixed = keys[0].len() / KEY_RATE + 1 + transcripts[0].len() / KEY_RATE + 1;
                assert_eq!(two_lane_units(), (fixed + x.min(y), x.abs_diff(y)));
            }
            let digests = keys.map(|key| {
                let mut tr = [0; 64];
                shake256_into(&mut tr, &[key]);
                tr
            });
            CALLS.set(Widths::default());
            let prepared = MessagePair::new(
                KeyHashes::Prepared(digests.each_ref()),
                messages.each_ref().map(Vec::as_slice),
                &mut [[0; KEY_RATE]; 4],
            )
            .finish(transcripts.each_ref().map(|t| t.as_slice()));
            assert_eq!(prepared, actual);
            if has_sha3() {
                let [x, y] = [a, b].map(|n| (66 + n) / KEY_RATE + 1);
                let commitment = transcripts[0].len() / KEY_RATE + 1;
                assert_eq!(two_lane_units(), (commitment + x.min(y), x.abs_diff(y)));
            }
            for i in 0..2 {
                let mut mu = [0; 64];
                let mut expected = [0; 64];
                shake256_into(&mut mu, &[&digests[i], &[0, 0], &messages[i]]);
                shake256_into(&mut expected, &[&mu, &transcripts[i][64..]]);
                assert_eq!(actual[i], expected, "lengths {a}, {b}, lane {i}");
            }
        }
    }

    #[test]
    fn paired_shake256_keeps_padding_and_challenge_streams_independent() {
        for blocks in [0, 1, 2, 7, 19] {
            let left = vec![0x3c; blocks * KEY_RATE];
            let right = vec![0xa9; (blocks + 1) * KEY_RATE - 1];
            let inputs = [left.as_slice(), right.as_slice()];
            let hashes = pair_states(inputs).each_ref().map(digest);
            let sampled = challenges(inputs, 60);
            for i in 0..2 {
                let mut expected = [0; 64];
                super::super::super::backend::shake256_into(&mut expected, &[inputs[i]]);
                assert_eq!(hashes[i], expected);
                assert_eq!(
                    sampled[i].coeffs,
                    super::super::poly_challenge(60, inputs[i]).coeffs
                );
            }
        }
    }

    #[test]
    fn challenge_squeezes_after_a_fully_rejected_rate() {
        // All 128 index bytes are rejected at i = 196. The next block
        // supplies the indices, but the sign bits still come from rate one.
        let mut first = [u64::MAX; 25];
        first[0] = 0x01ab_2345_6789_cdef;
        let mut second = first;
        Keccak::new().with_f1600(|permute| permute(&mut second));
        let mut blocks = [first, second].into_iter();
        let expected = super::super::challenge_from_blocks(60, |block| {
            for (dst, byte) in block.iter_mut().zip(
                blocks
                    .next()
                    .unwrap()
                    .into_iter()
                    .flat_map(u64::to_le_bytes),
            ) {
                *dst = byte;
            }
        });
        assert_eq!(challenge_from_state(first, 60).coeffs, expected.coeffs);
        assert_eq!(blocks.len(), 0);
    }

    #[test]
    fn message_blocks_match_shake256_at_block_boundaries() {
        let tr = core::array::from_fn::<_, 64, _>(|i| (3 * i + 1) as u8);
        for context_len in [0, 5, 69, 70, 71, 205, 206, 207, 255] {
            for message_len in [0, 1, 69, 70, 71, 128, 205, 206, 207, 342, 4096] {
                let context = vec![0xa5; context_len];
                let message = vec![0x3c; message_len];
                let mut head = [0x7d; 3 * KEY_RATE];
                let mut last = [0x7d; KEY_RATE];
                let mut blocks = message_blocks(&context, &message, &mut head, &mut last);
                assert_eq!(
                    blocks.len(),
                    (66 + context_len + message_len) / KEY_RATE + 1
                );
                let mut hash = [0; 25];
                for (word, bytes) in hash.iter_mut().zip(tr.as_chunks::<8>().0) {
                    *word = u64::from_le_bytes(*bytes);
                }
                Keccak::new().with_f1600(|permute| {
                    while blocks.len() > 0 {
                        blocks.absorb_next(&mut hash);
                        permute(&mut hash);
                    }
                });
                let mut expected = [0; 64];
                super::super::super::backend::shake256_into(
                    &mut expected,
                    &[&tr, &[0, context_len as u8], &context, &message],
                );
                assert_eq!(digest(&hash), expected);
                let seed = [0x73; 48];
                let (mu, challenge) = prepared_message(&tr, &context, &message, &seed, 49);
                assert_eq!(mu, expected);
                assert_eq!(
                    challenge.coeffs,
                    super::super::poly_challenge(49, &seed).coeffs
                );
            }
        }
    }

    #[cfg(not(target_abi = "softfloat"))]
    #[test]
    fn contiguous_hash_runs_stop_at_digest_boundaries() {
        let full = [[0x3c; KEY_RATE]; MIN_SQUEEZES + 1];
        let padding = padded_tail(&[]);
        let mut blocks = HashBlocks {
            key: &full[..MIN_SQUEEZES],
            key_last: Some(&padding),
            head: &full[..1],
            full: &full,
            last: Some(&padding),
        };
        let mut state = [0; 25];
        assert_eq!(
            blocks.take_full_run().unwrap().as_slice(),
            &full[..MIN_SQUEEZES]
        );
        assert!(blocks.take_full_run().is_none());
        assert!(blocks.absorb_next(&mut state));
        assert!(blocks.take_full_run().is_none());
        assert!(!blocks.absorb_next(&mut state));
        assert_eq!(
            blocks.take_full_run().unwrap().as_slice(),
            &full[..MIN_SQUEEZES]
        );
        assert!(blocks.take_full_run().is_none());
        assert_eq!(blocks.len(), 2);
    }

    #[cfg(not(target_abi = "softfloat"))]
    #[test]
    fn mixed_run_preserves_both_capacities_and_rejection_order() {
        if !has_sha3() {
            return;
        }
        for salt in 1..=32u64 {
            let blocks = core::array::from_fn(|j| {
                core::array::from_fn(|i| (salt as usize * 13 + j * 47 + i) as u8)
            });
            let mut states = core::array::from_fn(|lane| {
                core::array::from_fn(|i| {
                    (salt + lane as u64 * 43 + i as u64 * 79).wrapping_mul(0x9e37_79b9_7f4a_7c15)
                })
            });
            let mut expected = states;
            let mut reference = [0; N];
            let mut count = 0;
            Keccak::new().with_f1600(|f| {
                for block in &blocks {
                    absorb(&mut expected[0], block);
                    f(&mut expected[0]);
                    f(&mut expected[1]);
                    count += read_tail(&expected[1], 0, &mut reference[count..]);
                }
            });
            let mut actual = [0; N];
            // SAFETY: the early return excludes CPUs without SHA3.
            #[allow(unsafe_code)]
            let used = unsafe { keccak_neon::absorb_and_sample(&mut states, &blocks, &mut actual) };
            assert_eq!(states, expected);
            assert_eq!(used, count);
            assert_eq!(actual[..used], reference[..count]);
        }
    }

    #[test]
    fn scheduled_pair_matches_independent_sponges_at_every_split() {
        let rho = core::array::from_fn(|i| (i * 7) as u8);
        let prefix = matrix_prefix(&rho);
        let expected =
            core::array::from_fn(|lane| super::super::matrix_entry(&rho, lane + 2, 1).coeffs);
        for n in 0..=2 * MIN_SQUEEZES + 2 {
            for tail_len in [0, 1, KEY_RATE - 1] {
                let input: Vec<_> = (0..n * KEY_RATE + tail_len)
                    .map(|i| (i * 53 + 1) as u8)
                    .collect();
                let mut reference = [0; 64];
                super::super::super::backend::shake256_into(&mut reference, &[&input]);
                let (full, tail) = input.as_chunks::<KEY_RATE>();
                let padding = padded_tail(tail);
                let mut blocks = HashBlocks {
                    full,
                    last: Some(&padding),
                    ..HashBlocks::default()
                };
                let mut hash = [0; 25];
                let mut out = [[0; N]; 2];
                scheduled_pair(
                    &mut hash,
                    &mut blocks,
                    &mut &[][..],
                    matrix_pair_states(&prefix, 2, 1),
                    out.each_mut(),
                );
                assert_eq!(blocks.len(), n + 1 - 2 * n.div_ceil(2).min(MIN_SQUEEZES));
                Keccak::new().with_f1600(|f| {
                    while blocks.len() > 0 {
                        blocks.absorb_next(&mut hash);
                        f(&mut hash);
                    }
                });
                assert_eq!(out, expected);
                assert_eq!(digest(&hash), reference, "length {}", input.len());
            }
        }
    }

    #[test]
    fn full_rate_and_partial_tails_match_scalar_at_each_rejection_position() {
        use super::super::Q;
        for rejected in 0..=57 {
            let mut bytes = [0xff; 200];
            for (i, dst) in bytes[..168].chunks_exact_mut(3).enumerate() {
                // 56 has no rejections. 57 exercises several adjacent rejections.
                let v = if i == rejected || rejected == 57 && i % 3 != 2 {
                    Q as u32
                } else if i % 9 == 0 {
                    (Q - 1) as u32
                } else {
                    (i as u32 * 113 + 36) | 0x80_0000
                };
                dst.copy_from_slice(&v.to_le_bytes()[..3]);
            }
            let state = core::array::from_fn(|i| u64::from_le_bytes(bytes.as_chunks::<8>().0[i]));
            for len in 0..=57 {
                let mut expected = [-1; 57];
                let mut actual = [-1; 57];
                let words = state[..RATE_WORDS].as_chunks::<3>().0.iter().copied();
                let count = read_uniform_coefficients(words, &mut expected[..len]);
                assert_eq!(read_rate(&state, &mut actual[..len]), count);
                assert_eq!(actual[..count], expected[..count]);
                assert_eq!(actual[len..], expected[len..]);
            }
        }
    }

    #[test]
    fn short_output_continues_after_a_rate_with_too_few_accepted_values() {
        let mut first = [0xffu8; 200];
        for (i, slot) in first[..168].chunks_exact_mut(3).enumerate().take(31) {
            slot.copy_from_slice(&(i as u32).to_le_bytes()[..3]);
        }
        let first = first.as_chunks::<8>().0;
        let state = core::array::from_fn(|i| u64::from_le_bytes(first[i]));
        let mut out = [-1; 35];
        let count = read_rate(&state, &mut out);
        assert_eq!(count, 31);
        assert_eq!(read_rate(&[0; 25], &mut out[count..]), 4);
        assert_eq!(
            out,
            core::array::from_fn(|i| if i < 31 { i as i32 } else { 0 })
        );
    }

    #[test]
    fn verification_rows_preserve_every_matrix_nonce() {
        fn check<const K: usize, const L: usize>() {
            let rho = core::array::from_fn(|i| (i * 5 + 1) as u8);
            let mut next = 0;
            let mut buffers = [[0; KEY_RATE]; 4];
            let mut pair =
                MessagePair::new(KeyHashes::Prepared([&[0; 64]; 2]), [&[]; 2], &mut buffers);
            pair.verification_rows::<K, L>(&rho, |row, entries| {
                assert_eq!(row, next);
                for (column, coefficients) in entries.iter().enumerate() {
                    let expected = super::super::matrix_entry(&rho, row, column);
                    assert_eq!(*coefficients, expected.coeffs, "entry ({row}, {column})");
                }
                next += 1;
            });
            assert_eq!(next, K);
        }
        check::<4, 4>();
        check::<6, 5>();
        check::<8, 7>();
    }

    // Without SHA3 each lane uses its own portable permutation.
    fn assert_cooperative_calls(paired: (usize, usize, usize), wide: Widths) {
        let expected = if !has_sha3() {
            (0, 2 * paired.0 + paired.1, 0, 0, 0)
        } else if cfg!(all(
            target_os = "macos",
            target_endian = "little",
            target_feature = "neon",
            target_pointer_width = "64",
            not(target_abi = "softfloat")
        )) {
            wide
        } else {
            (paired.0, paired.1, paired.2, 0, 0)
        };
        assert_eq!(CALLS.get(), expected);
    }

    #[test]
    fn short_rows_preserve_each_column_and_packed_row_boundary() {
        use super::super::super::backend::shake256_into;
        if !has_sha3() {
            return;
        }
        let mut key = [0xa9; 2592];
        for (index, (ctx, msg)) in [(0, 0), (0, 32), (5, 64), (69, 0), (0, 70)]
            .into_iter()
            .enumerate()
        {
            key[0] = index as u8;
            let rho = key.first_chunk().unwrap();
            let context = &[0x7e; 69][..ctx];
            let message = &[0x91; 70][..msg];
            let (key_hash, _) =
                start_key_hash(&key, &[37; 64], 60, (ctx + msg < 70).then_some(rho));
            let mut packed = [0; 8 * 128];
            let mut count = 0;
            let got = commitment::<8, 7>(
                rho,
                key_hash,
                128,
                context,
                message,
                |_| false,
                |i, row, out| {
                    assert_eq!(count, i);
                    count += 1;
                    for (col, entry) in row.iter().enumerate() {
                        assert_eq!(
                            *entry,
                            super::super::matrix_entry(rho, i, col).coeffs,
                            "row {i} column {col}"
                        );
                    }
                    out.fill(i as u8 + 1);
                    packed[128 * i..128 * (i + 1)].copy_from_slice(out);
                },
            );
            assert_eq!(count, 8);
            let mut tr = [0; 64];
            let mut mu = [0; 64];
            let mut expected = [0; 64];
            shake256_into(&mut tr, &[&key]);
            shake256_into(&mut mu, &[&tr, &[0, ctx as u8], context, message]);
            shake256_into(&mut expected, &[&mu, &packed]);
            assert_eq!(got, expected);
        }
    }

    #[test]
    fn cooperative_pairs_cover_all_56_entries_in_row_order() {
        let mut rows = [[[0; N]; 7]; 2];
        for seed in [0, 1, 37, 255] {
            let rho = [seed; 32];
            for pair in 0..4 {
                CALLS.set(Widths::default());
                expand_pair_87(&rho, pair, &mut rows);
                assert_cooperative_calls((35, 0, 0), (10, 0, 0, 10, 0));
                for (lane, row) in rows.iter().enumerate() {
                    for (column, actual) in row.iter().enumerate() {
                        let expected = super::super::matrix_entry(&rho, 2 * pair + lane, column);
                        assert_eq!(*actual, expected.coeffs);
                    }
                }
            }
        }
    }

    #[test]
    fn cooperative_head_and_column_pairs_cover_two_rows_and_preserve_mu() {
        use super::super::super::backend::shake256_into;

        let key = [0x82; 2592];
        let rho = key.first_chunk().unwrap();
        let start = || start_key_hash(&key, &[37; 64], 60, None).0;
        let mut tr = [0; 64];
        shake256_into(&mut tr, &[&key]);
        for (prefix, len) in [(0, 0), (0, 32), (0, 69), (5, 64), (69, 0)] {
            let context = &[0x55; 69][..prefix];
            let message = &[0x7a; 69][..len];
            let mut expected = [0; 64];
            shake256_into(&mut expected, &[&tr, &[0, prefix as u8], context, message]);
            assert_eq!(short_mu(start(), context, message), expected);
            let hash = start();
            let mut entries = [[-1; N]; 8];
            CALLS.set(Widths::default());
            let actual = short_mu_with_head_87(hash, context, message, rho, &mut entries);
            assert_cooperative_calls((30, 0, 0), (0, 0, 20, 0, 0));
            assert_eq!(actual, expected);
            for (column, entry) in entries[..7].iter().enumerate() {
                assert_eq!(*entry, super::super::matrix_entry(rho, 0, column).coeffs);
            }
            assert_eq!(entries[7], super::super::matrix_entry(rho, 1, 6).coeffs);
            let mut middle = [[[0; N]; 7]; 2];
            let mut head = [[0; N]; 8];
            let hash = start();
            CALLS.set(Widths::default());
            let mu =
                short_mu_with_rows_87(hash, context, message, rho, &mut head, Some(&mut middle));
            assert_cooperative_calls((65, 0, 0), (0, 0, 10, 20, 0));
            assert_eq!(mu, expected);
            assert_eq!(head, entries);
            for (i, row) in middle.iter().enumerate() {
                for (col, entry) in row.iter().enumerate() {
                    assert_eq!(*entry, super::super::matrix_entry(rho, 4 + i, col).coeffs);
                }
            }
        }
        for i in 0..3 {
            CALLS.set(Widths::default());
            let pair = row_one_columns_87(rho, i);
            assert_cooperative_calls((5, 0, 0), (5, 0, 0, 0, 0));
            for (lane, entry) in pair.iter().enumerate() {
                assert_eq!(
                    *entry,
                    super::super::matrix_entry(rho, 1, 2 * i + lane).coeffs
                );
            }
        }
    }

    #[test]
    fn standalone_rows_sample_exactly_seven_independent_streams() {
        let rho = core::array::from_fn(|i| (11 * i + 3) as u8);
        for row in 0..8 {
            let mut entries = [[-1; N]; 7];
            CALLS.set(Widths::default());
            expand_row_87(&rho, row, &mut entries);
            assert_cooperative_calls((15, 5, 0), (5, 0, 0, 5, 0));
            for (column, entry) in entries.iter().enumerate() {
                let expected = super::super::matrix_entry(&rho, row, column);
                assert_eq!(*entry, expected.coeffs, "entry ({row}, {column})");
            }
        }
    }

    #[test]
    fn commitment_can_resume_at_every_complete_block() {
        let input: [u8; 64 + 8 * 128] = core::array::from_fn(|i| (37 * i + 11) as u8);
        for len in [0, KEY_RATE - 1, input.len() - 1, input.len()] {
            let mut expected = [0; 64];
            super::super::super::backend::shake256_into(&mut expected, &[&input[..len]]);
            for blocks in 0..=len / KEY_RATE {
                let (prefix, suffix) = input[..len].split_at(blocks * KEY_RATE);
                CALLS.set(Widths::default());
                let hash = start_commitment(prefix);
                assert_eq!(CALLS.get(), (0, blocks, 0, 0, 0));
                assert_eq!(finish_commitment(hash, suffix), expected);
                assert_eq!(CALLS.get(), (0, len / KEY_RATE + 1, 0, 0, 0));
            }
        }
    }

    #[test]
    #[should_panic(expected = "commitment prefix must contain whole blocks")]
    fn commitment_rejects_a_partial_prefix() {
        start_commitment(&[0; KEY_RATE + 1]);
    }

    #[test]
    fn uneven_matrix_refills_preserve_both_prefixes() {
        let rho = core::array::from_fn(|i| (i * 23) as u8);
        let initial = matrix_pair_states(&matrix_prefix(&rho), 2, 1);
        let expected = [2, 3].map(|row| super::super::matrix_entry(&rho, row, 1));
        // Different rejection counts can leave either lane full while
        // the other still needs one or more complete permutations.
        for used in 0..=N {
            let mut states = initial;
            let filled = [used, N - used];
            let mut out = [[-1; N]; 2];
            finish_pair(&mut states, out.each_mut(), filled);
            for lane in 0..2 {
                let (prefix, tail) = out[lane].split_at(filled[lane]);
                assert!(prefix.iter().all(|&x| x == -1));
                assert_eq!(tail, &expected[lane].coeffs[..tail.len()]);
            }
        }
    }

    #[test]
    fn paired_rows_match_independent_shake_readers_including_rejections() {
        assert_eq!(core::mem::align_of::<RowPair<'_>>(), 512);
        assert_eq!(core::mem::size_of::<RowPair<'_>>(), 512);
        for key in [0, 1, 127, 255] {
            let rho = core::array::from_fn(|i| (i as u8).wrapping_mul(37) ^ key);
            for (row, column) in [(0, 0), (2, 4), (6, 5), (6, 6)] {
                let mut actual = [[0; N]; 2];
                sample_pair(&matrix_prefix(&rho), row, column, &mut actual);
                for (lane, poly) in actual.iter().enumerate() {
                    assert_eq!(
                        *poly,
                        super::super::matrix_entry(&rho, row + lane, column).coeffs
                    );
                }
            }
        }
    }
}
