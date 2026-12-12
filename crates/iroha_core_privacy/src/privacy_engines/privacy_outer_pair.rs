//! Paired SHA3-384 owner for initial row commitments.
//!
//! Two rows framed after one cached public prefix share every Keccak-f\[1600\]
//! permutation through `fastpq_prover::keccak_permute_pair_v1`: the two-state
//! kernel where the CPU reports `FEAT_SHA3`, and the portable permutation of each
//! lane on every other CPU and build. Framing, SHA3 padding and the 48-byte
//! squeeze are byte-identical to the scalar owner on every backend.

use super::{
    PRIVACY_OUTER_DIGEST_BYTES_V1, PrivacyOuterDigestV1, PrivacyOuterDomainPrefixV1,
    PrivacyOuterLastFieldStreamErrorV1, PrivacyOuterLastFieldStreamV1, Sha3_384,
};
use sha3::digest::common::hazmat::{SerializableState, SerializedState};
use zeroize::{Zeroize, Zeroizing};

/// SHA3-384 sponge rate.
const RATE_BYTES: usize = 104;
/// Serialized SHA3 state: 25 little-endian lanes, then the absorbed rate position.
const SERIALIZED_BYTES: usize = 201;
/// SHA3 domain suffix with the first padding bit, XORed at the final position.
const SHA3_PAD_FIRST_V1: u64 = 0x06;
/// Closing padding bit, XORed into the last rate byte.
const SHA3_PAD_LAST_V1: u64 = 0x80;
pub(crate) type PairErrorV1 = (usize, PrivacyOuterLastFieldStreamErrorV1);

/// Clearing public serialized-state format, without a hybrid-array feature assumption.
struct SerializedSpongeV1(SerializedState<Sha3_384>);
impl Drop for SerializedSpongeV1 {
    fn drop(&mut self) {
        self.0.as_mut_slice().zeroize();
        #[cfg(test)]
        tests::observe_clear_v1(self.0.iter().all(|&byte| byte == 0));
    }
}

/// Cached public frame prefix in Keccak lanes, read once per commitment.
///
/// Every pair of the commitment starts from these lanes, so no pair clones,
/// serializes or reconstructs a scalar SHA3 owner.
pub(crate) struct PrivacyOuterPairPrefixV1 {
    lanes: [u64; 25],
    position: usize,
    prefix_bytes: usize,
}

/// Two identically framed row streams with no caller-supplied sponge state.
pub(crate) struct PrivacyOuterLastFieldPairV1 {
    state: [[u64; 25]; 2],
    position: usize,
    remaining: [usize; 2],
}

impl PrivacyOuterDomainPrefixV1 {
    /// Read the cached public prefix into Keccak lanes for every pair of one commitment.
    pub(crate) fn pair_prefix_v1(
        &self,
    ) -> Result<PrivacyOuterPairPrefixV1, PrivacyOuterLastFieldStreamErrorV1> {
        let invalid = PrivacyOuterLastFieldStreamErrorV1::FramingLimitExceeded;
        // Install clearing custody before the first lane is copied.
        let mut prefix = PrivacyOuterPairPrefixV1 {
            lanes: [0; 25],
            position: 0,
            prefix_bytes: self.prefix_bytes,
        };
        let encoded = SerializedSpongeV1(self.state.inner.serialize());
        let Some((&position, lanes)) = encoded.0.split_last() else {
            return Err(invalid);
        };
        let position = usize::from(position);
        if encoded.0.len() != SERIALIZED_BYTES || position >= RATE_BYTES {
            return Err(invalid);
        }
        for (word, bytes) in prefix.lanes.iter_mut().zip(lanes.as_chunks::<8>().0) {
            *word = u64::from_le_bytes(*bytes);
        }
        prefix.position = position;
        Ok(prefix)
    }

    /// Frame two rows with their original public row coordinates.
    ///
    /// Owners that build many pairs read [`Self::pair_prefix_v1`] once instead.
    pub(crate) fn last_field_pair_at_with_counter_v1(
        &self,
        indices: [u64; 2],
        counter: u64,
        prefix_fields: &[&[u8]],
        final_field_len: usize,
    ) -> Result<PrivacyOuterLastFieldPairV1, PairErrorV1> {
        self.pair_prefix_v1()
            .map_err(|error| (0, error))?
            .last_field_pair_at_with_counter_v1(indices, counter, prefix_fields, final_field_len)
    }
}

/// Public SHA3-384 grinding frame with the index left at zero. XOR absorption
/// lets every trial insert only its own eight nonce bytes before permutation.
pub(crate) struct PrivacyOuterNoncePairV1 {
    first: Zeroizing<[u64; 25]>,
    tail: Option<Zeroizing<[u64; 25]>>,
    position: usize,
}

