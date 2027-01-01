//! Compare direct leanXMSS verification with a proof over the same synthetic CommitQCs.
#![deny(unsafe_op_in_unsafe_fn)]

mod fixture;
use fixture as schedule;
use iroha_sumeragi::types::quorum;
mod stark;

use std::{collections::BTreeSet, hint::black_box, time::Instant};

use fixture::{Batch, MAX_QCS};
use iroha_measurement::probe::ProcessSnapshot;
use lean_xmss::{LeanXmssSignature as Signature, SIG_SIZE};

const SAMPLES: usize = 9;

/// Reconstruct the expected votes, checking each key's one-time indices within the batch.
fn direct(batch: &Batch, signatures: &[Signature]) -> bool {
    let Some(groups) = batch.schedule() else {
        return false;
    };
    if groups.iter().map(Vec::len).sum::<usize>() != signatures.len() {
        return false;
    }
    let q = quorum(batch.keys.len());
    batch.keys.iter().zip(groups).all(|(key, jobs)| {
        let mut used = BTreeSet::new();
        jobs.into_iter().all(|(slot, message)| {
            let sig = &signatures[slot];
            // Commit owns the odd leaf 2*(height-1)+1. Prepare owns its even sibling.
            let height = batch.commits[slot / q].height;
            let expected = height.checked_mul(2).and_then(|h| h.checked_sub(1));
            expected == Some(u64::from(sig.leaf_index()))
                && used.insert(sig.leaf_index())
                && lean_xmss::verify(key, &message, sig)
        })
    })
}

/// Time a single operation. The process clock sums work across all worker threads.
fn timed<T>(run: impl FnOnce() -> T) -> (T, (u128, u64)) {
    let before = ProcessSnapshot::capture().expect("process clock");
    let start = Instant::now();
    let result = black_box(run());
    let elapsed = start.elapsed().as_nanos();
    let after = ProcessSnapshot::capture().expect("process clock");
    let cpu = after.cpu_since(before).expect("monotonic CPU clock");
    (result, (elapsed, cpu))
}

fn median<T: Ord + Copy>(mut samples: [T; SAMPLES]) -> T {
    samples.sort_unstable();
    samples[SAMPLES / 2]
}

fn report(batch: &Batch, signatures: &[Signature]) -> String {
    let baseline = || assert!(direct(black_box(batch), black_box(signatures)));
    baseline();
    let (mut proof, (prove_ns, prove_cpu_ns)) =
        timed(|| stark::prove(batch, signatures).expect("generate proof"));
    let prepare = || stark::prepare(black_box(batch)).expect("prepare Commit statement");
    let statement = prepare();
    let (states, blocks, sizes) = statement.trace_counts();
    let domain: usize = sizes.iter().sum();
    let domains = sizes
        .iter()
        .map(usize::to_string)
        .collect::<Vec<_>>()
        .join("+");
    eprintln!("trace_states={states} written_blocks={blocks} domain={domain} domains={domains}");
    let prepared = || assert!(black_box(&proof).verify(black_box(&statement)));
    // Time the complete receiver path independently of the prepared-statement check.
    let verify = || assert!(black_box(&proof).verify(&prepare()));
    prepared();
    verify();
    let mut direct_ns = [(0, 0); SAMPLES];
    let mut verify_ns = direct_ns;
    let mut prepare_ns = direct_ns;
    let mut prepared_ns = direct_ns;
    for i in 0..SAMPLES {
        if i % 2 == 0 {
            direct_ns[i] = timed(baseline).1;
            verify_ns[i] = timed(verify).1;
            prepare_ns[i] = timed(prepare).1;
            prepared_ns[i] = timed(prepared).1;
        } else {
            prepared_ns[i] = timed(prepared).1;
            prepare_ns[i] = timed(prepare).1;
            verify_ns[i] = timed(verify).1;
            direct_ns[i] = timed(baseline).1;
        }
    }
    let n = signatures.len();
    let proof_bytes = proof.proof_bytes();
    let payload_bytes = proof.payload_bytes();
    assert_eq!(payload_bytes, proof_bytes);

    // Check both public-input binding and proof integrity outside the timed region.
    let mut other = batch.clone();
    other.commits[0].result.0[0] ^= 1;
    let changed = stark::prepare(&other).expect("well-formed altered statement");
    assert!(!proof.verify(&changed), "changed Commit result accepted");
    proof.corrupt();
    assert!(!proof.verify(&statement), "damaged proof accepted");

    eprintln!(
        "signatures={n} (wall,cpu) direct_ns={direct_ns:?} verify_ns={verify_ns:?} prepare_ns={prepare_ns:?} prepared_ns={prepared_ns:?}"
    );
    format!(
        "{},{n},{},{proof_bytes},{payload_bytes},{prove_ns},{},{},{prove_cpu_ns},{},{},{},{},{},{}",
        batch.commits.len(),
        n * SIG_SIZE,
        median(direct_ns.map(|s| s.0)),
        median(verify_ns.map(|s| s.0)),
        median(direct_ns.map(|s| s.1)),
        median(verify_ns.map(|s| s.1)),
        median(prepare_ns.map(|s| s.0)),
        median(prepared_ns.map(|s| s.0)),
        median(prepare_ns.map(|s| s.1)),
        median(prepared_ns.map(|s| s.1)),
    )
}

fn main() {
    let args = std::env::args_os().skip(1).collect::<Vec<_>>();
    let (mut batch, signatures) = match args.as_slice() {
        [] => fixture::generate(31, MAX_QCS),
        [flag, path] if flag == "--from-vectors" => {
            let bytes = std::fs::read(path).expect("read binary public vectors");
            fixture::from_vectors(&bytes).expect("invalid public vector corpus")
        }
        _ => panic!("usage: xmss-stark [--from-vectors <public.bin>]"),
    };
    let commits = std::mem::take(&mut batch.commits);
    parallel::init();
    eprintln!("prover workers={}", parallel::num_threads());
    println!(
        "qcs,signatures,signature_bytes,proof_bytes,payload_bytes,prove_ns,direct_median_ns,verify_median_ns,prove_cpu_ns,direct_cpu_median_ns,verify_cpu_median_ns,prepare_median_ns,prepared_median_ns,prepare_cpu_median_ns,prepared_cpu_median_ns"
    );
    for count in [1, 16, 64, MAX_QCS] {
        batch.commits = commits[..count].to_vec();
        let n = count * quorum(batch.keys.len());
        let (parents, frontier) = stark::counts(&batch).expect("valid path plan");
        eprintln!("qcs={count} auth_parents={parents} frontier={frontier}");
        println!("{}", report(&batch, &signatures[..n]));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn direct_checks_expected_message_and_rejects_malformed_batches() {
        let (mut batch, mut signatures) = fixture::generate(4, 2);
        assert!(direct(&batch, &signatures));
        assert!(!direct(&batch, &signatures[1..]));
        batch.commits[0].result.0[0] ^= 1;
        assert!(!direct(&batch, &signatures));
        batch.commits[0].result.0[0] ^= 1;
        let mut too_high = batch.clone();
        too_high.commits.truncate(1);
        too_high.commits[0].height = u64::MAX;
        assert!(!direct(&too_high, &signatures[..3]));
        signatures[3] = signatures[1].clone();
        assert!(!direct(&batch, &signatures));
        batch.commits.clear();
        assert!(!direct(&batch, &[]));
    }

    #[test]
    fn clock_and_median_preserve_single_sample_semantics() {
        let (result, _) = timed(|| median([7, 3, 5, 8, 2, 6, 4, 1, 9]));
        assert_eq!(result, 5);
    }
}
