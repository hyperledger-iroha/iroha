//! Rateless fountain code over GF(2).
//!
//! A payload is cut into `k` source atoms of [`ATOM_LEN`] bytes (the last one
//! zero-padded). Encoded atom `id` is source atom `id` for `id < k`
//! (systematic), and otherwise the XOR of a pseudo-random half of the source
//! atoms chosen by [`mask_words`]. A receiver that holds any `k + 2` or so
//! independent atoms, in any order, recovers the payload by Gaussian
//! elimination; lost frames cost nothing but time.

use crate::lanes::ATOM_LEN;

/// One fountain atom.
pub type Atom = [u8; ATOM_LEN];

/// Splits a payload into zero-padded source atoms.
#[must_use]
pub fn split_payload(payload: &[u8]) -> Vec<Atom> {
    payload
        .chunks(ATOM_LEN)
        .map(|chunk| {
            let mut atom = [0u8; ATOM_LEN];
            atom[..chunk.len()].copy_from_slice(chunk);
            atom
        })
        .collect()
}

/// Number of 32-bit words needed for a mask over `k` source atoms.
#[must_use]
pub fn mask_len(k: usize) -> usize {
    k.div_ceil(32)
}

/// The 32-bit finalizer of `MurmurHash3` (`fmix32`).
///
/// Masks must not come from a GF(2)-linear generator such as xorshift: every
/// mask would then lie in a subspace of dimension at most 32 and repair atoms
/// could never raise the decoder rank past 32. The multiplications make this
/// mixer nonlinear over GF(2).
#[must_use]
pub fn mix32(mut x: u32) -> u32 {
    x ^= x >> 16;
    x = x.wrapping_mul(0x85EB_CA6B);
    x ^= x >> 13;
    x = x.wrapping_mul(0xC2B2_AE35);
    x ^= x >> 16;
    x
}

/// The combination mask of encoded atom `id`, as little-endian bit words.
///
/// `crc` is the payload CRC-32C and only diversifies masks between streams.
/// `k` must be at least one. Atoms with `id < k` are systematic (a unit
/// vector); every other atom combines a pseudo-random half of the sources:
///
/// ```text
/// seed    = mix32((id * 0x9E3779B1) ^ crc ^ 0xA5A5A5A5)
/// word[w] = mix32(seed + (w + 1) * 0x9E3779B9)      (all arithmetic mod 2^32)
/// ```
///
/// Bits at or above `k` are cleared, and an all-zero mask is replaced by the
/// single bit `id mod k`.
#[must_use]
pub fn mask_words(k: usize, crc: u32, id: u32) -> Vec<u32> {
    if (id as usize) < k {
        let mut mask = vec![0u32; mask_len(k)];
        mask[id as usize / 32] = 1 << (id % 32);
        return mask;
    }
    let mut mask: Vec<_> = repair_words(k, crc, id).collect();
    if mask.iter().all(|&w| w == 0) {
        let bit = id as usize % k;
        mask[bit / 32] = 1 << (bit % 32);
    }
    mask
}

/// Generates the first `k` repair coefficients before the zero-mask fallback.
fn repair_words(k: usize, crc: u32, id: u32) -> impl Iterator<Item = u32> {
    let seed = mix32(id.wrapping_mul(0x9E37_79B1) ^ crc ^ 0xA5A5_A5A5);
    let word = move |w: usize| mix32(seed.wrapping_add((w as u32 + 1).wrapping_mul(0x9E37_79B9)));
    let full = k / 32;
    let tail = k % 32;
    (0..full)
        .map(word)
        .chain((tail != 0).then(|| word(full) & ((1u32 << tail) - 1)))
}

/// Encodes atom `id` from the source atoms. Systematic atoms use a direct lookup.
/// Repair atoms XOR the selected sources one mask word at a time.
///
/// # Panics
/// Panics when `source` is empty.
#[must_use]
pub fn encode_atom(source: &[Atom], crc: u32, id: u32) -> Atom {
    if let Some(atom) = source.get(id as usize) {
        return *atom;
    }
    let mut out = [0u8; ATOM_LEN];
    let mut selected = 0u32;
    for (w, mut bits) in repair_words(source.len(), crc, id).enumerate() {
        selected |= bits;
        while bits != 0 {
            let index = w * 32 + bits.trailing_zeros() as usize;
            for (o, a) in out.iter_mut().zip(&source[index]) {
                *o ^= a;
            }
            bits &= bits - 1;
        }
    }
    if selected == 0 {
        source[id as usize % source.len()]
    } else {
        out
    }
}

