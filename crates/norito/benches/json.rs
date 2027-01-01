//! Measure Norito JSON encode/decode strategies on nested payloads.
#[cfg(all(feature = "json", feature = "bench-internal"))]
use criterion::{BatchSize, BenchmarkId, Criterion, Throughput, criterion_group, criterion_main};
#[cfg(all(feature = "json", feature = "bench-internal"))]
#[derive(
    Debug, Clone, PartialEq, Eq, norito::derive::JsonSerialize, norito::derive::JsonDeserialize,
)]
struct Nested {
    id: u32,
    data: String,
}
#[cfg(all(feature = "json", feature = "bench-internal"))]
#[derive(
    Debug, Clone, PartialEq, Eq, norito::derive::JsonSerialize, norito::derive::JsonDeserialize,
)]
struct Sample {
    name: String,
    flag: bool,
    maybe: Option<u64>,
    nested: Vec<Nested>,
}
#[cfg(all(feature = "json", feature = "bench-internal"))]
fn make_samples(n: usize, nested: usize) -> Vec<Sample> {
    (0..n)
        .map(|i| Sample {
            name: format!("sample-{i}"),
            flag: i % 2 == 0,
            maybe: (i % 3 == 0).then_some(i as u64 * 7),
            nested: (0..nested)
                .map(|j| Nested {
                    id: j as u32,
                    data: format!("chunk-{i}-{j}-{}", i.wrapping_mul(j + 1)),
                })
                .collect(),
        })
        .collect()
}
#[cfg(all(feature = "json", feature = "bench-internal"))]
fn bench_json(c: &mut Criterion) {
    let mut group = c.benchmark_group("norito_json");
    for &(items, nested) in &[(32usize, 4usize), (64, 8), (128, 12)] {
        let payload = make_samples(items, nested);
        let json_generic = norito::json::to_json(&payload).unwrap();
        group.throughput(Throughput::Bytes(json_generic.len() as u64));
        group.bench_function(
            BenchmarkId::new("encode_generic", format!("{items}x{nested}")),
            |b| {
                b.iter_batched(
                    || payload.clone(),
                    |value| norito::json::to_json(&value).unwrap(),
                    BatchSize::SmallInput,
                )
            },
        );
        group.bench_function(
            BenchmarkId::new("decode_generic", format!("{items}x{nested}")),
            |b| b.iter(|| norito::json::from_json::<Vec<Sample>>(&json_generic).unwrap()),
        );
        // Fast-path benchmarks removed in Clippy build to avoid duplicate derives.
    }
    group.finish();
}
#[cfg(all(feature = "json", feature = "bench-internal"))]
fn bench_bounded_strings(c: &mut Criterion) {
    use norito::json::{Value, to_json_bounded_boxed};

    let mut group = c.benchmark_group("bounded_json_string");
    for (name, text) in [
        ("short", String::from("http 200")),
        ("ascii", "abcZ9+/6".repeat(8192)),
        ("utf8", "日本語abc🔑".repeat(4096)),
        ("escapes", "\"\\\t\n\0".repeat(4096)),
    ] {
        let value = Value::from(text);
        let wire_bytes = to_json_bounded_boxed(&value, usize::MAX).unwrap().len();
        group.throughput(Throughput::Bytes(wire_bytes as u64));
        group.bench_function(name, |b| {
            b.iter(|| to_json_bounded_boxed(std::hint::black_box(&value), wire_bytes).unwrap())
        });
    }
    group.finish();
}
#[cfg(all(feature = "json", feature = "bench-internal"))]
fn bench_parse_value(c: &mut Criterion) {
    let mut group = c.benchmark_group("parse_value");
    for (name, input) in [("number", "273"), ("string", r#""hello world""#)] {
        group.throughput(Throughput::Bytes(input.len() as u64));
        group.bench_function(name, |b| {
            b.iter(|| norito::json::parse_value(std::hint::black_box(input)).unwrap())
        });
    }
    // Hold the leaf workload constant to isolate repeated scans of nested input.
    let numbers = norito::json::to_json(&(0..1024_u32).collect::<Vec<_>>()).unwrap();
    for depth in [1, 8, 32] {
        let input = format!(
            "{}{}{}",
            "[".repeat(depth - 1),
            numbers,
            "]".repeat(depth - 1)
        );
        group.throughput(Throughput::Bytes(input.len() as u64));
        group.bench_with_input(
            BenchmarkId::new("array_depth", depth),
            &input,
            |b, input| b.iter(|| norito::json::parse_value(std::hint::black_box(input)).unwrap()),
        );
    }
    for rows in [1, 512] {
        let input = norito::json::to_json(&make_samples(rows, 4)).unwrap();
        group.throughput(Throughput::Bytes(input.len() as u64));
        group.bench_with_input(BenchmarkId::new("rows", rows), &input, |b, input| {
            b.iter(|| norito::json::parse_value(std::hint::black_box(input)).unwrap())
        });
    }
    group.finish();
}
#[cfg(all(feature = "json", feature = "bench-internal"))]
fn bench_to_value(c: &mut Criterion) {
    use std::hint::black_box;

    use norito::json::{self, JsonSerialize, Value};

    // Mirror Torii's json_entry success path and runtime_pressure fields without a
    // dependency on the server. json_object converts each pair again before object().
    fn entry(key: &str, value: &impl JsonSerialize) -> (String, Value) {
        (key.into(), json::to_value(value).unwrap())
    }
    fn fields(height: u64) -> Vec<(String, Value)> {
        vec![
            entry("enabled", &true),
            entry("observed_height", &height),
            entry("service_revisions", &48_u64),
            entry("apartments", &125_u64),
            entry("max_load_factor_bps", &7342_u16),
            entry("authoritative_pending_mailbox_messages", &17_u64),
            entry("bundle_cache_misses", &2_u64),
            entry("artifact_cache_misses", &0_u64),
        ]
    }

    let mut group = c.benchmark_group("json_to_value");
    let height = 12_345_678_u64;
    group.bench_function("u64", |b| {
        b.iter(|| json::to_value(black_box(&height)).unwrap())
    });
    let numbers = (height..height + 1024).collect::<Vec<_>>();
    let flags = (0..1024).map(|i| i % 2 == 0).collect::<Vec<_>>();
    group.throughput(Throughput::Elements(1024));
    group.bench_function("array_u64", |b| {
        b.iter(|| json::array(black_box(&numbers)).unwrap())
    });
    group.bench_function("array_bool", |b| {
        b.iter(|| json::array(black_box(&flags).iter().copied()).unwrap())
    });
    let counts = [
        ("active_capability_adverts", 16_u64),
        ("placed_host_count", 12),
        ("desired_replica_count", 160),
        ("assigned_replica_count", 152),
        ("healthy_replica_count", 150),
    ];
    group.throughput(Throughput::Elements(5));
    group.bench_function("object_u64", |b| {
        b.iter(|| json::object(black_box(counts)).unwrap())
    });
    group.throughput(Throughput::Elements(8));
    group.bench_function("torii_entries", |b| b.iter(|| fields(black_box(height))));
    group.bench_function("torii_object", |b| {
        b.iter(|| {
            let pairs = fields(black_box(height))
                .into_iter()
                .map(|(key, value)| (key, json::to_value(&value).unwrap()));
            json::object(pairs).unwrap()
        })
    });
    group.finish();
}
#[cfg(all(feature = "json", feature = "bench-internal"))]
criterion_group!(
    benches,
    bench_json,
    bench_bounded_strings,
    bench_parse_value,
    bench_to_value
);
#[cfg(all(feature = "json", feature = "bench-internal"))]
criterion_main!(benches);
#[cfg(not(all(feature = "json", feature = "bench-internal")))]
fn main() {
    eprintln!("Enable `json` and `bench-internal` features to run this benchmark.");
}
