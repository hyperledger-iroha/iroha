//! AMX write-set root, compact proof construction, and verification benchmarks.

use std::hint::black_box;

use criterion::{BenchmarkId, Criterion, criterion_group, criterion_main};
use iroha_data_model::sumeragi_amx::{AmxWriteProofV1, write_set_root};

fn write_proof(c: &mut Criterion) {
    let mut group = c.benchmark_group("amx_write_proof");
    for (count, unique) in [(1_usize, 1_usize), (32, 32), (256, 256), (256, 32)] {
        let writes: Vec<_> = (0..count)
            .map(|i| (((i % unique) as u64).to_le_bytes(), [i as u8; 64]))
            .collect();
        let pairs = || writes.iter().map(|(k, v)| (k.as_slice(), v.as_slice()));
        let key = &writes[unique / 2].0;
        let (proof, value) = AmxWriteProofV1::from_writes(pairs(), key).unwrap();
        assert_eq!(
            proof.root(key, &value).unwrap(),
            write_set_root(pairs()).unwrap()
        );
        let shape = format!("{count}_writes_{unique}_keys");
        group.bench_function(BenchmarkId::new("root", &shape), |b| {
            b.iter(|| write_set_root(black_box(pairs())).unwrap());
        });
        group.bench_function(BenchmarkId::new("construct", &shape), |b| {
            b.iter(|| AmxWriteProofV1::from_writes(black_box(pairs()), black_box(key)).unwrap());
        });
        group.bench_function(BenchmarkId::new("verify", &shape), |b| {
            b.iter(|| {
                black_box(&proof)
                    .root(black_box(key), black_box(&value))
                    .unwrap()
            });
        });
    }
    let mut malformed = AmxWriteProofV1 {
        present: [0; 32],
        siblings: vec![[0; 32]],
    };
    // The invalid sibling occurs at the final fold, nearest the root.
    malformed.present[31] = 0x80;
    let value = vec![42; 64 * 1024];
    group.bench_function("reject_unmarked_final_sibling", |b| {
        b.iter(|| {
            black_box(&malformed)
                .root(b"key", black_box(&value))
                .unwrap_err()
        });
    });
    group.finish();
}
criterion_group!(benches, write_proof);
criterion_main!(benches);
