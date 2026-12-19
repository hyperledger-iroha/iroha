//! Bounded residual decoding for two-dimensional systematic RS16 product codes.
//!
//! Horizontal and vertical encoding commute. The coefficient of source shard `(i,j)`
//! in observed shard `(r,c)` is `G_vertical[r,i] * G_horizontal[c,j]`. After ordinary
//! row/column repair stalls, a small full-rank subsystem can still determine the data.

use std::ops::Range;

use super::{Generator, choose_backend, gf_inv, gf_mul, invert, kernel, parity_coefficients};

const MAX_AXIS: usize = 64;
const MAX_SOURCES: usize = 1024;
const MAX_ROW_BYTES: usize = 2 << 20;
const MAX_UNKNOWN: usize = 32;
const MAX_BUFFER_BYTES: u64 = 32 << 20;
const MAX_FIELD_WORK: u64 = 4 << 20;
const MAX_ROW_WORK_BYTES: u64 = 256 << 20;
const MAX_ROW_TERMS: u64 = 64 << 10;

/// Shape of one product of systematic row and column codes.
#[derive(Clone, Copy, Debug)]
pub struct ProductShape {
    /// Number of source stripes, including a possibly padded terminal stripe.
    pub data_rows: usize,
    /// Number of systematic data shards in each source stripe.
    pub data_columns: usize,
    /// Number of cross-stripe parity rows.
    pub parity_rows: usize,
    /// Number of parity columns in each horizontal stripe.
    pub parity_columns: usize,
    /// Padded width of every shard in bytes.
    pub shard_bytes: usize,
}

/// Reason a bounded product decode could not return verified data.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProductError {
    /// Invalid geometry or input shard width.
    Shape,
    /// The received equations do not uniquely determine the missing data.
    Insufficient,
    /// The shape exceeds the residual decoder's storage or work budget.
    Limit,
    /// A bounded memory reservation failed.
    Allocation,
    /// Supplied bytes or a committed shard disagree with the recovered codeword.
    Inconsistent,
}

struct Axis {
    data: usize,
    parity: Generator,
}

impl Axis {
    fn sources(&self, output: usize) -> Range<usize> {
        if output < self.data {
            output..output + 1
        } else {
            0..self.data
        }
    }

    fn coefficient(&self, output: usize, source: usize) -> u16 {
        if output < self.data {
            u16::from(output == source)
        } else {
            self.parity[(output - self.data) * self.data + source]
        }
    }
}

struct Product {
    rows: Axis,
    columns: Axis,
    width: usize,
}

impl Product {
    fn coefficient(&self, position: usize, source: usize) -> u16 {
        gf_mul(
            self.rows
                .coefficient(position / self.width, source / self.width),
            self.columns
                .coefficient(position % self.width, source % self.width),
        )
    }

    fn terms(&self, position: usize) -> impl Iterator<Item = (usize, u16)> + '_ {
        let r = position / self.width;
        let c = position % self.width;
        self.rows.sources(r).flat_map(move |i| {
            let vertical = self.rows.coefficient(r, i);
            self.columns.sources(c).map(move |j| {
                (
                    i * self.width + j,
                    gf_mul(vertical, self.columns.coefficient(c, j)),
                )
            })
        })
    }

    /// Keep original observations whose restriction to the unknown sources raises the rank.
    fn independent_rows(
        &self,
        received: &[Option<&[u8]>],
        missing: &[usize],
        selected: &mut [usize],
        basis: &mut [u16],
    ) -> Result<(), ProductError> {
        let n = missing.len();
        let mut count = 0;
        let mut candidate = [0; MAX_UNKNOWN];
        for (position, bytes) in received.iter().enumerate() {
            if bytes.is_none()
                || (position / self.width < self.rows.data
                    && position % self.width < self.columns.data)
            {
                continue;
            }
            for (value, &source) in candidate.iter_mut().zip(missing) {
                *value = self.coefficient(position, source);
            }
            for pivot in 0..n {
                let factor = candidate[pivot];
                if factor == 0 {
                    continue;
                }
                let row = &mut basis[pivot * n..(pivot + 1) * n];
                if row[pivot] == 0 {
                    let scale = gf_inv(factor).ok_or(ProductError::Insufficient)?;
                    for column in pivot..n {
                        row[column] = gf_mul(candidate[column], scale);
                    }
                    selected[count] = position;
                    count += 1;
                    if count == n {
                        return Ok(());
                    }
                    break;
                }
                for column in pivot..n {
                    candidate[column] ^= gf_mul(factor, row[column]);
                }
            }
        }
        Err(ProductError::Insufficient)
    }
}

