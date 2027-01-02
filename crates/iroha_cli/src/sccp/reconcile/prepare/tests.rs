//! Offline tests for unsigned recovery instructions and proof file preimages.

use super::*;
use clap::Parser as _;
use iroha::data_model::sccp::{
    deployment::{SccpCommitteePinV1, SccpDeploymentV1, SccpEvmDeploymentV1},
    native::SccpQuarantineV1,
    reconciliation::SccpReconciliationRatioV1,
};
use iroha_sccp::{
    api::{SccpCertificateV1, SccpForgeryHoldViewV1},
    ethereum_source::EthereumNativeMptProofV1,
    light_client::ethereum::{
        EthereumAncestryV1, EthereumLogRefV1, EthereumSourceProofV1, EthereumStoredCheckpointRefV1,
    },
};

const NETWORK: SccpNetworkV1 = SccpNetworkV1::EthereumMainnet;

#[test]
fn unsigned_recovery_requires_route_cut_and_explicit_inputs() {
    #[derive(clap::Parser, Debug)]
    struct Cli {
        #[command(subcommand)]
        command: Command,
    }
    let public = iroha_crypto::KeyPair::from_seed(vec![1; 32], iroha_crypto::Algorithm::Ed25519)
        .public_key()
        .to_string();
    let hash = iroha_crypto::Hash::new(b"recovery cut").to_string();
    let origin = [
        "--signed-genesis",
        "genesis.nrt",
        "--genesis-manifest",
        "genesis.json",
        "--genesis-public-key",
        &public,
        "--genesis-hash",
        &hash,
        "--at-height",
        "2",
        "--world-snapshot",
        "world.nrt",
        "--world-schema-hash",
        &hash,
    ];
    for (name, inputs, expected_type) in [
        (
            "prove-rotation",
            vec!["--proof", "proof.nrt", "--handoff", "rotation.json"],
            "ProveSccpRotationV1",
        ),
        (
            "fund",
            vec!["--amount", "0.000000001"],
            "FundSccpReconciliationV1",
        ),
    ] {
        let help = Cli::try_parse_from(["reconcile", name, "--help"]).unwrap_err();
        assert_eq!(help.kind(), clap::error::ErrorKind::DisplayHelp);
        let text = help.to_string();
        for option in [
            expected_type,
            "--world-snapshot",
            "--cut-config",
            "--network",
            "--revision",
            "--emit-instructions",
            inputs[0],
        ] {
            assert!(text.contains(option), "{text}");
        }
        let mut args = vec![
            "reconcile",
            name,
            "--network",
            "ethereum-mainnet",
            "--revision",
            "2",
        ];
        assert!(Cli::try_parse_from(args.iter().chain(&inputs)).is_err());
        args.extend(origin);
        assert!(Cli::try_parse_from(&args).is_err());
        args.extend(inputs);
        let parsed = Cli::try_parse_from(&args).unwrap();
        match parsed.command {
            Command::Fund(fund) => assert_eq!(taira_units(&fund.amount).unwrap(), 1),
            Command::ProveRotation(proof) => assert_eq!(proof.route.network, NETWORK),
            _ => panic!("wrong recovery command"),
        }
        // Without a saved cut the command reads the newest one itself.
        let saved = args.iter().position(|word| *word == "--at-height").unwrap();
        let mut own = args.clone();
        own.drain(saved..saved + 4);
        assert!(Cli::try_parse_from(&own).is_ok());
        args[5] = "0";
        assert!(Cli::try_parse_from(&args).is_err());
        args[5] = "2";
        args[3] = "sora-taira";
        assert!(Cli::try_parse_from(&args).is_err());
    }
}

#[test]
fn scoped_hold_discovery_rejects_substitutions_and_extra_rows() {
    let row = SccpForgeryHoldRevisionV1 {
        network: NETWORK,
        revision: 1,
        forgery_floor: 1,
        held: true,
        quarantine: None,
        reconciliation: None,
        pending_refunds: None,
        risk: None,
    };
    let mut view = SccpForgeryHoldViewV1 {
        max_generation: Some(1),
        revisions: vec![row],
        next: None,
    };
    assert_eq!(select_hold_row(&view, NETWORK, 1).unwrap(), row);
    assert!(select_hold_row(&view, NETWORK, 2).is_err());
    assert!(select_hold_row(&view, SccpNetworkV1::BscMainnet, 1).is_err());
    view.revisions.push(row);
    assert!(select_hold_row(&view, NETWORK, 1).is_err());
    view.revisions.clear();
    assert!(select_hold_row(&view, NETWORK, 1).is_err());
}