impl PrivacyOuterNoncePairV1 {
    /// The first big-endian digest word for each nonce, as read by the verifier.
    pub(crate) fn leading_words_v1(&self, nonces: [u64; 2]) -> [u64; 2] {
        let bytes = nonces.map(u64::to_be_bytes);
        let first_len = (RATE_BYTES - self.position).min(8);
        let mut states = Zeroizing::new([*self.first; 2]);
        for (state, nonce) in states.iter_mut().zip(&bytes) {
            absorb_bytes_v1(state, self.position, &nonce[..first_len]);
        }
        fastpq_prover::keccak_permute_pair_v1(&mut states);
        if let Some(tail) = &self.tail {
            for (state, nonce) in states.iter_mut().zip(&bytes) {
                for (dst, src) in state[..RATE_BYTES / 8].iter_mut().zip(tail.iter()) {
                    *dst ^= src;
                }
                absorb_bytes_v1(state, 0, &nonce[first_len..]);
            }
            fastpq_prover::keccak_permute_pair_v1(&mut states);
        }
        [states[0][0].swap_bytes(), states[1][0].swap_bytes()]
    }
}

impl PrivacyOuterPairPrefixV1 {
    /// Prepare the one-field grinding frame through SHA3 padding. The 76-byte
    /// suffix can complete at most one rate block before its final padded block.
    pub(crate) fn nonce_frame_v1(&self, seed: &PrivacyOuterDigestV1) -> PrivacyOuterNoncePairV1 {
        // Zero index, zero counter, one ordered field, its byte length, then its payload.
        const FIELD_OFFSET: usize = 8 + 8 + 4 + 8;
        let mut suffix = [0_u8; FIELD_OFFSET + PRIVACY_OUTER_DIGEST_BYTES_V1];
        suffix[16..20].copy_from_slice(&1_u32.to_be_bytes());
        suffix[20..FIELD_OFFSET]
            .copy_from_slice(&(PRIVACY_OUTER_DIGEST_BYTES_V1 as u64).to_be_bytes());
        suffix[FIELD_OFFSET..].copy_from_slice(seed.as_bytes());

        let available = RATE_BYTES - self.position;
        let split = available.min(suffix.len());
        let mut first = Zeroizing::new(self.lanes);
        absorb_bytes_v1(&mut first, self.position, &suffix[..split]);
        let mut tail = (available <= suffix.len()).then(|| Zeroizing::new([0_u64; 25]));
        let (final_block, end) = if let Some(last) = tail.as_mut() {
            absorb_bytes_v1(last, 0, &suffix[split..]);
            (last, suffix.len() - split)
        } else {
            (&mut first, self.position + split)
        };
        xor_sha3_padding_v1(final_block, end);
        PrivacyOuterNoncePairV1 {
            first,
            tail,
            position: self.position,
        }
    }

    /// Hash adjacent Merkle parents with one Keccak permutation per pair of rate blocks.
    /// Every parent has exactly two 48-byte child fields and counter zero.
    pub(crate) fn merkle_parents_v1(
        &self,
        first_index: u64,
        children: &[PrivacyOuterDigestV1; 4],
    ) -> [PrivacyOuterDigestV1; 2] {
        const DIGEST: usize = PRIVACY_OUTER_DIGEST_BYTES_V1;
        const LEFT: usize = 8 + 8 + 4 + 8;
        const RIGHT: usize = LEFT + DIGEST + 8;
        const FRAME: [u8; RIGHT + DIGEST] = {
            let mut bytes = [0; RIGHT + DIGEST];
            bytes[19] = 2;
            bytes[LEFT - 1] = DIGEST as u8;
            bytes[RIGHT - 1] = DIGEST as u8;
            bytes
        };
        let frames = core::array::from_fn::<_, 2, _>(|lane| {
            let mut bytes = FRAME;
            bytes[..8].copy_from_slice(&(first_index + lane as u64).to_be_bytes());
            bytes[LEFT..LEFT + DIGEST].copy_from_slice(children[2 * lane].as_bytes());
            bytes[RIGHT..].copy_from_slice(children[2 * lane + 1].as_bytes());
            bytes
        });
        let mut pair = PrivacyOuterLastFieldPairV1 {
            state: [self.lanes; 2],
            position: self.position,
            remaining: [0; 2],
        };
        pair.absorb_v1([&frames[0], &frames[1]]);
        let mut digests = [PrivacyOuterDigestV1::default(); 2];
        pair.finalize_into_v1(&mut digests)
            .expect("complete fixed-length Merkle frames");
        digests
    }