fn zeroes(size: usize) -> Result<Vec<u8>, ProductError> {
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(size)
        .map_err(|_| ProductError::Allocation)?;
    bytes.resize(size, 0);
    Ok(bytes)
}

impl ProductShape {
    fn dimensions(self) -> Result<(usize, usize), ProductError> {
        let axes = [
            self.data_rows,
            self.data_columns,
            self.parity_rows,
            self.parity_columns,
        ];
        if axes.contains(&0) || self.shard_bytes < 2 || !self.shard_bytes.is_multiple_of(2) {
            return Err(ProductError::Shape);
        }
        // A systematic generator must fit the multiplicative group of GF(2^16).
        let field_axis = |data: usize, parity: usize| {
            data.checked_add(parity)
                .filter(|&total| total <= super::ORDER_MINUS_ONE)
                .ok_or(ProductError::Shape)
        };
        let width = field_axis(self.data_columns, self.parity_columns)?;
        let height = field_axis(self.data_rows, self.parity_rows)?;
        // These caps are local to the residual work. A partial terminal stripe may push the
        // padded source inventory past MAX_SOURCES while the manifest has <= 1024 real shards.
        if axes.iter().any(|&v| v > MAX_AXIS)
            || self.shard_bytes > MAX_ROW_BYTES
            || self.data_rows * self.data_columns > MAX_SOURCES
        {
            return Err(ProductError::Limit);
        }
        Ok((width, height))
    }

    /// Check residual admission without reserving an inventory, generator, or shard buffer.
    /// `observations` counts present non-systematic coordinates, including earlier repairs.
    ///
    /// # Errors
    /// Returns a shape error for impossible counts and an insufficient-rank or budget
    /// disposition when the observed system cannot enter the solver.
    pub fn check_recovery_budget(
        self,
        missing: usize,
        observations: usize,
    ) -> Result<(), ProductError> {
        let (width, height) = self.dimensions()?;
        let sources = self.data_rows * self.data_columns;
        if missing > sources || observations > width * height - sources {
            return Err(ProductError::Shape);
        }
        if missing > MAX_UNKNOWN {
            return Err(ProductError::Limit);
        }
        if observations < missing {
            return Err(ProductError::Insufficient);
        }
        let missing = missing as u64;
        let sources = sources as u64;
        let parity_rows = self.parity_rows as u64;
        let parity_columns = self.parity_columns as u64;
        let bytes = self.shard_bytes as u64;
        let cells = (width * height) as u64;
        let column_generator_work = (self.data_columns as u64).pow(2) * width as u64;
        let row_generator_work = (self.data_rows as u64).pow(2) * height as u64;
        let generator_work = 4 * (row_generator_work + column_generator_work);
        let matrix_work =
            generator_work + observations as u64 * missing * (missing + 2) + 6 * missing.pow(3);
        // Each non-systematic coordinate is recomputed from the corresponding product terms.
        let verify_terms = sources * (parity_columns + parity_rows + parity_columns * parity_rows);
        let row_terms = verify_terms + missing * (sources + 1) + missing.pow(2);
        // One source read, one destination read and one write per term conservatively
        // cover the grouped kernels. Include a zero-result write for every kernel call,
        // zero-initializing RHS/output/scratch, two reads for each received-row comparison,
        // and one verifier pass across every padded shard (BLAKE3 over the committed prefix
        // plus the padding check). This counts logical row-buffer traffic, not CPU cache
        // effects or work an arbitrary caller adds inside its verifier.
        let passes = 3 * row_terms + (cells + 2 * missing) + (2 * missing + 1) + 3 * cells;
        if (2 * missing + 1) * bytes > MAX_BUFFER_BYTES
            || matrix_work > MAX_FIELD_WORK
            || row_terms > MAX_ROW_TERMS
            || passes * bytes > MAX_ROW_WORK_BYTES
        {
            return Err(ProductError::Limit);
        }
        Ok(())
    }

