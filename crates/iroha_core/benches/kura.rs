//! Strict startup journal scans and canonical storage of an originally executed native chain.
use criterion::{BatchSize, Criterion, Throughput};
use iroha_core::{
    kura::{BlockIndex, BlockStore, Kura},
    state::World,
    sumeragi::test_chain::{CertifiedTestChain, TestChainConfig},
};
use std::hint::black_box;

fn startup_index_scan(c: &mut Criterion) {
    const HEIGHTS: usize = 100_000;
    let directory = tempfile::tempdir().expect("temporary index journal");
    let canonical = Kura::canonical_storage_path(directory.path());
    let mut store = BlockStore::new(&canonical);
    store
        .create_files_if_they_do_not_exist()
        .expect("create journals");

    // Only journal access is timed. The synthetic offsets need no matching bodies.
    let mut wire = Vec::with_capacity(HEIGHTS * 16);
    for height in 0..HEIGHTS as u64 {
        wire.extend_from_slice(&(height * 1024).to_le_bytes());
        wire.extend_from_slice(&1024_u64.to_le_bytes());
    }
    std::fs::write(canonical.join("blocks.index"), wire).expect("seed index journal");
    let mut indices = vec![BlockIndex::default(); HEIGHTS];
    let mut group = c.benchmark_group("kura_startup_index_scan");
    group.throughput(Throughput::Elements(HEIGHTS as u64));
    group.bench_function("100k_heights", |b| {
        b.iter(|| {
            store
                .read_block_indices(0, &mut indices)
                .expect("read entire index");
            black_box(&indices);
        });
    });
    group.finish();
}

fn native_canonical_storage(c: &mut Criterion) {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("benchmark runtime");
    let _entered = runtime.enter();
    let mut chain = CertifiedTestChain::start(TestChainConfig::new(World::default(), 1_000))
        .expect("original executed genesis");
    chain.commit(Vec::new());
    let genesis = chain.genesis();
    let committed = chain.committed(2);
    let block = committed.block();
    c.bench_function("kura_native_canonical_wire", |b| {
        b.iter(|| black_box(block.encode_wire().expect("canonical executed block")));
    });
    c.bench_function("kura_native_append_canonical_block", |b| {
        b.iter_batched(
            || {
                let directory = tempfile::tempdir().expect("benchmark storage directory");
                let mut store = BlockStore::new(directory.path());
                store
                    .create_files_if_they_do_not_exist()
                    .expect("create storage");
                store
                    .append_block_to_chain(genesis)
                    .expect("original genesis prefix");
                (directory, store)
            },
            |(_directory, mut store)| {
                store
                    .append_block_to_chain(block)
                    .expect("append original executed block");
            },
            BatchSize::SmallInput,
        );
    });
}

fn main() {
    // Fixture execution uses the same stack allowance as native runtime tests.
    std::thread::Builder::new()
        .stack_size(64 * 1024 * 1024)
        .spawn(|| {
            let mut criterion = Criterion::default().configure_from_args();
            startup_index_scan(&mut criterion);
            native_canonical_storage(&mut criterion);
            criterion.final_summary();
        })
        .expect("benchmark worker")
        .join()
        .expect("benchmark worker completed");
}
