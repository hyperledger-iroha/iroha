//! Benchmarks for Norito serialization and compression.
#[cfg(feature = "bench-internal")]
use criterion::Criterion;
#[cfg(feature = "bench-internal")]
use norito::{self, CompressionConfig, NoritoDeserialize, NoritoSchema, NoritoSerialize};
#[cfg(feature = "bench-internal")]
#[derive(Clone, NoritoSerialize, NoritoDeserialize, NoritoSchema)]
#[norito_schema(name = "norito.bench.codec.Sample")]
#[cfg_attr(feature = "schema-structural", derive(::iroha_schema::IntoSchema))]
struct Sample {
    id: u64,
    name: String,
    values: Vec<u32>,
}
#[cfg(feature = "bench-internal")]
fn sample_data() -> Sample {
    Sample {
        id: 42,
        name: "benchmark".repeat(10),
        values: (0..100).collect(),
    }
}
#[cfg(feature = "bench-internal")]
fn bench_scalars(c: &mut Criterion, name: &str, values: &impl NoritoSerialize) {
    use std::hint::black_box;

    let frame = norito::to_bytes(values).unwrap();
    let mut streamed = Vec::new();
    norito::core::write_canonical_to_writer(values, &mut streamed).unwrap();
    assert_eq!(streamed, frame);

    let mut group = c.benchmark_group(format!("norito_scalars/{name}"));
    group.throughput(criterion::Throughput::Bytes(frame.len() as u64));
    group.bench_function("buffer", |b| {
        b.iter(|| norito::to_bytes(black_box(values)).unwrap())
    });
    group.bench_function("stream", |b| {
        b.iter(|| {
            let mut out = Vec::new();
            norito::core::write_canonical_to_writer(black_box(values), &mut out).unwrap();
            out
        })
    });
    group.finish();
}
#[cfg(feature = "bench-internal")]
fn bench_codec(c: &mut Criterion) {
    bench_scalars(c, "u32_1", &vec![42_u32]);
    bench_scalars(c, "u32_16", &(0..16_u32).collect::<Vec<_>>());
    bench_scalars(c, "u16_4096", &(0..4096_u16).collect::<Vec<_>>());
    bench_scalars(c, "u32_4096", &(0..4096_u32).collect::<Vec<_>>());
    bench_scalars(c, "u64_4096", &(0..4096_u64).collect::<Vec<_>>());

    let sample = sample_data();
    let norito_bytes = norito::to_bytes(&sample).unwrap();
    let norito_zstd =
        norito::to_compressed_bytes(&sample, Some(CompressionConfig::default())).unwrap();
    c.bench_function("norito_encode", |b| {
        b.iter(|| {
            let bytes = norito::to_bytes(std::hint::black_box(&sample)).unwrap();
            std::hint::black_box(bytes);
        })
    });
    c.bench_function("norito_encode_compressed", |b| {
        b.iter(|| {
            let bytes = norito::to_compressed_bytes(
                std::hint::black_box(&sample),
                Some(CompressionConfig::default()),
            )
            .unwrap();
            std::hint::black_box(bytes);
        })
    });
    c.bench_function("norito_decode", |b| {
        b.iter(|| {
            let val: Sample =
                norito::decode_from_bytes(std::hint::black_box(&norito_bytes)).unwrap();
            std::hint::black_box(val)
        })
    });
    c.bench_function("norito_decode_compressed", |b| {
        b.iter(|| {
            let val: Sample =
                norito::decode_from_bytes(std::hint::black_box(&norito_zstd)).unwrap();
            std::hint::black_box(val)
        })
    });

    // Cover both known-size and streaming zstd writers with raw byte payloads.
    let mut group = c.benchmark_group("norito_storage_decode");
    for kib in [1_u32, 64, 1024] {
        let value: Vec<_> = (0..kib * 256).flat_map(u32::to_le_bytes).collect();
        let frame = norito::to_storage_bytes(&value).unwrap();
        let header = norito::core::Header::read(frame.as_slice()).unwrap();
        assert_eq!(header.compression, norito::Compression::Zstd);
        assert_eq!(norito::decode_from_bytes::<Vec<u8>>(&frame).unwrap(), value);
        group.throughput(criterion::Throughput::Bytes(value.len() as u64));
        group.bench_function(format!("{kib}KiB"), |b| {
            b.iter(|| norito::decode_from_bytes::<Vec<u8>>(std::hint::black_box(&frame)).unwrap())
        });
    }
    group.finish();
}
/// Entry point for the benchmark binary.
#[cfg(feature = "bench-internal")]
fn main() {
    let mut c = Criterion::default().configure_from_args();
    bench_codec(&mut c);
    c.final_summary();
}
#[cfg(not(feature = "bench-internal"))]
fn main() {
    eprintln!("Enable the `bench-internal` feature to run this benchmark.");
}