#[test]
fn funding_quotes_bind_every_guard_and_refuse_uncovered_amount_overflow() {
    let mut revision = SccpRouteRevisionV1::staged(
        3,
        SccpDeploymentV1::Evm(SccpEvmDeploymentV1 {
            address: [1; 20],
            runtime_code_hash: [2; 32],
        }),
        SccpCommitteePinV1 {
            generation: 1,
            committee_root: [3; 32],
            start_height: 1,
            until_ms: 2_000,
        },
        20,
        1,
    );
    revision.activation = SccpRouteActivationV1::InboundOnly;
    revision.liability = 12;
    let mut window = SccpReconciliationStateV1 {
        opened_at_ms: 110,
        closes_at_ms: 200,
        forged_supply: 3,
        rho: None,
        settled_face: 0,
    };
    let quote = |r: &SccpRouteRevisionV1, w: &SccpReconciliationStateV1, decimal: &str| {
        funding_quote(NETWORK, r, w, 5, 12, decimal.parse().unwrap())
    };
    assert!(quote(&revision, &window, "0.000000005").is_err());
    revision.quarantine = Some(SccpQuarantineV1 {
        certificate_id: [5; 32],
        since_height: 100,
    });
    let instruction = quote(&revision, &window, "0.000000005").unwrap();
    assert_eq!(instruction.quarantine_certificate_id, [5; 32]);
    assert_eq!(instruction.opened_at_ms, 110);
    assert_eq!(instruction.expected_liability, 12);
    assert_eq!(instruction.revision, 3);
    assert_eq!(instruction.network, NETWORK);
    assert_eq!(taira_units(&instruction.amount).unwrap(), 5);
    let mut context = crate::tests::test_context(crate::CliOutputFormat::Json);
    print_unsigned(&mut context, instruction.clone()).unwrap();
    let printed: FundSccpReconciliationV1 = norito::json::from_slice(&context.write).unwrap();
    assert_eq!(printed, instruction);
    context.input_instructions = true;
    assert!(print_unsigned(&mut context, instruction).is_err());
    for decimal in ["0", "0.0000000001", "0.000000006"] {
        assert!(quote(&revision, &window, decimal).is_err());
    }
    revision.max_wrapped_supply = 16;
    assert!(quote(&revision, &window, "0.000000005").is_err());
    revision.max_wrapped_supply = 20;
    window.forged_supply = u128::MAX;
    assert!(quote(&revision, &window, "0.000000001").is_err());
    window.forged_supply = 3;
    window.rho = Some(SccpReconciliationRatioV1 {
        backing: 7,
        denominator: 12,
    });
    assert!(quote(&revision, &window, "0.000000001").is_err());
    window.rho = None;
    revision.activation = SccpRouteActivationV1::Paused;
    assert!(quote(&revision, &window, "0.000000001").is_err());
}

#[test]
fn rotation_frame_requires_exact_network_selector_and_checkpoint_predecessor() {
    let file = tempfile::NamedTempFile::new().unwrap();
    let proof = |event| {
        SccpSourceProofV1::Ethereum(EthereumSourceProofV1 {
            anchor: EthereumProofAnchorV1::StoredCheckpoint(EthereumStoredCheckpointRefV1 {
                source_height: 42,
            }),
            ancestry: EthereumAncestryV1::SameBlock,
            event_header: vec![0xc0],
            transaction_index: 3,
            receipt_proof: EthereumNativeMptProofV1 {
                nodes: vec![vec![1, 2, 3]],
            },
            event,
        })
        .to_frame()
        .unwrap()
    };
    let frame = proof(EthereumEventSelectorV1::Rotation(EthereumLogRefV1 {
        log_index: 1,
    }));
    std::fs::write(file.path(), &frame).unwrap();
    let (bytes, height) = read_rotation_proof(file.path(), NETWORK).unwrap();
    assert_eq!(bytes.as_bytes(), frame.as_slice());
    assert_eq!(height, Some(42));
    assert!(read_rotation_proof(file.path(), SccpNetworkV1::BscMainnet).is_err());
    for other in [
        proof(EthereumEventSelectorV1::Finalized(EthereumLogRefV1 {
            log_index: 1,
        })),
        proof(EthereumEventSelectorV1::Rotation(EthereumLogRefV1 {
            log_index: 0,
        })),
        [frame.as_slice(), &[0]].concat(),
    ] {
        std::fs::write(file.path(), other).unwrap();
        assert!(read_rotation_proof(file.path(), NETWORK).is_err());
    }
    file.as_file()
        .set_len((SCCP_SOURCE_PROOF_MAX_BYTES_V1 + 1) as u64)
        .unwrap();
    assert!(read_rotation_proof(file.path(), NETWORK).is_err());
}

