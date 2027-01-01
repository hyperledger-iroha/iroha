//! Benchmark NCB (columnar) vs AoS (Vec of structs/tuples) encoding/decoding.
//!
//! Focuses on a representative shape: (u64, String, bool) with varying batch sizes.
//! Uses bare payloads (no Norito header) for apples-to-apples comparison.
#[cfg(feature = "bench-internal")]
use criterion::{BenchmarkId, Criterion, criterion_group, criterion_main};
#[cfg(feature = "bench-internal")]
use norito::SerializePayload as _;
#[cfg(feature = "bench-internal")]
use norito::codec::{Decode as _, Encode as _};
#[cfg(feature = "bench-internal")]
use norito::columnar as ncb;
#[cfg(feature = "bench-internal")]
fn make_rows(n: usize) -> Vec<(u64, String, bool)> {
    // Deterministic data with short and mid-sized names to exercise var-width
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let id = i as u64;
        let flag = (i % 3) == 0;
        let name = match i % 5 {
            0 => "alice".to_string(),
            1 => "bob".to_string(),
            2 => format!("carol{idx}", idx = i),
            3 => "dave".repeat(2),
            _ => "eve".repeat(3),
        };
        out.push((id, name, flag));
    }
    out
}
#[cfg(feature = "bench-internal")]
fn bench_encode(c: &mut Criterion) {
    let mut group = c.benchmark_group("encode_u64_str_bool");
    for &n in &[1usize, 8, 64, 512, 4096] {
        let aos_owned = make_rows(n);
        let ncb_borrowed: Vec<(u64, &str, bool)> = aos_owned
            .iter()
            .map(|(id, s, b)| (*id, s.as_str(), *b))
            .collect();
        group.bench_with_input(BenchmarkId::new("AoS_encode", n), &n, |b, &_n| {
            b.iter(|| {
                let bytes = aos_owned.encode();
                std::hint::black_box(bytes)
            })
        });
        group.bench_with_input(BenchmarkId::new("AoS_encode_hint", n), &n, |b, &_n| {
            b.iter(|| {
                let hint = aos_owned.encoded_len_hint().unwrap_or(0);
                let mut buf = Vec::with_capacity(hint);
                norito::core::serialize_to_buffer(&aos_owned, &mut buf).unwrap();
                std::hint::black_box(buf)
            })
        });
        group.bench_with_input(BenchmarkId::new("NCB_offsets_encode", n), &n, |b, &_n| {
            b.iter(|| {
                let bytes = ncb::encode_ncb_u64_str_bool_no_dict(&ncb_borrowed);
                std::hint::black_box(bytes)
            })
        });
        group.bench_with_input(BenchmarkId::new("NCB_dict_encode", n), &n, |b, &_n| {
            b.iter(|| {
                let bytes = ncb::encode_ncb_u64_str_bool_force_dict(&ncb_borrowed);
                std::hint::black_box(bytes)
            })
        });
    }
    group.finish();
}
#[cfg(feature = "bench-internal")]
fn bench_aos_string_rows(c: &mut Criterion) {
    use norito::aos;
    use std::hint::black_box;

    let mut group = c.benchmark_group("aos_string_rows");
    for n in [8, 64, 1024] {
        let mut owned = make_rows(n);
        for (_, name, _) in owned.iter_mut().step_by(8) {
            *name = "東京".repeat(22);
        }
        let rows: Vec<_> = owned
            .iter()
            .map(|(id, name, flag)| (*id, name.as_str(), *flag))
            .collect();
        let rows_with_value: Vec<_> = rows
            .iter()
            .map(|&(id, name, flag)| (id, name, id as u32, flag))
            .collect();
        let bytes: Vec<_> = rows
            .iter()
            .map(|&(id, name, flag)| (id, name.as_bytes(), flag))
            .collect();
        let bytes_with_value: Vec<_> = rows_with_value
            .iter()
            .map(|&(id, name, value, flag)| (id, name.as_bytes(), value, flag))
            .collect();
        let body = aos::encode_rows_u64_str_bool(&rows);
        let body_with_value = aos::encode_rows_u64_str_u32_bool(&rows_with_value);

        group.throughput(criterion::Throughput::Elements(n as u64));
        group.bench_function(BenchmarkId::new("str_encode", n), |b| {
            b.iter(|| aos::encode_rows_u64_str_bool(black_box(&rows)))
        });
        group.bench_function(BenchmarkId::new("str_decode", n), |b| {
            b.iter(|| aos::decode_rows_u64_str_bool(black_box(&body)).unwrap())
        });
        group.bench_function(BenchmarkId::new("bytes_encode", n), |b| {
            b.iter(|| aos::encode_rows_u64_bytes_bool(black_box(&bytes)))
        });
        group.bench_function(BenchmarkId::new("bytes_decode", n), |b| {
            b.iter(|| aos::decode_rows_u64_bytes_bool(black_box(&body)).unwrap())
        });
        group.bench_function(BenchmarkId::new("str_u32_encode", n), |b| {
            b.iter(|| aos::encode_rows_u64_str_u32_bool(black_box(&rows_with_value)))
        });
        group.bench_function(BenchmarkId::new("str_u32_decode", n), |b| {
            b.iter(|| aos::decode_rows_u64_str_u32_bool(black_box(&body_with_value)).unwrap())
        });
        group.bench_function(BenchmarkId::new("bytes_u32_encode", n), |b| {
            b.iter(|| aos::encode_rows_u64_bytes_u32_bool(black_box(&bytes_with_value)))
        });
        group.bench_function(BenchmarkId::new("bytes_u32_decode", n), |b| {
            b.iter(|| aos::decode_rows_u64_bytes_u32_bool(black_box(&body_with_value)).unwrap())
        });
    }
    group.finish();
}
#[cfg(feature = "bench-internal")]
fn bench_adaptive_encode(c: &mut Criterion) {
    let mut group = c.benchmark_group("adaptive_u64_str_bool");
    let n = 1024;
    group.throughput(criterion::Throughput::Elements(n as u64));
    let shared = "x".repeat(8192);
    let repeated = vec![(7, shared.as_str(), true); n];
    group.bench_function("repeated_borrowed_name", |b| {
        b.iter(|| ncb::encode_ncb_u64_str_bool(std::hint::black_box(&repeated)))
    });
    for (case, wide_ids) in [
        ("short_status", true),
        ("half_distinct", true),
        ("mixed_width", false),
        ("long_repeated", false),
        ("unique", false),
        ("unique", true),
    ] {
        let labels: Vec<_> = (0..n)
            .map(|i| match case {
                "short_status" => ["open", "closed", "held", "paid"][i % 4].to_owned(),
                "half_distinct" => format!("institution-account-label-{:04}", i % (n / 2)),
                "mixed_width" if i % 4 == 0 => format!("institution-account-reference-{i:04}"),
                "mixed_width" => "x".to_owned(),
                "long_repeated" => format!("institution-account-label-{:04}", i % 4),
                _ => format!("institution-account-label-{i:04}"),
            })
            .collect();
        let rows: Vec<_> = labels
            .iter()
            .enumerate()
            .map(|(i, name)| {
                let id = if wide_ids {
                    [0, u64::MAX][i % 2]
                } else {
                    i as u64
                };
                (id, name.as_str(), i % 3 == 0)
            })
            .collect();
        let id_distribution = if wide_ids { "wide" } else { "sequential" };
        let bytes = ncb::encode_ncb_u64_str_bool(&rows).len();
        eprintln!("NCB {id_distribution}/{case}: {bytes} bytes for {n} rows");
        group.bench_with_input(BenchmarkId::new(id_distribution, case), &rows, |b, rows| {
            b.iter(|| ncb::encode_ncb_u64_str_bool(std::hint::black_box(rows)))
        });
    }
    group.finish();
}
#[cfg(feature = "bench-internal")]
fn bench_four_column_byte_rows(c: &mut Criterion) {
    use std::hint::black_box;

    let mut group = c.benchmark_group("four_column_byte_rows");
    let fields: Vec<_> = (0..1024)
        .map(|i| [i as u8, (i >> 8) as u8, 0, 0xff])
        .collect();
    group.throughput(criterion::Throughput::Elements(fields.len() as u64));
    for (case, wide_ids, wide_values) in [
        ("nearby", false, false),
        ("wide_ids", true, false),
        ("wide_ids_and_values", true, true),
    ] {
        let rows: Vec<_> = fields
            .iter()
            .enumerate()
            .map(|(i, field)| {
                let id = if wide_ids {
                    [0, u64::MAX][i % 2]
                } else {
                    i as u64
                };
                let value = if wide_values {
                    [0, u32::MAX][i % 2]
                } else {
                    i as u32
                };
                (id, field.as_slice(), value, i % 3 == 1)
            })
            .collect();
        let adaptive = ncb::encode_rows_u64_bytes_u32_bool_adaptive(&rows);
        eprintln!(
            "four-column bytes {case}: {} bytes, adaptive tag {}",
            adaptive.len(),
            adaptive[0]
        );
        group.bench_function(BenchmarkId::new("adaptive", case), |b| {
            b.iter(|| ncb::encode_rows_u64_bytes_u32_bool_adaptive(black_box(&rows)))
        });
        group.bench_function(BenchmarkId::new("ncb", case), |b| {
            b.iter(|| ncb::encode_ncb_u64_bytes_u32_bool(black_box(&rows)))
        });
    }
    group.finish();
}

