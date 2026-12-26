//! Native BLAKE2b-384 hashing with a fixed suite domain and length-framed items.
//!
//! The native 48-byte digest size is selected in BLAKE2b's parameter block (RFC 7693).
//! Every protocol hash includes the suite prefix and a separately framed domain.

use blake2::{Blake2b, Digest as _, digest::consts::U48};

/// Bytes in every cryptographic commitment and transcript state.
pub const DIGEST_BYTES: usize = 48;
/// A native 384-bit BLAKE2b digest.
pub type Digest = [u8; DIGEST_BYTES];

const SUITE_PREFIX: &[u8] = b"iroha_execution_stark:blake2b-384:v1\0";

/// Incremental hash of a domain and an ordered sequence of complete, length-framed items.
///
/// `update(a); update(b)` deliberately differs from `update(a || b)`, including when an item is
/// empty. Large inputs can be supplied as a sequence of canonical scalar or source-file items
/// without allocating their concatenation. Item boundaries are part of the protocol.
#[derive(Clone, Debug)]
pub struct FramedHash(Blake2b<U48>);

impl FramedHash {
    /// Starts a hash in the supplied application or protocol domain.
    pub fn new(domain: &[u8]) -> Self {
        let mut hasher = Self(Blake2b::<U48>::new());
        hasher.0.update(SUITE_PREFIX);
        hasher.update(domain);
        hasher
    }

    /// Absorbs one complete item, prefixed with its byte length as a little-endian `u64`.
    pub fn update(&mut self, item: &[u8]) {
        self.begin_item(item.len());
        self.0.update(item);
    }

    fn begin_item(&mut self, len: usize) {
        self.0.update((len as u64).to_le_bytes());
    }

    /// Finishes the native 48-byte hash.
    pub fn finalize(self) -> Digest {
        self.0.finalize().into()
    }
}

/// A portable Merkle leaf hash after the length of the whole row and its constant prefix.
pub(crate) struct LeafPrefix(Blake2b<U48>);

impl LeafPrefix {
    pub(crate) fn new(row_bytes: usize, prefix: impl Iterator<Item = crate::field::Fp>) -> Self {
        let mut frame = FramedHash::new(crate::merkle::LEAF_CONTEXT);
        frame.begin_item(row_bytes);
        for x in prefix {
            frame.0.update(x.to_le_bytes());
        }
        Self(frame.0)
    }

    pub(crate) fn finish(&self, suffix: &[u8]) -> Digest {
        let mut state = self.0.clone();
        state.update(suffix);
        state.finalize().into()
    }
}

#[cfg(any(
    test,
    all(target_arch = "aarch64", target_feature = "neon"),
    all(feature = "metal", target_os = "macos", target_arch = "aarch64")
))]
pub(crate) fn leaf_header(row_bytes: usize) -> [u64; 8] {
    use blake2::digest::block_api::CoreProxy as _;
    let mut frame = FramedHash::new(crate::merkle::LEAF_CONTEXT);
    frame.begin_item(row_bytes);
    let (_, buffer) = frame.0.decompose();
    let bytes: &[u8; 64] = buffer.get_data().try_into().expect("leaf header");
    std::array::from_fn(|i| u64::from_le_bytes(bytes.as_chunks::<8>().0[i]))
}

