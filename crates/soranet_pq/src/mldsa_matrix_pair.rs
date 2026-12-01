//! Share Arm Keccak-f[1600] calls between FIPS 204 matrix expansion and verification transcripts.
use super::{N, PolyVec, montgomery_reduce, read_uniform_coefficients};
use keccak::{Backend, BackendClosure, Keccak, ParState1600, State1600};

// SHAKE128 emits 21 little-endian words per permutation, i.e. 56 three-byte candidates.
const RATE_WORDS: usize = 168 / 8;

/// One padded absorption block for SHAKE128(rho || column || row).
fn matrix_prefix(rho: &[u8; 32]) -> State1600 {
    let mut state = [0; 25];
    for (word, bytes) in state.iter_mut().zip(rho.as_chunks::<8>().0) {
        *word = u64::from_le_bytes(*bytes);
    }
    state[4] = 0x1f << 16; // SHAKE suffix after the two nonce bytes.
    state[RATE_WORDS - 1] = 1 << 63;
    state
}

/// Decode a multiple of eight 23-bit candidates at the start of a SHAKE128 rate.
/// A single maximum verifies that the entire prefix survives rejection sampling.
#[cfg(all(target_feature = "neon", target_endian = "little"))]
#[inline]
fn read_accepted_prefix<const COUNT: usize>(state: &State1600, out: &mut [i32; COUNT]) -> bool {
    use core::arch::aarch64::{
        vandq_u32, vdupq_n_u32, vld1q_u8, vmaxq_u32, vmaxvq_u32, vqtbl1q_u8, vreinterpretq_u32_u8,
        vst1q_u32,
    };
    const { assert!(COUNT > 0 && COUNT <= 56 && COUNT.is_multiple_of(8)) };
    const SHUFFLE: [u8; 16] = [0, 1, 2, 16, 3, 4, 5, 16, 6, 7, 8, 16, 9, 10, 11, 16];
    // SAFETY: the last 16-byte load ends at or before byte 172 of a 200-byte
    // state. The shuffle uses only 12 bytes, all inside the 168-byte rate.
    // Each destination holds four words. The cfg guarantees NEON and LE.
    #[allow(unsafe_code)]
    let largest = unsafe {
        let shuffle = vld1q_u8(SHUFFLE.as_ptr());
        let mut largest = vdupq_n_u32(0);
        for (i, dst) in out.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let raw = vld1q_u8(state.as_ptr().cast::<u8>().add(i * 12));
            let lanes = vreinterpretq_u32_u8(vqtbl1q_u8(raw, shuffle));
            let values = vandq_u32(lanes, vdupq_n_u32(0x7f_ffff));
            vst1q_u32(dst.as_mut_ptr().cast(), values);
            largest = vmaxq_u32(largest, values);
        }
        vmaxvq_u32(largest)
    };
    largest < super::Q as u32
}

#[inline]
fn read_rate(state: &State1600, out: &mut [i32]) -> usize {
    let words = state[..RATE_WORDS].as_chunks::<3>().0;
    #[cfg(all(target_feature = "neon", target_endian = "little"))]
    if let Some(block) = out.first_chunk_mut::<56>() {
        if read_accepted_prefix(state, block) {
            return 56;
        }
    } else if let Some((prefix, tail)) = out.split_first_chunk_mut::<32>()
        && read_accepted_prefix(state, prefix)
    {
        // The 32 accepted candidates occupy exactly four 24-byte groups.
        // Rejections in earlier squeezes can leave additional output to fill.
        return if tail.is_empty() {
            32
        } else {
            32 + read_uniform_coefficients(words[4..].iter().copied(), tail)
        };
    }
    // A rejected prefix is replayed from the first candidate in stream order.
    // Only the returned number of coefficients is consumed by the caller.
    read_uniform_coefficients(words.iter().copied(), out)
}

