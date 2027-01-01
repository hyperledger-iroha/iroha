//! The exported checkpoint of the adopted Taira test store: archived heights 1 to 3, current
//! from 4. The adopted State stands in for a matched replay. No test here runs the replay of a
//! stopped Taira store, because that needs a real archive, snapshot and commissioning files.

use super::*;
use crate::replay_check::tests::{replay_certified_fixture, run_taira_case, store_config, tree};
use clap::Parser as _;
use iroha_core::sumeragi::{
    certified_chain::AdoptedTairaStore,
    finality::{ProofError, build_proof},
    test_chain::TestChainConfig,
};
use iroha_data_model::sumeragi_finality::{TairaCheckpointSummaryV1, pq::TAIRA_CHAIN_ID_V1};

const CURRENT_BLOCKS: usize = 5;

fn adopted() -> (AdoptedTairaStore, ReplayCheckReport) {
    let store = AdoptedTairaStore::new(CURRENT_BLOCKS, CURRENT_BLOCKS);
    store.use_fixture_committee_for_checkpoints();
    let report = ReplayCheckReport {
        start: ReplayCheckStart::Snapshot(store.last_archived() + 1),
        replayed_to: store.last_archived() + CURRENT_BLOCKS as u64,
        outcome: ReplayCheckOutcome::Matched,
    };
    (store, report)
}

fn replayed<'a>(store: &'a AdoptedTairaStore, report: &'a ReplayCheckReport) -> MatchedReplay<'a> {
    MatchedReplay {
        state: store.state().as_ref(),
        report,
        tip_height: store.last_archived() + CURRENT_BLOCKS as u64,
        genesis_hash: store.hash(1),
    }
}

fn private_parent(root: &Path) -> PrivateDirectory {
    let root = std::fs::canonicalize(root).unwrap();
    PrivateDirectory::open_or_create(root.join("private")).unwrap()
}

#[test]
fn a_written_checkpoint_loads_and_admits_the_next_block() {
    run_taira_case(check_checkpoint_roundtrip);
}

fn check_checkpoint_roundtrip() {
    let (store, report) = adopted();
    let matched = replayed(&store, &report);
    let network = NetworkId::from_genesis_hash(store.hash(1));
    let before = tree(&store.kura().store_root());
    let dir = tempfile::tempdir().unwrap();
    let parent = private_parent(dir.path());
    let cut = store.last_archived();
    // It stands in for the boundary that the release of a client pins.
    let boundary = *store.kura().taira_encoding_boundary().unwrap();
    for height in cut + 1..matched.tip_height {
        let name = format!("taira-{height}.nrt");
        let prepared = prepare(&matched, height, &name).unwrap();
        prepared.publish(&parent).unwrap();

        // From here on only the file, as in a client release.
        let bytes = std::fs::read(parent.path().join(&name)).unwrap();
        let checkpoint = SumeragiFinalityCheckpoint::decode_canonical(&bytes).unwrap();
        let (mut client, _) = SumeragiFinalityVerifier::from_trusted_checkpoint_at_boundary(
            &checkpoint,
            &network,
            TAIRA_CHAIN_ID_V1,
            Some(&boundary),
        )
        .unwrap();
        assert_eq!(client.authenticated_height(), Some(height));
        let own = build_proof(&store.state().view(), height).unwrap();
        let tip = client.verify_retained_decision(&own).unwrap();
        let next = build_proof(&store.state().view(), height + 1).unwrap();
        client.verify(&next).unwrap();
        assert_eq!(client.authenticated_height(), Some(height + 1));

        let printed = norito::json::to_json(&prepared.report).unwrap();
        let printed: norito::json::Value = norito::json::from_str(&printed).unwrap();
        let text = |key: &str| printed.get(key).unwrap().as_str().unwrap().to_owned();
        assert_eq!(printed.get("height").unwrap().as_u64(), Some(height));
        assert_eq!(
            printed.get("last_archived_height").unwrap().as_u64(),
            Some(cut)
        );
        assert_eq!(
            printed.get("size").unwrap().as_u64(),
            Some(bytes.len() as u64)
        );
        assert_eq!(text("file"), name);
        assert_eq!(text("sha256"), hex::encode(iroha_crypto::sha256(&bytes)));
        assert_eq!(text("network_id"), hex::encode(network.as_bytes()));
        assert_eq!(text("chain_id"), TAIRA_CHAIN_ID_V1);
        assert_eq!(text("result_hash"), hex::encode(tip.result().0));
        assert_eq!(text("context_id"), hex::encode(tip.context_id().as_ref()));
        for (key, at) in [
            ("block_hash", height),
            ("last_archived_block_hash", cut),
            ("first_current_block_hash", cut + 1),
        ] {
            assert_eq!(text(key), hex::encode(store.hash(at).as_ref()), "{key}");
        }
        // One store exports the same bytes again. Another store may hold another signer set.
        assert_eq!(prepare(&matched, height, &name).unwrap().bytes, bytes);
    }
    assert_eq!(tree(&store.kura().store_root()), before);
}