/// Hashes an ordered sequence of complete items in a separately framed domain.
pub fn hash(domain: &[u8], items: &[&[u8]]) -> Digest {
    let mut hasher = FramedHash::new(domain);
    for item in items {
        hasher.update(item);
    }
    hasher.finalize()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(bytes: &[u8]) -> String {
        use std::fmt::Write as _;
        bytes.iter().fold(String::new(), |mut output, byte| {
            write!(output, "{byte:02x}").expect("string write");
            output
        })
    }

    #[test]
    fn native_blake2b_384_known_answers() {
        // RFC 7693 sections 2.5/3 and Appendix A. The 384-bit answers were computed by an
        // independent transcription of the RFC algorithm and cross-checked with Python hashlib,
        // not generated from this implementation. The published 512-bit abc answer also checks
        // that reference. Native 384-bit output is deliberately not truncated 512-bit output.
        let published = blake2::Blake2b512::digest(b"abc");
        assert_eq!(
            hex(&published),
            "ba80a53f981c4d0d6a2797b69f12f6e94c212f14685ac4b74b12bb6fdbffa2d17d87c5392aab792dc252d5de4533cc9518d38aa8dbf1925ab92386edd4009923"
        );
        let multi: Vec<u8> = (0..=255).chain(0..44).collect();
        for (input, expected) in [
            (
                &b""[..],
                "b32811423377f52d7862286ee1a72ee540524380fda1724a6f25d7978c6fd3244a6caf0498812673c5e05ef583825100",
            ),
            (
                &b"abc"[..],
                "6f56a82c8e7ef526dfe182eb5212f7db9df1317e57815dbda46083fc30f54ee6c66ba83be64b302d7cba6ce15bb556f4",
            ),
            (
                multi.as_slice(),
                "65c8d6bcbe61c9de29892f921721acaec46f6cd319f6a455549565a82c067b5f7275fb759cd7f5676a2f2c51067a852f",
            ),
        ] {
            assert_eq!(hex(&Blake2b::<U48>::digest(input)), expected);
        }
        assert_ne!(
            &Blake2b::<U48>::digest(b"abc")[..],
            &published[..DIGEST_BYTES]
        );
    }

    #[test]
    fn portable_leaf_prefix_matches_whole_framed_rows() {
        use crate::{field::Fp, merkle::hash_leaf};
        for width in [0, 1, 7, 8, 9, 23, 24, 25, 41] {
            let row: Vec<_> = (0..width).map(|i| -Fp::new(i as u64 + 1)).collect();
            let bytes: Vec<_> = row.iter().flat_map(|v| v.to_le_bytes()).collect();
            for split in 0..=width {
                let prefix = LeafPrefix::new(bytes.len(), row[..split].iter().copied());
                assert_eq!(prefix.finish(&bytes[split * 8..]), hash_leaf(&bytes));
            }
        }
    }

    #[test]
    fn protocol_framing_matches_independent_vector() {
        let payload: Vec<u8> = (0..=255).collect();
        let expected = hash(b"vector domain", &[b"alpha", b"", &payload]);
        assert_eq!(
            hex(&expected),
            "a930787af960751930a0fc4f84d1c20ddd9988d951290e11c39b67fb226cc5858e3625315fad872f76586691f1fc07a5"
        );
        let mut streamed = FramedHash::new(b"vector domain");
        streamed.update(b"alpha");
        streamed.update(b"");
        streamed.update(&payload);
        assert_eq!(streamed.finalize(), expected);
        assert_ne!(
            hash(b"domain", &[b"ab", b"c"]),
            hash(b"domain", &[b"a", b"bc"])
        );
        assert_ne!(hash(b"domain", &[b"a"]), hash(b"domain", &[b"a", b""]));
        assert_ne!(hash(b"domain", &[]), hash(b"domain", &[b""]));
        assert_ne!(hash(b"domain a", &[b"b"]), hash(b"domain", &[b"ab"]));
    }
}

#[cfg(any(test, all(target_arch = "aarch64", target_feature = "neon")))]
pub(crate) use pairs::{GrindingPairs, LeafPairs, NodePairs};

#[cfg(any(test, all(target_arch = "aarch64", target_feature = "neon")))]
#[allow(
    clippy::inline_always,
    reason = "specialize the measured BLAKE2b SIMD round schedule and keep its state in registers"
)]
mod pairs {
    use super::{DIGEST_BYTES, Digest, FramedHash};
    use crate::field::Fp;
    use crate::merkle::LEAF_CONTEXT;
    use crate::transcript::GRIND_CONTEXT;
    use blake2::digest::block_api::CoreProxy as _;
    use wide::u64x2 as Pair;

    // The initial schedule depends on the nonce starting two bytes into message word 15.
    const BLOCK_BYTES: usize = 128;
    const PREFIX_BYTES: usize =
        super::SUITE_PREFIX.len() + 3 * size_of::<u64>() + GRIND_CONTEXT.len() + DIGEST_BYTES;
    const _: () = assert!(PREFIX_BYTES == 15 * 8 + 2);

