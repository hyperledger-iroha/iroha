//! One opening for the three salts at a single private Merkle position.
//! The wire salt is secret until all three private rows are opened together.
//! It is never the proof RNG key. Never reuse it across positions or proofs.
//! The mobile prover and stock decoder use this same pinned expansion.

use plonky2::hash::hash_types::RichField;
use rand::{Rng, SeedableRng, rngs::ChaCha20Rng};

// Reject noncanonical draws. Bound work even on adversarial public inputs.
fn sample<F: RichField>(mut next: impl FnMut() -> u64) -> Option<[F; 4]> {
    let mut out = [F::ZERO; 4];
    let mut filled = 0;
    for _ in 0..16 {
        let word = next();
        if word < F::ORDER {
            out[filled] = F::from_canonical_u64(word);
            filled += 1;
            if filled == out.len() {
                return Some(out);
            }
        }
    }
    None
}

/// Counter zero, stream [index LE32, phase, 1, 'P', 'K']. Product and
/// quotient use disjoint streams. The four key words are canonical LE64.
pub(crate) fn derive<F: RichField>(seed: [F; 4], index: usize, phase: u8) -> Option<[F; 4]> {
    let index = u32::try_from(index).ok()?;
    if !matches!(phase, 2 | 3) {
        return None;
    }
    let mut key = [0; 32];
    for (chunk, word) in key.as_chunks_mut::<8>().0.iter_mut().zip(seed) {
        chunk.copy_from_slice(&word.to_canonical_u64().to_le_bytes());
    }
    let mut rng = ChaCha20Rng::from_seed(key);
    rng.set_stream(0x4b50_0100_0000_0000 | (u64::from(phase) << 32) | u64::from(index));
    sample(|| rng.next_u64())
}

#[cfg(test)]
mod tests {
    use super::*;
    use plonky2::field::{
        goldilocks_field::GoldilocksField as F,
        types::{Field, Field64},
    };

    #[test]
    fn independent_chacha_vectors_and_boundaries() {
        // OpenSSL enc -chacha20 with key 00..1f and 32 zero input bytes.
        let key = core::array::from_fn(|i| {
            F::from_canonical_u64(u64::from_le_bytes(core::array::from_fn(|j| {
                (8 * i + j) as u8
            })))
        });
        let index = (1 << 21) - 1;
        for (phase, vector) in [
            (
                2,
                [
                    0x26e8aa659b7340e0,
                    0x1568ba814074cf90,
                    0xc34884a5bca153cf,
                    0x008f4ed46f397535,
                ],
            ),
            (
                3,
                [
                    0x8c0d3dc07c889cc1,
                    0x5bea1d19fe4dfc05,
                    0xe05149b618c5d8e9,
                    0xa0252043098026a7,
                ],
            ),
        ] {
            assert_eq!(
                derive(key, index, phase),
                Some(vector.map(F::from_canonical_u64))
            );
        }
        let mut seen = std::collections::HashSet::new();
        for i in [0, 1, 3, 4, 255, 256, 32767, 32768, index] {
            for phase in [2, 3] {
                assert!(seen.insert(derive(key, i, phase).unwrap()));
            }
        }
        for phase in [0, 1, 4, 255] {
            assert!(derive(key, index, phase).is_none());
        }
        let mut draws = [F::ORDER, 10, u64::MAX, 11, 12, 13].into_iter();
        assert_eq!(
            sample::<F>(|| draws.next().unwrap()),
            Some([10, 11, 12, 13].map(F::from_canonical_u64))
        );
        assert!(sample::<F>(|| F::ORDER).is_none());
    }
}
