//! Bench: hardware_crc64 vs crc64_fallback on various buffer sizes.
use criterion::{BenchmarkId, Criterion, Throughput, criterion_group, criterion_main};
use norito::core::{crc64_fallback, from_bytes_view, hardware_crc64};
use std::{fs, hint::black_box, path::Path};
// Simple deterministic PRNG (xorshift64*) to avoid external deps
fn fill_bytes(buf: &mut [u8]) {
    let mut x: u64 = 0xDEAD_BEEF_D15C_AFE5;
    for b in buf.iter_mut() {
        // xorshift64*
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        *b = x as u8;
    }
}
fn bench_crc64(c: &mut Criterion) {
    let mut group = c.benchmark_group("crc64");
    for size in [
        8,
        16,
        31,
        64,
        127,
        128,
        255,
        256,
        1024,
        8 * 1024,
        64 * 1024,
        512 * 1024,
    ] {
        let mut buf = vec![0u8; size + 3];
        fill_bytes(&mut buf);
        group.throughput(Throughput::Bytes(size as u64));
        group.bench_function(BenchmarkId::new("fallback", size), |b| {
            b.iter(|| crc64_fallback(black_box(&buf[..size])))
        });
        group.bench_function(BenchmarkId::new("hardware", size), |b| {
            b.iter(|| hardware_crc64(black_box(&buf[..size])))
        });
        group.bench_function(BenchmarkId::new("hardware_offset3", size), |b| {
            b.iter(|| hardware_crc64(black_box(&buf[3..])))
        });
    }

    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/norito_rpc");
    let mut paths: Vec<_> = fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|p| p.extension().is_some_and(|ext| ext == "norito"))
        .collect();
    paths.sort();
    assert!(!paths.is_empty());
    let frames: Vec<_> = paths.iter().map(|p| fs::read(p).unwrap()).collect();
    let payloads: Vec<_> = frames
        .iter()
        .map(|frame| from_bytes_view(frame).unwrap().as_bytes())
        .collect();
    group.throughput(Throughput::Elements(payloads.len() as u64));
    group.bench_function("rpc_payloads", |b| {
        b.iter(|| {
            for payload in &payloads {
                black_box(hardware_crc64(black_box(payload)));
            }
        })
    });
    group.bench_function("rpc_frame_validation", |b| {
        b.iter(|| {
            for frame in &frames {
                black_box(from_bytes_view(black_box(frame)).unwrap());
            }
        })
    });
    group.finish();
}
criterion_group!(benches, bench_crc64);
criterion_main!(benches);
