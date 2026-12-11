//! Replayable observations from a signed two-stripe native acquisition (§12.8).

use std::fmt::Write as _;

use super::super::{AvailabilitySource, AvailableBody, RowBytes, tests::Fixture};
use super::{AcquisitionError, AvailabilityError, PayloadAcquisition};
use crate::message::{PayloadChunk, PayloadManifest};

fn finish_line(trace: &mut String, bytes: &[u8]) {
    for byte in bytes {
        write!(trace, " {byte}").unwrap();
    }
    trace.push('\n');
}

fn chunk(f: &Fixture, index: usize) -> PayloadChunk {
    let range = f.encoded.shape().chunk_range(index).unwrap();
    PayloadChunk {
        instance: f.header.instance,
        height: f.header.height,
        block_hash: f.header.hash(&f.keys.crypto),
        index: u32::try_from(index).unwrap(),
        bytes: RowBytes::from_untrusted(f.encoded.codeword()[range].to_vec()).unwrap(),
    }
}

fn push(
    trace: &mut String,
    f: &Fixture,
    job: &mut PayloadAcquisition,
    chunk: PayloadChunk,
    funded: bool,
) -> Option<PayloadChunk> {
    let index = chunk.index;
    let offered = chunk.bytes.as_slice().to_vec();
    let limit = f.budget.limit_bytes();
    if !funded {
        f.budget.set_limit_bytes(f.budget.reserved_bytes());
    }
    let result = job.push(chunk, &f.budget, &f.keys.crypto);
    f.budget.set_limit_bytes(limit);
    let (observed, retained) = match result {
        Ok(true) => ("accepted", None),
        Ok(false) => ("duplicate", None),
        Err((_, AcquisitionError::Row(AvailabilityError::Digest))) => ("invalid", None),
        Err((original, error)) if error.is_local_refusal() => ("refused", Some(original)),
        Err((_, error)) => panic!("unexpected native row rejection: {error:?}"),
    };
    write!(
        trace,
        "push {index} {} {observed} {} {} {}",
        u8::from(funded),
        job.received_rows(),
        job.ready_stripes,
        job.frontier_rows,
    )
    .unwrap();
    finish_line(trace, &offered);
    retained
}

#[allow(
    clippy::result_large_err,
    reason = "retain the original move-only acquisition on retry"
)]
fn poll(
    trace: &mut String,
    f: &Fixture,
    job: PayloadAcquisition,
    funded: bool,
) -> Result<AvailableBody, PayloadAcquisition> {
    // A successful reconstruction releases the slots. Capture the actual pre-poll state.
    let count = job.received_rows();
    let ready = job.ready_stripes;
    let frontier = job.frontier_rows;
    let limit = f.budget.limit_bytes();
    if !funded {
        f.budget.set_limit_bytes(f.budget.reserved_bytes());
    }
    let result = job.complete(&f.budget, &f.keys.crypto);
    f.budget.set_limit_bytes(limit);
    let observed = match &result {
        Ok(_) => "delivered",
        Err((_, AcquisitionError::Incomplete)) => "incomplete",
        Err((held, error)) if error.is_local_refusal() => {
            assert_eq!(
                held.received_rows(),
                count,
                "refusal occurs at reconstruction admission"
            );
            "refused"
        }
        Err((_, error)) => panic!("unexpected native completion error: {error:?}"),
    };
    write!(
        trace,
        "poll {} {observed} {count} {ready} {frontier}",
        u8::from(funded)
    )
    .unwrap();
    match result {
        Ok(body) => {
            finish_line(trace, body.payload().as_slice());
            Ok(body)
        }
        Err((held, _)) => {
            trace.push('\n');
            Err(held)
        }
    }
}

