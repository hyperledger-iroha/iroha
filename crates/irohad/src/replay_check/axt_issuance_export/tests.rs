//! Arguments, the closed request and refusals. `iroha_core` tests the exported values on a
//! certified transfer and its deployed contract.

use super::*;
use crate::replay_check::tests::{replay_certified_fixture, store_config, tree};
use clap::Parser as _;
use iroha_core::sumeragi::test_chain::TestChainConfig;
use iroha_model_base::topology::DataSpaceId;

fn request(network_id: NetworkId, source_height: u64) -> ExportRequest {
    ExportRequest {
        schema: REQUEST_SCHEMA.into(),
        network_id,
        source_height,
        source_tx_index: 0,
        source_call: Hash::new(b"source call"),
        target: ContractArtifactId::new(DataSpaceId::UNIVERSAL, Hash::new(b"redeeming contract")),
    }
}

fn write(path: &Path, json: &str) {
    std::fs::write(path, json).unwrap();
}

#[test]
fn the_export_requires_an_exclusive_offline_replay_and_a_new_file() {
    let export = [
        "--axt-issuance-request",
        "/request.json",
        "--axt-issuance-output",
        "/private/issuance.nrt",
    ];
    let parse = |args: &[&str]| {
        crate::Args::try_parse_from(
            ["iroha3d", "--check-replay"]
                .into_iter()
                .chain(args.iter().copied()),
        )
    };
    let parsed = parse(&export).unwrap().startup.axt_issuance;
    assert!(parsed.axt_issuance_request.is_some() && parsed.axt_issuance_output.is_some());
    assert!(crate::Args::try_parse_from(["iroha3d"].into_iter().chain(export)).is_err());
    assert!(parse(&export[..2]).is_err());
    assert!(parse(&export[2..]).is_err());
    for other in [
        &["--check-storage"][..],
        &["--rehearse-taira-keyed-state"],
        &["--export-taira-history", "/other"],
        &[
            "--export-taira-checkpoint",
            "9",
            "--taira-checkpoint-output",
            "/other",
        ],
        &[
            "--export-runtime-checkpoint",
            "2",
            "--runtime-checkpoint-output",
            "/other",
        ],
        &[
            "--fee-evidence-anchor-range",
            "2:3",
            "--fee-evidence-output",
            "/other",
        ],
        &[
            "--world-payout-export-request",
            "/input",
            "--world-payout-export-output",
            "/other",
        ],
        &[
            "--ironwood-context-export-request",
            "/input",
            "--ironwood-context-export-output",
            "/other",
        ],
        &[
            "--runtime-addition-review-request",
            "/input",
            "--runtime-addition-review-output",
            "/other",
        ],
    ] {
        assert!(parse(&[&export, other].concat()).is_err(), "{other:?}");
    }
}

#[test]
fn the_request_is_closed_and_names_a_block_above_genesis() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("request.json");
    let network = NetworkId::from_genesis_hash(iroha_crypto::HashOf::from_untyped_unchecked(
        Hash::new(b"genesis"),
    ));
    let valid = norito::json::to_json(&request(network, 2)).unwrap();
    write(&path, &valid);
    let read = ExportRequest::read(&path).unwrap();
    assert_eq!(
        (read.network_id, read.source_height, read.source_call),
        (network, 2, Hash::new(b"source call"))
    );
    let mut other_schema = request(network, 2);
    other_schema.schema.push('x');
    for refused in [
        valid.replacen('{', "{\"extra\":1,", 1),
        norito::json::to_json(&request(network, 1)).unwrap(),
        norito::json::to_json(&other_schema).unwrap(),
        String::new(),
    ] {
        write(&path, &refused);
        assert!(ExportRequest::read(&path).is_err(), "{refused}");
    }
}

#[test]
fn a_refused_export_writes_no_file() {
    let dir = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(dir.path()).unwrap();
    let parent = PrivateDirectory::open_or_create(root.join("private")).unwrap();
    let options = AxtIssuanceExportArgs {
        axt_issuance_request: Some(root.join("request.json")),
        axt_issuance_output: Some(parent.path().join("issuance.nrt")),
    };
    let config = store_config(&root);
    let network = NetworkId::from_genesis_hash(config.genesis.expected_hash);
    let run = || {
        let request = options.axt_issuance_request.as_deref().unwrap();
        options.run(&config, false, request, None)
    };
    // Neither a missing request nor an empty store reaches publication.
    assert!(run().is_err());
    write(
        &root.join("request.json"),
        &norito::json::to_json(&request(network, 2)).unwrap(),
    );
    let before = tree(&root);
    assert!(run().is_err());
    assert_eq!(tree(&root), before);
}

#[test]
fn only_a_certified_transfer_on_the_replayed_network_is_exported() {
    let (chain, state, mut report, _) =
        replay_certified_fixture(TestChainConfig::new(World::new(), 1_000), 3);
    let network = chain.network_id();
    let refusal = |report: &ReplayCheckReport, request: &ExportRequest| {
        let matched = MatchedReplay {
            state: state.as_ref(),
            report,
            tip_height: chain.height(),
            genesis_hash: chain.genesis().hash(),
        };
        prepare(&matched, request, "issuance.nrt").err().unwrap()
    };
    // These blocks hold no transaction, so no call can match.
    let absent = refusal(&report, &request(network, 2));
    assert!(absent.contains("source cannot be read"), "{absent}");
    refusal(&report, &request(network, chain.height() + 1));
    let foreign = NetworkId::from_genesis_hash(iroha_crypto::HashOf::from_untyped_unchecked(
        Hash::new(b"another network"),
    ));
    let error = refusal(&report, &request(foreign, 2));
    assert!(error.contains("another network"), "{error}");
    report.replayed_to -= 1;
    let error = refusal(&report, &request(network, 2));
    assert!(
        error.contains("complete nonempty matched replay"),
        "{error}"
    );
}

#[test]
fn an_existing_file_is_never_replaced() {
    let dir = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(dir.path()).unwrap();
    let parent = PrivateDirectory::open_or_create(root.join("private")).unwrap();
    let prepared = |bytes: &[u8]| Prepared {
        bytes: bytes.to_vec(),
        report: ExportReport {
            schema: EXPORT_SCHEMA,
            network_id: String::new(),
            source_height: 2,
            source_block_hash: String::new(),
            source_tx_index: 0,
            source_call: String::new(),
            asset_dataspace_id: 0,
            asset_definition: String::new(),
            transfers: Vec::new(),
            target_dataspace_id: 0,
            target_code_hash: String::new(),
            issuer: String::new(),
            issuer_public_key: String::new(),
            observed_height: 2,
            observed_slot: 0,
            slot_length_ms: 1,
            next_handle_counter: 1,
            file: "issuance.nrt".into(),
            size: 0,
            sha256: String::new(),
        },
    };
    prepared(b"first").publish(&parent).unwrap();
    assert!(prepared(b"other").publish(&parent).is_err());
    assert_eq!(
        std::fs::read(parent.path().join("issuance.nrt")).unwrap(),
        b"first"
    );
}