    // RFC 7693 §2.6 and §2.7. Each vector lane is a complete, independent BLAKE2b message.
    const IV: [u64; 8] = [
        0x6a09e667f3bcc908,
        0xbb67ae8584caa73b,
        0x3c6ef372fe94f82b,
        0xa54ff53a5f1d36f1,
        0x510e527fade682d1,
        0x9b05688c2b3e6c1f,
        0x1f83d9abfb41bd6b,
        0x5be0cd19137e2179,
    ];
    const SIGMA: [[usize; 16]; 10] = [
        [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15],
        [14, 10, 4, 8, 9, 15, 13, 6, 1, 12, 0, 2, 11, 7, 5, 3],
        [11, 8, 12, 0, 5, 2, 15, 13, 10, 14, 3, 6, 7, 1, 9, 4],
        [7, 9, 3, 1, 13, 12, 11, 14, 2, 6, 5, 10, 4, 0, 15, 8],
        [9, 0, 5, 7, 2, 4, 10, 15, 14, 1, 11, 12, 6, 8, 3, 13],
        [2, 12, 6, 10, 0, 11, 8, 3, 4, 13, 7, 5, 15, 14, 1, 9],
        [12, 5, 1, 15, 14, 13, 4, 10, 0, 7, 6, 3, 9, 2, 8, 11],
        [13, 11, 7, 14, 12, 1, 3, 9, 5, 0, 15, 4, 8, 6, 2, 10],
        [6, 15, 14, 9, 11, 3, 0, 8, 12, 2, 13, 7, 1, 4, 10, 5],
        [10, 2, 8, 4, 7, 6, 1, 5, 15, 11, 9, 14, 3, 12, 13, 0],
    ];

    fn initial_hash() -> [Pair; 8] {
        let mut h = IV;
        // Sequential, unkeyed BLAKE2b with the native digest length in bytes (RFC 7693 §2.5).
        h[0] ^= 0x0101_0000 | DIGEST_BYTES as u64;
        h.map(Pair::splat)
    }

    #[inline(always)]
    fn initialize(h: [Pair; 8], bytes: u64, last: bool) -> [Pair; 16] {
        let mut v = [Pair::ZERO; 16];
        v[..8].copy_from_slice(&h);
        v[8..].copy_from_slice(&IV.map(Pair::splat));
        v[12] ^= Pair::splat(bytes);
        if last {
            v[14] = !v[14];
        }
        v
    }

    #[inline(always)]
    fn rotr<const N: u32>(word: Pair) -> Pair {
        (word >> N) | (word << (64 - N))
    }

    #[inline(always)]
    fn half_g<const R: u32, const S: u32>(
        state: &mut [Pair; 16],
        [a, b, c, d]: [usize; 4],
        word: Pair,
    ) {
        state[a] = state[a] + state[b] + word;
        state[d] = rotr::<R>(state[d] ^ state[a]);
        state[c] += state[d];
        state[b] = rotr::<S>(state[b] ^ state[c]);
    }

    #[inline(always)]
    fn g(v: &mut [Pair; 16], indices: [usize; 4], x: Pair, y: Pair) {
        half_g::<32, 24>(v, indices, x);
        half_g::<16, 63>(v, indices, y);
    }

    #[inline(always)]
    fn first_seven(v: &mut [Pair; 16], m: &[Pair; 16], s: &[usize; 16]) {
        g(v, [0, 4, 8, 12], m[s[0]], m[s[1]]);
        g(v, [1, 5, 9, 13], m[s[2]], m[s[3]]);
        g(v, [2, 6, 10, 14], m[s[4]], m[s[5]]);
        g(v, [3, 7, 11, 15], m[s[6]], m[s[7]]);
        g(v, [0, 5, 10, 15], m[s[8]], m[s[9]]);
        g(v, [1, 6, 11, 12], m[s[10]], m[s[11]]);
        g(v, [2, 7, 8, 13], m[s[12]], m[s[13]]);
    }

    const LAST_G: [usize; 4] = [3, 4, 9, 14];

    #[inline(always)]
    fn round(v: &mut [Pair; 16], m: &[Pair; 16], s: &[usize; 16]) {
        first_seven(v, m, s);
        g(v, LAST_G, m[s[14]], m[s[15]]);
    }

