//! Measure JSON validation, tape skipping and native value construction.
#![cfg(feature = "json")]
use criterion::{BatchSize, BenchmarkId, Criterion, Throughput, criterion_group, criterion_main};
fn make_blob(n_objs: usize, payload_size: usize) -> String {
    let mut s = String::with_capacity(n_objs * (payload_size + 64));
    s.push('[');
    for i in 0..n_objs {
        if i != 0 {
            s.push(',');
        }
        s.push('{');
        s.push_str("\"payload\":");
        s.push('"');
        for _ in 0..payload_size {
            s.push('x');
        }
        s.push('"');
        s.push_str(",\"other\":");
        s.push_str(&i.to_string());
        s.push('}');
    }
    s.push(']');
    s
}
fn bench_skip(c: &mut Criterion) {
    let mut group = c.benchmark_group("json_skip");
    // Exercise the keyless shortcut, small-object key tracking and repeated
    // refills of the native parser's container counts.
    for (name, item) in [
        ("integers", "12345"),
        (
            "objects",
            r#"{"id":1,"name":"hello","count":2,"valid":true}"#,
        ),
        ("nested", r#"{"a":{"k":"雪"},"b":[1,2,3],"c":null}"#),
    ] {
        let input = format!("[{}]", vec![item; 4096].join(","));
        group.throughput(Throughput::Bytes(input.len() as u64));
        group.bench_function(BenchmarkId::new("validate", name), |b| {
            b.iter(|| norito::json::validate_json(std::hint::black_box(&input)).unwrap())
        });
        group.bench_function(BenchmarkId::new("parse", name), |b| {
            b.iter_batched(
                || input.as_str(),
                |text| norito::json::parse_value(std::hint::black_box(text)).unwrap(),
                BatchSize::LargeInput,
            )
        });
    }
    for &(n, sz) in &[(128usize, 256usize), (256, 512), (512, 1024)] {
        let blob = make_blob(n, sz);
        group.throughput(Throughput::Bytes(blob.len() as u64));
        // Norito tape + skip
        group.bench_function(BenchmarkId::new("norito_skip", format!("{n}x{sz}")), |b| {
            b.iter_batched(
                || blob.as_str(),
                |input| {
                    let mut w = norito::json::TapeWalker::new(input);
                    let mut sum = 0u64;
                    w.expect_array_start().unwrap();
                    for _ in 0..n {
                        w.expect_object_start().unwrap();
                        w.read_key_hash().unwrap();
                        w.expect_colon().unwrap();
                        w.skip_value().unwrap();
                        w.finish_object_field().unwrap();
                        w.read_key_hash().unwrap();
                        w.expect_colon().unwrap();
                        sum += w.parse_u64_inline().unwrap();
                        w.expect_object_end().unwrap();
                        w.finish_array_item().unwrap();
                    }
                    w.expect_array_end().unwrap();
                    sum
                },
                BatchSize::SmallInput,
            )
        });
        // Norito DOM: parse then walk and ignore payloads
        group.bench_function(BenchmarkId::new("norito_dom", format!("{n}x{sz}")), |b| {
            b.iter_batched(
                || blob.as_str(),
                |input| {
                    let v = norito::json::parse_value(input).unwrap();
                    let arr = v.as_array().unwrap();
                    let mut sum = 0u64;
                    for obj in arr {
                        if let norito::json::Value::Object(map) = obj
                            && let Some(val) = map.get("other")
                        {
                            sum += val.as_u64().unwrap_or(0);
                        }
                    }
                    sum
                },
                BatchSize::SmallInput,
            )
        });
    }
    group.finish();
}
criterion_group!(benches, bench_skip);
criterion_main!(benches);