    /// Frame two rows exactly as two scalar final-field streams; only the indices differ.
    pub(crate) fn last_field_pair_at_with_counter_v1(
        &self,
        indices: [u64; 2],
        counter: u64,
        prefix_fields: &[&[u8]],
        final_field_len: usize,
    ) -> Result<PrivacyOuterLastFieldPairV1, PairErrorV1> {
        // The scalar owner's checked framing arithmetic, before any lane is written.
        let invalid = (0, PrivacyOuterLastFieldStreamErrorV1::FramingLimitExceeded);
        let count = prefix_fields.len().checked_add(1).ok_or(invalid)?;
        let count = u32::try_from(count).map_err(|_| invalid)?;
        let final_length = u64::try_from(final_field_len).map_err(|_| invalid)?;
        let mut bytes = self.prefix_bytes.checked_add(4).ok_or(invalid)?;
        for field in prefix_fields {
            u64::try_from(field.len()).map_err(|_| invalid)?;
            bytes = bytes
                .checked_add(8)
                .and_then(|n| n.checked_add(field.len()))
                .ok_or(invalid)?;
        }
        bytes
            .checked_add(8)
            .and_then(|n| n.checked_add(final_field_len))
            .ok_or(invalid)?;
        // Install clearing custody before the prefix lanes are copied.
        let mut owner = PrivacyOuterLastFieldPairV1 {
            state: [[0; 25]; 2],
            position: 0,
            remaining: [0; 2],
        };
        for state in &mut owner.state {
            state.copy_from_slice(&self.lanes);
        }
        owner.position = self.position;
        owner.absorb_v1([&indices[0].to_be_bytes(), &indices[1].to_be_bytes()]);
        owner.absorb_both_v1(&counter.to_be_bytes());
        owner.absorb_both_v1(&count.to_be_bytes());
        for field in prefix_fields {
            owner.absorb_both_v1(&(field.len() as u64).to_be_bytes());
            owner.absorb_both_v1(field);
        }
        owner.absorb_both_v1(&final_length.to_be_bytes());
        owner.remaining = [final_field_len; 2];
        Ok(owner)
    }
}

impl PrivacyOuterLastFieldPairV1 {
    /// Absorb equal-length lane inputs, permuting both lanes together at each full rate.
    fn absorb_v1(&mut self, input: [&[u8]; 2]) {
        debug_assert_eq!(input[0].len(), input[1].len());
        let mut consumed = 0;
        while consumed < input[0].len() {
            let count = (RATE_BYTES - self.position).min(input[0].len() - consumed);
            for (state, bytes) in self.state.iter_mut().zip(input) {
                absorb_bytes_v1(state, self.position, &bytes[consumed..consumed + count]);
            }
            self.position += count;
            consumed += count;
            if self.position == RATE_BYTES {
                fastpq_prover::keccak_permute_pair_v1(&mut self.state);
                self.position = 0;
            }
        }
    }

    /// Absorb one public framing field into both lanes.
    fn absorb_both_v1(&mut self, bytes: &[u8]) {
        self.absorb_v1([bytes, bytes]);
    }

    /// Check both row refusals before mutating either original row state.
    pub(crate) fn update_v1(&mut self, input: [&[u8]; 2]) -> Result<(), PairErrorV1> {
        for lane in 0..2 {
            if self.remaining[lane] == usize::MAX {
                return Err((
                    lane,
                    PrivacyOuterLastFieldStreamErrorV1::FramingLimitExceeded,
                ));
            }
            if input[lane].len() > self.remaining[lane] {
                return Err((
                    lane,
                    PrivacyOuterLastFieldStreamErrorV1::InputOverrun {
                        remaining: self.remaining[lane],
                        supplied: input[lane].len(),
                    },
                ));
            }
        }
        if input[0].len() != input[1].len() {
            return Err((1, PrivacyOuterLastFieldStreamErrorV1::FramingLimitExceeded));
        }
        self.absorb_v1(input);
        for lane in 0..2 {
            self.remaining[lane] -= input[lane].len();
        }
        Ok(())
    }

    /// Pad, permute and squeeze both lanes into the caller's tile after both lane checks.
    ///
    /// SHA3 padding closes the final block, one paired permutation follows, and each
    /// 48-byte digest is the first six little-endian lanes; the state is then wiped
    /// and the owner permanently sealed.
    pub(crate) fn finalize_into_v1(
        &mut self,
        output: &mut [PrivacyOuterDigestV1; 2],
    ) -> Result<(), PairErrorV1> {
        for lane in 0..2 {
            if self.remaining[lane] != 0 {
                return Err((
                    lane,
                    PrivacyOuterLastFieldStreamErrorV1::InputUnderrun {
                        remaining: self.remaining[lane],
                    },
                ));
            }
        }
        if self.position >= RATE_BYTES {
            return Err((0, PrivacyOuterLastFieldStreamErrorV1::FramingLimitExceeded));
        }
        let position = self.position;
        for state in &mut self.state {
            xor_sha3_padding_v1(state, position);
        }
        fastpq_prover::keccak_permute_pair_v1(&mut self.state);
        for (state, target) in self.state.iter().zip(output.iter_mut()) {
            let mut digest = [0_u8; PRIVACY_OUTER_DIGEST_BYTES_V1];
            for (bytes, word) in digest.as_chunks_mut::<8>().0.iter_mut().zip(state) {
                *bytes = word.to_le_bytes();
            }
            *target = PrivacyOuterDigestV1::from_bytes(digest);
        }
        self.state.zeroize();
        self.position.zeroize();
        self.remaining = [usize::MAX; 2];
        Ok(())
    }
}

