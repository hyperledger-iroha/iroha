//! Checked physical-row projection into the clearing matrix used for in-place interpolation.

use rand::TryCryptoRng;
use zeroize::Zeroize;

use super::{
    compact_public_columns::{COMMITTED_COLUMN_COUNT, project_base_row},
    deep_masked_replay::{MaskedReplayPlan, MaskedTraceReplay, ReplayLimits},
};
use crate::{
    Error, Result,
    gadgets::{
        compact_smt_air::{PHYSICAL_ROW_COUNT, PhysicalRowIndex, SmtRow},
        compact_trace_columns::smt_row_cells,
    },
};

/// The sole projected matrix, populated only after validating each complete physical row.
pub(super) struct OwnedTraceSource(TraceMatrix);

/// Fixed, clearing column-major allocation for projected cells and their coefficients.
pub(super) struct TraceMatrix {
    values: Box<[u64]>,
}

impl core::ops::Deref for TraceMatrix {
    type Target = [u64];

    fn deref(&self) -> &[u64] {
        &self.values
    }
}

impl core::ops::DerefMut for TraceMatrix {
    fn deref_mut(&mut self) -> &mut [u64] {
        &mut self.values
    }
}

impl TraceMatrix {
    fn zeroed(cells: usize) -> Result<Self> {
        cells
            .checked_mul(size_of::<u64>())
            .filter(|bytes| isize::try_from(*bytes).is_ok())
            .ok_or_else(|| invalid("physical source allocation overflows"))?;
        let mut values = Vec::new();
        values
            .try_reserve_exact(cells)
            .map_err(|_| invalid("physical source allocation failed"))?;
        values.resize(cells, 0);
        // Any conversion reallocates only public zeroes; install this Drop owner
        // before transposing even the first private row into the allocation.
        Ok(Self {
            values: values.into_boxed_slice(),
        })
    }

    #[cfg(test)]
    pub(super) fn copy_columns<'a>(
        width: usize,
        rows: usize,
        column: impl Fn(usize) -> &'a [u64],
    ) -> Result<Self> {
        let mut matrix = Self::zeroed(width * rows)?;
        for (index, output) in matrix.chunks_exact_mut(rows).enumerate() {
            output.copy_from_slice(column(index));
        }
        Ok(matrix)
    }
}

impl OwnedTraceSource {
    pub(super) fn from_rows(rows: &[SmtRow]) -> Result<Self> {
        if rows.len() != PHYSICAL_ROW_COUNT {
            return Err(invalid(
                "physical source requires the fixed complete row count",
            ));
        }
        let mut source = TraceMatrix::zeroed(COMMITTED_COLUMN_COUNT * PHYSICAL_ROW_COUNT)?;
        for (row, value) in rows.iter().enumerate() {
            let index = PhysicalRowIndex::new(row).expect("bounded physical row");
            let projected = project_base_row(index, &smt_row_cells(value))?;
            for (column, value) in projected.into_iter().enumerate() {
                source[column * PHYSICAL_ROW_COUNT + row] = value;
            }
        }
        Ok(Self(source))
    }

    /// Transfer the validated allocation to replay and interpolate it in place.
    pub(super) fn into_replay(
        self,
        limits: ReplayLimits,
        rng: &mut impl TryCryptoRng,
    ) -> Result<MaskedTraceReplay> {
        MaskedTraceReplay::from_validated_matrix(MaskedReplayPlan::new(limits)?, self.0, rng)
    }
}

impl Drop for TraceMatrix {
    fn drop(&mut self) {
        #[cfg(test)]
        let before = ERASURES.with(|observed| {
            observed
                .borrow()
                .as_ref()
                .map(|_| self.values.iter().filter(|value| **value != 0).count())
        });
        self.values.zeroize();
        #[cfg(test)]
        if let Some(before) = before {
            ERASURES.with(|observed| {
                if let Some(records) = observed.borrow_mut().as_mut() {
                    records.push(ErasureRecord {
                        cells: self.values.len(),
                        nonzero_before: before,
                        nonzero_after: self.values.iter().filter(|value| **value != 0).count(),
                        address: self.values.as_ptr(),
                    });
                }
            });
        }
    }
}

fn invalid(details: &'static str) -> Error {
    Error::InvalidTraceShape {
        details: details.to_owned(),
    }
}