#[test]
fn signed_rows_conform_to_lean() {
    let f = Fixture::new();
    let shape = f.encoded.shape();
    let layout = f.config.epoch.da_layout;
    let width = layout.data_shards + layout.parity_shards;
    let mut trace = format!(
        "layout {} {width} {}\npayload",
        shape.stripe_count(),
        layout.data_shards
    );
    finish_line(&mut trace, &f.payload);
    for index in 0..shape.chunk_count() {
        write!(trace, "expected {index}").unwrap();
        finish_line(
            &mut trace,
            &f.encoded.codeword()[shape.chunk_range(index).unwrap()],
        );
    }
    let source = AvailabilitySource::new(
        f.header.instance,
        f.header.height,
        f.header.hash(&f.keys.crypto),
        f.config.clone(),
    )
    .unwrap();
    let manifest = PayloadManifest {
        header: f.header.clone(),
        availability: f.frame.clone(),
    };
    let mut job = PayloadAcquisition::new(source.clone(), manifest);
    job.prepare(&f.budget, &f.keys.crypto)
        .expect("verify and prepare the original signed table");
    writeln!(
        &mut trace,
        "prepared {} {} {}",
        job.received_rows(),
        job.ready_stripes,
        job.frontier_rows
    )
    .unwrap();

    let mut job = poll(&mut trace, &f, job, true).expect_err("metadata alone cannot complete");
    for index in [5, 5] {
        assert!(push(&mut trace, &f, &mut job, chunk(&f, index), true).is_none());
    }
    let mut changed = chunk(&f, 0);
    let mut bytes = changed.bytes.as_slice().to_vec();
    bytes[0] ^= 1;
    changed.bytes = RowBytes::from_untrusted(bytes).unwrap();
    assert!(push(&mut trace, &f, &mut job, changed, true).is_none());

    let mut short = chunk(&f, 0);
    let row = short.bytes.as_slice();
    short.bytes = RowBytes::from_untrusted(row[..row.len() - 1].to_vec()).unwrap();
    assert!(push(&mut trace, &f, &mut job, short, true).is_none());

    for index in [3, 4, 2] {
        assert!(push(&mut trace, &f, &mut job, chunk(&f, index), true).is_none());
    }
    let mut job =
        poll(&mut trace, &f, job, true).expect_err("four rows leave the first stripe short");
    let last = chunk(&f, 1);
    let original = last.bytes.as_slice().as_ptr();
    let retry = push(&mut trace, &f, &mut job, last, false).expect("original refused row");
    assert_eq!(retry.bytes.as_slice().as_ptr(), original);
    assert!(push(&mut trace, &f, &mut job, retry, true).is_none());
    let job = poll(&mut trace, &f, job, false).expect_err("reconstruction cannot acquire scratch");
    let body = poll(&mut trace, &f, job, true).unwrap_or_else(|_| panic!("funded reconstruction"));
    assert_eq!(body.source(), &source);
    assert_eq!(body.header(), &f.header);
    assert_eq!(body.availability().as_slice(), f.frame.as_slice());
    assert_eq!(body.payload().as_slice(), f.payload);
    assert!(body.admitted_to(&f.budget));
    if let Some(path) = std::env::var_os("SUMERAGI_LEAN_DA_TRACE_OUT") {
        std::fs::write(path, trace).expect("write native DA/RBC trace");
    }
}

#[test]
fn all_signed_row_pairs_conform_to_lean() {
    let f = Fixture::new();
    let layout = f.config.epoch.da_layout;
    let width = usize::from(layout.data_shards + layout.parity_shards);
    let stripes = f.encoded.shape().stripe_count();
    assert_eq!((stripes, width, layout.data_shards), (2, 3, 2));
    let source = AvailabilitySource::new(
        f.header.instance,
        f.header.height,
        f.header.hash(&f.keys.crypto),
        f.config.clone(),
    )
    .unwrap();
    let manifest = PayloadManifest {
        header: f.header.clone(),
        availability: f.frame.clone(),
    };
    let mut trace = format!("layout {stripes} {width} {}\npayload", layout.data_shards);
    finish_line(&mut trace, &f.payload);
    for missing_first in 0..width {
        for missing_last in 0..width {
            writeln!(trace, "case {missing_first} {missing_last}").unwrap();
            let mut job = PayloadAcquisition::new(source.clone(), manifest.clone());
            job.prepare(&f.budget, &f.keys.crypto).unwrap();
            // Fill the terminal stripe first. With three distinct rows the first
            // stripe is still short, regardless of which coordinates survived.
            let terminal = (0..width).filter(|&i| i != missing_last).map(|i| width + i);
            let first = (0..width).filter(|&i| i != missing_first);
            for (previous_count, index) in terminal.chain(first).enumerate() {
                if previous_count == 3 {
                    job = poll(&mut trace, &f, job, true).expect_err("first stripe is short");
                    assert!(
                        trace.ends_with("poll 1 incomplete 3 0 1\n"),
                        "three funded rows must report incomplete"
                    );
                }
                assert!(push(&mut trace, &f, &mut job, chunk(&f, index), true).is_none());
                assert_eq!(job.received_rows(), previous_count + 1);
            }
            let body = poll(&mut trace, &f, job, true).unwrap_or_else(|_| {
                panic!("failed to recover erasures {missing_first},{missing_last}")
            });
            assert_eq!(body.source(), &source);
            assert_eq!(body.header(), &f.header);
            assert_eq!(body.availability().as_slice(), f.frame.as_slice());
            assert_eq!(body.payload().as_slice(), f.payload);
            assert!(body.admitted_to(&f.budget));
        }
    }
    if let Some(path) = std::env::var_os("SUMERAGI_LEAN_DA_PAIRS_OUT") {
        std::fs::write(path, trace).expect("write native DA/RBC row pairs");
    }
}
