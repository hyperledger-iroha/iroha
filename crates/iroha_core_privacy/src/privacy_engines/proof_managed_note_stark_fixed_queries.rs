//! Exact selected-query evaluation of compiled profiles' public fixed polynomials.
//!
//! The values are the same degree-<N interpolants used by the prover's IFFT/LDE.
//! All inputs come from the compiled adapter; proof bytes supply neither these
//! polynomials nor their evaluations. The verifier uses one path for every profile.
//! The same interpolants are evaluated at the transcript-derived out-of-domain
//! point, where the verifier checks the complete AIR.

use super::{
    E, F, ProofManagedNoteStarkErrorV1, checked_trace_size_v1, map_aggregate_error_v1,
    map_transparent_error_v1,
};
use crate::privacy_engines::{
    aggregate_stark::{batch_invert_fp4_nonzero_v1, map_verification_batch_v1},
    transparent_stark::{
        GOLDILOCKS_GENERATOR_V1, GoldilocksFp4DotV1, goldilocks_batch_invert_v1,
        goldilocks_primitive_root_v1,
    },
};
use std::collections::BTreeMap;

/// At most four native cosets retain weight tables and inversion scratch at once.
const COSET_BATCH: usize = 4;

enum Column {
    Constant(F),
    Dense {
        offset: F,
        deltas: Vec<F>,
        small_sum: bool,
    },
    Sparse {
        offset: F,
        deltas: Vec<(usize, F)>,
        small_sum: bool,
    },
    Shift {
        source: usize,
        offset: F,
    },
}
impl Column {
    fn delta_at(&self, row: usize) -> F {
        match self {
            Self::Dense { deltas, .. } => deltas[row],
            Self::Sparse { deltas, .. } => deltas
                .binary_search_by_key(&row, |(index, _)| *index)
                .map_or(F::ZERO, |index| deltas[index].1),
            Self::Constant(_) | Self::Shift { .. } => {
                unreachable!("only unique nonconstant columns are indexed")
            }
        }
    }
    fn offset(&self) -> F {
        match self {
            Self::Dense { offset, .. } | Self::Sparse { offset, .. } => *offset,
            Self::Constant(_) | Self::Shift { .. } => {
                unreachable!("only unique nonconstant columns are indexed")
            }
        }
    }
}

/// When the nonnegative public deltas sum to at most u64::MAX, multiplying
/// each by any canonical field word still leaves the entire dot product in u128.
fn base_dot(terms: impl Iterator<Item = (F, F)>, small_sum: bool) -> F {
    if small_sum {
        F::reduce(terms.map(|(a, b)| u128::from(a.0) * u128::from(b.0)).sum())
    } else {
        // Separate 64-bit limbs before summing. There are at most 2^32
        // terms (Goldilocks two-adicity), so each sum fits in 96 bits.
        let (mut low, mut high) = (0_u128, 0_u128);
        for (a, b) in terms {
            let product = u128::from(a.0) * u128::from(b.0);
            low += product & u128::from(u64::MAX);
            high += product >> 64;
        }
        // 2^64 = 2^32 - 1 in this field. Reduce high first so the final
        // addition fits even for the largest valid domain.
        F::reduce(low + u128::from(F::reduce(high).0) * u128::from(u32::MAX))
    }
}

/// Subtract a public constant before interpolating. The first entry alone
/// is a poor baseline for boundary selectors and round schedules: an initial
/// one followed by zeros would turn into a dense column of p-1 deltas.
/// Preserve an already sparse representation, otherwise choose the minimum
/// so small public words remain small without wrapping around the modulus.
fn column_offset(column: &[F]) -> F {
    let first = column[0];
    if first == F::ZERO
        || column.iter().filter(|&&v| v == first).count() >= column.len() - column.len() / 4
    {
        first
    } else {
        F(column
            .iter()
            .map(|value| value.0)
            .min()
            .expect("nonempty native domain"))
    }
}

