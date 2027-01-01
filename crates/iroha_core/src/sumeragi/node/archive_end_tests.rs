//! A node start on a store or a State that ends at A is refused.
//!
//! A is the last archived block of the original Taira network.

use super::*;
use crate::{
    execution_attempt::ExecutionAttemptError,
    kura::{
        Error, TairaArchiveV1,
        taira_fixture::{ArchiveFixture, Startup, configured_kura, store_adopted_journal},
    },
    state::native_execution_tip::{
        archive_end_tests::{empty_state, state_at_a},
        taira_fixture::AdoptedTairaStore,
    },
    sumeragi::{
        certified_chain::{
            CertifiedChain, ChainReadError, ParentServiceError, ParentServicePreparation,
            authenticated_root, taira_suffix_fixture::SuffixAuthor,
        },
        runtime_availability::history::sccp::SccpHistoryRead,
    },
};
use iroha_config::{
    base::WithOrigin,
    kura::{FsyncMode, InitMode},
    parameters::{
        actual::{Kura as KuraConfig, LaneConfig},
        defaults::kura as defaults,
    },
};
use iroha_data_model::{nexus::LaneCatalog, sumeragi_finality::pq::TAIRA_CHAIN_ID_V1};
use iroha_fs::OwnerDirectory;
use std::{io, path::Path};

const A: u64 = 3;

/// The settings with which a node opens its block store in strict mode.
fn strict_config(root: &Path) -> KuraConfig {
    KuraConfig {
        init_mode: InitMode::Strict,
        store_dir: WithOrigin::inline(root.into()),
        max_disk_usage_bytes: defaults::MAX_DISK_USAGE_BYTES,
        blocks_in_memory: defaults::BLOCKS_IN_MEMORY,
        debug_output_new_blocks: false,
        fsync_mode: FsyncMode::Batched,
        fsync_interval: defaults::FSYNC_INTERVAL,
        native_context_archive_max_bytes: defaults::NATIVE_CONTEXT_ARCHIVE_MAX_BYTES,
        history_checkpoint_cache_capacity: defaults::HISTORY_CHECKPOINT_CACHE_CAPACITY,
        block_hash_history_bytes: defaults::BLOCK_HASH_HISTORY_BYTES,
        transaction_history_bytes: defaults::TRANSACTION_HISTORY_BYTES,
        resident_block_bytes: defaults::RESIDENT_BLOCK_BYTES,
        membership_storage: defaults::MEMBERSHIP_STORAGE_POLICY,
        fastpq_artifacts: defaults::FASTPQ_ARTIFACT_POLICY,
    }
}

/// The ordinary start over `state`, with the settings that the original network requires.
fn node_start_refused(state: Arc<State>, archive: &ArchiveFixture, expected: &str) {
    let started = prepare(PrepareInputs {
        state,
        events: tokio::sync::broadcast::channel(16).0,
        genesis: None,
        genesis_account: AccountId::new(archive.origin().authority().clone()),
        consensus_mode: ConsensusMode::Npos,
    });
    match started {
        Ok(_) => panic!("a node start must be refused: {expected}"),
        Err(NodeError::Input(reason)) => assert_eq!(reason, expected),
        Err(error) => panic!("another refusal than {expected:?}: {error:?}"),
    }
}

fn opening_refused(result: Result<TairaArchiveV1, String>, expected: &str) {
    match result {
        Ok(_) => panic!("the archive must not open: {expected}"),
        Err(reason) => assert!(reason.contains(expected), "{reason:?} names {expected:?}"),
    }
}

#[test]
fn a_node_has_no_archive_without_a_boundary_that_names_the_first_current_block() {
    let archive = ArchiveFixture::new();
    // Before the cut no boundary file exists.
    let home = tempfile::tempdir().unwrap();
    let root = OwnerDirectory::open(home.path())
        .unwrap()
        .create_private_child("pq-finality")
        .unwrap();
    let archived = archive.anchor();
    opening_refused(
        TairaArchiveV1::open(
            archived.network_id(),
            TAIRA_CHAIN_ID_V1,
            archive.origin().authority(),
            archive.checkpoint(),
            &root,
        ),
        "missing or unreadable Taira encoding pins",
    );
    // A boundary cannot name A itself as the first current block.
    opening_refused(
        archive.open(&archive.pins(archived.block_hash(), archived.result())),
        "invalid Taira foundation or encoding boundary",
    );
}