#[test]
fn a_solana_rotation_frame_carries_the_rotation_event() {
    use iroha_sccp::test_support::solana::SyntheticSolanaClusterV1;
    let file = tempfile::NamedTempFile::new().unwrap();
    let cluster = SyntheticSolanaClusterV1::new(&[40, 30, 20, 10]);
    let network = SccpNetworkV1::SolanaTestnet;
    for (kind, accepted) in [(4, true), (1, false), (5, false)] {
        let witness = cluster.witness([7; 32], [&[kind][..], &[1; 120]].concat());
        let proof = cluster.event_proof(482_639_834, 1_798_700_060_000, &witness);
        let frame = SccpSourceProofV1::SolanaTestnet(proof).to_frame().unwrap();
        std::fs::write(file.path(), &frame).unwrap();
        let read = read_rotation_proof(file.path(), network);
        assert_eq!(read.is_ok(), accepted, "event {kind}");
        if let Ok((bytes, height)) = read {
            assert_eq!(bytes.as_bytes(), frame.as_slice());
            assert_eq!(height, None, "the proof brings its own certificate");
        }
        assert!(read_rotation_proof(file.path(), NETWORK).is_err());
    }
}

#[test]
fn signed_handoff_requires_the_exact_original_anchor_and_successor() {
    use norito::json::Value;
    fn bytes<const N: usize>(v: &Value) -> [u8; N] {
        hex::decode(v.as_str().unwrap().strip_prefix("0x").unwrap())
            .unwrap()
            .try_into()
            .unwrap()
    }
    let fixture: Value = norito::json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/sccp/evm_calldata_v1.json"
    )))
    .unwrap();
    let s = &fixture["scenario"];
    let cert = &s["certificate_150_rotation"];
    let rotation = SccpRotationV1 {
        certificate: SccpCertificateV1 {
            height: 150,
            header: bytes(&cert["header"]),
            qc: bytes(&cert["qc"]),
            aggregate_signature: bytes(&cert["aggregate_signature"]),
            committee: cert["committee"]
                .as_array()
                .unwrap()
                .iter()
                .map(bytes)
                .collect(),
        },
        next_committee: s["committee_g8"]
            .as_array()
            .unwrap()
            .iter()
            .map(bytes)
            .collect(),
    };
    let encoded = norito::json::to_vec(&rotation).unwrap();
    assert!(encoded.len() <= MAX_HANDOFF_JSON);
    let rotation: SccpRotationV1 = norito::json::from_slice(&encoded).unwrap();
    let network = bytes(&s["taira_network_id"]);
    let instance = bytes(&s["consensus_instance"]);
    let x = SccpFinalityHeaderV1::parse(&rotation.certificate.header).unwrap();
    let qc = QcFixedV1::parse(&rotation.certificate.qc).unwrap();
    let mut anchor = SccpAnchorV1 {
        core_hash: qc.block_hash,
        result: outer_result(&x, &qc.result_body).0,
    };
    let (_, body) = check_handoff(&rotation, &network, &instance, &anchor).unwrap();
    assert_eq!(body, qc.result_body);
    // A valid signature is insufficient when discovery gives a stale or
    // conflicting decision, or changes the requested generation interval.
    let page = std::slice::from_ref(&rotation);
    let retained = |height| {
        assert_eq!(height, 150);
        Ok(anchor)
    };
    verify_page(page, 7..8, &network, &instance, retained).unwrap();
    assert!(verify_page(page, 8..9, &network, &instance, retained).is_err());
    assert!(verify_page(page, 7..9, &network, &instance, retained).is_err());
    assert!(verify_page(&[], 7..8, &network, &instance, retained).is_err());
    assert!(verify_page(page, 7..8, &network, &instance, |_| Err(eyre!("missing"))).is_err());
    let mut repeated = [rotation.clone(), rotation.clone()];
    for height in [150, 149] {
        repeated[1].certificate.height = height;
        let err = verify_page(&repeated, 7..9, &network, &instance, retained).unwrap_err();
        assert!(err.to_string().contains("non-increasing"), "{err}");
    }
    for field in 0..2 {
        let mut conflict = anchor;
        if field == 0 {
            conflict.core_hash[0] ^= 1;
        } else {
            conflict.result[0] ^= 1;
        }
        assert!(verify_page(page, 7..8, &network, &instance, |_| Ok(conflict)).is_err());
    }
    stale_rotation_page(&rotation);

    let mut staged = SccpRouteRevisionV1::staged(
        1,
        SccpDeploymentV1::Evm(SccpEvmDeploymentV1 {
            address: [1; 20],
            runtime_code_hash: [2; 32],
        }),
        SccpCommitteePinV1 {
            generation: x.generation(),
            committee_root: x.committee_root(),
            start_height: x.height(),
            until_ms: x.timestamp_ms() + 1,
        },
        10,
        x.height(),
    );
    assert!(staged.forgery_held(Some(x.generation())));
    assert_eq!(
        check_progress(&staged, None, &x).unwrap(),
        staged.initial_committee
    );
    let proven = Some(SccpCommitteePinV1 {
        generation: x.generation() + 1,
        committee_root: x.next_committee_root(),
        start_height: x.height() + 1,
        until_ms: x.timestamp_ms() + x.validity_ms(),
    });
    assert!(check_progress(&staged, proven, &x).is_err());
    staged.forgery_floor = x.generation() + 2;
    assert!(check_progress(&staged, None, &x).is_err());
    staged.forgery_floor = x.generation() + 1;
    check_progress(&staged, None, &x).expect("replacement reauthenticates the reviewed pin");
    assert!(check_progress(&staged, proven, &x).is_err());
    staged.destination_frozen = true;
    assert!(check_progress(&staged, None, &x).is_err());
    staged.destination_frozen = false;
    staged.activation = SccpRouteActivationV1::Retired;
    assert!(check_progress(&staged, None, &x).is_err());
    assert!(check_handoff(&rotation, &[0; 32], &instance, &anchor).is_err());
    let mut different = rotation.clone();
    different.next_committee.swap(0, 1);
    assert!(check_handoff(&different, &network, &instance, &anchor).is_err());
    let mut bad = rotation.clone();
    bad.certificate.aggregate_signature[0] ^= 1;
    assert!(check_handoff(&bad, &network, &instance, &anchor).is_err());
    anchor.result[0] ^= 1;
    assert!(check_handoff(&rotation, &network, &instance, &anchor).is_err());
}