/// Permute each full backend group and any remaining independent state.
#[inline]
fn permute_pair<B: Backend>(states: &mut [State1600; 2]) {
    #[cfg(all(target_os = "macos", target_endian = "little"))]
    if std::arch::is_aarch64_feature_detected!("sha3") {
        // SAFETY: the runtime feature check covers the assembly, and states
        // is exclusively borrowed and holds two contiguous 25-word states.
        #[allow(unsafe_code)]
        unsafe {
            iroha_mldsa_keccak_f1600x2_six(states.as_mut_ptr());
        }
        return;
    }
    let (pairs, tail) = ParState1600::<B>::slice_as_chunks_mut(states);
    pairs.iter_mut().for_each(B::get_par_f1600());
    tail.iter_mut().for_each(B::get_f1600());
}

#[cfg(all(target_os = "macos", target_endian = "little"))]
core::arch::global_asm!(include_str!("mldsa_keccak6.s"), options(raw));

#[cfg(all(target_os = "macos", target_endian = "little"))]
#[allow(unsafe_code)]
unsafe extern "C" {
    fn iroha_mldsa_keccak_f1600x2_six(states: *mut State1600);
}

struct RowPair<'a> {
    states: [State1600; 2],
    coefficients: &'a mut [[i32; N]; 2],
}

