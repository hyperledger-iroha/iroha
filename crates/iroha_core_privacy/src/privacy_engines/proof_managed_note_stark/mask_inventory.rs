//! One-use, count-only accounting for the four private mask families.
//! No secret, public-input identifier or RNG state crosses a proving call.

use rand::TryRng;
use zeroize::Zeroizing;

use super::super::{
    prover_randomness::{HEALTH_PREFIX_BYTES_V1, guarded_entropy_write_v1},
    transparent_stark::{
        GOLDILOCKS_FP4_DEGREE_V1 as EXT, GoldilocksFieldV1 as F, MAX_FIELD_REJECTION_ATTEMPTS_V1,
    },
};
use super::{
    PROOF_MANAGED_NOTE_COMPOSITION_DEGREE_CHUNKS_V1 as BLOCKS,
    PROOF_MANAGED_NOTE_DEEP_QUERY_COUNT_V1 as DEEP,
    PROOF_MANAGED_NOTE_MASK_DEGREE_V1 as TRACE_DEGREE,
    PROOF_MANAGED_NOTE_QUERY_COUNT_V1 as QUERIES, PROOF_MANAGED_NOTE_SECURITY_LANES_V1 as LANES,
    ProofManagedNoteStarkErrorV1 as Error,
};

/// Each field is consumed by a single phase. A proof never receives an
/// aggregate budget from which one family could borrow another's draws.
pub(super) struct Inventory {
    pub(super) base: Draws,
    pub(super) aux: Draws,
    pub(super) boundary: Draws,
    pub(super) fri: Draws,
    pub(super) openings: Openings,
}

#[must_use]
pub(super) struct Draws(usize);
#[must_use]
pub(super) struct Openings {
    domain: usize,
}

// Both plain and hedge-partitioned streams replay the checked block
// into the first base column. A rejected word cannot increase the number
// of accepted coefficients touched by that block.
const HEALTH_PREFIX_TERMS: usize = HEALTH_PREFIX_BYTES_V1.div_ceil(size_of::<u64>());

const fn trace_has_spare_coordinate(terms: usize) -> bool {
    terms > HEALTH_PREFIX_TERMS + 2 * QUERIES + 2 * EXT * DEEP
}

impl Inventory {
    /// The counted values are canonical Fp words. One Fp4 costs four.
    /// The SHAKE seed is a separate draw before boundary whitening.
    pub(super) fn new(
        widths: (usize, usize),
        domain: usize,
        cap: usize,
        stride: usize,
        fri_terms: usize,
    ) -> Result<Self, Error> {
        let terms = cap.checked_sub(stride).ok_or(Error::InvalidProfile)?;
        // Only the test-only negative profile uses disjoint chunks.
        #[cfg(test)]
        let control = terms == 0;
        #[cfg(not(test))]
        let control = false;
        if (!control && terms != QUERIES + DEEP + 1)
            || !trace_has_spare_coordinate(TRACE_DEGREE + 1)
            || domain < QUERIES
            || !domain.is_power_of_two()
            || cap <= 1
            || fri_terms.checked_add(1) != Some(cap)
        {
            return Err(Error::InvalidProfile);
        }
        let draws = |columns: usize, per_column: usize| {
            columns
                .checked_mul(per_column)
                .filter(|&n| n > 0)
                .map(Draws)
                .ok_or(Error::InvalidProfile)
        };
        Ok(Self {
            base: draws(widths.0, TRACE_DEGREE + 1)?,
            aux: draws(widths.1, TRACE_DEGREE + 1)?,
            boundary: if control {
                Draws(0)
            } else {
                draws(EXT * LANES * (BLOCKS - 1), terms)?
            },
            fri: draws(EXT * LANES, fri_terms)?,
            openings: Openings { domain },
        })
    }
}

impl Openings {
    /// Consume the single post-grinding schedule. DEEP is separately
    /// transcript-derived and excluded from the coset by its own sampler.
    pub(super) fn check(self, indices: &[usize]) -> Result<(), Error> {
        if indices.len() != QUERIES
            || indices
                .iter()
                .enumerate()
                .any(|(i, &x)| x >= self.domain || indices[..i].contains(&x))
        {
            return Err(Error::Transcript);
        }
        Ok(())
    }
}

impl Draws {
    /// Admit exactly the complete set of mask coefficients or discard the
    /// phase. The private sampler never escapes the callback.
    pub(super) fn sample<R: TryRng, T>(
        self,
        source: &mut R,
        sample: impl FnOnce(&mut Counted<'_, R>) -> Result<T, Error>,
    ) -> Result<T, Error> {
        let mut counted = Counted {
            source,
            remaining: self.0,
            attempts: 0,
            poisoned: false,
        };
        let result = sample(&mut counted)?;
        if counted.poisoned || counted.remaining != 0 {
            return Err(Error::Internal);
        }
        Ok(result)
    }
}

pub(super) struct Counted<'a, R> {
    source: &'a mut R,
    remaining: usize,
    attempts: u64,
    poisoned: bool,
}