#[test]
fn a_store_that_ends_at_a_does_not_open_for_a_node() {
    let archive = ArchiveFixture::new();
    let first = SuffixAuthor::after(
        archive.anchor(),
        crate::sumeragi::test_chain::fixture_keys(),
        1_000,
    )
    .extend(1)
    .remove(0);
    let commissioned = archive
        .open(&archive.pins(first.block.hash(), first.result.0))
        .unwrap();
    let home = tempfile::tempdir().unwrap();
    let catalog = LaneCatalog::default();
    let lanes = LaneConfig::from_catalog(&catalog);
    let config = strict_config(home.path());
    let (stopped, _) = Kura::new_with_configured_lane_catalog(&config, &lanes, &catalog).unwrap();
    let hashes = (1..=A)
        .map(|height| archive.proof(height).block_header.hash())
        .collect::<Vec<_>>();
    store_adopted_journal(&stopped, &hashes, &archive.frames(), &[]);
    drop(stopped);
    match Kura::new_with_taira_history(&config, &lanes, &catalog, commissioned) {
        Ok(_) => panic!("a store that ends at A must not open"),
        Err(Error::IO(error, _)) => assert!(
            error
                .to_string()
                .contains("Taira journal differs from the pinned history"),
            "{error}"
        ),
        Err(error) => panic!("another refusal: {error:?}"),
    }
}

#[test]
fn a_node_start_on_a_state_at_a_is_refused() {
    let store = AdoptedTairaStore::new(2, 1);
    node_start_refused(
        state_at_a(&store),
        &store.archive,
        "Taira adoption requires a freshly authenticated keyed snapshot",
    );
}

#[test]
fn a_node_never_replays_the_adopted_network_from_genesis() {
    let archive = ArchiveFixture::new();
    // Admission requires both the first current block and its certified successor.
    // Leave State empty so the node itself must refuse genesis replay.
    let blocks = SuffixAuthor::after(
        archive.anchor(),
        crate::sumeragi::test_chain::fixture_keys(),
        1_000,
    )
    .extend(2);
    let pins = archive.pins(blocks[0].block.hash(), blocks[0].result.0);
    let hashes = (1..=A)
        .map(|height| archive.proof(height).block_header.hash())
        .chain(blocks.iter().map(|block| block.block.hash()))
        .collect::<Vec<_>>();
    let start = |startup, expected| {
        let commissioned = archive.open(&pins).unwrap();
        let kura = configured_kura(commissioned, &hashes, &archive.frames(), startup);
        let state = Arc::new(empty_state(&kura, &archive));
        node_start_refused(state, &archive, expected);
    };
    // The installed foundation refuses first. Without it the archive itself refuses.
    start(
        Startup::Complete,
        "restored height 0 is below runtime history boundary 2; historical execution requires \
         an authenticated checkpoint at or above the boundary",
    );
    start(
        Startup::Uninstalled,
        "Taira adoption cannot replay from genesis",
    );
}

/// The readers behind a start, one by one: chain identity, parent service and lane history.
#[test]
fn no_reader_of_a_node_takes_a_as_its_tip() {
    let store = AdoptedTairaStore::new(2, 1);
    let state = state_at_a(&store);
    let view = state.view();
    let foreign = |refused: ExecutionAttemptError<ChainReadError>| {
        matches!(
            refused,
            ExecutionAttemptError::Rejected(ChainReadError::ForeignGenesis)
        )
    };
    assert!(CertifiedChain::new(&view).map(drop).is_err_and(foreign));
    assert!(authenticated_root(&view).map(drop).is_err_and(foreign));
    match ParentServicePreparation::default().prepare(&view, A) {
        Err(ParentServiceError::Source(reason)) => assert!(
            reason
                .to_string()
                .contains("invalid archived parent-service boundary"),
            "{reason}"
        ),
        other => panic!("A is no parent for a node: {other:?}"),
    }
    drop(view);
    let refused = SccpHistoryRead::from_original_state_for_test(&state)
        .poll_for_test::<ExecutionAttemptError<io::Error>>(|_, _| Ok(()))
        .unwrap_err();
    assert!(
        refused
            .to_string()
            .contains("Taira lane archive differs from the captured global State"),
        "{refused}"
    );
}