fn stale_rotation_page(rotation: &SccpRotationV1) {
    use iroha::data_model::{
        sumeragi_finality::WorldStateSnapshotV1, testing::native_finality::NativeFinalityFixture,
    };
    use iroha::http::{HttpTransport, Response, TransportFuture, TransportRequest};

    #[derive(Debug)]
    struct Page(Vec<u8>);
    impl HttpTransport for Page {
        fn send_blocking(&self, req: TransportRequest) -> Result<Response<Vec<u8>>> {
            assert_eq!(req.url.path(), "/v1/sccp/committees/rotations");
            assert_eq!(req.url.query(), Some("after_generation=7&limit=1"));
            Ok(Response::builder()
                .status(200)
                .header("content-type", "application/json")
                .body(self.0.clone())?)
        }
        fn send(&self, req: TransportRequest) -> TransportFuture<'_> {
            Box::pin(async move { self.send_blocking(req) })
        }
    }
    let client = BlockingClient::with_http_transport(
        crate::fallback_config(),
        std::sync::Arc::new(Page(norito::json::to_vec(&vec![rotation.clone()]).unwrap())),
    )
    .unwrap();
    let snapshot = WorldStateSnapshotV1 {
        schema_hash: iroha_crypto::Hash::new(b"stale catch-up cut"),
        entries: Vec::new(),
    };
    let mut native = NativeFinalityFixture::start("sccp-rotation-page");
    let block = native.block_with_submitted_work(native.next_header());
    let proof = native.certify_with_world_root(block, snapshot.root().unwrap());
    let original = origin::test_cut(&native, &snapshot, &proof);
    for (from, target) in [(0, 1), (7, 7), (8, 7), (1, 18)] {
        assert!(rotation_page(&client, &original, from, target).is_err());
    }
    let err = rotation_page(&client, &original, 7, 8).unwrap_err();
    assert!(
        err.to_string().contains("newer than the selected cut"),
        "{err}"
    );
}
