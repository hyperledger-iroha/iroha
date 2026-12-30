//! Private adjacent-chunk masks shared by the X509 and note-profile quotient decompositions.
//!
//! With stride s and independent `T_i` of degree below h, replace `Q_i` by
//! `Q_i` + X^s `T_i` - T_{i-1}. The recomposed quotient is unchanged, while each
//! chunk stays below the original FRI cap D by choosing s = D - h. Here h is
//! the number of FRI queries plus the DEEP query and, for every note profile
//! (IPS1, PQS1, APZ1, APX1), one reserved unopened coefficient.
//!
//! For a note profile, fix the verifier's coins and at most 137 distinct opening points.
//! Evaluation of each 138-coefficient Fp4 boundary polynomial is onto at these
//! points. At each point the three independent shifts span the kernel of the
//! four-block recomposition, so the replies are uniform conditional on its
//! AIR-determined sum. Trace and auxiliary masks supply 976 base coefficients
//! for at most 280 scalar disclosures per column. The independent 18,431-term
//! FRI offset covers the entire divided-difference polynomial space. Sampling
//! the masked polynomial once also simulates its folds and 144-coefficient
//! terminal. The offset replies at queried points are implied by that joint view.
//! See `specs/private_settlement.md`, “Private-note proof profile”, for the counts
//! and the outstanding adaptive Fiat–Shamir and unsalted Merkle argument.
//! `boundary_masks_make_block_answers_uniform_given_their_sum` checks the onto claim by
//! exact rank over the quartic field.
//! TODO: complete the joint mixed-native-domain transcript hiding argument for every
//! note profile, including adaptive repeated proofs, full FRI terminals and construction
//! failures, and obtain independent review.

use crate::privacy_engines::aggregate_stark::{
    AggregateProofLayoutV1, AggregateStarkErrorV1 as Error, AggregateStarkParametersV1,
};

/// Public decomposition geometry, derived from the fixed subproof profile.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct QuotientChunkGeometryV1 {
    cap: usize,
    stride: usize,
    masks: usize,
    chunks: usize,
}

impl QuotientChunkGeometryV1 {
    pub(super) fn new_v1(
        layout: &AggregateProofLayoutV1,
        parameters: AggregateStarkParametersV1,
    ) -> Result<Self, Error> {
        layout.validate(parameters)?;
        Self::from_dimensions_v1(
            layout.fri_degree_cap(parameters)?,
            parameters.composition_degree_chunks,
            parameters.query_count,
            usize::from(parameters.masked_note_quotient_v1()),
        )
    }

    fn from_dimensions_v1(
        cap: usize,
        chunks: usize,
        queries: usize,
        unopened_reserve: usize,
    ) -> Result<Self, Error> {
        let masks = queries
            .checked_add(1)
            .and_then(|opened| opened.checked_add(unopened_reserve))
            .ok_or(Error::InvalidLayout)?;
        let stride = cap
            .checked_sub(masks)
            .filter(|s| *s >= masks)
            .ok_or(Error::InvalidLayout)?;
        if chunks < 2 || queries == 0 || stride.checked_mul(chunks).is_none() {
            return Err(Error::InvalidLayout);
        }
        Ok(Self {
            cap,
            stride,
            masks,
            chunks,
        })
    }

    pub(super) const fn stride_v1(self) -> usize {
        self.stride
    }

    /// Charge the only additional live mask owner; full chunks are charged by
    /// the existing D-coefficient chunk reservation. No mask matrix is retained.
    pub(super) const fn mask_scratch_bytes_v1() -> usize {
        core::mem::size_of::<crate::privacy_engines::transparent_stark::GoldilocksFp4V1>()
    }
}

mod prover {
    use super::super::private_table::{PrivateTableV1, zeroize_words_v1};
    use super::*;
    use crate::privacy_engines::{
        aggregate_stark::map_transparent_error_v1,
        transparent_stark::{
            GOLDILOCKS_GENERATOR_V1, GoldilocksFieldV1 as F, GoldilocksFp4V1 as E,
            goldilocks_fp4_ifft_v1, goldilocks_primitive_root_v1, random_goldilocks_fp4_v1,
        },
    };
    use rand::TryRng;