/// One lookup replaces up to four 16-byte XORs on the sender. Keep the
/// table bounded to 256 KiB for the default receiver range.
#[derive(Debug, Clone)]
pub(crate) struct RepairTable(Vec<[u128; 16]>);

impl RepairTable {
    pub(crate) fn new(source: &[Atom]) -> Self {
        if !(32..=4096).contains(&source.len()) {
            return Self(Vec::new());
        }
        let groups = source
            .chunks(4)
            .map(|atoms| {
                let mut sums = [0; 16];
                for (bit, &atom) in atoms.iter().enumerate() {
                    let value = u128::from_le_bytes(atom);
                    for index in 0..1 << bit {
                        sums[(1 << bit) + index] = sums[index] ^ value;
                    }
                }
                sums
            })
            .collect();
        Self(groups)
    }

    pub(crate) fn atom(&self, source: &[Atom], crc: u32, id: u32) -> Atom {
        if self.0.is_empty() || (id as usize) < source.len() {
            return encode_atom(source, crc, id);
        }
        let mut sum = 0;
        let mut selected = 0;
        for (word, groups) in repair_words(source.len(), crc, id).zip(self.0.chunks(8)) {
            selected |= word;
            for (i, group) in groups.iter().enumerate() {
                sum ^= group[((word >> (i * 4)) & 15) as usize];
            }
        }
        if selected == 0 {
            source[id as usize % source.len()]
        } else {
            sum.to_le_bytes()
        }
    }
}

struct Row {
    // Start at the word of the pivot. No mask is needed for a known
    // source atom since its only set bit is the pivot itself.
    mask: Box<[u32]>,
    data: Atom,
}

/// Incremental Gaussian-elimination decoder.
pub struct FountainDecoder {
    k: usize,
    pivot: Vec<Option<usize>>,
    rows: Vec<Row>,
}

impl FountainDecoder {
    /// Creates a decoder for `k` source atoms.
    ///
    /// # Panics
    /// Panics when `k` is zero.
    #[must_use]
    pub fn new(k: usize) -> Self {
        assert!(k > 0, "a stream has at least one source atom");
        Self {
            k,
            pivot: vec![None; k],
            rows: Vec::new(),
        }
    }

    /// Number of source atoms.
    #[must_use]
    pub fn source_atoms(&self) -> usize {
        self.k
    }

    /// Number of linearly independent atoms received so far.
    #[must_use]
    pub fn rank(&self) -> usize {
        self.rows.len()
    }

    /// Whether enough independent atoms arrived to recover the payload.
    #[must_use]
    pub fn is_complete(&self) -> bool {
        self.rows.len() == self.k
    }

    /// Adds encoded atom `id`; returns whether it increased the rank.
    pub fn add_encoded(&mut self, crc: u32, id: u32, data: Atom) -> bool {
        let column = id as usize;
        if column < self.k {
            if let Some(row) = self.pivot[column] {
                if self.rows[row].mask.is_empty() {
                    return false;
                }
                // A repair already holds this column. This source can
                // still add an independent equation farther to the right.
            } else {
                self.pivot[column] = Some(self.rows.len());
                self.rows.push(Row {
                    mask: Box::default(),
                    data,
                });
                return true;
            }
        }
        self.add(mask_words(self.k, crc, id), data)
    }

    /// Adds a received combination; returns whether it increased the rank.
    pub fn add(&mut self, mut mask: Vec<u32>, mut data: Atom) -> bool {
        let tail = self.k % 32;
        if mask.len() != mask_len(self.k) || (tail != 0 && mask[self.k / 32] >> tail != 0) {
            return false;
        }
        let mut word = 0usize;
        loop {
            while word < mask.len() && mask[word] == 0 {
                word += 1;
            }
            if word == mask.len() {
                return false;
            }
            let column = word * 32 + mask[word].trailing_zeros() as usize;
            if column >= self.k {
                return false;
            }
            if let Some(row) = self.pivot[column] {
                let pivot = &self.rows[row];
                if pivot.mask.is_empty() {
                    mask[word] &= mask[word] - 1;
                } else {
                    for (m, p) in mask[word..].iter_mut().zip(&pivot.mask) {
                        *m ^= p;
                    }
                }
                for (d, p) in data.iter_mut().zip(&pivot.data) {
                    *d ^= p;
                }
            } else {
                self.pivot[column] = Some(self.rows.len());
                self.rows.push(Row {
                    mask: mask[word..].into(),
                    data,
                });
                return true;
            }
        }
    }