struct Oracle {
    columns: Vec<Column>,
    roots: Vec<F>,
    inverse_size: F,
}
impl Oracle {
    fn new(columns: Vec<Vec<F>>, trace_log2: u8) -> Result<Self, ProofManagedNoteStarkErrorV1> {
        let size = checked_trace_size_v1(trace_log2)?;
        if columns.is_empty()
            || columns.iter().any(|column| {
                column.len() != size || column.iter().any(|value| F::canonical(value.0).is_none())
            })
        {
            return Err(ProofManagedNoteStarkErrorV1::InvalidProfile);
        }
        let root = goldilocks_primitive_root_v1(trace_log2).map_err(map_transparent_error_v1)?;
        let mut roots = Vec::new();
        roots
            .try_reserve_exact(size)
            .map_err(|_| ProofManagedNoteStarkErrorV1::Resource)?;
        let mut power = F::ONE;
        for _ in 0..size {
            roots.push(power);
            power = power.mul(root);
        }
        let mut packed = Vec::<Column>::new();
        packed
            .try_reserve_exact(columns.len())
            .map_err(|_| ProofManagedNoteStarkErrorV1::Resource)?;
        let mut fingerprints = BTreeMap::<u64, Vec<usize>>::new();
        for mut column in columns {
            let offset = column_offset(&column);
            let mut nonzero = 0;
            let mut delta_sum = 0_u128;
            let mut fingerprint = 0xcbf2_9ce4_8422_2325_u64;
            for value in &mut column {
                *value = value.sub(offset);
                nonzero += usize::from(*value != F::ZERO);
                delta_sum += u128::from(value.0);
                fingerprint = (fingerprint ^ value.0).wrapping_mul(0x0000_0100_0000_01b3);
            }
            if nonzero == 0 {
                packed.push(Column::Constant(offset));
                continue;
            }
            // Fingerprints only select candidates. Exact equality is mandatory,
            // so a collision cannot change a polynomial or its evaluation.
            let source = fingerprints.get(&fingerprint).and_then(|candidates| {
                candidates.iter().copied().find(|index| {
                    column
                        .iter()
                        .enumerate()
                        .all(|(row, value)| *value == packed[*index].delta_at(row))
                })
            });
            if let Some(source) = source {
                packed.push(Column::Shift {
                    source,
                    offset: offset.sub(packed[source].offset()),
                });
                continue;
            }
            fingerprints
                .entry(fingerprint)
                .or_default()
                .push(packed.len());
            let small_sum = delta_sum <= u128::from(u64::MAX);
            if nonzero <= size / 4 {
                let mut deltas = Vec::new();
                deltas
                    .try_reserve_exact(nonzero)
                    .map_err(|_| ProofManagedNoteStarkErrorV1::Resource)?;
                deltas.extend(
                    column
                        .into_iter()
                        .enumerate()
                        .filter(|(_, value)| *value != F::ZERO),
                );
                packed.push(Column::Sparse {
                    offset,
                    deltas,
                    small_sum,
                });
            } else {
                packed.push(Column::Dense {
                    offset,
                    deltas: column,
                    small_sum,
                });
            }
        }
        Ok(Self {
            columns: packed,
            roots,
            inverse_size: F(size as u64)
                .inv()
                .ok_or(ProofManagedNoteStarkErrorV1::InvalidProfile)?,
        })
    }

    fn base_weights(&self, x: F) -> Result<Vec<F>, ProofManagedNoteStarkErrorV1> {
        let size = self.roots.len();
        let factor = x.pow(size as u128).sub(F::ONE).mul(self.inverse_size);
        if factor == F::ZERO {
            return Err(ProofManagedNoteStarkErrorV1::InvalidProfile);
        }
        let mut weights = Vec::new();
        weights
            .try_reserve_exact(size)
            .map_err(|_| ProofManagedNoteStarkErrorV1::Resource)?;
        weights.extend(self.roots.iter().map(|root| x.sub(*root)));
        goldilocks_batch_invert_v1(&mut weights).map_err(map_transparent_error_v1)?;
        // L_j(x) = (x^N-1) * omega^j / (N * (x-omega^j)).
        for (weight, root) in weights.iter_mut().zip(&self.roots) {
            *weight = weight.mul(*root).mul(factor);
        }
        Ok(weights)
    }

