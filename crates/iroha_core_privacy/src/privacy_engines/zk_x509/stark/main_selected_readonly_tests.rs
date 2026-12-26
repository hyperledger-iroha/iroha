//! Original q136 row coordinates, read-only transform custody and backend parity.

use super::*;
use crate::privacy_engines::transparent_stark::{
    GOLDILOCKS_MODULUS_V1, masked_trace_coefficients_with_mask_v1,
};

#[test]
fn selected_readonly_admission_requires_complete_registered_batches_and_device_capacity() {
    let mut evaluator = MainTraceCosetEvaluatorV1 {
        evaluation_rows: 1 << 22,
        device_columns: 8,
        receipt: MainTransformReceiptV1::default(),
        selected_scratch: selected_coset::SelectedScratchV1::default(),
        coset_powers: None,
    };
    for native in [5, 8, 15, 16, 18, 19] {
        let count = (1usize << native) + MASK_DEGREE + 1;
        let mut columns = (0..8)
            .map(|_| Column::from_vec_v1(vec![F::ZERO; count]))
            .collect::<Vec<_>>();
        for device in [0, 1, 2, 4, 8] {
            evaluator.device_columns = device;
            for selected in [
                0,
                QUERY_COUNT - 1,
                QUERY_COUNT,
                2 * QUERY_COUNT,
                2 * QUERY_COUNT + 1,
            ] {
                assert_eq!(
                    evaluator.prefer_readonly_query_v1(&columns, native, 22, selected),
                    device == 8
                        && matches!(native, 18 | 19)
                        && (QUERY_COUNT..=2 * QUERY_COUNT).contains(&selected)
                );
            }
        }
        assert!(!evaluator.prefer_readonly_query_v1(&columns[..7], native, 22, QUERY_COUNT));
        assert!(!evaluator.prefer_readonly_query_v1(&columns, native, 21, QUERY_COUNT));
        for length in [count - 1, count + 1] {
            columns[7] = Column::from_vec_v1(vec![F::ONE; length]);
            assert!(!evaluator.prefer_readonly_query_v1(&columns, native, 22, QUERY_COUNT));
        }
    }
}

#[test]
fn selected_readonly_rejects_invalid_coordinates_before_last_mask_and_dispatch() {
    let native = 18;
    let count = (1usize << native) + MASK_DEGREE + 1;
    let mut columns = (0..8)
        .map(|_| Column::from_vec_v1(vec![F::ONE; count]))
        .collect::<Vec<_>>();
    let mut evaluator = MainTraceCosetEvaluatorV1 {
        evaluation_rows: 1 << 22,
        device_columns: 8,
        receipt: MainTransformReceiptV1::default(),
        selected_scratch: selected_coset::SelectedScratchV1::default(),
        // A dispatch attempt with valid inputs must stop at the missing table.
        coset_powers: None,
    };
    let rows = (0..2 * QUERY_COUNT).collect::<Vec<_>>();
    assert_eq!(
        evaluator
            .evaluate_selected_v1(&columns, native, 22, &rows)
            .err(),
        Some(AggregateStarkErrorV1::InvalidLayout)
    );
    let mut malformed = vec![F::ONE; count];
    malformed[count - 1] = F(GOLDILOCKS_MODULUS_V1);
    columns[7] = Column::from_vec_v1(malformed);
    for last in [0, rows.len() - 2, 1 << 22] {
        let mut invalid = rows.clone();
        *invalid.last_mut().unwrap() = last;
        assert_eq!(
            evaluator
                .evaluate_selected_v1(&columns, native, 22, &invalid)
                .err(),
            Some(AggregateStarkErrorV1::InvalidLayout)
        );
    }
    assert_eq!(
        evaluator
            .evaluate_selected_v1(&columns, native, 22, &rows)
            .err(),
        Some(AggregateStarkErrorV1::NonCanonicalField)
    );
    assert_eq!(evaluator.receipt, MainTransformReceiptV1::default());
    assert!(evaluator.selected_scratch.retained_identity_v1().is_none());
}

#[test]
fn selected_readonly_cpu_fields_release_prior_scratch_and_clear_compact_output() {
    // A sub-page domain exercises the shared CPU owner on every platform.
    let columns = (0..8)
        .map(|i| Column::from_vec_v1((0..511).map(|k| F(3 + 17 * i + 13 * k)).collect()))
        .collect::<Vec<_>>();
    let mut evaluator = MainTraceCosetEvaluatorV1 {
        evaluation_rows: 1024,
        device_columns: 4,
        receipt: MainTransformReceiptV1::default(),
        selected_scratch: selected_coset::SelectedScratchV1::default(),
        coset_powers: None,
    };
    let selected = [0, 1, 3, 16, 512, 1022, 1023];
    let expected = selected_coset::evaluate_batched_v1(
        &mut evaluator.selected_scratch,
        &columns,
        8,
        10,
        &selected,
    )
    .unwrap();
    let (actual, clears) = selected_coset::observe_batch_clear_v1(|| {
        evaluator
            .evaluate_readonly_query_v1(&columns, 8, 10, &selected)
            .unwrap()
    });
    assert_eq!(clears.len(), 1);
    assert_eq!(clears[0].cells, 8 * 1024);
    assert_eq!(clears[0].nonzero_after, 0);
    assert!(evaluator.selected_scratch.retained_identity_v1().is_none());
    assert_eq!(evaluator.receipt.cpu_columns, 8);
    assert_eq!(evaluator.receipt.metal_columns, 0);
    assert_eq!(actual.len(), expected.len());
    for (output, reference) in actual.iter().zip(&expected) {
        assert_eq!(output.as_ref(), reference.as_ref());
    }
    let ((), compact) = aggregate::field_column_erasure::observe_v1(|| drop(actual));
    assert_eq!(compact.len(), 8);
    assert!(
        compact
            .iter()
            .all(|entry| entry.cells == selected.len() && entry.nonzero_after == 0)
    );
}