impl Drop for PrivacyOuterPairPrefixV1 {
    fn drop(&mut self) {
        self.lanes.zeroize();
        self.position.zeroize();
        #[cfg(test)]
        tests::observe_clear_v1(self.lanes.iter().all(|&word| word == 0) && self.position == 0);
    }
}

impl Drop for PrivacyOuterLastFieldPairV1 {
    fn drop(&mut self) {
        self.state.zeroize();
        self.position.zeroize();
        self.remaining.zeroize();
        #[cfg(test)]
        tests::observe_clear_v1(
            self.state.iter().flatten().all(|&word| word == 0)
                && self.position == 0
                && self.remaining == [0; 2],
        );
    }
}

/// SHA3 delimited suffix and closing bit in the final rate block.
fn xor_sha3_padding_v1(state: &mut [u64; 25], position: usize) {
    state[position / 8] ^= SHA3_PAD_FIRST_V1 << (8 * (position % 8));
    state[(RATE_BYTES - 1) / 8] ^= SHA3_PAD_LAST_V1 << (8 * ((RATE_BYTES - 1) % 8));
}

/// Explicit byte encoding; all callers supply one bounded portion of the rate.
fn absorb_bytes_v1(state: &mut [u64; 25], mut position: usize, mut bytes: &[u8]) {
    while position % 8 != 0 && !bytes.is_empty() {
        state[position / 8] ^= u64::from(bytes[0]) << (8 * (position % 8));
        position += 1;
        bytes = &bytes[1..];
    }
    let (words, tail) = bytes.as_chunks::<8>();
    for word in words {
        state[position / 8] ^= u64::from_le_bytes(*word);
        position += 8;
    }
    for &byte in tail {
        state[position / 8] ^= u64::from(byte) << (8 * (position % 8));
        position += 1;
    }
}

/// Fixed per-pair construction and finalization workspace charged by row-state owners.
///
/// Construction from a domain prefix holds one pair prefix and its serialized scratch
/// next to the pair, and finalization works in place; the charge below covers that
/// peak with margin.
pub(crate) const fn paired_stream_workspace_bytes_v1() -> usize {
    2 * size_of::<PrivacyOuterLastFieldStreamV1>()
        + size_of::<PrivacyOuterLastFieldPairV1>()
        + 2 * size_of::<SerializedSpongeV1>()
        + 256
}
const _: () = assert!(
    size_of::<PrivacyOuterPairPrefixV1>()
        + size_of::<SerializedSpongeV1>()
        + size_of::<PrivacyOuterLastFieldPairV1>()
        <= paired_stream_workspace_bytes_v1()
);
#[cfg(test)]
impl PrivacyOuterLastFieldPairV1 {
    pub(crate) fn corrupt_remaining_v1(&mut self, lane: usize, bytes: usize) {
        self.remaining[lane] = self.remaining[lane].checked_sub(bytes).unwrap();
    }
}

#[cfg(test)]
mod tests {
    use super::super::{PrivacyOuterDomainV1, PrivacyOuterProofFamilyV1, PrivacyOuterProofScopeV1};
    use super::*;
    use sha3::Digest as _;
    use zeroize::Zeroizing;

    thread_local! { static CLEARS: std::cell::RefCell<Option<Vec<bool>>> = const { std::cell::RefCell::new(None) }; }
    pub(super) fn observe_clear_v1(clean: bool) {
        CLEARS.with_borrow_mut(|slot| {
            if let Some(values) = slot {
                values.push(clean);
            }
        });
    }
    fn prefix_v1(instance: bool) -> PrivacyOuterDomainPrefixV1 {
        PrivacyOuterDomainPrefixV1::new(PrivacyOuterDomainV1 {
            catalog: &[17; 32],
            protocol: b"pair-test-protocol",
            profile: b"pair-test-profile",
            proof_scope: instance.then_some(PrivacyOuterProofScopeV1 {
                nonce: [29; 32],
                family: PrivacyOuterProofFamilyV1::Main,
            }),
            role: b"pair-test-role",
            phase: b"vector-row-leaf",
            level: 0,
            index: 0,
            counter: 0,
        })
        .unwrap()
    }
    /// The complete frame of `prefix_v1`, encoded independently of every production writer.
    fn frame_bytes_v1(instance: bool, index: u64, counter: u64, fields: &[&[u8]]) -> Vec<u8> {
        let mut profile = b"pair-test-profile".to_vec();
        if instance {
            profile.extend_from_slice(b"\0X5I1");
            profile.push(PrivacyOuterProofFamilyV1::Main as u8);
            profile.extend_from_slice(&[29; 32]);
        }
        let mut frame = b"iroha:privacy:stark:sha3-384:frame:v1\0".to_vec();
        frame.extend_from_slice(&[17; 32]);
        for label in [
            b"pair-test-protocol".as_slice(),
            &profile,
            b"pair-test-role",
            b"vector-row-leaf",
        ] {
            frame.extend_from_slice(&u16::try_from(label.len()).unwrap().to_be_bytes());
            frame.extend_from_slice(label);
        }
        for coordinate in [0, index, counter] {
            frame.extend_from_slice(&coordinate.to_be_bytes());
        }
        frame.extend_from_slice(&u32::try_from(fields.len()).unwrap().to_be_bytes());
        for field in fields {
            frame.extend_from_slice(&u64::try_from(field.len()).unwrap().to_be_bytes());
            frame.extend_from_slice(field);
        }
        frame
    }