    /// If x is advanced by k native roots, its Lagrange weights rotate by k.
    fn base_row(
        &self,
        weights: &[F],
        rotation: usize,
    ) -> Result<Vec<F>, ProofManagedNoteStarkErrorV1> {
        let n = weights.len();
        let (prefix, suffix) = weights.split_at((n - rotation) & (n - 1));
        let mut result = Vec::<F>::new();
        result
            .try_reserve_exact(self.columns.len())
            .map_err(|_| ProofManagedNoteStarkErrorV1::Resource)?;
        for column in &self.columns {
            result.push(match column {
                Column::Constant(value) => *value,
                Column::Shift { source, offset } => result[*source].add(*offset),
                Column::Dense {
                    offset,
                    deltas,
                    small_sum,
                } => {
                    // Two contiguous dot products avoid a wrap check at
                    // each word and expose both lengths to the compiler.
                    let (first, last) = deltas.split_at(suffix.len());
                    let dot = |a: &[F], b: &[F]| {
                        base_dot(a.iter().copied().zip(b.iter().copied()), *small_sum)
                    };
                    offset.add(dot(first, suffix)).add(dot(last, prefix))
                }
                Column::Sparse {
                    offset,
                    deltas,
                    small_sum,
                } => {
                    let terms = deltas.iter().map(|&(index, delta)| {
                        (delta, weights[index.wrapping_sub(rotation) & (n - 1)])
                    });
                    offset.add(base_dot(terms, *small_sum))
                }
            });
        }
        Ok(result)
    }

    /// Evaluate every fixed interpolant at one extension-field point.
    ///
    /// These are the barycentric weights of [`Self::base_weights`] lifted to Fp4. A
    /// point in the native subgroup has no finite weight and is rejected; the
    /// transcript never derives one as an out-of-domain point.
    fn evaluate_extension(&self, point: E) -> Result<Vec<E>, ProofManagedNoteStarkErrorV1> {
        let size = self.roots.len();
        if !point.is_canonical() {
            return Err(ProofManagedNoteStarkErrorV1::InvalidProfile);
        }
        let factor = point
            .pow(size as u128)
            .sub(E::ONE)
            .mul_base(self.inverse_size);
        if factor == E::ZERO {
            return Err(ProofManagedNoteStarkErrorV1::InvalidProfile);
        }
        let mut weights = Vec::<E>::new();
        weights
            .try_reserve_exact(size)
            .map_err(|_| ProofManagedNoteStarkErrorV1::Resource)?;
        weights.extend(self.roots.iter().map(|root| point.sub(E::from_base(*root))));
        batch_invert_fp4_nonzero_v1(&mut weights).map_err(map_aggregate_error_v1)?;
        // The common (z^N-1)/N factor scales each column sum once.
        for (weight, root) in weights.iter_mut().zip(&self.roots) {
            *weight = weight.mul_base(*root);
        }
        let mut result = Vec::<E>::new();
        result
            .try_reserve_exact(self.columns.len())
            .map_err(|_| ProofManagedNoteStarkErrorV1::Resource)?;
        for column in &self.columns {
            result.push(match column {
                Column::Constant(value) => E::from_base(*value),
                Column::Shift { source, offset } => result[*source].add(E::from_base(*offset)),
                Column::Dense { offset, deltas, .. } => {
                    let mut dot = GoldilocksFp4DotV1::default();
                    dot.add_products(&weights, deltas);
                    dot.finish().mul(factor).add(E::from_base(*offset))
                }
                Column::Sparse { offset, deltas, .. } => {
                    let mut dot = GoldilocksFp4DotV1::default();
                    for &(index, delta) in deltas {
                        dot.add_product(weights[index], delta);
                    }
                    dot.finish().mul(factor).add(E::from_base(*offset))
                }
            });
        }
        Ok(result)
    }

    /// Evaluate precisely the authenticated query indices on the shifted LDE coset.
    fn query_rows(
        &self,
        lde_log2: u8,
        query_indices: &[usize],
    ) -> Result<BTreeMap<usize, Vec<F>>, ProofManagedNoteStarkErrorV1> {
        let lde_root = goldilocks_primitive_root_v1(lde_log2).map_err(map_transparent_error_v1)?;
        let stride = checked_trace_size_v1(lde_log2)? / self.roots.len();
        // For i = r + k * stride, x_i = x_r * omega^k. In
        // L_j(x) = (x^N - 1) * omega^j / (N * (x - omega^j)) the factor
        // x^N is invariant on a native coset and L_j(x_i) = L_{j-k}(x_r).
        let mut cosets = BTreeMap::<usize, Vec<usize>>::new();
        for &index in query_indices {
            cosets.entry(index % stride).or_default().push(index);
        }
        let cosets = cosets.into_iter().collect::<Vec<_>>();
        let mut rows = BTreeMap::new();
        for batch in cosets.chunks(COSET_BATCH) {
            let results = map_verification_batch_v1(batch, |_, (residue, indices)| {
                let x = F(GOLDILOCKS_GENERATOR_V1).mul(lde_root.pow(*residue as u128));
                let weights = self.base_weights(x)?;
                map_verification_batch_v1(indices, |_, &index| {
                    Ok((index, self.base_row(&weights, index / stride)?))
                })
                .into_iter()
                .collect::<Result<Vec<_>, ProofManagedNoteStarkErrorV1>>()
            });
            for result in results {
                rows.extend(result?);
            }
        }
        Ok(rows)
    }
}