#[test]
fn the_publisher_computes_the_printed_facts_from_the_file_alone() {
    run_taira_case(check_published_checkpoint_facts);
}

fn check_published_checkpoint_facts() {
    let (store, report) = adopted();
    let matched = replayed(&store, &report);
    let boundary = *store.kura().taira_encoding_boundary().unwrap();
    let prepared = prepare(&matched, matched.tip_height, "publisher.nrt").unwrap();
    let printed = &prepared.report;
    let found = TairaCheckpointSummaryV1::read(&prepared.bytes, &boundary).unwrap();
    assert_eq!(found.boundary, boundary);
    assert_eq!(printed.foundation_height, found.boundary.foundation_height);
    assert_eq!(printed.height, found.height);
    for (name, printed, found) in [
        (
            "foundation_block_hash",
            &printed.foundation_block_hash,
            hex::encode(found.boundary.foundation_block.as_ref()),
        ),
        (
            "archived_result",
            &printed.archived_result,
            hex::encode(found.boundary.archived_result),
        ),
        (
            "current_result",
            &printed.current_result,
            hex::encode(found.boundary.current_result),
        ),
        (
            "block_hash",
            &printed.block_hash,
            hex::encode(found.block_hash.as_ref()),
        ),
        (
            "result_hash",
            &printed.result_hash,
            hex::encode(found.result),
        ),
        (
            "context_id",
            &printed.context_id,
            hex::encode(found.context_id.as_ref()),
        ),
    ] {
        assert_eq!(printed, &found, "{name}");
    }
    // The report cannot vouch for the boundary. Only the expected one of the publisher does.
    let mut other = boundary;
    other.archived_result[0] ^= 1;
    assert!(TairaCheckpointSummaryV1::read(&prepared.bytes, &other).is_err());
}

#[test]
fn a_height_outside_the_current_blocks_has_no_checkpoint() {
    run_taira_case(check_checkpoint_height_bounds);
}

fn check_checkpoint_height_bounds() {
    let (store, report) = adopted();
    let matched = replayed(&store, &report);
    let refused = |height: u64| prepare(&matched, height, "refused.nrt").err().unwrap();
    for height in 1..=store.last_archived() {
        let error = refused(height);
        assert!(
            error.contains("is not above the last archived Taira block"),
            "{error}"
        );
    }
    refused(matched.tip_height + 1);
    prepare(&matched, matched.tip_height, "tip.nrt").unwrap();
}

#[test]
fn only_a_complete_matched_replay_of_the_original_network_is_exported() {
    run_taira_case(check_export_replay_requirements);
}

fn check_export_replay_requirements() {
    let (store, report) = adopted();
    let height = store.last_archived() + 1;
    let tip = report.replayed_to;
    for changed in [
        ReplayCheckReport {
            start: ReplayCheckStart::Snapshot(tip),
            ..report.clone()
        },
        ReplayCheckReport {
            replayed_to: tip - 1,
            ..report.clone()
        },
        ReplayCheckReport {
            outcome: ReplayCheckOutcome::MissingHistory { height: tip },
            ..report.clone()
        },
    ] {
        let error = prepare(&replayed(&store, &changed), height, "refused.nrt")
            .err()
            .unwrap();
        assert!(
            error.contains("complete nonempty matched replay"),
            "{error}"
        );
    }
    let foreign = MatchedReplay {
        genesis_hash: store.hash(2),
        ..replayed(&store, &report)
    };
    assert!(prepare(&foreign, height, "refused.nrt").is_err());

    // An ordinary network keeps its checkpoints from the decoded genesis.
    let (chain, state, report, _) =
        replay_certified_fixture(TestChainConfig::new(World::new(), 1_000), 3);
    let ordinary = MatchedReplay {
        state: state.as_ref(),
        report: &report,
        tip_height: chain.height(),
        genesis_hash: chain.genesis().hash(),
    };
    // Core requires an audited archive before the exporter can read its boundary.
    assert!(state.kura().taira_encoding_boundary().is_none());
    let error = prepare(&ordinary, 2, "refused.nrt").err().unwrap();
    let core_error = build_taira_checkpoint(&state.view(), 2).unwrap_err();
    assert!(
        matches!(&core_error, ProofError::Portable(reason)
            if reason.0 == "this node has no audited archive of the original Taira network"),
        "{core_error}"
    );
    assert_eq!(error, core_error.to_string());
}

