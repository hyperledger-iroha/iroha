//! Kura restart, journal scans and native block storage.
//!
//! Run `cargo bench -p iroha_core --features bench,iroha-core-tests --bench kura -- kura_restart`.
//! Compare the Strict and Fast medians in Criterion's `new/estimates.json` on the same machine.
//! These are warm filesystem cache measurements of Kura open only. They exclude snapshot
//! verification, State replay and the rest of node startup. Fast defers work done by Strict.
use criterion::{BatchSize, BenchmarkId, Criterion, Throughput};
use iroha_config::{
    base::WithOrigin,
    kura::{FsyncMode, InitMode},
    parameters::{
        actual::{Kura as KuraConfig, LaneConfig},
        defaults::kura as defaults,
    },
};
use iroha_core::{
    kura::{BlockIndex, BlockStore, Kura},
    query::store::LiveQueryStore,
    state::{State, World},
    sumeragi::test_chain::{CertifiedTestChain, TestChainConfig},
};
use iroha_data_model::nexus::LaneCatalog;
use std::{
    hint::black_box,
    num::NonZeroUsize,
    sync::Arc,
    time::{Duration, Instant},
};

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
    restart_modes(c, chain);
}

fn restart_modes(c: &mut Criterion, mut chain: CertifiedTestChain) {
    // Five cache windows of originally executed, certified blocks including genesis.
    const HEIGHT: u64 = 20;
    let height = NonZeroUsize::new(HEIGHT as usize).expect("positive fixture height");
    let directory = tempfile::tempdir().expect("restart journal");
    let mut config = KuraConfig {
        init_mode: InitMode::Strict,
        store_dir: WithOrigin::inline(directory.path().to_owned()),
        max_disk_usage_bytes: defaults::MAX_DISK_USAGE_BYTES,
        blocks_in_memory: NonZeroUsize::new(4).unwrap(),
        debug_output_new_blocks: false,
        fsync_mode: FsyncMode::Always,
        fsync_interval: defaults::FSYNC_INTERVAL,
        native_context_archive_max_bytes: defaults::NATIVE_CONTEXT_ARCHIVE_MAX_BYTES,
        history_checkpoint_cache_capacity: defaults::HISTORY_CHECKPOINT_CACHE_CAPACITY,
        block_hash_history_bytes: defaults::BLOCK_HASH_HISTORY_BYTES,
        transaction_history_bytes: defaults::TRANSACTION_HISTORY_BYTES,
        resident_block_bytes: defaults::RESIDENT_BLOCK_BYTES,
        membership_storage: defaults::MEMBERSHIP_STORAGE_POLICY,
        fastpq_artifacts: defaults::FASTPQ_ARTIFACT_POLICY,
    };
    let catalog = LaneCatalog::default();
    let lanes = LaneConfig::from_catalog(&catalog);
    let open =
        |settings: &KuraConfig| Kura::new_with_configured_lane_catalog(settings, &lanes, &catalog);
    let (writer, initial) = open(&config).expect("initialize empty Strict store");
    assert_eq!(initial.0, 0);
    // Let State establish the authenticated primary lane for this exact genesis.
    drop(State::new_with_chain_and_network_id_for_testing(
        World::default(),
        Arc::clone(&writer),
        LiveQueryStore::start_test(),
        chain.state().chain_id_ref().clone(),
        chain.network_id(),
    ));
    for h in 1..=HEIGHT {
        if h > chain.height() {
            chain.commit(Vec::new());
        }
        writer
            .store_block(chain.committed(h).block().clone())
            .expect("persist native block");
    }
    let tip = chain.committed(HEIGHT).block().hash();
    assert_eq!(writer.exact_durable_blocks_count().unwrap(), height.get());
    assert_eq!(writer.get_durable_block_hash(height), Some(tip));
    drop(writer);
    drop(chain);

    // Each sample reopens the same populated journal. Release the exclusive lock
    // before the next open and exclude post-open assertions and teardown from elapsed time.
    let mut group = c.benchmark_group("kura_restart");
    for mode in [InitMode::Strict, InitMode::Fast] {
        config.init_mode = mode;
        group.bench_function(BenchmarkId::new(mode.as_str(), HEIGHT), |b| {
            b.iter_custom(|iterations| {
                let mut elapsed = Duration::ZERO;
                for _ in 0..iterations {
                    let start = Instant::now();
                    let opened = open(&config);
                    elapsed += start.elapsed();
                    let (kura, count) = opened.expect("reopen native block journal");
                    assert_eq!(count.0, height.get());
                    assert_eq!(kura.exact_durable_blocks_count().unwrap(), count.0);
                    assert_eq!(kura.get_block_hash(height), Some(tip));
                    drop(kura);
                }
                elapsed
            });
        });
    }
    group.finish();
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