    fn erase_fields(values: &mut [E]) {
        zeroize_words_v1(values);
    }
    fn erase_chunks(values: &mut [Vec<E>]) {
        for row in values {
            erase_fields(row);
        }
    }
    struct Mask(E);
    impl Drop for Mask {
        fn drop(&mut self) {
            erase_fields(core::slice::from_mut(&mut self.0));
        }
    }

    impl QuotientChunkGeometryV1 {
        /// Split all nonzero coefficients without truncation, reserving the full
        /// admitted chunk capacity before any private coefficient is inserted.
        pub(crate) fn split_v1(self, coefficients: &[E]) -> Result<Vec<Vec<E>>, Error> {
            let covered = self
                .stride
                .checked_mul(self.chunks)
                .ok_or(Error::InvalidLayout)?;
            if coefficients.iter().any(|value| !value.is_canonical()) {
                return Err(Error::NonCanonicalField);
            }
            if coefficients
                .get(covered..)
                .is_some_and(|tail| tail.iter().any(|v| *v != E::ZERO))
            {
                return Err(Error::FriDegree);
            }
            let mut chunks = PrivateTableV1::new(Vec::new(), erase_chunks);
            chunks
                .try_reserve_exact(self.chunks)
                .map_err(|_| Error::AllocationFailure)?;
            for index in 0..self.chunks {
                let mut chunk = PrivateTableV1::new(Vec::new(), erase_fields);
                chunk
                    .try_reserve_exact(self.cap)
                    .map_err(|_| Error::AllocationFailure)?;
                let start = index.checked_mul(self.stride).ok_or(Error::InvalidLayout)?;
                let end = start
                    .checked_add(self.stride)
                    .ok_or(Error::InvalidLayout)?
                    .min(coefficients.len());
                if start < end {
                    // Keep the public slice geometry even when private high
                    // coefficients vanish. Trimming by value exposes their
                    // position through scan work and the last chunk's length.
                    chunk.extend_from_slice(&coefficients[start..end]);
                }
                chunks.push(chunk.into_vec());
            }
            Ok(chunks.into_vec())
        }

        /// Add independently sampled masks before any composition commitment.
        /// The caller owns every chunk in a clearing guard across this operation:
        /// entropy failure can leave a partial private result, which must be dropped.
        pub(crate) fn blind_v1<R: TryRng>(
            self,
            chunks: &mut [Vec<E>],
            rng: &mut R,
        ) -> Result<(), Error> {
            if chunks.len() != self.chunks
                || chunks.iter().any(|chunk| {
                    chunk.len() > self.stride
                        || chunk.capacity() < self.cap
                        || chunk.iter().any(|value| !value.is_canonical())
                })
            {
                return Err(Error::InvalidLayout);
            }
            // Every reservation precedes private writes. Resizing cannot allocate.
            for (index, chunk) in chunks.iter_mut().enumerate() {
                let len = if index + 1 < self.chunks {
                    self.cap
                } else {
                    chunk.len().max(self.masks)
                };
                chunk.resize(len, E::ZERO);
            }
            for index in 0..self.chunks - 1 {
                for offset in 0..self.masks {
                    let mask =
                        Mask(random_goldilocks_fp4_v1(rng).map_err(map_transparent_error_v1)?);
                    chunks[index][self.stride + offset] =
                        chunks[index][self.stride + offset].add(mask.0);
                    chunks[index + 1][offset] = chunks[index + 1][offset].sub(mask.0);
                }
            }
            Ok(())
        }

        /// Consume one quotient codeword and return independently blinded chunk
        /// codewords, clearing all intermediate private owners on every exit.
        pub(crate) fn split_evaluations_v1<R: TryRng>(
            self,
            evaluations: Vec<E>,
            log: u8,
            rng: &mut R,
        ) -> Result<Vec<Vec<E>>, Error> {
            let chunks = PrivateTableV1::new(
                self.blinded_subgroup_coefficients_v1(evaluations, log, rng)?,
                erase_chunks,
            );
            super::super::aggregate_stark::evaluate_composition_coefficients_v1(&chunks, log)
        }