impl BackendClosure for RowPair<'_> {
    #[inline]
    fn call_once<B: Backend>(mut self) {
        let mut filled = [0; 2];
        while filled != [N; 2] {
            permute_pair::<B>(&mut self.states);
            for ((state, out), used) in self
                .states
                .iter()
                .zip(self.coefficients.iter_mut())
                .zip(&mut filled)
            {
                *used += read_rate(state, &mut out[*used..]);
            }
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

fn sample_pair(prefix: &State1600, first_row: usize, column: usize, out: &mut [[i32; N]; 2]) {
    let states = matrix_pair_states(prefix, first_row, column);
    Keccak::new().with_backend(RowPair {
        states,
        coefficients: out,
    });
}

// SHAKE256 absorbs 17 words per block. The simultaneous SHAKE128 matrix
// stream has its own rate, capacity, and padding.
const KEY_RATE: usize = 136;
const MIN_SQUEEZES: usize = N.div_ceil(RATE_WORDS * 8 / 3);
type Block = [u8; KEY_RATE];

/// Pad a two-block pure ML-DSA message representative. The zero prefix
/// allows the key digest to be supplied in the first eight state words.
pub(in super::super) fn pad_two_block_message(
    context: &[u8],
    message: &[u8],
    input: &mut [u8; 2 * KEY_RATE],
) -> bool {
    let Ok(context_len) = u8::try_from(context.len()) else {
        return false;
    };
    let message_start = 66 + usize::from(context_len);
    let Some(end) = message_start.checked_add(message.len()) else {
        return false;
    };
    if !(KEY_RATE..2 * KEY_RATE).contains(&end) {
        return false;
    }
    input[..65].fill(0);
    input[65] = context_len;
    input[66..message_start].copy_from_slice(context);
    input[message_start..end].copy_from_slice(message);
    input[end..].fill(0);
    input[end] = 0x1f;
    input[2 * KEY_RATE - 1] |= 0x80;
    true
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

/// Full blocks of a single SHAKE256 input, with padding only for a complete input.
struct HashBlocks<'a> {
    full: &'a [Block],
    last: Option<&'a Block>,
}

impl HashBlocks<'_> {
    fn len(&self) -> usize {
        self.full.len() + usize::from(self.last.is_some())
    }

    fn absorb_next(&mut self, state: &mut State1600) {
        let block = if let Some((block, rest)) = self.full.split_first() {
            self.full = rest;
            block
        } else {
            self.last.take().expect("scheduled a pending hash block")
        };
        absorb(state, block);
    }
}

/// Absorb h consecutive blocks alongside two independent matrix entries.
/// Splitting h into floor(h/2) and ceil(h/2) minimizes the longer remaining
/// squeeze chain when both entries take the usual five permutations.
struct ScheduledPair<'a, 'b> {
    hash: &'a mut State1600,
    blocks: &'a mut HashBlocks<'b>,
    states: [State1600; 2],
    out: &'a mut [[i32; N]; 2],
}

impl BackendClosure for ScheduledPair<'_, '_> {
    #[inline]
    fn call_once<B: Backend>(mut self) {
        let count = self.blocks.len().min(2 * MIN_SQUEEZES);
        let mut filled = [0; 2];
        let mut work = [*self.hash, self.states[0]];
        for (lane, used) in filled.iter_mut().enumerate() {
            work[1] = self.states[lane];
            for _ in 0..(count + lane) / 2 {
                self.blocks.absorb_next(&mut work[0]);
                permute_pair::<B>(&mut work);
                *used += read_rate(&work[1], &mut self.out[lane][*used..]);
            }
            self.states[lane] = work[1];
        }
        *self.hash = work[0];
        // Rejections can give the two streams different remaining lengths.
        while filled != [N; 2] {
            permute_pair::<B>(&mut self.states);
            for (lane, used) in filled.iter_mut().enumerate() {
                *used += read_rate(&self.states[lane], &mut self.out[lane][*used..]);
            }
        }
    }
}

/// Hash the encoded key, then absorb completed commitment rows alongside
/// expansion of the next two matrix rows. Each key is used for one signature.
pub(in super::super) fn commitment<const K: usize, const L: usize>(
    rho: &[u8; 32],
    response: &PolyVec<L>,
    key: &[u8],
    row_bytes: usize,
    prepare_message: impl FnOnce(&mut [u8; 2 * KEY_RATE]) -> bool,
    message_digest: impl Fn(&[u8; 64]) -> [u8; 64],
    mut pack_row: impl FnMut(usize, &mut super::Poly, &mut [u8]),
) -> [u8; 64] {
    const {
        assert!(K.is_multiple_of(2) && K <= 8 && L <= 7);
    }
    let prefix = matrix_prefix(rho);
    let mut hash = [0; 25];
    let mut transcript = [0; 64 + 1024];
    // These bytes will hold packed rows after the first pair finishes.
    let two_blocks = prepare_message(
        transcript[64..]
            .first_chunk_mut()
            .expect("the row buffer holds two SHAKE256 blocks"),
    );
    let mut absorbed = 0;
    let mut row = super::Poly::default();
    let mut coefficients = [[0; N]; 2];
    let (key_blocks, key_tail) = key.as_chunks::<KEY_RATE>();
    let key_padding = padded_tail(key_tail);
    let mut paired_mu = false;
    for pair in 0..K / 2 {
        let end = 64 + 2 * pair * row_bytes;
        let mut blocks = if pair == 0 {
            HashBlocks {
                full: key_blocks,
                last: Some(&key_padding),
            }
        } else {
            // Two hash blocks replace one two-state kernel call. Keep an odd
            // block for the next pair where another row can supply its partner.
            let full = transcript[absorbed..end].as_chunks::<KEY_RATE>().0;
            let even = full.len() & !1;
            absorbed += even * KEY_RATE;
            HashBlocks {
                full: &full[..even],
                last: None,
            }
        };
        let mut sums = [[0_i64; N]; 2];
        for (column, z) in response.polys.iter().enumerate() {
            // Once tr is complete, use a fresh SHAKE256 state for mu.
            // Both matrix streams still need their first squeeze here.
            let mut mu_blocks;
            let pending = if pair == 0 && column + 1 == L && blocks.len() == 0 && two_blocks {
                // Absorption XORs a zero prefix into the key digest already
                // resident in lanes 0..8. All other lanes start at zero.
                hash[8..].fill(0);
                mu_blocks = HashBlocks {
                    full: transcript[64..64 + 2 * KEY_RATE].as_chunks::<KEY_RATE>().0,
                    last: None,
                };
                paired_mu = true;
                &mut mu_blocks
            } else {
                &mut blocks
            };
            if pending.len() == 0 {
                sample_pair(&prefix, 2 * pair, column, &mut coefficients);
            } else {
                let states = matrix_pair_states(&prefix, 2 * pair, column);
                Keccak::new().with_backend(ScheduledPair {
                    hash: &mut hash,
                    blocks: pending,
                    states,
                    out: &mut coefficients,
                });
            }
            for (sum, poly) in sums.iter_mut().zip(&coefficients) {
                for ((acc, &a), &z) in sum.iter_mut().zip(poly).zip(&z.coeffs) {
                    *acc += i64::from(a) * i64::from(z);
                }
            }
        }
        debug_assert_eq!(blocks.len(), 0);
        if pair == 0 {
            let hash_output = digest(&hash);
            let mu = if paired_mu {
                hash_output
            } else {
                message_digest(&hash_output)
            };
            transcript[..64].copy_from_slice(&mu);
            hash = [0; 25];
        }
        for (lane, sum) in sums.iter().enumerate() {
            for (dst, &x) in row.coeffs.iter_mut().zip(sum) {
                *dst = montgomery_reduce(x);
            }
            let offset = end + lane * row_bytes;
            pack_row(
                2 * pair + lane,
                &mut row,
                &mut transcript[offset..offset + row_bytes],
            );
        }
    }
    let (full, tail) = transcript[absorbed..64 + K * row_bytes].as_chunks::<KEY_RATE>();
    Keccak::new().with_f1600(|permute| {
        for block in full {
            absorb(&mut hash, block);
            permute(&mut hash);
        }
        absorb(&mut hash, &padded_tail(tail));
        permute(&mut hash);
    });
    digest(&hash)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(all(target_os = "macos", target_endian = "little"))]
    #[test]
    fn six_round_groups_match_independent_full_permutations() {
        if !std::arch::is_aarch64_feature_detected!("sha3") {
            return;
        }
        let mut actual: [State1600; 2] = core::array::from_fn(|lane| {
            core::array::from_fn(|word| {
                let index = (25 * lane + word) as u64;
                index.wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ index.rotate_right(17)
            })
        });
        let mut expected = actual;
        for _ in 0..7 {
            Keccak::new().with_f1600(|permute| {
                for state in &mut expected {
                    permute(state);
                }
            });
            // SAFETY: the feature was checked above and actual holds two states.
            #[allow(unsafe_code)]
            unsafe {
                iroha_mldsa_keccak_f1600x2_six(actual.as_mut_ptr());
            }
            assert_eq!(actual, expected);
        }
    }

    #[test]
    fn two_block_message_matches_shake256_at_block_boundaries() {
        let tr = core::array::from_fn::<_, 64, _>(|i| (3 * i + 1) as u8);
        for (context_len, message_len) in [
            (0, 69),
            (0, 70),
            (5, 128),
            (70, 0),
            (0, 205),
            (205, 0),
            (0, 206),
            (255, 1024),
            (256, 0),
        ] {
            let context = vec![0xa5; context_len];
            let message = vec![0x3c; message_len];
            let mut buffer = [0x7d; 2 * KEY_RATE];
            let eligible = pad_two_block_message(&context, &message, &mut buffer);
            let input_len = 66 + context_len + message_len;
            assert_eq!(eligible, (KEY_RATE..2 * KEY_RATE).contains(&input_len));
            if eligible {
                let mut hash = [0; 25];
                for (word, bytes) in hash.iter_mut().zip(tr.as_chunks::<8>().0) {
                    *word = u64::from_le_bytes(*bytes);
                }
                Keccak::new().with_f1600(|permute| {
                    for block in buffer.as_chunks::<KEY_RATE>().0 {
                        absorb(&mut hash, block);
                        permute(&mut hash);
                    }
                });
                let mut expected = [0; 64];
                super::super::super::backend::shake256_into(
                    &mut expected,
                    &[&tr, &[0, context_len as u8], &context, &message],
                );
                assert_eq!(digest(&hash), expected);
            }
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
                };
                let mut hash = [0; 25];
                let mut out = [[0; N]; 2];
                Keccak::new().with_backend(ScheduledPair {
                    hash: &mut hash,
                    blocks: &mut blocks,
                    states: matrix_pair_states(&prefix, 2, 1),
                    out: &mut out,
                });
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
    fn paired_rows_match_independent_shake_readers_including_rejections() {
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
