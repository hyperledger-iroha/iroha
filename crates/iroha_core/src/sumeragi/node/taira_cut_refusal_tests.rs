//! T2 of the cut: an ordinary node start on a store or a State that ends at A is refused.
//!
//! These tests carry no feature. They must pass in a build with `taira-cut` and in one without
//! it, with the same texts. If one fails, a refusal for every node start became weaker.
//!
//! TODO: delete this file with the feature after the adoption.

use super::*;
use crate::{
    execution_attempt::ExecutionAttemptError,
    kura::{
        Error, TairaArchiveV1,
        taira_fixture::{ArchiveFixture, Startup, configured_kura, store_adopted_journal},
    },
    state::native_execution_tip::{
        taira_cut_refusal_tests::{empty_state, state_at_a},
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
pub(crate) fn strict_config(root: &Path) -> KuraConfig {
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
        membership_storage: defaults::MEMBERSHIP_STORAGE_POLICY,
        fastpq_artifacts: defaults::FASTPQ_ARTIFACT_POLICY,
    }
}

/// The ordinary start over `state`, with the settings that the original network requires.
pub(super) fn node_start_refused(state: Arc<State>, archive: &ArchiveFixture, expected: &str) {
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
    use crate::state::upgrade_checkpoint::UpgradeCheckpointV1;
    use iroha_data_model::sumeragi_finality::taira_history::TairaOriginV1;
    use iroha_fs::PublishMode;

    // Both refusals precede reading any proof. Use an empty archive and synthetic pins.
    let mut pins = crate::kura::taira_fixture::synthetic_boundary();
    let checkpoint = UpgradeCheckpointV1 {
        height: pins.foundation_height,
        block_hash: pins.foundation_block,
    };
    let authority = TairaOriginV1::pinned_authority().unwrap();
    let home = tempfile::tempdir().unwrap();
    let root = OwnerDirectory::open(home.path())
        .unwrap()
        .create_private_child("pq-finality")
        .unwrap();
    let network = pins.network;
    let open = || TairaArchiveV1::open(network, TAIRA_CHAIN_ID_V1, &authority, checkpoint, &root);
    opening_refused(open(), "missing or unreadable Taira encoding pins");
    // A boundary cannot name A itself as the first current block. The source at the cut uses
    // exactly this value, so no reader can take that source for a commissioned one.
    pins.current_block = pins.archived_block;
    pins.current_result = pins.archived_result;
    root.write_atomic(
        "taira-encoding.norito",
        &norito::encode_canonical(&pins).unwrap(),
        PublishMode::CreateNew,
    )
    .unwrap();
    opening_refused(open(), "invalid Taira foundation or encoding boundary");
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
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
    // Exercise the startup check before any archived proof can be read. The same
    // State has a tip at A but no authenticated snapshot claim in either case.
    let pins = crate::kura::taira_fixture::synthetic_boundary();
    let mut state = State::new_with_chain_and_network_id_for_testing(
        crate::state::World::default(),
        Kura::blank_kura_for_testing(),
        crate::query::store::LiveQueryStore::start_test(),
        TAIRA_CHAIN_ID_V1.into(),
        pins.network,
    );
    for hash in [
        pins.network.into_genesis_hash(),
        pins.foundation_block,
        pins.archived_block,
    ] {
        state.push_block_hash_for_testing(hash);
    }
    let height = startup::applied_height(&state);
    assert_eq!(height, A);
    assert!(!authenticate_startup_snapshot(&state, height, false).unwrap());
    let refusal = authenticate_startup_snapshot(&state, height, true).unwrap_err();
    assert!(matches!(
        refusal,
        NodeError::Input(reason)
            if reason == "Taira adoption requires a freshly authenticated keyed snapshot"
    ));
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn a_node_start_on_the_original_archived_state_at_a_is_refused() {
    let store = AdoptedTairaStore::new(2, 1);
    node_start_refused(
        state_at_a(&store),
        &store.archive,
        "Taira adoption requires a freshly authenticated keyed snapshot",
    );
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn a_node_never_replays_the_adopted_network_from_genesis() {
    let archive = ArchiveFixture::new();
    // The archive audit needs both the first current block and its certified successor.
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
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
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

/// Only the separate program may link the source at A. Its Cargo feature is the only one that
/// turns the source on, and no manifest of the workspace turns that feature on.
#[test]
fn no_node_package_enables_the_source_at_a() {
    const SOURCE: &str = "taira-cut";
    const RUN: &str = "cut-run";
    // Keep every declaration, including lines that also name a binary.
    fn lines(manifest: &str) -> impl Iterator<Item = &str> {
        manifest
            .lines()
            .map(|line| line.split_once('#').map_or(line, |(code, _)| code))
    }
    fn naming(manifest: &str, feature: &str) -> usize {
        lines(manifest)
            .flat_map(|line| {
                line.split(|c: char| !c.is_ascii_alphanumeric() && !matches!(c, '-' | '_'))
            })
            .filter(|name| *name == feature)
            .count()
    }

    assert_eq!(naming(r#"name = "taira-cut-transactions""#, SOURCE), 0);
    assert_eq!(
        naming(
            r#"bundle = ["taira-cut-run", "iroha_core/taira-cut", "taira-cut"]"#,
            SOURCE,
        ),
        2
    );
    let node = include_str!("../../../../irohad/Cargo.toml");
    assert!(node.contains("iroha_core = {"));
    let core = include_str!("../../../Cargo.toml");
    // `iroha_core` only declares the source, as an empty feature of its own.
    assert_eq!(naming(core, SOURCE), 1);
    assert_eq!(
        lines(core)
            .filter(|line| line.trim() == "taira-cut = []")
            .count(),
        1
    );
    let run = include_str!("../../../../iroha_adoption_import/Cargo.toml");
    assert_eq!(naming(run, SOURCE), 1);
    let run_features = run
        .split_once("\ncut-run = [")
        .and_then(|(_, tail)| tail.split_once(']'))
        .map(|(value, _)| value)
        .expect("feature declaration of the run");
    assert!(run_features.contains("\"iroha_core/taira-cut\""));

    // Every member of the workspace, among them the package `crates/irohad/bins` that builds
    // the node program.
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .unwrap();
    let root = std::fs::read_to_string(workspace.join("Cargo.toml")).unwrap();
    let members = root
        .split_once("\nmembers = [")
        .and_then(|(_, tail)| tail.split_once(']'))
        .map(|(value, _)| value)
        .expect("members of the workspace");
    assert!(members.contains("\"crates/irohad/bins\""));
    let mut manifests = vec![workspace.join("Cargo.toml")];
    for member in members.split('"').skip(1).step_by(2) {
        if let Some(parent) = member.strip_suffix("/*") {
            for entry in std::fs::read_dir(workspace.join(parent)).unwrap() {
                manifests.push(entry.unwrap().path().join("Cargo.toml"));
            }
        } else {
            manifests.push(workspace.join(member).join("Cargo.toml"));
        }
    }
    let mut read = 0;
    for path in manifests.into_iter().filter(|path| path.is_file()) {
        let manifest = std::fs::read_to_string(&path).unwrap();
        read += 1;
        if manifest == core || manifest == run {
            continue;
        }
        assert_eq!(naming(&manifest, SOURCE), 0, "{}", path.display());
        // The program is built on its own. No package may depend on it with its feature.
        assert!(
            !lines(&manifest)
                .any(|line| line.contains("iroha_adoption_import") && line.contains(RUN)),
            "{}",
            path.display()
        );
    }
    assert!(read > 3, "the manifests of the workspace were read");
}

/// The manifests cannot show a build that selects the program of the cut and a node together.
/// Cargo then unifies their features, so the node package itself refuses to compile.
#[test]
fn a_node_package_does_not_compile_with_the_source_at_a() {
    #[cfg(feature = "taira-cut")]
    const SOURCE: bool = true;
    #[cfg(not(feature = "taira-cut"))]
    const SOURCE: bool = false;
    assert_eq!(TAIRA_CUT_SOURCE, SOURCE);
    // Every node program of `crates/irohad/bins` links this library.
    let library = include_str!("../../../../irohad/src/lib.rs");
    assert_eq!(
        library
            .lines()
            .filter(|line| *line == "mod taira_cut_refusal;")
            .count(),
        1
    );
    let refusal = include_str!("../../../../irohad/src/taira_cut_refusal.rs");
    assert!(refusal.contains(
        "\nconst _: () = assert!(\n    !iroha_core::sumeragi::node::TAIRA_CUT_SOURCE,\n"
    ));
}
