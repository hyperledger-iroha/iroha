fn billing_runtime_test_handle(slot: IrohaRuntimeProviderSlotV1) -> &'static str {
    match slot {
        IrohaRuntimeProviderSlotV1::BillingFinalizedQuery => SERVER_TEST_BILLING_QUERY_HANDLE,
        IrohaRuntimeProviderSlotV1::BillingJournalVerifier => SERVER_TEST_BILLING_VERIFIER_HANDLE,
        IrohaRuntimeProviderSlotV1::BillingStatementSigner => SERVER_TEST_BILLING_SIGNER_HANDLE,
        IrohaRuntimeProviderSlotV1::BillingStatementPublisher => {
            SERVER_TEST_BILLING_PUBLISHER_HANDLE
        }
        IrohaRuntimeProviderSlotV1::BillingAcknowledgementAuthority => {
            SERVER_TEST_BILLING_ACKNOWLEDGEMENT_HANDLE
        }
        IrohaRuntimeProviderSlotV1::BillingEpochWitnessStore => {
            SERVER_TEST_BILLING_EPOCH_STORE_HANDLE
        }
        _ => panic!("slot is not a hedging/billing runtime provider"),
    }
}

fn billing_runtime_test_binding(slot: IrohaRuntimeProviderSlotV1) -> ProviderBindingWireV1 {
    let catalog = IrohaRuntimeProviderBindingsV1::qualified_for_test(
        "server-test-chain",
        slot,
        billing_runtime_test_handle(slot),
        7,
        TEST_POLICY_DIGEST,
    );
    ProviderBindingWireV1::try_from_binding(catalog.iter().next().expect("one billing binding"))
        .expect("project billing test binding")
}

fn billing_operation_request(
    slot: IrohaRuntimeProviderSlotV1,
    request_id: u64,
    operation: u16,
    payload: Vec<u8>,
) -> OperationRequestV1 {
    make_operation_request(
        TEST_SESSION_ID,
        request_id,
        billing_runtime_test_binding(slot),
        [0xB1; 32],
        operation,
        payload,
    )
    .expect("build billing broker operation")
}

broker_logical_case!(#[test] broker_case_0088, "billing_journal_commitment_rejects_same_label_different_genesis", "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "08eeae2c0fa234a357ff4e6aa73b799ea07edc19ad9567cc38c347a106f0162c", "8119f9c131942283fc11e8c59a44829e1dca4f9939181f1b7483abcc9d75c116", 4 => { let display_label_a = "server-test-chain"; let display_label_b = "server-test-chain"; let local_network = server_test_network_id(); let foreign_network = test_network_id(0x16); assert_eq!(display_label_a, display_label_b); assert_ne!(local_network, foreign_network); let commitment = sorafs_node::hedging_billing_service::HedgingBillingJournalCommitmentV1 { version: sorafs_node::hedging_billing_service::HEDGING_BILLING_JOURNAL_COMMITMENT_VERSION_V1, network_id: local_network, finalized_cursor: sorafs_node::hedging_billing_service::HedgingBillingFinalizedCursorV1 { height: 7, block_hash: [0x17; 32], finalized_at_unix: 1_800_000_000, }, journal_next_sequence: 2, journal_root: [0x18; 32], }; assert!(validate_billing_journal_commitment(commitment, local_network).is_ok()); assert!(matches!( validate_billing_journal_commitment(commitment, foreign_network), Err(BrokerError::Rejected) )); });

broker_logical_case!(#[test] broker_case_0089, "billing_wire_retires_label_chain_identity", "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "0abe05d6125cd476629b6fad40a9b8c8e5389ab1a23bdb922a0de3c7f4dc9b92", "982a61aba3f0a0411900315a1ae437bb7ef052c9e5b29e5429950a733e025fd0", 3 => { let source = include_str!("../runtime_provider_broker.rs"); let start = source .find("struct BillingVerifyPageRequestWireV1") .expect("billing verifier wire start"); let end = source[start..] .find("struct BillingSignDigestRequestWireV1") .map(|offset| start + offset) .expect("billing verifier wire end"); let verifier_wire = &source[start..end]; assert!(verifier_wire.contains("network_id: iroha_data_model::NetworkId")); assert!(!verifier_wire.contains("chain_id")); assert!(!source.contains("HEDGING_BILLING_CHAIN_ID_MAX_BYTES_V1")); });