#[test]
#[ignore = "release-only paired actual Metal and CPU selected replay with q136 and full masks"]
fn selected_readonly_required_metal_matches_reused_pruning_at_q136() {
    use fastpq_prover::goldilocks_transform::available_goldilocks_transform_backend_v1;
    use std::time::{Duration, Instant};

    assert!(!std::hint::black_box(cfg!(debug_assertions)));
    assert_eq!(
        available_goldilocks_transform_backend_v1(),
        Some(Backend::Metal)
    );
    let layout = AggregateProofLayoutV1::for_full_profile_v1().unwrap();
    let rows = layout.common_lde_size();
    let selected = (0..QUERY_COUNT)
        .flat_map(|q| {
            let first = (q * 12289 % (rows / 2)) * 2;
            [first, first + 1]
        })
        .collect::<Vec<_>>();
    assert_eq!(selected.len(), 272);
    assert!(selected.windows(2).all(|pair| pair[0] < pair[1]));
    for native in [18, 19] {
        let mut columns = (0..8)
            .map(|column| {
                let values = (0..1usize << native)
                    .map(|row| F((row * 17 + column * 13 + 1) as u64))
                    .collect::<Vec<_>>();
                let mask = (0..=MASK_DEGREE)
                    .map(|degree| F((degree * 29 + column * 7 + 3) as u64))
                    .collect::<Vec<_>>();
                Column::from_vec_v1(
                    masked_trace_coefficients_with_mask_v1(&values, native, &mask).unwrap(),
                )
            })
            .collect::<Vec<_>>();
        // Independent complete scalar FFT. Only compact reference rows
        // survive into the paired intervals.
        let expected = columns
            .iter()
            .map(|column| {
                let full = Column::from_vec_v1(
                    masked_trace_coefficients_on_coset_v1(column, native, 22).unwrap(),
                );
                Column::from_vec_v1(selected.iter().map(|&row| full[row]).collect())
            })
            .collect::<Vec<_>>();
        const BATCHES: usize = 4;
        for round in 0..6 {
            for offset in 0..3 {
                let width = [0, 4, 8][(round + offset) % 3];
                let start = Instant::now();
                let mut evaluator = MainTraceCosetEvaluatorV1::new_v1(&layout, 0).unwrap();
                assert_eq!(evaluator.device_columns, 8);
                // Test-only narrowing after real admission. The split dispatch
                // remains a cost control. Production keeps pruning at width four.
                evaluator.device_columns = width;
                let mut elapsed = start.elapsed();
                let mut cleanup = Duration::ZERO;
                for batch in 0..BATCHES {
                    let start = Instant::now();
                    let actual = if width == 4 {
                        evaluator.evaluate_readonly_query_v1(&columns, native, 22, &selected)
                    } else {
                        evaluator.evaluate_selected_v1(&columns, native, 22, &selected)
                    }
                    .unwrap();
                    elapsed += start.elapsed();
                    assert_eq!(actual.len(), 8);
                    for (index, output) in actual.iter().enumerate() {
                        assert_eq!(output.as_ref(), expected[(index + batch) % 8].as_ref());
                    }
                    let start = Instant::now();
                    drop(actual);
                    cleanup += start.elapsed();
                    columns.rotate_left(1);
                }
                columns.rotate_right(BATCHES);
                assert_eq!(
                    evaluator.receipt.cpu_columns,
                    if width == 0 { 8 * BATCHES } else { 0 }
                );
                assert_eq!(
                    evaluator.receipt.metal_columns,
                    if width == 0 { 0 } else { 8 * BATCHES }
                );
                assert_eq!(
                    evaluator.selected_scratch.retained_identity_v1().is_some(),
                    width == 0
                );
                let start = Instant::now();
                drop(evaluator);
                cleanup += start.elapsed();
                println!(
                    "x509_selected_readonly native_log={native} common_log=22 batches={BATCHES} columns=8 selected={} workers={} round={round} device_columns={width} transform_ns={} cleanup_ns={} total_ns={} parity=exact",
                    selected.len(),
                    rayon::current_num_threads(),
                    elapsed.as_nanos(),
                    cleanup.as_nanos(),
                    (elapsed + cleanup).as_nanos(),
                );
            }
        }
    }
}
