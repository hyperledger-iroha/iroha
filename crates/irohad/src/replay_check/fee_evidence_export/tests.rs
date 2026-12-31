//! The trust source and evidence source each replay the original signed blocks independently.

use super::*;
use crate::replay_check::tests::{replay_certified_fixture, store_config, tree};
use clap::Parser as _;
use iroha_core::{
    query::native_receipts::{fee_evidence_window_proof, fee_evidence_window_proof_bounded},
    sumeragi::certified_chain::AdoptedTairaStore,
    sumeragi::test_chain::{CertifiedTestChain, TestChainConfig},
};
use iroha_data_model::fee_evidence::{FeeEvidenceChainVerifierV1, FeeEvidenceWindowProofV1};

use iroha_data_model::sumeragi_finality::{SumeragiFinalityVerifier, pq::TAIRA_CHAIN_ID_V1};

/// Sorted names of the direct children, including directories.
fn entries(directory: &Path) -> Vec<String> {
    let mut names = std::fs::read_dir(directory)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect::<Vec<_>>();
    names.sort();
    names
}

#[test]
fn independent_anchor_and_window_require_exclusive_complete_replay_arguments() {
    let digest = "ab".repeat(32);
    let anchor = [
        "--fee-evidence-anchor-range",
        "2:3",
        "--fee-evidence-output",
        "/out",
    ];
    let window = [
        "--fee-evidence-anchor",
        "/anchor",
        "--fee-evidence-anchor-sha256",
        &digest,
        "--fee-evidence-output",
        "/out",
    ];
    let parse = |args: &[&str]| {
        crate::Args::try_parse_from(
            ["iroha3d", "--check-replay"]
                .into_iter()
                .chain(args.iter().copied()),
        )
    };
    assert!(parse(&anchor).is_ok());
    assert!(parse(&window).is_ok());
    assert!(crate::Args::try_parse_from(["iroha3d"].into_iter().chain(anchor)).is_err());
    for incomplete in [
        &anchor[..2],
        &anchor[2..],
        &window[..4],
        &window[2..],
        &[&window[..2], &window[4..]].concat(),
    ] {
        assert!(parse(incomplete).is_err());
    }
    for extra in [
        &window[..4],
        &["--check-storage"],
        &["--rehearse-taira-keyed-state"],
        &[
            "--export-runtime-checkpoint",
            "2",
            "--runtime-checkpoint-output",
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
    ] {
        assert!(parse(&[&anchor[..], extra].concat()).is_err());
    }
    for bad in [
        "1:2",
        "2:2",
        "3:2",
        "02:3",
        "2:03",
        "2:3:4",
        "2:18446744073709551616",
    ] {
        assert!(range(bad).is_err(), "{bad}");
    }
    // One anchor can span more blocks than one window proof.
    for (input, expected) in [("2:3", (2, 3)), ("2:65538", (2, 65538))] {
        assert_eq!(range(input).unwrap(), expected);
    }
    for bad in ["ab", &"AB".repeat(32), &"gg".repeat(32)] {
        assert!(pin(bad).is_err());
    }
}

#[test]
fn empty_store_never_publishes_an_anchor() {
    let dir = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(dir.path()).unwrap();
    let parent = iroha_fs::PrivateDirectory::open_or_create(root.join("private")).unwrap();
    let output = parent.path().join("empty");
    let options = Options {
        fee_evidence_anchor_range: Some((2, 3)),
        ..Options::default()
    };
    let before = tree(&root);
    assert!(
        options
            .run(&store_config(&root), false, &output, None)
            .is_err()
    );
    assert!(!output.exists());
    assert_eq!(tree(&root), before);
}

#[test]
fn separate_replays_export_exact_pinned_canonical_window_and_refuse_changes() {
    let (chain, trusted, report, _) =
        replay_certified_fixture(TestChainConfig::new(World::new(), 1_000), 4);
    let original = tree(&chain.kura().store_root());
    let source = MatchedReplay {
        state: trusted.as_ref(),
        report: &report,
        tip_height: chain.height(),
        genesis_hash: chain.genesis().hash(),
    };
    let dir = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(dir.path()).unwrap();
    let parent = iroha_fs::PrivateDirectory::open_or_create(root.join("private")).unwrap();
    let output = parent.path().join("anchor");
    let mut options = Options {
        fee_evidence_anchor_range: Some((2, 5)),
        ..Options::default()
    };
    let private = tree(&root);
    assert!(options.export(&source, &parent, &output).is_err());
    assert_eq!(tree(&root), private);
    assert!(entries(parent.path()).is_empty());
    options.fee_evidence_anchor_range = Some((2, 3));
    let manifest = options.export(&source, &parent, &output).unwrap();
    let published = tree(&root);
    assert!(
        options.export(&source, &parent, &output).is_err(),
        "must never overwrite"
    );
    assert_eq!(tree(&root), published);
    let file = output.join("trust-anchor.nrt");
    let bytes = std::fs::read(&file).unwrap();
    let anchor: FeeEvidenceTrustAnchorV1 = norito::decode_canonical(&bytes).unwrap();
    assert_eq!(anchor.network_id, chain.network_id());
    assert_eq!(anchor.opening_block_hash(), chain.committed(2).block_hash());
    assert_eq!(anchor.closing_block_hash, chain.committed(3).block_hash());
    let digest = iroha_crypto::sha256(&bytes);
    assert_eq!(
        manifest
            .get("file")
            .unwrap()
            .get("sha256")
            .unwrap()
            .as_str()
            .unwrap(),
        hex::encode(digest)
    );

    // Independently execute the same signed history in a pristine second State.
    let mut config = TestChainConfig::new(World::new(), 1_000);
    config.clock_bootstrap_in_genesis = true;
    let destination = CertifiedTestChain::prepare(config).unwrap();
    for height in 1..=chain.height() {
        destination
            .kura
            .store_block(chain.committed(height).block().clone())
            .unwrap();
    }
    let replay = replay_check::check_replay(
        ReplayCheckInputs {
            state: Arc::clone(&destination.state),
            source_lanes: chain.kura().store_root().join("lanes"),
            genesis_account: chain.genesis_account().clone(),
            consensus_mode: iroha_data_model::parameter::system::ConsensusMode::Permissioned,
        },
        &mut |_, _| {},
    )
    .unwrap();
    let peer = MatchedReplay {
        state: destination.state.as_ref(),
        report: &replay,
        ..source
    };
    let mut options = Options {
        fee_evidence_anchor: Some(file),
        fee_evidence_anchor_sha256: Some([0; 32]),
        ..Options::default()
    };
    let output = parent.path().join("window");
    assert!(
        options
            .export(&peer, &parent, &output)
            .unwrap_err()
            .contains("SHA-256 mismatch")
    );
    options.fee_evidence_anchor_sha256 = Some(digest);
    let manifest = options.export(&peer, &parent, &output).unwrap();
    assert!(
        manifest
            .get("continuation")
            .unwrap()
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        manifest
            .get("supplied_anchor_sha256")
            .unwrap()
            .as_str()
            .unwrap(),
        hex::encode(digest)
    );
    let bytes = std::fs::read(output.join("proof.nrt")).unwrap();
    assert_eq!(
        manifest
            .get("file")
            .unwrap()
            .get("sha256")
            .unwrap()
            .as_str()
            .unwrap(),
        hex::encode(iroha_crypto::sha256(&bytes))
    );
    let proof: FeeEvidenceWindowProofV1 = norito::decode_canonical(&bytes).unwrap();
    proof.verify(&anchor).unwrap();
    assert_eq!(proof.blocks.len(), 2);
    assert!(
        proof
            .blocks
            .iter()
            .all(|block| block.evidence.records.is_empty() && block.registry.is_none())
    );
    let view = peer.state.view();
    assert_eq!(
        fee_evidence_window_proof_bounded(&view, &anchor, bytes.len()).unwrap(),
        proof
    );
    for maximum in [0, 1, bytes.len() - 1] {
        assert!(fee_evidence_window_proof_bounded(&view, &anchor, maximum).is_err());
    }
    let mut wrong = anchor;
    wrong.closing_block_hash = chain.committed(4).block_hash();
    assert!(fee_evidence_window_proof(&view, &wrong).is_err());
    assert_eq!(tree(&chain.kura().store_root()), original);
}

#[test]
fn one_replay_exports_consecutive_windows_of_one_anchor_in_order() {
    let (chain, state, report, _) =
        replay_certified_fixture(TestChainConfig::new(World::new(), 1_000), 6);
    let source = MatchedReplay {
        state: state.as_ref(),
        report: &report,
        tip_height: chain.height(),
        genesis_hash: chain.genesis().hash(),
    };
    let dir = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(dir.path()).unwrap();
    let parent = iroha_fs::PrivateDirectory::open_or_create(root.join("private")).unwrap();
    let options = Options {
        fee_evidence_anchor_range: Some((2, 6)),
        ..Options::default()
    };
    let trusted = parent.path().join("anchor");
    options.export(&source, &parent, &trusted).unwrap();
    let file = trusted.join("trust-anchor.nrt");
    let bytes = std::fs::read(&file).unwrap();
    let anchor: FeeEvidenceTrustAnchorV1 = norito::decode_canonical(&bytes).unwrap();
    let options = Options {
        fee_evidence_anchor: Some(file),
        fee_evidence_anchor_sha256: Some(iroha_crypto::sha256(&bytes)),
        ..Options::default()
    };
    let single = fee_evidence_window_proof(&state.view(), &anchor).unwrap();
    assert_eq!(single.blocks.len(), 5);

    // A limit that no pair of blocks fits publishes nothing.
    let output = parent.path().join("windows");
    let private = tree(&root);
    assert!(
        options
            .export_bounded(&source, &parent, &output, 1)
            .is_err()
    );
    assert_eq!(tree(&root), private);
    assert_eq!(entries(parent.path()), ["anchor"]);

    // One byte below the complete frame needs a second window from the same replay.
    let maximum = norito::canonical_frame_len(&single).unwrap() - 1;
    let manifest = options
        .export_bounded(&source, &parent, &output, maximum)
        .unwrap();
    let continuation = manifest.get("continuation").unwrap().as_array().unwrap();
    let mut verifier = FeeEvidenceChainVerifierV1::new(&anchor).unwrap();
    let mut names = Vec::new();
    let mut heights = Vec::new();
    for descriptor in std::iter::once(manifest.get("file").unwrap()).chain(continuation) {
        let text = |key: &str| descriptor.get(key).unwrap().as_str().unwrap();
        let bytes = std::fs::read(output.join(text("name"))).unwrap();
        assert!(bytes.len() <= maximum);
        assert_eq!(text("size"), bytes.len().to_string());
        assert_eq!(text("sha256"), hex::encode(iroha_crypto::sha256(&bytes)));
        let window: FeeEvidenceWindowProofV1 = norito::decode_canonical(&bytes).unwrap();
        verifier.verify_window(&window, |_, _| Ok(())).unwrap();
        names.push(text("name").to_owned());
        heights.push(
            window
                .blocks
                .iter()
                .map(|block| block.finality.height())
                .collect::<Vec<_>>(),
        );
    }
    verifier.finish().unwrap();
    assert_eq!(names, ["proof.nrt", "proof-2.nrt"]);
    assert_eq!(heights, [vec![2_u64, 3, 4, 5], vec![5, 6]]);
    assert_eq!(
        entries(&output),
        ["manifest.json", "proof-2.nrt", "proof.nrt"]
    );
}

/// The original Taira network has no decodable genesis, so its opening checkpoint starts at the
/// audited archive. The adopted State stands in for a matched replay. It executed no block, so
/// this test ends at the anchor and exports no fee window.
#[test]
fn the_original_taira_network_opens_its_anchor_above_the_archive() {
    // The debug fixture retains the adopted store through anchor export and proof verification.
    std::thread::Builder::new()
        .name("taira-fee-anchor".into())
        .stack_size(32 * 1024 * 1024)
        .spawn(check_original_taira_anchor)
        .expect("spawn Taira fee anchor fixture")
        .join()
        .unwrap_or_else(|failure| std::panic::resume_unwind(failure));
}

fn check_original_taira_anchor() {
    let store = AdoptedTairaStore::new(3, 3);
    store.use_fixture_committee_for_checkpoints();
    let cut = store.last_archived();
    let report = ReplayCheckReport {
        start: ReplayCheckStart::Snapshot(cut + 1),
        replayed_to: cut + 3,
        outcome: ReplayCheckOutcome::Matched,
    };
    let source = MatchedReplay {
        state: store.state().as_ref(),
        report: &report,
        tip_height: cut + 3,
        genesis_hash: store.hash(1),
    };
    let dir = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(dir.path()).unwrap();
    let parent = iroha_fs::PrivateDirectory::open_or_create(root.join("private")).unwrap();
    let export = |opening: u64, closing: u64| {
        Options {
            fee_evidence_anchor_range: Some((opening, closing)),
            ..Options::default()
        }
        .export(
            &source,
            &parent,
            &parent.path().join(format!("anchor-{opening}")),
        )
    };
    export(cut + 1, cut + 3).unwrap();
    let bytes = std::fs::read(
        parent
            .path()
            .join(format!("anchor-{}/trust-anchor.nrt", cut + 1)),
    )
    .unwrap();
    let anchor: FeeEvidenceTrustAnchorV1 = norito::decode_canonical(&bytes).unwrap();
    assert_eq!(anchor.network_id.as_genesis_hash(), &store.hash(1));
    assert_eq!(anchor.opening_height(), cut + 1);
    assert_eq!(anchor.opening_block_hash(), store.hash(cut + 1));
    assert_eq!(anchor.closing_block_hash, store.hash(cut + 3));
    let (mut verifier, _) = SumeragiFinalityVerifier::from_trusted_checkpoint_at_boundary(
        &anchor.opening_checkpoint,
        &anchor.network_id,
        TAIRA_CHAIN_ID_V1,
        store.kura().taira_encoding_boundary(),
    )
    .unwrap();
    let view = store.state().view();
    for height in cut + 2..=cut + 3 {
        verifier
            .verify(&build_proof(&view, height).unwrap())
            .unwrap();
    }
    // An archived block opens no window.
    for opening in 2..=cut {
        let error = export(opening, cut + 2).err().unwrap();
        assert!(error.contains("is not above"), "{error}");
    }
}
