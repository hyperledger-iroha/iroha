//! Single-thread comparison of direct leanXMSS verification and FASTPQ Merkle multiproofs.
//! Fixture setup is outside the timers. This binary has no consensus admission path.
#![forbid(unsafe_code)]

mod aggregate;
mod fixture;

use std::{hint::black_box, time::Instant};

use aggregate::verify_direct;
use fixture::{Batch, MAX_QCS};
use iroha_measurement::probe::ProcessSnapshot;
use iroha_sumeragi::types::quorum;
use lean_xmss::{LeanXmssSignature as Signature, SIG_SIZE};

const BATCHES: [usize; 4] = [1, 16, 64, MAX_QCS];
const SAMPLES: usize = 9;

#[derive(Clone, Copy, Default)]
struct Sample {
    cpu_ns: u64,
    wall_ns: u128,
}

fn measure<T>(repeats: usize, mut run: impl FnMut() -> T) -> Sample {
    let before = ProcessSnapshot::capture().expect("process clock");
    let start = Instant::now();
    for _ in 0..repeats {
        black_box(run());
    }
    let wall_ns = start.elapsed().as_nanos() / repeats as u128;
    let after = ProcessSnapshot::capture().expect("process clock");
    let cpu_ns = after.cpu_since(before).expect("monotonic process clock") / repeats as u64;
    Sample { cpu_ns, wall_ns }
}

fn report(batch: &Batch, signatures: &[Signature]) -> String {
    let count = batch.commits.len();
    let n = signatures.len();
    let warm = verify_direct(batch, signatures).expect("invalid fixture");
    let proof = warm.aggregate().expect("plan");
    assert!(proof.verify(batch));
    let mut direct = [Sample::default(); SAMPLES];
    let mut pack = direct;
    let mut check = direct;
    let baseline = || verify_direct(black_box(batch), black_box(signatures)).expect("direct");
    let verify = || assert!(black_box(&proof).verify(black_box(batch)));
    for i in 0..SAMPLES {
        // Reverse the order in alternate samples. Amortize clock reads for small inputs.
        let repeats = 32_usize.div_ceil(count);
        if i % 2 == 0 {
            direct[i] = measure(repeats, baseline);
            check[i] = measure(repeats, verify);
        } else {
            check[i] = measure(repeats, verify);
            direct[i] = measure(repeats, baseline);
        }
        pack[i] = measure(128_usize.div_ceil(count), || {
            black_box(&warm).aggregate().expect("pack")
        });
    }
    let mut row = format!("{count},{n},{},{}", n * SIG_SIZE, proof.payload_bytes());
    for (name, mut samples) in [("direct", direct), ("pack", pack), ("verify", check)] {
        eprintln!(
            "qcs={count} {name} (cpu_ns, wall_ns) {:?}",
            samples.map(|s| (s.cpu_ns, s.wall_ns))
        );
        samples.sort_unstable_by_key(|s| s.cpu_ns);
        let mid = samples[SAMPLES / 2].cpu_ns;
        samples.sort_unstable_by_key(|s| s.wall_ns);
        row.push_str(&format!(",{mid},{}", samples[SAMPLES / 2].wall_ns));
    }
    row
}

/// Print deterministic public test vectors for independent implementations.
fn vectors(
    batch: &Batch,
    signatures: &[Signature],
    mut out: impl std::io::Write,
) -> std::io::Result<()> {
    verify_direct(batch, signatures).expect("check public vectors");
    for (slot, seat, message) in batch.jobs() {
        for byte in batch.keys[seat]
            .to_bytes()
            .into_iter()
            .chain(message)
            .chain(signatures[slot].to_bytes())
        {
            write!(out, "{byte:02x}")?;
        }
        writeln!(out)?;
    }
    out.flush()
}

fn main() {
    let args = std::env::args_os().skip(1).collect::<Vec<_>>();
    let (mut batch, signatures) = match args.as_slice() {
        [] => fixture::generate(31, MAX_QCS),
        [arg] if arg == "--vectors" => {
            let (batch, signatures) = fixture::generate(31, MAX_QCS);
            let out = std::io::BufWriter::new(std::io::stdout().lock());
            return vectors(&batch, &signatures, out).expect("public vector output");
        }
        [arg, file] if arg == "--from-vectors" => {
            let bytes = std::fs::read(file).expect("read binary public vectors");
            fixture::from_vectors(&bytes).expect("invalid public vector corpus")
        }
        _ => panic!("usage: fastpq-xmss [--vectors | --from-vectors <public.bin>]"),
    };
    let commits = std::mem::take(&mut batch.commits);
    println!(
        "qcs,signatures,direct_bytes,aggregate_bytes,direct_cpu_ns,direct_wall_ns,pack_cpu_ns,pack_wall_ns,verify_cpu_ns,verify_wall_ns"
    );
    for count in BATCHES {
        batch.commits = commits[..count].to_vec();
        let n = count * quorum(batch.keys.len());
        println!("{}", report(&batch, &signatures[..n]));
        eprintln!("qcs={count} {:?}", ProcessSnapshot::capture().unwrap());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_per_batch_times_and_exports_each_public_vote() {
        let (batch, signatures) = fixture::generate(4, 1);
        let row = report(&batch, &signatures);
        assert!(row.starts_with("1,3,6792,6792,"));
        assert_eq!(row.split(',').count(), 10);
        let mut text = Vec::new();
        vectors(&batch, &signatures, &mut text).unwrap();
        let records = std::str::from_utf8(&text)
            .unwrap()
            .lines()
            .collect::<Vec<_>>();
        assert_eq!(records.len(), 3);
        for record in records {
            assert_eq!(
                record.len(),
                2 * (lean_xmss::PUB_KEY_SIZE + lean_xmss::MESSAGE_LEN + SIG_SIZE)
            );
            assert!(record.bytes().all(|b| b.is_ascii_hexdigit()));
        }
    }
}