/// Reject a query set that is empty, oversized, out of range or repeated.
fn validate_query_geometry_v1(
    trace_log2: u8,
    lde_log2: u8,
    query_indices: &[usize],
) -> Result<(), ProofManagedNoteStarkErrorV1> {
    let lde_size = checked_trace_size_v1(lde_log2)?;
    if lde_log2 <= trace_log2
        || query_indices.is_empty()
        || query_indices.len() > 136
        || query_indices.iter().any(|index| *index >= lde_size)
    {
        return Err(ProofManagedNoteStarkErrorV1::InvalidProfile);
    }
    let mut sorted = query_indices.to_vec();
    sorted.sort_unstable();
    if sorted.windows(2).any(|pair| pair[0] == pair[1]) {
        return Err(ProofManagedNoteStarkErrorV1::InvalidProfile);
    }
    Ok(())
}

/// Evaluate precisely the authenticated query indices; no LDE-sized matrix is allocated.
#[cfg(test)]
pub(super) fn query_rows_v1(
    columns: Vec<Vec<F>>,
    trace_log2: u8,
    lde_log2: u8,
    query_indices: &[usize],
) -> Result<BTreeMap<usize, Vec<F>>, ProofManagedNoteStarkErrorV1> {
    validate_query_geometry_v1(trace_log2, lde_log2, query_indices)?;
    Oracle::new(columns, trace_log2)?.query_rows(lde_log2, query_indices)
}