    // The caller supplies round zero. RFC 7693 §3.2 repeats permutations 0 and 1 at the end.
    #[inline(always)]
    fn remaining_rounds(v: &mut [Pair; 16], m: &[Pair; 16]) {
        round(v, m, &SIGMA[1]);
        round(v, m, &SIGMA[2]);
        round(v, m, &SIGMA[3]);
        round(v, m, &SIGMA[4]);
        round(v, m, &SIGMA[5]);
        round(v, m, &SIGMA[6]);
        round(v, m, &SIGMA[7]);
        round(v, m, &SIGMA[8]);
        round(v, m, &SIGMA[9]);
        round(v, m, &SIGMA[0]);
        round(v, m, &SIGMA[1]);
    }

    #[inline(always)]
    fn feed_forward(h: [Pair; 8], v: [Pair; 16]) -> [Pair; 8] {
        std::array::from_fn(|i| h[i] ^ v[i] ^ v[i + 8])
    }

    // With one framed item, the suite and Merkle leaf domain occupy exactly eight words.
    const LEAF_HEADER_BYTES: usize =
        super::SUITE_PREFIX.len() + 2 * size_of::<u64>() + LEAF_CONTEXT.len();
    const _: () = assert!(LEAF_HEADER_BYTES == BLOCK_BYTES / 2);

    /// BLAKE2b-384 state shared by pairs of Merkle leaves of the same byte length.
    pub(crate) struct LeafPairs {
        byte_len: usize,
        header: [Pair; 8],
        prefix_state: [Pair; 8],
        prefix_columns: usize,
    }

    impl LeafPairs {
        pub(crate) fn new(byte_len: usize) -> Self {
            let header = super::leaf_header(byte_len).map(Pair::splat);
            Self {
                byte_len,
                header,
                prefix_state: initial_hash(),
                prefix_columns: 0,
            }
        }

        /// Every evaluation of a constant polynomial is its constant coefficient. Absorb whole
        /// shared, nonfinal blocks once; the final compression always runs inside the row loop.
        pub(crate) fn with_constant_prefix(mut self, prefix: &[Fp]) -> Self {
            // A full final block must be compressed individually with the finalization flag.
            let nonfinal = self.byte_len.saturating_sub(1) / size_of::<u64>();
            let mut available = &prefix[..prefix.len().min(nonfinal)];
            while available.len() >= if self.prefix_columns == 0 { 8 } else { 16 } {
                let mut block = [Pair::ZERO; 16];
                let words = if self.prefix_columns == 0 {
                    block[..8].copy_from_slice(&self.header);
                    &mut block[8..]
                } else {
                    &mut block[..]
                };
                let (values, rest) = available.split_at(words.len());
                for (word, value) in words.iter_mut().zip(values) {
                    *word = Pair::splat(value.as_u64());
                }
                self.prefix_columns += values.len();
                let bytes = LEAF_HEADER_BYTES + self.prefix_columns * size_of::<u64>();
                self.prefix_state = compress_pair(self.prefix_state, &block, bytes as u64, false);
                available = rest;
            }
            self
        }