#[cfg(feature = "bench-internal")]
fn bench_integer_rows(c: &mut Criterion) {
    use std::hint::black_box;

    let mut group = c.benchmark_group("integer_rows");
    for n in [64usize, 4096, 65536] {
        group.throughput(criterion::Throughput::Elements(n as u64));
        for (case, step) in [("short", 1u32), ("wide", 3000)] {
            let rows: Vec<_> = (0..n as u32)
                .map(|i| (u64::from(i) * u64::from(step), i * step, i % 3 == 0))
                .collect();
            if step == 1 {
                let body = norito::aos::encode_rows_u64_u32_bool(&rows);
                group.bench_function(BenchmarkId::new("aos", n), |b| {
                    b.iter(|| norito::aos::decode_rows_u64_u32_bool(black_box(&body)).unwrap())
                });
            }
            for (layout, ids, values) in [
                ("fixed", false, false),
                ("ids", true, false),
                ("values", false, true),
                ("both", true, true),
            ] {
                if step != 1 && !ids && !values {
                    continue;
                }
                let mut tagged = vec![ncb::ADAPTIVE_TAG_NCB];
                tagged.extend(ncb::encode_ncb_u64_u32_bool(&rows, ids, values));
                group.bench_function(BenchmarkId::new(format!("{case}_{layout}"), n), |b| {
                    b.iter(|| ncb::decode_rows_u64_u32_bool_adaptive(black_box(&tagged)).unwrap())
                });
            }
        }
    }
    group.finish();
}