    /// Returns the source atoms once the decoder is complete.
    #[must_use]
    pub fn solve(&self) -> Option<Vec<Atom>> {
        if !self.is_complete() {
            return None;
        }
        let mut solution: Vec<Atom> = vec![[0u8; ATOM_LEN]; self.k];
        for column in (0..self.k).rev() {
            let row = &self.rows[self.pivot[column]?];
            let mut value = row.data;
            let first_word = column / 32;
            for (offset, &coefficients) in row.mask.iter().enumerate() {
                let word = first_word + offset;
                let mut bits = coefficients;
                if offset == 0 {
                    // keep only columns strictly above the pivot
                    let shift = column % 32 + 1;
                    bits = if shift >= 32 {
                        0
                    } else {
                        bits >> shift << shift
                    };
                }
                while bits != 0 {
                    let bit = bits.trailing_zeros() as usize;
                    bits &= bits - 1;
                    let other = word * 32 + bit;
                    for (v, s) in value.iter_mut().zip(&solution[other]) {
                        *v ^= s;
                    }
                }
            }
            solution[column] = value;
        }
        Some(solution)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn payload(len: usize, seed: u32) -> Vec<u8> {
        let mut rng = crate::prng::Xorshift32::new(seed);
        (0..len).map(|_| rng.next_byte()).collect()
    }

    fn reassemble(atoms: &[Atom], len: usize) -> Vec<u8> {
        let mut bytes: Vec<u8> = atoms.iter().flatten().copied().collect();
        bytes.truncate(len);
        bytes
    }

    #[test]
    fn systematic_atoms_alone_recover_the_payload() {
        let data = payload(100, 5);
        let source = split_payload(&data);
        let mut decoder = FountainDecoder::new(source.len());
        for (id, atom) in source.iter().enumerate() {
            assert!(decoder.add_encoded(7, id as u32, *atom));
        }
        assert_eq!(reassemble(&decoder.solve().unwrap(), 100), data);
    }

    #[test]
    fn encoded_atoms_match_the_dense_mask_product() {
        let crc = 99;
        for k in [1, 5, 31, 32, 33, 63, 64, 65, 257] {
            let source = split_payload(&payload(k * ATOM_LEN, 42));
            let repairs = RepairTable::new(&source);
            for id in (0..k as u32 + 80).chain([0x8000_0000, u32::MAX]) {
                let mask = mask_words(k, crc, id);
                let mut expected = [0; ATOM_LEN];
                for (i, atom) in source.iter().enumerate() {
                    if mask[i / 32] & (1 << (i % 32)) != 0 {
                        for (dest, byte) in expected.iter_mut().zip(atom) {
                            *dest ^= byte;
                        }
                    }
                }
                assert_eq!(encode_atom(&source, crc, id), expected, "k={k} id={id}");
                assert_eq!(repairs.atom(&source, crc, id), expected, "k={k} id={id}");
            }
        }
    }

    #[test]
    fn cached_and_uncached_repairs_match_at_the_size_limit() {
        for k in [762, 4096, 4097] {
            let source = split_payload(&payload(k * ATOM_LEN, 21));
            let repairs = RepairTable::new(&source);
            assert_eq!(repairs.0.is_empty(), k > 4096);
            for id in [k as u32 - 1, k as u32, 0x8000_0000, u32::MAX] {
                assert_eq!(repairs.atom(&source, 37, id), encode_atom(&source, 37, id));
            }
        }
    }

    #[test]
    fn source_arriving_after_a_repair_can_create_a_later_pivot() {
        let source = split_payload(&payload(35 * ATOM_LEN, 29));
        let mut decoder = FountainDecoder::new(source.len());
        let sum = std::array::from_fn(|i| source[0][i] ^ source[34][i]);
        assert!(!decoder.add(vec![1, 8], sum)); // out-of-range bit 35
        assert!(decoder.add(vec![1, 4], sum));
        assert!(decoder.add_encoded(7, 0, source[0]));
        assert!(!decoder.add_encoded(7, 34, source[34]));
        for (id, atom) in source.iter().enumerate().take(34).skip(1) {
            assert!(decoder.add_encoded(7, id as u32, *atom));
        }
        assert_eq!(decoder.solve().unwrap(), source);
    }

    #[test]
    fn repair_coefficients_clip_the_tail_before_the_zero_mask_fallback() {
        assert_eq!(
            repair_words(65, 99, u32::MAX).collect::<Vec<_>>(),
            [0xdd38_0c54, 0xabfa_a8ba, 1]
        );
        // The raw word for id 37 is 0x58a92da0, whose low five bits are zero.
        assert_eq!(repair_words(5, 99, 37).collect::<Vec<_>>(), [0]);
        assert_eq!(mask_words(5, 99, 37), [1 << 2]);
        let source = split_payload(&payload(5 * ATOM_LEN, 7));
        assert_eq!(encode_atom(&source, 99, 37), source[2]);

        // A nonempty selection can also produce zero when two equal atoms cancel.
        let equal = [[0xA5; ATOM_LEN]; 2];
        assert_eq!(mask_words(2, 99, 8), [0b11]);
        assert_eq!(encode_atom(&equal, 99, 8), [0; ATOM_LEN]);
    }

    #[test]
    fn repair_atoms_cover_for_lost_systematic_atoms() {
        let data = payload(1000, 9);
        let source = split_payload(&data);
        let k = source.len();
        let crc = 0x1234_5678;
        let mut decoder = FountainDecoder::new(k);
        // lose every third systematic atom, then take repair atoms
        for id in (0..k as u32).filter(|id| id % 3 != 0) {
            decoder.add_encoded(crc, id, encode_atom(&source, crc, id));
        }
        let mut id = k as u32;
        let mut used = 0;
        while !decoder.is_complete() {
            decoder.add_encoded(crc, id, encode_atom(&source, crc, id));
            id += 1;
            used += 1;
            assert!(used < k, "decoder must converge");
        }
        let missing = (0..k).filter(|i| i % 3 == 0).count();
        assert!(
            used <= missing + 8,
            "needed {used} repairs for {missing} missing"
        );
        assert_eq!(reassemble(&decoder.solve().unwrap(), 1000), data);
    }

    #[test]
    fn pure_repair_streams_decode_with_small_overhead() {
        let data = payload(5000, 11);
        let source = split_payload(&data);
        let k = source.len();
        let crc = 0xCAFE_F00D;
        let mut total_overhead = 0usize;
        for trial in 0..20u32 {
            let mut decoder = FountainDecoder::new(k);
            let mut id = k as u32 + trial * 1000;
            let mut received = 0usize;
            while !decoder.is_complete() {
                decoder.add_encoded(crc, id, encode_atom(&source, crc, id));
                id += 1;
                received += 1;
            }
            total_overhead += received - k;
            assert_eq!(reassemble(&decoder.solve().unwrap(), 5000), data);
        }
        assert!(
            total_overhead <= 20 * 4,
            "average overhead {}",
            total_overhead as f64 / 20.0
        );
    }

    #[test]
    fn duplicate_and_dependent_atoms_do_not_raise_rank() {
        let source = split_payload(&payload(60, 3));
        let mut decoder = FountainDecoder::new(source.len());
        assert!(decoder.add_encoded(1, 0, source[0]));
        assert!(!decoder.add_encoded(1, 0, source[0]));
        assert_eq!(decoder.rank(), 1);
        assert!(decoder.solve().is_none());
    }

    #[test]
    fn repair_masks_span_far_more_than_thirty_two_dimensions() {
        // Regression: an xorshift-derived mask is GF(2)-linear in a 32-bit seed
        // and can never exceed rank 32.
        let k = 200;
        let mut decoder = FountainDecoder::new(k);
        for id in k as u32..(k as u32 + 400) {
            decoder.add(mask_words(k, 5, id), [0u8; ATOM_LEN]);
        }
        assert_eq!(decoder.rank(), k, "repair masks must reach full rank");
    }

    #[test]
    fn masks_are_nonzero_and_padded_bits_are_clear() {
        for k in [1usize, 2, 31, 32, 33, 100] {
            for id in 0..200u32 {
                let mask = mask_words(k, 99, id);
                assert!(mask.iter().any(|&w| w != 0));
                if k % 32 != 0 {
                    assert_eq!(mask[mask.len() - 1] >> (k % 32), 0);
                }
            }
        }
    }
}