        /// Hash 64 consecutive physical rows in the logical column order. Each BLAKE2b
        /// word is the canonical little-endian encoding of one Goldilocks element.
        pub(crate) fn hash_tile(
            &self,
            lde: &[Vec<Fp>],
            indices: &[usize],
            base: usize,
            output: &mut [Digest; 64],
        ) {
            assert_eq!(self.byte_len, indices.len() * size_of::<u64>());
            let column = |index: usize| -> &[Fp; 64] {
                lde[index][base..base + 64]
                    .try_into()
                    .expect("full row tile")
            };
            let mut columns = [&[Fp::ZERO; 64]; 16];
            let mut states = [self.prefix_state; 32];
            let (mut bytes, first) = if self.prefix_columns > 0 {
                (
                    LEAF_HEADER_BYTES + self.prefix_columns * 8,
                    self.prefix_columns,
                )
            } else {
                let first = indices.len().min(8);
                for (dest, &index) in columns.iter_mut().zip(&indices[..first]) {
                    *dest = column(index);
                }
                let mut block = [Pair::ZERO; 16];
                block[..8].copy_from_slice(&self.header);
                let bytes = LEAF_HEADER_BYTES + first * 8;
                for (pair, state) in states.iter_mut().enumerate() {
                    for (word, col) in block[8..].iter_mut().zip(&columns[..first]) {
                        *word = pair_word(col, pair);
                    }
                    *state = compress_pair(*state, &block, bytes as u64, first == indices.len());
                }

                (bytes, first)
            };
            // Load each group of column pointers once for all 32 independent row pairs.
            let (full, tail) = indices[first..].as_chunks::<16>();
            let total_bytes = LEAF_HEADER_BYTES + self.byte_len;
            for indices in full {
                let columns = indices.map(column);
                bytes += BLOCK_BYTES;
                for (pair, state) in states.iter_mut().enumerate() {
                    compress_columns(state, &columns, pair, bytes as u64, bytes == total_bytes);
                }
            }
            if !tail.is_empty() {
                for (dest, &index) in columns.iter_mut().zip(tail) {
                    *dest = column(index);
                }
                let mut block = [Pair::ZERO; 16];
                for (pair, state) in states.iter_mut().enumerate() {
                    for (word, col) in block.iter_mut().zip(&columns[..tail.len()]) {
                        *word = pair_word(col, pair);
                    }
                    *state = compress_pair(*state, &block, total_bytes as u64, true);
                }
            }
            for (rows, state) in output.chunks_exact_mut(2).zip(states) {
                for (i, word_pair) in state[..DIGEST_BYTES / 8].iter().enumerate() {
                    for (row, word) in rows.iter_mut().zip(word_pair.to_array()) {
                        row[i * 8..(i + 1) * 8].copy_from_slice(&word.to_le_bytes());
                    }
                }
            }
        }
    }

    #[inline]
    fn pair_word(col: &[Fp; 64], pair: usize) -> Pair {
        Pair::new([col[2 * pair].as_u64(), col[2 * pair + 1].as_u64()])
    }

    // Load the sixteen message words in the compression routine to avoid passing a
    // 256-byte vector block across its call boundary for every pair of rows.
    #[inline(never)]
    fn compress_columns(
        state: &mut [Pair; 8],
        columns: &[&[Fp; 64]; 16],
        pair: usize,
        bytes: u64,
        last: bool,
    ) {
        let block = std::array::from_fn(|i| pair_word(columns[i], pair));
        *state = compress_pair(*state, &block, bytes, last);
    }

    #[inline(always)]
    fn compress_pair(h: [Pair; 8], block: &[Pair; 16], bytes: u64, last: bool) -> [Pair; 8] {
        let mut v = initialize(h, bytes, last);
        round(&mut v, block, &SIGMA[0]);
        remaining_rounds(&mut v, block);
        feed_forward(h, v)
    }

    /// Two independent interior nodes. The right child's framed length follows its left sibling.
    pub(crate) struct NodePairs {
        header: [Pair; 8],
    }

    impl NodePairs {
        pub(crate) fn new() -> Self {
            let mut frame = FramedHash::new(crate::merkle::NODE_CONTEXT);
            frame.begin_item(DIGEST_BYTES);
            let (_, buffer) = frame.0.decompose();
            let header: &[u8; 64] = buffer.get_data().try_into().expect("node header");
            let (words, _) = header.as_chunks::<8>();
            Self {
                header: std::array::from_fn(|i| Pair::splat(u64::from_le_bytes(words[i]))),
            }
        }

