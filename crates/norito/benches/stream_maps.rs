//! Benchmarks for map collection, iteration and draining unread fields.
use criterion::{BatchSize, Criterion, criterion_group, criterion_main};
use norito::{
    Compression, StreamMapIter, decode_from_bytes, serialize_into,
    stream_btreemap_collect_from_reader, stream_hashmap_collect_from_reader,
};
use rand::{RngExt, SeedableRng, rngs::StdRng};
use std::{
    collections::{BTreeMap, HashMap},
    hint::black_box,
    io::Cursor,
    sync::Arc,
};
fn gen_maps(n: usize) -> (HashMap<String, u32>, BTreeMap<u64, String>) {
    let mut rng = StdRng::seed_from_u64(42);
    let mut hm = HashMap::with_capacity(n);
    let mut bm = BTreeMap::new();
    for i in 0..n as u64 {
        let k = format!("k-{}-{}", i, rng.random::<u32>());
        hm.insert(k, (i as u32).wrapping_mul(3) + 1);
        bm.insert(i * 7 + 1, format!("v-{}-{}", i, rng.random::<u64>()));
    }
    (hm, bm)
}
fn bench_stream_maps(c: &mut Criterion) {
    let large = BTreeMap::from([(1_u64, vec![42_u8; 1024 * 1024])]);
    let frame: Arc<[u8]> = norito::to_bytes(&large).unwrap().into();
    c.bench_function("btreemap_stream_finish_unread_1mib", |b| {
        b.iter_batched(
            || StreamMapIter::<u64, Vec<u8>>::new_btree(Cursor::new(Arc::clone(&frame))).unwrap(),
            |iter| iter.finish().unwrap(),
            BatchSize::SmallInput,
        )
    });

    let growing: BTreeMap<_, _> = (0_u64..1024)
        .map(|i| (i, vec![42_u8; i as usize + 1]))
        .collect();
    let frame: Arc<[u8]> = norito::to_bytes(&growing).unwrap().into();
    c.bench_function("btreemap_stream_growing_values", |b| {
        b.iter_batched(
            || StreamMapIter::<u64, Vec<u8>>::new_btree(Cursor::new(Arc::clone(&frame))).unwrap(),
            |mut iter| {
                let total: usize = iter.by_ref().map(|pair| pair.unwrap().1.len()).sum();
                iter.finish().unwrap();
                black_box(total)
            },
            BatchSize::SmallInput,
        )
    });

    let (hm, bm) = gen_maps(50_000);
    let mut hm_bytes = Vec::new();
    serialize_into(&mut hm_bytes, &hm, Compression::None).unwrap();
    let mut bm_bytes = Vec::new();
    serialize_into(&mut bm_bytes, &bm, Compression::Zstd).unwrap();
    c.bench_function("hashmap_decode_from_bytes", |b| {
        b.iter_batched(
            || hm_bytes.as_slice(),
            |bytes| {
                let out: Result<HashMap<String, u32>, _> = decode_from_bytes(black_box(bytes));
                black_box(out.unwrap().len())
            },
            BatchSize::SmallInput,
        )
    });
    c.bench_function("hashmap_stream_collect", |b| {
        b.iter_batched(
            || hm_bytes.as_slice(),
            |bytes| {
                let out = stream_hashmap_collect_from_reader::<_, String, u32>(black_box(bytes))
                    .unwrap()
                    .len();
                black_box(out)
            },
            BatchSize::SmallInput,
        )
    });
    let hm_bytes: Arc<[u8]> = hm_bytes.into();
    c.bench_function("hashmap_stream_iter", |b| {
        b.iter_batched(
            || Arc::clone(&hm_bytes),
            |bytes| {
                let mut it =
                    StreamMapIter::<String, u32>::new_hash(Cursor::new(black_box(bytes))).unwrap();
                let mut sum = 0_u64;
                for pair in it.by_ref() {
                    sum = sum.wrapping_add(u64::from(pair.unwrap().1));
                }
                it.finish().unwrap();
                black_box(sum)
            },
            BatchSize::SmallInput,
        )
    });
    c.bench_function("btreemap_decode_from_bytes", |b| {
        b.iter_batched(
            || bm_bytes.as_slice(),
            |bytes| {
                let out: Result<BTreeMap<u64, String>, _> = decode_from_bytes(black_box(bytes));
                black_box(out.unwrap().len())
            },
            BatchSize::SmallInput,
        )
    });
    c.bench_function("btreemap_stream_collect", |b| {
        b.iter_batched(
            || bm_bytes.as_slice(),
            |bytes| {
                let out = stream_btreemap_collect_from_reader::<_, u64, String>(black_box(bytes))
                    .unwrap()
                    .len();
                black_box(out)
            },
            BatchSize::SmallInput,
        )
    });
    let bm_bytes: Arc<[u8]> = bm_bytes.into();
    c.bench_function("btreemap_stream_iter", |b| {
        b.iter_batched(
            || Arc::clone(&bm_bytes),
            |bytes| {
                let mut it =
                    StreamMapIter::<u64, String>::new_btree(Cursor::new(black_box(bytes))).unwrap();
                let mut sum = 0_usize;
                for pair in it.by_ref() {
                    sum = sum.wrapping_add(pair.unwrap().1.len());
                }
                it.finish().unwrap();
                black_box(sum)
            },
            BatchSize::SmallInput,
        )
    });
}
criterion_group!(benches, bench_stream_maps);
criterion_main!(benches);