    #[test]
    fn adjacent_merkle_parents_match_scalar_frames_at_every_rate_offset() {
        let children = core::array::from_fn(|j| {
            PrivacyOuterDigestV1::from_bytes(core::array::from_fn(|i| (i * 3 + j * 51) as u8))
        });
        let mut visited = [false; RATE_BYTES];
        for extra in 0..RATE_BYTES {
            let role = vec![b'm'; 1 + extra];
            let prefix = PrivacyOuterDomainPrefixV1::new(PrivacyOuterDomainV1 {
                catalog: &[17; 32],
                protocol: b"test",
                profile: b"profile",
                proof_scope: None,
                role: &role,
                phase: b"merkle-node",
                level: 3,
                index: 0,
                counter: 0,
            })
            .unwrap();
            let pair = prefix.pair_prefix_v1().unwrap();
            visited[pair.position] = true;
            for index in [0, 255, u64::MAX - 1] {
                let expected = core::array::from_fn(|j| {
                    prefix
                        .hash_at_with_counter(
                            index + j as u64,
                            0,
                            &[children[2 * j].as_bytes(), children[2 * j + 1].as_bytes()],
                        )
                        .unwrap()
                });
                assert_eq!(pair.merkle_parents_v1(index, &children), expected);
            }
        }
        assert!(visited.into_iter().all(|seen| seen));
    }

    /// Keccak-f\[1600\] from FIPS 202, written for these tests only. It shares no code with the
    /// `keccak` crate backends that `sha3` and `fastpq_prover` use.
    fn portable_keccak_f1600_v1(state: &mut [u64; 25]) {
        const ROUND_CONSTANTS: [u64; 24] = [
            0x0000_0000_0000_0001,
            0x0000_0000_0000_8082,
            0x8000_0000_0000_808a,
            0x8000_0000_8000_8000,
            0x0000_0000_0000_808b,
            0x0000_0000_8000_0001,
            0x8000_0000_8000_8081,
            0x8000_0000_0000_8009,
            0x0000_0000_0000_008a,
            0x0000_0000_0000_0088,
            0x0000_0000_8000_8009,
            0x0000_0000_8000_000a,
            0x0000_0000_8000_808b,
            0x8000_0000_0000_008b,
            0x8000_0000_0000_8089,
            0x8000_0000_0000_8003,
            0x8000_0000_0000_8002,
            0x8000_0000_0000_0080,
            0x0000_0000_0000_800a,
            0x8000_0000_8000_000a,
            0x8000_0000_8000_8081,
            0x8000_0000_0000_8080,
            0x0000_0000_8000_0001,
            0x8000_0000_8000_8008,
        ];
        // Rotation offsets r[x + 5y] of FIPS 202, section 3.2.2.
        const ROTATION: [u32; 25] = [
            0, 1, 62, 28, 27, 36, 44, 6, 55, 20, 3, 10, 43, 25, 39, 41, 45, 15, 21, 8, 18, 2, 61,
            56, 14,
        ];
        for round_constant in ROUND_CONSTANTS {
            let parity = core::array::from_fn::<u64, 5, _>(|x| {
                (0..5).fold(0, |sum, y| sum ^ state[x + 5 * y])
            });
            for x in 0..5 {
                let theta = parity[(x + 4) % 5] ^ parity[(x + 1) % 5].rotate_left(1);
                for y in 0..5 {
                    state[x + 5 * y] ^= theta;
                }
            }
            let mut moved = [0_u64; 25];
            for x in 0..5 {
                for y in 0..5 {
                    moved[y + 5 * ((2 * x + 3 * y) % 5)] =
                        state[x + 5 * y].rotate_left(ROTATION[x + 5 * y]);
                }
            }
            for x in 0..5 {
                for y in 0..5 {
                    state[x + 5 * y] = moved[x + 5 * y]
                        ^ (!moved[(x + 1) % 5 + 5 * y] & moved[(x + 2) % 5 + 5 * y]);
                }
            }
            state[0] ^= round_constant;
        }
    }

    /// SHA3-384 over [`portable_keccak_f1600_v1`], absorbing one byte at a time.
    fn portable_sha3_384_v1(bytes: &[u8]) -> PrivacyOuterDigestV1 {
        let mut state = [0_u64; 25];
        let mut position = 0;
        for &byte in bytes {
            state[position / 8] ^= u64::from(byte) << (8 * (position % 8));
            position += 1;
            if position == RATE_BYTES {
                portable_keccak_f1600_v1(&mut state);
                position = 0;
            }
        }
        state[position / 8] ^= 0x06 << (8 * (position % 8));
        state[(RATE_BYTES - 1) / 8] ^= 0x80 << (8 * ((RATE_BYTES - 1) % 8));
        portable_keccak_f1600_v1(&mut state);
        PrivacyOuterDigestV1::from_bytes(core::array::from_fn(|i| {
            state[i / 8].to_le_bytes()[i % 8]
        }))
    }