        pub(crate) fn hash(&self, children: &[Digest; 4]) -> [Digest; 2] {
            let words = children.each_ref().map(|child| child.as_chunks::<8>().0);
            let pair = |i: usize, word: usize| {
                Pair::new([
                    u64::from_le_bytes(words[i][word]),
                    u64::from_le_bytes(words[i + 2][word]),
                ])
            };
            let mut first = [Pair::ZERO; 16];
            first[..8].copy_from_slice(&self.header);
            for (i, entry) in first[8..14].iter_mut().enumerate() {
                *entry = pair(0, i);
            }
            first[14] = Pair::splat(DIGEST_BYTES as u64);
            first[15] = pair(1, 0);
            let h = compress_pair(initial_hash(), &first, BLOCK_BYTES as u64, false);
            let mut last = [Pair::ZERO; 16];
            for (i, entry) in last[..5].iter_mut().enumerate() {
                *entry = pair(1, i + 1);
            }
            let h = compress_pair(h, &last, (BLOCK_BYTES + 40) as u64, true);
            let mut outputs = [[0; DIGEST_BYTES]; 2];
            for (i, word) in h[..DIGEST_BYTES / 8].iter().enumerate() {
                for (out, part) in outputs.iter_mut().zip(word.to_array()) {
                    out[i * 8..(i + 1) * 8].copy_from_slice(&part.to_le_bytes());
                }
            }
            outputs
        }
    }

    /// The two-block proof-of-work frame, with the first round evaluated up to the nonce.
    pub(crate) struct GrindingPairs {
        first_block: [Pair; 16],
        first_round: [Pair; 16],
    }

    impl GrindingPairs {
        pub(crate) fn new(state: &Digest) -> Self {
            let mut frame = FramedHash::new(GRIND_CONTEXT);
            frame.update(state);
            frame.begin_item(size_of::<u64>());
            // The 122 fixed bytes fit inside RustCrypto's first buffer. The eight-byte nonce
            // occupies the last six bytes of block 1 and the first two bytes of block 2.
            let (_, buffer) = frame.0.decompose();
            let mut block = [0u8; BLOCK_BYTES];
            block[..PREFIX_BYTES].copy_from_slice(buffer.get_data());
            let first_block = std::array::from_fn(|i| {
                let word = block[i * 8..(i + 1) * 8].try_into().expect("eight bytes");
                Pair::splat(u64::from_le_bytes(word))
            });
            let mut first_round = initialize(initial_hash(), BLOCK_BYTES as u64, false);
            // Round zero first reads m[15] in the second half of its eighth G.
            first_seven(&mut first_round, &first_block, &SIGMA[0]);
            half_g::<32, 24>(&mut first_round, LAST_G, first_block[14]);
            Self {
                first_block,
                first_round,
            }
        }

        #[inline(always)]
        fn digest_words(&self, even_nonce: u64) -> [Pair; 8] {
            debug_assert_eq!(even_nonce & 1, 0);
            let nonces = Pair::new([even_nonce, even_nonce | 1]);
            let mut first = self.first_block;
            first[15] |= nonces << 16;
            let mut v = self.first_round;
            half_g::<16, 63>(&mut v, LAST_G, first[15]);
            remaining_rounds(&mut v, &first);
            let h = feed_forward(initial_hash(), v);

            let mut last = [Pair::ZERO; 16];
            last[0] = nonces >> 48;
            let mut v = initialize(h, (PREFIX_BYTES + size_of::<u64>()) as u64, true);
            round(&mut v, &last, &SIGMA[0]);
            remaining_rounds(&mut v, &last);
            feed_forward(h, v)
        }

        /// First little-endian digest word of the even nonce and its immediate successor.
        pub(crate) fn first_words(&self, even_nonce: u64) -> [u64; 2] {
            self.digest_words(even_nonce)[0].to_array()
        }
    }

    #[cfg(test)]
    mod tests {
        use super::super::{DIGEST_BYTES, GrindingPairs, LeafPairs, hash};
        use crate::merkle::hash_leaf;
        use crate::transcript::GRIND_CONTEXT;

        #[test]
        fn column_tiles_match_canonical_leaf_bytes() {
            use crate::field::{Fp, MODULUS};

            let lde: Vec<Vec<Fp>> = (0..41_u64)
                .map(|col| {
                    (0..131_u64)
                        .map(|row| Fp::new((MODULUS - 1 - col).wrapping_mul(row ^ (col << 27))))
                        .collect()
                })
                .collect();
            for width in [0, 1, 7, 8, 9, 23, 24, 25, 1_385] {
                let indices: Vec<_> = (0..width).map(|i| (i * 17 + i / 3) % lde.len()).collect();
                let plan = LeafPairs::new(width * 8);
                for base in [0, 3, 67] {
                    let mut output = [[0; DIGEST_BYTES]; 64];
                    plan.hash_tile(&lde, &indices, base, &mut output);
                    for (r, digest) in output.iter().enumerate() {
                        let bytes: Vec<_> = indices
                            .iter()
                            .flat_map(|&i| lde[i][base + r].to_le_bytes())
                            .collect();
                        assert_eq!(
                            *digest,
                            hash_leaf(&bytes),
                            "width {width}, row {}",
                            base + r
                        );
                    }
                }
            }
        }

