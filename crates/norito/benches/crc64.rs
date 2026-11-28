//! Benchmarks for CRC64 implementations (hardware, SIMD, and fallback).
use criterion::{BatchSize, Criterion};
fn random_bytes(n: usize) -> Vec<u8> {
    // Deterministic pseudo-random data for benchmarking
    let mut v = Vec::with_capacity(n);
    let mut x: u64 = 0x1234_5678_9abc_def0;
    for _ in 0..n {
        x ^= x << 7;
        x ^= x >> 9;
        v.push((x as u8) ^ 0x5a);
    }
    v
}
fn bench_crc64(c: &mut Criterion) {
    let sizes = [1024usize, 16 * 1024, 256 * 1024, 1024 * 1024];
    for &n in &sizes {
        c.bench_function(&format!("crc64_hardware_{n}B"), |b| {
            b.iter_batched(
                || random_bytes(n),
                |buf| {
                    let h = norito::hardware_crc64(std::hint::black_box(&buf));
                    std::hint::black_box(h)
                },
                BatchSize::SmallInput,
            )
        });
        c.bench_function(&format!("crc64_fallback_{n}B"), |b| {
            b.iter_batched(
                || random_bytes(n),
                |buf| {
                    let h = norito::crc64_fallback(std::hint::black_box(&buf));
                    std::hint::black_box(h)
                },
                BatchSize::SmallInput,
            )
        });
        // The explicit variants check CPU support at runtime before entering the kernel.
        #[cfg(all(feature = "simd-accel", target_arch = "x86_64"))]
        c.bench_function(&format!("crc64_pclmul_{}B", n), |b| {
            b.iter_batched(
                || random_bytes(n),
                |buf| {
                    let h = norito::core::simd_crc64::crc64_sse42(std::hint::black_box(&buf));
                    std::hint::black_box(h)
                },
                BatchSize::SmallInput,
            )
        });
        #[cfg(all(feature = "simd-accel", target_arch = "aarch64"))]
        c.bench_function(&format!("crc64_pmull_{}B", n), |b| {
            b.iter_batched(
                || random_bytes(n),
                |buf| {
                    let h = norito::core::simd_crc64::crc64_neon(std::hint::black_box(&buf));
                    std::hint::black_box(h)
                },
                BatchSize::SmallInput,
            )
        });
    }
}
/// Checksum the payload slices in the checked-in transaction archive fixtures.
fn bench_transaction_payloads(c: &mut Criterion) {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/norito_rpc");
    let mut paths: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "norito"))
        .collect();
    paths.sort();
    let frames: Vec<_> = paths
        .into_iter()
        .map(|path| std::fs::read(path).unwrap())
        .collect();
    let payloads: Vec<_> = frames
        .iter()
        .map(|frame| {
            let header = norito::core::Header::read(frame.as_slice()).unwrap();
            assert_eq!(header.compression, norito::core::Compression::None);
            let length = usize::try_from(header.length).unwrap();
            let payload = &frame[frame.len() - length..];
            assert_eq!(norito::hardware_crc64(payload), header.checksum);
            payload
        })
        .collect();
    assert!(!payloads.is_empty());
    let mut group = c.benchmark_group("crc64_rpc");
    group.throughput(criterion::Throughput::Elements(payloads.len() as u64));
    group.bench_function("transaction_payloads", |b| {
        b.iter(|| {
            for payload in &payloads {
                std::hint::black_box(norito::hardware_crc64(std::hint::black_box(payload)));
            }
        })
    });
    group.finish();
}

/// Entry point for the benchmark binary.
fn main() {
    let mut c = Criterion::default().configure_from_args();
    bench_crc64(&mut c);
    bench_transaction_payloads(&mut c);
    c.final_summary();
}