#[cfg(test)]
struct ErasureRecord {
    cells: usize,
    nonzero_before: usize,
    nonzero_after: usize,
    address: *const u64,
}

#[cfg(test)]
thread_local! {
    static ERASURES: std::cell::RefCell<Option<Vec<ErasureRecord>>> = const {
        std::cell::RefCell::new(None)
    };
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        backend::compact_public_columns::{COMMITTED_COLUMNS, PUBLIC_COLUMNS, base_values},
        gadgets::{
            compact_smt_air::{COLUMN_COUNT, PHYSICAL_HASH_ROWS},
            compact_trace_columns::smt_row_from_cells,
        },
    };
    use rand::{SeedableRng, TryRng, rngs::StdRng};

    fn limits() -> ReplayLimits {
        ReplayLimits {
            max_payload_bytes: 2 * 1024 * 1024 * 1024,
            max_work_units: 1_usize << 42,
            max_full_passes: 3,
        }
    }

    struct CountedRng {
        rng: StdRng,
        words: usize,
        fail_after: Option<usize>,
    }
    impl CountedRng {
        fn new() -> Self {
            Self {
                rng: StdRng::from_seed([83; 32]),
                words: 0,
                fail_after: None,
            }
        }
    }
    #[derive(Debug, PartialEq, Eq)]
    struct CountedRngError;
    impl core::fmt::Display for CountedRngError {
        fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
            f.write_str("synthetic entropy failure")
        }
    }
    impl std::error::Error for CountedRngError {}
    impl TryRng for CountedRng {
        type Error = CountedRngError;
        fn try_next_u32(&mut self) -> std::result::Result<u32, Self::Error> {
            panic!("the existing replay samples only u64 coordinates")
        }
        fn try_next_u64(&mut self) -> std::result::Result<u64, Self::Error> {
            if self.fail_after == Some(self.words) {
                return Err(CountedRngError);
            }
            self.words += 1;
            Ok(self.rng.try_next_u64().unwrap())
        }
        fn try_fill_bytes(&mut self, _: &mut [u8]) -> std::result::Result<(), Self::Error> {
            panic!("the existing replay samples only u64 coordinates")
        }
    }
    impl TryCryptoRng for CountedRng {}

    fn fixture_cells(row: usize) -> [u64; COLUMN_COUNT] {
        let mut cells = core::array::from_fn(|column| (row * (column + 1) + column + 91) as u64);
        for (&column, value) in PUBLIC_COLUMNS
            .iter()
            .zip(base_values(PhysicalRowIndex::new(row).unwrap()))
        {
            cells[column] = value;
        }
        cells
    }

    #[test]
    fn physical_projection_rejects_bad_public_and_noncanonical_private_cells() {
        let mut rows = zeroize::Zeroizing::new(vec![SmtRow::zero(); PHYSICAL_ROW_COUNT]);
        // Exercise failure after an entire public period has already been retained.
        for (row, output) in rows.iter_mut().take(PHYSICAL_HASH_ROWS + 1).enumerate() {
            *output = smt_row_from_cells(&fixture_cells(row));
        }
        let row = PHYSICAL_HASH_ROWS;
        for (column, invalid_value) in [(PUBLIC_COLUMNS[0], 0), (COMMITTED_COLUMNS[0], u64::MAX)] {
            let mut cells = fixture_cells(row);
            cells[column] = invalid_value;
            rows[row] = smt_row_from_cells(&cells);
            ERASURES.with(|records| *records.borrow_mut() = Some(Vec::new()));
            let error = OwnedTraceSource::from_rows(&rows)
                .err()
                .expect("invalid row");
            match error {
                Error::InvalidTraceShape { details } => {
                    assert_eq!(column, PUBLIC_COLUMNS[0]);
                    assert!(details.contains(&format!("physical row {row}")));
                }
                Error::NonCanonicalGoldilocksElement { context, indices } => {
                    assert_eq!(context, "deep_source_trace");
                    assert_eq!(indices, [column, row]);
                }
                other => panic!("unexpected projection failure: {other:?}"),
            }
            let records = ERASURES.with(|records| records.borrow_mut().take().unwrap());
            assert_eq!(records.len(), 1);
            assert_eq!(
                records[0].cells,
                COMMITTED_COLUMN_COUNT * PHYSICAL_ROW_COUNT
            );
            assert_eq!(records[0].nonzero_before, COMMITTED_COLUMN_COUNT * row);
            assert_eq!(records[0].nonzero_after, 0);
        }
    }

    #[test]
    fn consumed_source_preserves_every_masked_coefficient_and_entropy_position() {
        let mut rows = zeroize::Zeroizing::new(Vec::with_capacity(PHYSICAL_ROW_COUNT));
        for row in 0..PHYSICAL_ROW_COUNT {
            rows.push(smt_row_from_cells(&fixture_cells(row)));
        }
        let source = OwnedTraceSource::from_rows(&rows).unwrap();
        drop(rows);
        let original_address = source.0.as_ptr();
        let mut complete = TraceMatrix::zeroed(COLUMN_COUNT * PHYSICAL_ROW_COUNT).unwrap();
        for row in 0..PHYSICAL_ROW_COUNT {
            for (column, value) in fixture_cells(row).into_iter().enumerate() {
                complete[column * PHYSICAL_ROW_COUNT + row] = value;
            }
        }
        let columns: Vec<_> = complete.chunks_exact(PHYSICAL_ROW_COUNT).collect();
        for (retained, &column) in COMMITTED_COLUMNS.iter().enumerate() {
            assert_eq!(
                &source.0[retained * PHYSICAL_ROW_COUNT..(retained + 1) * PHYSICAL_ROW_COUNT],
                columns[column]
            );
        }
        let mut reference_rng = CountedRng::new();
        let reference = MaskedTraceReplay::new(limits(), &columns, &mut reference_rng).unwrap();
        drop(complete);
        let mut owned_rng = CountedRng::new();
        ERASURES.with(|records| *records.borrow_mut() = Some(Vec::new()));
        let actual = source.into_replay(limits(), &mut owned_rng).unwrap();
        assert_eq!(reference_rng.words, owned_rng.words);
        assert!(owned_rng.words > 500_000);
        for _ in 0..8 {
            assert_eq!(reference_rng.try_next_u64(), owned_rng.try_next_u64());
        }
        assert_eq!(reference.plan(), actual.plan());
        for column in 0..reference.width() {
            for degree in 0..reference.coefficient_extent() {
                assert_eq!(
                    reference.coefficient(column, degree),
                    actual.coefficient(column, degree)
                );
            }
        }
        assert_eq!(reference.quotient_mask(), actual.quotient_mask());
        assert_eq!(reference.composition_mask(), actual.composition_mask());
        drop(actual);
        let records = ERASURES.with(|records| records.borrow_mut().take().unwrap());
        assert_eq!(records.len(), 1);
        assert_eq!(
            records[0].cells,
            COMMITTED_COLUMN_COUNT * PHYSICAL_ROW_COUNT
        );
        assert!(records[0].nonzero_before > PHYSICAL_ROW_COUNT);
        assert_eq!(records[0].nonzero_after, 0);
        assert_eq!(records[0].address, original_address);
    }

    #[test]
    fn consumed_source_clears_real_cells_on_shape_error_entropy_error_and_unwind() {
        for mode in 0..3 {
            ERASURES.with(|records| *records.borrow_mut() = Some(Vec::new()));
            let result = std::panic::catch_unwind(|| {
                let cells = if mode == 1 {
                    COMMITTED_COLUMN_COUNT * PHYSICAL_ROW_COUNT
                } else {
                    17
                };
                let mut source = OwnedTraceSource(TraceMatrix::zeroed(cells).unwrap());
                source.0[0] = 123;
                assert_ne!(mode, 2, "synthetic source owner unwind");
                let mut rng = CountedRng::new();
                if mode == 1 {
                    rng.fail_after = Some(7);
                }
                assert!(source.into_replay(limits(), &mut rng).is_err());
                assert_eq!(rng.words, if mode == 1 { 7 } else { 0 });
            });
            assert_eq!(result.is_err(), mode == 2);
            let records = ERASURES.with(|records| records.borrow_mut().take().unwrap());
            assert_eq!(records.len(), 1);
            assert!(records[0].nonzero_before > 0);
            assert_eq!(records[0].nonzero_after, 0);
        }
        assert!(TraceMatrix::zeroed(usize::MAX).is_err());
        assert!(OwnedTraceSource::from_rows(&[]).is_err());
    }
}