        #[test]
        fn paired_internal_nodes_match_individually_framed_children() {
            use crate::merkle::hash_node;

            let plan = crate::hash::NodePairs::new();
            for seed in 0..64u8 {
                let children = std::array::from_fn(|c| {
                    std::array::from_fn(|i| {
                        seed.wrapping_add((c as u8).wrapping_mul(79))
                            .wrapping_mul((i + 1) as u8)
                    })
                });
                let actual = plan.hash(&children);
                assert_eq!(
                    actual,
                    [
                        hash_node(&children[0], &children[1]),
                        hash_node(&children[2], &children[3])
                    ]
                );
            }
        }

        #[test]
        fn constant_prefix_preserves_leaf_framing_and_final_block() {
            use crate::field::Fp;

            let polynomials = [
                [Fp::ZERO, Fp::ZERO, Fp::ZERO],
                [Fp::new(12345), Fp::ZERO, Fp::ZERO],
                [Fp::new(12345), Fp::ZERO, Fp::ONE],
            ];
            let columns: Vec<Vec<Fp>> = polynomials
                .iter()
                .map(|p| {
                    (0..64)
                        .map(|r| {
                            let x = Fp::new(3 + r);
                            p[0] + x * (p[1] + x * p[2])
                        })
                        .collect()
                })
                .collect();
            for width in [0, 1, 7, 8, 9, 23, 24, 25, 40, 41, 55, 56, 57] {
                for prefix in [0, 7, 8, 9, 23, 24, 25, width] {
                    let logical: Vec<_> = (0..width)
                        .map(|i| if i == prefix { 2 } else { i % 2 })
                        .collect();
                    let constants: Vec<_> = logical
                        .iter()
                        .take_while(|&&i| i != 2)
                        .map(|&i| polynomials[i][0])
                        .collect();
                    let plan = LeafPairs::new(width * 8).with_constant_prefix(&constants);
                    let mut leaves = [[0; DIGEST_BYTES]; 64];
                    plan.hash_tile(&columns, &logical, 0, &mut leaves);
                    for (r, digest) in leaves.iter().enumerate() {
                        let bytes: Vec<_> = logical
                            .iter()
                            .flat_map(|&i| columns[i][r].to_le_bytes())
                            .collect();
                        assert_eq!(
                            *digest,
                            hash_leaf(&bytes),
                            "width={width}, prefix={prefix}, row={r}"
                        );
                    }
                }
            }
        }

        #[test]
        fn both_lanes_match_all_48_digest_bytes() {
            let mut seed = 0x9b42_36d1_371e_104au64;
            let mut random = || {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                seed
            };
            for state in [
                [0; DIGEST_BYTES],
                [0xff; DIGEST_BYTES],
                std::array::from_fn(|i| i as u8),
                std::array::from_fn(|_| random() as u8),
            ] {
                let plan = GrindingPairs::new(&state);
                for even in [
                    0,
                    2,
                    0xfffe,
                    (1 << 32) - 2,
                    (1 << 48) - 2,
                    1 << 48,
                    u64::MAX - 1,
                ]
                .into_iter()
                .chain((0..32).map(|_| random() & !1))
                {
                    let full = plan.digest_words(even);
                    let first = plan.first_words(even);
                    for (lane, nonce) in [even, even + 1].into_iter().enumerate() {
                        let reference = hash(GRIND_CONTEXT, &[&state, &nonce.to_le_bytes()]);
                        for (pair, bytes) in full.iter().zip(reference.chunks_exact(8)) {
                            assert_eq!(pair.to_array()[lane].to_le_bytes().as_slice(), bytes);
                        }
                        assert_eq!(first[lane].to_le_bytes().as_slice(), &reference[..8]);
                    }
                }
            }
        }
    }
}
