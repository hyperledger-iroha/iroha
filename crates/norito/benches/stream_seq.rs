//! Benchmarks for collecting, folding and finishing streamed vectors.
use criterion::{BatchSize, Criterion, criterion_group, criterion_main};
use norito::{
    Compression, decode_from_bytes, serialize_into, stream_seq_iter,
    stream_vec_collect_from_reader, stream_vec_fold_from_reader,
};
use std::{hint::black_box, io::Cursor, sync::Arc};

fn gen_vec(n: usize) -> Vec<u32> {
    (0..n as u32).map(|i| i.wrapping_mul(3) + 1).collect()
}
fn bench_stream_seq(c: &mut Criterion) {
    let bytes = vec![42_u8; 1024 * 1024];
    let frame = norito::to_bytes(&bytes).unwrap();
    c.bench_function("vec_stream_collect_bytes_1mib", |b| {
        b.iter(|| stream_vec_collect_from_reader::<_, u8>(black_box(frame.as_slice())).unwrap())
    });
    let frame: Arc<[u8]> = norito::to_bytes(&vec![bytes]).unwrap().into();
    c.bench_function("vec_stream_finish_unread_1mib", |b| {
        b.iter_batched(
            || stream_seq_iter::<_, Vec<u8>>(Cursor::new(Arc::clone(&frame))).unwrap(),
            |iter| iter.finish().unwrap(),
            BatchSize::SmallInput,
        )
    });

    let v = gen_vec(200_000);
    // Uncompressed bytes
    let mut raw = Vec::new();
    serialize_into(&mut raw, &v, Compression::None).unwrap();
    // Compressed bytes
    let mut z = Vec::new();
    serialize_into(&mut z, &v, Compression::Zstd).unwrap();
    c.bench_function("vec_decode_from_bytes", |b| {
        b.iter_batched(
            || raw.as_slice(),
            |bytes| {
                let out: Vec<u32> = decode_from_bytes(black_box(bytes)).unwrap();
                black_box(out.len())
            },
            BatchSize::SmallInput,
        )
    });
    c.bench_function("vec_stream_collect", |b| {
        b.iter_batched(
            || raw.as_slice(),
            |bytes| {
                let out: Vec<u32> = stream_vec_collect_from_reader(black_box(bytes)).unwrap();
                black_box(out.len())
            },
            BatchSize::SmallInput,
        )
    });
    c.bench_function("vec_stream_fold", |b| {
        b.iter_batched(
            || raw.as_slice(),
            |bytes| {
                let sum: u64 =
                    stream_vec_fold_from_reader::<_, u32, u64, _>(black_box(bytes), 0, |acc, v| {
                        acc + v as u64
                    })
                    .unwrap();
                black_box(sum)
            },
            BatchSize::SmallInput,
        )
    });
    for (name, frame) in [("vec_stream_iter", raw), ("vec_stream_iter_zstd", z)] {
        let frame: Arc<[u8]> = frame.into();
        c.bench_function(name, |b| {
            b.iter_batched(
                || Arc::clone(&frame),
                |bytes| {
                    let mut it = stream_seq_iter::<_, u32>(Cursor::new(black_box(bytes))).unwrap();
                    let mut sum: u64 = 0;
                    for x in it.by_ref() {
                        sum = sum.wrapping_add(u64::from(x.unwrap()));
                    }
                    it.finish().unwrap();
                    black_box(sum)
                },
                BatchSize::SmallInput,
            )
        });
    }
}
criterion_group!(benches, bench_stream_seq);
criterion_main!(benches);