    /// The backend that `keccak` 0.2 dispatches to in this build on this CPU.
    ///
    /// It mirrors `Keccak::with_backend`: the build-wide `keccak_backend` cfg when one is set,
    /// otherwise the SHA3 extension on `aarch64` when the CPU reports it, otherwise software.
    // `keccak_backend` is the `keccak` crate's own cfg, which this workspace does not declare.
    #[allow(unexpected_cfgs)]
    fn selected_keccak_backend_v1() -> &'static str {
        if cfg!(any(
            keccak_backend = "simd128",
            keccak_backend = "simd256",
            keccak_backend = "simd512"
        )) {
            return "simd";
        }
        if cfg!(keccak_backend = "aarch64_sha3") {
            return "aarch64_sha3";
        }
        if cfg!(keccak_backend = "soft") {
            return "soft";
        }
        #[cfg(all(target_arch = "aarch64", not(target_abi = "softfloat")))]
        if std::arch::is_aarch64_feature_detected!("sha3") {
            return "aarch64_sha3";
        }
        "soft"
    }

    /// Paired Merkle parents against SHA3-384 computed without the `keccak` crate.
    ///
    /// A test cannot choose the `keccak` backend: the build-wide `keccak_backend` cfg selects
    /// one, and without it the CPU does. This test checks the backend that its build and its
    /// machine select, in the paired kernel and in the scalar `sha3` path, and prints its name;
    /// a build with `--cfg keccak_backend="soft"` checks the software permutation on any CPU.
    #[test]
    fn merkle_parents_match_portable_sha3_384_on_the_selected_keccak_backend() {
        let backend = selected_keccak_backend_v1();
        println!("keccak backend selected: {backend}");
        // The reference is SHA3-384 itself over the first three rate blocks.
        for length in 0..=3 * RATE_BYTES + 1 {
            let bytes = (0..length)
                .map(|i| (i * 7 + length) as u8)
                .collect::<Vec<_>>();
            assert_eq!(
                portable_sha3_384_v1(&bytes),
                PrivacyOuterDigestV1::from_bytes(Sha3_384::digest(&bytes).into()),
                "length {length}"
            );
        }
        // The paired kernel permutes each lane exactly as the reference does.
        for seed in [0_u64, 1, 17, u64::MAX] {
            let mut states = [[0_u64; 25]; 2];
            for (index, word) in states.iter_mut().flatten().enumerate() {
                *word = seed.wrapping_add((index as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15));
            }
            let mut expected = states;
            expected.iter_mut().for_each(portable_keccak_f1600_v1);
            fastpq_prover::keccak_permute_pair_v1(&mut states);
            assert_eq!(states, expected, "seed {seed}");
        }
        let children: [PrivacyOuterDigestV1; 4] = core::array::from_fn(|j| {
            PrivacyOuterDigestV1::from_bytes(core::array::from_fn(|i| (i * 5 + j * 37 + 1) as u8))
        });
        let mut visited = [false; RATE_BYTES];
        for extra in 0..RATE_BYTES {
            let role = vec![b'p'; 1 + extra];
            let prefix = PrivacyOuterDomainPrefixV1::new(PrivacyOuterDomainV1 {
                catalog: &[23; 32],
                protocol: b"test",
                profile: b"profile",
                proof_scope: None,
                role: &role,
                phase: b"merkle-node",
                level: 5,
                index: 0,
                counter: 0,
            })
            .unwrap();
            let pair = prefix.pair_prefix_v1().unwrap();
            visited[pair.position] = true;
            for first in [0, 2, 254, u64::MAX - 1] {
                let parents = pair.merkle_parents_v1(first, &children);
                for (lane, parent) in parents.into_iter().enumerate() {
                    let index = first + lane as u64;
                    let fields: [&[u8]; 2] = [
                        children[2 * lane].as_bytes(),
                        children[2 * lane + 1].as_bytes(),
                    ];
                    // The frame `hash_at_with_counter` hashes, written out independently.
                    let mut frame = b"iroha:privacy:stark:sha3-384:frame:v1\0".to_vec();
                    frame.extend_from_slice(&[23; 32]);
                    for label in [b"test".as_slice(), b"profile", &role, b"merkle-node"] {
                        frame.extend_from_slice(&u16::try_from(label.len()).unwrap().to_be_bytes());
                        frame.extend_from_slice(label);
                    }
                    for coordinate in [5, index, 0_u64] {
                        frame.extend_from_slice(&coordinate.to_be_bytes());
                    }
                    frame.extend_from_slice(&2_u32.to_be_bytes());
                    for field in fields {
                        frame.extend_from_slice(&(field.len() as u64).to_be_bytes());
                        frame.extend_from_slice(field);
                    }
                    let expected = portable_sha3_384_v1(&frame);
                    assert_eq!(
                        parent, expected,
                        "rate offset {}, parent {index}",
                        pair.position
                    );
                    assert_eq!(
                        prefix.hash_at_with_counter(index, 0, &fields).unwrap(),
                        expected,
                        "scalar owner at rate offset {}, parent {index}",
                        pair.position
                    );
                }
            }
        }
        assert!(visited.into_iter().all(|seen| seen));
    }

    #[test]
    fn prepared_nonce_words_match_scalar_hash_at_every_rate_offset() {
        let seed = PrivacyOuterDigestV1::from_bytes(core::array::from_fn(|i| (i * 3) as u8));
        let mut visited = [false; RATE_BYTES];
        for extra in 0..RATE_BYTES {
            let role = vec![b'n'; 1 + extra];
            let prefix = PrivacyOuterDomainPrefixV1::new(PrivacyOuterDomainV1 {
                catalog: &[11; 32],
                protocol: b"nonce-test",
                profile: b"profile",
                proof_scope: None,
                role: &role,
                phase: b"proof-of-work-nonce",
                level: 0,
                index: 0,
                counter: 0,
            })
            .unwrap();
            let pair_prefix = prefix.pair_prefix_v1().unwrap();
            visited[pair_prefix.position] = true;
            let frame = pair_prefix.nonce_frame_v1(&seed);
            for nonces in [[0, 1], [255, 256], [0x0102_0304_0506_0708, u64::MAX]] {
                let expected = nonces.map(|index| {
                    let hash = prefix
                        .hash_at_with_counter(index, 0, &[seed.as_bytes()])
                        .unwrap();
                    u64::from_be_bytes(hash.as_bytes()[..8].try_into().unwrap())
                });
                assert_eq!(
                    frame.leading_words_v1(nonces),
                    expected,
                    "rate offset {}",
                    pair_prefix.position
                );
            }
        }
        assert!(visited.into_iter().all(|value| value));
    }

    #[test]
    fn paired_sponge_matches_sha3_384_frames_around_block_boundaries() {
        for instance in [false, true] {
            let prefix = prefix_v1(instance);
            let pair_prefix = prefix.pair_prefix_v1().unwrap();
            // The public prefix field moves the final field's first byte through every
            // rate offset; the final lengths straddle word and block boundaries.
            for extra in 0..RATE_BYTES {
                let field = vec![0xa5_u8; extra];
                for bytes in [
                    0, 1, 7, 8, 9, 55, 56, 57, 103, 104, 105, 207, 208, 209, 311, 312, 313, 1000,
                ] {
                    let indices = [2 * extra as u64, 2 * extra as u64 + 1];
                    let payloads = [0_usize, 1].map(|lane| {
                        (0..bytes)
                            .map(|index| (index * 13 + lane * 101 + extra) as u8)
                            .collect::<Vec<_>>()
                    });
                    let expected = [0, 1].map(|lane| {
                        PrivacyOuterDigestV1::from_bytes(
                            Sha3_384::digest(frame_bytes_v1(
                                instance,
                                indices[lane],
                                65_535,
                                &[&field, &payloads[lane]],
                            ))
                            .into(),
                        )
                    });
                    for owner in [
                        pair_prefix.last_field_pair_at_with_counter_v1(
                            indices,
                            65_535,
                            &[&field],
                            bytes,
                        ),
                        prefix.last_field_pair_at_with_counter_v1(
                            indices,
                            65_535,
                            &[&field],
                            bytes,
                        ),
                    ] {
                        let mut owner = owner.unwrap();
                        owner
                            .update_v1([payloads[0].as_slice(), payloads[1].as_slice()])
                            .unwrap();
                        let mut output = [PrivacyOuterDigestV1::default(); 2];
                        owner.finalize_into_v1(&mut output).unwrap();
                        assert_eq!(output, expected, "extra={extra} bytes={bytes}");
                    }
                }
            }
        }
    }

    #[test]
    fn paired_stream_complete_original_framing_rate_split_and_terminal_parity() {
        for instance in [false, true] {
            let prefix = prefix_v1(instance);
            for extra in 0..RATE_BYTES {
                let field = Zeroizing::new(vec![37_u8; extra]);
                for bytes in [0, 1, 7, 8, 63, 64, 103, 104, 105, 207, 208, 209, 1024] {
                    for chunk in [1, 7, 64, 137] {
                        let mut paired = prefix
                            .last_field_pair_at_with_counter_v1([11, 29], 65535, &[&field], bytes)
                            .unwrap();
                        let mut scalar = [11, 29].map(|row| {
                            prefix
                                .last_field_stream_at_with_counter(row, 65535, &[&field], bytes)
                                .unwrap()
                        });
                        let input = [0, 1].map(|lane| {
                            Zeroizing::new(
                                (0..bytes)
                                    .map(|index| (index * 31 + lane * 47) as u8)
                                    .collect::<Vec<_>>(),
                            )
                        });
                        for first in (0..bytes).step_by(chunk) {
                            let end = bytes.min(first + chunk);
                            let slices = [&input[0][first..end], &input[1][first..end]];
                            for (stream, data) in scalar.iter_mut().zip(slices) {
                                stream.update(data).unwrap();
                            }
                            paired.update_v1(slices).unwrap();
                        }
                        let mut output = [PrivacyOuterDigestV1::default(); 2];
                        paired.finalize_into_v1(&mut output).unwrap();
                        assert_eq!(
                            output,
                            scalar.each_mut().map(|s| s.finalize_in_place_v1().unwrap())
                        );
                        assert!(paired.state.iter().flatten().all(|&v| v == 0));
                        assert_eq!(paired.position, 0);
                        assert_eq!(
                            paired.update_v1([&[], &[]]),
                            Err((0, PrivacyOuterLastFieldStreamErrorV1::FramingLimitExceeded))
                        );
                        assert_eq!(
                            paired.finalize_into_v1(&mut output),
                            Err((
                                0,
                                PrivacyOuterLastFieldStreamErrorV1::InputUnderrun {
                                    remaining: usize::MAX
                                }
                            ))
                        );
                        for value in &mut output {
                            value.zeroize_v1();
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn paired_stream_refusal_precedence_and_private_custody_on_error_and_unwind() {
        for unwind in [false, true] {
            CLEARS.set(Some(Vec::new()));
            let result = std::panic::catch_unwind(|| {
                let prefix = prefix_v1(true);
                let mut paired = prefix
                    .last_field_pair_at_with_counter_v1([0, 1], 7, &[], 8)
                    .unwrap();
                let before = Zeroizing::new(paired.state);
                let mut output = [PrivacyOuterDigestV1::from_bytes([23; 48]); 2];
                for (input, lane) in [
                    ([&[1_u8; 9][..], &[2_u8; 9][..]], 0),
                    ([&[1_u8; 8][..], &[2_u8; 9][..]], 1),
                ] {
                    assert_eq!(
                        paired.update_v1(input),
                        Err((
                            lane,
                            PrivacyOuterLastFieldStreamErrorV1::InputOverrun {
                                remaining: 8,
                                supplied: 9
                            }
                        ))
                    );
                    assert_eq!(paired.state, *before);
                    assert_eq!(paired.remaining, [8; 2]);
                }
                assert_eq!(
                    paired.update_v1([&[1; 7], &[2; 8]]),
                    Err((1, PrivacyOuterLastFieldStreamErrorV1::FramingLimitExceeded))
                );
                assert_eq!(paired.state, *before);
                assert_eq!(
                    paired.finalize_into_v1(&mut output),
                    Err((
                        0,
                        PrivacyOuterLastFieldStreamErrorV1::InputUnderrun { remaining: 8 }
                    ))
                );
                assert_eq!(output, [PrivacyOuterDigestV1::from_bytes([23; 48]); 2]);
                paired.update_v1([&[1; 8], &[2; 8]]).unwrap();
                paired.position = RATE_BYTES;
                assert_eq!(
                    paired.finalize_into_v1(&mut output),
                    Err((0, PrivacyOuterLastFieldStreamErrorV1::FramingLimitExceeded))
                );
                assert_eq!(output, [PrivacyOuterDigestV1::from_bytes([23; 48]); 2]);
                assert!(!unwind, "injected paired stream unwind");
            });
            assert_eq!(result.is_err(), unwind);
            let values = CLEARS.take().unwrap();
            assert!(!values.is_empty());
            assert!(values.into_iter().all(|clean| clean));
        }
        // Framing refusals match the scalar owner and precede any lane write.
        let prefix = prefix_v1(false);
        let pair_prefix = prefix.pair_prefix_v1().unwrap();
        for final_field_len in [usize::MAX, usize::MAX - 8] {
            assert!(matches!(
                prefix.last_field_stream_at_with_counter(0, 0, &[b"field"], final_field_len),
                Err(PrivacyOuterLastFieldStreamErrorV1::FramingLimitExceeded)
            ));
            assert!(matches!(
                pair_prefix.last_field_pair_at_with_counter_v1(
                    [0, 1],
                    0,
                    &[b"field"],
                    final_field_len
                ),
                Err((0, PrivacyOuterLastFieldStreamErrorV1::FramingLimitExceeded))
            ));
        }
        // The cached prefix lanes are exactly the scalar prefix's absorbed state.
        let encoded = SerializedSpongeV1(prefix.state.inner.serialize());
        assert_eq!(
            usize::from(encoded.0[SERIALIZED_BYTES - 1]),
            pair_prefix.position
        );
        for (word, bytes) in pair_prefix.lanes.iter().zip(encoded.0.as_chunks::<8>().0) {
            assert_eq!(*word, u64::from_le_bytes(*bytes));
        }
    }
}
