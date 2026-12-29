use super::*;
fn empty_taira_state() -> CoreState {
    CoreState::new_with_chain_for_testing(
        iroha_core::state::World::default(),
        iroha_core::kura::Kura::blank_kura_for_testing(),
        iroha_core::query::store::LiveQueryStore::start_test(),
        iroha_sccp::SCCP_TAIRA_FINALITY_CHAIN_ID_V1.parse().unwrap(),
    )
}
fn conversion_message(error: &Error) -> Option<&str> {
    match error {
        Error::Query(iroha_data_model::ValidationFail::QueryFailed(
            iroha_data_model::query::error::QueryExecutionFail::Conversion(message),
        )) => Some(message),
        _ => None,
    }
}
#[cfg(feature = "app_api")]
#[tokio::test(flavor = "current_thread")]
async fn sccp_submit_worker_does_not_block_runtime_or_release_on_cancellation() {
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };
    let (started_tx, started_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let physically_finished = Arc::new(AtomicBool::new(false));
    let worker_finished = Arc::clone(&physically_finished);
    let task = tokio::spawn(run_sccp_submit_blocking(
        "adversarial SCCP worker failed",
        move || {
            let _ = started_tx.send(());
            release_rx.recv().unwrap();
            worker_finished.store(true, Ordering::SeqCst);
            Ok(())
        },
    ));
    started_rx.await.unwrap();
    tokio::time::timeout(std::time::Duration::from_millis(100), async {
        for _ in 0..64 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    task.abort();
    tokio::task::yield_now().await;
    assert!(!physically_finished.load(Ordering::SeqCst));
    release_tx.send(()).unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(1), async {
        while !physically_finished.load(Ordering::SeqCst) {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
}
fn indexed_fixture() -> (
    [u8; 32],
    iroha_data_model::bridge::SccpOutboundMessageKeyV1,
    iroha_data_model::bridge::SccpOutboundPendingMessageRecordV1,
) {
    let exact = iroha_sccp::sccp_exact_outbound_test_fixture_v1();
    let message_id = exact.bundle.commitment.message_id;
    let key = iroha_data_model::bridge::SccpOutboundMessageKeyV1::new(
        exact.bundle.commitment.context.lane,
        message_id,
    )
    .unwrap();
    let record = iroha_data_model::bridge::SccpOutboundPendingMessageRecordV1 {
        destination_binding_hash: exact.bundle.commitment.context.destination_binding_hash,
        route_configuration_hash: exact.bundle.commitment.context.route_configuration_hash,
        payload_hash: exact.bundle.commitment.payload_hash,
        payload_bytes: iroha_sccp::canonical_sccp_payload_bytes(&exact.bundle.payload).unwrap(),
        recorded_at_height: 9,
        commitment_index: 0,
    };
    (message_id, key, record)
}
fn signed_empty_archive_boundary_block(
    height: u64,
    previous: Option<&SignedBlock>,
) -> Arc<SignedBlock> {
    let signer = KeyPair::try_random().unwrap();
    let header = BlockHeader::new(
        std::num::NonZeroU64::new(height).unwrap(),
        previous.map(SignedBlock::hash),
        None,
        None,
        height,
        0,
    );
    let signature = iroha_data_model::block::BlockSignature::new(
        0,
        SignatureOf::try_from_hash(signer.private_key(), header.hash()).unwrap(),
    );
    let mut block = SignedBlock::presigned(signature, header, Vec::new());
    block
        .set_transaction_results(Vec::new(), &[], Vec::new())
        .unwrap();
    block
        .signatures()
        .next()
        .unwrap()
        .signature()
        .verify_hash(signer.public_key(), block.hash())
        .unwrap();
    Arc::new(block)
}
fn exact_archived_sccp_state() -> (CoreState, [u8; 32]) {
    exact_archived_sccp_state_with_settlement_spec(Some(NumericSpec::fractional(
        iroha_data_model::bridge::SCCP_V1_XOR_PAYLOAD_AMOUNT_SCALE,
    )))
}
fn exact_archived_sccp_state_with_settlement_spec(
    settlement_spec: Option<NumericSpec>,
) -> (CoreState, [u8; 32]) {
    let fixture = iroha_sccp::sccp_exact_outbound_test_fixture_v1();
    let genesis = signed_empty_archive_boundary_block(1, None);
    let finalized_genesis =
        iroha_sccp::sccp_finalize_taira_block_test_fixture_v1(genesis.as_ref(), None);
    let mut provisional_header = BlockHeader::new(
        std::num::NonZeroU64::new(2).unwrap(),
        Some(genesis.hash()),
        None,
        None,
        2,
        0,
    );
    provisional_header.set_sccp_commitment_root(Some(fixture.bundle.commitment_root));
    let incomplete_header = provisional_header.clone();
    let payload_bytes = iroha_sccp::canonical_sccp_payload_bytes(&fixture.bundle.payload).unwrap();
    let transaction_key = KeyPair::try_random().unwrap();
    let authority = AccountId::new(transaction_key.public_key().clone());
    let transaction = TransactionBuilder::new(
        iroha_sccp::SCCP_TAIRA_FINALITY_CHAIN_ID_V1.parse().unwrap(),
        authority,
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_executable(Executable::IvmProved(IvmProved {
        bytecode: IvmBytecode::from_compiled(vec![0x01, 0x02, 0x03]),
        overlay: vec![InstructionBox::from(
            iroha_data_model::isi::bridge::RecordSccpMessage::new(
                fixture.bundle.commitment.context,
                payload_bytes.clone(),
            ),
        )]
        .into(),
        events_commitment: Hash::new(b"events"),
        gas_policy_commitment: Hash::new(b"gas"),
    }))
    .sign(transaction_key.private_key());
    let entry_hash = transaction.hash_as_entrypoint();
    let block_key = KeyPair::try_random().unwrap();
    let signature = iroha_data_model::block::BlockSignature::new(
        0,
        SignatureOf::try_from_hash(block_key.private_key(), provisional_header.hash()).unwrap(),
    );
    let mut block = SignedBlock::presigned(signature, provisional_header, vec![transaction]);
    block
        .set_transaction_results(
            Vec::new(),
            &[entry_hash],
            vec![TransactionResultInner::Ok(DataTriggerSequence::default())],
        )
        .unwrap();
    assert_ne!(block.header(), incomplete_header);
    let final_signature = iroha_data_model::block::BlockSignature::new(
        0,
        SignatureOf::try_from_hash(block_key.private_key(), block.hash()).unwrap(),
    );
    block
        .replace_signatures([final_signature].into_iter().collect())
        .unwrap();
    block
        .signatures()
        .next()
        .unwrap()
        .signature()
        .verify_hash(block_key.public_key(), block.hash())
        .unwrap();
    let fixture = fixture.with_finalized_block(&block, Some(&finalized_genesis));
    let finality =
        iroha_sccp::decode_taira_bridge_finality_proof(&fixture.bundle.finality_proof).unwrap();
    assert_eq!(block.header(), finality.block_header);
    assert_eq!(block.hash(), finality.finality_artifact.block_hash);
    assert_eq!(
        fixture.request.public_inputs.finality_block_hash,
        <[u8; 32]>::from(Hash::from(block.hash()))
    );
    finality
        .finality_artifact
        .validate_for_header(&block.header())
        .unwrap();
    finality.finality_artifact.verify().unwrap();
    let block = Arc::new(block);
    let tail = signed_empty_archive_boundary_block(3, Some(block.as_ref()));
    let kura =
        Kura::blank_kura_for_testing_with_blocks_in_memory(std::num::NonZeroUsize::new(1).unwrap());
    kura.store_block(Arc::clone(&genesis)).unwrap();
    kura.store_block(Arc::clone(&block)).unwrap();
    kura.store_block(Arc::clone(&tail)).unwrap();
    let _receipt = kura
        .store_v2_finality_artifact(&finality.finality_artifact)
        .unwrap();
    let world = settlement_spec.map_or_else(iroha_core::state::World::default, |spec| {
        let authority = AccountId::new(KeyPair::try_random().unwrap().public_key().clone());
        let definition = iroha_data_model::asset::AssetDefinition::new(
            fixture.route.settlement.asset_definition_id.clone(),
            spec,
        )
        .build(&authority);
        iroha_core::state::World::with(
            std::iter::empty::<iroha_data_model::domain::Domain>(),
            std::iter::empty::<iroha_data_model::account::Account>(),
            [definition],
        )
    });
    let mut state = CoreState::new_with_chain_for_testing(
        world,
        Arc::clone(&kura),
        iroha_core::query::store::LiveQueryStore::start_test(),
        iroha_sccp::SCCP_TAIRA_FINALITY_CHAIN_ID_V1.parse().unwrap(),
    );
    for canonical in [&genesis, &block, &tail] {
        state.push_block_hash_for_testing(canonical.hash());
    }
    let (_, source_identity, trust_anchor) =
        iroha_sccp::sccp_native_ethereum_transfer_inbound_test_fixture_v1();
    assert_eq!(fixture.route.source_identity, source_identity);
    state.set_sccp_registry_for_testing(
        iroha_core::state::ValidatedSccpRegistryV1::try_from_wire(
            iroha_data_model::bridge::SccpRegistryV1 {
                version: 1,
                lanes: vec![iroha_data_model::bridge::SccpGovernedLaneV1 {
                    lane_id: fixture.route.lane_id,
                    native_trust_anchors: vec![trust_anchor],
                    current_native_trust_anchor_hash: Some(trust_anchor.anchor_hash),
                    routes: vec![fixture.route.clone()],
                }],
            },
        )
        .unwrap(),
    );
    let key = iroha_data_model::bridge::SccpOutboundMessageKeyV1 {
        lane: fixture.bundle.commitment.context.lane,
        message_id: fixture.bundle.commitment.message_id,
    };
    state
        .insert_sccp_outbound_message_for_testing(
            key,
            iroha_data_model::bridge::SccpOutboundPendingMessageRecordV1 {
                destination_binding_hash: fixture
                    .bundle
                    .commitment
                    .context
                    .destination_binding_hash,
                route_configuration_hash: fixture
                    .bundle
                    .commitment
                    .context
                    .route_configuration_hash,
                payload_hash: fixture.bundle.commitment.payload_hash,
                payload_bytes,
                recorded_at_height: 2,
                commitment_index: 0,
            },
        )
        .unwrap();
    state
        .transition_sccp_outbound_message_to_terminal_for_testing(
            key,
            iroha_data_model::bridge::SccpOutboundProofRecordV1 {
                payload_hash: fixture.bundle.commitment.payload_hash,
                destination_binding_hash: fixture
                    .bundle
                    .commitment
                    .context
                    .destination_binding_hash,
                route_configuration_hash: fixture
                    .bundle
                    .commitment
                    .context
                    .route_configuration_hash,
                finality_block_hash: <[u8; 32]>::from(Hash::from(
                    finality.finality_artifact.block_hash,
                )),
                destination_proof_commitment: [0xE7; 32],
                finality_height: 2,
                commitment_index: 0,
                accepted_at_height: 3,
            },
        )
        .unwrap();
    let world = state.world_view();
    assert!(world.sccp_outbound_pending_messages().get(&key).is_none());
    let stored_proof = world.sccp_outbound_proofs().get(&key).copied().unwrap();
    assert_eq!(
        stored_proof.finality_block_hash,
        fixture.request.public_inputs.finality_block_hash
    );
    assert_eq!(stored_proof.finality_height, 2);
    assert_eq!(
        world.sccp_outbound_pending_usage(),
        iroha_data_model::bridge::SccpOutboundPendingUsageV1::default()
    );
    drop(world);
    let height = std::num::NonZeroUsize::new(2).unwrap();
    assert_eq!(kura.get_block(height).as_deref(), Some(block.as_ref()));
    let payload_len = kura.advertise_required_replicas_for_bench(height).unwrap();
    assert!(kura.evict_block_bodies_for_bench(payload_len).unwrap() >= payload_len);
    kura.remove_evicted_block_sidecar_for_testing(height)
        .unwrap();
    assert!(kura.get_block(height).is_none());
    assert_eq!(
        kura.get_block(std::num::NonZeroUsize::new(1).unwrap())
            .as_deref(),
        Some(genesis.as_ref())
    );
    assert_eq!(
        kura.get_block(std::num::NonZeroUsize::new(3).unwrap())
            .as_deref(),
        Some(tail.as_ref())
    );
    (state, fixture.bundle.commitment.message_id)
}
#[test]
fn message_id_parser_rejects_malleability_and_zero() {
    let canonical = "ab".repeat(32);
    assert_eq!(parse_sccp_message_id_hex(&canonical).unwrap(), [0xab; 32]);
    for malformed in [
        canonical.to_uppercase(),
        format!("0x{canonical}"),
        format!("0X{canonical}"),
        format!(" {canonical}"),
        format!("{canonical} "),
        "11".repeat(31),
        "00".repeat(32),
        format!("{}g", "11".repeat(31)),
    ] {
        assert!(parse_sccp_message_id_hex(&malformed).is_err());
    }
}
#[test]
fn query_free_surfaces_reject_every_nonempty_query() {
    assert!(reject_sccp_query(None).is_ok());
    assert!(reject_sccp_query(Some("")).is_ok());
    for query in [
        "network_id_hex=00",
        "proof_bytes_hex=00",
        "allow_unready=true",
        "destination=ethereum",
        "?",
    ] {
        let error = reject_sccp_query(Some(query)).unwrap_err();
        assert!(
            conversion_message(&error)
                .is_some_and(|message| message.contains("does not accept query parameters"))
        );
    }
    for valid in [
        None,
        Some(""),
        Some("from=7"),
        Some("limit=50"),
        Some("from=7&limit=50"),
        Some("from=7&after_index=0"),
        Some("from=7&after_index=511&limit=50"),
    ] {
        assert!(validate_sccp_recent_query(valid).is_ok());
    }
    assert_eq!(
        parse_sccp_recent_query(Some("from=7&limit=50"))
            .unwrap()
            .from,
        Some(7)
    );
    assert_eq!(
        parse_sccp_recent_query(Some("from=7&limit=50"))
            .unwrap()
            .limit,
        Some(50)
    );
    assert_eq!(
        parse_sccp_recent_query(Some("from=7&after_index=12"))
            .unwrap()
            .after_index,
        Some(12)
    );
    for invalid in [
        "network_id_hex=00",
        "proof_bytes_hex=00",
        "allow_unready=true",
        "from=1&from=2",
        "limit=1&limit=2",
        "after_index=0",
        "from=1&after_index=0&after_index=1",
        "from=1&&limit=2",
        "f%72om=1",
        "from=1&",
        "from",
        "from=",
        "from=0",
        "from=01",
        "from=+1",
        "from=%31",
        "from=18446744073709551616",
        "limit=0",
        "limit=51",
        "limit=18446744073709551615",
        "from=1&after_index=512",
        "from=1&after_index=01",
        "from=1&after_index=+1",
    ] {
        assert!(validate_sccp_recent_query(Some(invalid)).is_err());
    }
    let oversized = format!("from=1&limit=1{}", "0".repeat(65));
    assert!(parse_sccp_recent_query(Some(&oversized)).is_err());
    let state = empty_taira_state();
    for window in [
        SccpRecentWindowQuery {
            from: Some(0),
            after_index: None,
            limit: Some(1),
        },
        SccpRecentWindowQuery {
            from: Some(1),
            after_index: None,
            limit: Some(0),
        },
        SccpRecentWindowQuery {
            from: Some(1),
            after_index: None,
            limit: Some(51),
        },
        SccpRecentWindowQuery {
            from: None,
            after_index: Some(0),
            limit: Some(1),
        },
    ] {
        assert!(collect_recent_sccp_messages(&state, &window).is_err());
    }
}
#[test]
fn locator_record_validation_rejects_tamper_and_missing_index() {
    let (message_id, key, record) = indexed_fixture();
    let descriptor = record.descriptor();
    assert!(validate_sccp_indexed_outbound_record(message_id, key, descriptor, true).is_ok());
    let wrong_id = [0x12; 32];
    assert!(validate_sccp_indexed_outbound_record(wrong_id, key, descriptor, true).is_err());
    assert!(validate_sccp_indexed_outbound_record(message_id, key, descriptor, false).is_err());
    for hostile in [
        iroha_data_model::bridge::SccpOutboundMessageDescriptorV1 {
            destination_binding_hash: [0; 32],
            ..descriptor
        },
        iroha_data_model::bridge::SccpOutboundMessageDescriptorV1 {
            route_configuration_hash: descriptor.destination_binding_hash,
            ..descriptor
        },
        iroha_data_model::bridge::SccpOutboundMessageDescriptorV1 {
            payload_hash: descriptor.route_configuration_hash,
            ..descriptor
        },
        iroha_data_model::bridge::SccpOutboundMessageDescriptorV1 {
            recorded_at_height: 0,
            ..descriptor
        },
        iroha_data_model::bridge::SccpOutboundMessageDescriptorV1 {
            commitment_index: iroha_data_model::bridge::SCCP_OUTBOUND_MESSAGES_MAX_PER_BLOCK_V1,
            ..descriptor
        },
    ] {
        assert!(validate_sccp_indexed_outbound_record(message_id, key, hostile, true).is_err());
    }
}
#[test]
fn recent_amount_projection_requires_retained_route_and_exact_asset_scale() {
    let (state, message_id) = exact_archived_sccp_state();
    let indexed = sccp_indexed_outbound_record(&state, message_id)
        .unwrap()
        .unwrap();
    let registry = state.sccp_registry_snapshot();
    let route = sccp_historical_route_for_record(registry.as_ref(), &indexed).unwrap();
    let quantity = sccp_quantity_from_atomic_amount(
        77,
        route.settlement.payload_amount_scale,
        NumericSpec::fractional(route.settlement.payload_amount_scale),
    )
    .unwrap();
    assert_eq!(quantity.to_string(), "0.000000077");
    assert!(
        sccp_quantity_from_atomic_amount(
            77,
            route.settlement.payload_amount_scale,
            NumericSpec::fractional(route.settlement.payload_amount_scale - 1),
        )
        .is_err()
    );
    let empty_registry = iroha_core::state::ValidatedSccpRegistryV1::try_from_wire(
        iroha_data_model::bridge::SccpRegistryV1::default(),
    )
    .unwrap();
    assert!(sccp_historical_route_for_record(empty_registry.as_ref(), &indexed).is_err());
    let mut stale = indexed.clone();
    stale.descriptor.route_configuration_hash = [0xA5; 32];
    assert!(sccp_historical_route_for_record(registry.as_ref(), &stale).is_err());
}
#[test]
fn recent_index_seek_and_take_are_bounded_on_large_history() {
    use std::{cell::Cell, collections::BTreeSet};
    const HISTORY: u64 = 50_000;
    const FROM: u64 = 137;
    const LIMIT: usize = 7;
    let lane = iroha_data_model::bridge::SccpLaneIdV1 {
        source: iroha_data_model::bridge::SccpNetworkV1::SoraTaira,
        target: iroha_data_model::bridge::SccpNetworkV1::EthereumSepolia,
    };
    let mut history = BTreeSet::new();
    for height in 1..=HISTORY {
        let mut message_id = [0_u8; 32];
        message_id[..8].copy_from_slice(&height.to_le_bytes());
        assert!(
            history.insert(iroha_data_model::bridge::SccpOutboundMessageIndexKeyV1 {
                recorded_at_height: height,
                commitment_index: 0,
                lane,
                message_id,
            })
        );
    }
    let visited = Cell::new(0_usize);
    let start =
        iroha_data_model::bridge::SccpOutboundMessageIndexKeyV1::range_start_at_or_before(FROM);
    let selected = take_bounded_recent_sccp_index_keys(
        history.range(start..).map(|entry| {
            visited.set(visited.get() + 1);
            *entry
        }),
        LIMIT,
    );
    assert_eq!(visited.get(), LIMIT);
    assert_eq!(
        selected
            .iter()
            .map(|entry| entry.recorded_at_height)
            .collect::<Vec<_>>(),
        (FROM - u64::try_from(LIMIT).unwrap() + 1..=FROM)
            .rev()
            .collect::<Vec<_>>()
    );
    assert!(
        selected
            .iter()
            .all(|entry| entry.recorded_at_height <= FROM)
    );
}
#[test]
fn recent_compound_cursor_pages_all_512_same_height_entries_once() {
    use std::collections::BTreeSet;
    const HEIGHT: u64 = 42;
    const LIMIT: usize = 50;
    let lane = iroha_data_model::bridge::SccpLaneIdV1 {
        source: iroha_data_model::bridge::SccpNetworkV1::SoraTaira,
        target: iroha_data_model::bridge::SccpNetworkV1::EthereumSepolia,
    };
    let mut history = BTreeSet::new();
    for commitment_index in 0..iroha_data_model::bridge::SCCP_OUTBOUND_MESSAGES_MAX_PER_BLOCK_V1 {
        let mut message_id = [0_u8; 32];
        message_id[..4].copy_from_slice(&(commitment_index + 1).to_le_bytes());
        assert!(
            history.insert(iroha_data_model::bridge::SccpOutboundMessageIndexKeyV1 {
                recorded_at_height: HEIGHT,
                commitment_index,
                lane,
                message_id,
            })
        );
    }
    let mut after = None;
    let mut observed = Vec::new();
    let mut pages = 0;
    loop {
        let start = after.map_or_else(
            || {
                iroha_data_model::bridge::SccpOutboundMessageIndexKeyV1::range_start_at_or_before(
                    HEIGHT,
                )
            },
            |index| {
                iroha_data_model::bridge::SccpOutboundMessageIndexKeyV1::range_start_after(
                    HEIGHT, index,
                )
                .unwrap()
            },
        );
        let selected = history
            .range(start..)
            .take(LIMIT + 1)
            .copied()
            .collect::<Vec<_>>();
        let has_more = selected.len() > LIMIT;
        let page = selected.into_iter().take(LIMIT).collect::<Vec<_>>();
        if page.is_empty() {
            break;
        }
        pages += 1;
        observed.extend(page.iter().map(|entry| entry.commitment_index));
        if !has_more {
            break;
        }
        after = page.last().map(|entry| entry.commitment_index);
    }
    assert_eq!(pages, 11);
    assert_eq!(
        observed,
        (0..iroha_data_model::bridge::SCCP_OUTBOUND_MESSAGES_MAX_PER_BLOCK_V1).collect::<Vec<_>>()
    );
}
#[test]
fn recent_projection_rejects_text_recipients_for_binary_destination_families() {
    let context_for = |target| {
        iroha_data_model::bridge::SccpOutboundMessageContextV1::new(
            iroha_data_model::bridge::SccpLaneIdV1 {
                source: iroha_data_model::bridge::SccpNetworkV1::SoraTaira,
                target,
            },
            [0xb1; 32],
            [0xb2; 32],
        )
        .unwrap()
    };
    let projection_for = |target| {
        let recipient = match target {
            iroha_data_model::bridge::SccpNetworkV1::EthereumSepolia => {
                SccpNormalizedCodecValueV1::EvmAddress20 { bytes: [0x91; 20] }
            }
            iroha_data_model::bridge::SccpNetworkV1::TronNile => {
                let mut bytes = [0x92; 21];
                bytes[0] = 0x41;
                SccpNormalizedCodecValueV1::TronAddress21 { bytes }
            }
            iroha_data_model::bridge::SccpNetworkV1::SolanaTestnet => {
                SccpNormalizedCodecValueV1::SolanaPubkey32 { bytes: [0x93; 32] }
            }
            _ => panic!("unsupported fixture target"),
        };
        SccpPayloadProjectionV1::Transfer(iroha_sccp::SccpTransferProjectionV1 {
            version: 1,
            source_domain: iroha_sccp::SCCP_DOMAIN_SORA,
            dest_domain: target.domain_id(),
            nonce: 7,
            route_revision: 1,
            asset_home_domain: iroha_sccp::SCCP_DOMAIN_SORA,
            asset_id: SccpNormalizedCodecValueV1::CanonicalText {
                value: "xor".to_owned(),
            },
            amount: 77,
            sender: SccpNormalizedCodecValueV1::CanonicalText {
                value: "alice".to_owned(),
            },
            recipient,
            route_id: SccpNormalizedCodecValueV1::CanonicalText {
                value: "xor-route".to_owned(),
            },
        })
    };
    for target in [
        iroha_data_model::bridge::SccpNetworkV1::EthereumSepolia,
        iroha_data_model::bridge::SccpNetworkV1::TronNile,
        iroha_data_model::bridge::SccpNetworkV1::SolanaTestnet,
    ] {
        let context = context_for(target);
        let projection = projection_for(target);
        validate_recent_message_projection(&projection, context).unwrap();
        assert_eq!(recent_message_projection_recipient(&projection), None);
        let mut hostile = projection.clone();
        let SccpPayloadProjectionV1::Transfer(transfer) = &mut hostile;
        transfer.recipient = SccpNormalizedCodecValueV1::CanonicalText {
            value: "impossible-recipient".to_owned(),
        };
        assert!(validate_recent_message_projection(&hostile, context).is_err());
        let mut wrong_amount = projection.clone();
        let SccpPayloadProjectionV1::Transfer(transfer) = &mut wrong_amount;
        transfer.amount = 0;
        assert!(validate_recent_message_projection(&wrong_amount, context).is_err());
    }
}
#[test]
fn empty_authoritative_locator_returns_not_found_without_block_scan() {
    let state = empty_taira_state();
    assert!(
        sccp_indexed_outbound_record(&state, [0x77; 32])
            .unwrap()
            .is_none()
    );
    assert!(
        sccp_message_bundle_for_request(&state, [0x77; 32])
            .unwrap()
            .is_none()
    );
    let capabilities = sccp_capabilities_snapshot(&state);
    assert_eq!(capabilities.registry_path, "/v1/sccp/registry");
    assert_eq!(
        capabilities.message_bundle_path,
        "/v1/sccp/proofs/message/{message_id}"
    );
    assert_eq!(
        capabilities.proof_request_path,
        "/v1/sccp/proof-requests/{message_id}"
    );
    assert_eq!(
        capabilities.sora_outbound_material_path,
        "/v1/sccp/routes/{source_profile}/{route_id}/{asset_key}/{revision}/sora-outbound-material"
    );
    assert!(
        sccp_sora_outbound_material_for_route(&state, "solana-testnet", "taira_sol_xor", "xor", 1,)
            .unwrap()
            .is_none()
    );
    assert!(
        sccp_sora_outbound_material_for_route(&state, "sora-taira", "taira_sol_xor", "xor", 1,)
            .is_err()
    );
    assert_eq!(capabilities.registry_limits.max_governed_lanes, 16);
    assert_eq!(
        capabilities
            .registry_limits
            .max_retained_native_trust_anchors_per_lane,
        4_096
    );
    assert_eq!(
        capabilities.resource_limits.max_proofs_per_transaction,
        state.zk_snapshot().sccp.max_proofs_per_transaction.get()
    );
    assert_eq!(
        capabilities.resource_limits.max_outbound_messages_per_block,
        512
    );
    assert_eq!(
        capabilities
            .resource_limits
            .max_outbound_message_payload_bytes,
        4_096
    );
    assert_eq!(
        capabilities.resource_limits.max_pending_outbound_messages,
        state.zk_snapshot().sccp.max_pending_outbound_messages.get()
    );
    assert_eq!(
        capabilities
            .resource_limits
            .max_pending_outbound_payload_bytes,
        state
            .zk_snapshot()
            .sccp
            .max_pending_outbound_payload_bytes
            .get()
    );
    assert_eq!(
        capabilities
            .resource_limits
            .max_bls_signer_contributions_per_block,
        state
            .zk_snapshot()
            .sccp
            .max_bls_signer_contributions_per_block
            .get()
    );
    let encoded = norito::json::to_json(&capabilities).unwrap();
    for required in ["registry_limits", "resource_limits"] {
        assert!(encoded.contains(required));
    }
    for required in [
        "max_pending_outbound_messages",
        "max_pending_outbound_payload_bytes",
    ] {
        assert!(encoded.contains(required));
    }
    for retired in ["manifests", "artifacts", "jobs", "allow_unready"] {
        assert!(!encoded.contains(retired));
    }
}
#[test]
fn sora_outbound_material_json_is_exact_and_contains_no_private_signing_material() {
    fn assert_no_private_fields(value: &norito::json::Value) {
        match value {
            norito::json::Value::Object(object) => {
                for (key, child) in object {
                    let normalized = key.to_ascii_lowercase();
                    assert!(
                        !["private", "secret", "signer", "mnemonic", "seed_phrase"]
                            .iter()
                            .any(|forbidden| normalized.contains(forbidden))
                    );
                    assert_no_private_fields(child);
                }
            }
            norito::json::Value::Array(items) => {
                for item in items {
                    assert_no_private_fields(item);
                }
            }
            _ => {}
        }
    }
    let route = iroha_sccp::sccp_exact_evm_governed_route_test_fixture_v1(
        iroha_data_model::bridge::SccpNetworkV1::EthereumMainnet,
        iroha_data_model::bridge::SccpRouteActivationV1::Bidirectional,
    );
    let policy = route.sora_outbound_execution_policy.clone();
    let mut zero_version_policy = policy.clone();
    zero_version_policy.vk_ref.version = 0;
    assert!(zero_version_policy.validate().is_err());
    let dto = SccpSoraOutboundMaterialDto {
        version: 1,
        registry_revision: format!("0x{}", hex::encode([0x10; 32])),
        route_key: route.key(),
        route_configuration_hash: format!(
            "0x{}",
            hex::encode(route.route_configuration_hash().unwrap())
        ),
        destination_binding_hash: format!(
            "0x{}",
            hex::encode(route.destination_binding_hash().unwrap())
        ),
        settlement_asset_definition_id: route.settlement.asset_definition_id,
        verifying_key_version: policy.vk_ref.version,
        policy,
        contract_artifact_b64: base64::engine::general_purpose::STANDARD
            .encode(b"public-governed-contract-artifact"),
        contract_code_hash: format!("0x{}", hex::encode([0x22; 32])),
    };
    let value = norito::json::to_value(&dto).unwrap();
    let norito::json::Value::Object(object) = &value else {
        panic!("outbound material DTO must serialize as an object")
    };
    let mut keys = object.keys().map(String::as_str).collect::<Vec<_>>();
    keys.sort_unstable();
    assert_eq!(
        keys,
        [
            "contract_artifact_b64",
            "contract_code_hash",
            "destination_binding_hash",
            "policy",
            "registry_revision",
            "route_configuration_hash",
            "route_key",
            "settlement_asset_definition_id",
            "verifying_key_version",
            "version",
        ]
    );
    let policy = object.get("policy").unwrap();
    let norito::json::Value::Object(policy) = policy else {
        panic!("serialized policy must be an object")
    };
    let vk_ref = policy.get("vk_ref").unwrap();
    let norito::json::Value::Object(vk_ref) = vk_ref else {
        panic!("serialized key reference must be an object")
    };
    let mut vk_fields = vk_ref.keys().map(String::as_str).collect::<Vec<_>>();
    vk_fields.sort_unstable();
    assert_eq!(vk_fields, ["backend", "commitment", "name", "version"]);
    assert_no_private_fields(&value);
}
#[test]
fn recent_projection_fails_closed_without_immutable_finality_archive() {
    let state = empty_taira_state();
    let (message_id, key, record) = indexed_fixture();
    state
        .insert_sccp_outbound_message_for_testing(key, record)
        .unwrap();
    let error = collect_recent_sccp_messages(
        &state,
        &SccpRecentWindowQuery {
            from: None,
            after_index: None,
            limit: Some(1),
        },
    )
    .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("finality artifact for height 9 not found")
    );
    let error = sccp_message_bundle_for_request(&state, message_id).unwrap_err();
    let Error::Query(iroha_data_model::ValidationFail::InternalError(message)) = error else {
        panic!("unexpected missing-block error: {error}");
    };
    assert!(message.contains("finality artifact for height 9 not found"));
}
#[test]
fn bundle_proof_request_and_recent_readback_survive_body_eviction() {
    let (state, message_id) = exact_archived_sccp_state();
    let bundle = sccp_message_bundle_for_request(&state, message_id)
        .unwrap()
        .unwrap();
    assert_eq!(bundle.commitment.message_id, message_id);
    assert!(
        iroha_sccp::verified_sccp_message_taira_finality_proof_cryptographically_self_consistent(
            &bundle,
        )
        .is_some()
    );
    iroha_sccp::reset_sccp_destination_proof_work_counters_v1();
    let mut material = None;
    for _ in 0..4 {
        material = Some(
            sccp_exact_proof_material(&state, message_id)
                .unwrap()
                .unwrap(),
        );
    }
    let material = material.unwrap();
    assert_eq!(
        iroha_sccp::sccp_destination_proof_work_counters_v1().bls_verifications,
        0
    );
    assert_eq!(material.bundle, bundle);
    assert_eq!(material.indexed.descriptor.commitment_index, 0);
    let finality = iroha_sccp::decode_taira_bridge_finality_proof(&bundle.finality_proof).unwrap();
    assert_eq!(finality.block_header.height().get(), 2);
    assert_eq!(
        material.request.public_inputs.finality_block_hash,
        <[u8; 32]>::from(Hash::from(finality.finality_artifact.block_hash))
    );
    let recent = collect_recent_sccp_messages(
        &state,
        &SccpRecentWindowQuery {
            from: None,
            after_index: None,
            limit: Some(1),
        },
    )
    .unwrap();
    assert_eq!(recent.items.len(), 1);
    assert_eq!(recent.items[0].commitment_index, 0);
    assert_eq!(recent.items[0].message_id_hex, hex::encode(message_id));
    assert!(recent.next.is_none());
}
#[tokio::test]
async fn registry_endpoint_negotiates_exact_json_and_norito_payloads() {
    let state = empty_taira_state();
    let json_accept = axum::http::HeaderValue::from_static("application/json");
    let json_response = handle_v1_sccp_registry(&state, Some(json_accept))
        .await
        .unwrap();
    assert_eq!(
        json_response
            .headers()
            .get(axum::http::header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok()),
        Some("application/json")
    );
    assert_eq!(
        json_response
            .headers()
            .get(axum::http::header::VARY)
            .and_then(|value| value.to_str().ok()),
        Some("Accept")
    );
    let json_bytes = axum::body::to_bytes(json_response.into_body(), usize::MAX)
        .await
        .unwrap();
    let json_registry =
        norito::json::from_slice::<iroha_data_model::bridge::SccpRegistryV1>(&json_bytes).unwrap();
    assert_eq!(
        json_registry,
        iroha_data_model::bridge::SccpRegistryV1::default()
    );
    let norito_response = handle_v1_sccp_registry(&state, None).await.unwrap();
    assert_eq!(
        norito_response
            .headers()
            .get(axum::http::header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok()),
        Some(crate::utils::NORITO_MIME_TYPE)
    );
    assert_eq!(
        norito_response
            .headers()
            .get(axum::http::header::VARY)
            .and_then(|value| value.to_str().ok()),
        Some("Accept")
    );
    let norito_bytes = axum::body::to_bytes(norito_response.into_body(), usize::MAX)
        .await
        .unwrap();
    let norito_registry =
        norito::decode_from_bytes::<iroha_data_model::bridge::SccpRegistryV1>(&norito_bytes)
            .unwrap();
    assert_eq!(norito_registry, json_registry);
}
#[cfg(feature = "app_api")]
#[test]
fn submit_json_accepts_only_closed_first_release_fields() {
    let key_pair =
        KeyPair::try_from_seed(b"iroha:torii:sccp:submit-json".to_vec(), Algorithm::Ed25519)
            .unwrap();
    let request = BridgeProofSubmitDto {
        authority: AccountId::new(key_pair.public_key().clone()),
        fee_payment: iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        signature_b64: None,
        transaction_payload_b64: None,
        destination_proof_b64: "AA==".to_owned(),
        creation_time_ms: Some(7),
    };
    let encoded = norito::json::to_json(&request).unwrap();
    norito::json::from_str::<BridgeProofSubmitDto>(&encoded).unwrap();
    for retired in [
        "public_key_hex",
        "message_bundle_b64",
        "network_id_hex",
        "verifier_address_hex",
        "bridge_address_hex",
        "verifier_code_hash_hex",
        "verifier_key_hash_hex",
        "tron_verifier_address",
        "tron_bridge_address",
        "proof_bytes_hex",
        "allow_unready",
    ] {
        let hostile = encoded.replacen('{', &format!("{{\"{retired}\":null,"), 1);
        assert!(norito::json::from_str::<BridgeProofSubmitDto>(&hostile).is_err());
    }
    let duplicate = encoded.replacen(
        '{',
        &format!(
            "{{\"authority\":{},",
            norito::json::to_json(&request.authority).unwrap()
        ),
        1,
    );
    assert!(norito::json::from_str::<BridgeProofSubmitDto>(&duplicate).is_err());
    let mut missing = norito::json::from_str::<Value>(&encoded)
        .unwrap()
        .as_object()
        .unwrap()
        .clone();
    assert!(missing.remove("destination_proof_b64").is_some());
    assert!(norito::json::from_value::<BridgeProofSubmitDto>(Value::Object(missing)).is_err());
    let mut missing = norito::json::from_str::<Value>(&encoded)
        .unwrap()
        .as_object()
        .unwrap()
        .clone();
    assert!(missing.remove("fee_payment").is_some());
    assert!(norito::json::from_value::<BridgeProofSubmitDto>(Value::Object(missing)).is_err());
}
#[cfg(feature = "app_api")]
#[test]
fn destination_proof_base64_rejects_malleability_and_non_artifacts() {
    use base64::Engine as _;
    for encoded in [
        String::new(),
        " AA==".to_owned(),
        "AA".to_owned(),
        "%%%=".to_owned(),
        base64::engine::general_purpose::STANDARD.encode([0_u8; 64]),
        base64::engine::general_purpose::STANDARD.encode([0x42_u8; 512]),
    ] {
        assert!(decode_sccp_destination_proof_b64(&encoded).is_err());
    }
    for encoded in ["", " AA==", "AA", "%%%="] {
        assert!(decode_sccp_native_proof_b64(encoded).is_err());
    }
    assert!(validate_sccp_creation_time(None).is_ok());
    assert!(validate_sccp_creation_time(Some(1)).is_ok());
    assert!(validate_sccp_creation_time(Some(u64::MAX)).is_ok());
    assert!(validate_sccp_creation_time(Some(0)).is_err());
}
#[cfg(feature = "app_api")]
#[test]
fn submit_signing_state_rejects_mixed_implicit_and_multisig_direct_forms() {
    use iroha_data_model::account::{MultisigMember, MultisigPolicy};
    let key_pair = KeyPair::try_from_seed(
        b"iroha:torii:sccp:state-machine".to_vec(),
        Algorithm::Ed25519,
    )
    .unwrap();
    let authority = AccountId::new(key_pair.public_key().clone());
    assert!(!validate_sccp_submit_signing_state(&authority, None, None, None).unwrap());
    for (signature, payload, creation_time) in [
        (Some("AA=="), None, Some(1)),
        (None, Some("AA=="), Some(1)),
        (Some("AA=="), Some("AA=="), None),
        (Some("AA=="), Some("AA=="), Some(0)),
    ] {
        assert!(
            validate_sccp_submit_signing_state(&authority, signature, payload, creation_time,)
                .is_err()
        );
    }
    let policy = MultisigPolicy::new(
        1,
        vec![MultisigMember::new(key_pair.public_key().clone(), 1).unwrap()],
    )
    .unwrap();
    let multisig = AccountId::new_multisig(policy);
    let error = validate_sccp_submit_signing_state(&multisig, Some("AA=="), Some("AA=="), Some(1));
    let error = error.unwrap_err();
    assert!(conversion_message(&error).is_some_and(|message| message.contains("multisig")));
}
#[cfg(feature = "app_api")]
#[test]
fn direct_submit_reuses_prepared_payload_when_server_default_changes() {
    use base64::Engine as _;
    use iroha_data_model::{
        bridge::{BridgeProof, BridgeProofPayload, BridgeProofRange},
        isi::bridge::SubmitBridgeProof,
    };
    let fixture = iroha_sccp::sccp_exact_outbound_test_fixture_v1();
    let bridge_proof = BridgeProof {
        range: BridgeProofRange {
            start_height: fixture.request.public_inputs.finality_height,
            end_height: fixture.request.public_inputs.finality_height,
        },
        payload: BridgeProofPayload::SccpDestination(fixture.bridge_proof.clone()),
    };
    let chain_id: ChainId = iroha_sccp::SCCP_TAIRA_FINALITY_CHAIN_ID_V1.parse().unwrap();
    let key_pair = KeyPair::try_from_seed(
        b"iroha:torii:sccp:default-race".to_vec(),
        Algorithm::Secp256k1,
    )
    .unwrap();
    let authority = AccountId::new(key_pair.public_key().clone());
    let creation_time_ms = 1_700_000_000_777_u64;
    let mut builder = TransactionBuilder::new(
        chain_id.clone(),
        authority.clone(),
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    );
    builder.set_creation_time(Duration::from_millis(creation_time_ms));
    let builder = builder.with_instructions([SubmitBridgeProof::new(bridge_proof.clone())]);
    let payload_bytes = builder.encode_payload();
    let payload_b64 = base64::engine::general_purpose::STANDARD.encode(&payload_bytes);
    let signature =
        Signature::try_new(key_pair.private_key(), &builder.payload_hash_bytes()).unwrap();
    let signature_b64 = base64::engine::general_purpose::STANDARD.encode(signature.payload());
    let mut state = empty_taira_state();
    let mut changed_pipeline = state.pipeline_snapshot();
    changed_pipeline.gas.accepted_assets = vec!["changed-default#missing".to_owned()];
    state.set_pipeline(changed_pipeline);
    let transaction = build_exact_sccp_signed_transaction(
        &state,
        &chain_id,
        &authority,
        creation_time_ms,
        &bridge_proof,
        &payload_b64,
        &signature_b64,
        "race test",
    )
    .unwrap();
    assert_eq!(
        norito::codec::encode_adaptive(transaction.payload()),
        payload_bytes
    );
    assert!(transaction.metadata().is_empty());
    transaction.verify_signature().unwrap();
}
#[cfg(feature = "app_api")]
fn native_registry_fixture(
    activation: iroha_data_model::bridge::SccpRouteActivationV1,
    trust_anchor: iroha_data_model::bridge::SccpNativeTrustAnchorV1,
) -> Arc<iroha_core::state::ValidatedSccpRegistryV1> {
    let route = iroha_sccp::sccp_exact_evm_governed_route_test_fixture_v1(
        iroha_data_model::bridge::SccpNetworkV1::EthereumMainnet,
        activation,
    );
    let lane_id = route.lane_id;
    iroha_core::state::ValidatedSccpRegistryV1::try_from_wire(
        iroha_data_model::bridge::SccpRegistryV1 {
            version: 1,
            lanes: vec![iroha_data_model::bridge::SccpGovernedLaneV1 {
                lane_id,
                native_trust_anchors: vec![trust_anchor],
                current_native_trust_anchor_hash: Some(trust_anchor.anchor_hash),
                routes: vec![route],
            }],
        },
    )
    .unwrap()
}
#[cfg(feature = "app_api")]
#[test]
fn native_route_resolution_verifies_exact_governed_proof_and_configuration() {
    let (proof, source_identity, trust_anchor) =
        iroha_sccp::sccp_native_ethereum_transfer_inbound_test_fixture_v1();
    let route = iroha_sccp::sccp_exact_evm_governed_route_test_fixture_v1(
        iroha_data_model::bridge::SccpNetworkV1::EthereumMainnet,
        iroha_data_model::bridge::SccpRouteActivationV1::Bidirectional,
    );
    assert_eq!(route.source_identity, source_identity);
    let expected = route.route_configuration_hash().unwrap();
    let registry = native_registry_fixture(
        iroha_data_model::bridge::SccpRouteActivationV1::Bidirectional,
        trust_anchor,
    );
    assert_eq!(
        governed_sccp_native_route_configuration_hash(registry.as_ref(), &proof).unwrap(),
        expected
    );
}
#[cfg(feature = "app_api")]
#[test]
fn native_route_resolution_rejects_inactive_stale_and_cryptographically_tampered_proofs() {
    let (proof, _source_identity, trust_anchor) =
        iroha_sccp::sccp_native_ethereum_transfer_inbound_test_fixture_v1();
    let inactive = native_registry_fixture(
        iroha_data_model::bridge::SccpRouteActivationV1::Staged,
        trust_anchor,
    );
    let error =
        governed_sccp_native_route_configuration_hash(inactive.as_ref(), &proof).unwrap_err();
    assert!(
        conversion_message(&error)
            .is_some_and(|message| message.contains("no inbound-active governed route"))
    );
    let mut stale_anchor = trust_anchor;
    stale_anchor.anchor_hash[0] ^= 1;
    let stale = native_registry_fixture(
        iroha_data_model::bridge::SccpRouteActivationV1::Bidirectional,
        stale_anchor,
    );
    let mut stale_proof = proof.clone();
    stale_proof.source.trust_anchor = stale_anchor;
    let iroha_sccp::SccpNativeSourceProofV1::EthereumBeacon(native) = &mut stale_proof.source.proof
    else {
        unreachable!("Ethereum fixture uses the beacon backend")
    };
    native.trusted_anchor_hash = stale_anchor.anchor_hash;
    let error =
        governed_sccp_native_route_configuration_hash(stale.as_ref(), &stale_proof).unwrap_err();
    assert!(
        conversion_message(&error)
            .is_some_and(|message| message.contains("failed governed verification"))
    );
    let exact = native_registry_fixture(
        iroha_data_model::bridge::SccpRouteActivationV1::Bidirectional,
        trust_anchor,
    );
    let mut tampered = proof;
    let iroha_sccp::SccpNativeSourceProofV1::EthereumBeacon(native) = &mut tampered.source.proof
    else {
        unreachable!("Ethereum fixture uses the beacon backend")
    };
    native.finalized_execution.block_hash[0] ^= 1;
    let error =
        governed_sccp_native_route_configuration_hash(exact.as_ref(), &tampered).unwrap_err();
    assert!(
        conversion_message(&error)
            .is_some_and(|message| message.contains("failed governed verification"))
    );
}
#[cfg(feature = "app_api")]
#[test]
fn native_submit_json_rejects_redundant_public_key() {
    let key_pair = KeyPair::try_from_seed(
        b"iroha:torii:sccp:native-submit-json".to_vec(),
        Algorithm::Ed25519,
    )
    .unwrap();
    let request = BridgeMessageSubmitDto {
        authority: AccountId::new(key_pair.public_key().clone()),
        fee_payment: iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        signature_b64: None,
        transaction_payload_b64: None,
        native_proof_b64: "AA==".to_owned(),
        creation_time_ms: None,
    };
    let encoded = norito::json::to_json(&request).unwrap();
    assert!(norito::json::from_str::<BridgeMessageSubmitDto>(&encoded).is_ok());
    for retired in ["public_key_hex", "private_key", "allow_unready"] {
        let hostile = encoded.replacen('{', &format!("{{\"{retired}\":null,"), 1);
        assert!(norito::json::from_str::<BridgeMessageSubmitDto>(&hostile).is_err());
    }
    let mut missing = norito::json::from_str::<Value>(&encoded)
        .unwrap()
        .as_object()
        .unwrap()
        .clone();
    assert!(missing.remove("native_proof_b64").is_some());
    assert!(norito::json::from_value::<BridgeMessageSubmitDto>(Value::Object(missing)).is_err());
    let mut missing = norito::json::from_str::<Value>(&encoded)
        .unwrap()
        .as_object()
        .unwrap()
        .clone();
    assert!(missing.remove("fee_payment").is_some());
    assert!(norito::json::from_value::<BridgeMessageSubmitDto>(Value::Object(missing)).is_err());
}
#[test]
fn sccp_finality_encoding_is_the_exact_v2_bridge_proof() {
    let fixture = iroha_sccp::sccp_exact_outbound_test_fixture_v1();
    let proof =
        iroha_sccp::decode_taira_bridge_finality_proof(&fixture.bundle.finality_proof).unwrap();
    assert_eq!(
        build_sccp_finality_proof_bytes(&proof, fixture.bundle.commitment_root).unwrap(),
        to_bytes(&proof).unwrap()
    );
    let error = build_sccp_finality_proof_bytes(&proof, [0xa5; 32]).unwrap_err();
    assert!(
        conversion_message(&error)
            .is_some_and(|message| message.contains("does not match the finalized"))
    );
    let mut rootless = proof;
    rootless.block_header.set_sccp_commitment_root(None);
    let error =
        build_sccp_finality_proof_bytes(&rootless, fixture.bundle.commitment_root).unwrap_err();
    assert!(
        conversion_message(&error)
            .is_some_and(|message| message.contains("does not anchor an SCCP"))
    );
}
