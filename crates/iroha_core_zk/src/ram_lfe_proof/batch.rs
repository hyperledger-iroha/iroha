//! Public challenges for the experimental affine proof streams.
//! Each row covers every coefficient. Its seed binds the statement and
//! the full ordered list of commitments before any row can be derived.

use iroha_crypto::xof::shake256_into;
use iroha_fhe::{modular::mod_pow_u64, ntt::negacyclic_multiply_ntt};
use sha3::{Digest as _, Sha3_384};

use super::Error;
use rayon::prelude::*;

pub(super) const WINDOW: usize = 4;
// The caller alone reads the stream or prepares linked witnesses. Stop
// reading on the first error, but verify any preceding proofs so an invalid
// prefix still takes precedence over a subsequent EOF. Indexed collection
// preserves the order of proof bytes and errors regardless of scheduling.
pub(super) fn run_window<T: Send, U: Send>(
    count: usize,
    mut prepare: impl FnMut(usize) -> Result<T, Error>,
    work: impl Fn(usize, T) -> Result<U, Error> + Sync,
) -> Result<Vec<U>, Error> {
    if count > WINDOW {
        return Err(Error::Layout);
    }
    let mut jobs = Vec::with_capacity(count);
    for i in 0..count {
        let job = prepare(i);
        let stop = job.is_err();
        jobs.push(job);
        if stop {
            break;
        }
    }
    jobs.into_par_iter()
        .enumerate()
        .map(|(i, job)| job.and_then(|input| work(i, input)))
        .collect::<Vec<_>>()
        .into_iter()
        .collect()
}

/// Independent dense rows per retained prime.
pub(super) const ROUNDS: usize = 6;
const COMMITMENTS: &[u8] = b"iroha.ram_lfe.v1.batch_commitments";
const WEIGHTS: &[u8] = b"iroha.ram_lfe.v1.batch_weights";

/// Fiat-Shamir seed shared by all blocks of a single relation.
pub(super) struct Challenges([u8; 48]);

impl Challenges {
    /// Frame each variable-length input with its little-endian u64 length.
    /// Commitments are fixed-width, so only their count needs a prefix.
    pub(super) fn new(domain: &[u8], statement: &[u8], commitments: &[[u8; 48]]) -> Self {
        let mut hash = Sha3_384::new()
            .chain_update(COMMITMENTS)
            .chain_update((domain.len() as u64).to_le_bytes())
            .chain_update(domain)
            .chain_update((statement.len() as u64).to_le_bytes())
            .chain_update(statement)
            .chain_update((commitments.len() as u64).to_le_bytes());
        for commitment in commitments {
            hash.update(commitment);
        }
        Self(hash.finalize().into())
    }

    /// Include the complete seed in each proof statement.
    pub(super) fn digest(&self) -> [u8; 48] {
        self.0
    }

    /// Draw a row of uniform residues, including zero, for one component.
    /// Callers supply a checked profile prime and public ring degree.
    pub(super) fn weights(
        &self,
        prime: u64,
        round: usize,
        role: u8,
        n: usize,
    ) -> Result<Vec<u64>, Error> {
        if prime < 2 || !(1..=32_768).contains(&n) {
            return Err(Error::Layout);
        }
        let frame: &[&[u8]] = &[
            WEIGHTS,
            &self.0,
            &prime.to_le_bytes(),
            &(round as u64).to_le_bytes(),
            &[role],
            &(n as u64).to_le_bytes(),
        ];
        // Discard 2^64 mod prime words from the low end of the range so
        // every residue has exactly the same number of representatives.
        let threshold = prime.wrapping_neg() % prime;
        let mut row = Vec::with_capacity(n);
        let mut bytes = vec![0; (n + 16) * 8];
        let mut used = 0;
        loop {
            shake256_into(frame, &mut bytes);
            for &chunk in bytes[used..].as_chunks::<8>().0 {
                let word = u64::from_le_bytes(chunk);
                if word >= threshold {
                    row.push(word % prime);
                    if row.len() == n {
                        return Ok(row);
                    }
                }
            }
            // Bound work to one prefix extension. Fail closed on exhaustion.
            if used != 0 {
                return Err(Error::Layout);
            }
            // Extend the same SHAKE stream after unusually many rejections.
            // The prefix already consumed must never contribute twice.
            used = bytes.len();
            bytes.resize(2 * used, 0);
        }
    }
}