#[test]
fn an_existing_output_is_never_replaced() {
    run_taira_case(check_checkpoint_no_overwrite);
}

fn check_checkpoint_no_overwrite() {
    let (store, report) = adopted();
    let matched = replayed(&store, &report);
    let dir = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(dir.path()).unwrap();
    let parent = private_parent(&root);
    let height = store.last_archived() + 1;

    // The name appears during the long replay.
    let first = prepare(&matched, height, "checkpoint.nrt").unwrap();
    let second = prepare(&matched, height + 1, "checkpoint.nrt").unwrap();
    first.publish(&parent).unwrap();
    assert!(second.publish(&parent).is_err());
    let file = parent.path().join("checkpoint.nrt");
    assert_eq!(std::fs::read(&file).unwrap(), first.bytes);

    // The name exists before the command starts. It opens no store.
    let mut config = store_config(&root);
    let export = |output: &Path| TairaCheckpointOptions {
        export_taira_checkpoint: Some(height),
        taira_checkpoint_output: Some(output.to_path_buf()),
    };
    let fresh = parent.path().join("fresh.nrt");
    let error = export(&fresh)
        .run(&config, false, height, None)
        .unwrap_err();
    assert!(format!("{error:?}").contains("original Taira network"));
    config.genesis.expected_hash = iroha_crypto::HashOf::from_untyped_unchecked(
        iroha_crypto::Hash::prehashed(TAIRA_NETWORK_ID_V1),
    );
    let before = tree(&root);
    let error = export(&file).run(&config, false, height, None).unwrap_err();
    assert!(
        format!("{error:?}").contains("must not already exist"),
        "{error:?}"
    );
    // An empty store has nothing to export, and leaves no file behind.
    let error = export(&fresh)
        .run(&config, false, height, None)
        .unwrap_err();
    assert!(
        format!("{error:?}").contains("holds no blocks"),
        "{error:?}"
    );
    let missing = TairaCheckpointOptions::default();
    assert!(missing.run(&config, false, height, None).is_err());
    assert_eq!(tree(&root), before);
}

#[test]
fn the_export_requires_an_exclusive_offline_replay_and_a_new_file() {
    let export = [
        "--export-taira-checkpoint",
        "22510",
        "--taira-checkpoint-output",
        "/private/checkpoint.nrt",
    ];
    let parse = |args: &[&str]| {
        crate::Args::try_parse_from(
            ["iroha3d", "--check-replay"]
                .into_iter()
                .chain(args.iter().copied()),
        )
    };
    let parsed = parse(&export).unwrap().startup.fee_evidence;
    assert!(parsed.fee_evidence_output.is_none());
    assert_eq!(parsed.taira_checkpoint.export_taira_checkpoint, Some(22510));
    assert_eq!(
        parsed.taira_checkpoint.taira_checkpoint_output,
        Some(PathBuf::from("/private/checkpoint.nrt"))
    );
    assert!(crate::Args::try_parse_from(["iroha3d"].into_iter().chain(export)).is_err());
    assert!(parse(&export[..2]).is_err());
    assert!(parse(&export[2..]).is_err());
    assert!(parse(&["--export-taira-checkpoint", "0", export[2], export[3]]).is_err());
    for other in [
        &["--check-storage"][..],
        &["--check-config"],
        &["--rehearse-taira-keyed-state"],
        &["--export-taira-history", "/private/history"],
        &[
            "--fee-evidence-anchor-range",
            "2:3",
            "--fee-evidence-output",
            "/private/fees",
        ],
        &[
            "--export-runtime-checkpoint",
            "2",
            "--runtime-checkpoint-output",
            "/private/runtime",
        ],
    ] {
        let error = parse(&[&export[..], other].concat()).unwrap_err();
        assert_eq!(
            error.kind(),
            clap::error::ErrorKind::ArgumentConflict,
            "{other:?}"
        );
    }
}