        /// Coefficients of each blinded chunk, suitable for both commitment and DEEP division.
        pub(crate) fn blinded_subgroup_coefficients_v1<R: TryRng>(
            self,
            evaluations: Vec<E>,
            input_log: u8,
            rng: &mut R,
        ) -> Result<Vec<Vec<E>>, Error> {
            // Adopt the original private allocation before any fallible check.
            let mut coefficients = PrivateTableV1::new(evaluations, erase_fields);
            let rows = 1usize
                .checked_shl(u32::from(input_log))
                .ok_or(Error::InvalidLayout)?;
            if coefficients.len() != rows || coefficients.iter().any(|v| !v.is_canonical()) {
                return Err(Error::InvalidLayout);
            }
            let root = goldilocks_primitive_root_v1(input_log).map_err(map_transparent_error_v1)?;
            goldilocks_fp4_ifft_v1(&mut coefficients, root).map_err(map_transparent_error_v1)?;
            let shift = F(GOLDILOCKS_GENERATOR_V1)
                .inv()
                .ok_or(Error::InvalidLayout)?;
            let mut power = F::ONE;
            for coefficient in &mut *coefficients {
                *coefficient = coefficient.mul_base(power);
                power = power.mul(shift);
            }
            let mut chunks = PrivateTableV1::new(self.split_v1(&coefficients)?, erase_chunks);
            drop(coefficients);
            self.blind_v1(&mut chunks, rng)?;
            Ok(chunks.into_vec())
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use crate::privacy_engines::private_table::inspection;
        use rand::SeedableRng;
        use rand_chacha::ChaCha12Rng;

        fn value(index: usize) -> E {
            E::canonical([index as u64 + 1, index as u64 + 3, 5, 7]).unwrap()
        }
        fn evaluate(coefficients: &[E], point: E) -> E {
            coefficients
                .iter()
                .rev()
                .fold(E::ZERO, |sum, coefficient| sum.mul(point).add(*coefficient))
        }
        // Independent coefficient convolution: no polynomial evaluator or FFT
        // shared with the constructor participates in this cancellation check.
        fn recompose(chunks: &[Vec<E>], stride: usize) -> Vec<E> {
            let mut result =
                vec![E::ZERO; chunks.len() * stride + chunks.iter().map(Vec::len).max().unwrap()];
            for (index, chunk) in chunks.iter().enumerate() {
                for (degree, coefficient) in chunk.iter().enumerate() {
                    result[index * stride + degree] =
                        result[index * stride + degree].add(*coefficient);
                }
            }
            result
        }

        #[test]
        fn fixed_profile_strides_preserve_degree_caps_and_quotient_capacity() {
            for (cap, chunks, reserve, stride, maximum) in [
                (589_824, 6, 0, 589_687, 3_158_433),
                (9_216, 4, 0, 9_079, 34_851),
                (18_432, 4, 1, 18_294, 53_052),
            ] {
                let geometry =
                    QuotientChunkGeometryV1::from_dimensions_v1(cap, chunks, 136, reserve).unwrap();
                assert_eq!(geometry.stride_v1(), stride);
                assert_eq!(geometry.masks, 137 + reserve);
                assert_eq!(stride + geometry.masks, cap);
                assert!(maximum < stride * chunks);
            }
            for (cap, chunks, queries) in [
                (0, 4, 136),
                (137, 4, 136),
                (273, 4, 136),
                (9216, 1, 136),
                (9216, 4, 0),
                (9216, 4, usize::MAX),
                (usize::MAX, 4, 136),
            ] {
                assert!(
                    QuotientChunkGeometryV1::from_dimensions_v1(cap, chunks, queries, 0).is_err()
                );
            }
            assert_eq!(QuotientChunkGeometryV1::mask_scratch_bytes_v1(), 32);
        }

        #[test]
        fn adjacent_masks_cancel_in_every_coefficient_with_distinct_private_randomness() {
            let geometry = QuotientChunkGeometryV1::from_dimensions_v1(16, 4, 3, 0).unwrap();
            for nonzero in [false, true] {
                let coefficients: Vec<_> = (0..geometry.stride * geometry.chunks)
                    .map(|index| if nonzero { value(index) } else { E::ZERO })
                    .collect();
                let mut first =
                    PrivateTableV1::new(geometry.split_v1(&coefficients).unwrap(), erase_chunks);
                let mut second =
                    PrivateTableV1::new(geometry.split_v1(&coefficients).unwrap(), erase_chunks);
                let pointers: Vec<_> = first.iter().map(Vec::as_ptr).collect();
                geometry
                    .blind_v1(&mut first, &mut ChaCha12Rng::from_seed([17; 32]))
                    .unwrap();
                geometry
                    .blind_v1(&mut second, &mut ChaCha12Rng::from_seed([19; 32]))
                    .unwrap();
                assert_ne!(*first, *second);
                assert_eq!(first.iter().map(Vec::as_ptr).collect::<Vec<_>>(), pointers);
                for chunks in [&*first, &*second] {
                    assert!(chunks.iter().all(|chunk| chunk.len() <= geometry.cap));
                    let actual = recompose(chunks, geometry.stride);
                    assert_eq!(&actual[..coefficients.len()], coefficients.as_slice());
                    assert!(actual[coefficients.len()..].iter().all(|v| *v == E::ZERO));
                    for point in [E::ZERO, E::ONE, value(53)] {
                        let direct =
                            chunks
                                .iter()
                                .enumerate()
                                .fold(E::ZERO, |sum, (index, chunk)| {
                                    sum.add(
                                        evaluate(chunk, point)
                                            .mul(point.pow((index * geometry.stride) as u128)),
                                    )
                                });
                        assert_eq!(direct, evaluate(&coefficients, point));
                    }
                }
            }
        }

        /// Rank over the quartic field by Gaussian elimination.
        fn rank(mut rows: Vec<Vec<E>>) -> usize {
            let width = rows.first().map_or(0, Vec::len);
            let mut rank = 0;
            for column in 0..width {
                let Some(pivot) = (rank..rows.len()).find(|&row| rows[row][column] != E::ZERO)
                else {
                    continue;
                };
                rows.swap(rank, pivot);
                let inverse = rows[rank][column].inv().unwrap();
                let pivot_row = rows[rank]
                    .iter()
                    .map(|value| value.mul(inverse))
                    .collect::<Vec<_>>();
                for row in rows.iter_mut().skip(rank + 1) {
                    let factor = row[column];
                    if factor != E::ZERO {
                        for (value, pivot_value) in row.iter_mut().zip(&pivot_row) {
                            *value = value.sub(factor.mul(*pivot_value));
                        }
                    }
                }
                rows[rank] = pivot_row;
                rank += 1;
            }
            rank
        }
        /// `count - 1` distinct points of the 2^17 evaluation coset and one quartic point off it.
        fn opening_points(count: usize) -> Vec<E> {
            let log = 17;
            let root = goldilocks_primitive_root_v1(log).unwrap();
            let shift = F(GOLDILOCKS_GENERATOR_V1);
            let mut points = (0..count - 1)
                .map(|index| E::from_base(shift.mul(root.pow((index * 997 + 5) as u128))))
                .collect::<Vec<_>>();
            let deep = E::canonical([11, 13, 17, 19]).unwrap();
            assert_ne!(deep.pow(1 << log), E::from_base(shift.pow(1 << log)));
            points.push(deep);
            points
        }
        /// Answers of the first `chunks - 1` blocks of the zero quotient at `points`, after
        /// one independent blinding by the production code; checks that the last block is
        /// fixed by the recomposition.
        fn zero_quotient_answers(
            geometry: QuotientChunkGeometryV1,
            points: &[E],
            rng: &mut ChaCha12Rng,
        ) -> Vec<E> {
            let mut chunks = PrivateTableV1::new(geometry.split_v1(&[]).unwrap(), erase_chunks);
            geometry.blind_v1(&mut chunks, rng).unwrap();
            let mut answers = Vec::new();
            for point in points {
                let values = chunks
                    .iter()
                    .map(|chunk| evaluate(chunk, *point))
                    .collect::<Vec<_>>();
                let sum = values
                    .iter()
                    .enumerate()
                    .fold(E::ZERO, |sum, (index, value)| {
                        sum.add(value.mul(point.pow((index * geometry.stride) as u128)))
                    });
                assert_eq!(sum, E::ZERO, "the masks cancel in the recomposition");
                answers.extend_from_slice(&values[..geometry.chunks - 1]);
            }
            answers
        }

        // The answers of all four blocks at k distinct opening points are an affine image of
        // the 3h mask coefficients, constrained only by the k AIR-determined sums. If the
        // linear part has rank 3k, uniform masks make the 3k free answers uniform: the
        // disclosed blocks carry no information beyond their sum. Samples of the production
        // blinding of the zero quotient span that image.
        #[test]
        fn boundary_masks_make_block_answers_uniform_given_their_sum() {
            // Reduced profile with the note reserve: 5 queries, h = 7, stride 57.
            let geometry = QuotientChunkGeometryV1::from_dimensions_v1(64, 4, 5, 1).unwrap();
            assert_eq!((geometry.stride, geometry.masks), (57, 7));
            let mut rng = ChaCha12Rng::from_seed([0x5b; 32]);
            // 5 queries and one DEEP point: onto. h points: still onto. One more point than
            // mask coefficients: the answers become dependent.
            for (points, expected) in [(6, 18), (7, 21), (8, 21)] {
                let points = opening_points(points);
                let samples = (0..3 * geometry.masks + 4)
                    .map(|_| zero_quotient_answers(geometry, &points, &mut rng))
                    .collect::<Vec<_>>();
                assert_eq!(rank(samples), expected);
            }
        }

        // The production note geometry (cap 18,432, 136 queries, reserve 1): the blinding
        // writes T_i at the top of block i and -T_i at the bottom of block i + 1 and nothing
        // else, so at a point x the free answers are (x^s T0, x^s T1 - T0, x^s T2 - T1). Their
        // map from the 414 mask coefficients has rank 3 * 137 at 136 coset points and one DEEP
        // point.
        #[test]
        fn production_note_boundary_masks_are_onto_at_every_opening() {
            let geometry = QuotientChunkGeometryV1::from_dimensions_v1(18_432, 4, 136, 1).unwrap();
            let (stride, masks) = (geometry.stride, geometry.masks);
            assert_eq!((stride, masks), (18_294, 138));
            let mut chunks = PrivateTableV1::new(geometry.split_v1(&[]).unwrap(), erase_chunks);
            geometry
                .blind_v1(&mut chunks, &mut ChaCha12Rng::from_seed([0x5c; 32]))
                .unwrap();
            for (index, chunk) in chunks.iter().enumerate() {
                for (degree, value) in chunk.iter().enumerate() {
                    let top = index + 1 < geometry.chunks && degree >= stride;
                    let bottom = index > 0 && degree < masks;
                    if top {
                        assert_eq!(*value, chunks[index + 1][degree - stride].neg());
                    } else if !bottom {
                        assert_eq!(*value, E::ZERO, "block {index} coefficient {degree}");
                    }
                }
            }
            let points = opening_points(137);
            let mut rows = Vec::new();
            for point in &points {
                let powers = (0..masks)
                    .scan(E::ONE, |power, _| {
                        let current = *power;
                        *power = power.mul(*point);
                        Some(current)
                    })
                    .collect::<Vec<_>>();
                let shifted = point.pow(stride as u128);
                for block in 0..geometry.chunks - 1 {
                    let mut row = vec![E::ZERO; (geometry.chunks - 1) * masks];
                    for (term, power) in powers.iter().enumerate() {
                        row[block * masks + term] = shifted.mul(*power);
                        if block > 0 {
                            row[(block - 1) * masks + term] = power.neg();
                        }
                    }
                    rows.push(row);
                }
            }
            assert_eq!(rank(rows), 3 * points.len());
        }

        #[test]
        fn canonical_split_keeps_last_admitted_coefficient_and_refuses_hidden_tail() {
            let geometry = QuotientChunkGeometryV1::from_dimensions_v1(16, 4, 3, 0).unwrap();
            let mut coefficients = vec![E::ZERO; geometry.stride * geometry.chunks + 3];
            coefficients[geometry.stride * geometry.chunks - 1] = value(7);
            let chunks = geometry.split_v1(&coefficients).unwrap();
            assert_eq!(chunks.last().unwrap().len(), geometry.stride);
            assert_eq!(chunks.last().unwrap().last(), Some(&value(7)));
            coefficients[geometry.stride * geometry.chunks] = E::ONE;
            assert_eq!(geometry.split_v1(&coefficients), Err(Error::FriDegree));
            coefficients[geometry.stride * geometry.chunks] = E::ZERO;
            assert_eq!(
                geometry
                    .split_v1(&[])
                    .unwrap()
                    .iter()
                    .map(Vec::len)
                    .sum::<usize>(),
                0
            );
            assert!(geometry.split_v1(&coefficients).is_ok());
        }

        #[test]
        fn private_coefficient_values_do_not_change_chunk_geometry_or_mask_consumption() {
            let geometry = QuotientChunkGeometryV1::from_dimensions_v1(16, 4, 3, 0).unwrap();
            for length in [0, 1, geometry.stride + 1, geometry.stride * geometry.chunks] {
                let zero = vec![E::ZERO; length];
                let dense: Vec<_> = (0..length).map(value).collect();
                let mut sparse = vec![E::ZERO; length];
                if let Some(first) = sparse.first_mut() {
                    *first = value(11);
                }
                let mut expected = None;
                for coefficients in [&zero, &sparse, &dense] {
                    let mut chunks =
                        PrivateTableV1::new(geometry.split_v1(coefficients).unwrap(), erase_chunks);
                    let before: Vec<_> = chunks.iter().map(|v| (v.len(), v.capacity())).collect();
                    let mut rng = ChaCha12Rng::from_seed([43; 32]);
                    geometry.blind_v1(&mut chunks, &mut rng).unwrap();
                    let after: Vec<_> = chunks.iter().map(|v| (v.len(), v.capacity())).collect();
                    let observed = (
                        before,
                        after,
                        rng.try_next_u64().expect("test RNG draw succeeds"),
                    );
                    if let Some(expected) = &expected {
                        assert_eq!(&observed, expected);
                    } else {
                        expected = Some(observed);
                    }
                    let actual = recompose(&chunks, geometry.stride);
                    assert_eq!(&actual[..length], coefficients.as_slice());
                    assert!(actual[length..].iter().all(|v| *v == E::ZERO));
                }
            }
        }

        #[test]
        fn invalid_chunk_owners_are_rejected_before_entropy_or_private_mutation() {
            let geometry = QuotientChunkGeometryV1::from_dimensions_v1(16, 4, 3, 0).unwrap();
            for malformed in 0..3 {
                let mut chunks = geometry.split_v1(&[value(7)]).unwrap();
                match malformed {
                    0 => {
                        chunks.pop();
                    }
                    1 => {
                        chunks[3].resize(geometry.stride + 1, E::ONE);
                    }
                    _ => {
                        chunks[3] = Vec::new();
                    }
                }
                let expected = chunks.clone();
                let mut rng = ChaCha12Rng::from_seed([23; 32]);
                let mut untouched = rng.clone();
                assert_eq!(
                    geometry.blind_v1(&mut chunks, &mut rng),
                    Err(Error::InvalidLayout)
                );
                assert_eq!(chunks, expected);
                assert_eq!(
                    rng.try_next_u64().expect("test RNG draw succeeds"),
                    untouched.try_next_u64().expect("test RNG draw succeeds")
                );
            }
        }

        struct PartialEntropy {
            draws: usize,
            unwind: bool,
        }
        impl TryRng for PartialEntropy {
            type Error = std::io::Error;
            fn try_next_u32(&mut self) -> Result<u32, Self::Error> {
                unreachable!("byte sampler")
            }
            fn try_next_u64(&mut self) -> Result<u64, Self::Error> {
                unreachable!("byte sampler")
            }
            fn try_fill_bytes(&mut self, destination: &mut [u8]) -> Result<(), Self::Error> {
                assert_eq!(destination.len(), 8);
                if self.draws == 6 {
                    destination.fill(0x5a);
                    assert!(!self.unwind, "injected entropy unwind");
                    return Err(std::io::Error::other("injected entropy failure"));
                }
                destination.copy_from_slice(&(17 + self.draws as u64).to_le_bytes());
                self.draws += 1;
                Ok(())
            }
        }

        #[test]
        fn private_owners_clear_after_success_partial_entropy_failure_and_unwind() {
            let geometry = QuotientChunkGeometryV1::from_dimensions_v1(16, 4, 3, 0).unwrap();
            for failure in [None, Some(false), Some(true)] {
                let (outcome, observations) = inspection::observe_v1(|| {
                    std::panic::catch_unwind(|| {
                        let mut chunks = PrivateTableV1::new(
                            geometry.split_v1(&[value(11)]).unwrap(),
                            erase_chunks,
                        );
                        match failure {
                            None => geometry
                                .blind_v1(&mut chunks, &mut ChaCha12Rng::from_seed([31; 32])),
                            Some(unwind) => geometry
                                .blind_v1(&mut chunks, &mut PartialEntropy { draws: 0, unwind }),
                        }
                    })
                });
                match failure {
                    None => assert!(outcome.unwrap().is_ok()),
                    Some(false) => assert!(outcome.unwrap().is_err()),
                    Some(true) => assert!(outcome.is_err()),
                }
                let expected_masks = if failure.is_none() {
                    (geometry.chunks - 1) * geometry.masks
                } else {
                    1
                };
                assert_eq!(
                    observations.iter().map(|row| row.cells).sum::<usize>(),
                    (geometry.chunks - 1) * geometry.cap + geometry.masks + expected_masks
                );
                assert!(observations.iter().any(|row| row.nonzero_before > 0));
                assert!(observations.iter().all(|row| row.nonzero_after == 0));
            }
        }

        #[test]
        fn coset_split_recomposes_at_all_rows_and_rejects_forbidden_degree() {
            let geometry = QuotientChunkGeometryV1::from_dimensions_v1(16, 4, 3, 0).unwrap();
            let root = goldilocks_primitive_root_v1(6).unwrap();
            let shift = F(GOLDILOCKS_GENERATOR_V1);
            let coefficients: Vec<_> = (0..48).map(value).collect();
            let original: Vec<_> = (0..64)
                .map(|index| evaluate(&coefficients, E::from_base(shift.mul(root.pow(index)))))
                .collect();
            let chunks = geometry
                .split_evaluations_v1(original.clone(), 6, &mut ChaCha12Rng::from_seed([37; 32]))
                .unwrap();
            for (row, expected) in original.iter().enumerate() {
                let point = E::from_base(shift.mul(root.pow(row as u128)));
                let actual = chunks
                    .iter()
                    .enumerate()
                    .fold(E::ZERO, |sum, (index, chunk)| {
                        sum.add(chunk[row].mul(point.pow((index * geometry.stride) as u128)))
                    });
                assert_eq!(actual, *expected);
            }
            let forbidden: Vec<_> = (0..64)
                .map(|index| E::from_base(shift.mul(root.pow(index))).pow(48))
                .collect();
            assert_eq!(
                geometry.split_evaluations_v1(forbidden, 6, &mut ChaCha12Rng::from_seed([41; 32])),
                Err(Error::FriDegree)
            );
            let (result, observations) = inspection::observe_v1(|| {
                geometry.split_evaluations_v1(
                    vec![value(7); 63],
                    6,
                    &mut ChaCha12Rng::from_seed([43; 32]),
                )
            });
            assert_eq!(result, Err(Error::InvalidLayout));
            assert_eq!(observations.iter().map(|row| row.cells).sum::<usize>(), 63);
            assert!(observations.iter().all(|row| row.nonzero_after == 0));
        }
    }
}
