//! Compare the NEON and portable SM3 digests on short and sustained workloads.
use std::hint::black_box;

use criterion::{BenchmarkId, Criterion, Throughput, criterion_group, criterion_main};
use sm3::{Digest, Sm3};

fn bench_digest(c: &mut Criterion) {
    if !sm3_neon::is_supported() {
        return;
    }
    let mut group = c.benchmark_group("sm3_neon_digest");
    for len in [32, 1024, 1024 * 1024] {
        let message = vec![0x5a; len];
        group.throughput(Throughput::Bytes(len as u64));
        group.bench_with_input(BenchmarkId::new("neon", len), &message, |b, message| {
            b.iter(|| sm3_neon::digest(black_box(message)).expect("NEON backend available"));
        });
        group.bench_with_input(BenchmarkId::new("scalar", len), &message, |b, message| {
            b.iter(|| Sm3::digest(black_box(message)));
        });
    }
    group.finish();
}

criterion_group!(sm3_neon_benches, bench_digest);
criterion_main!(sm3_neon_benches);