/// Evaluate the authenticated query indices and the one transcript-derived
/// out-of-domain point from a single compiled oracle.
///
/// The second value holds every fixed column at `deep_point`, in column order.
pub(super) fn query_rows_and_deep_point_v1(
    columns: Vec<Vec<F>>,
    trace_log2: u8,
    lde_log2: u8,
    query_indices: &[usize],
    deep_point: E,
) -> Result<(BTreeMap<usize, Vec<F>>, Vec<E>), ProofManagedNoteStarkErrorV1> {
    validate_query_geometry_v1(trace_log2, lde_log2, query_indices)?;
    let oracle = Oracle::new(columns, trace_log2)?;
    let rows = oracle.query_rows(lde_log2, query_indices)?;
    let deep_row = oracle.evaluate_extension(deep_point)?;
    Ok((rows, deep_row))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_row_selectors_remain_sparse_and_shifted_copies_share_storage() {
        let mut first = vec![F::ZERO; 32];
        first[0] = F::ONE;
        let shifted = first.iter().map(|v| v.add(F(37))).collect::<Vec<_>>();
        let mut last = vec![F(11); 32];
        // One negative difference still fits in one word. Two canonical
        // representatives of -8 exceed the small-sum bound together.
        last[30..].fill(F(3));
        assert_eq!(column_offset(&first), F::ZERO);
        assert_eq!(column_offset(&shifted), F(37));
        assert_eq!(column_offset(&last), F(11));
        let oracle = Oracle::new(vec![first, shifted, last], 5).unwrap();
        assert!(
            matches!(&oracle.columns[0], Column::Sparse { deltas, small_sum: true, .. } if deltas.len() == 1)
        );
        assert!(matches!(
            oracle.columns[1],
            Column::Shift {
                source: 0,
                offset: F(37)
            }
        ));
        assert!(
            matches!(&oracle.columns[2], Column::Sparse { deltas, small_sum: false, .. } if deltas.len() == 2)
        );
    }

    #[test]
    fn deferred_dot_reduction_matches_field_arithmetic_for_wide_inputs() {
        use crate::privacy_engines::transparent_stark::GOLDILOCKS_MODULUS_V1 as P;
        for len in [0, 1, 2, 17, 136, 16384] {
            let terms = (0..len).map(|i| (F(P - 1 - i), F(P - 1 - i * 17)));
            let expected = terms.clone().fold(F::ZERO, |s, (a, b)| s.add(a.mul(b)));
            assert_eq!(base_dot(terms, false), expected);
            let small = (0..len).map(|i| (F(i), F(P - 1 - i)));
            assert_eq!(base_dot(small.clone(), true), base_dot(small, false));
        }
    }

    #[test]
    fn selected_queries_equal_full_native_ifft_lde_for_every_column_shape() {
        for trace_log2 in [3, 6, 9] {
            let size = 1_usize << trace_log2;
            let dense = (0..size)
                .map(|row| F((row * row * 17 + row * 29 + 3) as u64))
                .collect::<Vec<_>>();
            let columns = vec![
                vec![F::ZERO; size],
                vec![F(83); size],
                dense.clone(),
                dense.iter().map(|value| value.add(F(47))).collect(),
                (0..size)
                    .map(|row| if row % 17 == 0 { F(7) } else { F::ZERO })
                    .collect(),
                (0..size)
                    .map(|row| if row + 1 == size { F(11) } else { F(13) })
                    .collect(),
            ];
            let lde_log2 = trace_log2 + 3;
            let reference = super::super::fixed_lde_columns_v1(&columns, trace_log2, lde_log2)
                .expect("native full LDE");
            let indices = [0, 1, 7, 19, (1_usize << lde_log2) - 1];
            let actual =
                query_rows_v1(columns, trace_log2, lde_log2, &indices).expect("selected rows");
            for index in indices {
                assert_eq!(
                    actual[&index],
                    reference
                        .iter()
                        .map(|column| column[index])
                        .collect::<Vec<_>>()
                );
            }
        }
    }

    /// One column of every packed shape: constant, dense, shifted, sparse and near-constant.
    fn every_column_shape(size: usize) -> Vec<Vec<F>> {
        let dense = (0..size)
            .map(|row| F((row * row * 17 + row * 29 + 3) as u64))
            .collect::<Vec<_>>();
        vec![
            vec![F::ZERO; size],
            vec![F(83); size],
            dense.clone(),
            dense.iter().map(|value| value.add(F(47))).collect(),
            (0..size)
                .map(|row| if row % 17 == 0 { F(7) } else { F::ZERO })
                .collect(),
            (0..size)
                .map(|row| if row + 1 == size { F(11) } else { F(13) })
                .collect(),
        ]
    }

    #[test]
    fn deep_point_row_equals_coefficient_horner_for_every_column_shape() {
        let point = E::canonical([5, 11, 17, 23]).expect("canonical extension point");
        for trace_log2 in [3, 6, 9] {
            let columns = every_column_shape(1_usize << trace_log2);
            let root = goldilocks_primitive_root_v1(trace_log2).expect("native root");
            let reference = columns
                .iter()
                .map(|column| {
                    let mut coefficients = column.clone();
                    crate::privacy_engines::transparent_stark::goldilocks_ifft_v1(
                        &mut coefficients,
                        root,
                    )
                    .expect("native interpolant");
                    coefficients
                        .iter()
                        .rev()
                        .fold(E::ZERO, |value, coefficient| {
                            value.mul(point).add(E::from_base(*coefficient))
                        })
                })
                .collect::<Vec<_>>();
            let (_, actual) =
                query_rows_and_deep_point_v1(columns, trace_log2, trace_log2 + 3, &[0], point)
                    .expect("selected rows and deep point");
            assert_eq!(actual, reference);
        }
    }

    #[test]
    fn deep_point_row_at_an_embedded_base_point_equals_the_base_query_row() {
        let (trace_log2, lde_log2) = (6, 9);
        let lde_root = goldilocks_primitive_root_v1(lde_log2).expect("LDE root");
        for index in [0, 5, (1_usize << lde_log2) - 1] {
            let x = F(GOLDILOCKS_GENERATOR_V1).mul(lde_root.pow(index as u128));
            let (rows, deep_row) = query_rows_and_deep_point_v1(
                every_column_shape(1_usize << trace_log2),
                trace_log2,
                lde_log2,
                &[index],
                E::from_base(x),
            )
            .expect("selected rows and deep point");
            assert_eq!(
                deep_row,
                rows[&index]
                    .iter()
                    .map(|value| E::from_base(*value))
                    .collect::<Vec<_>>()
            );
        }
    }

    #[test]
    fn deep_point_in_the_native_subgroup_or_noncanonical_is_rejected() {
        let oracle = Oracle::new(every_column_shape(8), 3).expect("small native oracle");
        for root in &oracle.roots {
            assert_eq!(
                oracle.evaluate_extension(E::from_base(*root)),
                Err(ProofManagedNoteStarkErrorV1::InvalidProfile),
                "a zero denominator must never produce an interpolated value"
            );
        }
        assert_eq!(
            oracle.evaluate_extension(E::noncanonical_fixture_v1()),
            Err(ProofManagedNoteStarkErrorV1::InvalidProfile)
        );
    }

    #[test]
    fn rejects_noncanonical_columns_and_inexact_query_geometry() {
        let columns = vec![vec![F::ONE; 8]];
        for indices in [vec![], vec![0, 0], vec![64], vec![0; 137]] {
            assert!(query_rows_v1(columns.clone(), 3, 6, &indices).is_err());
        }
        assert!(query_rows_v1(columns.clone(), 3, 3, &[0]).is_err());
        let mut noncanonical = columns;
        noncanonical[0][1] = F(u64::MAX);
        assert!(query_rows_v1(noncanonical, 3, 6, &[0]).is_err());
        assert!(query_rows_v1(vec![vec![F::ONE; 7]], 3, 6, &[0]).is_err());
    }

    #[test]
    fn orbit_rotations_and_wide_column_sums_match_the_full_coset() {
        use crate::privacy_engines::transparent_stark::GOLDILOCKS_MODULUS_V1 as P;
        let n = 32;
        let columns = vec![
            (0..n).map(|j| F((j * 7) as u64)).collect(),
            (0..n)
                .map(|j| {
                    if j % 3 == 0 {
                        F(j as u64)
                    } else {
                        F(P - 1 - j as u64)
                    }
                })
                .collect(),
            (0..n)
                .map(|j| if j % 7 == 1 { F(P - 1) } else { F::ZERO })
                .collect(),
        ];
        let reference = super::super::fixed_lde_columns_v1(&columns, 5, 7).unwrap();
        let indices = (0..128).rev().collect::<Vec<_>>();
        let actual = query_rows_v1(columns, 5, 7, &indices).unwrap();
        for index in indices {
            assert_eq!(
                actual[&index],
                reference.iter().map(|col| col[index]).collect::<Vec<_>>()
            );
        }
    }

    #[test]
    fn native_subgroup_is_rejected_and_privacy_coset_is_disjoint() {
        let oracle = Oracle::new(vec![vec![F::ONE; 8]], 3).expect("small native oracle");
        for root in &oracle.roots {
            assert_eq!(
                oracle.base_weights(*root),
                Err(ProofManagedNoteStarkErrorV1::InvalidProfile),
                "a zero denominator must never produce an interpolated row"
            );
        }
        let native_log2 = super::super::PROOF_MANAGED_NOTE_MAX_NATIVE_TRACE_LOG2_V1;
        let lde_log2 = native_log2 + super::super::PROOF_MANAGED_NOTE_BLOWUP_LOG2_V1;
        let native_size = checked_trace_size_v1(native_log2).expect("native size");
        let lde_size = checked_trace_size_v1(lde_log2).expect("LDE size");
        let shift = F(GOLDILOCKS_GENERATOR_V1);
        // If any shifted LDE point belonged to the native subgroup, its LDE-size
        // power would be one too. This proves disjointness for the entire coset.
        assert_ne!(shift.pow(lde_size as u128), F::ONE);
        let root = goldilocks_primitive_root_v1(lde_log2).expect("LDE root");
        for index in [0, 1, lde_size - 1] {
            let x = shift.mul(root.pow(index as u128));
            assert_ne!(x.pow(native_size as u128), F::ONE);
        }
    }

    #[test]
    fn selected_evaluations_are_identical_across_rayon_widths() {
        let columns = vec![
            (0..512)
                .map(|row| F(u64::try_from(row * row + 7).expect("fixture field element")))
                .collect::<Vec<_>>(),
            (0..512).map(|row| F(u64::from(row % 7 == 0))).collect(),
        ];
        let indices = (0..136).map(|index| index * 29).collect::<Vec<_>>();
        let run = |threads| {
            rayon::ThreadPoolBuilder::new()
                .num_threads(threads)
                .build()
                .expect("private deterministic query pool")
                .install(|| query_rows_v1(columns.clone(), 9, 12, &indices).expect("queries"))
        };
        let serial = run(1);
        assert_eq!(serial, run(4));
        assert_eq!(serial, run(8));
    }
}