/// Transpose multiplication by a public mask in the negacyclic ring.
/// The transpose multiplies by mask(X^-1), where X^-i = -X^(n-i) for
/// 0 < i < n. Both input vectors must contain canonical field elements.
pub(super) fn transpose(
    mask: &[u64],
    weights: &[u64],
    root: u64,
    prime: u64,
) -> Result<Vec<u64>, Error> {
    let n = mask.len();
    if !n.is_power_of_two()
        || weights.len() != n
        || prime <= 2
        || root >= prime
        || mod_pow_u64(root, n as u64, prime) != prime - 1
        || mask.iter().chain(weights).any(|&v| v >= prime)
    {
        return Err(Error::Layout);
    }
    let mut adjoint = Vec::with_capacity(n);
    adjoint.push(mask[0]);
    adjoint.extend(
        mask[1..]
            .iter()
            .rev()
            .map(|&v| if v == 0 { 0 } else { prime - v }),
    );
    negacyclic_multiply_ntt(&adjoint, weights, root, prime).ok_or(Error::Layout)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn committed_challenge_and_rejection_vectors() {
        // Independent hashlib vectors. The large modulus forces the row
        // to consume 60 words, including 28 rejections and a buffer refill.
        let seed = Challenges::new(b"control", b"receipt", &[[7; 48], [9; 48]]);
        assert_eq!(
            hex::encode(seed.digest()),
            concat!(
                "7d5ea7ffcc76a8b784332a5a7c4442486012e26dfc9b38fe",
                "e339d9fa6416ae0d591de3df4423b88c7121f9006550adce"
            )
        );
        assert_eq!(
            seed.weights(17, 3, 1, 8).unwrap(),
            [13, 14, 8, 11, 14, 15, 1, 6]
        );
        let q = 9_223_372_036_854_775_837;
        let row = seed.weights(q, 3, 1, 32).unwrap();
        assert_eq!(row.len(), 32);
        assert!(row.iter().all(|&v| v < q));
        assert_eq!(row[0], 3_055_556_506_591_748_666);
        assert_eq!(row[24], 2_192_277_287_910_109_159);
        assert_eq!(row[31], 8_501_123_650_351_745_275);
        assert!(seed.weights(0, 3, 1, 8).is_err());
        assert!(seed.weights(1, 3, 1, 8).is_err());
        assert!(seed.weights(17, 3, 1, 0).is_err());
        assert!(seed.weights(17, 3, 1, 32_769).is_err());
    }

    #[test]
    fn all_commitments_and_row_coordinates_are_bound() {
        let images = [[1; 48], [2; 48], [3; 48]];
        let seed = Challenges::new(b"a", b"bc", &images);
        let row = seed.weights(257, 0, 0, 128).unwrap();
        assert_eq!(row.len(), 128);
        assert!(row.iter().all(|&v| v < 257));
        for other in [
            Challenges::new(b"ab", b"c", &images),
            Challenges::new(b"d", b"bc", &images),
            Challenges::new(b"a", b"bd", &images),
            Challenges::new(b"a", b"bc", &images[..2]),
            Challenges::new(b"a", b"bc", &[images[1], images[0], images[2]]),
        ] {
            assert_ne!(other.digest(), seed.digest());
            assert_ne!(other.weights(257, 0, 0, 128).unwrap(), row);
        }
        for i in 0..images.len() {
            let mut changed = images;
            changed[i][47] ^= 1;
            assert_ne!(
                Challenges::new(b"a", b"bc", &changed).digest(),
                seed.digest()
            );
        }
        assert_eq!(ROUNDS, 6);
        for round in 1..ROUNDS {
            assert_ne!(seed.weights(257, round, 0, 128).unwrap(), row);
        }
        assert_ne!(seed.weights(257, 0, 1, 128).unwrap(), row);
        assert_ne!(seed.weights(263, 0, 0, 128).unwrap(), row);
        assert_ne!(seed.weights(257, 0, 0, 129).unwrap()[..128], row);
    }

    #[test]
    fn transpose_matches_each_direct_monomial_product() {
        let mask = [11, 0, 3, 9, 16, 1, 0, 8];
        let weights = [0, 1, 7, 15, 16, 13, 2, 4];
        let actual = transpose(&mask, &weights, 3, 17).unwrap();
        for (shift, &coefficient) in actual.iter().enumerate() {
            let mut dot = 0i128;
            for (index, &value) in mask.iter().enumerate() {
                let destination = index + shift;
                let term = i128::from(value) * i128::from(weights[destination % 8]);
                dot += if destination < 8 { term } else { -term };
            }
            assert_eq!(i128::from(coefficient), dot.rem_euclid(17));
        }
        assert_eq!(transpose(&[7], &[8], 16, 17).unwrap(), [5]);
    }

    #[test]
    fn transpose_rejects_invalid_ring_and_noncanonical_words() {
        let mask = [1, 2];
        for (lhs, rhs, root, prime) in [
            (&[][..], &[][..], 4, 17),
            (&mask, &[1][..], 4, 17),
            (&[1, 2, 3], &[1, 2, 3], 4, 17),
            (&mask, &mask, 0, 0),
            (&mask, &mask, 1, 2),
            (&mask, &mask, 1, 17),
            (&mask, &mask, 21, 17),
            (&[17, 1], &mask, 4, 17),
            (&mask, &[1, 17], 4, 17),
        ] {
            assert!(matches!(
                transpose(lhs, rhs, root, prime),
                Err(Error::Layout)
            ));
        }
    }
}