    /// Recover the missing systematic coordinates and verify the entire product codeword.
    ///
    /// Supply one padded shard per present coordinate in row-major order. Implicit zeros must
    /// be supplied explicitly. Only `(row_major_position, padded_bytes)` for missing data is
    /// returned. Every computed coordinate is passed to the verifier, including unreceived
    /// parity; all supplied parity is also compared byte-for-byte with its re-encoding.
    ///
    /// # Errors
    /// Fails on malformed input, rank deficiency, a resource bound, allocation refusal, or any
    /// disagreement with supplied data or the verifier. No partial recovery is returned.
    pub fn recover(
        self,
        received: &[Option<&[u8]>],
        mut verify: impl FnMut(usize, &[u8]) -> bool,
    ) -> Result<Vec<(usize, Vec<u8>)>, ProductError> {
        let (width, height) = self.dimensions()?;
        if received.len() != width * height
            || received
                .iter()
                .flatten()
                .any(|row| row.len() != self.shard_bytes)
        {
            return Err(ProductError::Shape);
        }
        let mut missing_positions = [0; MAX_UNKNOWN];
        let mut n = 0;
        for r in 0..self.data_rows {
            for c in 0..self.data_columns {
                let position = r * width + c;
                if received[position].is_none() {
                    *missing_positions.get_mut(n).ok_or(ProductError::Limit)? = position;
                    n += 1;
                }
            }
        }
        let missing = &missing_positions[..n];
        let observations =
            received.iter().flatten().count() - (self.data_rows * self.data_columns - n);
        self.check_recovery_budget(n, observations)?;
        let generator = |data, parity| -> Result<Axis, ProductError> {
            Ok(Axis {
                data,
                // The field geometry above is valid; the shared generator is invertible.
                parity: parity_coefficients(data, parity).map_err(|_| ProductError::Allocation)?,
            })
        };
        let product = Product {
            rows: generator(self.data_rows, self.parity_rows)?,
            columns: generator(self.data_columns, self.parity_columns)?,
            width,
        };
        let backend = choose_backend();
        let mut decoded = Vec::new();
        decoded
            .try_reserve_exact(n)
            .map_err(|_| ProductError::Allocation)?;

        if n != 0 {
            let mut pivots = [0; MAX_UNKNOWN];
            let mut matrix = [0; MAX_UNKNOWN * MAX_UNKNOWN];
            let mut inverse = [0; MAX_UNKNOWN * MAX_UNKNOWN];
            let selected = &mut pivots[..n];
            let matrix = &mut matrix[..n * n];
            let inverse = &mut inverse[..n * n];
            product.independent_rows(received, missing, selected, matrix)?;
            // Reselect the original equations; the echelon basis above was for rank alone.
            for (&position, coefficients) in selected.iter().zip(matrix.chunks_exact_mut(n)) {
                for (value, &source) in coefficients.iter_mut().zip(missing) {
                    *value = product.coefficient(position, source);
                }
            }
            invert(n, matrix, inverse).map_err(|_| ProductError::Insufficient)?;
            let mut rhs = zeroes(n * self.shard_bytes)?;
            for (&position, output) in selected.iter().zip(rhs.chunks_exact_mut(self.shard_bytes)) {
                let observed = received[position].ok_or(ProductError::Insufficient)?;
                // Subtraction is XOR. Remove known source contributions before applying the inverse.
                kernel::combine(
                    std::iter::once((1, observed)).chain(
                        product
                            .terms(position)
                            .filter_map(|(source, coef)| received[source].map(|row| (coef, row))),
                    ),
                    output,
                    backend,
                );
            }
            for (&position, coefficients) in missing.iter().zip(inverse.chunks_exact(n)) {
                let mut bytes = zeroes(self.shard_bytes)?;
                kernel::combine(
                    coefficients
                        .iter()
                        .copied()
                        .zip(rhs.chunks_exact(self.shard_bytes)),
                    &mut bytes,
                    backend,
                );
                decoded.push((position, bytes));
            }
        }

        // Assemble validated source references in systematic order. Never use a sentinel
        // to index decoded rows. No publicly controlled coordinate indexes a variable-sized
        // output until its row-major position and width have been verified.
        let mut source_rows = [&[][..]; MAX_SOURCES];
        let mut replacements = decoded.iter();
        for r in 0..self.data_rows {
            for c in 0..self.data_columns {
                let position = r * width + c;
                source_rows[r * self.data_columns + c] = match received[position] {
                    Some(bytes) => bytes,
                    None => {
                        let (stored, bytes) =
                            replacements.next().ok_or(ProductError::Insufficient)?;
                        if *stored != position {
                            return Err(ProductError::Inconsistent);
                        }
                        bytes
                    }
                };
            }
        }
        let source_row = |position: usize| {
            source_rows[(position / width) * self.data_columns + position % width]
        };
        let mut scratch = zeroes(self.shard_bytes)?;
        for (position, received_row) in received.iter().enumerate() {
            let actual =
                if position / width < self.data_rows && position % width < self.data_columns {
                    source_row(position)
                } else {
                    kernel::combine(
                        product
                            .terms(position)
                            .map(|(source, coef)| (coef, source_row(source))),
                        &mut scratch,
                        backend,
                    );
                    &scratch
                };
            if received_row.is_some_and(|row| row != actual) || !verify(position, actual) {
                return Err(ProductError::Inconsistent);
            }
        }
        Ok(decoded)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shape() -> ProductShape {
        ProductShape {
            data_rows: 2,
            data_columns: 2,
            parity_rows: 2,
            parity_columns: 2,
            shard_bytes: 2,
        }
    }

    fn codeword() -> Vec<[u8; 2]> {
        use crate::erasure::rs16::reference::encode_parity;
        let mut rows = vec![vec![1_u16, 2], vec![3, 4]];
        for row in &mut rows {
            let sources: Vec<_> = row.iter().map(|&word| vec![word]).collect();
            row.extend(encode_parity(&sources, 2).iter().map(|parity| parity[0]));
        }
        rows.extend(encode_parity(&rows, 2));
        rows.into_iter().flatten().map(u16::to_le_bytes).collect()
    }

    #[test]
    fn independent_equations_recover_and_authenticate_all_coordinates() {
        let shape = shape();
        let codeword = codeword();
        let mut received = [None; 16];
        // Physical row-major coordinates. The manifest stores bottom stripes column-major.
        for i in [0, 5, 11, 14] {
            received[i] = Some(codeword[i].as_slice());
        }
        let mut verified = Vec::new();
        let restored = shape
            .recover(&received, |i, bytes| {
                verified.push(i);
                bytes == codeword[i]
            })
            .unwrap();
        assert_eq!(verified, (0..16).collect::<Vec<_>>());
        assert_eq!(
            restored,
            vec![(1, codeword[1].to_vec()), (4, codeword[4].to_vec())]
        );
        assert_eq!(
            shape.recover(&received, |i, _| i != 15),
            Err(ProductError::Inconsistent)
        );
        received[10] = Some(&[0xff, 0xff]); // Additional equation conflicts with the originals.
        assert_eq!(
            shape.recover(&received, |_, _| true),
            Err(ProductError::Inconsistent)
        );
    }

    #[test]
    fn every_single_observation_per_axis_matches_independent_vandermonde_rank() {
        use crate::erasure::rs16::reference::mul;
        let codeword = codeword();
        let mut counts = [0_usize; 2];
        // A row permutation selects one received coordinate from each row and column.
        for first in 0..4 {
            for second in 0..4 {
                for third in 0..4 {
                    if first == second || first == third || second == third {
                        continue;
                    }
                    let fourth = 6 - first - second - third;
                    let cols = [first, second, third, fourth];
                    // Four distinct evaluation points span [1,x,y,xy] precisely when
                    // the cross ratios of their x and y coordinates are different.
                    let [w, x, y, z] = cols.map(|col| 1u16 << col);
                    let same_cross_ratio = mul(mul(1 ^ 4, 2 ^ 8), mul(w ^ z, x ^ y))
                        == mul(mul(1 ^ 8, 2 ^ 4), mul(w ^ y, x ^ z));
                    let mut received = [None; 16];
                    for (row, col) in cols.into_iter().enumerate() {
                        let position = row * 4 + col;
                        received[position] = Some(codeword[position].as_slice());
                    }
                    let result =
                        shape().recover(&received, |position, row| row == codeword[position]);
                    if same_cross_ratio {
                        assert_eq!(result, Err(ProductError::Insufficient));
                    } else {
                        let restored = result.unwrap();
                        let expected: Vec<_> = [0, 1, 4, 5]
                            .into_iter()
                            .filter(|&position| received[position].is_none())
                            .map(|position| (position, codeword[position].to_vec()))
                            .collect();
                        assert_eq!(restored, expected);
                    }
                    counts[usize::from(same_cross_ratio)] += 1;
                }
            }
        }
        assert_eq!(counts, [20, 4]);
    }

    #[test]
    fn dependent_equal_cardinality_and_insufficient_masks_never_publish() {
        let codeword = codeword();
        let mut received = [None; 16];
        for i in [0, 5, 10, 15] {
            received[i] = Some(codeword[i].as_slice());
        }
        assert_eq!(
            shape().recover(&received, |_, _| panic!("rank deficient")),
            Err(ProductError::Insufficient)
        );
        received[5] = None;
        assert_eq!(
            shape().recover(&received, |_, _| panic!("too few equations")),
            Err(ProductError::Insufficient)
        );
    }

    #[test]
    fn exact_geometry_and_budgets_precede_residual_work() {
        assert_eq!(
            ProductShape {
                data_rows: usize::MAX,
                ..shape()
            }
            .recover(&[], |_, _| true),
            Err(ProductError::Shape)
        );
        assert_eq!(
            shape().recover(&[None; 15], |_, _| true),
            Err(ProductError::Shape)
        );
        assert_eq!(
            shape().recover(&[Some(&[0][..]); 16], |_, _| true),
            Err(ProductError::Shape)
        );
        for oversized in [
            ProductShape {
                data_rows: 65,
                ..shape()
            },
            ProductShape {
                data_rows: 17,
                data_columns: 63,
                ..shape()
            },
            ProductShape {
                shard_bytes: MAX_ROW_BYTES + 2,
                ..shape()
            },
        ] {
            assert_eq!(
                oversized.check_recovery_budget(1, 1),
                Err(ProductError::Limit)
            );
        }
        assert_eq!(
            shape().check_recovery_budget(5, 1),
            Err(ProductError::Shape)
        );
        assert_eq!(
            shape().check_recovery_budget(1, 13),
            Err(ProductError::Shape)
        );
        assert_eq!(
            shape().check_recovery_budget(1, 0),
            Err(ProductError::Insufficient)
        );
        let too_many = ProductShape {
            data_rows: 6,
            data_columns: 6,
            ..shape()
        };
        assert_eq!(
            too_many.recover(&[None; 64], |_, _| panic!("too many unknowns")),
            Err(ProductError::Limit)
        );
        let large = ProductShape {
            data_rows: 32,
            data_columns: 32,
            parity_rows: 32,
            parity_columns: 32,
            ..shape()
        };
        assert_eq!(large.check_recovery_budget(2, 8), Err(ProductError::Limit)); // Too many short kernel terms.
        // Identical rank and inventory. Counting only operand reads would incorrectly
        // admit the 2 MiB case; verification and destination/init passes exceed 256 MiB.
        assert!(
            ProductShape {
                shard_bytes: 1 << 20,
                ..shape()
            }
            .check_recovery_budget(2, 2)
            .is_ok()
        );
        assert_eq!(
            ProductShape {
                shard_bytes: 2 << 20,
                ..shape()
            }
            .check_recovery_budget(2, 2),
            Err(ProductError::Limit)
        );
        let many_equations = ProductShape {
            data_rows: 1,
            data_columns: 64,
            parity_rows: 64,
            parity_columns: 8,
            ..shape()
        };
        assert_eq!(
            many_equations.check_recovery_budget(32, 4616),
            Err(ProductError::Limit)
        ); // Coefficient work.
        let wide = ProductShape {
            data_rows: 4,
            shard_bytes: MAX_ROW_BYTES,
            ..shape()
        };
        assert_eq!(wide.check_recovery_budget(8, 8), Err(ProductError::Limit)); // Buffered RHS and outputs.
        assert_eq!(
            ProductShape {
                data_rows: 4,
                data_columns: 4,
                ..wide
            }
            .check_recovery_budget(2, 5),
            Err(ProductError::Limit)
        ); // Row work bytes.
    }
}