impl<R: TryRng> TryRng for Counted<'_, R> {
    type Error = Error;

    fn try_next_u32(&mut self) -> Result<u32, Error> {
        self.poisoned = true;
        Err(Error::Randomness)
    }

    fn try_next_u64(&mut self) -> Result<u64, Error> {
        let mut bytes = Zeroizing::new([0; 8]);
        self.try_fill_bytes(bytes.as_mut())?;
        Ok(u64::from_le_bytes(*bytes))
    }

    fn try_fill_bytes(&mut self, output: &mut [u8]) -> Result<(), Error> {
        guarded_entropy_write_v1(output, |bytes| {
            if core::mem::replace(&mut self.poisoned, true)
                || self.remaining == 0
                || bytes.len() != 8
                || self.attempts >= MAX_FIELD_REJECTION_ATTEMPTS_V1
            {
                return Err(Error::Randomness);
            }
            self.source
                .try_fill_bytes(bytes)
                .map_err(|_| Error::Randomness)?;
            // Count canonical words after any whitening with the same
            // predicate as random_goldilocks_v1. Rejections spend only attempts.
            self.attempts += 1;
            let word = u64::from_le_bytes((&*bytes).try_into().map_err(|_| Error::Internal)?);
            if F::canonical(word).is_some() {
                self.remaining -= 1;
                self.attempts = 0;
            }
            self.poisoned = false;
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::transparent_stark::{GOLDILOCKS_MODULUS_V1, random_goldilocks_v1};
    use super::super::NoteQuotientMaskRngV1;
    use super::*;
    use rand::SeedableRng;
    use rand_chacha::ChaCha12Rng;

    #[test]
    fn release_inventory_has_an_unopened_boundary_term_and_exact_fri_offset() {
        let plan = Inventory::new((8, 118), 131072, 18432, 18294, 18431).unwrap();
        assert_eq!((plan.base.0, plan.aux.0), (8 * 976, 118 * 976));
        assert_eq!((plan.boundary.0, plan.fri.0), (3 * 138 * 4, 18431 * 4));
        for (stride, fri) in [
            (18295, 18431),
            (18293, 18431),
            (18294, 18430),
            (18294, 18432),
        ] {
            assert!(Inventory::new((8, 118), 131072, 18432, stride, fri).is_err());
        }
        assert!(Inventory::new((usize::MAX, 118), 131072, 18432, 18294, 18431).is_err());
        let schedule = || {
            Inventory::new((8, 118), 131072, 18432, 18294, 18431)
                .unwrap()
                .openings
        };
        let mut indices = (0..136).rev().collect::<Vec<_>>();
        plan.openings.check(&indices).unwrap();
        assert!(schedule().check(&indices[..135]).is_err());
        indices[135] = indices[4];
        assert!(schedule().check(&indices).is_err());
        indices[135] = 131072;
        assert!(schedule().check(&indices).is_err());
        indices.push(7);
        assert!(schedule().check(&indices).is_err());
    }

    #[test]
    fn incomplete_or_extra_sampling_never_releases_a_phase() {
        let mut source = ChaCha12Rng::from_seed([37; 32]);
        let mut reference = source.clone();
        assert!(matches!(
            Draws(2).sample(&mut source, |r| r.try_next_u64()),
            Err(Error::Internal)
        ));
        reference.try_next_u64().unwrap();
        let expected = reference.try_next_u64().unwrap();
        let result = Draws(1).sample(&mut source, |r| {
            assert!(r.try_next_u64().unwrap() == expected);
            let mut bytes = [0x9a; 8];
            assert!(r.try_fill_bytes(&mut bytes).is_err());
            assert!(bytes == [0; 8]);
            Ok(())
        });
        assert_eq!(result, Err(Error::Internal));
        assert_eq!(
            Draws(1).sample(&mut source, |r| r.try_next_u32()),
            Err(Error::Randomness)
        );
        assert!(
            Draws(1).sample(&mut source, |r| r.try_next_u64()).unwrap()
                == reference.try_next_u64().unwrap()
        );
    }

    #[test]
    fn counted_boundary_matches_every_original_draw_and_the_next_invocation() {
        let mut measured = ChaCha12Rng::from_seed([37; 32]);
        let mut original = measured.clone();
        for _ in 0..2 {
            let plan = Inventory::new((8, 118), 131072, 18432, 18294, 18431).unwrap();
            let domain = b"synthetic-test-role";
            let mut left = NoteQuotientMaskRngV1::new(&mut measured, domain).unwrap();
            let mut right = NoteQuotientMaskRngV1::new(&mut original, domain).unwrap();
            plan.boundary
                .sample(&mut left, |counted| {
                    for _ in 0..3 * 138 * 4 {
                        let actual = random_goldilocks_v1(counted).unwrap();
                        assert!(actual == random_goldilocks_v1(&mut right).unwrap());
                    }
                    Ok(())
                })
                .unwrap();
        }
        assert!(measured.try_next_u64().unwrap() == original.try_next_u64().unwrap());
    }

    #[test]
    fn rejected_words_do_not_count_toward_the_budget() {
        struct Words(u64);
        impl TryRng for Words {
            type Error = core::convert::Infallible;
            fn try_next_u32(&mut self) -> Result<u32, Self::Error> {
                unreachable!()
            }
            fn try_next_u64(&mut self) -> Result<u64, Self::Error> {
                unreachable!()
            }
            fn try_fill_bytes(&mut self, bytes: &mut [u8]) -> Result<(), Self::Error> {
                let word = if self.0 == 0 {
                    7
                } else {
                    self.0 -= 1;
                    GOLDILOCKS_MODULUS_V1
                };
                bytes.copy_from_slice(&word.to_le_bytes());
                Ok(())
            }
        }
        let draw = |rng: &mut Counted<'_, Words>| {
            random_goldilocks_v1(rng)
                .map(|value| value.0)
                .map_err(|_| Error::Randomness)
        };
        assert_eq!(Draws(1).sample(&mut Words(15), draw), Ok(7));
        assert_eq!(
            Draws(1).sample(&mut Words(16), draw),
            Err(Error::Randomness)
        );
    }
    #[test]
    fn checked_prefix_leaves_a_spare_coordinate_beyond_the_trace_openings() {
        assert_eq!(HEALTH_PREFIX_TERMS, 8);
        assert!(!trace_has_spare_coordinate(0));
        assert!(!trace_has_spare_coordinate(288));
        assert!(trace_has_spare_coordinate(289));
        assert!(trace_has_spare_coordinate(TRACE_DEGREE + 1));
    }

    #[test]
    fn checked_prefix_is_spent_by_the_eighth_accepted_word_with_or_without_a_hedge() {
        use super::super::super::prover_randomness::HealthCheckedTryCryptoRngV1;
        use rand::TryCryptoRng;

        struct Blocks<'a>(&'a [u64]);
        impl TryRng for Blocks<'_> {
            type Error = core::convert::Infallible;
            fn try_next_u32(&mut self) -> Result<u32, Self::Error> {
                unreachable!()
            }
            fn try_next_u64(&mut self) -> Result<u64, Self::Error> {
                unreachable!()
            }
            fn try_fill_bytes(&mut self, output: &mut [u8]) -> Result<(), Self::Error> {
                assert_eq!(output.len(), 64);
                let (words, rest) = self.0.split_at(8);
                self.0 = rest;
                for (dst, word) in output.chunks_exact_mut(8).zip(words) {
                    dst.copy_from_slice(&word.to_le_bytes());
                }
                Ok(())
            }
        }
        impl TryCryptoRng for Blocks<'_> {}

        // Preserve the entire suffix while varying the checked block, the
        // number of rejected candidates, and the next reservoir offset.
        fn check(rng: &mut impl TryRng, rejected: u64) {
            Draws(TRACE_DEGREE + 1)
                .sample(rng, |counted| {
                    for index in 0..=TRACE_DEGREE {
                        let expected = if index < HEALTH_PREFIX_TERMS {
                            rejected + index as u64
                        } else {
                            100 + index as u64
                        };
                        assert!(random_goldilocks_v1(counted).unwrap().0 == expected);
                    }
                    Ok(())
                })
                .unwrap();
        }

        for rejected in 0..MAX_FIELD_REJECTION_ATTEMPTS_V1 {
            let mut words = (0..rejected)
                .map(|i| GOLDILOCKS_MODULUS_V1 + i)
                .chain((0..8).map(|i| rejected + i))
                .chain(108..1100)
                .collect::<Vec<_>>();
            let mut plain = Blocks(&words);
            check(
                &mut HealthCheckedTryCryptoRngV1::new(&mut plain).unwrap(),
                rejected,
            );
            let remaining = plain.0.len();
            words.splice(8..8, 2000..2008);
            let mut hedged = Blocks(&words);
            let (mut partition, _seed) = HealthCheckedTryCryptoRngV1::new(&mut hedged)
                .unwrap()
                .partition_initial_block_with_independent_seed_v1(b"synthetic-hedge")
                .unwrap();
            check(&mut partition, rejected);
            assert_eq!(hedged.0.len(), remaining);
        }
    }
}