#[cfg(feature = "bench-internal")]
fn bench_decode(c: &mut Criterion) {
    let mut group = c.benchmark_group("decode_u64_str_bool");
    for &n in &[1usize, 8, 64, 512, 4096] {
        let aos_owned = make_rows(n);
        let ncb_borrowed: Vec<(u64, &str, bool)> = aos_owned
            .iter()
            .map(|(id, s, b)| (*id, s.as_str(), *b))
            .collect();
        // Pre-encode once per size
        let aos_bytes = aos_owned.encode();
        let ncb_bytes_offsets = ncb::encode_ncb_u64_str_bool_no_dict(&ncb_borrowed);
        let ncb_bytes_dict = ncb::encode_ncb_u64_str_bool_force_dict(&ncb_borrowed);
        let ncb_bytes_delta = ncb::encode_ncb_u64_str_bool_delta(&ncb_borrowed);
        group.bench_with_input(
            BenchmarkId::new("AoS_decode_materialize", n),
            &n,
            |b, &_n| {
                b.iter(|| {
                    let mut cur = std::io::Cursor::new(&aos_bytes);
                    let decoded: Vec<(u64, String, bool)> = <_>::decode(&mut cur).unwrap();
                    // Consume a few fields to prevent optimizing away
                    let sum = decoded
                        .iter()
                        .fold(0u64, |acc, (id, _s, _b)| acc.wrapping_add(*id));
                    std::hint::black_box(sum)
                })
            },
        );
        group.bench_with_input(
            BenchmarkId::new("NCB_offsets_decode_view_iter", n),
            &n,
            |b, &_n| {
                b.iter(|| {
                    let view = ncb::view_ncb_u64_str_bool(&ncb_bytes_offsets).unwrap();
                    let mut sum = 0u64;
                    for i in 0..view.len() {
                        // Touch all columns to simulate common accesses
                        sum = sum.wrapping_add(view.id(i));
                        sum = sum.wrapping_add(view.name(i).unwrap().len() as u64);
                        if view.flag(i) {
                            sum = sum.wrapping_add(1);
                        }
                    }
                    std::hint::black_box(sum)
                })
            },
        );
        // Filtered scans: compare dense-iterator over flag==true vs row-wise filter
        group.bench_with_input(
            BenchmarkId::new("NCB_offsets_names_flagtrue_dense", n),
            &n,
            |b, &_n| {
                b.iter(|| {
                    let view = ncb::view_ncb_u64_str_bool(&ncb_bytes_offsets).unwrap();
                    let mut sum = 0usize;
                    for s in view.iter_names_flag_true() {
                        sum = sum.wrapping_add(s.len());
                    }
                    std::hint::black_box(sum)
                })
            },
        );
        group.bench_with_input(
            BenchmarkId::new("NCB_offsets_names_flagtrue_rowwise", n),
            &n,
            |b, &_n| {
                b.iter(|| {
                    let view = ncb::view_ncb_u64_str_bool(&ncb_bytes_offsets).unwrap();
                    let mut sum = 0usize;
                    for i in 0..view.len() {
                        if view.flag(i) {
                            sum = sum.wrapping_add(view.name(i).unwrap().len());
                        }
                    }
                    std::hint::black_box(sum)
                })
            },
        );
        group.bench_with_input(
            BenchmarkId::new("NCB_offsets_names_flagtrue_dense_popcnt64_aligned", n),
            &n,
            |b, &_n| {
                b.iter(|| {
                    let view = ncb::view_ncb_u64_str_bool(&ncb_bytes_offsets).unwrap();
                    let mut sum = 0usize;
                    for s in view.iter_names_flag_true_popcount64_aligned() {
                        sum = sum.wrapping_add(s.len());
                    }
                    std::hint::black_box(sum)
                })
            },
        );
        group.bench_with_input(
            BenchmarkId::new("NCB_offsets_names_flagtrue_dense_popcnt", n),
            &n,
            |b, &_n| {
                b.iter(|| {
                    let view = ncb::view_ncb_u64_str_bool(&ncb_bytes_offsets).unwrap();
                    let mut sum = 0usize;
                    for s in view.iter_names_flag_true_popcount() {
                        sum = sum.wrapping_add(s.len());
                    }
                    std::hint::black_box(sum)
                })
            },
        );
        // IDs filtered scans (offsets-based)
        group.bench_with_input(
            BenchmarkId::new("NCB_offsets_ids_flagtrue_dense", n),
            &n,
            |b, &_n| {
                b.iter(|| {
                    let view = ncb::view_ncb_u64_str_bool(&ncb_bytes_offsets).unwrap();
                    let mut sum = 0u64;
                    for idx in view.iter_true_positions() {
                        sum = sum.wrapping_add(view.id(idx));
                    }
                    std::hint::black_box(sum)
                })
            },
        );
        group.bench_with_input(
            BenchmarkId::new("NCB_offsets_ids_flagtrue_dense_popcnt", n),
            &n,
            |b, &_n| {
                b.iter(|| {
                    let view = ncb::view_ncb_u64_str_bool(&ncb_bytes_offsets).unwrap();
                    let mut sum = 0u64;
                    for idx in view.iter_true_positions_popcount() {
                        sum = sum.wrapping_add(view.id(idx));
                    }
                    std::hint::black_box(sum)
                })
            },
        );
        group.bench_with_input(
            BenchmarkId::new("NCB_offsets_ids_flagtrue_dense_popcnt64_aligned", n),
            &n,
            |b, &_n| {
                b.iter(|| {
                    let view = ncb::view_ncb_u64_str_bool(&ncb_bytes_offsets).unwrap();
                    let mut sum = 0u64;
                    for idx in view.iter_true_positions_popcount64_aligned() {
                        sum = sum.wrapping_add(view.id(idx));
                    }
                    std::hint::black_box(sum)
                })
            },
        );
        group.bench_with_input(
            BenchmarkId::new("NCB_offsets_ids_flagtrue_rowwise", n),
            &n,
            |b, &_n| {
                b.iter(|| {
                    let view = ncb::view_ncb_u64_str_bool(&ncb_bytes_offsets).unwrap();
                    let mut sum = 0u64;
                    for i in 0..view.len() {
                        if view.flag(i) {
                            sum = sum.wrapping_add(view.id(i));
                        }
                    }
                    std::hint::black_box(sum)
                })
            },
        );
        // CPU-feature guided fast path
        group.bench_with_input(
            BenchmarkId::new("NCB_offsets_names_flagtrue_fast", n),
            &n,
            |b, &_n| {
                b.iter(|| {
                    let view = ncb::view_ncb_u64_str_bool(&ncb_bytes_offsets).unwrap();
                    let mut sum = 0usize;
                    for s in view.iter_names_flag_true_fast() {
                        sum = sum.wrapping_add(s.len());
                    }
                    std::hint::black_box(sum)
                })
            },
        );
        group.bench_with_input(
            BenchmarkId::new("NCB_offsets_ids_flagtrue_fast", n),
            &n,
            |b, &_n| {
                b.iter(|| {
                    let view = ncb::view_ncb_u64_str_bool(&ncb_bytes_offsets).unwrap();
                    let mut sum = 0u64;
                    for idx in view.iter_true_positions_fast() {
                        sum = sum.wrapping_add(view.id(idx));
                    }
                    std::hint::black_box(sum)
                })
            },
        );
        group.bench_with_input(
            BenchmarkId::new("NCB_offsets_decode_materialize", n),
            &n,
            |b, &_n| {
                b.iter(|| {
                    let view = ncb::view_ncb_u64_str_bool(&ncb_bytes_offsets).unwrap();
                    let rows = ncb::materialize_ncb(view).unwrap();
                    std::hint::black_box(rows)
                })
            },
        );
        group.bench_with_input(
            BenchmarkId::new("NCB_delta_decode_view_iter", n),
            &n,
            |b, &_n| {
                b.iter(|| {
                    let view = ncb::view_ncb_u64_str_bool(&ncb_bytes_delta).unwrap();
                    let mut sum = 0u64;
                    for i in 0..view.len() {
                        sum = sum.wrapping_add(view.id(i));
                        if view.flag(i) {
                            sum = sum.wrapping_add(1);
                        }
                    }
                    std::hint::black_box(sum)
                })
            },
        );
        group.bench_with_input(
            BenchmarkId::new("NCB_dict_decode_view_iter", n),
            &n,
            |b, &_n| {
                b.iter(|| {
                    let view = ncb::view_ncb_u64_str_bool(&ncb_bytes_dict).unwrap();
                    let mut sum = 0u64;
                    for i in 0..view.len() {
                        sum = sum.wrapping_add(view.id(i));
                        sum = sum.wrapping_add(view.name(i).unwrap().len() as u64);
                        if view.flag(i) {
                            sum = sum.wrapping_add(1);
                        }
                    }
                    std::hint::black_box(sum)
                })
            },
        );
        group.bench_with_input(
            BenchmarkId::new("NCB_dict_decode_materialize", n),
            &n,
            |b, &_n| {
                b.iter(|| {
                    let view = ncb::view_ncb_u64_str_bool(&ncb_bytes_dict).unwrap();
                    let rows = ncb::materialize_ncb(view).unwrap();
                    std::hint::black_box(rows)
                })
            },
        );
    }
    group.finish();
}
#[cfg(feature = "bench-internal")]
criterion_group!(
    benches,
    bench_encode,
    bench_decode,
    bench_integer_rows,
    bench_adaptive_encode,
    bench_aos_string_rows,
    bench_four_column_byte_rows
);
#[cfg(feature = "bench-internal")]
criterion_main!(benches);
#[cfg(not(feature = "bench-internal"))]
fn main() {
    eprintln!("Enable the `bench-internal` feature to run this benchmark.");
}
